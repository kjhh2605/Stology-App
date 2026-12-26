//! TextKit 2 Markdown editor and in-window macOS source previews.
//!
//! Styling changes attributes only. It never replaces the string, selects a new
//! range, or touches marked text, so Korean composition and native undo survive.
use objc2::{
    class, define_class, msg_send,
    rc::{Allocated, Retained, Weak},
    runtime::AnyObject,
    sel, AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message,
};
use objc2_app_kit::*;
use objc2_foundation::{NSAffineTransform, NSAffineTransformStruct, NSDictionary, NSPoint, NSRange, NSRect, NSSize, NSString, NSURL};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use std::{
    cell::RefCell,
    ops::Range,
    path::{Path, PathBuf},
};

#[path = "hidden_atoms.rs"]
mod hidden_atoms;
#[path = "code_highlight.rs"]
pub(crate) mod code_highlight;
use code_highlight::CODE_LANGUAGES;
#[path = "image_edit.rs"]
mod image_edit;
#[path = "markdown_input.rs"]
mod markdown_input;
#[path = "markdown_shortcuts.rs"]
mod markdown_shortcuts;
#[path = "note_blocks.rs"]
mod note_blocks;
#[path = "note_context.rs"]
pub mod note_context;
use note_blocks::Placement;
#[path = "smart_edit.rs"]
mod smart_edit;
#[path = "typing_rules.rs"]
mod typing_rules;
#[path = "diagram_paint.rs"]
pub mod diagram_paint;
#[path = "menu_icons.rs"]
pub mod menu_icons;
pub use image_edit::{set_image_importer, set_diagram_opener, insert_below as insert_phone_picture};
use image_edit::{ImageState, InlineImage};

/// The SF Symbol shown left of a context menu item, at the sidebar menus' size.
pub unsafe fn menu_symbol(name: &str) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)?;
    image.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(13., 0.))
}

/// Where a table or image sits in its row, drawn as the row it leaves.
fn placement_symbol(placement: Placement) -> &'static str {
    match placement {
        Placement::Full => "rectangle.inset.filled",
        Placement::Left => "rectangle.lefthalf.inset.filled",
        Placement::Right => "rectangle.righthalf.inset.filled",
    }
}

/// Every parse of note text. One dialect decides what is drawn, what the keys
/// do and where images are; see `image_markdown::OPTIONS`.
fn parse(source: &str) -> Parser<'_> {
    PARSE_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    image_edit::markdown::parser(source)
}

pub static PARSE_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static UTF8_COPY_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[allow(dead_code)]
pub fn take_parse_runs() -> usize {
    PARSE_RUNS.swap(0, std::sync::atomic::Ordering::Relaxed)
}

#[allow(dead_code)]
pub fn take_utf8_copy_runs() -> usize {
    UTF8_COPY_RUNS.swap(0, std::sync::atomic::Ordering::Relaxed)
}

pub fn edit_generation(text: &NSTextView) -> u64 {
    text.downcast_ref::<MarkdownEditor>()
        .map_or(0, |editor| editor.ivars().edit_generation.get())
}

pub fn set_defer_restyle(text: &NSTextView, defer: bool) {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        editor.ivars().defer_restyle.set(defer);
    }
}

unsafe fn copy_text_utf8(text: &NSTextView) -> String {
    UTF8_COPY_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    text.string().to_string()
}

pub unsafe fn current_source(text: &NSTextView) -> String {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        if let Some(cached) = editor.cached_source_if_valid() {
            return cached.as_ref().clone();
        }
    }
    copy_text_utf8(text)
}

unsafe fn with_text_model<R>(text: &NSTextView, f: impl FnOnce(&str) -> R) -> R {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        let model = editor.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        return f(&model.source);
    }
    let source = copy_text_utf8(text);
    f(&source)
}

/// How many Objective-C exceptions `guarded` has stopped. A regression
/// example that passed while one was swallowed has not passed.
pub static EXCEPTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Run one key, pointer or drawing action. A defect in it must not take the
/// app and the note being written down with it: the action is dropped and the
/// editor keeps running. Objective-C exceptions stop here as well, before
/// they reach `catch_unwind`, which aborts on them.
pub fn guarded<R>(fallback: R, action: impl FnOnce() -> R) -> R {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    GUARDED.with(|depth| depth.set(depth.get() + 1));
    let result = match catch_unwind(AssertUnwindSafe(|| objc2::exception::catch(AssertUnwindSafe(action)))) {
        Ok(Ok(value)) => value,
        Ok(Err(exception)) => {
            EXCEPTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            eprintln!("stology: 편집 동작이 예외로 중단되었습니다: {exception:?}");
            fallback
        }
        // The panic hook has already reported the message and the location.
        Err(_) => fallback,
    };
    let outermost = GUARDED.with(|depth| {
        depth.set(depth.get().saturating_sub(1));
        depth.get() == 0
    });
    // What a change to the text left for the end of the whole action: every
    // offset the action computed is used by now (see side_columns.rs).
    if outermost && SIDE_PLAN.with(|plan| plan.borrow().as_ref().is_some_and(|plan| plan.changed)) {
        settle_side_plan();
    }
    result
}

/// Not generic, so that `guarded` can run it under itself.
fn settle_side_plan() {
    guarded((), || unsafe { settle_side_count() });
}

thread_local! {
    /// How many `guarded` actions are running inside one another.
    static GUARDED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// How many changes by the editor's own commands are under way.
    static OWN_EDITS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// While this lives, a change to the note is the editor's own: a command that
/// writes Markdown on purpose and puts the caret where it belongs. The typing
/// shortcuts and the gates that keep hidden syntax whole are for what the
/// writer does, and let these through.
struct OwnEdit;
impl OwnEdit {
    fn begin() -> Self {
        OWN_EDITS.with(|edits| edits.set(edits.get() + 1));
        Self
    }
    fn active() -> bool {
        OWN_EDITS.with(|edits| edits.get() > 0)
    }
}
impl Drop for OwnEdit {
    fn drop(&mut self) {
        OWN_EDITS.with(|edits| edits.set(edits.get().saturating_sub(1)));
    }
}
/// A command arrives while a syllable is still being composed. The syllable
/// is written as the input method would have written it, and the input
/// method starts over: the command then acts on the text the writer sees.
/// Says whether there was a composition.
unsafe fn commit_composition(text: &NSTextView) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if !marked {
        return false;
    }
    let range: NSRange = msg_send![text, markedRange];
    let composed = text.string().substringWithRange(range);
    // The same call an input method ends a composition with, so what waits
    // for typed text (a format asked for with ⌘B) takes this syllable too.
    let _: () = msg_send![text, insertText:&*composed, replacementRange:NSRange::new(isize::MAX as usize, 0)];
    let still: bool = msg_send![text, hasMarkedText];
    if still {
        let _: () = msg_send![text, unmarkText];
    }
    if let Some(context) = text.inputContext() {
        context.discardMarkedText();
    }
    true
}
/// One undoable edit by a command of the editor.
unsafe fn own_insert(text: &NSTextView, replacement: &str, range: NSRange) {
    let _own = OwnEdit::begin();
    let _: () = msg_send![text, insertText:&*NSString::from_str(replacement), replacementRange:range];
}
/// While this lives, `on_select` knows how the caret is being moved. A key
/// says so in `doCommandBySelector:`; a command sent to the editor directly
/// says so itself.
struct Moving<'a> {
    motion: &'a std::cell::Cell<Option<hidden_atoms::Motion>>,
    outer: Option<hidden_atoms::Motion>,
}
impl<'a> Moving<'a> {
    fn begin(motion: &'a std::cell::Cell<Option<hidden_atoms::Motion>>, by: hidden_atoms::Motion) -> Self {
        Self { outer: motion.replace(Some(by)), motion }
    }
}
impl Drop for Moving<'_> {
    fn drop(&mut self) {
        self.motion.set(self.outer);
    }
}

thread_local! {
    static RESTYLED_LINES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// Lines whose attributes styling has re-applied since the last call. Typing
/// one character costs about one line, whatever note was open before. Read by
/// the performance and regression examples.
#[allow(dead_code)]
pub fn take_restyled_lines() -> usize {
    RESTYLED_LINES.with(|lines| lines.replace(0))
}
/// The bars drawn beside the note's quotes, in the text view's coordinates,
/// in the order of their lines. Read by the regression examples.
#[allow(dead_code)]
pub unsafe fn quote_bars(text: &NSTextView) -> Vec<NSRect> {
    text.downcast_ref::<MarkdownEditor>().map_or_else(Vec::new, |editor| editor.ivars().quote_bars.borrow().clone())
}
/// The bars drawn for the note's rules, in the text view's coordinates.
/// Read by the regression examples.
#[allow(dead_code)]
pub unsafe fn rule_bars(text: &NSTextView) -> Vec<NSRect> {
    text.downcast_ref::<MarkdownEditor>().map_or_else(Vec::new, |editor| editor.ivars().rule_bars.borrow().clone())
}
/// Code blocks highlighted from scratch since the last call: a key in one
/// block costs that block. Read by the performance example.
#[allow(dead_code)]
pub fn take_highlight_runs() -> usize {
    code_highlight::take_highlight_runs()
}

/// Presentation changes are not undoable edits. Registration comes back on
/// every way out of a styling pass, or undo would stay off for the session.
struct UndoPause(Option<Retained<AnyObject>>);
impl UndoPause {
    unsafe fn new(text: &NSTextView) -> Self {
        let undo: Option<Retained<AnyObject>> = msg_send![text, undoManager];
        if let Some(undo) = &undo {
            let _: () = msg_send![undo, disableUndoRegistration];
        }
        Self(undo)
    }
}
impl Drop for UndoPause {
    fn drop(&mut self) {
        if let Some(undo) = &self.0 {
            let _: () = unsafe { msg_send![undo, enableUndoRegistration] };
        }
    }
}

// The height of a line of body text with its line spacing, the room after a
// paragraph, and the two together: what a blank line takes.
const NOTE_LINE_HEIGHT: f64 = 26.0;
const NOTE_PARAGRAPH_SPACING: f64 = 10.0;
const NOTE_ROW_PITCH: f64 = NOTE_LINE_HEIGHT + NOTE_PARAGRAPH_SPACING;
const NOTE_LIST_SPACING: f64 = 4.0;
/// Room under the last line of a note that reaches the foot of its window.
const NOTE_END_ROOM: f64 = 160.0;
/// How far above the foot of the window the line being written is kept.
const CARET_FLOOR: f64 = 72.0;
/// The size of body text in points.
const NOTE_FONT_SIZE: f64 = 16.0;
/// Typing resumed after a pause this long starts a new undo step.
const UNDO_PAUSE: std::time::Duration = std::time::Duration::from_millis(600);

unsafe fn input_command(text: &NSTextView, command: markdown_input::Command) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || !text.isEditable() {
        return false;
    }
    let _own = OwnEdit::begin();
    let selection: NSRange = msg_send![text, selectedRange];
    if selection.length != 0 {
        if !matches!(command, markdown_input::Command::Tab | markdown_input::Command::BackTab) {
            return false;
        }
        // Tab over a selection never reaches AppKit, which would replace the
        // selected text with a tab character.
        if text.selectedRanges().count() == 1 {
            with_text_model(text, |source| {
                let start = byte_for_utf16(source, selection.location);
                let end = byte_for_utf16(source, selection.location.saturating_add(selection.length));
                let edit = markdown_input::indent_selected_lines(
                    source, start..end, command == markdown_input::Command::BackTab,
                );
                if let Some(edit) = edit.filter(|edit| !edit.range.is_empty() || !edit.replacement.is_empty()) {
                    apply_source_edit(text, edit);
                }
            });
        }
        return true;
    }
    enum Outcome {
        None,
        Applied,
    }
    let outcome = with_text_model(text, |source| {
        let at = byte_for_utf16(source, selection.location);
        let Some(edit) = markdown_input::command(source, at, command) else {
            return Outcome::None;
        };
        // An edit that changes nothing only claims the key.
        if !edit.range.is_empty() || !edit.replacement.is_empty() {
            own_insert(text, &edit.replacement, utf16_range(source, edit.range));
        }
        select_source_range(text, edit.caret..edit.caret);
        Outcome::Applied
    });
    let Outcome::Applied = outcome else {
        return false;
    };
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    if let Some(native) = is_native.then(|| &*(text as *const NSTextView as *const MarkdownEditor))
    {
        let base = native.ivars().base_directory.borrow().clone();
        style_with_base(text, base.as_deref());
    }
    true
}

#[derive(Debug, Clone)]
struct CodeBlock {
    bytes: Range<usize>,
    open: Range<usize>,
    close: Range<usize>,
    language: String,
    fence: String,
}
fn code_blocks(source: &str) -> Vec<CodeBlock> {
    if let Some(codes) = with_current_model(source, |m| m.ast().codes.clone()) {
        return codes;
    }
    remembered(source, |parsed| &mut parsed.codes, || parse_code_blocks(source))
}
/// Share the parser's actual fence boundaries between editing, block
/// operations, and presentation. A quoted closing line can start with
/// `>`, and closing indentation need not match the opening indentation.
fn parsed_fences<T>(
    source: &str,
    mut make: impl FnMut(Range<usize>, &str, Option<usize>) -> Option<T>,
) -> Vec<T> {
    use pulldown_cmark::{CodeBlockKind, TagEnd};
    if let Some(ast) = with_current_model(source, |model| model.ast()) {
        return ast.code_inputs.iter().filter_map(|code| {
            make(code.bytes.clone(), &code.info, code.fragments.last().map(|text| text.bytes.end))
        }).collect();
    }
    let mut active = None;
    let mut text_end = None;
    parse(source).into_offset_iter().filter_map(|(event, range)| {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                active = Some((range, info));
                text_end = None;
            }
            Event::Text(_) if active.is_some() => text_end = Some(range.end),
            Event::End(TagEnd::CodeBlock) => {
                let (bytes, info) = active.take()?;
                return make(bytes, &info, text_end);
            }
            _ => {}
        }
        None
    }).collect()
}

fn parse_code_blocks(source: &str) -> Vec<CodeBlock> {
    parsed_fences(source, |bytes, info, text_end| parsed_code_block(source, bytes, info, text_end))
}

fn trim_code_newline(text: &str) -> &str {
    text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text)
}

impl CodeBlock {
    fn quoted(&self, source: &str) -> bool {
        let before = &source[..self.open.start];
        before[before.rfind('\n').map_or(0, |i| i + 1)..].contains('>')
    }

    // Each line in a container can have a different prefix. The parser
    // already distinguished these from literal '>' and spaces in the code.
    fn fragments<'a>(&self, ast: &'a ParsedAst) -> Option<&'a [code_highlight::CodeFragment]> {
        let index = ast.code_inputs.binary_search_by_key(&self.bytes.start, |input| input.bytes.start).ok()?;
        Some(&ast.code_inputs[index].fragments)
    }

    fn update_copy_text(&self, source: &str, ast: &ParsedAst, raw: &str, copy: &mut String) {
        let fragments = if self.quoted(source) { self.fragments(ast) } else { None };
        let Some(fragments) = fragments else {
            if copy != raw {
                raw.clone_into(copy);
            }
            return;
        };
        copy.clear();
        for fragment in fragments {
            let text = fragment.text(source);
            // Markdown normalizes CRLF to LF and skips the CR in its offsets.
            if text.starts_with('\n') && source[..fragment.bytes.start].ends_with('\r') {
                copy.push('\r');
            }
            copy.push_str(text);
        }
        copy.truncate(trim_code_newline(copy).len());
    }
}

/// Select editable code only: delimiters and the newline before a closing fence
/// belong to the Markdown structure, not to the code the user can replace.
fn code_selection(model: &DocumentModel, selection: NSRange) -> Option<NSRange> {
    let source = &model.source;
    let ast = model.ast();
    let index = ast.codes.partition_point(|block| model.offsets.utf16_offset(block.open.end) <= selection.location);
    let block = ast.codes.get(index.checked_sub(1)?)?;
    let raw = block.open.end..block.close.start;
    let content_line_end = model.offsets.utf16_offset(raw.end);
    if selection.location.checked_add(selection.length)? > content_line_end
        || (selection.location == content_line_end && block.close.is_empty() && raw.end < source.len())
    {
        return None;
    }
    // An unfinished fence can end at the next paragraph outside a quote.
    // Only a fence running to EOF owns its final newline.
    let end = if raw.end == source.len() {
        raw.end
    } else {
        raw.start + trim_code_newline(&source[raw.clone()]).len()
    };
    let mut start = raw.start;
    let nested = block.quoted(source)
        || (source[..block.open.start].ends_with([' ', '\t'])
            && ast.spans.iter().any(|span| span.treatment == Treatment::List && span.bytes.contains(&block.open.start)));
    if nested {
        if let Some(first) = block.fragments(&ast).and_then(|fragments| fragments.first()) {
            // Keep the first line's prefix for a replacement, even when that
            // line is blank and the parser's first fragment starts at LF.
            let line = source[raw.clone()].split_inclusive('\n').next()?;
            start = first.bytes.start.min(raw.start + trim_code_newline(line).len());
        }
    }
    (start < end).then(|| model.offsets.utf16_range(start..end))
}

define_class!(
    /// Transparent layer above the note's selection highlight that draws list
    /// numbers, bullets and quote bars from the editor's last styling pass.
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyMarkOverlay"]
    #[thread_kind = MainThreadOnly]
    struct MarkOverlay;
    impl MarkOverlay {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView { std::ptr::null_mut() }
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _rect: NSRect) { unsafe {
            let Some(editor) = self.superview().and_then(|v| v.downcast::<MarkdownEditor>().ok()) else { return };
            // Empty lines at the end of the note stay selected (Cmd+A still
            // deletes them) but are not shown as highlighted below the content.
            let selection: NSRange = msg_send![&*editor, selectedRange];
            if selection.length > 0 {
                let model = editor.document_model();
                let tail_utf16 = model.trailing_blank_utf16;
                if tail_utf16 < model.source_utf16_len && selection.location < tail_utf16 && selection.location + selection.length > tail_utf16 {
                    if let Some(frame) = laid_out_fragment_rect(&editor, tail_utf16) {
                        let bounds = self.bounds();
                        editor.backgroundColor().setFill();
                        NSBezierPath::bezierPathWithRect(NSRect::new(
                            NSPoint::new(0.0, frame.origin.y),
                            NSSize::new(bounds.size.width, (bounds.size.height - frame.origin.y).max(0.0)),
                        )).fill();
                    }
                }
            }
            NSColor::separatorColor().setFill();
            for frame in editor.ivars().rule_bars.borrow().iter() {
                NSBezierPath::bezierPathWithRect(*frame).fill();
            }
            let color = NSColor::secondaryLabelColor();
            let mono = NSFont::monospacedSystemFontOfSize_weight(12.0, 0.0);
            let attrs = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*mono as &AnyObject, &*color as &AnyObject]);
            for (number, point) in editor.ivars().line_numbers.borrow().iter() {
                NSString::from_str(number).drawAtPoint_withAttributes(*point, Some(&attrs));
            }
            for (label, point, size) in editor.ivars().list_labels.borrow().iter() {
                let font = crate::font::regular(*size);
                let attrs = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*font as &AnyObject, &*color as &AnyObject]);
                NSString::from_str(label).drawAtPoint_withAttributes(*point, Some(&attrs));
            }
            crate::theme::editor_quote_bar().setFill();
            for bar in editor.ivars().quote_bars.borrow().iter() {
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(*bar, 1.5, 1.5).fill();
            }
        }}
    }
);
/// The editor's mark overlay, created on first use and kept covering the text.
unsafe fn mark_overlay(text: &NSTextView) -> Retained<MarkOverlay> {
    let existing = text.subviews().into_iter().find_map(|v| v.downcast::<MarkOverlay>().ok());
    let overlay = existing.unwrap_or_else(|| {
        let allocated = MarkOverlay::alloc(MainThreadMarker::new_unchecked());
        let view: Retained<MarkOverlay> = msg_send![allocated, initWithFrame: text.bounds()];
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        text.addSubview(&view);
        view
    });
    overlay.setFrame(text.bounds());
    overlay
}
define_class!(
    #[unsafe(super(NSTextField, NSControl, NSView, NSResponder))]
    #[name = "StologyHeadingPlaceholder"]
    #[thread_kind = MainThreadOnly]
    struct HeadingPlaceholder;
    impl HeadingPlaceholder {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView { std::ptr::null_mut() }
    }
);
struct CodeLanguageState {
    text: Weak<NSTextView>,
    range: std::cell::Cell<NSRange>,
    fingerprint: std::cell::Cell<u64>,
    language: String,
}
struct CodeCopyState {
    code: RefCell<String>,
}
define_class!(
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyCodeCopyButton"]
    #[thread_kind = MainThreadOnly]
    #[ivars = CodeCopyState]
    struct CodeCopyButton;
    impl CodeCopyButton {
        #[unsafe(method(copyCode:))]
        fn copy_code(&self, _sender: Option<&AnyObject>) { unsafe {
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard.clearContents();
            pasteboard.setString_forType(&NSString::from_str(&self.ivars().code.borrow()), NSPasteboardTypeString);
            self.setTitle(&NSString::from_str("복사됨"));
        }}
    }
);
define_class!(
    #[unsafe(super(NSPopUpButton, NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyCodeLanguageButton"]
    #[thread_kind = MainThreadOnly]
    #[ivars = CodeLanguageState]
    struct CodeLanguageButton;
    impl CodeLanguageButton {
        #[unsafe(method(changeLanguage:))]
        fn change_language(&self, _sender: Option<&AnyObject>) { unsafe {
            let _keep_alive = Retained::retain(self as *const Self as *mut Self).unwrap();
            let state = self.ivars();
            let Some(text) = state.text.load() else { return; };
            let marked: bool = msg_send![&*text, hasMarkedText];
            if !text.isEditable() || marked { return; }
            let ok = with_text_model(&text, |source| fingerprint_for(source) == state.fingerprint.get());
            if !ok { return; }
            let index = self.indexOfSelectedItem() as usize;
            let language = CODE_LANGUAGES.get(index).map(|(id, _)| *id).unwrap_or(&state.language);
            let selection: NSRange = msg_send![&*text, selectedRange];
            let range = state.range.get();
            if text.string().substringWithRange(range).to_string() != language {
                let delta = language.encode_utf16().count() as isize - range.length as isize;
                let moved = |at: usize| {
                    if at < range.location {
                        at
                    } else if at >= range.location + range.length {
                        at.saturating_add_signed(delta)
                    } else {
                        range.location
                    }
                };
                text.breakUndoCoalescing();
                own_insert(&text, language, range);
                let start = moved(selection.location);
                text.setSelectedRange(NSRange::new(start, moved(selection.location + selection.length) - start));
                text.breakUndoCoalescing();
            }
            if let Some(window) = text.window() { window.makeFirstResponder(Some(&text)); }
        }}
    }
);

include!("note_insert_menu.rs");

struct BlockCache {
    edit_generation: u64,
    utf16_len: usize,
    fingerprint: u64,
    width: f64,
    laid_out_bounds: Option<NSRect>,
    note: std::rc::Rc<Vec<note_blocks::Block>>,
    boxes: Vec<Option<BlockBox>>,
}

#[derive(Default)]
struct EditorState {
    create_diagram: std::cell::Cell<Option<fn()>>,
    open_web_link: std::cell::Cell<Option<fn(&NSURL) -> bool>>,
    selected_image: std::cell::Cell<Option<usize>>,
    pasting: std::cell::Cell<bool>,
    base_directory: RefCell<Option<PathBuf>>,
    code_panels: RefCell<Vec<NSRect>>,
    line_numbers: RefCell<Vec<(String, NSPoint)>>,
    list_labels: RefCell<Vec<(String, NSPoint, f64)>>,
    quote_bars: RefCell<Vec<NSRect>>,
    image_drop_line: std::cell::Cell<Option<f64>>,
    rule_bars: RefCell<Vec<NSRect>>,
    sides: RefCell<Vec<SideText>>,
    /// Blocks and outlines for the current generation & layout, measured on first use.
    block_cache: RefCell<Option<BlockCache>>,
    /// Source fingerprint and byte ranges of the selected blocks.
    selected_blocks: RefCell<(u64, Vec<Range<usize>>)>,
    /// Start bytes of the block the selection began at and of the one it was
    /// last taken to (see block_keys.rs).
    block_span: std::cell::Cell<Option<(usize, usize)>>,
    block_marks: RefCell<Vec<NSRect>>,
    block_marquee: std::cell::Cell<Option<NSRect>>,
    marquee: RefCell<Option<BlockMarquee>>,
    block_drop: std::cell::Cell<Option<NSRect>>,
    /// What the last finished styling pass saw.
    rendered: std::cell::Cell<Option<RenderKey>>,
    /// When text was last inserted, to start a new undo step after a pause.
    typed_at: std::cell::Cell<Option<std::time::Instant>>,
    /// The hidden syntax the last styling pass found, with generation,
    /// fingerprint and length of the text it belongs to.
    structure: RefCell<Option<(u64, usize, std::rc::Rc<hidden_atoms::Structure>)>>,
    /// What is moving the caret right now: a key command or the pointer.
    motion: std::cell::Cell<Option<hidden_atoms::Motion>>,
    /// A composition is being started or continued by the input method.
    composing: std::cell::Cell<bool>,
    /// What the last pass during a composition placed its drawings for: the
    /// text, its length and the width.
    composed: std::cell::Cell<Option<(u64, usize, f64)>>,
    /// The pass is looking again because a gate asked it to.
    refreshing: std::cell::Cell<bool>,
    /// The attachment that ends the note and the room below it, when the
    /// last pass took the height of the empty caret line out of that room.
    end_room: std::cell::Cell<Option<(NSRange, f64)>>,
    /// A format asked for with only a caret, for the text typed next.
    pending_format: RefCell<Option<PendingFormat>>,
    /// Where the line of `***` or `___` that is being typed starts.
    typing_rule: std::cell::Cell<Option<usize>>,
    /// What the editor made of the last keys (see typing_feel.rs).
    converted: RefCell<Option<Converted>>,
    /// The caret and the length of the note where a conversion was taken
    /// back: what stands there stays as typed.
    kept_literal: std::cell::Cell<Option<(usize, usize)>>,
    /// The closers the editor wrote with their openers.
    pairs: RefCell<Vec<Pair>>,
    /// The paste under way writes the clipboard as it is.
    plain_paste: std::cell::Cell<bool>,
    /// Where the `/` of the open menu stands (see quick_tools.rs), and where
    /// one that is being typed will.
    slash: std::cell::Cell<Option<usize>>,
    slash_wanted: std::cell::Cell<Option<usize>>,
    /// The note is shown as its Markdown source: nothing hidden, nothing
    /// drawn over it, and the writing commands stand aside.
    raw: std::cell::Cell<bool>,
    /// The inline links the last pass found, with the fingerprint and the
    /// length of the text they belong to.
    links: RefCell<(u64, usize, Vec<LinkSource>)>,
    /// Monotonic edit counter incremented on every text/mode mutation.
    edit_generation: std::cell::Cell<u64>,
    dirty_flag: std::cell::Cell<bool>,
    storage_bumped_gen: std::cell::Cell<bool>,
    /// Union of characters replaced since styling, in current UTF-16 units.
    /// Preserved delimiters can have new attributes even at identical bytes.
    storage_edit: std::cell::Cell<Option<NSRange>>,
    /// Defers width-triggered restyling while sidebar animation / divider drag / live resize runs.
    defer_restyle: std::cell::Cell<bool>,
    /// Last text-container bounds laid out for viewport overlays.
    laid_out_bounds: std::cell::Cell<Option<NSRect>>,
    /// A cell commit or a viewport change that must wait for the field editor.
    pending_table_layout: std::cell::Cell<bool>,
    /// Single-pass cached DocumentModel for current `(edit_generation, utf16_len, fingerprint)`.
    doc_model: RefCell<Option<std::rc::Rc<DocumentModel>>>,
    /// Model & key whose attributes are currently applied to `textStorage`.
    last_styled_model: RefCell<Option<std::rc::Rc<DocumentModel>>>,
    last_styled_key: std::cell::Cell<Option<RenderKey>>,
    /// A file can disappear or change size outside the edited paragraphs.
    /// Remember the link ordinal and reserved height, independent of offsets.
    image_layout: RefCell<Vec<ImageLayout>>,
    /// The previous pass left the writer's *** or ___ visible. Leaving
    /// that line can turn it into a rule far from the next character edit.
    visible_rule_marks: std::cell::Cell<bool>,
    end_attributes_touched: std::cell::Cell<bool>,
    /// Incremental per-block code highlight cache.
    code_highlights: RefCell<Vec<code_highlight::CachedCodeHighlight>>,
}
/// Everything a polling caller can change between two styling passes.
#[derive(Clone, Copy, PartialEq)]
struct RenderKey {
    edit_generation: u64,
    text: u64,
    length: usize,
    selection: (usize, usize),
    caret_at_end: bool,
    focused: bool,
    editable: bool,
    windowed: bool,
    width: f64,
    raw: bool,
}
define_class!(
    #[unsafe(super(NSTextView, NSText, NSView, NSResponder))]
    #[name = "StologyMarkdownEditor"]
    #[thread_kind = MainThreadOnly]
    #[ivars = EditorState]
    struct MarkdownEditor;
    // Each entry point runs under `guarded`: AppKit calls these straight from
    // its event loop, and a panic that unwound into it would end the app.
    impl MarkdownEditor {
        #[unsafe(method(setString:))]
        fn set_document_text(&self, value: &NSString) { guarded((), || unsafe {
            self.ivars().selected_image.set(None);
            self.reset_typing_context();
            // Another note: nothing of the last one stays selected.
            self.clear_block_selection();
            let _: () = msg_send![super(self), setString:value];
            if !self.ivars().storage_bumped_gen.replace(false) {
                self.bump_edit_generation();
            }
            self.ivars().last_styled_model.borrow_mut().take();
            self.ivars().last_styled_key.set(None);
            self.ivars().image_layout.borrow_mut().clear();
            self.ivars().laid_out_bounds.set(None);
            self.ivars().pending_table_layout.set(false);
            self.ivars().code_highlights.borrow_mut().clear();
            self.ivars().end_attributes_touched.set(false);
        })}
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, value: &AnyObject, range: NSRange) {
            guarded((), || unsafe { self.on_insert_text(value, range) })
        }
        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_image_safe_marked_text(&self, value: &AnyObject, selected: NSRange, range: NSRange) {
            guarded((), || unsafe {
                let was_composing: bool = msg_send![self, hasMarkedText];
                let before_rect = self.on_marked_text(value, selected, range);
                if !self.ivars().storage_bumped_gen.replace(false) {
                    self.bump_edit_generation();
                }
                let marked: bool = msg_send![self, hasMarkedText];
                if marked && !self.raw() {
                    // Preserve Hangul composition: skip pulldown_cmark, highlight_markdown,
                    // textStorage styling, and InlineImage/InlineTable churn. Shift overlays
                    // below the marked line if its height/wrap changed.
                    if let (Some(before), Some(after)) = (before_rect, self.marked_line_rect_after()) {
                        let before_bottom = before.origin.y + before.size.height;
                        let after_bottom = after.origin.y + after.size.height;
                        let dy = after_bottom - before_bottom;
                        if dy.abs() > 0.25 {
                            self.shift_overlays_for_marked_line(before.origin.y, before_bottom, dy);
                        }
                    }
                } else if was_composing && !marked && !self.raw() {
                    layout_markdown(self, None, None);
                }
                // The `/` menu lists by the syllable as it is composed.
                self.slash_follow();
            })
        }
        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            guarded((), || unsafe {
                let was_marked: bool = msg_send![self, hasMarkedText];
                let _: () = msg_send![super(self), unmarkText];
                if was_marked {
                    self.bump_edit_generation();
                    if !self.raw() && !self.ivars().defer_restyle.get() && STYLING.with(|d| d.get() == 0) {
                        let base = self.ivars().base_directory.borrow().clone();
                        style_with_base(self, base.as_deref());
                        self.settle_caret();
                    }
                }
            })
        }
        // A pass draws for one width. The window, a sidebar or the browser
        // pane changes it: the note is drawn for the new width at once, not
        // at the next tick of the timer, so boxes, panels and tables never
        // stand where the lines were.
        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) { guarded((), || unsafe {
            // A note that reaches the foot of its window has room under its
            // last line: the writer scrolls that line up from the edge, and
            // typing there keeps it up (see `keep_caret_off_the_floor`).
            let mut size = size;
            if let Some(manager) = self.textLayoutManager() {
                let written = manager.usageBoundsForTextContainer();
                let foot = written.origin.y + written.size.height + 2.0 * self.textContainerInset().height;
                size.height = size.height.max(foot + NOTE_END_ROOM);
            }
            let _: () = msg_send![super(self), setFrameSize:size];
            let deferred = self.ivars().defer_restyle.get() || self.inLiveResize();
            let stale = !deferred && self.ivars().rendered.get().is_some_and(|key| key.width != self.bounds().size.width);
            if stale && STYLING.with(|depth| depth.get() == 0) {
                layout_markdown(self, None, None);
            }
        })}
        #[unsafe(method(performKeyEquivalent:))]
        fn perform_key_equivalent(&self, event: &NSEvent) -> bool {
            guarded(false, || unsafe { self.on_key_equivalent(event) })
        }
        #[unsafe(method(expandSelection:))]
        fn expand_selection(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe {
            expand_selection(self);
        })}
        #[unsafe(method(validateUserInterfaceItem:))]
        fn validate_image_paste(&self, item: &AnyObject) -> bool {
            guarded(false, || unsafe { self.on_validate(item) })
        }
        #[unsafe(method(paste:))]
        fn paste(&self, sender: Option<&AnyObject>) {
            self.ivars().pasting.set(true);
            guarded((), || unsafe {
                // What is pasted follows the syllable being composed.
                if self.isEditable() { commit_composition(self); }
                // Selected blocks give way to the clipboard, and copied
                // blocks come back as blocks.
                if self.paste_blocks(self.ivars().plain_paste.get()) { return; }
                let linked = !self.ivars().plain_paste.get() && self.paste_link();
                if !linked && !image_edit::paste(self) { let _: () = msg_send![super(self), paste:sender]; }
            });
            self.ivars().pasting.set(false);
        }
        // "그대로 붙여넣기": the clipboard as it is, an address over selected
        // words too.
        #[unsafe(method(pasteAsPlainText:))]
        fn paste_as_plain_text(&self, sender: Option<&AnyObject>) {
            self.ivars().plain_paste.set(true);
            let _: () = unsafe { msg_send![self, paste:sender] };
            self.ivars().plain_paste.set(false);
        }
        #[unsafe(method(menuForEvent:))]
        fn menu_for_event(&self, _event: &NSEvent) -> *mut NSMenu { guarded(std::ptr::null_mut(), || unsafe {
            self.note_insert_menu().map_or(std::ptr::null_mut(), Retained::autorelease_return)
        })}
        #[unsafe(method(rightMouseDown:))]
        fn note_right_mouse_down(&self, event: &NSEvent) { guarded((), || unsafe {
            // NSTextView can select the word under a secondary click. Keep the writing caret.
            if let Some(menu) = self.note_insert_menu() {
                NSMenu::popUpContextMenu_withEvent_forView(&menu, event, self);
            }
        })}
        #[unsafe(method(formatFromBar:))]
        fn format_from_bar_action(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            self.format_from_bar(sender);
        })}
        // The menu and the bar belong to a note that is being written in.
        #[unsafe(method(resignFirstResponder))]
        fn resign_first_responder(&self) -> bool { guarded(true, || unsafe {
            let resigned: bool = msg_send![super(self), resignFirstResponder];
            if resigned {
                self.slash_close();
                if let Some(bar) = self.format_bar() { bar.setHidden(true); }
            }
            resigned
        })}
        #[unsafe(method(insertNoteCode:))]
        fn insert_note_code(&self, _: Option<&AnyObject>) { guarded((), || unsafe {
            let selection: NSRange = msg_send![self, selectedRange];
            insert_note_block(self, selection, "```text\n\n```\n", "```text\n".len());
        })}
        #[unsafe(method(insertNoteTable:))]
        fn insert_note_table(&self, _: Option<&AnyObject>) { guarded((), || unsafe {
            let selection: NSRange = msg_send![self, selectedRange];
            insert_note_block(self, selection, EMPTY_NOTE_TABLE, EMPTY_NOTE_TABLE.len());
        })}
        #[unsafe(method(phonePhoto:))]
        fn phone_photo(&self, _: Option<&AnyObject>) { phone_photo_toggle(); }
        #[unsafe(method(createNoteDiagram:))]
        fn create_note_diagram(&self, _: Option<&AnyObject>) {
            if let Some(create) = self.ivars().create_diagram.get() { create(); }
        }
        #[unsafe(method(selectAll:))]
        fn select_all(&self, sender: Option<&AnyObject>) {
            guarded((), || unsafe {
                if self.raw() { let _: () = msg_send![super(self), selectAll:sender]; } else { self.on_select_all(sender) }
            })
        }
        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            guarded((), || unsafe {
                if self.raw() { let _: () = msg_send![super(self), keyDown:event]; } else { self.on_key_down(event) }
            })
        }
        #[unsafe(method(accessibilityChildren))]
        fn accessibility_children(&self) -> *mut objc2_foundation::NSArray<NSView> {
            // The link box stays among the views while it is put away; it is not read out then.
            let read_out: Vec<Retained<NSView>> = self.subviews().into_iter().filter(|view| !put_away_box(view)).collect();
            Retained::autorelease_return(objc2_foundation::NSArray::from_retained_slice(&read_out))
        }
        // Where the caret stops is decided in `on_select`, for every key
        // alike. Only this is left to the arrows: collapsing a selection
        // puts the caret outside the marks at that end.
        #[unsafe(method(moveLeft:))]
        fn move_left(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            let before: NSRange = msg_send![self, selectedRange];
            {
                let _moving = Moving::begin(&self.ivars().motion, hidden_atoms::Motion::Char);
                let _: () = msg_send![super(self), moveLeft:sender];
            }
            if !self.raw() { settle_inline_selection(self, before, true); }
        })}
        #[unsafe(method(moveRight:))]
        fn move_right(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            let before: NSRange = msg_send![self, selectedRange];
            {
                let _moving = Moving::begin(&self.ivars().motion, hidden_atoms::Motion::Char);
                let _: () = msg_send![super(self), moveRight:sender];
            }
            if !self.raw() { settle_inline_selection(self, before, false); }
        })}
        #[unsafe(method(setSelectedRanges:affinity:stillSelecting:))]
        fn set_selected_ranges(&self, ranges: &objc2_foundation::NSArray<objc2_foundation::NSValue>, affinity: NSSelectionAffinity, selecting: bool) {
            guarded((), || unsafe {
                // Selected blocks are the selection only while the text keeps
                // the caret it had. A place the app jumps to, a search result
                // or a heading, is the selection from then on: what is typed
                // next goes there and replaces no block.
                if !OwnEdit::active() && !self.ivars().selected_blocks.borrow().1.is_empty() {
                    let held: Vec<NSRange> = self.selectedRanges().iter().map(|value| value.rangeValue()).collect();
                    if !ranges.iter().map(|value| value.rangeValue()).eq(held) {
                        self.clear_block_selection();
                    }
                }
                self.on_select(ranges, affinity, selecting);
                if self.ivars().converted.borrow().is_some() || self.ivars().kept_literal.get().is_some() {
                    let caret: NSRange = msg_send![self, selectedRange];
                    let left = |at| caret.length != 0 || caret.location != at;
                    if self.ivars().converted.borrow().as_ref().is_some_and(|c| left(c.at)) {
                        self.ivars().converted.take();
                    }
                    if self.ivars().kept_literal.get().is_some_and(|(at, _)| left(at)) {
                        self.ivars().kept_literal.set(None);
                    }
                }
                // A pair the caret has left is the writer's own text.
                self.live_pairs();
                // What is typed next looks like the place the caret came to,
                // from this moment and not from the next styling pass on.
                let marked: bool = msg_send![self, hasMarkedText];
                if marked {
                    return;
                }
                if self.raw() {
                    follow_raw_typing_attributes(self);
                } else {
                    self.keep_pending_format();
                    follow_typing_attributes(self);
                    self.follow_link();
                }
                self.slash_follow();
                self.format_bar_follow(selecting);
            })
        }
        #[unsafe(method(shouldChangeTextInRanges:replacementStrings:))]
        fn should_change_text(&self, ranges: Option<&objc2_foundation::NSArray<objc2_foundation::NSValue>>, texts: Option<&objc2_foundation::NSArray<NSString>>) -> bool {
            guarded(false, || unsafe {
                self.plan_side_count(ranges, texts);
                let allowed = self.on_change(ranges, texts);
                if !allowed {
                    drop_unmade_side_plan();
                }
                allowed
            })
        }
        #[unsafe(method(doCommandBySelector:))]
        fn do_command(&self, command: objc2::runtime::Sel) { guarded((), || unsafe {
            // The keys of an open `/` menu are the menu's.
            if self.slash_command(command) { return; }
            let _moving = motion_of(command).map(|by| Moving::begin(&self.ivars().motion, by));
            let _: () = msg_send![super(self), doCommandBySelector:command];
        })}
        #[unsafe(method(moveToEndOfDocument:))]
        fn move_document_end(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            let marked: bool = msg_send![self, hasMarkedText];
            if !self.raw() && !marked {
                self.measure_attachments_for_jump();
            }
            let attachment = !self.raw() && self.ends_with_rendered_attachment();
            let _: () = msg_send![super(self), moveToEndOfDocument:sender];
            if attachment {
                self.open_writing_line_after_attachment();
            }
        })}
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            guarded((), || unsafe {
                if self.raw() { let _: () = msg_send![super(self), mouseDown:event]; } else { self.on_mouse_down(event) }
            })
        }
        #[unsafe(method(clickedOnLink:atIndex:))]
        fn clicked_on_link(&self, link: &AnyObject, index: usize) {
            guarded((), || unsafe { self.on_link_click(link, index) })
        }
        // Picture files dragged in from outside the app.
        #[unsafe(method(acceptableDragTypes))]
        fn drag_types(&self) -> *mut objc2_foundation::NSArray<NSString> { guarded(std::ptr::null_mut(), || unsafe {
            let known: Retained<objc2_foundation::NSArray<NSString>> = msg_send![super(self), acceptableDragTypes];
            let mut types = known.to_vec();
            types.push(NSString::from_str("public.file-url"));
            Retained::autorelease_return(objc2_foundation::NSArray::from_retained_slice(&types))
        })}
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &AnyObject) -> NSDragOperation { guarded(NSDragOperation::None, || unsafe {
            match self.dragged_files(sender) {
                Some(pictures) => if pictures { NSDragOperation::Copy } else { NSDragOperation::None },
                None => msg_send![super(self), draggingEntered:sender],
            }
        })}
        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &AnyObject) -> NSDragOperation { guarded(NSDragOperation::None, || unsafe {
            match self.dragged_files(sender) {
                Some(pictures) => if pictures { NSDragOperation::Copy } else { NSDragOperation::None },
                None => msg_send![super(self), draggingUpdated:sender],
            }
        })}
        #[unsafe(method(performDragOperation:))]
        fn perform_drag(&self, sender: &AnyObject) -> bool { guarded(false, || unsafe {
            match self.dragged_files(sender) {
                Some(true) => {
                    let board: Retained<NSPasteboard> = msg_send![sender, draggingPasteboard];
                    let point: NSPoint = msg_send![sender, draggingLocation];
                    let index: usize = msg_send![self, characterIndexForInsertionAtPoint: self.convertPoint_fromView(point, None)];
                    image_edit::drop_pictures(self, &board, index)
                }
                Some(false) => false,
                None => msg_send![super(self), performDragOperation:sender],
            }
        })}
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) { guarded((), || unsafe {
            if !self.continue_block_marquee(event) { let _: () = msg_send![super(self), mouseDragged:event]; }
        })}
        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) { guarded((), || unsafe {
            match self.finish_block_marquee() {
                // The pointer never moved: replay the press as an ordinary
                // click, with this release for the text view's own tracking.
                Some(Some(down)) => {
                    if let Some(window) = self.window() { window.postEvent_atStart(event, true); }
                    self.click(&down);
                }
                Some(None) => {}
                None => { let _: () = msg_send![super(self), mouseUp:event]; }
            }
        })}
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) { guarded((), || unsafe {
            let _: () = msg_send![super(self), mouseMoved:event];
            if !self.raw() { self.hover_block(Some(self.convertPoint_fromView(event.locationInWindow(), None))); }
        })}
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, event: &NSEvent) { guarded((), || unsafe {
            let _: () = msg_send![super(self), mouseExited:event];
            self.hover_block(None);
        })}
        #[unsafe(method(copy:))]
        fn copy_blocks(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.copy_selected_blocks() { return; }
            if let Some(image) = image_edit::selected_picture(self) {
                image_edit::copy_picture(&image);
                return;
            }
            let _: () = msg_send![super(self), copy:sender];
        })}
        #[unsafe(method(cut:))]
        fn cut_blocks(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.copy_selected_blocks() { self.delete_selected_blocks(); } else { let _: () = msg_send![super(self), cut:sender]; }
        })}
        // Selected blocks hold the selection: no caret blinks beside them.
        #[unsafe(method(shouldDrawInsertionPoint))]
        fn should_draw_insertion_point(&self) -> bool { guarded(true, || unsafe {
            self.ivars().selected_blocks.borrow().1.is_empty() && msg_send![super(self), shouldDrawInsertionPoint]
        })}
        #[unsafe(method(deleteSelectedBlocks:))]
        fn delete_blocks(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { self.delete_selected_blocks(); }) }
        #[unsafe(method(drawViewBackgroundInRect:))]
        fn draw_background(&self, rect: NSRect) { guarded((), || unsafe {
            let _: () = msg_send![super(self), drawViewBackgroundInRect:rect];
            self.draw_block_marks();
            crate::theme::editor_code_bg().setFill();
            for frame in self.ivars().code_panels.borrow().iter() {
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(*frame, 10.0, 10.0).fill();
            }
            if let Some(y) = self.ivars().image_drop_line.get() {
                crate::theme::accent().setFill();
                NSBezierPath::bezierPathWithRect(NSRect::new(NSPoint::new(EDITOR_INSET, y), NSSize::new(self.bounds().size.width - 2. * EDITOR_INSET, 2.))).fill();
            }
            // Rules, code line numbers, list labels and quote bars are drawn by
            // MarkOverlay so the selection highlight, painted above this
            // background, cannot hide them.
        })}
        #[unsafe(method(didChangeText))]
        fn did_change_text(&self) { guarded((), || unsafe {
            self.ivars().selected_image.set(None);
            // Writing puts the handle away until the pointer moves again.
            if let Some(handle) = self.subviews().into_iter().find_map(|v| v.downcast::<BlockHandle>().ok()) { handle.setHidden(true); }
            let _: () = msg_send![super(self), didChangeText];
            if !self.ivars().storage_bumped_gen.replace(false) {
                self.bump_edit_generation();
            }
            SIDE_PLAN.with(|plan| if let Some(plan) = plan.borrow_mut().as_mut() { plan.changed = true; });
            let base = self.ivars().base_directory.borrow().clone();
            style_with_base(self, base.as_deref());
            if !self.raw() { self.settle_caret(); }
            self.keep_caret_off_the_floor();
            self.slash_follow();
            self.format_bar_follow(false);
        })}
        #[unsafe(method(stologyStorageEdited:))]
        fn storage_edited(&self, _notification: &objc2_foundation::NSNotification) {
            guarded((), || unsafe {
                if let Some(storage) = self.textStorage() {
                    // NSTextStorageEditedCharacters = 2
                    let mask: usize = msg_send![&*storage, editedMask];
                    if (mask & 2) != 0 {
                        self.bump_edit_generation();
                        self.ivars().storage_bumped_gen.set(true);
                        let range: NSRange = msg_send![&*storage, editedRange];
                        let pending = &self.ivars().storage_edit;
                        pending.set(Some(pending.get().map_or(range, |old| {
                            let shift: isize = msg_send![&*storage, changeInLength];
                            let end = (old.location + old.length).saturating_add_signed(shift)
                                .max(range.location + range.length);
                            let start = old.location.min(range.location);
                            NSRange::new(start, end - start)
                        })));
                    }
                }
            })
        }
        #[unsafe(method(stologyViewportScrolled:))]
        fn viewport_scrolled(&self, _notification: &objc2_foundation::NSNotification) {
            guarded((), || unsafe {
                if STYLING.with(|d| d.get() > 0)
                    || self.raw()
                    || self.ivars().defer_restyle.get()
                    || self.inLiveResize()
                    || image_edit::interacting()
                {
                    return;
                }
                let marked: bool = msg_send![self, hasMarkedText];
                if marked {
                    return;
                }
                if !self.viewport_covered() {
                    let base = self.ivars().base_directory.borrow().clone();
                    layout_markdown(self, base.as_deref(), None);
                }
            })
        }
        // Undo and redo replace text without didChangeText, so overlays drawn
        // from the last styling pass (rules, panels) would otherwise stay stale.
        #[unsafe(method(stologyUndoChanged:))]
        fn undo_changed(&self, notification: &objc2_foundation::NSNotification) {
            guarded((), || unsafe { self.on_undo_changed(notification) })
        }
        #[unsafe(method(stologySettleRule:))]
        fn settle_rule(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() { return; }
            if settle_rule_selection(self) {
                let base = self.ivars().base_directory.borrow().clone();
                style_with_base(self, base.as_deref());
            }
            self.settle_caret();
        })}
        #[unsafe(method(deleteForward:))]
        fn delete_forward(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() { let _: () = msg_send![super(self), deleteForward:sender]; return; }
            if image_edit::delete_selected_image(self) { return; }
            let _: ()=msg_send![super(self),deleteForward:sender];
        })}
        #[unsafe(method(deleteBackward:))]
        fn delete_backward(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() { let _: () = msg_send![super(self), deleteBackward:sender]; return; }
            if image_edit::delete_selected_image(self) { return; }
            let marked: bool = msg_send![self, hasMarkedText];
            if !marked && self.isEditable() && (self.revert_conversion() || self.delete_pair()) { return; }
            // A line of `***` still being typed is text: one key, one mark.
            let typing_rule = !marked
                && self.ivars().typing_rule.get().is_some()
                && self.rule_being_typed(&self.document_model().source).is_some();
            if typing_rule || (!input_command(self, markdown_input::Command::Backspace) && !self.delete_drawn_above() && !heading_backspace(self) && !inline_backspace(self,inline_syntax)) {
                let _: () = msg_send![super(self), deleteBackward:sender];
            }
        })}
        #[unsafe(method(insertNewline:))]
        fn insert_newline(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            // Each paragraph is its own undo step.
            let marked: bool = msg_send![self, hasMarkedText];
            if !marked { self.breakUndoCoalescing(); }
            if self.raw() || !(self.leave_side_column() || empty_heading_enter(self) || input_command(self, markdown_input::Command::Enter)) {
                let _: () = msg_send![super(self), insertNewline:sender];
            }
        })}
        #[unsafe(method(insertLineBreak:))]
        fn insert_line_break(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() || !input_command(self, markdown_input::Command::ShiftEnter) {
                let _: () = msg_send![super(self), insertLineBreak:sender];
            }
        })}
        #[unsafe(method(insertTab:))]
        fn insert_tab(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() || !(input_command(self, markdown_input::Command::Tab) || self.tab_before_paragraph()) {
                let _: () = msg_send![super(self), insertTab:sender];
            }
        })}
        #[unsafe(method(insertBacktab:))]
        fn insert_backtab(&self, sender: Option<&AnyObject>) { guarded((), || unsafe {
            if self.raw() || !input_command(self, markdown_input::Command::BackTab) {
                let _: () = msg_send![super(self), insertBacktab:sender];
            }
        })}
    }
);

impl MarkdownEditor {
    unsafe fn viewport_covered(&self) -> bool {
        let visible = self.visibleRect();
        if visible.size.height <= 0.0 {
            return true;
        }
        let top = visible.origin.y - self.textContainerOrigin().y;
        self.ivars().laid_out_bounds.get().is_some_and(|bounds| {
            top.max(0.0) >= bounds.origin.y
                && top + visible.size.height <= bounds.origin.y + bounds.size.height
        })
    }

    /// Transient commands belong to a single note and editing mode. The next
    /// note can have the same length and caret position as this one.
    unsafe fn reset_typing_context(&self) {
        self.ivars().typed_at.set(None);
        self.ivars().typing_rule.set(None);
        self.ivars().pending_format.take();
        self.ivars().pairs.borrow_mut().clear();
        self.ivars().converted.take();
        self.ivars().kept_literal.set(None);
        self.ivars().slash_wanted.set(None);
        self.slash_close();
    }

    /// The note is shown as its Markdown source.
    fn raw(&self) -> bool {
        self.ivars().raw.get()
    }

    /// TextKit estimates unvisited image and table anchors as ordinary
    /// lines. On an explicit jump to the end, account for their actual
    /// heights before scrolling. Leave unrelated paragraphs lazy.
    unsafe fn measure_attachments_for_jump(&self) {
        let model = self.document_model();
        let ast = model.ast();
        if ast.images.is_empty() && ast.tables.is_empty() {
            return;
        }
        let Some(manager) = self.textLayoutManager() else { return };
        let Some(content) = manager.textContentManager() else { return };
        for at in ast.images.iter().map(|image| image.bytes.start)
            .chain(ast.tables.iter().map(|table| table.bytes.start))
        {
            ensure_utf16_range_layout(&manager, &content, NSRange::new(model.offsets.utf16_offset(at), 1));
        }
        self.setFrameSize(self.frame().size);
    }

    /// A drag of files from outside the app: `Some(true)` when they are
    /// pictures a note that can be written in takes, `Some(false)` for other
    /// files, which a note does not take, and `None` for a drag of text.
    unsafe fn dragged_files(&self, sender: &AnyObject) -> Option<bool> {
        let board: Retained<NSPasteboard> = msg_send![sender, draggingPasteboard];
        let files = objc2_foundation::NSArray::from_retained_slice(&[NSString::from_str("public.file-url")]);
        board.availableTypeFromArray(&files)?;
        Some(self.isEditable() && image_edit::has_picture_path(&board))
    }

    unsafe fn click(&self, event: &NSEvent) {
        if self.place_block_caret(event) { return; }
        let _moving = Moving::begin(&self.ivars().motion, hidden_atoms::Motion::Point);
        let _: () = msg_send![super(self), mouseDown:event];
    }

    /// Undo follows the writing. A pause, the end of a sentence and Enter
    /// each start a new step, so one ⌘Z takes back the last thought and not
    /// everything written since the caret last moved. A composition is never
    /// split: its steps and its commit are one edit.
    unsafe fn typing_resumes(&self, composing: bool) {
        let now = std::time::Instant::now();
        let paused = self.ivars().typed_at.replace(Some(now)).is_some_and(|at| now.duration_since(at) > UNDO_PAUSE);
        if paused && !composing {
            self.breakUndoCoalescing();
        }
    }

    unsafe fn on_insert_text(&self, value: &AnyObject, range: NSRange) {
        // A command of the editor writes complete Markdown: nothing typed.
        if OwnEdit::active() {
            let _: () = msg_send![super(self), insertText:value, replacementRange:range];
            return;
        }
        let is_string: bool = msg_send![value, isKindOfClass:NSString::class()];
        let marked: bool = msg_send![self, hasMarkedText];
        // Selected blocks are the selection: what is written, by a key, by
        // dictation or by the character palette, takes their place.
        let range = if !marked && self.open_line_for_blocks() { NSRange::new(usize::MAX, 0) } else { range };
        self.typing_resumes(marked);
        // The source is written as it is typed.
        if self.raw() {
            let _: () = msg_send![super(self), insertText:value, replacementRange:range];
            return;
        }
        if is_string && self.isEditable() {
            if let Some((formats, join)) = self.take_pending_format() {
                let typed = (*(value as *const AnyObject as *const NSString)).to_string();
                if self.insert_formatted(&typed, range, marked, &formats, join.as_ref()) {
                    return;
                }
            }
        }
        if is_string && !marked && self.isEditable() {
            let value_string = &*(value as *const AnyObject as *const NSString);
            let selection: NSRange = msg_send![self, selectedRange];
            let effective = if range.location > self.string().length() { selection } else { range };
            let typed = value_string.to_string();
            if effective.length > 0 && effective == selection && !self.ivars().pasting.get() && self.wrap_selection(&typed, effective) {
                return;
            }
            if effective.length == 0 && effective == selection && !self.ivars().pasting.get() && self.type_over_closer(&typed) {
                return;
            }
            let model = self.document_model();
            let _guard = DocumentModelGuard::push(model.clone());
            let source: &str = &model.source;
            if effective.length == 0 && !typed.starts_with(['\n','\r','|']) {
                let at = byte_for_utf16(source, effective.location);
                if after_grid_line_in(source, &model.ast().tables, at) {
                    let replacement = format!("\n{typed}");
                    let _own = OwnEdit::begin();
                    let _: () = msg_send![super(self), insertText:&*NSString::from_str(&replacement), replacementRange:effective];
                    return;
                }
            }
            if effective.length == 0 && !self.ivars().pasting.get() {
                let caret = byte_for_utf16(source, effective.location);
                if let Some(edit) = markdown_input::typed_fence(source, caret, &typed) {
                    self.breakUndoCoalescing();
                    let _own = OwnEdit::begin();
                    let _: () = msg_send![super(self), insertText:&*NSString::from_str(&edit.replacement), replacementRange:utf16_range(source, edit.range)];
                    let written = self.document_model();
                    let caret_utf16 = written.offsets.utf16_offset(edit.caret.min(written.source.len()));
                    self.setSelectedRange(NSRange::new(caret_utf16, 0));
                    self.breakUndoCoalescing();
                    return;
                }
                if let Some(replacement) = smart_edit::typed_rule(source, caret, &typed) {
                    self.breakUndoCoalescing();
                    let _own = OwnEdit::begin();
                    let _: () = msg_send![super(self), insertText:&*NSString::from_str(replacement), replacementRange:effective];
                    self.breakUndoCoalescing();
                    return;
                }
                if let Some((replace, replacement)) = smart_edit::typed_arrow(source, caret, &typed) {
                    // An arrow grown out of an arrow goes back to all the
                    // keys: `↔` to `<->`, not to `←>`.
                    let location = utf16_offset(source, replace.start);
                    let earlier = self.last_conversion().filter(|earlier| earlier.written == utf16_range(source, replace.clone())).map(|earlier| earlier.typed);
                    let keys = format!("{}{typed}", earlier.unwrap_or_else(|| source[replace.clone()].to_owned()));
                    self.breakUndoCoalescing();
                    {
                        let _own = OwnEdit::begin();
                        let _: () = msg_send![super(self), insertText:&*NSString::from_str(replacement), replacementRange:utf16_range(source, replace)];
                    }
                    self.breakUndoCoalescing();
                    self.remember_conversion(NSRange::new(location, replacement.encode_utf16().count()), keys);
                    return;
                }
                if effective == selection && typed.chars().count() == 1 {
                    if self.typed_shorthand(source, caret, &typed) {
                        return;
                    }
                    if typed == " " && self.space_after_format(source, caret) {
                        return;
                    }
                    if self.open_pair(value, &typed, range) {
                        return;
                    }
                    self.note_rule_typed(source, caret, &typed);
                    self.note_slash_typed(source, caret, &typed);
                }
            }
            if typed == " " && effective.length == 0 {
                let caret = byte_for_utf16(source, effective.location);
                if !self.ivars().pasting.get() && !self.kept_as_typed() {
                    if let Some((range, replacement)) = smart_edit::arrow(source, caret) {
                        let keys = format!("{} ", &source[range.clone()]);
                        let location = utf16_offset(source, range.start);
                        self.breakUndoCoalescing();
                        {
                            let _own = OwnEdit::begin();
                            let _: () = msg_send![super(self), insertText:&*NSString::from_str(replacement), replacementRange:utf16_range(source, range)];
                        }
                        self.breakUndoCoalescing();
                        self.remember_conversion(NSRange::new(location, replacement.encode_utf16().count()), keys);
                        return;
                    }
                }
                // `"` and a space start a quote. A lone `|` does not: it is
                // how a table row begins.
                let start = source[..caret].rfind('\n').map_or(0, |n| n+1);
                if &source[start..caret] == "\""
                    && !spans(source).iter().any(|s| matches!(s.treatment, Treatment::CodeBlock | Treatment::Table) && s.bytes.start <= start && start < s.bytes.end) {
                    // The quote mark's own closer, written with it, goes too.
                    let end = caret + usize::from(self.closer_at_caret() && source[caret..].starts_with('"'));
                    let location = utf16_offset(source, start);
                    {
                        let _own = OwnEdit::begin();
                        let _: () = msg_send![super(self), insertText:&*NSString::from_str("> "), replacementRange:utf16_range(source, start..end)];
                    }
                    self.remember_conversion(NSRange::new(location, 2), "\" ".to_owned());
                    return;
                }
                if source[..caret].ends_with(['.', '!', '?', '。', '…']) {
                    let _: () = msg_send![super(self), insertText:value, replacementRange:range];
                    self.breakUndoCoalescing();
                    return;
                }
            }
        }
        let _: () = msg_send![super(self), insertText:value, replacementRange:range];
    }

    /// The formats waiting for text typed at this caret, if the caret and
    /// the note are still as they were when the formats were asked for. A
    /// syllable being composed there does not count as a change.
    unsafe fn pending_formats(&self) -> Option<Vec<Treatment>> {
        let pending = self.ivars().pending_format.borrow();
        let pending = pending.as_ref()?;
        let composing: bool = msg_send![self, hasMarkedText];
        let (at, length) = if composing {
            let marked: NSRange = msg_send![self, markedRange];
            (marked.location, self.string().length().saturating_sub(marked.length))
        } else {
            let selection: NSRange = msg_send![self, selectedRange];
            if selection.length != 0 {
                return None;
            }
            (selection.location, self.string().length())
        };
        (pending.at == at && pending.length == length).then(|| pending.formats.clone())
    }
    unsafe fn take_pending_format(&self) -> Option<(Vec<Treatment>, Option<Join>)> {
        let formats = self.pending_formats();
        let join = self.ivars().pending_format.replace(None).and_then(|pending| pending.join);
        formats.map(|formats| (formats, join))
    }
    /// The caret went elsewhere: the formats do not follow it.
    unsafe fn keep_pending_format(&self) {
        if self.pending_formats().is_none() {
            self.ivars().pending_format.replace(None);
        }
    }

    /// Text typed or committed by an input method where formats wait is
    /// written between their marks, and the caret stays inside them: what
    /// is typed after it goes on in the same formats.
    unsafe fn insert_formatted(&self, typed: &str, range: NSRange, composing: bool, formats: &[Treatment], join: Option<&Join>) -> bool {
        if typed.is_empty() || typed.contains(['\n', '\r']) {
            return false;
        }
        if let Some(join) = join {
            return self.insert_joined(typed, range, composing, formats, join);
        }
        let marks: Vec<(&str, &str)> = formats.iter().filter_map(format_marks).map(|marks| marks[0]).collect();
        let open: String = marks.iter().map(|(open, _)| *open).collect();
        let close: String = marks.iter().rev().map(|(_, close)| *close).collect();
        let start = if composing {
            let marked: NSRange = msg_send![self, markedRange];
            marked.location
        } else if range.location > self.string().length() {
            let selection: NSRange = msg_send![self, selectedRange];
            selection.location
        } else {
            range.location
        };
        let _own = OwnEdit::begin();
        self.breakUndoCoalescing();
        let _: () = msg_send![super(self), insertText:&*NSString::from_str(&format!("{open}{typed}{close}")), replacementRange:range];
        self.setSelectedRange(NSRange::new(start + open.encode_utf16().count() + typed.encode_utf16().count(), 0));
        true
    }

    unsafe fn on_marked_text(&self, value: &AnyObject, selected: NSRange, range: NSRange) -> Option<NSRect> {
        let composing: bool = msg_send![self, hasMarkedText];
        // A syllable begun over selected blocks is composed in their place.
        let range = if !composing && self.open_line_for_blocks() { NSRange::new(usize::MAX, 0) } else { range };
        self.typing_resumes(composing);
        if self.raw() {
            if !composing {
                self.restore_end_blank();
            }
            let _: () = msg_send![super(self), setMarkedText:value, selectedRange:selected, replacementRange:range];
            return None;
        }
        // The text of a composition is not the writer's yet. The gate looks
        // at where it starts and lets every step of it through.
        let compose = |range: NSRange| -> Option<NSRect> {
            if !composing {
                self.restore_end_room();
                self.restore_end_blank();
            }
            let before_rect = self.marked_line_rect_before(composing, range);
            let outer = self.ivars().composing.replace(true);
            let _: () = msg_send![super(self), setMarkedText:value, selectedRange:selected, replacementRange:range];
            self.ivars().composing.set(outer);
            before_rect
        };
        let at_caret = NSRange::new(usize::MAX, 0);
        if self.isEditable() && !composing {
            let selection: NSRange = msg_send![self, selectedRange];
            let effective = if range.location > self.string().length() { selection } else { range };
            let model = self.document_model();
            let _guard = DocumentModelGuard::push(model.clone());
            let source: &str = &model.source;
            if effective.length == 0 && after_grid_line_in(source, &model.ast().tables, byte_for_utf16(source, effective.location)) {
                self.insert_block_text(&NSString::from_str("\n"), effective);
                return compose(at_caret);
            }
            if self.settle_composition(effective) {
                return compose(at_caret);
            }
            // A syllable begun right behind formatted text would undo marks
            // that have to hug their text: they are written as tags first.
            let composed: Option<Retained<NSString>> = if msg_send![value, isKindOfClass:NSString::class()] {
                Some(Retained::retain(value as *const AnyObject as *mut NSString).unwrap())
            } else if msg_send![value, isKindOfClass:objc2_foundation::NSAttributedString::class()] {
                Some((*(value as *const AnyObject as *const objc2_foundation::NSAttributedString)).string())
            } else {
                None
            };
            if let Some(composed) = composed.filter(|_| effective.length == 0 && effective == selection) {
                if let Some((range, replacement, at)) = kept_by_tags(source, byte_for_utf16(source, effective.location), &composed.to_string()) {
                    let mut result = source.to_owned();
                    result.replace_range(range.clone(), &replacement);
                    {
                        let _own = OwnEdit::begin();
                        own_insert(self, &replacement, utf16_range(source, range));
                        self.setSelectedRange(NSRange::new(result[..at].encode_utf16().count(), 0));
                    }
                    return compose(at_caret);
                }
            }
        }
        compose(range)
    }

    unsafe fn marked_line_rect_before(&self, was_composing: bool, range: NSRange) -> Option<NSRect> {
        let string = self.string();
        let len = string.length();
        let loc = if was_composing {
            let marked: NSRange = msg_send![self, markedRange];
            marked.location
        } else if range.location <= len {
            range.location
        } else {
            let selection: NSRange = msg_send![self, selectedRange];
            selection.location
        };
        if len == 0 {
            return None;
        }
        // A caret after a trailing newline sits on TextKit 2's extraLineFragment;
        // clamping to `len - 1` would land inside the preceding paragraph's
        // fragment (e.g. a closing code fence or quote bar) and corrupt its height.
        if loc >= len && matches!(string.characterAtIndex(len - 1), 0x000A | 0x000D) {
            return None;
        }
        let target = loc.min(len - 1);
        laid_out_fragment_rect(self, target)
    }

    unsafe fn marked_line_rect_after(&self) -> Option<NSRect> {
        let marked: NSRange = msg_send![self, markedRange];
        let len = self.string().length();
        if len == 0 || marked.location == usize::MAX {
            return None;
        }
        if let Some(manager) = self.textLayoutManager() {
            if let Some(content) = manager.textContentManager() {
                let end = (marked.location + marked.length).min(len);
                ensure_utf16_range_layout(&manager, &content, NSRange::new(marked.location.min(len), end.saturating_sub(marked.location.min(len))));
            }
        }
        laid_out_fragment_rect(self, marked.location.min(len.saturating_sub(1)))
    }

    unsafe fn shift_overlays_for_marked_line(&self, before_top: f64, before_bottom: f64, dy: f64) {
        let threshold = before_bottom - 0.5;
        let ivars = self.ivars();
        for panel in ivars.code_panels.borrow_mut().iter_mut() {
            if panel.origin.y >= threshold {
                panel.origin.y += dy;
            } else if panel.origin.y <= before_top + 0.5 && panel.origin.y + panel.size.height >= threshold {
                panel.size.height = (panel.size.height + dy).max(20.0);
            }
        }
        for (_, point) in ivars.line_numbers.borrow_mut().iter_mut() {
            if point.y >= threshold {
                point.y += dy;
            }
        }
        for (_, point, _) in ivars.list_labels.borrow_mut().iter_mut() {
            if point.y >= threshold {
                point.y += dy;
            }
        }
        for bar in ivars.quote_bars.borrow_mut().iter_mut() {
            if bar.origin.y >= threshold {
                bar.origin.y += dy;
            } else if bar.origin.y <= before_top + 4.0 && bar.origin.y + bar.size.height >= threshold - 4.0 {
                bar.size.height = (bar.size.height + dy).max(20.0);
            }
        }
        for rule in ivars.rule_bars.borrow_mut().iter_mut() {
            if rule.origin.y >= threshold {
                rule.origin.y += dy;
            }
        }
        for child in self.subviews() {
            if child.isKindOfClass(InlineImage::class())
                || child.isKindOfClass(InlineTable::class())
                || child.isKindOfClass(TaskCheckbox::class())
                || child.isKindOfClass(CodeLanguageButton::class())
                || child.isKindOfClass(CodeCopyButton::class())
            {
                let origin = child.frame().origin;
                if origin.y >= threshold {
                    child.setFrameOrigin(NSPoint::new(origin.x, origin.y + dy));
                }
            }
        }
        ivars.block_cache.borrow_mut().take();
        self.setNeedsDisplay(true);
        mark_overlay(self).setNeedsDisplay(true);
    }

    fn bump_edit_generation(&self) {
        self.ivars().edit_generation.set(self.ivars().edit_generation.get().wrapping_add(1));
        self.ivars().dirty_flag.set(true);
        self.ivars().converted.take();
        self.ivars().kept_literal.set(None);
    }

    unsafe fn cached_source_if_valid(&self) -> Option<std::sync::Arc<String>> {
        let gen = self.ivars().edit_generation.get();
        let utf16_len = self.string().length();
        self.ivars().doc_model.borrow().as_ref().and_then(|m| {
            (m.edit_generation == gen && m.source_utf16_len == utf16_len).then(|| m.source.clone())
        })
    }

    unsafe fn document_model(&self) -> std::rc::Rc<DocumentModel> {
        let gen = self.ivars().edit_generation.get();
        let utf16_len = self.string().length();
        if let Some(cached) = self.ivars().doc_model.borrow().as_ref() {
            if cached.edit_generation == gen && cached.source_utf16_len == utf16_len {
                return cached.clone();
            }
        }
        let source = copy_text_utf8(self);
        let fp = fingerprint(&source);
        let prev_cloned = self.ivars().doc_model.borrow().clone();
        if let Some(prev) = prev_cloned {
            if prev.source_len == source.len() && prev.fingerprint == fp && *prev.source == source {
                let reused = std::rc::Rc::new(DocumentModel {
                    edit_generation: gen,
                    source_utf16_len: utf16_len,
                    source_len: prev.source_len,
                    fingerprint: fp,
                    source: prev.source.clone(),
                    offsets: prev.offsets.clone(),
                    trailing_blank_utf16: prev.trailing_blank_utf16,
                    ast: RefCell::new(prev.ast.borrow().clone()),
                });
                *self.ivars().doc_model.borrow_mut() = Some(reused.clone());
                return reused;
            }
        }
        let offsets = OffsetMap::new(&source);
        let trailing_blank_byte = trailing_blank_start(&source);
        let trailing_blank_utf16 = offsets.utf16_offset(trailing_blank_byte);
        let fresh = std::rc::Rc::new(DocumentModel {
            edit_generation: gen,
            source_utf16_len: utf16_len,
            source_len: source.len(),
            fingerprint: fp,
            source: std::sync::Arc::new(source),
            offsets,
            trailing_blank_utf16,
            ast: RefCell::new(None),
        });
        *self.ivars().doc_model.borrow_mut() = Some(fresh.clone());
        fresh
    }

    /// The room below an attachment that ends the note is shortened by the
    /// height of the empty caret line (see `render_markdown`). Text an input
    /// method composes there is a line of its own, below the full room.
    unsafe fn restore_end_room(&self) {
        let Some((anchor, spacing)) = self.ivars().end_room.take() else { return };
        let Some(storage) = self.textStorage() else { return };
        let selection: NSRange = msg_send![self, selectedRange];
        if selection.location != storage.length() || anchor.location + anchor.length > storage.length() {
            return;
        }
        self.ivars().end_attributes_touched.set(true);
        let _pause = UndoPause::new(self);
        style_anchor(&storage, anchor, spacing);
    }

    /// The blank line that ends the note stands lower for a caret on the
    /// empty line below it (see `settle_end_blank` and `settle_lone_blank`).
    /// Text an input method composes on that last line is a paragraph of
    /// its own: the blank line takes its row again first, and the text
    /// stands a row below it, where the caret was.
    unsafe fn restore_end_blank(&self) {
        let Some(storage) = self.textStorage() else { return };
        let string = self.string();
        let of_text = if self.raw() { raw_paragraph() } else { body_paragraph() };
        settle_lone_blank(self, &string, &of_text, false);
        let _pause = UndoPause::new(self);
        if end_blank(&storage, &string, &of_text).is_some() {
            self.ivars().end_attributes_touched.set(true);
        }
        settle_end_blank(&storage, &string, &of_text, false);
    }

    unsafe fn on_key_equivalent(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags();
        if event.keyCode() == 2 && flags.contains(NSEventModifierFlags::Command | NSEventModifierFlags::Shift)
            && !flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option)
            && self.isEditable() && !self.raw() && editor_focused(self) {
            if let Some(create) = self.ivars().create_diagram.get() {
                commit_composition(self);
                create();
                return true;
            }
        }
        // A key equivalent is offered to every view in the window. Shortcuts
        // that edit the note act only while the note has the keyboard, so ⌘B
        // in the question box or a table cell cannot change the body.
        if editor_focused(self) && !self.raw() && (table_shortcut(self, event) || selection_shortcut(self, event) || self.block_shortcut(event) || self.format_selected_blocks(event) || formatting_shortcut(self, event)) {
            return true;
        }
        msg_send![super(self), performKeyEquivalent:event]
    }

    unsafe fn on_validate(&self, item: &AnyObject) -> bool {
        let action: Option<objc2::runtime::Sel>=msg_send![item,action];
        if action==Some(sel!(expandSelection:)) {
            self.isSelectable()
        } else if action==Some(sel!(paste:)) && image_edit::has_clipboard_image() {
            self.isEditable()
        } else if action == Some(sel!(copy:)) && image_edit::selected_picture(self).is_some() {
            true
        } else if (action==Some(sel!(copy:)) || action==Some(sel!(cut:))) && !self.ivars().selected_blocks.borrow().1.is_empty() {
            true
        } else { msg_send![super(self),validateUserInterfaceItem:item] }
    }

    /// ⌘A. Inside a code block the first press takes the code and the next
    /// one the note; everywhere else it takes the note at once: every block
    /// of it, pictures and tables with the text.
    unsafe fn on_select_all(&self, sender: Option<&AnyObject>) {
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        let writing = self.ivars().selected_blocks.borrow().1.is_empty();
        if !marked && writing && self.selectedRanges().count() == 1 {
            if let Some(body) = code_selection(&self.document_model(), selection).filter(|body| *body != selection) {
                self.setSelectedRange(body);
                return;
            }
        }
        if !self.select_all_blocks() {
            let _: () = msg_send![super(self), selectAll:sender];
        }
    }

    unsafe fn on_key_down(&self, event: &NSEvent) {
        if self.block_selection_key(event) { return; }
        let pictured = self.ivars().selected_image.get().is_some();
        if matches!(event.keyCode(), 51 | 117)
            && !event.modifierFlags().intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Option | NSEventModifierFlags::Control)
            && image_edit::delete_selected_image(self) { return; }
        image_edit::select_image(self, None);
        // Escape puts an open `/` menu away. A syllable being composed is
        // the input method's to cancel first.
        if event.keyCode() == 53 && self.slash_open() {
            let marked: bool = msg_send![self, hasMarkedText];
            if !marked { self.slash_close(); return; }
        }
        // Escape while writing selects the block the caret is in. It lets go
        // of a selected picture first, and a syllable being composed is the
        // input method's to cancel.
        if event.keyCode() == 53 && !event.modifierFlags().intersects(NSEventModifierFlags::Command | NSEventModifierFlags::Option | NSEventModifierFlags::Control) {
            let marked: bool = msg_send![self, hasMarkedText];
            if !marked && self.isEditable() && !self.raw() {
                if !pictured { self.select_caret_blocks(); }
                return;
            }
        }
        if table_shortcut(self, event) || selection_shortcut(self, event) || self.block_shortcut(event) || self.format_selected_blocks(event) || formatting_shortcut(self, event) { return; }
        if matches!(event.keyCode(), 36 | 76)
            && event.modifierFlags().contains(NSEventModifierFlags::Shift)
            && input_command(self, markdown_input::Command::ShiftEnter) { return; }
        let _: () = msg_send![super(self), keyDown:event];
    }

    unsafe fn on_mouse_down(&self, event: &NSEvent) {
        // A click in the note first ends a table cell edit, so the click lands
        // in the text as it is once that cell has been written back.
        if table_cell_is_editing(self) {
            if let Some(window) = self.window() { window.makeFirstResponder(Some(self)); }
        }
        if table_cells_need_layout(self) {
            let base = self.ivars().base_directory.borrow().clone();
            style_with_base(self, base.as_deref());
        }
        image_edit::select_image(self, None);
        if self.begin_block_marquee(event) {
            // A Shift drag keeps the selection; it is redrawn as the drag grows.
            if !event.modifierFlags().contains(NSEventModifierFlags::Shift) { self.clear_block_selection(); }
            return;
        }
        self.clear_block_selection();
        self.click(event);
    }

    unsafe fn on_undo_changed(&self, notification: &objc2_foundation::NSNotification) {
        let manager: Option<Retained<AnyObject>> = msg_send![self, undoManager];
        let same = match (notification.object(), manager) {
            (Some(sender), Some(manager)) => Retained::as_ptr(&sender) == Retained::as_ptr(&manager),
            _ => false,
        };
        let marked: bool = msg_send![self, hasMarkedText];
        if !same || marked { return; }
        if !self.ivars().storage_bumped_gen.replace(false) {
            self.bump_edit_generation();
        }
        if !self.raw() {
            settle_rule_selection(self);
            // AppKit may select the restored text only after this notification.
            let _: () = msg_send![self, performSelector:sel!(stologySettleRule:), withObject:std::ptr::null::<AnyObject>(), afterDelay:0.0f64];
        }
        let base = self.ivars().base_directory.borrow().clone();
        style_with_base(self, base.as_deref());
    }

    /// The hidden structure of the note, when the last styling pass saw this
    /// very text. While an edit is under way there is none, and the gates
    /// stand aside until the pass has looked again.
    unsafe fn structure_in(&self, model: &DocumentModel) -> Option<std::rc::Rc<hidden_atoms::Structure>> {
        let cached = self.ivars().structure.borrow();
        let (mark, length, structure) = cached.as_ref()?;
        (*length == model.source_len && *mark == model.fingerprint && !structure.is_empty()).then(|| structure.clone())
    }

    unsafe fn structure(&self, source: &str) -> Option<std::rc::Rc<hidden_atoms::Structure>> {
        let cached = self.ivars().structure.borrow();
        let (mark, length, structure) = cached.as_ref()?;
        (*length == source.len() && *mark == fingerprint_for(source) && !structure.is_empty()).then(|| structure.clone())
    }

    /// The same for what the writer does. A key or a click can come before
    /// the pass has looked at the last change, right after a command of the
    /// editor. The pass then looks first: the gates never stand aside for a
    /// writer's key.
    unsafe fn structure_now_in(&self, model: &DocumentModel) -> Option<std::rc::Rc<hidden_atoms::Structure>> {
        if let Some(structure) = self.structure_in(model) {
            return Some(structure);
        }
        let seen = self.ivars().structure.borrow().as_ref()
            .is_some_and(|(mark, length, _)| *length == model.source_len && *mark == model.fingerprint);
        if seen || self.ivars().refreshing.replace(true) {
            return None;
        }
        struct Done<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _done = Done(&self.ivars().refreshing);
        let base = self.ivars().base_directory.borrow().clone();
        style_with_base(self, base.as_deref());
        self.structure_in(model)
    }

    unsafe fn structure_now(&self, source: &str) -> Option<std::rc::Rc<hidden_atoms::Structure>> {
        if let Some(structure) = self.structure(source) {
            return Some(structure);
        }
        let seen = self.ivars().structure.borrow().as_ref()
            .is_some_and(|(mark, length, _)| *length == source.len() && *mark == fingerprint_for(source));
        if seen || self.ivars().refreshing.replace(true) {
            return None;
        }
        struct Done<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _done = Done(&self.ivars().refreshing);
        let base = self.ivars().base_directory.borrow().clone();
        style_with_base(self, base.as_deref());
        self.structure(source)
    }

    unsafe fn composed_step_in<'a>(&'a self, model: &'a DocumentModel) -> impl Fn(usize, bool) -> usize + 'a {
        let native = self.string();
        let source = &*model.source;
        move |at, forward| {
            let units = model.offsets.utf16_offset(at);
            if forward {
                if at >= source.len() {
                    return source.len();
                }
                let range = native.rangeOfComposedCharacterSequenceAtIndex(units);
                model.offsets.byte_for_utf16(range.location + range.length)
            } else if units == 0 {
                0
            } else {
                model.offsets.byte_for_utf16(native.rangeOfComposedCharacterSequenceAtIndex(units - 1).location)
            }
        }
    }

    /// The place in the row of `row` that is in the column of `from`; both
    /// are byte offsets of `source`. `row` itself while nothing is laid out.
    unsafe fn in_column(&self, source: &str, from: usize, row: usize) -> usize {
        let rect = |at: usize| -> NSRect {
            msg_send![self, firstRectForCharacterRange: NSRange::new(utf16_offset(source, at), 0), actualRange: std::ptr::null_mut::<NSRange>()]
        };
        let Some(window) = self.window() else { return row };
        let (column, line) = (rect(from), rect(row));
        if line.size.height <= 0.0 {
            return row;
        }
        let point = window.convertPointFromScreen(NSPoint::new(column.origin.x, line.origin.y + line.size.height / 2.0));
        let index: usize = msg_send![self, characterIndexForInsertionAtPoint: self.convertPoint_fromView(point, None)];
        let at = byte_for_utf16(source, index.min(self.string().length()));
        // The point is in that row; a row cut short by what is drawn
        // beside it may answer with another.
        let start = source[..row].rfind('\n').map_or(0, |n| n + 1);
        let end = source[row..].find('\n').map_or(source.len(), |n| row + n);
        if (start..=end).contains(&at) { at } else { row }
    }

    /// The gate every change of selection passes: a caret or a selection end
    /// never comes to rest inside hidden syntax, whatever asked for the move.
    unsafe fn on_select(&self, ranges: &objc2_foundation::NSArray<objc2_foundation::NSValue>, affinity: NSSelectionAffinity, selecting: bool) {
        use objc2_foundation::{NSArray, NSValue};
        let pass = |ranges: &NSArray<NSValue>| {
            let _: () = msg_send![super(self), setSelectedRanges:ranges, affinity:affinity, stillSelecting:selecting];
        };
        let marked: bool = msg_send![self, hasMarkedText];
        if marked || !self.isEditable() {
            return pass(ranges);
        }
        let acting = !OwnEdit::active() && self.ivars().motion.get().is_some();
        // Fast exit during active character insertion before didChangeText runs.
        if !acting {
            let gen = self.ivars().edit_generation.get();
            let utf16_len = self.string().length();
            let has_matching_doc = self.ivars().doc_model.borrow().as_ref()
                .is_some_and(|m| m.edit_generation == gen && m.source_utf16_len == utf16_len);
            if !has_matching_doc && self.ivars().structure.borrow().is_none() {
                return pass(ranges);
            }
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        // Only a key or the pointer makes the pass look again: what a
        // command of the editor or a program selects waits for the next pass.
        let structure = if acting { self.structure_now_in(&model) } else { self.structure_in(&model) };
        let Some(structure) = structure else { return pass(ranges) };
        let units = model.source_utf16_len;
        let asked: Vec<NSRange> = ranges.iter().map(|value| value.rangeValue()).collect();
        if asked.iter().any(|range| range.location.saturating_add(range.length) > units) {
            return pass(ranges);
        }
        let bytes = |range: &NSRange| model.offsets.byte_for_utf16(range.location)..model.offsets.byte_for_utf16(range.location + range.length);
        if OwnEdit::active() {
            // A command put the caret where it wants it. If the last pass
            // hid that place, the pass looks again before the gates speak.
            if asked.iter().any(|range| !structure.rests(bytes(range).start) || !structure.rests(bytes(range).end)) {
                self.ivars().structure.replace(None);
                self.ivars().rendered.set(None);
            }
            return pass(ranges);
        }
        let old: NSRange = msg_send![self, selectedRange];
        let old = bytes(&old);
        let motion = self.ivars().motion.get().unwrap_or(hidden_atoms::Motion::Jump);
        let step = self.composed_step_in(&model);
        // ↑ and ↓ go by the lines TextKit lays out, and the blank line under
        // a quote is one of them. The caret goes on to the row beyond it,
        // in the column it had.
        if let (hidden_atoms::Motion::Line, [caret]) = (motion, asked.as_slice()) {
            if let Some(gap) = structure.gap_at(bytes(caret).start).filter(|_| caret.length == 0) {
                let down = bytes(caret).start >= old.end;
                let (from, row) = if down { (old.end, gap.end) } else { (old.start, gap.start) };
                let to = self.in_column(source, from, row);
                let to = structure.select(source, old.clone(), to..to, motion, &step);
                return pass(&NSArray::from_retained_slice(&[NSValue::valueWithRange(model.offsets.utf16_range(to))]));
            }
        }
        let settled: Vec<Range<usize>> = asked.iter()
            .map(|range| structure.select(source, old.clone(), bytes(range), motion, &step))
            .collect();
        let same = settled.iter().zip(&asked).all(|(settled, asked)| *settled == bytes(asked));
        // AppKit takes its ranges in order and apart.
        if same || settled.windows(2).any(|pair| pair[1].start < pair[0].end) {
            return pass(ranges);
        }
        let values: Vec<_> = settled.into_iter().map(|range| NSValue::valueWithRange(model.offsets.utf16_range(range))).collect();
        pass(&NSArray::from_retained_slice(&values));
    }

    /// The gate every edit passes that the editor did not write itself: a
    /// key, a paste, a drop or a correction never removes part of an atom.
    /// The change the structure allows is made in place of the one asked for.
    unsafe fn on_change(&self, ranges: Option<&objc2_foundation::NSArray<objc2_foundation::NSValue>>, texts: Option<&objc2_foundation::NSArray<NSString>>) -> bool {
        use hidden_atoms::Guarded;
        let pass = || -> bool { msg_send![super(self), shouldChangeTextInRanges:ranges, replacementStrings:texts] };
        // A change of attributes carries no text.
        let (Some(asked), Some(wanted)) = (ranges, texts) else { return pass() };
        // Undo and redo put back what stood there, hidden syntax included:
        // every gate has let that text through once.
        if self.undoManager().is_some_and(|undo| undo.isUndoing() || undo.isRedoing()) {
            return pass();
        }
        let marked: bool = msg_send![self, hasMarkedText];
        if OwnEdit::active() || marked || self.ivars().composing.get() || !self.isEditable() || asked.count() != wanted.count() {
            return pass();
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let Some(structure) = self.structure_now_in(&model) else { return pass() };
        let units = model.source_utf16_len;
        let selected = self.selectedRanges();
        let caret = (selected.count() == 1)
            .then(|| selected.objectAtIndex(0).rangeValue())
            .filter(|range| range.length == 0)
            .map(|range| model.offsets.byte_for_utf16(range.location));
        let step = self.composed_step_in(&model);
        let mut edits = Vec::new();
        for (range, text) in asked.iter().zip(wanted.iter()) {
            let range = range.rangeValue();
            if range.location.saturating_add(range.length) > units {
                return pass();
            }
            let bytes = model.offsets.byte_for_utf16(range.location)..model.offsets.byte_for_utf16(range.location + range.length);
            let text = text.to_string();
            let guarded = structure.guard(source, bytes.clone(), &text, caret, &step);
            edits.push((bytes, text, guarded));
        }
        if edits.iter().all(|(_, _, guarded)| *guarded == Guarded::Same) {
            return pass();
        }
        // Last range first, so the offsets before it stay true.
        let _own = OwnEdit::begin();
        let mut after = None;
        for (bytes, text, guarded) in edits.into_iter().rev() {
            let (range, replacement, caret) = match guarded {
                Guarded::Same => (bytes.clone(), text.clone(), bytes.start + text.len()),
                Guarded::Edit { range, replacement, caret } => (range, replacement, caret),
                Guarded::Refuse => continue,
            };
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(&replacement), replacementRange:model.offsets.utf16_range(range)];
            after = Some(caret);
        }
        if let Some(caret) = after {
            let now = self.document_model();
            if now.source.is_char_boundary(caret) {
                self.setSelectedRange(NSRange::new(now.offsets.utf16_offset(caret), 0));
            }
        }
        false
    }

    /// A composition starts where typed text would: the selection it replaces
    /// and the place it begins go through the same gate first. Returns whether
    /// the gate changed anything; the composition then belongs at the caret.
    unsafe fn settle_composition(&self, effective: NSRange) -> bool {
        use hidden_atoms::Guarded;
        // Stands in for the text to come.
        const TYPED: &str = "\u{fffc}";
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let Some(structure) = self.structure_now_in(&model) else { return false };
        if effective.location.saturating_add(effective.length) > model.source_utf16_len {
            return false;
        }
        let bytes = model.offsets.byte_for_utf16(effective.location)..model.offsets.byte_for_utf16(effective.location + effective.length);
        let step = self.composed_step_in(&model);
        let Guarded::Edit { range, mut replacement, caret } = structure.guard(source, bytes, TYPED, None, &step) else {
            return false;
        };
        let caret = caret - TYPED.len();
        let at = caret - range.start;
        if replacement.get(at..at + TYPED.len()) != Some(TYPED) {
            return false;
        }
        replacement.replace_range(at..at + TYPED.len(), "");
        let _own = OwnEdit::begin();
        self.breakUndoCoalescing();
        if !range.is_empty() || !replacement.is_empty() {
            let _: () = msg_send![super(self), insertText:&*NSString::from_str(&replacement), replacementRange:model.offsets.utf16_range(range)];
        }
        let now = self.document_model();
        self.setSelectedRange(NSRange::new(now.offsets.utf16_offset(caret.min(now.source.len())), 0));
        true
    }

    /// An edit can leave the caret where the new text hides syntax: a line
    /// break deleted above a table leaves it where the table starts. It goes
    /// back to the nearest place a caret may stand.
    unsafe fn settle_caret(&self) {
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        if marked || OwnEdit::active() || !self.isEditable() || self.selectedRanges().count() != 1 {
            return;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let Some(structure) = self.structure_in(&model) else { return };
        let at = model.offsets.byte_for_utf16(selection.location);
        if selection.length != 0 {
            // Undo selects what it brings back. The line breaks under a
            // quote show no selection, and what is typed next would take
            // their place unseen: the caret stands below them instead.
            let end = model.offsets.byte_for_utf16(selection.location + selection.length);
            if let Some(gap) = structure.gap_holding(&(at..end)) {
                self.setSelectedRange(NSRange::new(model.offsets.utf16_offset(gap.end), 0));
            }
            return;
        }
        if structure.rests(at) {
            return;
        }
        let step = self.composed_step_in(&model);
        let mut to = structure.rest(source, source.len().min(at + 1), at, hidden_atoms::Motion::Jump, &step);
        // Above a table typed right under a quote there is only the blank
        // line the note hides, and the nearest place back is in the quote:
        // what is typed next would be quoted. The caret goes below instead.
        if structure.gap_holding(&(to..to)).is_some_and(|gap| gap.start == to && gap.end <= at) {
            to = structure.rest(source, at, source.len().min(at + 1), hidden_atoms::Motion::Jump, &step);
        }
        self.setSelectedRange(NSRange::new(model.offsets.utf16_offset(to), 0));
    }

    /// Backspace on the line below a drawn image takes the image, as it
    /// takes a table, a code block or a rule: one press, one undo.
    unsafe fn delete_drawn_above(&self) -> bool {
        let marked: bool = msg_send![self, hasMarkedText];
        let selection: NSRange = msg_send![self, selectedRange];
        if marked || !self.isEditable() || selection.length != 0 {
            return false;
        }
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let Some(structure) = self.structure_now_in(&model) else { return false };
        let Some(block) = structure.drawn_before(model.offsets.byte_for_utf16(selection.location)) else { return false };
        self.breakUndoCoalescing();
        own_insert(self, "", model.offsets.utf16_range(block));
        self.breakUndoCoalescing();
        true
    }
}

/// How a key command moves the caret, for the gate in `on_select`. `None`
/// for a command that moves nothing: it writes or deletes.
fn motion_of(command: objc2::runtime::Sel) -> Option<hidden_atoms::Motion> {
    use hidden_atoms::Motion;
    let by_character = [
        sel!(moveLeft:), sel!(moveRight:), sel!(moveForward:), sel!(moveBackward:),
        sel!(moveLeftAndModifySelection:), sel!(moveRightAndModifySelection:),
        sel!(moveForwardAndModifySelection:), sel!(moveBackwardAndModifySelection:),
    ];
    let by_line = [
        sel!(moveUp:), sel!(moveDown:), sel!(moveUpAndModifySelection:), sel!(moveDownAndModifySelection:),
        sel!(pageUp:), sel!(pageDown:), sel!(pageUpAndModifySelection:), sel!(pageDownAndModifySelection:),
    ];
    let name = command.name().to_str().unwrap_or_default();
    if by_character.contains(&command) {
        Some(Motion::Char)
    } else if by_line.contains(&command) {
        Some(Motion::Line)
    } else {
        ["move", "page", "select", "scroll", "center"].iter().any(|start| name.starts_with(start)).then_some(Motion::Jump)
    }
}

/// One composed character forwards or backwards from a byte offset, counted
/// as the arrow keys count them.
fn composed_step(source: &str) -> impl Fn(usize, bool) -> usize + '_ {
    move |at, forward| {
        let native = NSString::from_str(source);
        let units = source[..at].encode_utf16().count();
        if forward {
            if at >= source.len() {
                return source.len();
            }
            let range = native.rangeOfComposedCharacterSequenceAtIndex(units);
            byte_for_utf16(source, range.location + range.length)
        } else if units == 0 {
            0
        } else {
            byte_for_utf16(source, native.rangeOfComposedCharacterSequenceAtIndex(units - 1).location)
        }
    }
}

unsafe fn expand_selection(text: &NSTextView) {
    if !text.isSelectable() { return; }
    commit_composition(text);
    if text.selectedRanges().count() != 1 { return; }
    let source = text.string().to_string();
    let selection: NSRange = msg_send![text, selectedRange];
    let bytes = |range: NSRange| byte_for_utf16(&source, range.location)
        ..byte_for_utf16(&source, range.location.saturating_add(range.length));
    let word_at = |range: NSRange| bytes(text.selectionRangeForProposedRange_granularity(range, NSSelectionGranularity::SelectByWord));
    let word = if selection.length > 0 { word_at(selection) } else {
        let caret = bytes(selection).start;
        let before = composed_step(&source)(caret, false);
        smart_edit::caret_word(&source, caret, word_at(selection), word_at(utf16_range(&source, before..before)))
            .unwrap_or(caret..caret)
    };
    let select = |next: Range<usize>| {
        let range = utf16_range(&source, next);
        text.setSelectedRange(range);
        text.scrollRangeToVisible(range);
    };
    // Blocks are selected only where they can be acted on: a drawn note that
    // can be edited. Elsewhere the text selection grows to the whole note.
    let Some(editor) = text.downcast_ref::<MarkdownEditor>().filter(|editor| text.isEditable() && !editor.raw()) else {
        if let Some(next) = smart_edit::expand(&source, bytes(selection), word) { select(next); }
        return;
    };
    let blocks = note_structure(&source);
    let selected = editor.selected_blocks(&source, &blocks);
    let note: Vec<Range<usize>> = blocks.into_iter().map(|block| block.bytes).collect();
    // The gate that keeps hidden syntax whole can settle a wider selection
    // back onto the one shown: a line taken with its quote or list prefix
    // shows as the line's text again. Such a step is passed over, or ⌘D would
    // stop at the text and never reach the block.
    let mut from = bytes(selection);
    loop {
        match smart_edit::grow(&source, from, word.clone(), &note, &selected) {
            // Past the blocks of the widest structure comes the note: every
            // block of it, the same selection ⌘A makes.
            Some(smart_edit::Grown::Text(_)) if !selected.is_empty() => {
                if selected.len() < note.len() { editor.select_all_blocks(); }
            }
            Some(smart_edit::Grown::Text(next)) => {
                select(next.clone());
                let shown: NSRange = msg_send![text, selectedRange];
                if shown == selection {
                    from = next;
                    continue;
                }
            }
            // The blocks hold the selection now; the text keeps only a caret,
            // as it does beside blocks chosen with the mouse.
            Some(smart_edit::Grown::Blocks(indices)) => {
                text.setSelectedRange(NSRange::new(selection.location + selection.length, 0));
                editor.select_blocks(&source, note[indices].to_vec());
            }
            None => {}
        }
        break;
    }
}

unsafe fn selection_shortcut(text: &NSTextView, event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    if event.keyCode() != 2 || !flags.contains(NSEventModifierFlags::Command)
        || flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option | NSEventModifierFlags::Shift) {
        return false;
    }
    expand_selection(text);
    true
}

fn heading_prefix(raw: &str) -> Option<(usize, u8)> {
    let indent = raw.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return None;
    }
    let hashes = raw[indent..].bytes().take_while(|b| *b == b'#').count();
    let end = indent + hashes;
    if !(1..=6).contains(&hashes) || !matches!(raw.as_bytes().get(end), Some(b' ' | b'\t')) {
        return None;
    }
    let spaces = raw[end..]
        .bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    Some((end + spaces, hashes as u8))
}

/// Commands return UTF-8 positions in the resulting note. The model
/// updated by didChangeText already knows the corresponding AppKit range.
unsafe fn select_source_range(text: &NSTextView, bytes: Range<usize>) {
    with_text_model(text, |source| {
        if source.get(bytes.clone()).is_some() {
            text.setSelectedRange(utf16_range(source, bytes));
        }
    });
}

unsafe fn apply_source_edit(text: &NSTextView, edit: markdown_shortcuts::Edit) {
    let _own = OwnEdit::begin();
    let range = with_text_model(text, |source| utf16_range(source, edit.range));
    own_insert(text, &edit.replacement, range);
    select_source_range(text, edit.selection);
}

thread_local! {
    /// What the editor has to say on the status line, until it is taken.
    static NOTICE: RefCell<Option<String>> = const { RefCell::new(None) };
}
/// A shortcut that does nothing looks broken: the status line says why.
fn notice(reason: &str) {
    if !reason.is_empty() {
        NOTICE.with(|notice| notice.replace(Some(reason.to_string())));
    }
}
/// What the editor has said since the last call, for the status line.
pub fn take_notice() -> Option<String> {
    NOTICE.with(|notice| notice.borrow_mut().take())
}

/// The marker pen of highlighted text.
unsafe fn highlight_colour() -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 0.925, 0.55, 1.0)
}

/// The marks an inline format is written with: Markdown first, then the HTML
/// tags that stand in where Markdown marks cannot hug the text. A closing
/// `**` behind punctuation needs a space after it, and Korean puts a particle
/// there: `**중요(필수)**는` is no bold in Markdown.
fn format_marks(kind: &Treatment) -> Option<[(&'static str, &'static str); 2]> {
    Some(match kind {
        Treatment::Bold => [("**", "**"), ("<b>", "</b>")],
        Treatment::Italic => [("*", "*"), ("<i>", "</i>")],
        Treatment::Strike => [("~~", "~~"), ("<s>", "</s>")],
        Treatment::Underline => [("<u>", "</u>"); 2],
        Treatment::Highlight => [("<mark>", "</mark>"); 2],
        Treatment::Code => [("`", "`"); 2],
        _ => return None,
    })
}
fn format_name(kind: &Treatment) -> &'static str {
    match kind {
        Treatment::Bold => "굵게",
        Treatment::Italic => "기울임",
        Treatment::Strike => "취소선",
        Treatment::Underline => "밑줄",
        Treatment::Highlight => "형광펜",
        Treatment::Code => "코드",
        _ => "서식",
    }
}

/// One stretch of text a format command rewrites.
struct Piece {
    /// What it replaces in the source and what takes its place.
    range: Range<usize>,
    text: String,
    /// The part of `text` that stays selected.
    content: Range<usize>,
    /// The selected range it belongs to.
    owner: usize,
    /// Check newly written delimiters, including those left on either
    /// side of a partially unformatted stretch.
    verify: Option<usize>,
}

/// Look up only the marks touching each selected line. HTML tags can be
/// out of order, and the end of a nested mark can precede its parent's
/// end. The furthest end seen so far is monotonic in both cases.
struct FormatRanges<T> {
    items: Vec<T>,
    ends: Vec<usize>,
    range: fn(&T) -> &Range<usize>,
}

impl<T> FormatRanges<T> {
    fn new(mut items: Vec<T>, range: fn(&T) -> &Range<usize>) -> Self {
        let mut ends = Vec::new();
        if items.len() > 16 {
            items.sort_by_key(|item| range(item).start);
            let mut end = 0;
            ends.extend(items.iter().map(|item| {
                end = end.max(range(item).end);
                end
            }));
        }
        Self { items, ends, range }
    }

    fn overlapping(&self, span: Range<usize>) -> impl Iterator<Item = &T> {
        let start = self.ends.partition_point(|&end| end <= span.start);
        self.items[start..].iter()
            .take_while(move |item| self.ends.is_empty() || (self.range)(item).start < span.end)
            .filter(move |item| {
                let r = (self.range)(item);
                r.start < span.end && span.start < r.end
            })
    }
}

/// What a format command makes of the selected ranges: one replacement and
/// the ranges selected after it, or why nothing can be done.
///
/// Every selected line is formatted by itself, without what marks its block
/// and without the spaces at its ends: marks have to hug their text. When
/// all of the selection has the format already it is taken off, from just
/// the selected part of a longer formatted stretch too.
fn format_edit(source: &str, selections: &[Range<usize>], kind: &Treatment) -> Result<(Range<usize>, String, Vec<Range<usize>>), &'static str> {
    let marks = format_marks(kind).ok_or("")?;
    let all = spans(source);
    let syntax = line_syntax(source, &all);
    let hidden = FormatRanges::new(syntax.hidden(), |r| r);
    let nested = FormatRanges::new(syntax.inline, |s| &s.bytes);
    let of_kind = |text: &str, spans: &[Span]| {
        let selected: Vec<_> = spans.iter().filter(|s| s.treatment == *kind).cloned().collect();
        FormatRanges::new(inline_syntax_in(text, &selected), |s| &s.bytes)
    };
    let same = of_kind(source, &all);
    let fixed = FormatRanges::new(all.iter()
        .filter(|s| matches!(s.treatment, Treatment::CodeBlock | Treatment::Table | Treatment::Rule | Treatment::Image))
        .map(|s| s.bytes.clone()).collect(), |r| r);
    let code = FormatRanges::new(all.iter()
        .filter(|s| s.treatment == Treatment::Code && *kind != Treatment::Code)
        .map(|s| s.bytes.clone()).collect(), |r| r);
    let blocks = block_lines(source);
    let concealed = |range: Range<usize>| range.into_iter().all(|i| hidden.overlapping(i..i + 1).next().is_some());
    let mut reason = "서식을 적용할 글자를 선택하세요";
    let mut segments: Vec<(Range<usize>, usize)> = Vec::new();
    for (owner, selection) in selections.iter().enumerate() {
        let mut line = source[..selection.start].rfind('\n').map_or(0, |n| n + 1);
        loop {
            let end = source[line..].find('\n').map_or(source.len(), |n| line + n);
            let text_end = line + source[line..end].trim_end_matches('\r').len();
            let text_start = blocks.get(blocks.partition_point(|b| b.bytes.start < line))
                .filter(|b| b.bytes.start == line).map(|b| b.prefix.end)
                .or_else(|| heading_prefix(&source[line..text_end]).map(|(length, _)| line + length))
                .unwrap_or(line);
            let mut segment = selection.start.max(text_start)..selection.end.min(text_end);
            if segment.start < segment.end {
                let raw = &source[segment.clone()];
                let lead = raw.len() - raw.trim_start_matches([' ', '\t']).len();
                segment = segment.start + lead..segment.start + lead + raw.trim_matches([' ', '\t']).len();
            }
            if segment.start < segment.end {
                if fixed.overlapping(segment.clone()).next().is_some() {
                    reason = "코드 블록·표·그림에는 글자 서식을 적용하지 않습니다";
                } else {
                    // A format the stretch cuts through is taken whole, so
                    // marks nest and never cross; code is one piece.
                    loop {
                        let before = segment.clone();
                        for syntax in nested.overlapping(segment.clone()) {
                            let (whole, inner) = (&syntax.bytes, &syntax.content);
                            let within = inner.start <= segment.start && segment.end <= inner.end;
                            let around = segment.start <= whole.start && whole.end <= segment.end;
                            if !within && !around {
                                segment = segment.start.min(whole.start)..segment.end.max(whole.end);
                            }
                        }
                        for whole in code.overlapping(segment.clone()) {
                            segment = segment.start.min(whole.start)..segment.end.max(whole.end);
                        }
                        if segment == before {
                            break;
                        }
                    }
                    segments.push((segment, owner));
                }
            }
            if end >= selection.end || end >= source.len() {
                break;
            }
            line = end + 1;
        }
    }
    segments.dedup_by(|later, earlier| later.0.start < earlier.0.end);
    if segments.is_empty() {
        return Err(reason);
    }
    // A selection that takes in the hidden marks of a format is the text
    // between them.
    let core = |segment: &Range<usize>| {
        let (mut start, mut end) = (segment.start, segment.end);
        while let Some(marks) = hidden.overlapping(start..start + 1).find(|marks| marks.end < end) {
            start = marks.end;
        }
        while let Some(marks) = hidden.overlapping(end - 1..end).find(|marks| start < marks.start) {
            end = marks.start;
        }
        start..end
    };
    let holder = |segment: &Range<usize>| {
        let segment = core(segment);
        same.overlapping(segment.clone())
            .filter(|mark| mark.content.start <= segment.start && segment.end <= mark.content.end)
            .min_by_key(|mark| mark.bytes.len())
    };
    let remove = segments.iter().all(|(segment, _)| holder(segment).is_some());
    let build = |html: &[bool]| -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::new();
        for (index, (segment, owner)) in segments.iter().enumerate() {
            let owner = *owner;
            let piece = match holder(segment) {
                Some(mark) if remove => {
                    let segment = &core(segment);
                    let (open, close) = (&source[mark.bytes.start..mark.content.start], &source[mark.content.end..mark.bytes.end]);
                    if concealed(mark.content.start..segment.start) && concealed(segment.end..mark.content.end) {
                        Piece {
                            range: mark.bytes.clone(),
                            text: source[mark.content.clone()].to_string(),
                            content: segment.start - mark.content.start..segment.end - mark.content.start,
                            owner,
                            verify: None,
                        }
                    } else {
                        // A part of a longer stretch: the format ends before
                        // it and begins again after it. Spaces at the cuts
                        // stay outside the marks.
                        let (before, after) = (&source[mark.content.start..segment.start], &source[segment.end..mark.content.end]);
                        let (kept_before, kept_after) = (before.trim_end_matches([' ', '\t']), after.trim_start_matches([' ', '\t']));
                        let (open, close) = if html[index] { marks[1] } else { (open, close) };
                        let mut text = String::new();
                        if !kept_before.is_empty() {
                            text.push_str(&format!("{open}{kept_before}{close}"));
                        }
                        text.push_str(&before[kept_before.len()..]);
                        let start = text.len();
                        text.push_str(&source[segment.clone()]);
                        let content = start..text.len();
                        text.push_str(&after[..after.len() - kept_after.len()]);
                        if !kept_after.is_empty() {
                            text.push_str(&format!("{open}{kept_after}{close}"));
                        }
                        let verify = (marks[0] != marks[1] && !open.starts_with('<')).then_some(index);
                        Piece { range: mark.bytes.clone(), text, content, owner, verify }
                    }
                }
                // In the format already while other stretches are not.
                Some(_) => Piece { range: segment.clone(), text: source[segment.clone()].to_string(), content: 0..segment.len(), owner, verify: None },
                None => {
                    // Formats of the kind inside the stretch give way to
                    // the one around all of it.
                    let mut gone: Vec<Range<usize>> = same.overlapping(segment.clone())
                        .filter(|mark| segment.start <= mark.bytes.start && mark.bytes.end <= segment.end)
                        .flat_map(|mark| [mark.bytes.start..mark.content.start, mark.content.end..mark.bytes.end])
                        .collect();
                    gone.sort_by_key(|range| range.start);
                    let mut inner = String::new();
                    let mut at = segment.start;
                    for range in gone {
                        if range.start >= at {
                            inner.push_str(&source[at..range.start]);
                            at = range.end;
                        }
                    }
                    inner.push_str(&source[at..segment.end]);
                    let (open, close) = marks[html[index] as usize];
                    Piece {
                        range: segment.clone(),
                        content: open.len()..open.len() + inner.len(),
                        text: format!("{open}{inner}{close}"),
                        owner,
                        verify: Some(index),
                    }
                }
            };
            // Two selected parts of one formatted stretch go with the first.
            if pieces.last().is_none_or(|last| last.range.end <= piece.range.start) {
                pieces.push(piece);
            }
        }
        pieces
    };
    let mut html = vec![false; segments.len()];
    let (pieces, result, contents) = loop {
        let pieces = build(&html);
        let mut result = String::with_capacity(source.len() + 16);
        let mut contents: Vec<Range<usize>> = Vec::new();
        let mut at = 0;
        for piece in &pieces {
            result.push_str(&source[at..piece.range.start]);
            contents.push(result.len() + piece.content.start..result.len() + piece.content.end);
            result.push_str(&piece.text);
            at = piece.range.end;
        }
        result.push_str(&source[at..]);
        // Marks that do not hug their text stay on screen as characters: the
        // note is read again, and what did not take the format is written
        // with tags.
        if pieces.iter().all(|piece| piece.verify.is_none()) {
            break (pieces, result, contents);
        }
        let formatted = of_kind(&result, &spans(&result));
        let failed: Vec<usize> = pieces.iter().zip(&contents)
            .filter_map(|(piece, content)| {
                let index = piece.verify?;
                if remove {
                    // A new boundary can be punctuation next to a Korean
                    // particle. Check both surviving runs against the parser.
                    let start = content.start - piece.content.start;
                    let before = piece.text[..piece.content.start].trim_end();
                    let after = piece.text[piece.content.end..].trim_start();
                    let end = start + piece.text.len();
                    let intact = |range: Range<usize>| range.is_empty()
                        || formatted.overlapping(range.clone()).any(|mark| mark.bytes == range);
                    return (!intact(start..start + before.len()) || !intact(end - after.len()..end))
                        .then_some(index);
                }
                (!formatted.overlapping(content.clone()).any(|mark| mark.content.start <= content.start && content.end <= mark.content.end)).then_some(index)
            })
            .collect();
        if failed.is_empty() {
            break (pieces, result, contents);
        }
        if marks[0] == marks[1] || failed.iter().any(|&index| html[index]) {
            return Err("이 글자에는 서식을 적용할 수 없습니다");
        }
        for index in failed {
            html[index] = true;
        }
    };
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else { return Err(reason) };
    let range = first.range.start..last.range.end;
    let grown = result.len() as isize - source.len() as isize;
    let replacement = result[range.start..range.end.saturating_add_signed(grown)].to_string();
    // Each selected range keeps the text it held.
    let selected = selections.iter().enumerate()
        .map(|(owner, selection)| {
            let mut held = pieces.iter().zip(&contents).filter(|(piece, _)| piece.owner == owner).map(|(_, content)| content.clone());
            match held.next() {
                Some(first) => first.start..held.last().map_or(first.end, |last| last.end),
                None => {
                    let shift = |at: usize| pieces.iter().filter(|piece| piece.range.end <= at).map(|piece| piece.text.len() as isize - piece.range.len() as isize).sum::<isize>();
                    selection.start.saturating_add_signed(shift(selection.start))..selection.end.saturating_add_signed(shift(selection.end))
                }
            }
        })
        .collect();
    Ok((range, replacement, selected))
}

fn inline_format(event: &NSEvent) -> Option<Treatment> {
    let flags = event.modifierFlags();
    if !flags.contains(NSEventModifierFlags::Command) || flags.intersects(NSEventModifierFlags::Option | NSEventModifierFlags::Control) { return None; }
    match (event.keyCode(),flags.contains(NSEventModifierFlags::Shift)) {
        (11,false) => Some(Treatment::Bold), (34,false) => Some(Treatment::Italic),
        (32,false) => Some(Treatment::Underline), (1,true) => Some(Treatment::Strike),
        (14,true) => Some(Treatment::Code), (4,true) => Some(Treatment::Highlight), _ => None,
    }
}

/// A format asked for with nothing selected: what is typed next at this
/// caret is written in it.
struct PendingFormat {
    /// The caret and the length of the note when it was asked for.
    at: usize,
    length: usize,
    formats: Vec<Treatment>,
    /// The formats wait behind their closing marks (see `Join`).
    join: Option<Join>,
}

/// ⌘B and its kind with only a caret. At an end of text that has the format
/// the caret steps outside its marks; elsewhere the format waits for the
/// next text typed here.
unsafe fn format_at_caret(text: &NSTextView, source: &str, caret: usize, kind: Treatment) {
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    if !is_native {
        return;
    }
    let native = &*(text as *const NSTextView as *const MarkdownEditor);
    let all = spans(source);
    if all.iter().any(|s| matches!(s.treatment, Treatment::CodeBlock | Treatment::Table) && s.bytes.start <= caret && caret < s.bytes.end) {
        return notice("코드 블록·표·그림에는 글자 서식을 적용하지 않습니다");
    }
    let own: Vec<Span> = all.into_iter().filter(|s| s.treatment == kind).collect();
    let name = format_name(&kind);
    let holder = inline_syntax_in(source, &own).into_iter()
        .filter(|mark| mark.content.start <= caret && caret <= mark.content.end)
        .min_by_key(|mark| mark.bytes.len());
    if let Some(mark) = holder {
        let outside = if caret == mark.content.end {
            mark.bytes.end
        } else if caret == mark.content.start {
            mark.bytes.start
        } else {
            return notice(&format!("{name} 안입니다 · 풀 글자를 선택하고 다시 누르세요"));
        };
        let _own = OwnEdit::begin();
        native.ivars().pending_format.replace(None);
        text.setSelectedRange(NSRange::new(utf16_offset(source, outside), 0));
        return notice(&format!("{name} 끔"));
    }
    let (at, length) = (utf16_offset(source, caret), text.string().length());
    let waiting = native.ivars().pending_format.take().filter(|pending| pending.at == at && pending.length == length);
    // After a space behind formatted text the format waits for the next
    // word. The command ends it there, whichever of its formats was asked.
    if waiting.as_ref().is_some_and(|pending| pending.join.is_some() && pending.formats.contains(&kind)) {
        notice(&format!("{name} 끔"));
        return follow_typing_attributes(text);
    }
    let mut formats = waiting.filter(|pending| pending.join.is_none()).map_or_else(Vec::new, |pending| pending.formats);
    let on = match formats.iter().position(|format| *format == kind) {
        Some(index) => {
            formats.remove(index);
            false
        }
        None => {
            formats.push(kind);
            true
        }
    };
    native.ivars().pending_format.replace((!formats.is_empty()).then_some(PendingFormat { at, length, formats, join: None }));
    notice(&if on { format!("{name} 켬 · 이어서 쓰는 글자에 적용됩니다") } else { format!("{name} 끔") });
    follow_typing_attributes(text);
}

/// Matches physical QWERTY keys as well as characters so Korean input sources
/// use the same shortcuts. System cut/copy/paste remain native responder actions.
/// Give the selected text the format `kind`, or take it from text that has
/// it; with only a caret, the text typed next. A shortcut and a button of
/// the bar over a selection do the same.
unsafe fn selected_source_ranges(text: &NSTextView, source: &str) -> Vec<Range<usize>> {
    text.selectedRanges().iter().map(|value| {
        let range = value.rangeValue();
        byte_for_utf16(source, range.location)..byte_for_utf16(source, range.location + range.length)
    }).collect()
}

unsafe fn apply_inline_format(text: &NSTextView, kind: Treatment) {
    with_text_model(text, |source| {
        let selections = selected_source_ranges(text, source);
        apply_inline_ranges(text, source, &selections, kind);
    });
}

unsafe fn apply_inline_ranges(text: &NSTextView, source: &str, selections: &[Range<usize>], kind: Treatment) {
    let Some(first) = selections.first().cloned() else { return };
    if selections.iter().all(|selection| selection.is_empty()) {
        format_at_caret(text, source, first.start, kind);
        return;
    }
    match format_edit(source, selections, &kind) {
        Ok((range, replacement, selected)) => {
            let _own = OwnEdit::begin();
            if source[range.clone()] != replacement {
                own_insert(text, &replacement, utf16_range(source, range));
            }
            with_text_model(text, |result| {
                if selected.iter().all(|r| result.get(r.clone()).is_some()) {
                    let values: Vec<_> = selected.into_iter()
                        .map(|range| objc2_foundation::NSValue::valueWithRange(utf16_range(result, range)))
                        .collect();
                    text.setSelectedRanges(&objc2_foundation::NSArray::from_retained_slice(&values));
                }
            });
        }
        Err(reason) => notice(reason),
    }
}

fn block_format_key(key: u16, option: bool, shift: bool) -> Option<u8> {
    if option && !shift {
        match key {
            29 => Some(0),
            18 => Some(1),
            19 => Some(2),
            20 => Some(3),
            21 => Some(4),
            23 => Some(5),
            22 => Some(6),
            28 => Some(8),
            _ => None,
        }
    } else {
        None
    }
}

unsafe fn formatting_shortcut(text: &NSTextView, event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    if !flags.contains(NSEventModifierFlags::Command)
        || flags.contains(NSEventModifierFlags::Control)
    {
        return false;
    }
    if !text.isEditable() {
        return false;
    }
    let option = flags.contains(NSEventModifierFlags::Option);
    let shift = flags.contains(NSEventModifierFlags::Shift);
    let key = event.keyCode();
    let block = block_format_key(key, option, shift);
    let format = inline_format(event);
    let link_key = key == 40 && !option && !shift;
    if block.is_none() && format.is_none() && !link_key {
        return false;
    }
    // A syllable still being composed is written first: the command acts on
    // the text the writer sees, as it does in every other Mac editor.
    commit_composition(text);
    let selection: NSRange = msg_send![text, selectedRange];
    let link = link_key && selection.length > 0;
    if block.is_none() && format.is_none() && !link {
        return false;
    }
    if link {
        return add_link(text);
    }
    if let Some(kind) = format {
        apply_inline_format(text, kind);
        return true;
    }
    let selections = with_text_model(text, |source| selected_source_ranges(text, source));
    let Some(kind) = block else { return true };
    // The last range first: the ranges before it stay where they are.
    let mut changed = false;
    // Where the lines already changed begin: a picture inside a line
    // splits the selection there, and a line is changed once.
    let mut done_from = usize::MAX;
    for selection in selections.iter().rev() {
        let source = text.string().to_string();
        let line_of = |at: usize| source[..at].rfind('\n').map_or(0, |n| n + 1);
        let mut selection = selection.clone();
        if line_of(selection.end) >= done_from {
            if line_of(selection.start) >= done_from {
                continue;
            }
            selection.end = done_from - 1;
        }
        // Code and tables are blocks already; only ⌘⌥0 in a code block
        // does something, and makes its lines paragraphs again.
        let fixed = spans(&source).iter().any(|s| {
            matches!(s.treatment, Treatment::CodeBlock | Treatment::Table)
                && s.bytes.start < selection.end.max(selection.start + 1)
                && selection.start < s.bytes.end
        });
        let edit = if !fixed {
            markdown_shortcuts::block_edit(&source, selection.clone(), kind)
        } else if kind == 0 {
            markdown_input::unfenced(&source, selection.start)
        } else {
            None
        };
        if let Some(edit) = edit {
            done_from = edit.range.start;
            apply_source_edit(text, edit);
            changed = true;
        }
    }
    if !changed {
        notice("코드 블록과 표는 다른 블록으로 바꾸지 않습니다 · 코드 블록은 ⌘⌥0으로 본문으로 되돌립니다");
    }
    true
}

pub unsafe fn add_link(text: &NSTextView) -> bool {
    if !text.isEditable() || raw_editor(text) {
        return false;
    }
    commit_composition(text);
    let selection: NSRange = msg_send![text, selectedRange];
    if selection.length == 0 {
        // In a link the address is changed where it is shown.
        return text.downcast_ref::<MarkdownEditor>().is_some_and(|editor| editor.edit_caret_link());
    }
    let source = text.string().to_string();
    let bytes = byte_for_utf16(&source, selection.location)
        ..byte_for_utf16(&source, selection.location + selection.length);
    if source[bytes.clone()].contains(['\r', '\n']) {
        return true;
    }
    if spans(&source).iter().any(|s| {
        matches!(
            s.treatment,
            Treatment::CodeBlock | Treatment::Code | Treatment::Table
        ) && s.bytes.start < bytes.end
            && bytes.start < s.bytes.end
    }) {
        return true;
    }
    // A box that closed without a word looked broken: an address that
    // cannot be a link is said so, and the box asks again.
    let mtm = MainThreadMarker::new().unwrap();
    let mut hint = "선택한 텍스트에 연결할 주소를 입력하세요. example.com처럼 써도 됩니다.".to_owned();
    let mut typed = String::new();
    loop {
        let alert = NSAlert::new(mtm);
        alert.setMessageText(&NSString::from_str("링크 추가"));
        alert.setInformativeText(&NSString::from_str(&hint));
        let field = NSTextField::initWithFrame(
            NSTextField::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(360.0, 28.0)),
        );
        field.setFont(Some(&crate::font::regular(13.0)));
        field.setPlaceholderString(Some(&NSString::from_str("https://")));
        field.setStringValue(&NSString::from_str(&typed));
        alert.setAccessoryView(Some(&field));
        alert.addButtonWithTitle(&NSString::from_str("적용"));
        alert.addButtonWithTitle(&NSString::from_str("취소"));
        alert.window().setInitialFirstResponder(Some(&field));
        if alert.runModal() != 1000 {
            break;
        }
        typed = field.stringValue().to_string();
        let Some(url) = link_address(&typed) else {
            hint = LINK_ADDRESS_HINT.to_owned();
            continue;
        };
        if let Some(edit) = markdown_shortcuts::wrap(&source, bytes, "[", &format!("]({url})")) {
            apply_source_edit(text, edit);
        }
        break;
    }
    true
}

fn heading_at(source: &str, selection: NSRange) -> Option<(Range<usize>, Range<usize>, u8)> {
    heading_in(source, &spans(source), selection)
}
/// The heading the caret is in: its marks, its text and its level.
fn heading_in(source: &str, spans: &[Span], selection: NSRange) -> Option<(Range<usize>, Range<usize>, u8)> {
    if selection.length != 0 {
        return None;
    }
    let caret = byte_for_utf16(source, selection.location);
    heading_in_at_byte(source, spans, caret)
}

fn heading_in_with_offsets(
    source: &str,
    offsets: &OffsetMap,
    spans: &[Span],
    selection: NSRange,
) -> Option<(Range<usize>, Range<usize>, u8)> {
    if selection.length != 0 {
        return None;
    }
    heading_in_at_byte(source, spans, offsets.byte_for_utf16(selection.location))
}

fn heading_in_at_byte(source: &str, spans: &[Span], caret: usize) -> Option<(Range<usize>, Range<usize>, u8)> {
    spans.iter().find_map(|span| {
        let Treatment::Heading(level) = span.treatment else {
            return None;
        };
        let raw = &source[span.bytes.clone()];
        let (len, _) = heading_prefix(raw)?;
        let end = span.bytes.start + raw.trim_end_matches(['\r', '\n']).len();
        (span.bytes.start <= caret && caret <= end).then(|| {
            (
                span.bytes.start..span.bytes.start + len,
                span.bytes.start + len..end,
                level,
            )
        })
    })
}
unsafe fn heading_backspace(text: &NSTextView) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || !text.isEditable() {
        return false;
    }
    let source = text.string().to_string();
    let selection: NSRange = msg_send![text, selectedRange];
    let Some((prefix, _, _)) = heading_at(&source, selection) else {
        return false;
    };
    if byte_for_utf16(&source, selection.location) > prefix.end {
        return false;
    }
    own_insert(text, "", utf16_range(&source, prefix));
    true
}

struct InlineSyntax {
    bytes: Range<usize>,
    content: Range<usize>,
}
fn inline_syntax(source: &str) -> Vec<InlineSyntax> {
    inline_syntax_in(source, &spans(source))
}
fn inline_syntax_in(source: &str, spans: &[Span]) -> Vec<InlineSyntax> {
    spans
        .iter()
        .filter_map(|span| {
            let raw = &source[span.bytes.clone()];
            // A format written as HTML tags is as long as its tags.
            let tags = || Some((raw.find('>')? + 1, raw.len() - raw.rfind("</")?));
            let (opening, closing) = match span.treatment {
                Treatment::Bold | Treatment::Italic | Treatment::Strike | Treatment::Underline | Treatment::Highlight if raw.starts_with('<') => tags()?,
                Treatment::Underline | Treatment::Highlight => return None,
                Treatment::Bold | Treatment::Strike => (2, 2),
                Treatment::Italic => (1, 1),
                Treatment::Code => {
                    let ticks = raw.bytes().take_while(|b| *b == b'`').count();
                    if ticks == 0 {
                        return None;
                    }
                    (ticks, ticks)
                }
                Treatment::Link(_) if raw.starts_with('[') => (1, raw.len() - link_label_end(raw)?),
                _ => return None,
            };
            if raw.len() < opening + closing
                || !raw.is_char_boundary(opening)
                || !raw.is_char_boundary(raw.len() - closing)
            {
                return None;
            }
            Some(InlineSyntax {
                content: span.bytes.start + opening..span.bytes.end - closing,
                bytes: span.bytes.clone(),
            })
        })
        .collect()
}
fn inline_marker_ranges(syntax: &[InlineSyntax]) -> Vec<Range<usize>> {
    let mut ranges: Vec<_> = syntax
        .iter()
        .flat_map(|s| [s.bytes.start..s.content.start, s.content.end..s.bytes.end])
        .collect();
    ranges.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(previous) = merged.last_mut() {
            if range.start <= previous.end {
                previous.end = previous.end.max(range.end);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}
unsafe fn previous_composed_character(source: &str, end: usize) -> Option<Range<usize>> {
    let units = source.get(..end)?.encode_utf16().count();
    if units == 0 {
        return None;
    }
    let native = NSString::from_str(source);
    let range = native.rangeOfComposedCharacterSequenceAtIndex(units - 1);
    Some(
        byte_for_utf16(source, range.location)
            ..byte_for_utf16(source, range.location + range.length),
    )
}
unsafe fn inline_backspace(text: &NSTextView, syntax_for:fn(&str)->Vec<InlineSyntax>) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    let selection: NSRange = msg_send![text, selectedRange];
    if marked || !text.isEditable() || selection.length != 0 {
        return false;
    }
    let source = text.string().to_string();
    let syntax = syntax_for(&source);
    let markers = inline_marker_ranges(&syntax);
    let caret = byte_for_utf16(&source, selection.location);
    let mut end = caret;
    for range in markers.iter().rev() {
        if range.start < end && end <= range.end {
            end = range.start;
        }
    }
    let Some(mut deletion) = previous_composed_character(&source, end) else {
        return end != caret;
    };
    let mut removed_wrapper = false;
    for span in &syntax {
        if span.content.start <= deletion.start && deletion.end <= span.content.end {
            let remaining = source[span.content.clone()]
                .char_indices()
                .any(|(offset, _)| {
                    let position = span.content.start + offset;
                    !deletion.contains(&position)
                        && !markers.iter().any(|range| range.contains(&position))
                });
            if !remaining {
                deletion = span.bytes.clone();
                removed_wrapper = true;
            }
        }
    }
    // Let AppKit perform ordinary deletion inside formatted content. Intercept
    // only hidden delimiters or a final grapheme whose empty wrapper is invalid.
    if end == caret && !removed_wrapper {
        return false;
    }
    own_insert(text, "", utf16_range(&source, deletion));
    true
}

// Called after native left/right movement. A key moves by one visible composed
// character, never leaving the insertion point in hidden emphasis/link syntax.
unsafe fn settle_inline_selection(text: &NSTextView, before: NSRange, backwards: bool) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    let selection: NSRange = msg_send![text, selectedRange];
    if marked || before.length == 0 || selection.length != 0 { return false; }
    let source = text.string().to_string();
    let caret = byte_for_utf16(&source, selection.location);
    let markers = inline_marker_ranges(&inline_syntax(&source));
    let marker = markers.iter().find(|range| if backwards { range.end == caret } else { range.start == caret });
    let Some(marker) = marker else { return false };
    let target = if backwards { marker.start } else { marker.end };
    text.setSelectedRange(NSRange::new(source[..target].encode_utf16().count(), 0));
    true
}

unsafe fn skip_inline_marker(text: &NSTextView, backwards: bool, syntax_for:fn(&str)->Vec<InlineSyntax>) {
    let marked: bool = msg_send![text, hasMarkedText];
    let selection: NSRange = msg_send![text, selectedRange];
    if marked || selection.length != 0 {
        return;
    }
    let source = text.string().to_string();
    let markers = inline_marker_ranges(&syntax_for(&source));
    let caret = byte_for_utf16(&source, selection.location);
    let Some(marker) = markers.iter().find(|range| {
        if backwards {
            range.start <= caret && caret < range.end
        } else {
            range.start < caret && caret <= range.end
        }
    }) else {
        return;
    };
    let target = if backwards {
        previous_composed_character(&source, marker.start)
            .map(|range| range.start)
            .unwrap_or(marker.end)
    } else if marker.end < source.len() {
        let native = NSString::from_str(&source);
        let position = source[..marker.end].encode_utf16().count();
        let range = native.rangeOfComposedCharacterSequenceAtIndex(position);
        byte_for_utf16(&source, range.location + range.length)
    } else {
        marker.start
    };
    text.setSelectedRange(NSRange::new(source[..target].encode_utf16().count(), 0));
}
unsafe fn empty_heading_enter(text: &NSTextView) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || !text.isEditable() {
        return false;
    }
    let source = text.string().to_string();
    let selection: NSRange = msg_send![text, selectedRange];
    let Some((prefix, content, _)) = heading_at(&source, selection) else {
        return false;
    };
    if !content.is_empty() {
        return false;
    }
    own_insert(text, "", utf16_range(&source, prefix));
    true
}

pub(crate) fn heading_size(level: u8) -> f64 {
    match level {
        1 => 30.0,
        2 => 24.0,
        3 => 20.0,
        _ => 17.0,
    }
}
unsafe fn settle_rule_selection(text: &NSTextView) -> bool {
    let marked: bool = msg_send![text, hasMarkedText];
    if marked || text.selectedRanges().count() != 1 {
        return false;
    }
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    if is_native {
        let editor = &*(text as *const NSTextView as *const MarkdownEditor);
        let model = editor.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        if editor.ivars().typing_rule.get().is_some() && editor.rule_being_typed(source).is_some() {
            return false;
        }
        let selection: NSRange = msg_send![text, selectedRange];
        let bytes = model.offsets.byte_for_utf16(selection.location)..model.offsets.byte_for_utf16(selection.location + selection.length);
        let Some(caret) = markdown_shortcuts::rule_selection_caret(source, bytes) else { return false };
        text.setSelectedRange(NSRange::new(model.offsets.utf16_offset(caret), 0));
        return true;
    }
    let source = copy_text_utf8(text);
    let selection: NSRange = msg_send![text, selectedRange];
    let bytes = byte_for_utf16(&source, selection.location)..byte_for_utf16(&source, selection.location + selection.length);
    let Some(caret) = markdown_shortcuts::rule_selection_caret(&source, bytes) else { return false };
    text.setSelectedRange(NSRange::new(source[..caret].encode_utf16().count(), 0));
    true
}

#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "QuickLookUI", kind = "framework")]
unsafe extern "C" {}

// The full-width editor starts at the document edge. AppKit adds 5 pt of
// line-fragment padding, aligning text at x=30 with the title label.
const EDITOR_INSET: f64 = 25.0;
const LINE_PADDING: f64 = 5.0;
/// The space under a rule's line. Its bar is drawn in the middle of both.
const RULE_SPACING: f64 = 8.0;
// The room above the first line of a note.
const EDITOR_TOP_INSET: f64 = 18.0;

define_class!(
    // The scroll view of a note. When the find bar closes AppKit hands the
    // keyboard to the next view in the window, which may be one that is not
    // even shown; it goes back to the note, where the match is.
    #[unsafe(super(NSScrollView, NSView, NSResponder))]
    #[name = "StologyNoteScroll"]
    #[thread_kind = MainThreadOnly]
    struct NoteScroll;
    impl NoteScroll {
        #[unsafe(method(setFindBarVisible:))]
        fn set_find_bar_visible(&self, visible: bool) { guarded((), || unsafe {
            let _: () = msg_send![super(self), setFindBarVisible: visible];
            let (false, Some(window), Some(note)) = (visible, self.window(), self.documentView()) else { return };
            if !note.isHiddenOrHasHiddenAncestor() {
                window.makeFirstResponder(Some(&note));
            }
        })}
    }
);

pub unsafe fn make_editor(frame: NSRect) -> (Retained<NSScrollView>, Retained<NSTextView>) {
    install_grid_context_filter();
    let mtm = MainThreadMarker::new().expect("editor must be created on main thread");
    let scroll: Retained<NoteScroll> = msg_send![NoteScroll::alloc(mtm), initWithFrame: frame];
    let scroll: Retained<NSScrollView> = Retained::into_super(scroll);
    // The note scrolls without a visible bar.
    scroll.setHasVerticalScroller(false);
    scroll.setHasHorizontalScroller(false);
    scroll.setDrawsBackground(true);
    scroll.setBackgroundColor(&NSColor::whiteColor());
    scroll.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let allocated = MarkdownEditor::alloc(mtm).set_ivars(EditorState::default());
    let text: Retained<MarkdownEditor> =
        msg_send![super(allocated), initUsingTextLayoutManager:true];
    let center = objc2_foundation::NSNotificationCenter::defaultCenter();
    for name in ["NSUndoManagerDidUndoChangeNotification", "NSUndoManagerDidRedoChangeNotification"] {
        center.addObserver_selector_name_object(
            &text, sel!(stologyUndoChanged:), Some(&NSString::from_str(name)), None);
    }
    if let Some(storage) = text.textStorage() {
        center.addObserver_selector_name_object(
            &text,
            sel!(stologyStorageEdited:),
            Some(&NSString::from_str("NSTextStorageDidProcessEditingNotification")),
            Some(&storage),
        );
    }
    let text: Retained<NSTextView> = Retained::into_super(text);
    text.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), frame.size));
    text.setMinSize(NSSize::new(0.0, frame.size.height));
    text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
    text.setVerticallyResizable(true);
    text.setHorizontallyResizable(false);
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    text.setTextContainerInset(NSSize::new(EDITOR_INSET, EDITOR_TOP_INSET));
    if let Some(container) = text.textContainer() {
        container.setWidthTracksTextView(true);
        container.setLineFragmentPadding(LINE_PADDING);
        container.setContainerSize(NSSize::new(
            (frame.size.width - 2.0 * EDITOR_INSET).max(80.0),
            f64::MAX,
        ));
    }
    text.setRichText(false);
    text.setImportsGraphics(false);
    text.setAllowsUndo(true);
    text.setUsesFontPanel(false);
    text.setAutomaticQuoteSubstitutionEnabled(false);
    text.setAutomaticDashSubstitutionEnabled(false);
    text.setAutomaticTextReplacementEnabled(false);
    text.setAutomaticSpellingCorrectionEnabled(false);
    text.setAutomaticLinkDetectionEnabled(false);
    text.setAutomaticDataDetectionEnabled(false);
    crate::theme::disable_writing_tools(&text);
    // Keep the note's own colour and underline; TextKit tracks clicks and drags.
    text.setLinkTextAttributes(Some(&NSDictionary::from_slices(
        &[NSCursorAttributeName],
        &[&*NSCursor::pointingHandCursor() as &AnyObject],
    )));
    // ⌘F: the find bar of the text view, over the note's own text.
    text.setUsesFindBar(true);
    text.setIncrementalSearchingEnabled(true);
    text.setFont(Some(&crate::font::regular(16.0)));
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setLineSpacing(6.0);
    text.setDefaultParagraphStyle(Some(&paragraph));
    text.setTextColor(Some(&crate::theme::ink_editor()));
    text.setDrawsBackground(true);
    text.setBackgroundColor(&NSColor::whiteColor());
    // Pointer moves show the block handle beside the block under the pointer.
    let area = NSTrackingArea::initWithRect_options_owner_userInfo(
        NSTrackingArea::alloc(), NSRect::ZERO,
        NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveInKeyWindow | NSTrackingAreaOptions::InVisibleRect,
        Some(&text), None);
    text.addTrackingArea(&area);
    scroll.setDocumentView(Some(&text));
    let clip = scroll.contentView();
    clip.setPostsBoundsChangedNotifications(true);
    center.addObserver_selector_name_object(
        &text,
        sel!(stologyViewportScrolled:),
        Some(&NSString::from_str("NSViewBoundsDidChangeNotification")),
        Some(&clip),
    );
    (scroll, text)
}

#[derive(Debug, Clone, PartialEq)]
enum Treatment {
    Heading(u8),
    Bold,
    Italic,
    Strike,
    Underline,
    /// `<mark>`: Markdown has no highlight of its own.
    Highlight,
    Code,
    CodeBlock,
    Quote,
    List,
    Table,
    Link(String),
    Image,
    Rule,
}
#[derive(Debug, Clone)]
struct Span {
    bytes: Range<usize>,
    treatment: Treatment,
}
fn spans(source: &str) -> Vec<Span> {
    if let Some(s) = with_current_model(source, |m| m.ast().spans.clone()) {
        return s;
    }
    remembered(source, |parsed| &mut parsed.spans, || parse_spans(source))
}
fn parse_spans(source: &str) -> Vec<Span> {
    let mut result: Vec<Span> = Vec::new();
    // Formats written as HTML tags: underline has no Markdown of its own,
    // and the others stand in where Markdown marks cannot hug the text.
    // They follow the spans of the parser.
    let mut tagged: Vec<Span> = Vec::new();
    let mut opened: Vec<(Treatment, usize)> = Vec::new();
    let mut literal_until = 0;
    for (event, bytes) in pulldown_cmark::TextMergeWithOffset::new(parse(source).into_offset_iter()) {
        // The parser can split a URL at punctuation. Look only in ordinary
        // text and keep the note's original offsets, including any escapes.
        match &event {
            Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_) | Tag::Table(_)) => {
                literal_until = literal_until.max(bytes.end);
            }
            Event::Text(_) if bytes.start >= literal_until => {
                let raw = &source[bytes.clone()];
                for address in bare_urls(raw, false) {
                    result.push(Span {
                        bytes: bytes.start + address.start..bytes.start + address.end,
                        treatment: Treatment::Link(raw[address].to_owned()),
                    });
                }
            }
            _ => {}
        }
        let treatment = match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let raw = &source[bytes.clone()];
                // Only explicit ATX headings are styled. A following '-' or
                // '=' line must never resize the paragraph being edited.
                if heading_prefix(raw).is_none() {
                    // A block never depends on the one above it: `---`
                    // under a text line is still a rule.
                    if let Some(bytes) = markdown_shortcuts::rule_under_text(source, &bytes) {
                        result.push(Span { bytes, treatment: Treatment::Rule });
                    }
                    continue;
                }
                Treatment::Heading(level as u8)
            }
            Event::Start(Tag::Strong) => Treatment::Bold,
            Event::Start(Tag::Emphasis) => Treatment::Italic,
            Event::Start(Tag::Strikethrough) => {
                // GFM also strikes text between single tildes. In a note a
                // lone `~` marks a range ("월~금 9시~18시"); only `~~` is
                // formatting, and the two-character marks are what the
                // rest of the editor hides and removes.
                let raw = &source[bytes.clone()];
                if raw.len() < 4 || !raw.starts_with("~~") || !raw.ends_with("~~") {
                    continue;
                }
                Treatment::Strike
            }
            // Text that begins with a tab or four spaces is a code block in
            // Markdown. In a note it is text someone indented or pasted:
            // code is written between fences.
            Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Indented)) => continue,
            Event::Start(Tag::CodeBlock(_)) => Treatment::CodeBlock,
            Event::Code(_) => Treatment::Code,
            Event::Start(Tag::BlockQuote(_)) => Treatment::Quote,
            Event::Start(Tag::List(_)) => Treatment::List,
            Event::Start(Tag::Table(_)) => Treatment::Table,
            Event::Start(Tag::Link { dest_url, .. }) => Treatment::Link(dest_url.to_string()),
            Event::Start(Tag::Image { .. }) => Treatment::Image,
            Event::Rule => Treatment::Rule,
            Event::InlineHtml(html) => {
                let html = html.as_ref();
                let (name, closing) = match html.strip_prefix("</") {
                    Some(name) => (name, true),
                    None => (html.strip_prefix('<').unwrap_or(""), false),
                };
                let treatment = match name.strip_suffix('>') {
                    Some("u") => Treatment::Underline,
                    Some("mark") => Treatment::Highlight,
                    Some("b" | "strong") => Treatment::Bold,
                    Some("i" | "em") => Treatment::Italic,
                    Some("s" | "del") => Treatment::Strike,
                    _ => continue,
                };
                if !closing {
                    opened.push((treatment, bytes.start));
                } else if let Some(at) = opened.iter().rposition(|(open, _)| *open == treatment) {
                    let (treatment, start) = opened.remove(at);
                    tagged.push(Span { bytes: start..bytes.end, treatment });
                }
                continue;
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {
                opened.clear();
                continue;
            }
            _ => continue,
        };
        result.push(Span { bytes, treatment });
    }
    result.append(&mut tagged);
    result
}
thread_local! {
    /// Byte-to-UTF-16 offsets of the notes being styled, innermost last, and
    /// what the parsers found in each.
    static OFFSETS: RefCell<Vec<(*const u8, usize, Vec<u32>, Parsed)>> = const { RefCell::new(Vec::new()) };
    static CURRENT_MODEL: RefCell<Vec<std::rc::Rc<DocumentModel>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
struct OffsetMap {
    table: Vec<u32>,
}

impl OffsetMap {
    fn new(source: &str) -> Self {
        let mut table = vec![0u32; source.len() + 1];
        let mut units = 0u32;
        for (byte, c) in source.char_indices() {
            table[byte..byte + c.len_utf8()].fill(units);
            units += c.len_utf16() as u32;
        }
        table[source.len()] = units;
        Self { table }
    }

    #[inline]
    fn utf16_offset(&self, byte: usize) -> usize {
        self.table[byte] as usize
    }

    #[inline]
    fn utf16_range(&self, bytes: Range<usize>) -> NSRange {
        let start = self.table[bytes.start] as usize;
        NSRange::new(start, self.table[bytes.end] as usize - start)
    }

    #[inline]
    fn byte_for_utf16(&self, offset: usize) -> usize {
        self.table.partition_point(|&u| (u as usize) < offset).min(self.table.len() - 1)
    }
}

struct ParsedAst {
    spans: Vec<Span>,
    lines: Vec<markdown_shortcuts::BlockLine>,
    tasks: Vec<(bool, Range<usize>)>,
    codes: Vec<CodeBlock>,
    code_inputs: Vec<code_highlight::CodeBlockInput>,
    tables: Vec<InlineTableSpec>,
    images: Vec<image_edit::markdown::ImageLink>,
    rules: Vec<Range<usize>>,
    blocks: std::rc::Rc<Vec<note_blocks::Block>>,
}

struct DocumentModel {
    edit_generation: u64,
    source_utf16_len: usize,
    source_len: usize,
    fingerprint: u64,
    source: std::sync::Arc<String>,
    offsets: OffsetMap,
    trailing_blank_utf16: usize,
    ast: RefCell<Option<std::rc::Rc<ParsedAst>>>,
}

impl DocumentModel {
    fn new_ephemeral(source: &str) -> std::rc::Rc<Self> {
        let offsets = OffsetMap::new(source);
        let trailing_blank_utf16 = offsets.utf16_offset(trailing_blank_start(source));
        std::rc::Rc::new(Self {
            edit_generation: 0,
            source_utf16_len: offsets.table.last().copied().unwrap_or(0) as usize,
            source_len: source.len(),
            fingerprint: fingerprint(source),
            source: std::sync::Arc::new(source.to_owned()),
            offsets,
            trailing_blank_utf16,
            ast: RefCell::new(None),
        })
    }

    fn ast(&self) -> std::rc::Rc<ParsedAst> {
        if let Some(existing) = self.ast.borrow().as_ref() {
            return existing.clone();
        }
        let parsed = std::rc::Rc::new(ParsedAst::parse(&self.source));
        *self.ast.borrow_mut() = Some(parsed.clone());
        parsed
    }
}

struct DocumentModelGuard;
impl DocumentModelGuard {
    fn push(model: std::rc::Rc<DocumentModel>) -> Self {
        CURRENT_MODEL.with(|stack| stack.borrow_mut().push(model));
        Self
    }
}
impl Drop for DocumentModelGuard {
    fn drop(&mut self) {
        CURRENT_MODEL.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

fn with_current_model<R>(source: &str, f: impl FnOnce(&DocumentModel) -> R) -> Option<R> {
    let model = CURRENT_MODEL.with(|stack| {
        stack
            .borrow()
            .iter()
            .rev()
            .find(|m| m.source.as_ptr() == source.as_ptr() && m.source.len() == source.len())
            .cloned()
    })?;
    Some(f(&model))
}

fn fingerprint_for(source: &str) -> u64 {
    with_current_model(source, |m| m.fingerprint).unwrap_or_else(|| fingerprint(source))
}

fn image_link_from_event(
    source: &str,
    bytes: Range<usize>,
    dest_url: &str,
    title: &str,
) -> image_edit::markdown::ImageLink {
    let mut image = image_edit::markdown::ImageLink {
        alt: source[bytes.clone()]
            .strip_prefix("![")
            .and_then(|s| s.split_once(']'))
            .map(|(s, _)| s.to_owned())
            .unwrap_or_default(),
        bytes,
        destination: dest_url.to_owned(),
        title: title.to_owned(),
        width: None,
        x: 0.0,
        y: 0.0,
        wrap: false,
        beside: 1,
    };
    if let Some((_, metadata)) = image.title.split_once("stology:") {
        for field in metadata.split(';') {
            if let Some((key, value)) = field.split_once('=') {
                match key {
                    "width" => {
                        image.width = value
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite())
                            .map(|v| v.clamp(32.0, 4096.0))
                    }
                    "x" => {
                        image.x = value
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0)
                            .clamp(0.0, 1.0)
                    }
                    "y" => {
                        image.y = value
                            .parse::<f64>()
                            .ok()
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0)
                            .clamp(-1_000_000.0, 1_000_000.0)
                    }
                    "wrap" => image.wrap = value == "1",
                    "beside" => image.beside = value.parse::<usize>().map_or(1, |n| n.clamp(1, 9999)),
                    _ => (),
                }
            }
        }
    }
    image
}

impl ParsedAst {
    /// Single-pass `pulldown_cmark` parse + single line pass producing all
    /// editor structures (`spans`, `lines`, `tasks`, `codes`, `code_inputs`,
    /// `tables`, `images`, `rules`, `blocks`) together.
    fn parse(source: &str) -> Self {
        let mut spans: Vec<Span> = Vec::new();
        let mut tagged: Vec<Span> = Vec::new();
        let mut opened: Vec<(Treatment, usize)> = Vec::new();
        let mut literal_until = 0usize;
        let mut pending_text: Option<Range<usize>> = None;

        let mut excluded: Vec<Range<usize>> = Vec::new();
        let mut tasks: Vec<(bool, Range<usize>)> = Vec::new();
        let mut codes: Vec<CodeBlock> = Vec::new();
        let mut code_inputs: Vec<code_highlight::CodeBlockInput> = Vec::new();
        let mut active_code: Option<(String, Range<usize>, Vec<code_highlight::CodeFragment>)> = None;
        let mut rules: Vec<Range<usize>> = Vec::new();
        let mut images: Vec<image_edit::markdown::ImageLink> = Vec::new();

        let mut tables: Vec<InlineTableSpec> = Vec::new();
        let mut active_table: Option<InlineTableSpec> = None;
        let mut row: Vec<String> = Vec::new();
        let mut row_ranges: Vec<Range<usize>> = Vec::new();
        let mut cell_range = 0..0;
        let mut cell = String::new();
        let mut open_styles: Vec<(Treatment, usize)> = Vec::new();
        let mut runs: Vec<Span> = Vec::new();

        let flush_pending_text = |pending: &mut Option<Range<usize>>, spans: &mut Vec<Span>| {
            if let Some(bytes) = pending.take() {
                let raw = &source[bytes.clone()];
                for address in bare_urls(raw, false) {
                    spans.push(Span {
                        bytes: bytes.start + address.start..bytes.start + address.end,
                        treatment: Treatment::Link(raw[address].to_owned()),
                    });
                }
            }
        };

        for (event, bytes) in parse(source).into_offset_iter() {
            if !matches!(&event, Event::Text(_)) {
                flush_pending_text(&mut pending_text, &mut spans);
            }

            // 1. Collect excluded ranges for `block_lines`.
            if matches!(
                &event,
                Event::Start(Tag::CodeBlock(_) | Tag::Table(_)) | Event::Rule
            ) {
                excluded.push(bytes.clone());
            }

            // 2. Collect code blocks & code fragments for highlighting.
            match &event {
                Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Fenced(info))) => {
                    active_code = Some((info.as_ref().to_owned(), bytes.clone(), Vec::new()));
                }
                Event::Text(code) => {
                    if let Some((_, _, fragments)) = active_code.as_mut() {
                        let synthesized = if source.get(bytes.clone()) == Some(code.as_ref()) {
                            None
                        } else {
                            Some(code.as_ref().to_owned())
                        };
                        fragments.push(code_highlight::CodeFragment {
                            bytes: bytes.clone(),
                            synthesized,
                        });
                    }
                }
                Event::End(TagEnd::CodeBlock) => {
                    if let Some((info, block_bytes, fragments)) = active_code.take() {
                        let text_end = fragments.last().map(|text| text.bytes.end);
                        if let Some(code) = parsed_code_block(source, block_bytes.clone(), &info, text_end) {
                            codes.push(code);
                        }
                        code_inputs.push(code_highlight::CodeBlockInput {
                            info,
                            bytes: block_bytes,
                            fragments,
                        });
                    }
                }
                _ => {}
            }

            // 3. Collect tasks, rules, images.
            match &event {
                Event::TaskListMarker(checked) => tasks.push((*checked, bytes.clone())),
                Event::Rule => rules.push(bytes.clone()),
                Event::Start(Tag::Heading { .. }) => {
                    if let Some(rule) = markdown_shortcuts::rule_under_text(source, &bytes) {
                        rules.push(rule);
                    }
                }
                Event::Start(Tag::Image { dest_url, title, .. }) => {
                    images.push(image_link_from_event(source, bytes.clone(), dest_url, title));
                }
                _ => {}
            }

            // 4. Collect tables (`parse_table_previews` state machine).
            match &event {
                Event::Start(Tag::Table(alignments)) => {
                    active_table = Some(InlineTableSpec {
                        styles: Default::default(),
                        alignments: alignments.clone(),
                        layout: serde_json::json!({}),
                        marker: None,
                        bytes: bytes.clone(),
                        rows: Vec::new(),
                        cell_ranges: Vec::new(),
                        x: 0.0,
                        limit: f64::MAX,
                        spacing: 0.0,
                    });
                }
                Event::Start(Tag::TableHead | Tag::TableRow) => {
                    row.clear();
                    row_ranges.clear();
                }
                Event::Start(Tag::TableCell) => {
                    cell.clear();
                    open_styles.clear();
                    runs.clear();
                    let raw = &source[bytes.clone()];
                    let leading = raw.len() - raw.trim_start_matches([' ', '\t']).len();
                    let trimmed = raw.trim_matches([' ', '\t']);
                    cell_range = bytes.start + leading..bytes.start + leading + trimmed.len();
                }
                Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) if active_table.is_some() => {
                    if matches!(tag, Tag::Strikethrough) && !source[bytes.clone()].starts_with("~~") {
                        cell.push('~');
                    } else {
                        let kind = match tag {
                            Tag::Strong => Treatment::Bold,
                            Tag::Emphasis => Treatment::Italic,
                            _ => Treatment::Strike,
                        };
                        open_styles.push((kind, cell.len()));
                    }
                }
                Event::End(tag @ (TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough)) if active_table.is_some() => {
                    if matches!(tag, TagEnd::Strikethrough) && !source[bytes.clone()].starts_with("~~") {
                        cell.push('~');
                    } else {
                        let kind = match tag {
                            TagEnd::Strong => Treatment::Bold,
                            TagEnd::Emphasis => Treatment::Italic,
                            _ => Treatment::Strike,
                        };
                        finish_grid_run(&mut open_styles, &mut runs, kind, cell.len());
                    }
                }
                Event::InlineHtml(value) if active_table.is_some() => {
                    if let Some((kind, closing)) = grid_html_style(value) {
                        if closing {
                            finish_grid_run(&mut open_styles, &mut runs, kind, cell.len());
                        } else {
                            open_styles.push((kind, cell.len()));
                        }
                    } else if matches!(value.to_ascii_lowercase().as_str(), "<br>" | "<br/>" | "<br />") {
                        cell.push('\n');
                    } else if let Some(t) = active_table.as_mut() {
                        if t.rows.is_empty() && row.is_empty() && bytes.start == cell_range.start {
                            if let Some(json) = value.strip_prefix("<!--stology-grid ").and_then(|s| s.strip_suffix("-->")) {
                                if let Ok(v @ serde_json::Value::Object(_)) = serde_json::from_str(json) {
                                    t.layout = v;
                                    cell_range.start = bytes.end;
                                    t.marker = Some(bytes.clone());
                                }
                            }
                        }
                    }
                }
                Event::Text(value) if active_table.is_some() => cell.push_str(value),
                Event::Code(value) if active_table.is_some() => {
                    let start = cell.len();
                    cell.push_str(value);
                    runs.push(Span {
                        bytes: start..cell.len(),
                        treatment: Treatment::Code,
                    });
                }
                Event::SoftBreak | Event::HardBreak if active_table.is_some() => cell.push(' '),
                Event::End(TagEnd::TableCell) => {
                    if let Some(t) = &mut active_table {
                        if !runs.is_empty() {
                            t.styles.insert((t.rows.len(), row.len()), std::mem::take(&mut runs));
                        }
                    }
                    row.push(cell.clone());
                    row_ranges.push(cell_range.clone());
                }
                Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                    if let Some(t) = &mut active_table {
                        t.rows.push(row.clone());
                        t.cell_ranges.push(row_ranges.clone());
                    }
                }
                Event::End(TagEnd::Table) => {
                    if let Some(t) = active_table.take() {
                        if t.rows.len() <= 100 && t.rows.iter().all(|r| r.len() <= 16) {
                            tables.push(t);
                        }
                    }
                }
                _ => {}
            }

            // 5. Collect `spans` (`parse_spans` logic).
            match &event {
                Event::Start(Tag::Link { .. } | Tag::Image { .. } | Tag::CodeBlock(_) | Tag::Table(_)) => {
                    literal_until = literal_until.max(bytes.end);
                }
                Event::Text(_) => {
                    if bytes.start >= literal_until {
                        if let Some(prev) = &mut pending_text {
                            if prev.end == bytes.start {
                                prev.end = bytes.end;
                            } else {
                                flush_pending_text(&mut pending_text, &mut spans);
                                pending_text = Some(bytes.clone());
                            }
                        } else {
                            pending_text = Some(bytes.clone());
                        }
                    } else {
                        flush_pending_text(&mut pending_text, &mut spans);
                    }
                    continue;
                }
                _ => {}
            }
            let treatment = match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    let raw = &source[bytes.clone()];
                    if heading_prefix(raw).is_none() {
                        if let Some(rule_bytes) = markdown_shortcuts::rule_under_text(source, &bytes) {
                            spans.push(Span {
                                bytes: rule_bytes,
                                treatment: Treatment::Rule,
                            });
                        }
                        continue;
                    }
                    Treatment::Heading(level as u8)
                }
                Event::Start(Tag::Strong) => Treatment::Bold,
                Event::Start(Tag::Emphasis) => Treatment::Italic,
                Event::Start(Tag::Strikethrough) => {
                    let raw = &source[bytes.clone()];
                    if raw.len() < 4 || !raw.starts_with("~~") || !raw.ends_with("~~") {
                        continue;
                    }
                    Treatment::Strike
                }
                Event::Start(Tag::CodeBlock(pulldown_cmark::CodeBlockKind::Indented)) => continue,
                Event::Start(Tag::CodeBlock(_)) => Treatment::CodeBlock,
                Event::Code(_) => Treatment::Code,
                Event::Start(Tag::BlockQuote(_)) => Treatment::Quote,
                Event::Start(Tag::List(_)) => Treatment::List,
                Event::Start(Tag::Table(_)) => Treatment::Table,
                Event::Start(Tag::Link { dest_url, .. }) => Treatment::Link(dest_url.to_string()),
                Event::Start(Tag::Image { .. }) => Treatment::Image,
                Event::Rule => Treatment::Rule,
                Event::InlineHtml(html) => {
                    let html = html.as_ref();
                    let (name, closing) = match html.strip_prefix("</") {
                        Some(name) => (name, true),
                        None => (html.strip_prefix('<').unwrap_or(""), false),
                    };
                    let treatment = match name.strip_suffix('>') {
                        Some("u") => Treatment::Underline,
                        Some("mark") => Treatment::Highlight,
                        Some("b" | "strong") => Treatment::Bold,
                        Some("i" | "em") => Treatment::Italic,
                        Some("s" | "del") => Treatment::Strike,
                        _ => continue,
                    };
                    if !closing {
                        opened.push((treatment, bytes.start));
                    } else if let Some(at) = opened.iter().rposition(|(open, _)| *open == treatment) {
                        let (treatment, start) = opened.remove(at);
                        tagged.push(Span {
                            bytes: start..bytes.end,
                            treatment,
                        });
                    }
                    continue;
                }
                Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => {
                    opened.clear();
                    continue;
                }
                _ => continue,
            };
            spans.push(Span { bytes, treatment });
        }
        flush_pending_text(&mut pending_text, &mut spans);
        spans.append(&mut tagged);

        let lines = markdown_shortcuts::blocks_from_excluded(source, &excluded);
        let blocks = std::rc::Rc::new(note_structure_from_parts(
            source, &codes, &tables, &images, &spans, &lines,
        ));
        Self {
            spans,
            lines,
            tasks,
            codes,
            code_inputs,
            tables,
            images,
            rules,
            blocks,
        }
    }
}

fn parsed_code_block(source: &str, bytes: Range<usize>, info: &str, text_end: Option<usize>) -> Option<CodeBlock> {
    let raw = &source[bytes.clone()];
    let first_end = raw.find('\n')? + 1;
    let indent = raw.bytes().take_while(|b| *b == b' ').count();
    if indent > 3 {
        return None;
    }
    let fence: String = raw[indent..]
        .chars()
        .take_while(|c| *c == '`' || *c == '~')
        .collect();
    if fence.len() < 3 {
        return None;
    }
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let last = trimmed.rfind('\n').map(|i| i + 1).unwrap_or(trimmed.len());
    let close = if last >= first_end && markdown_input::has_closing_fence(source, &bytes, text_end) {
        bytes.start + last..bytes.end
    } else {
        bytes.end..bytes.end
    };
    let language = code_highlight::effective_language(
        info,
        &source[bytes.start + first_end..close.start],
    );
    Some(CodeBlock {
        open: bytes.start..bytes.start + first_end,
        close,
        language,
        fence: format!("{}{}", " ".repeat(indent), fence),
        bytes,
    })
}

fn note_structure_from_parts(
    source: &str,
    codes: &[CodeBlock],
    tables: &[InlineTableSpec],
    images: &[image_edit::markdown::ImageLink],
    spans: &[Span],
    lines: &[markdown_shortcuts::BlockLine],
) -> Vec<note_blocks::Block> {
    use note_blocks::Kind;
    let mut structures: Vec<(Range<usize>, Kind)> = codes
        .iter()
        .map(|code| (code.bytes.clone(), Kind::Code))
        .collect();
    structures.extend(tables.iter().map(|table| (table.bytes.clone(), Kind::Table)));
    structures.extend(
        images
            .iter()
            .filter(|image| standalone(source, &image.bytes))
            .map(|image| (image.bytes.clone(), Kind::Image)),
    );
    structures.extend(
        spans
            .iter()
            .filter(|span| span.treatment == Treatment::Rule)
            .map(|span| (span.bytes.clone(), Kind::Rule)),
    );
    structures.sort_by_key(|(range, _)| range.start);
    let mut end = 0;
    structures.retain(|(range, _)| {
        let outside = range.start >= end;
        if outside {
            end = range.end;
        }
        outside
    });
    let mut blocks = note_blocks::blocks(source, &structures);
    if source.contains("> ") {
        note_blocks::join_gaps(&mut blocks, &markdown_shortcuts::quote_gaps(source, lines));
    }
    blocks
}

fn rules_cached(source: &str) -> Vec<Range<usize>> {
    with_current_model(source, |m| m.ast().rules.clone())
        .unwrap_or_else(|| markdown_shortcuts::rules(source))
}

fn images_cached(source: &str) -> Vec<image_edit::markdown::ImageLink> {
    with_current_model(source, |m| m.ast().images.clone())
        .unwrap_or_else(|| image_edit::markdown::images(source))
}

fn try_preceding_block_cached(
    source: &str,
    caret: usize,
    check_table: &dyn Fn(&Range<usize>) -> bool,
    check_fence: &dyn Fn(&Range<usize>) -> bool,
    check_image: &dyn Fn(&Range<usize>, &str) -> bool,
) -> Option<Option<Range<usize>>> {
    with_current_model(source, |m| {
        let ast = m.ast();
        for t in &ast.tables {
            if check_table(&t.bytes) {
                return Some(t.bytes.start..caret);
            }
        }
        for c in &ast.code_inputs {
            if check_fence(&c.bytes) {
                return Some(c.bytes.start..caret);
            }
        }
        for img in &ast.images {
            if check_image(&img.bytes, &img.destination) {
                return Some(img.bytes.start..caret);
            }
        }
        None
    })
}

/// What the parsers found in a note being styled. A pass asks each of them
/// about the same text several times over, the arrangement of blocks alone
/// asks all four, and parsing a long note again each time was a tenth of
/// the pass.
#[derive(Default)]
struct Parsed {
    spans: Option<Vec<Span>>,
    codes: Option<Vec<CodeBlock>>,
    tables: Option<Vec<InlineTableSpec>>,
    lines: Option<Vec<markdown_shortcuts::BlockLine>>,
}
/// What `parse` finds in `source`: found once while an `OffsetTable` of this
/// exact string lives, which holds the string as it is.
fn remembered<T: Clone>(source: &str, slot: fn(&mut Parsed) -> &mut Option<T>, parse: impl FnOnce() -> T) -> T {
    let entry = |tables: &mut Vec<(*const u8, usize, Vec<u32>, Parsed)>, then: &mut dyn FnMut(&mut Option<T>)| {
        if let Some(entry) = tables.iter_mut().rev().find(|(start, length, _, _)| *start == source.as_ptr() && *length == source.len()) {
            then(slot(&mut entry.3));
        }
    };
    let mut known = None;
    OFFSETS.with(|tables| entry(&mut tables.borrow_mut(), &mut |found| known = found.clone()));
    if let Some(known) = known {
        return known;
    }
    // Not while the table is borrowed: a parser asks another one.
    let parsed = parse();
    OFFSETS.with(|tables| entry(&mut tables.borrow_mut(), &mut |found| *found = Some(parsed.clone())));
    parsed
}
fn block_lines(source: &str) -> Vec<markdown_shortcuts::BlockLine> {
    if let Some(lines) = with_current_model(source, |m| m.ast().lines.clone()) {
        return lines;
    }
    remembered(source, |parsed| &mut parsed.lines, || markdown_shortcuts::blocks(source))
}
/// While this lives, `utf16_offset` answers for this exact string from a table
/// instead of counting from the start of the note on every call.
struct OffsetTable<'a>(std::marker::PhantomData<&'a str>);
impl<'a> OffsetTable<'a> {
    fn new(source: &'a str) -> Self {
        let mut table = vec![0u32; source.len() + 1];
        let mut units = 0u32;
        for (byte, c) in source.char_indices() {
            table[byte..byte + c.len_utf8()].fill(units);
            units += c.len_utf16() as u32;
        }
        table[source.len()] = units;
        OFFSETS.with(|tables| tables.borrow_mut().push((source.as_ptr(), source.len(), table, Parsed::default())));
        Self(std::marker::PhantomData)
    }
}
impl Drop for OffsetTable<'_> {
    fn drop(&mut self) {
        OFFSETS.with(|tables| { tables.borrow_mut().pop(); });
    }
}
fn utf16_offset(source: &str, byte: usize) -> usize {
    if let Some(units) = with_current_model(source, |m| m.offsets.utf16_offset(byte)) {
        return units;
    }
    let known = OFFSETS.with(|tables| {
        tables.borrow().iter().rev()
            .find(|(start, length, _, _)| *start == source.as_ptr() && *length == source.len())
            .map(|(_, _, table, _)| table[byte] as usize)
    });
    known.unwrap_or_else(|| source[..byte].encode_utf16().count())
}
fn utf16_range(source: &str, bytes: Range<usize>) -> NSRange {
    let start = utf16_offset(source, bytes.start);
    NSRange::new(start, utf16_offset(source, bytes.end) - start)
}

fn byte_for_utf16(source: &str, offset: usize) -> usize {
    if let Some(byte) = with_current_model(source, |m| m.offsets.byte_for_utf16(offset)) {
        return byte;
    }
    let known = OFFSETS.with(|tables| {
        tables.borrow().iter().rev()
            .find(|(start, length, _, _)| *start == source.as_ptr() && *length == source.len())
            .map(|(_, _, table, _)| table.partition_point(|&u| (u as usize) < offset).min(table.len().saturating_sub(1)))
    });
    if let Some(byte) = known {
        return byte;
    }
    let mut units = 0;
    for (byte, c) in source.char_indices() {
        if units >= offset {
            return byte;
        }
        units += c.len_utf16();
    }
    source.len()
}
/// The font with a trait, as `apply_font_trait` would give it to text.
unsafe fn font_with_trait(font: &NSFont, trait_mask: NSFontTraitMask) -> Retained<NSFont> {
    let sample = objc2_foundation::NSMutableAttributedString::initWithString(
        objc2_foundation::NSMutableAttributedString::alloc(),
        &NSString::from_str("x"),
    );
    let all = NSRange::new(0, 1);
    sample.addAttribute_value_range(NSFontAttributeName, font, all);
    apply_font_trait(&sample, all, trait_mask);
    let styled: Option<Retained<NSFont>> = msg_send![&*sample, attribute:NSFontAttributeName, atIndex:0usize, effectiveRange:std::ptr::null_mut::<NSRange>()];
    styled.unwrap_or_else(|| font.retain())
}
unsafe fn apply_font_trait(storage: &objc2_foundation::NSMutableAttributedString, range: NSRange, trait_mask: NSFontTraitMask) {
    let manager = NSFontManager::sharedFontManager(MainThreadMarker::new().unwrap());
    let mut cursor = range.location;
    let end = range.location + range.length;
    while cursor < end {
        let mut effective = NSRange::new(0, 0);
        let current: Option<Retained<NSFont>> = msg_send![storage,attribute:NSFontAttributeName,atIndex:cursor,effectiveRange:&mut effective];
        let next = (effective.location + effective.length)
            .min(end)
            .max(cursor + 1);
        let font = current.unwrap_or_else(|| crate::font::regular(16.0));
        let run = NSRange::new(cursor, next - cursor);
        // A note has a handful of faces, and asking AppKit to convert one
        // costs more than writing it to the text.
        thread_local! {
            static CONVERTED: RefCell<Vec<(Retained<NSFont>, usize, Retained<NSFont>)>> = const { RefCell::new(Vec::new()) };
        }
        let known = CONVERTED.with(|known| known.borrow().iter()
            .find(|(from, mask, _)| Retained::as_ptr(from) == Retained::as_ptr(&font) && *mask == trait_mask.0)
            .map(|(_, _, to)| to.clone()));
        if let Some(known) = known {
            storage.addAttribute_value_range(NSFontAttributeName, &known, run);
            cursor = next;
            continue;
        }
        let mut converted = manager.convertFont_toHaveTrait(&font, trait_mask);
        // SUIT has no italic face. AppKit then returns an upright font, so
        // provide a presentation-only slant without changing its family/weight.
        // Use a font transform because TextKit 2 ignores NSObliqueness.
        if trait_mask.contains(NSFontTraitMask::ItalicFontMask)
            && !manager.traitsOfFont(&converted).contains(NSFontTraitMask::ItalicFontMask)
        {
            let size = converted.pointSize();
            let transform = NSAffineTransform::new();
            transform.setTransformStruct(NSAffineTransformStruct {
                m11: size, m12: 0.0, m21: size * 0.2, m22: size, tX: 0.0, tY: 0.0,
            });
            let descriptor = converted.fontDescriptor().fontDescriptorWithMatrix(&transform);
            converted = NSFont::fontWithDescriptor_size(&descriptor, size)
                .unwrap_or(converted);
        }
        CONVERTED.with(|known| {
            let mut known = known.borrow_mut();
            // Sizes come from the note's own few; a table that grows past
            // them starts over.
            if known.len() >= 64 { known.clear(); }
            known.push((font.clone(), trait_mask.0, converted.clone()));
        });
        storage.addAttribute_value_range(NSFontAttributeName, &converted, run);
        cursor = next;
    }
}
/// The font of hidden syntax. Asking AppKit for it again for every hidden
/// range took a third of a styling pass in the running app.
fn concealed_font() -> Retained<NSFont> {
    thread_local! {
        static FONT: Retained<NSFont> = NSFont::systemFontOfSize(0.01);
    }
    FONT.with(Clone::clone)
}
unsafe fn conceal(storage: &objc2_foundation::NSMutableAttributedString, range: NSRange, collapse_lines: bool) {
    if range.length == 0 {
        return;
    }
    // A note hides thousands of marks, and every write to the styled text
    // costs alike: the face and the ink go in one, and the two that take
    // something away are made only where there is something to take.
    thread_local! {
        static HIDDEN: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
            NSDictionary::from_slices(
                &[NSFontAttributeName, NSForegroundColorAttributeName],
                &[&*concealed_font() as &AnyObject, &*NSColor::clearColor() as &AnyObject],
            )
        };
    }
    HIDDEN.with(|hidden| storage.addAttributes_range(hidden, range));
    let mut run = NSRange::new(0, 0);
    let now: Retained<NSDictionary<NSString, AnyObject>> = msg_send![storage, attributesAtIndex:range.location, effectiveRange:&mut run];
    let whole = run.location + run.length >= range.location + range.length;
    if !whole || now.objectForKey(NSBackgroundColorAttributeName).is_some() {
        storage.removeAttribute_range(NSBackgroundColorAttributeName, range);
    }
    // Only the visible label is clickable, never the concealed Markdown.
    if !whole || now.objectForKey(NSLinkAttributeName).is_some() {
        storage.removeAttribute_range(NSLinkAttributeName, range);
    }
    // Hidden syntax contributes no tracking to the visible text.
    if !whole || now.objectForKey(NSKernAttributeName).is_some() {
        storage.removeAttribute_range(NSKernAttributeName, range);
    }
    if collapse_lines {
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(0.01);
        paragraph.setMaximumLineHeight(0.01);
        paragraph.setParagraphSpacing(0.0);
        paragraph.setLineSpacing(0.0);
        storage.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
    }
}

// A heading line made entirely of hidden syntax still needs the height of
// its text. Keep one transparent glyph at full size and cancel its advance.
// A line of body text has its height from its paragraph (`body_line_height`),
// and a glyph kept there would only stand between the caret and the place
// where the first typed character is drawn.
unsafe fn conceal_editable_syntax_in_range(
    storage: &objc2_foundation::NSMutableAttributedString,
    source: &str,
    byte_range: Range<usize>,
    base_utf16: usize,
    mut hidden: Vec<Range<usize>>,
) {
    hidden.retain(|r| r.start >= byte_range.start && r.end <= byte_range.end);
    hidden.sort_unstable_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in hidden {
        if let Some(previous) = merged.last_mut().filter(|previous| range.start <= previous.end) {
            previous.end = previous.end.max(range.end);
        } else {
            merged.push(range);
        }
    }

    let mut anchors = Vec::new();
    let mut ranges = merged.iter().peekable();
    let mut start = byte_range.start;
    for line in source[byte_range].split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let end = start + content.len();
        while ranges.peek().is_some_and(|range| range.end <= start) {
            ranges.next();
        }
        if !content.is_empty() && ranges.peek().is_some_and(|range| range.start <= start && end <= range.end) {
            if let Some((offset, _)) = content.char_indices().next_back() {
                let bytes = start + offset..end;
                let mut anchor = utf16_range(source, bytes.clone());
                anchor.location -= base_utf16;
                let font: Retained<NSFont> = msg_send![storage, attribute:NSFontAttributeName, atIndex:anchor.location, effectiveRange:std::ptr::null_mut::<NSRange>()];
                let attrs = NSDictionary::from_slices(&[NSFontAttributeName], &[&*font as &AnyObject]);
                let width = NSString::from_str(&source[bytes]).sizeWithAttributes(Some(&attrs)).width;
                if font.pointSize() > NOTE_FONT_SIZE {
                    anchors.push((anchor, font, width));
                }
            }
        }
        start += line.len();
    }

    for range in merged {
        let mut r = utf16_range(source, range);
        r.location -= base_utf16;
        conceal(storage, r, false);
    }
    for (range, font, width) in anchors {
        storage.addAttribute_value_range(NSFontAttributeName, &font, range);
        storage.addAttribute_value_range(
            NSKernAttributeName,
            &objc2_foundation::NSNumber::new_f64(-width),
            range,
        );
    }
}

/// Byte offset where the note's trailing run of blank lines begins
/// (the source length when the last line has content).
fn trailing_blank_start(source: &str) -> usize {
    let mut start = 0;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        offset += line.len();
        if !line.trim().is_empty() {
            start = offset;
        }
    }
    start
}
/// What the lines of a note hide inside themselves. The prefixes of list and
/// quote lines come from `markdown_shortcuts::blocks`, and whole hidden lines
/// from the code, table, image and rule parsers.
struct LineSyntax {
    /// The marks around inline text, with those of an image link whose
    /// picture is not drawn: its alt text shows.
    inline: Vec<InlineSyntax>,
    /// The `# ` of each heading and its closing hashes when it has them.
    headings: Vec<(Range<usize>, Option<Range<usize>>)>,
    /// Each task marker with the bullet before it and the space after.
    tasks: Vec<Range<usize>>,
}
impl LineSyntax {
    fn hidden(&self) -> Vec<Range<usize>> {
        let mut hidden: Vec<_> = self.inline.iter()
            .flat_map(|mark| [mark.bytes.start..mark.content.start, mark.content.end..mark.bytes.end])
            .collect();
        for (prefix, closing) in &self.headings {
            hidden.push(prefix.clone());
            hidden.extend(closing.clone());
        }
        hidden.extend(self.tasks.iter().cloned());
        hidden
    }
}
fn line_syntax_with_tasks(
    source: &str,
    spans: &[Span],
    parsed_tasks: Option<&[(bool, Range<usize>)]>,
) -> LineSyntax {
    let mut inline = inline_syntax_in(source, spans);
    let mut headings = Vec::new();
    for span in spans {
        let raw = &source[span.bytes.clone()];
        let start = span.bytes.start;
        match span.treatment {
            Treatment::Heading(_) => {
                let Some((prefix, _)) = heading_prefix(raw) else { continue };
                let end = raw.trim_end_matches(['\r', '\n']).trim_end();
                let hashes = end.bytes().rev().take_while(|b| *b == b'#').count();
                let closing = (hashes > 0
                    && end.len() > hashes
                    && end.as_bytes()[end.len() - hashes - 1].is_ascii_whitespace())
                .then(|| start + end.len() - hashes..start + end.len());
                headings.push((start..start + prefix, closing));
            }
            Treatment::Image if raw.starts_with("![") => {
                // Missing files show the alt text. Without a label leave
                // the source visible so the link can still be repaired.
                if let Some(close) = raw.rfind("](").filter(|&at| at > 2 && !raw[2..at].trim().is_empty()) {
                    inline.push(InlineSyntax { bytes: span.bytes.clone(), content: start + 2..start + close });
                }
            }
            _ => {}
        }
    }
    let mut tasks = Vec::new();
    let push_task = |tasks: &mut Vec<Range<usize>>, range: Range<usize>| {
        let line_start = source[..range.start]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        let prefix = &source[line_start..range.start];
        let leading = prefix
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        let start = if prefix[leading..].trim_end().ends_with(['-', '*', '+']) {
            line_start + leading
        } else {
            range.start
        };
        let end = range.end + usize::from(source.as_bytes().get(range.end) == Some(&b' '));
        tasks.push(start..end);
    };
    if let Some(known) = parsed_tasks {
        for (_, range) in known {
            push_task(&mut tasks, range.clone());
        }
    } else {
        for (event, range) in parse(source).into_offset_iter() {
            if matches!(event, Event::TaskListMarker(_)) {
                push_task(&mut tasks, range);
            }
        }
    }
    LineSyntax { inline, headings, tasks }
}
fn line_syntax(source: &str, spans: &[Span]) -> LineSyntax {
    let known = with_current_model(source, |m| m.ast().tasks.clone());
    line_syntax_with_tasks(source, spans, known.as_deref())
}
#[cfg(test)]
fn hidden_syntax(source: &str) -> Vec<Range<usize>> {
    line_syntax(source, &spans(source)).hidden()
}

/// A link drawn as a picture, with the blank line hidden after it when the
/// picture has lines of its own.
type DrawnImage = (Range<usize>, Option<Range<usize>>);

/// Every hidden run of the note as the atoms that carets and edits keep
/// whole. `tables` and `rules` are whole lines; `naming` is the caret while it
/// stands on the opening line of a code block after the fence marks: that
/// line is being typed, and only its marks are kept until the caret leaves.
#[allow(clippy::too_many_arguments)]
fn note_atoms(
    source: &str,
    syntax: &LineSyntax,
    blocks: &[markdown_shortcuts::BlockLine],
    codes: &[CodeBlock],
    tables: &[Range<usize>],
    rules: &[Range<usize>],
    images: &[DrawnImage],
    naming: Option<usize>,
) -> hidden_atoms::Structure {
    use hidden_atoms::{Atom, Kind};
    let line_start = |at: usize| source[..at].rfind('\n').map_or(0, |n| n + 1);
    let line_end = |at: usize| source[at..].find('\n').map_or(source.len(), |n| at + n + 1);
    // A hidden line that begins after its indentation takes that with it.
    let from_line = |at: usize| {
        let start = line_start(at);
        if source[start..at].trim().is_empty() { start } else { at }
    };
    // And one that stops short of its line break takes that too.
    let to_break = |at: usize| if at > 0 && !source[..at].ends_with('\n') { line_end(at) } else { at };
    // Prefixes of one line that touch are one prefix: `> # `, `1. [ ] `.
    let mut prefixes: Vec<Range<usize>> = blocks.iter().map(|block| block.prefix.clone())
        .chain(syntax.headings.iter().map(|(prefix, _)| prefix.clone()))
        .chain(syntax.tasks.iter().cloned())
        .filter(|prefix| !prefix.is_empty())
        .collect();
    prefixes.sort_by_key(|prefix| prefix.start);
    let mut atoms: Vec<Atom> = Vec::new();
    for prefix in prefixes {
        match atoms.last_mut() {
            Some(last) if prefix.start <= last.bytes.end => last.bytes.end = last.bytes.end.max(prefix.end),
            _ => atoms.push(Atom { bytes: prefix, kind: Kind::Prefix }),
        }
    }
    for mark in &syntax.inline {
        let kind = Kind::Mark { span: mark.bytes.clone(), content: mark.content.clone() };
        atoms.push(Atom { bytes: mark.bytes.start..mark.content.start, kind: kind.clone() });
        atoms.push(Atom { bytes: mark.content.end..mark.bytes.end, kind });
    }
    for bytes in syntax.headings.iter().filter_map(|(_, closing)| closing.clone()) {
        atoms.push(Atom { kind: Kind::Mark { span: bytes.clone(), content: bytes.end..bytes.end }, bytes });
    }
    for code in codes {
        let block = from_line(code.bytes.start)..to_break(code.bytes.end);
        let typed = &source[code.open.clone()];
        let named = code.open.start + code.fence.len()..code.open.start + typed.trim_end_matches(['\r', '\n']).len();
        let naming = naming.is_some_and(|caret| named.start <= caret && caret <= named.end);
        if !naming {
            atoms.push(Atom { bytes: block.start..code.open.end, kind: Kind::Fence { block: block.clone(), opening: true } });
        } else if !code.close.is_empty() {
            // Without its marks, the closing fence of a block that is
            // closed already would open a block over everything below.
            atoms.push(Atom { bytes: block.start..named.start, kind: Kind::Fence { block: block.clone(), opening: true } });
        }
        if !code.close.is_empty() {
            atoms.push(Atom { bytes: code.close.start..to_break(code.close.end), kind: Kind::Fence { block, opening: false } });
        }
    }
    for bytes in tables {
        atoms.push(Atom { bytes: from_line(bytes.start)..to_break(bytes.end), kind: Kind::Table });
    }
    for bytes in rules {
        atoms.push(Atom { bytes: from_line(bytes.start)..to_break(bytes.end), kind: Kind::Drawn });
    }
    for (link, separator) in images {
        if standalone(source, link) {
            let end = separator.as_ref().map_or_else(|| line_end(link.end), |line| line.end);
            atoms.push(Atom { bytes: line_start(link.start)..end, kind: Kind::Drawn });
        } else {
            atoms.push(Atom { bytes: link.clone(), kind: Kind::Object });
        }
    }
    for gap in markdown_shortcuts::quote_gaps(source, blocks) {
        let quote = source[..gap.start].strip_suffix('\n').unwrap_or(&source[..gap.start]);
        let quote = quote.strip_suffix('\r').unwrap_or(quote);
        atoms.push(Atom { bytes: quote.len()..gap.end, kind: Kind::Gap });
    }
    if let Some(row) = markdown_shortcuts::quote_tail(source, blocks) {
        let quote = source[..row].strip_suffix('\n').map_or(row, |quote| quote.strip_suffix('\r').unwrap_or(quote).len());
        atoms.push(Atom { bytes: quote..source.len(), kind: Kind::Tail { row } });
    }
    hidden_atoms::Structure::new(atoms)
}

// Read layout-fragment coordinates rather than IME candidate rectangles.
// firstRectForCharacterRange may return an upstream visible glyph for a fully
// concealed run, which places overlays on the preceding paragraph.
unsafe fn layout_fragment(text: &NSTextView, index: usize) -> Option<Retained<NSTextLayoutFragment>> {
    let manager = text.textLayoutManager()?;
    let content = manager.textContentManager()?;
    let document = content.documentRange();
    let location = content.locationFromLocation_withOffset(&document.location(), index as isize)?;
    manager.textLayoutFragmentForLocation(&location)
}

unsafe fn layout_fragment_rect(text: &NSTextView, index: usize) -> Option<NSRect> {
    Some(fragment_rect(text, &*layout_fragment(text, index)?))
}

unsafe fn laid_out_fragment(text: &NSTextView, index: usize) -> Option<Retained<NSTextLayoutFragment>> {
    let fragment = layout_fragment(text, index)?;
    let lines = fragment_lines(&fragment)?;
    (lines.count() > 0).then_some(fragment)
}

unsafe fn laid_out_fragment_rect(text: &NSTextView, index: usize) -> Option<NSRect> {
    Some(fragment_rect(text, &*laid_out_fragment(text, index)?))
}

unsafe fn ensure_utf16_range_layout(
    manager: &NSTextLayoutManager,
    content: &NSTextContentManager,
    range: NSRange,
) {
    let doc = content.documentRange();
    let Some(start) = content.locationFromLocation_withOffset(&doc.location(), range.location as isize) else {
        return;
    };
    let Some(end) = content.locationFromLocation_withOffset(&doc.location(), (range.location + range.length) as isize) else {
        return;
    };
    let Some(text_range) = NSTextRange::initWithLocation_endLocation(NSTextRange::alloc(), &start, Some(&end)) else {
        return;
    };
    manager.ensureLayoutForRange(&text_range);
}

unsafe fn visible_container_bounds(text: &NSTextView) -> NSRect {
    let origin = text.textContainerOrigin();
    let visible = text.visibleRect();
    let container_width = text
        .textContainer()
        .map_or((text.bounds().size.width - 2.0 * EDITOR_INSET).max(80.0), |c| c.containerSize().width);
    if visible.size.height > 0.0 {
        let pad = (visible.size.height * 0.5).max(200.0);
        let top = (visible.origin.y - origin.y - pad).max(0.0);
        let bottom = visible.origin.y - origin.y + visible.size.height + pad;
        NSRect::new(NSPoint::new(0.0, top), NSSize::new(container_width, (bottom - top).max(1.0)))
    } else {
        let h = text.bounds().size.height.max(800.0);
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(container_width, h))
    }
}

/// Lines touched one after another are laid out together, up to about this
/// many characters: asking for each line costs more than laying it out.
const TOUCHED_RUN: usize = 1024;

/// Lay out only the visible viewport bounds (+ margin) and any `extra_ranges`
/// (edited / selection / terminal / side-column ranges). Returns the laid-out
/// UTF-16 range `(start, end)` covered by the viewport bounds.
///
/// `touched` are the runs of lines, in order, whose layout a pass has just thrown
/// away. One above the viewport has no height until it is laid out again, and
/// everything below it would be placed too high: what is drawn over the text
/// would stay there once TextKit gives the line its height back.
unsafe fn ensure_viewport_layout(
    text: &NSTextView,
    manager: &NSTextLayoutManager,
    content: &NSTextContentManager,
    touched: &[NSRange],
    extra_ranges: &[NSRange],
) -> Option<(usize, usize)> {
    let mut bounds = visible_container_bounds(text);
    let bottom = text.textContainerOrigin().y + bounds.origin.y + bounds.size.height;
    for &run in touched {
        ensure_utf16_range_layout(manager, content, run);
        // Lines from here on are below what is seen, and stay for later.
        let last = (run.location + run.length).saturating_sub(1);
        if laid_out_fragment_rect(text, last).is_some_and(|frame| frame.origin.y > bottom) {
            break;
        }
    }
    // While switching from a scrolled note or deleting a large selection,
    // the clip view can still point entirely below the shortened document.
    // TextKit 2 may then keep estimating a nonexistent fragment during
    // insertText. Request the last occupied viewport until the clip settles.
    if bounds.origin.y > 0.0 {
        let used = manager.usageBoundsForTextContainer();
        let end = used.origin.y + used.size.height;
        if bounds.origin.y >= end {
            bounds.origin.y = (end - bounds.size.height).max(0.0);
        }
    }
    manager.ensureLayoutForBounds(bounds);
    let doc = content.documentRange();
    let doc_len = content.offsetFromLocation_toLocation(&doc.location(), &doc.endLocation()).max(0) as usize;
    for &r in extra_ranges {
        let start = r.location.min(doc_len);
        let end = r.location.saturating_add(r.length).min(doc_len);
        ensure_utf16_range_layout(manager, content, NSRange::new(start, end - start));
    }
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        editor.ivars().laid_out_bounds.set(Some(bounds));
    }
    let start_utf16 = manager
        .textLayoutFragmentForPosition(bounds.origin)
        .map_or(0, |f| {
            content
                .offsetFromLocation_toLocation(&doc.location(), &f.rangeInElement().location())
                .max(0) as usize
        });
    let end_utf16 = manager
        .textLayoutFragmentForPosition(NSPoint::new(0.0, bounds.origin.y + bounds.size.height))
        .map_or(doc_len, |f| {
            content
                .offsetFromLocation_toLocation(&doc.location(), &f.rangeInElement().endLocation())
                .max(0) as usize
        });
    Some((start_utf16, end_utf16.max(start_utf16)))
}

/// Where a layout fragment is in the note. Looking a fragment up costs more
/// than anything else done per block in a pass: what needs its lines too
/// looks it up once.
unsafe fn fragment_rect(text: &NSTextView, fragment: &NSTextLayoutFragment) -> NSRect {
    let frame = fragment.layoutFragmentFrame();
    let origin = text.textContainerOrigin();
    NSRect::new(
        NSPoint::new(origin.x + frame.origin.x, origin.y + frame.origin.y),
        NSSize::new(frame.size.width, frame.size.height),
    )
}

/// How tall the paragraph of a layout fragment is: `frame` is the height of
/// the fragment, `rows` how many rows it has, and `last` how many characters
/// its last row holds and where that row starts.
///
/// TextKit lays the empty line that ends the note out in the fragment of the
/// line break above it, as its last row: the room above a typed line, 6pt,
/// below where that fragment would end. That row is a line of its own, not
/// one of the paragraph's, and what is drawn beside the paragraph ends
/// above it.
fn height_above_end_row(frame: f64, rows: usize, last: Option<(usize, f64)>) -> f64 {
    match last {
        Some((0, top)) if rows > 1 => top - 6.0,
        _ => frame,
    }
}

unsafe fn paragraph_height(fragment: &NSTextLayoutFragment) -> f64 {
    let rows = fragment.textLineFragments();
    let last = rows.lastObject().map(|row| (row.characterRange().length, row.typographicBounds().origin.y));
    height_above_end_row(fragment.layoutFragmentFrame().size.height, rows.count(), last)
}

/// Text that shares a row with an attachment: its extra indent and, in the
/// left column, where its lines end.
#[derive(Clone, Debug)]
struct SideText {
    bytes: Range<usize>,
    left: f64,
    right: Option<f64>,
    /// UTF-16 location of the attachment's anchor line and the room it needs.
    anchor: usize,
    reserve: f64,
}

fn standalone(source: &str, bytes: &Range<usize>) -> bool {
    let start = source[..bytes.start].rfind('\n').map_or(0, |n| n + 1);
    let end = source[bytes.end..].find('\n').map_or(source.len(), |n| bytes.end + n);
    source[start..bytes.start].trim().is_empty() && source[bytes.end..end].trim().is_empty()
}

/// The note as blocks, from the structures this editor draws itself.
fn note_structure(source: &str) -> Vec<note_blocks::Block> {
    if let Some(blocks) = with_current_model(source, |m| (*m.ast().blocks).clone()) {
        return blocks;
    }
    use note_blocks::Kind;
    let mut structures: Vec<(Range<usize>, Kind)> =
        code_blocks(source).into_iter().map(|code| (code.bytes, Kind::Code)).collect();
    structures.extend(table_previews(source).into_iter().map(|table| (table.bytes, Kind::Table)));
    structures.extend(
        images_cached(source).into_iter()
            .filter(|image| standalone(source, &image.bytes))
            .map(|image| (image.bytes, Kind::Image)),
    );
    structures.extend(
        spans(source).into_iter()
            .filter(|span| span.treatment == Treatment::Rule)
            .map(|span| (span.bytes, Kind::Rule)),
    );
    structures.sort_by_key(|(range, _)| range.start);
    let mut end = 0;
    structures.retain(|(range, _)| {
        let outside = range.start >= end;
        if outside { end = range.end; }
        outside
    });
    let mut blocks = note_blocks::blocks(source, &structures);
    if source.contains("> ") {
        note_blocks::join_gaps(&mut blocks, &markdown_shortcuts::quote_gaps(source, &block_lines(source)));
    }
    blocks
}

#[derive(Clone, Copy)]
enum Attachment {
    Image(usize),
    Table(usize),
}

/// Give every rendered attachment its column. A placed attachment shares its
/// row with the next block: another attachment moves beside it, and text is
/// returned so its paragraphs can be indented into the other column.
fn arrange_rows(
    source: &str,
    note: &[note_blocks::Block],
    images: &mut [InlineImageSpec],
    tables: &mut [InlineTableSpec],
    body: f64,
    handle_room: f64,
) -> Vec<SideText> {
    use note_blocks::Kind;
    if images.is_empty() && tables.is_empty() {
        return Vec::new();
    }
    let attachments: Vec<Option<Attachment>> = note.iter().map(|block| match block.kind {
        Kind::Image => images.iter().position(|i| block.bytes.contains(&i.link.bytes.start)).map(Attachment::Image),
        Kind::Table => tables.iter().position(|t| block.bytes.contains(&t.bytes.start)).map(Attachment::Table),
        _ => None,
    }).collect();
    let rows = note_blocks::rows(note, |index| attachments[index].map(|a| match a {
        Attachment::Image(i) => (image_edit::placement(&images[i].link), images[i].link.beside),
        Attachment::Table(t) => (tables[t].placement(), tables[t].beside()),
    }));
    let half = ((body + COLUMN_GAP) / 2.0).round();
    let narrow = (body - COLUMN_GAP - MIN_COLUMN_WIDTH).max(80.0);
    let mut sides = Vec::new();
    for row in rows {
        let Some(media) = attachments[row.media] else { continue };
        if let Attachment::Image(i) = media {
            let link = images[i].link.bytes.clone();
            let line = source[link.end..].find('\n').map_or(source.len(), |n| link.end + n + 1);
            images[i].separator = (line < note[row.media].bytes.end).then(|| line..note[row.media].bytes.end);
        }
        let mut fit = |attachment, x: f64, limit: f64| match attachment {
            Attachment::Image(i) => images[i].fit(x, limit),
            Attachment::Table(t) => tables[t].fit(x, limit, handle_room),
        };
        // The column is one attachment, or the lines of text that stack in it.
        let first = (!row.side.is_empty()).then_some(row.side.start);
        let beside = first.and_then(|side| attachments[side]);
        let mut text = None;
        match (row.placement, beside, first) {
            (Placement::Left, Some(side), _) => {
                let width = fit(media, 0.0, narrow);
                fit(side, width + COLUMN_GAP, body - width - COLUMN_GAP);
            }
            (Placement::Right, Some(side), _) => {
                let width = fit(side, 0.0, narrow);
                fit(media, width + COLUMN_GAP, body - width - COLUMN_GAP);
            }
            (Placement::Left, None, Some(side)) => {
                let width = fit(media, 0.0, narrow);
                text = Some((side, width + COLUMN_GAP, None));
            }
            (Placement::Right, None, side) => {
                fit(media, half, body - half);
                text = side.map(|side| (side, 0.0, Some(half - COLUMN_GAP - LINE_PADDING)));
            }
            _ => {
                fit(media, 0.0, body);
            }
        }
        let reserve = |attachment| match attachment {
            Attachment::Image(i) => images[i].size.height + IMAGE_PADDING * 2.0,
            Attachment::Table(t) => tables[t].reserve(handle_room),
        };
        // The row's last anchor line reserves the room; earlier ones collapse
        // so both columns start at the same height.
        let room = reserve(media).max(beside.map_or(0.0, reserve));
        let anchor = match media {
            Attachment::Image(i) => images[i].range.location,
            Attachment::Table(t) => tables[t].anchor(source).location,
        };
        let mut reserved = |attachment, spacing: f64| match attachment {
            Attachment::Image(i) => images[i].spacing = spacing,
            Attachment::Table(t) => tables[t].spacing = spacing,
        };
        reserved(media, if first.is_some() { 0.0 } else { room });
        if let Some(side) = beside {
            reserved(side, room);
        }
        if let Some((_, left, right)) = text {
            let bytes = note[row.side.start].bytes.start..note[row.side.end - 1].bytes.end;
            sides.push(SideText { bytes, left, right, anchor, reserve: room });
        }
    }
    sides
}

/// Change the paragraph style of each source line while keeping the rest of it.
unsafe fn adjust_paragraphs(
    storage: &objc2_foundation::NSMutableAttributedString,
    source: &str,
    bytes: Range<usize>,
    edit: impl Fn(&NSMutableParagraphStyle),
) {
    let mut offset = bytes.start;
    for line in source[bytes].split_inclusive('\n') {
        let range = utf16_range(source, offset..offset + line.len());
        offset += line.len();
        if range.length == 0 || range.location >= storage.length() {
            continue;
        }
        let current: Option<Retained<NSParagraphStyle>> = msg_send![storage, attribute:NSParagraphStyleAttributeName, atIndex:range.location, effectiveRange:std::ptr::null_mut::<NSRange>()];
        let style: Retained<NSMutableParagraphStyle> = match current {
            Some(current) => msg_send![&*current, mutableCopy],
            None => NSMutableParagraphStyle::new(),
        };
        edit(&style);
        storage.addAttribute_value_range(NSParagraphStyleAttributeName, &style, range);
    }
}

/// Keep relative attachments when changing the palette. The source can
/// remain byte-for-byte identical while the presentation needs rebuilding.
unsafe fn invalidate_presentation(text: &NSTextView) {
    if let Some(native) = text.downcast_ref::<MarkdownEditor>() {
        native.ivars().last_styled_key.set(None);
        native.ivars().rendered.set(None);
    }
}

pub unsafe fn refresh_theme(text: &NSTextView) {
    invalidate_presentation(text);
    style_with_base(text, None);
    text.setNeedsDisplay(true);
    for sub in text.subviews().iter() {
        sub.setNeedsDisplay(true);
    }
}

pub unsafe fn style(text: &NSTextView) {
    let is_native: bool = msg_send![text,isKindOfClass:MarkdownEditor::class()];
    if is_native {
        let native = &*(text as *const NSTextView as *const MarkdownEditor);
        if native.ivars().base_directory.take().is_some() {
            native.ivars().last_styled_key.set(None);
            native.ivars().rendered.set(None);
        }
    }
    style_with_base(text, None);
}

/// Local Markdown image paths resolve relative to the saved document directory.
/// Network images are never fetched while typing.
pub unsafe fn style_with_base(text: &NSTextView, base_directory: Option<&Path>) {
    layout_markdown(text, base_directory, None);
}

unsafe fn raw_editor(text: &NSTextView) -> bool {
    text.downcast_ref::<MarkdownEditor>().is_some_and(|editor| editor.raw())
}

/// Whether the note is shown as its Markdown source.
pub unsafe fn raw_view(text: &NSTextView) -> bool {
    raw_editor(text)
}

/// Show the note as its Markdown source, or drawn again. The text, the
/// selection and the undo history are the same in both.
pub unsafe fn set_raw_view(text: &NSTextView, raw: bool) {
    let Some(native) = text.downcast_ref::<MarkdownEditor>() else { return };
    if native.raw() == raw {
        return;
    }
    // What is being composed or written in a table cell is kept first.
    let marked: bool = msg_send![text, hasMarkedText];
    if marked {
        let prev_defer = native.ivars().defer_restyle.replace(true);
        let _: () = msg_send![text, unmarkText];
        native.ivars().defer_restyle.set(prev_defer);
    }
    if table_cell_is_editing(native) {
        if let Some(window) = text.window() { window.makeFirstResponder(Some(text)); }
    }
    native.ivars().raw.set(raw);
    native.bump_edit_generation();
    native.reset_typing_context();
    native.ivars().rendered.set(None);
    native.ivars().structure.replace(None);
    native.ivars().last_styled_model.borrow_mut().take();
    native.ivars().last_styled_key.set(None);
    native.ivars().laid_out_bounds.set(None);
    let base = native.ivars().base_directory.borrow().clone();
    style_with_base(text, base.as_deref());
    // Drawn again, the caret may stand in what is hidden again: the gate
    // moves it out.
    let selection: NSRange = msg_send![text, selectedRange];
    text.setSelectedRange(selection);
    text.scrollRangeToVisible(selection);
    notice(if raw { "마크다운 원문 보기 · ⌥⌘U로 돌아갑니다" } else { "원문 보기를 닫았습니다" });
}

/// The face and the paragraph of the note shown as its source.
unsafe fn raw_font() -> Retained<NSFont> {
    NSFont::monospacedSystemFontOfSize_weight(13.0, 0.0)
}
unsafe fn raw_paragraph() -> Retained<NSMutableParagraphStyle> {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setLineSpacing(5.0);
    paragraph
}

/// What is typed in the source view has its one face and the paragraph of
/// the line the caret is on. The empty last line has no paragraph of its
/// own and is laid out from these attributes (see `last_line_paragraph`).
unsafe fn follow_raw_typing_attributes(text: &NSTextView) {
    let Some(storage) = text.textStorage() else { return };
    let string = text.string();
    let selection: NSRange = msg_send![text, selectedRange];
    if selection.location.saturating_add(selection.length) > string.length() || storage.length() != string.length() {
        return;
    }
    let of_text = raw_paragraph();
    settle_end_blank_now(text, &storage, &string, selection, &of_text);
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![&*string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(selection.location, 0)];
    let last_line = start == end && start > 0;
    let of_line: Option<Retained<AnyObject>> = if start < end {
        msg_send![&*storage, attribute:NSParagraphStyleAttributeName, atIndex:start, effectiveRange:std::ptr::null_mut::<NSRange>()]
    } else {
        None
    };
    let paragraph = of_line.unwrap_or_else(|| {
        let paragraph = if last_line { last_line_paragraph(&storage, &string, &of_text) } else { raw_paragraph() };
        Retained::into_super(Retained::into_super(Retained::into_super(paragraph)))
    });
    let (font, ink) = (raw_font(), ink());
    let (font, paragraph, ink): (&AnyObject, &AnyObject, &AnyObject) = (&font, &paragraph, &ink);
    text.setTypingAttributes(&NSDictionary::from_slices(
        &[NSFontAttributeName, NSParagraphStyleAttributeName, NSForegroundColorAttributeName],
        &[font, paragraph, ink],
    ));
    if last_line {
        lay_out_last_line(text, start);
    }
}

/// The note as it is written: every character of the Markdown in one plain
/// face, nothing hidden and nothing drawn over it. This is where a writer
/// looks when the drawn note does not show why it looks the way it does.
unsafe fn render_raw(text: &NSTextView, native: &MarkdownEditor) {
    let ivars = native.ivars();
    let previous = ivars.last_styled_model.take();
    let previous_key = ivars.last_styled_key.take();
    ivars.code_panels.borrow_mut().clear();
    ivars.line_numbers.borrow_mut().clear();
    ivars.list_labels.borrow_mut().clear();
    ivars.quote_bars.borrow_mut().clear();
    ivars.rule_bars.borrow_mut().clear();
    ivars.block_cache.borrow_mut().take();
    ivars.block_marks.borrow_mut().clear();
    ivars.selected_blocks.borrow_mut().1.clear();
    ivars.sides.borrow_mut().clear();
    ivars.end_room.set(None);
    ivars.selected_image.set(None);
    ivars.laid_out_bounds.set(None);
    ivars.code_highlights.borrow_mut().clear();
    ivars.visible_rule_marks.set(false);
    ivars.end_attributes_touched.set(false);
    for child in text.subviews() {
        let drawn = child.isKindOfClass(InlineTable::class())
            || child.isKindOfClass(TaskCheckbox::class())
            || child.isKindOfClass(CodeLanguageButton::class())
            || child.isKindOfClass(CodeCopyButton::class())
            || child.isKindOfClass(InlineImage::class())
            || child.isKindOfClass(HeadingPlaceholder::class());
        if drawn {
            child.removeFromSuperview();
        } else if child.isKindOfClass(BlockHandle::class()) {
            child.setHidden(true);
        }
    }
    let model = native.document_model();
    let _guard = DocumentModelGuard::push(model.clone());
    let source = &*model.source;
    let key = render_key_with_model(text, &model);
    let Some(live) = text.textStorage() else {
        return;
    };
    let styled = objc2_foundation::NSMutableAttributedString::initWithString(
        objc2_foundation::NSMutableAttributedString::alloc(),
        &text.string(),
    );
    let edit = ivars.storage_edit.take();
    let active = match (previous, previous_key) {
        (Some(old), Some(pk)) if pk.raw && old.source != model.source => {
            let (start, tail, delta) = diff_including_storage(&old.source, source, &model.offsets, edit);
            edited_lines(source, start, tail.saturating_add_signed(delta))
        }
        _ => 0..source.len(),
    };
    let range = model.offsets.utf16_range(active.clone());
    let _undo_pause = UndoPause::new(text);
    let paragraph = raw_paragraph();
    styled.addAttribute_value_range(NSFontAttributeName, &raw_font(), range);
    styled.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
    styled.addAttribute_value_range(NSForegroundColorAttributeName, &ink(), range);
    let blank = blank_paragraph(&paragraph);
    let mut offset = active.start;
    for line in source[active.clone()].split_inclusive('\n') {
        if line.trim().is_empty() {
            styled.addAttribute_value_range(NSParagraphStyleAttributeName, &blank, model.offsets.utf16_range(offset..offset + line.len()));
        }
        offset += line.len();
    }
    if active.end == source.len() {
        settle_end_blank(&styled, &text.string(), &paragraph, key.caret_at_end);
    }
    apply_styles_in_range(&live, &styled, source, active, 0);
    ivars.last_styled_model.replace(Some(model.clone()));
    ivars.last_styled_key.set(Some(key));
    follow_raw_typing_attributes(text);
    keep_end_row(text, true);
    text.setNeedsDisplay(true);
    mark_overlay(text).setNeedsDisplay(true);
    ivars.rendered.set(Some(key));
    ivars.dirty_flag.set(false);
    // An empty structure: the gates have looked and stand aside.
    *ivars.structure.borrow_mut() = Some((key.text, key.length, std::rc::Rc::new(hidden_atoms::Structure::new(Vec::new()))));
    *ivars.links.borrow_mut() = Default::default();
    native.follow_link();
}

/// Put `new` in place of the note's text, changing only the span that
/// differs. Unlike `setString` this is one undoable edit: the undo history,
/// the scroll position and a caret outside the changed span all stay.
pub unsafe fn replace_document(text: &NSTextView, new: &str) {
    let old = current_source(text);
    let Some(storage) = text.textStorage().filter(|_| old != new) else {
        return;
    };
    let prefix: usize = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).map(|(a, _)| a.len_utf8()).sum();
    let suffix: usize = old[prefix..]
        .chars()
        .rev()
        .zip(new[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let range = with_text_model(text, |s| {
        if s == old {
            utf16_range(s, prefix..old.len() - suffix)
        } else {
            utf16_range(&old, prefix..old.len() - suffix)
        }
    });
    let replacement = NSString::from_str(&new[prefix..new.len() - suffix]);
    let selection: NSRange = msg_send![text, selectedRange];
    text.breakUndoCoalescing();
    let _own = OwnEdit::begin();
    // The new text brings its own side counts: it is not typed into a column.
    let _counted = SideCounted::begin();
    let allowed: bool = msg_send![text, shouldChangeTextInRange:range, replacementString:&*replacement];
    if !allowed {
        return;
    }
    let _: () = msg_send![&*storage, replaceCharactersInRange:range, withString:&*replacement];
    let _: () = msg_send![text, didChangeText];
    text.breakUndoCoalescing();
    let grown = replacement.length() as isize - range.length as isize;
    let moved = |offset: usize| {
        if offset <= range.location {
            offset
        } else if offset >= range.location + range.length {
            offset.saturating_add_signed(grown)
        } else {
            range.location + replacement.length()
        }
    };
    let (start, end) = (moved(selection.location), moved(selection.location + selection.length));
    text.setSelectedRange(NSRange::new(start, end - start));
}

/// Style only when the text, selection, focus or width differs from the last
/// pass. For callers that poll; after any other change call `style_with_base`.
pub unsafe fn style_if_changed(text: &NSTextView, base_directory: Option<&Path>) {
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    if is_native {
        let native = &*(text as *const NSTextView as *const MarkdownEditor);
        let same_base = base_directory.is_none_or(|base| native.ivars().base_directory.borrow().as_deref() == Some(base));
        if same_base {
            let marked: bool = msg_send![text, hasMarkedText];
            if marked && !native.raw() && native.ivars().rendered.get().is_some() {
                return;
            }
            let gen = native.ivars().edit_generation.get();
            let deferred = native.ivars().defer_restyle.get() || native.inLiveResize();
            if deferred && native.ivars().rendered.get().is_some_and(|r| r.edit_generation == gen && r.raw == native.raw()) {
                return;
            }
            let model = native.document_model();
            let key = render_key_with_model(text, &model);
            if native.ivars().rendered.get() == Some(key) && (native.raw() || native.viewport_covered()) {
                return;
            }
        }
    }
    style_with_base(text, base_directory);
}

unsafe fn editor_focused(text: &NSTextView) -> bool {
    text.window().is_some_and(|window| {
        let responder: *mut AnyObject = msg_send![&*window, firstResponder];
        responder == text as *const NSTextView as *mut AnyObject
    })
}

unsafe fn render_key_with_model(text: &NSTextView, model: &DocumentModel) -> RenderKey {
    let selection: NSRange = msg_send![text, selectedRange];
    let source = &*model.source;
    let matters = selection.length == 0 && {
        let caret = model.offsets.byte_for_utf16(selection.location);
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        let line = &source[start..end];
        line.contains('#') || line.contains("```") || line.contains("~~~") || typing_rules::rule_marks_only(line)
    };
    RenderKey {
        edit_generation: model.edit_generation,
        text: model.fingerprint,
        length: model.source_len,
        selection: if matters { (selection.location, selection.length) } else { (usize::MAX, 0) },
        caret_at_end: source.ends_with(['\n', '\r']) && caret_ends_note(model.source_utf16_len, selection),
        focused: editor_focused(text),
        editable: text.isEditable(),
        windowed: text.window().is_some(),
        width: text.bounds().size.width,
        raw: raw_editor(text),
    }
}

/// Copy the styled attributes onto the note, touching only the lines whose
/// attributes differ. TextKit lays out again whatever a storage edit covers,
/// even when the values are the same, so an untouched line keeps its layout.
/// Returns the runs of lines that were touched, in order: they have no layout
/// now.
unsafe fn apply_styles(live: &NSTextStorage, styled: &objc2_foundation::NSMutableAttributedString, source: &str) -> Vec<NSRange> {
    apply_styles_in_range(live, styled, source, 0..source.len(), 0)
}

unsafe fn apply_styles_in_range(
    live: &NSTextStorage,
    styled: &objc2_foundation::NSMutableAttributedString,
    source: &str,
    byte_range: Range<usize>,
    base_utf16: usize,
) -> Vec<NSRange> {
    let mut touched: Vec<NSRange> = Vec::new();
    if base_utf16 == 0 && live.length() != styled.length() {
        return touched;
    }
    let (end_room, parting) = (end_room_key(), parting_key());
    let keys = [
        NSFontAttributeName, NSForegroundColorAttributeName, NSBackgroundColorAttributeName,
        NSLinkAttributeName, NSUnderlineStyleAttributeName, NSStrikethroughStyleAttributeName,
        NSParagraphStyleAttributeName, NSKernAttributeName, &*end_room, &*parting,
    ];
    // `wanted` holds the note's text from `shift` on.
    let matches = |wanted: &objc2_foundation::NSAttributedString, shift: usize, range: NSRange| {
        let end = range.location + range.length;
        let mut cursor = range.location;
        while cursor < end {
            let (mut wanted_run, mut current_run) = (NSRange::new(0, 0), NSRange::new(0, 0));
            let wanted: Retained<NSDictionary<NSString, AnyObject>> = msg_send![wanted, attributesAtIndex:cursor - shift, effectiveRange:&mut wanted_run];
            let current: Retained<NSDictionary<NSString, AnyObject>> = msg_send![live, attributesAtIndex:cursor, effectiveRange:&mut current_run];
            let same: bool = msg_send![&*wanted, isEqualToDictionary:&*current];
            // The note may carry attributes this editor does not manage.
            if !same && !keys.iter().all(|key| match (wanted.objectForKey(key), current.objectForKey(key)) {
                (None, None) => true,
                (Some(wanted), Some(current)) => msg_send![&*wanted, isEqual:&*current],
                _ => false,
            }) {
                return false;
            }
            cursor = (shift + wanted_run.location + wanted_run.length)
                .min(current_run.location + current_run.length)
                .max(cursor + 1);
        }
        true
    };
    // One editing group per run of changed lines: a group reports a single
    // range, and two distant lines in it would cover everything between them.
    let mut editing = false;
    let mut offset = byte_range.start;
    for line in source[byte_range].split_inclusive('\n') {
        let range = utf16_range(source, offset..offset + line.len());
        offset += line.len();
        let mut same = matches(styled, base_utf16, range);
        if !same {
            // A paragraph has one style, that of its first character: the
            // note's storage spreads it over the line by itself. A style set
            // on a part of a line, as on the link of an image and not on the
            // line break after it, would differ from the note on every pass.
            let own = NSRange::new(range.location - base_utf16, range.length);
            let mut reach = NSRange::new(0, 0);
            let first: Option<Retained<AnyObject>> = msg_send![styled, attribute:NSParagraphStyleAttributeName, atIndex:own.location, longestEffectiveRange:&mut reach, inRange:own];
            if let Some(first) = first.filter(|_| reach.length < own.length) {
                styled.addAttribute_value_range(NSParagraphStyleAttributeName, &first, own);
                same = matches(styled, base_utf16, range);
            }
        }
        if !same {
            // The note's storage substitutes fonts for characters its font
            // lacks, some time after an edit. A line it has already fixed is
            // unchanged too; what gets applied stays the unfixed style.
            let sub_range = NSRange::new(range.location - base_utf16, range.length);
            let fixed: Retained<objc2_foundation::NSMutableAttributedString> =
                msg_send![&*styled.attributedSubstringFromRange(sub_range), mutableCopy];
            let _: () = msg_send![&*fixed, fixAttributesInRange:NSRange::new(0, range.length)];
            same = matches(&fixed, range.location, range);
        }
        if same {
            if std::mem::take(&mut editing) {
                live.endEditing();
            }
            continue;
        }
        if !std::mem::replace(&mut editing, true) {
            live.beginEditing();
        }
        RESTYLED_LINES.with(|lines| lines.set(lines.get() + 1));
        match touched.last_mut() {
            Some(run) if run.location + run.length == range.location && run.length < TOUCHED_RUN => run.length += range.length,
            _ => touched.push(range),
        }
        // Clear old presentation, including links and the negative spacing
        // on hidden heading markers that have become ordinary text.
        for key in keys {
            live.removeAttribute_range(key, range);
        }
        let end = range.location + range.length;
        let mut cursor = range.location;
        while cursor < end {
            let mut run = NSRange::new(0, 0);
            let wanted: Retained<NSDictionary<NSString, AnyObject>> = msg_send![styled, attributesAtIndex:cursor - base_utf16, effectiveRange:&mut run];
            let next = (base_utf16 + run.location + run.length).min(end).max(cursor + 1);
            live.addAttributes_range(&wanted, NSRange::new(cursor, next - cursor));
            cursor = next;
        }
    }
    if editing {
        live.endEditing();
    }
    touched
}

/// A drag changes only the presentation. Keep all source ranges anchored to the
/// original document until mouse-up, including the paragraph after the table.
unsafe fn layout_markdown(text: &NSTextView, base_directory: Option<&Path>, preview: Option<TableSizePreview>) {
    if image_edit::interacting() {
        return;
    }
    let native = text.downcast_ref::<MarkdownEditor>();
    if table_cell_is_editing(text) {
        // Escape can return to grid selection without changing either
        // the note's text or its focus. Keep a missed scroll or resize.
        if let Some(editor) = native.filter(|e| !e.ivars().pending_table_layout.get()) {
            let state = editor.ivars();
            let stale = state.rendered.get().is_none_or(|key| {
                key.width != text.bounds().size.width
                    || key.edit_generation != state.edit_generation.get()
            });
            if stale || !editor.viewport_covered() {
                state.pending_table_layout.set(true);
            }
        }
        return;
    }
    if let Some(editor) = native.filter(|_| preview.is_none()) {
        editor.ivars().pending_table_layout.set(false);
    }
    // Styling runs on every key and on a timer. A defect in it must not end
    // the app; the text stays, drawn as the last finished pass left it.
    STYLING.with(|depth| depth.set(depth.get() + 1));
    guarded((), || render_markdown(text, base_directory, preview));
    STYLING.with(|depth| depth.set(depth.get().saturating_sub(1)));
}

thread_local! {
    /// How many styling passes are under way. A pass resizes the note
    /// itself, and that must not start another pass.
    static STYLING: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The height of a line of body text. A line of smaller glyphs alone, of
/// inline code or of hidden syntax, is no lower than this.
fn body_line_height() -> f64 {
    thread_local! {
        static HEIGHT: f64 = NSLayoutManager::new().defaultLineHeightForFont(&crate::font::regular(NOTE_FONT_SIZE));
    }
    HEIGHT.with(|height| *height)
}

/// The paragraph of body text: a line as tall as its text, room above each
/// line but the note's first, and room below the paragraph.
unsafe fn body_paragraph() -> Retained<NSMutableParagraphStyle> {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setMinimumLineHeight(body_line_height());
    paragraph.setLineSpacing(6.0);
    paragraph.setParagraphSpacing(NOTE_PARAGRAPH_SPACING);
    paragraph
}

/// The paragraph of a blank line among paragraphs `of_text`. An empty line
/// is as tall as its line spacing makes it, and so is the caret on it. A
/// blank line has that room before the line instead: its caret is that of a
/// line of text and stands where the first character will, and the first
/// character typed there moves neither that line nor those below.
unsafe fn blank_paragraph(of_text: &NSParagraphStyle) -> Retained<NSMutableParagraphStyle> {
    let blank: Retained<NSMutableParagraphStyle> = msg_send![of_text, mutableCopy];
    blank.setParagraphSpacingBefore(of_text.lineSpacing());
    blank.setLineSpacing(0.0);
    blank
}

/// The paragraph of a blank line right below a written one: the blank line
/// that parts two blocks in Markdown. It is a blank line without the room
/// below a paragraph, so two blocks parted by it stand closer than two rows
/// apart. Its caret is where `blank_paragraph` has it, and what is typed
/// there is drawn where the caret was; the lines below move down by the
/// room the line gains. A blank line below another one keeps its whole row:
/// Enter and then a first character before such a line move nothing.
unsafe fn parting_paragraph(of_text: &NSParagraphStyle) -> Retained<NSMutableParagraphStyle> {
    let blank = blank_paragraph(of_text);
    blank.setParagraphSpacing(0.0);
    blank
}

/// The caret stands at the very end of the note.
fn caret_ends_note(length: usize, selection: NSRange) -> bool {
    selection.length == 0 && selection.location == length
}

/// The room between two rows of the paragraph `of_text`.
unsafe fn room_between_rows(of_text: &NSParagraphStyle) -> f64 {
    of_text.lineSpacing() + of_text.paragraphSpacing()
}

/// The editor's own attribute on a parting line (see `parting_paragraph`).
/// The room below a line is not a sign of one: a column beside a picture
/// changes it.
fn parting_key() -> Retained<NSString> {
    NSString::from_str("StologyPartingLine")
}

/// How far a blank line gives way to a caret below it: the room between
/// that line and one typed below it, which is the room below the blank line
/// itself (a parting line has none) and the room above a line of the
/// paragraph `of_text`.
unsafe fn room_below_blank(parting: bool, of_text: &NSParagraphStyle) -> f64 {
    of_text.lineSpacing() + if parting { 0.0 } else { of_text.paragraphSpacing() }
}

/// The blank line that ends the note, where it is one that can give way to
/// a caret below it (see `settle_end_blank`): its range, its paragraph and
/// how far it gives way.
unsafe fn end_blank(storage: &objc2_foundation::NSAttributedString, string: &NSString, of_text: &NSParagraphStyle) -> Option<(NSRange, Retained<NSParagraphStyle>, f64)> {
    let length = string.length();
    if length == 0 || storage.length() != length {
        return None;
    }
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(length - 1, 0)];
    // The last line of the note is one line break and nothing else.
    if start == 0 || written != start || end - start != 1 {
        return None;
    }
    let current: Option<Retained<NSParagraphStyle>> = msg_send![storage, attribute:NSParagraphStyleAttributeName, atIndex:start, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let current = current?;
    let room = of_text.lineSpacing();
    let parting: Option<Retained<AnyObject>> = msg_send![storage, attribute:&*parting_key(), atIndex:start, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let gives = room_below_blank(parting.is_some(), of_text);
    // A blank line as a pass styles it, in its row or lowered: not a line
    // of code, and not one a table or a picture hides.
    let blank = current.lineSpacing() == 0.0
        && current.minimumLineHeight() == of_text.minimumLineHeight()
        && current.maximumLineHeight() == of_text.maximumLineHeight()
        && [room, room + gives].contains(&current.paragraphSpacingBefore());
    blank.then(|| (NSRange::new(start, end - start), current, gives))
}

/// The blank line that ends the note stands lower than its row while the
/// caret is on the empty line below it.
///
/// TextKit hangs the empty last line a row under the line above it, unless
/// that line is one line break and nothing else: under such a line it hangs
/// a line's height down. Below a blank line the caret would stand too high
/// by the room between two rows, and the first character typed there would
/// appear below it. So the blank line gives way by that room: nothing is
/// drawn on it, and the caret below it stands where a typed line begins.
///
/// With the caret anywhere else the blank line is in its row, where a caret
/// or a selection on it is drawn, and `keep_end_row` keeps the note as tall
/// as it is with the line lowered.
///
/// A blank line that ends in a carriage return and a line feed is two
/// characters and is placed like a line of text. The first line of a note
/// takes no room before it and has none to give: see `settle_lone_blank`.
///
/// `of_text` is the paragraph of a line of text in this view. A styling
/// pass calls this on what it styles; `settle_end_blank_now` is for a caret
/// that moves between two passes.
unsafe fn settle_end_blank(storage: &objc2_foundation::NSMutableAttributedString, string: &NSString, of_text: &NSParagraphStyle, caret_below: bool) {
    let Some((line, current, gives)) = end_blank(storage, string, of_text) else { return };
    let room = of_text.lineSpacing();
    let wanted = if caret_below { room + gives } else { room };
    if current.paragraphSpacingBefore() != wanted {
        let moved: Retained<NSMutableParagraphStyle> = msg_send![&*current, mutableCopy];
        moved.setParagraphSpacingBefore(wanted);
        storage.addAttribute_value_range(NSParagraphStyleAttributeName, &moved, line);
    }
}

/// A note that is one line break and nothing else stands lower while the
/// caret is on its second line.
///
/// The first line of a note takes no room before it and cannot give way as
/// `settle_end_blank` has a blank line do. Nothing is drawn on that line
/// either, so the room above the note grows instead, by as much. Only the
/// note editor is moved: another view has an inset of its own.
unsafe fn settle_lone_blank(text: &NSTextView, string: &NSString, of_text: &NSParagraphStyle, caret_below: bool) {
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    if !is_native {
        return;
    }
    let lone = caret_below && string.length() == 1 && {
        let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
        let _: () = msg_send![string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(0, 0)];
        written == 0 && end == 1
    };
    let top = EDITOR_TOP_INSET + if lone { room_between_rows(of_text) } else { 0.0 };
    if text.textContainerInset().height != top {
        text.setTextContainerInset(NSSize::new(EDITOR_INSET, top));
    }
}

/// `settle_end_blank`, `settle_end_mark` and `settle_lone_blank` on the note
/// itself, for a caret that moved between two passes.
unsafe fn settle_end_blank_now(text: &NSTextView, storage: &NSTextStorage, string: &NSString, selection: NSRange, of_text: &NSParagraphStyle) {
    // While a change of the text is still being worked in, the pass that
    // follows it settles the line.
    let pending: usize = msg_send![storage, editedMask];
    if pending != 0 {
        return;
    }
    let caret_below = caret_ends_note(string.length(), selection);
    settle_lone_blank(text, string, of_text, caret_below);
    let _pause = UndoPause::new(text);
    settle_end_mark(storage, string, of_text, caret_below);
    settle_end_blank(storage, string, of_text, caret_below);
}

/// The paragraph of the empty line that ends the note: of the caret drawn
/// there, and of what is typed there until a pass styles it. `of_text` is
/// the paragraph of a line of text in this view.
///
/// TextKit places that line by this paragraph and by the line above it.
/// Under a line that is one line break and nothing else it stands one line
/// of this paragraph down, its line spacing counted in as height: the
/// paragraph of a blank line has none, and the caret is as tall as a line
/// of text. Under any other line it stands below that line's line spacing
/// and paragraph spacing and the room before this paragraph, while a typed
/// paragraph stands below the paragraph spacing and its own room. The room
/// before makes up for the line spacing the line above lacks: a blank line,
/// a closing fence and a rule have none.
unsafe fn last_line_paragraph(storage: &objc2_foundation::NSAttributedString, string: &NSString, of_text: &NSParagraphStyle) -> Retained<NSMutableParagraphStyle> {
    let length = string.length();
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(length - 1, 0)];
    if written == start {
        return blank_paragraph(of_text);
    }
    let above: Option<Retained<NSParagraphStyle>> = msg_send![storage, attribute:NSParagraphStyleAttributeName, atIndex:length - 1, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let room = of_text.lineSpacing();
    let spacing = above.map_or(room, |above| above.lineSpacing()).min(room);
    let paragraph: Retained<NSMutableParagraphStyle> = msg_send![of_text, mutableCopy];
    paragraph.setLineSpacing(spacing);
    paragraph.setParagraphSpacingBefore(room - spacing);
    paragraph
}

/// The face and the paragraph of the empty line that ends a drawn note, for
/// a caret on it: one more line of the code above it, or a paragraph that
/// can follow the line above (see `last_line_paragraph`). The note ends
/// with a line break.
unsafe fn end_row_attributes(storage: &objc2_foundation::NSAttributedString, string: &NSString) -> (Retained<NSFont>, Retained<NSParagraphStyle>) {
    let above = string.length() - 1;
    let attribute = |key: &NSString| -> Option<Retained<AnyObject>> { msg_send![storage, attribute:key, atIndex:above, effectiveRange:std::ptr::null_mut::<NSRange>()] };
    // The line break of a line of code has the face of the code.
    let code = attribute(NSFontAttributeName).and_then(|font| font.downcast::<NSFont>().ok()).filter(|font| font.pointSize() >= 1.0 && font.isFixedPitch());
    let face = code.clone().unwrap_or_else(|| crate::font::regular(NOTE_FONT_SIZE));
    let paragraph = code
        .and_then(|_| attribute(NSParagraphStyleAttributeName))
        .and_then(|paragraph| paragraph.downcast::<NSParagraphStyle>().ok())
        .unwrap_or_else(|| Retained::into_super(last_line_paragraph(storage, string, &body_paragraph())));
    (face, paragraph)
}

/// TextKit lays the empty last line out from the typing attributes while
/// the caret stands on it: once more when they changed under that caret.
/// `at` is that line.
unsafe fn lay_out_last_line(text: &NSTextView, at: usize) {
    if let (Some(manager), Some(fragment)) = (text.textLayoutManager(), layout_fragment(text, at - 1)) {
        manager.invalidateLayoutForRange(&fragment.rangeInElement());
    }
}

/// The empty line that ends the note is laid out for a caret elsewhere as
/// it is for a caret on it, so that the note is as tall either way: a note
/// that grew and shrank with the caret would move in its window whenever it
/// is scrolled to its end.
///
/// TextKit lays that line out from the typing attributes only while the
/// caret is on it. At any other time, under a line that is one line break
/// and nothing else, it takes the default paragraph of the text view, in a
/// face of its own that is no taller than a line of the note. So the
/// default paragraph is the one of a caret on that line, and names the
/// height of that caret's line. Under a line that is written on TextKit
/// takes the face and the paragraph of that line's break instead: see
/// `settle_end_face` and `settle_end_mark`.
///
/// A blank line above has given way to that caret and is in its row at any
/// other time (see `settle_end_blank`). Under such a line TextKit counts
/// the line spacing of the empty line twice, into where it stands and into
/// how tall it is: half of what the blank line gives way by, as line
/// spacing, leaves the foot of the note where it is with the caret on the
/// line.
unsafe fn keep_end_row(text: &NSTextView, raw: bool) {
    let Some(storage) = text.textStorage() else { return };
    let string = text.string();
    let length = string.length();
    if length == 0 || storage.length() != length {
        return;
    }
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![&*string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(length, 0)];
    // Without a line break at its end the note has no such line.
    if start != length {
        return;
    }
    let of_text = if raw { raw_paragraph() } else { body_paragraph() };
    let (face, on_it): (Retained<NSFont>, Retained<NSParagraphStyle>) = if raw {
        (raw_font(), Retained::into_super(last_line_paragraph(&storage, &string, &of_text)))
    } else {
        end_row_attributes(&storage, &string)
    };
    let stand_in: Retained<NSMutableParagraphStyle> = msg_send![&*on_it, mutableCopy];
    if stand_in.minimumLineHeight() == 0.0 {
        stand_in.setMinimumLineHeight(NSLayoutManager::new().defaultLineHeightForFont(&face));
    }
    if let Some((_, _, gives)) = end_blank(&storage, &string, &of_text) {
        stand_in.setLineSpacing(gives / 2.0);
    }
    if text.defaultParagraphStyle().is_none_or(|current| !current.isEqual(Some(&stand_in))) {
        text.setDefaultParagraphStyle(Some(&stand_in));
    }
}

/// The last line of the note, where it is written on and ends with a line
/// break: where it starts, where its text ends and where the note ends.
unsafe fn written_end_line(storage: &objc2_foundation::NSAttributedString, string: &NSString) -> Option<(usize, usize, usize)> {
    let length = string.length();
    if length == 0 || storage.length() != length {
        return None;
    }
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(length - 1, 0)];
    (start < written && written < end).then_some((start, written, end))
}

/// The line break that ends the note has the face of what is typed after
/// it, unless that is code or the line break is hidden.
///
/// With the caret elsewhere TextKit lays the empty line under a line that
/// is written on out in the face and the paragraph of that line's break
/// (see `keep_end_row`). Under a heading the empty line would be as tall as
/// the heading, and the note taller than with the caret on that line.
unsafe fn settle_end_face(storage: &objc2_foundation::NSMutableAttributedString, string: &NSString) {
    let Some((_, written, end)) = written_end_line(storage, string) else { return };
    let face: Option<Retained<NSFont>> = msg_send![storage, attribute:NSFontAttributeName, atIndex:end - 1, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let of_text = crate::font::regular(NOTE_FONT_SIZE);
    if face.is_some_and(|face| face.pointSize() >= 1.0 && !face.isFixedPitch() && !face.isEqual(Some(&of_text))) {
        storage.addAttribute_value_range(NSFontAttributeName, &of_text, NSRange::new(written, end - written));
    }
}

/// Original paragraph spacing while the last line reserves extra caret room.
fn end_room_key() -> Retained<NSString> {
    NSString::from_str("StologyEndRoom")
}

/// A line of a fixed height that ends the note holds the empty line below
/// it as low with the caret elsewhere as with the caret on that line. Such
/// lines are a rule, a closing fence, and the hidden line of a table or a
/// picture that no blank line follows.
///
/// With the caret on it the empty line is a line of text, the room between
/// two lines below that line (see `last_line_paragraph`). At any other time
/// TextKit lays it out as one more line of the rule, the fence or the
/// hidden line, right under it and no taller, and the note would be shorter
/// (see `keep_end_row`). Room after the line makes up for that: nothing but
/// the empty line follows it. Keep the exact original spacing. Subtracting
/// the fractional extra height can leave a rounding error that invalidates
/// an otherwise identical paragraph each time the caret returns.
unsafe fn settle_end_mark(storage: &objc2_foundation::NSMutableAttributedString, string: &NSString, of_text: &NSParagraphStyle, caret_below: bool) {
    let Some((start, _, end)) = written_end_line(storage, string) else { return };
    let current: Option<Retained<NSParagraphStyle>> = msg_send![storage, attribute:NSParagraphStyleAttributeName, atIndex:start, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let Some(current) = current else { return };
    let line = current.maximumLineHeight();
    if line == 0.0 || current.minimumLineHeight() != line {
        return;
    }
    let key = end_room_key();
    let original: Option<Retained<objc2_foundation::NSNumber>> = msg_send![storage, attribute:&*key, atIndex:start, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let spacing = current.paragraphSpacing();
    let base = original.as_ref().map_or(spacing, |s| s.doubleValue());
    // What the caret's line stands lower by and is taller by.
    let short = of_text.lineSpacing() - current.lineSpacing() + of_text.minimumLineHeight() - line;
    let wanted = if caret_below { 0.0 } else { short.max(0.0) };
    if spacing == base + wanted && original.is_some() == (wanted > 0.0) {
        return;
    }
    let range = NSRange::new(start, end - start);
    let moved: Retained<NSMutableParagraphStyle> = msg_send![&*current, mutableCopy];
    moved.setParagraphSpacing(base + wanted);
    storage.addAttribute_value_range(NSParagraphStyleAttributeName, &moved, range);
    if wanted > 0.0 {
        storage.addAttribute_value_range(&key, &objc2_foundation::NSNumber::new_f64(base), range);
    } else {
        storage.removeAttribute_range(&key, range);
    }
}

fn ink() -> Retained<NSColor> {
    crate::theme::ink_editor()
}

/// What is typed at the caret looks like the visible text it joins, in the
/// paragraph it is typed in. Text an input method is still composing gets
/// no styling pass, so it has to arrive in its final form; and the caret on
/// an empty last line is drawn from these attributes alone.
unsafe fn follow_typing_attributes(text: &NSTextView) {
    let Some(storage) = text.textStorage() else { return };
    let string = text.string();
    let selection: NSRange = msg_send![text, selectedRange];
    if selection.location.saturating_add(selection.length) > string.length() || storage.length() != string.length() {
        return;
    }
    // The blank line that ends the note is in its place before its
    // paragraph is read (see `settle_end_blank`).
    settle_end_blank_now(text, &storage, &string, selection, &body_paragraph());
    let (mut start, mut end, mut written) = (0usize, 0usize, 0usize);
    let _: () = msg_send![&*string, getLineStart:&mut start, end:&mut end, contentsEnd:&mut written, forRange:NSRange::new(selection.location, 0)];
    let attribute = |key: &NSString, index: usize| -> Option<Retained<AnyObject>> {
        msg_send![&*storage, attribute:key, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()]
    };
    let font = |index: usize| -> Option<Retained<NSFont>> { attribute(NSFontAttributeName, index).and_then(|font| font.downcast::<NSFont>().ok()) };
    // A character the writer sees: not hidden syntax, nor the glyph that
    // keeps the height of a hidden heading line.
    let visible = |index: &usize| {
        let kern: Option<Retained<objc2_foundation::NSNumber>> = attribute(NSKernAttributeName, *index).and_then(|kern| kern.downcast().ok());
        font(*index).is_some_and(|font| font.pointSize() >= 1.0) && kern.is_none_or(|kern| kern.doubleValue() >= 0.0)
    };
    let before = (selection.location > start).then(|| selection.location - 1);
    let after = (selection.location < written).then_some(selection.location);
    // Typed text joins what stands before the caret; text typed over a
    // selection takes the place of its first character.
    let joined = if selection.length == 0 { before.filter(visible).or(after.filter(visible)) } else { after.filter(visible).or(before.filter(visible)) };
    let mut keys: Vec<&NSString> = Vec::new();
    let mut values: Vec<Retained<AnyObject>> = Vec::new();
    // An empty last line has no character at all (see `end_row_attributes`).
    let last_line = start == end && start > 0;
    let end_row = last_line.then(|| end_row_attributes(&storage, &string));
    match joined {
        Some(index) => {
            for key in [NSFontAttributeName, NSForegroundColorAttributeName, NSBackgroundColorAttributeName, NSStrikethroughStyleAttributeName, NSUnderlineStyleAttributeName] {
                if let Some(value) = attribute(key, index) {
                    keys.push(key);
                    values.push(value);
                }
            }
        }
        // Nothing visible on the line. The glyph kept on a hidden heading
        // line has the font of the heading. The line break has the font and
        // the colour of its block, code or quote.
        None => {
            let kept = before.and_then(font).filter(|font| font.pointSize() >= 1.0);
            let ending = (written < end).then_some(written).filter(visible);
            let typed = kept.or_else(|| ending.and_then(font)).or_else(|| end_row.as_ref().map(|(face, _)| face.clone())).unwrap_or_else(|| crate::font::regular(NOTE_FONT_SIZE));
            let colour = ending.and_then(|index| attribute(NSForegroundColorAttributeName, index)).unwrap_or_else(|| Retained::into_super(Retained::into_super(ink())));
            keys.extend([NSFontAttributeName, NSForegroundColorAttributeName]);
            values.extend([Retained::into_super(Retained::into_super(typed)), colour]);
        }
    }
    // A format waiting for the next text shows on a syllable being composed.
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    let waiting = if is_native { (*(text as *const NSTextView as *const MarkdownEditor)).pending_formats() } else { None };
    for format in waiting.unwrap_or_default() {
        let one = || Retained::into_super(Retained::into_super(Retained::into_super(objc2_foundation::NSNumber::new_isize(1))));
        match format {
            Treatment::Strike | Treatment::Underline => {
                let key = if format == Treatment::Strike { NSStrikethroughStyleAttributeName } else { NSUnderlineStyleAttributeName };
                if !keys.iter().any(|known| known.isEqualToString(key)) {
                    keys.push(key);
                    values.push(one());
                }
            }
            Treatment::Highlight => {
                if !keys.iter().any(|known| known.isEqualToString(NSBackgroundColorAttributeName)) {
                    keys.push(NSBackgroundColorAttributeName);
                    values.push(Retained::into_super(Retained::into_super(highlight_colour())));
                }
            }
            _ => {
                let Some(index) = keys.iter().position(|key| key.isEqualToString(NSFontAttributeName)) else { continue };
                let Ok(font) = values[index].clone().downcast::<NSFont>() else { continue };
                let styled = match format {
                    Treatment::Code => NSFont::monospacedSystemFontOfSize_weight(14.0, 0.0),
                    Treatment::Bold => font_with_trait(&font, NSFontTraitMask::BoldFontMask),
                    _ => font_with_trait(&font, NSFontTraitMask::ItalicFontMask),
                };
                values[index] = Retained::into_super(Retained::into_super(styled));
            }
        }
    }
    // Use the font’s native spacing for both marked and committed text. Extra
    // tracking offsets the first jamo from the preceding insertion point.
    // The paragraph is that of the line; the first character of a line
    // decides it, and typed text may become that character. The empty last
    // line has none (see `end_row_attributes`).
    let of_line = if start < end { attribute(NSParagraphStyleAttributeName, start) } else { None };
    keys.push(NSParagraphStyleAttributeName);
    values.push(of_line.unwrap_or_else(|| match end_row {
        Some((_, paragraph)) => Retained::into_super(Retained::into_super(paragraph)),
        None => Retained::into_super(Retained::into_super(Retained::into_super(body_paragraph()))),
    }));
    let values: Vec<&AnyObject> = values.iter().map(|value| &**value).collect();
    // A single Korean keystroke can replace the last syllable and insert
    // the next. Keep the insertion point's attributes when they still fit.
    let attributes = NSDictionary::from_slices(&keys, &values);
    if !text.typingAttributes().isEqualToDictionary(&attributes) {
        text.setTypingAttributes(&attributes);
    }
    if last_line {
        lay_out_last_line(text, start);
    }
}

fn edited_lines(source: &str, raw_start: usize, raw_end: usize) -> Range<usize> {
    let line_start = source[..raw_start].rfind('\n').map_or(0, |i| i + 1);
    let prev_line_start = if line_start > 0 {
        source[..line_start - 1].rfind('\n').map_or(0, |i| i + 1)
    } else {
        0
    };
    let line_end = source[raw_end..].find('\n').map_or(source.len(), |i| raw_end + i + 1);
    let next_line_end = if line_end < source.len() {
        source[line_end..].find('\n').map_or(source.len(), |i| line_end + i + 1)
    } else {
        source.len()
    };
    prev_line_start..next_line_end
}

#[allow(clippy::too_many_arguments)]
fn compute_localized_range(
    prev_ast: &ParsedAst,
    prev_len: usize,
    ast: &ParsedAst,
    source: &str,
    tables: &[InlineTableSpec],
    image_ranges: &[Range<usize>],
    quote_gaps: &[Range<usize>],
    unchanged_prefix: usize,
    unchanged_suffix_old: usize,
    delta: isize,
    prev_at_end: bool,
    now_at_end: bool,
) -> Option<Range<usize>> {
    let suffix_len = prev_len.saturating_sub(unchanged_suffix_old);
    let raw_start = unchanged_prefix.min(source.len());
    let raw_end = source.len().saturating_sub(suffix_len).max(raw_start);
    let map_old_range = |r: &Range<usize>| -> Range<usize> {
        let s = if r.start <= raw_start {
            r.start
        } else if r.start >= unchanged_suffix_old {
            r.start.saturating_add_signed(delta).min(source.len())
        } else {
            raw_start
        };
        let e = if r.end <= raw_start {
            r.end
        } else if r.end >= unchanged_suffix_old {
            r.end.saturating_add_signed(delta).min(source.len())
        } else {
            raw_end
        };
        s..e.max(s)
    };
    let active = edited_lines(source, raw_start, raw_end);
    let (mut d_start, mut d_end) = (active.start, active.end);
    loop {
        let prev = (d_start, d_end);
        for r in ast.spans.iter().map(|s| &s.bytes)
            .chain(ast.codes.iter().map(|c| &c.bytes))
            .chain(ast.lines.iter().map(|b| &b.bytes))
            .chain(tables.iter().map(|t| &t.bytes))
            .chain(image_ranges.iter())
            .chain(quote_gaps.iter())
        {
            if r.end > d_start && r.start < d_end {
                d_start = d_start.min(r.start);
                d_end = d_end.max(r.end);
            }
        }
        // Include the whole block on both sides of an edit. Its trailing
        // blank line can belong to a table, a picture or a quotation, even
        // though the parser span ends before it. A fence several lines up
        // can change whether that separator should be hidden.
        let first = ast.blocks.partition_point(|b| b.bytes.end <= d_start);
        for block in ast.blocks[first..].iter().take_while(|b| b.bytes.start < prev.1) {
            d_start = d_start.min(block.bytes.start);
            d_end = d_end.max(block.bytes.end);
        }
        let first = prev_ast.blocks.partition_point(|b| b.bytes.end <= d_start);
        let end = d_end.saturating_add_signed(-delta);
        for block in prev_ast.blocks[first..].iter().take_while(|b| b.bytes.start < end) {
            let mapped = map_old_range(&block.bytes);
            d_start = d_start.min(mapped.start);
            d_end = d_end.max(mapped.end);
        }
        for r in prev_ast.spans.iter().map(|s| &s.bytes)
            .chain(prev_ast.codes.iter().map(|c| &c.bytes))
            .chain(prev_ast.lines.iter().map(|b| &b.bytes))
            .chain(prev_ast.tables.iter().map(|t| &t.bytes))
            .chain(prev_ast.images.iter().map(|i| &i.bytes))
            .chain(prev_ast.rules.iter())
        {
            let mr = map_old_range(r);
            if mr.end > d_start && mr.start < d_end {
                d_start = d_start.min(mr.start);
                d_end = d_end.max(mr.end);
            }
        }
        d_start = source[..d_start].rfind('\n').map_or(0, |i| i + 1);
        if d_end > 0 && d_end < source.len() && source.as_bytes()[d_end - 1] != b'\n' {
            d_end = source[d_end..].find('\n').map_or(source.len(), |i| d_end + i + 1);
        }
        if (d_start, d_end) == prev {
            break;
        }
    }
    let old_d_end = d_end.saturating_add_signed(-delta);
    let codes_match = ast.codes.iter().filter(|c| c.bytes.end <= d_start || c.bytes.start >= d_end)
        .map(|c| {
            let s = if c.bytes.start >= d_end { c.bytes.start.saturating_add_signed(-delta) } else { c.bytes.start };
            let e = if c.bytes.end >= d_end { c.bytes.end.saturating_add_signed(-delta) } else { c.bytes.end };
            (s..e, &c.language)
        })
        .eq(prev_ast.codes.iter().filter(|c| c.bytes.end <= d_start || c.bytes.start >= old_d_end)
            .map(|c| (c.bytes.clone(), &c.language)));
    let blocks_match = ast.lines.iter().filter(|b| b.bytes.end <= d_start || b.bytes.start >= d_end)
        .map(|b| {
            let s = if b.bytes.start >= d_end { b.bytes.start.saturating_add_signed(-delta) } else { b.bytes.start };
            let e = if b.bytes.end >= d_end { b.bytes.end.saturating_add_signed(-delta) } else { b.bytes.end };
            (s..e, b.prefix.len(), b.quote_depth, b.is_list, b.indent.to_bits())
        })
        .eq(prev_ast.lines.iter().filter(|b| b.bytes.end <= d_start || b.bytes.start >= old_d_end)
            .map(|b| (b.bytes.clone(), b.prefix.len(), b.quote_depth, b.is_list, b.indent.to_bits())));
    let spans_match = ast.spans.iter().filter(|sp| sp.bytes.end <= d_start || sp.bytes.start >= d_end)
        .map(|sp| {
            let s = if sp.bytes.start >= d_end { sp.bytes.start.saturating_add_signed(-delta) } else { sp.bytes.start };
            let e = if sp.bytes.end >= d_end { sp.bytes.end.saturating_add_signed(-delta) } else { sp.bytes.end };
            (s..e, &sp.treatment)
        })
        .eq(prev_ast.spans.iter().filter(|sp| sp.bytes.end <= d_start || sp.bytes.start >= old_d_end)
            .map(|sp| (sp.bytes.clone(), &sp.treatment)));
    let covers_end = d_end == source.len();
    if codes_match && blocks_match && spans_match && (prev_at_end == now_at_end || covers_end) {
        Some(d_start..d_end)
    } else {
        None
    }
}

// The drag preview has its own text storage and can render while the live
// editor holds its overlays stable for mouse tracking.
unsafe fn render_markdown(text: &NSTextView, base_directory: Option<&Path>, preview: Option<TableSizePreview>) {
    let is_native: bool = msg_send![text, isKindOfClass:MarkdownEditor::class()];
    let native = is_native.then(|| &*(text as *const NSTextView as *const MarkdownEditor));
    // While a syllable is being composed the text belongs to the input
    // method: no attribute of it is touched, or the composition could end.
    // Incremental line-shift for overlays is handled in `on_marked_text` /
    // `set_image_safe_marked_text`, skipping re-parsing and view teardown
    // while `hasMarkedText` is true.
    let composing: bool = msg_send![text, hasMarkedText];
    if composing {
        let Some(native) = native.filter(|native| !native.raw() && preview.is_none()) else { return };
        if native.ivars().rendered.get().is_some() {
            return;
        }
        let seen = (
            native.ivars().doc_model.borrow().as_ref().map_or_else(|| fingerprint(&copy_text_utf8(text)), |m| m.fingerprint),
            text.string().length(),
            text.bounds().size.width,
        );
        if native.ivars().composed.replace(Some(seen)) == Some(seen) {
            return;
        }
    } else if let Some(native) = native {
        native.ivars().composed.set(None);
    }
    if let (Some(native), Some(base)) = (native, base_directory) {
        if native.ivars().base_directory.borrow().as_deref() != Some(base) {
            native.ivars().base_directory.replace(Some(base.to_owned()));
            native.ivars().last_styled_key.set(None);
            native.ivars().rendered.set(None);
        }
    }
    if let Some(native) = native.filter(|native| native.raw()) {
        return render_raw(text, native);
    }
    let remembered_base = native.and_then(|n| n.ivars().base_directory.borrow().clone());
    let base_directory = base_directory.or(remembered_base.as_deref());
    let base_buf = base_directory.map(Path::to_path_buf);

    let model = if let Some(native) = native {
        native.document_model()
    } else {
        let s = copy_text_utf8(text);
        DocumentModel::new_ephemeral(&s)
    };
    let _model_guard = DocumentModelGuard::push(model.clone());
    let source: &str = &model.source;
    let offsets = &model.offsets;
    let key = render_key_with_model(text, &model);
    let source_mark = key.text;
    let selection: NSRange = msg_send![text, selectedRange];
    let focused = key.focused;
    let all = NSRange::new(0, model.source_utf16_len);

    let same_presentation = native.is_some_and(|n| {
        preview.is_none()
            && !composing
            && !n.ivars().end_attributes_touched.get()
            && n.ivars().typing_rule.get().is_none()
            && !n.ivars().visible_rule_marks.get()
            && n.ivars().last_styled_model.borrow().as_ref().is_some_and(|pm| {
                pm.edit_generation == model.edit_generation
                    && pm.source_utf16_len == model.source_utf16_len
                    && pm.fingerprint == model.fingerprint
            })
            && n.ivars().last_styled_key.get().is_some_and(|pk| {
                pk.width == key.width
                    && pk.editable == key.editable
                    && pk.windowed == key.windowed
                    && pk.raw == key.raw
                    && pk.caret_at_end == key.caret_at_end
            })
    });
    // Selection/focus-only fast path: when document generation, width,
    // editability, windowed state, raw mode, and laid-out viewport are all
    // unchanged and EOF attributes weren't disturbed, skip AST/style/layout work.
    // Only editing the language of a code fence changes hidden ranges.
    // Use the original drawn images (including inline ones) for caret moves.
    let reuse_structure = native.is_some_and(|n| {
        !key.editable || (n.ivars().structure.borrow().is_some()
            && (n.ivars().last_styled_key.get().is_some_and(|pk| pk.selection == key.selection)
                || model.ast().codes.is_empty()))
    });
    if same_presentation && reuse_structure && native.is_some_and(|n| n.viewport_covered()) {
        if let Some(native) = native {
            let ast = model.ast();
            let caret = offsets.byte_for_utf16(selection.location);
            let mut placeholder_needed = false;
            let mut placeholder_frame: Option<(u8, NSRect)> = None;
            if let Some((_, content, level)) = heading_in_with_offsets(source, offsets, &ast.spans, selection) {
                if content.is_empty() && focused {
                    placeholder_needed = true;
                    if let Some(frame) = laid_out_fragment_rect(text, selection.location.saturating_sub(1)) {
                        let line_inset = laid_out_fragment(text, selection.location.saturating_sub(1))
                            .and_then(|fragment| fragment.textLineFragments().firstObject())
                            .map_or(0.0, |line| line.typographicBounds().origin.y);
                        let sides = native.ivars().sides.borrow();
                        let shift_x = sides.iter().find(|s| s.bytes.contains(&caret)).map_or(0.0, |s| s.left);
                        placeholder_frame = Some((
                            level,
                            NSRect::new(
                                NSPoint::new(EDITOR_INSET + LINE_PADDING + shift_x, frame.origin.y + line_inset),
                                NSSize::new(240.0, heading_size(level) + 10.0),
                            ),
                        ));
                    }
                }
            }
            let mut had_placeholder = false;
            for child in text.subviews() {
                if msg_send![&*child, isKindOfClass: HeadingPlaceholder::class()] {
                    had_placeholder = true;
                    child.removeFromSuperview();
                }
            }
            if placeholder_needed {
                if let Some((level, rect)) = placeholder_frame {
                    if text.window().is_some() {
                        let mtm = MainThreadMarker::new().unwrap();
                        let allocated = HeadingPlaceholder::alloc(mtm).set_ivars(());
                        let label: Retained<HeadingPlaceholder> = msg_send![super(allocated), initWithFrame:rect];
                        label.setStringValue(&NSString::from_str(&format!("제목 {level}")));
                        label.setFont(Some(&crate::font::bold(heading_size(level))));
                        label.setTextColor(Some(&NSColor::placeholderTextColor()));
                        label.setBezeled(false);
                        label.setDrawsBackground(false);
                        label.setEditable(false);
                        label.setSelectable(false);
                        text.addSubview(&label);
                    }
                }
            }
            if had_placeholder || placeholder_needed {
                text.setNeedsDisplay(true);
            }
            follow_typing_attributes(text);
            native.follow_link();
            native.ivars().rendered.set(Some(key));
            native.ivars().last_styled_key.set(Some(key));
            return;
        }
    }
    if let Some(native) = native.filter(|_| !composing) {
        native.ivars().end_room.set(None);
    }
    if let Some(native) = native {
        native.ivars().code_panels.borrow_mut().clear();
        native.ivars().line_numbers.borrow_mut().clear();
        native.ivars().list_labels.borrow_mut().clear();
        native.ivars().quote_bars.borrow_mut().clear();
        native.ivars().rule_bars.borrow_mut().clear();
        native.ivars().block_cache.borrow_mut().take();
    }

    let ast = model.ast();

    let grid_focus = text.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast::<InlineTable>().ok()).filter(|v|v.superview().is_some_and(|p|std::ptr::eq(&*p,text as &NSView))).map(|v| {
        (v.ivars().range.get().location,v.cells().iter().filter(|c|c.ivars().selected.get()).map(|c|c.position()).collect::<Vec<_>>())
    });
    // Tables, images, checkboxes and code buttons from the last pass are used again
    // where they still fit; building them costs more than styling the text.
    let mut old_tables: Vec<Retained<InlineTable>> = Vec::new();
    let mut old_images: Vec<Retained<InlineImage>> = Vec::new();
    let mut old_tasks: std::collections::VecDeque<Retained<TaskCheckbox>> = Default::default();
    let mut old_languages: Vec<Retained<CodeLanguageButton>> = Vec::new();
    let mut old_copies: std::collections::VecDeque<Retained<CodeCopyButton>> = Default::default();
    for child in text.subviews() {
        let child = match child.downcast::<InlineTable>() { Ok(view) => { old_tables.push(view); continue } Err(child) => child };
        let child = match child.downcast::<InlineImage>() { Ok(view) => { old_images.push(view); continue } Err(child) => child };
        let child = match child.downcast::<TaskCheckbox>() { Ok(view) => { old_tasks.push_back(view); continue } Err(child) => child };
        let child = match child.downcast::<CodeLanguageButton>() { Ok(view) => { old_languages.push(view); continue } Err(child) => child };
        let child = match child.downcast::<CodeCopyButton>() { Ok(view) => { old_copies.push_back(view); continue } Err(child) => child };
        let placeholder: bool = msg_send![&*child, isKindOfClass: HeadingPlaceholder::class()];
        if placeholder {
            child.removeFromSuperview();
        }
    }
    let Some(live) = text.textStorage() else {
        return;
    };

    // Determine whether we can restrict attribute generation/diffing to the edited
    // line window instead of iterating every line of a large document.
    let (prev_model_opt, prev_key_opt) = match native {
        Some(n) => (n.ivars().last_styled_model.borrow().clone(), n.ivars().last_styled_key.get()),
        None => (None, None),
    };
    let edit = native.and_then(|n| n.ivars().storage_edit.take());
    let (unchanged_prefix, unchanged_suffix_old, delta) = if let Some(pm) = prev_model_opt.as_ref() {
        diff_including_storage(&pm.source, source, offsets, edit)
    } else {
        (0, 0, source.len() as isize)
    };
    let edit_byte_range = if prev_model_opt.is_some() {
        let suffix_len = prev_model_opt.as_ref().unwrap().source.len().saturating_sub(unchanged_suffix_old);
        let new_end = source.len().saturating_sub(suffix_len);
        Some(unchanged_prefix.min(new_end)..new_end)
    } else {
        None
    };

    // Disable undo registration for presentation changes only. Do not clear the
    // undo manager, which contains the user's character edits and IME commits.
    let undo_pause = UndoPause::new(text);

    let blocks = &ast.lines;
    let mut all_spans = std::borrow::Cow::Borrowed(ast.spans.as_slice());
    // A line of `***` the writer is still typing is text (see
    // `rule_being_typed`).
    if let Some(typing) = native.and_then(|native| native.rule_being_typed(source)) {
        all_spans.to_mut().retain(|span| !(span.treatment == Treatment::Rule && typing.start <= span.bytes.start && span.bytes.start <= typing.end));
    }
    let syntax = line_syntax_with_tasks(source, &all_spans, Some(&ast.tasks));
    let rules: Vec<Range<usize>> = all_spans.iter()
        .filter(|span| span.treatment == Treatment::Rule)
        .map(|span| span.bytes.clone())
        .collect();
    let caret_heading = heading_in_with_offsets(source, offsets, &all_spans, selection);
    let links = link_sources(source, &all_spans);
    let codes = &ast.codes;

    let body = (text.bounds().size.width - 2.0 * EDITOR_INSET - 8.0).max(80.0);
    let mut image_specs = {
        let previous = native.map(|n| n.ivars().image_layout.borrow());
        inline_images_from_links(offsets, &ast.images, base_directory, body, previous.as_deref().map_or(&[], Vec::as_slice))
    };
    let mut tables = ast.tables.clone();
    if let Some(size) = &preview {
        for table in tables.iter_mut().filter(|table| table.bytes.start == size.start) {
            size.apply(table);
        }
    }
    let handle_room = if text.isEditable() { TABLE_HANDLE_SIZE } else { 0.0 };
    let sides = arrange_rows(source, &ast.blocks, &mut image_specs, &mut tables, body, handle_room);
    let image_layout_changed = native.is_some_and(|n| {
        let old = n.ivars().image_layout.borrow();
        old.len() != image_specs.len() || old.iter().zip(&image_specs).any(|(a, b)| {
            a.ordinal != b.ordinal || a.spacing != b.spacing || !std::rc::Rc::ptr_eq(&a.file, &b.file)
        })
    });
    let skip_storage_restyle = same_presentation && !image_layout_changed;

    // Incremental syntax highlight across code blocks (zero re-parse, LRU cache).
    let highlight_tokens = if !skip_storage_restyle && !ast.code_inputs.is_empty() {
        let prev_highlights = native.map(|n| n.ivars().code_highlights.borrow().clone()).unwrap_or_default();
        let priority_bytes = edit_byte_range.clone().or_else(|| {
            let vp_approx = visible_utf16_approx(text, model.source_utf16_len);
            Some(offsets.byte_for_utf16(vp_approx.0)..offsets.byte_for_utf16(vp_approx.1))
        });
        let (tokens, next_highlights) = code_highlight::highlight_blocks_incremental(
            source,
            &ast.code_inputs,
            &prev_highlights,
            unchanged_prefix,
            unchanged_suffix_old,
            delta,
            priority_bytes,
        );
        if let Some(native) = native {
            *native.ivars().code_highlights.borrow_mut() = next_highlights;
        }
        tokens
    } else {
        if !skip_storage_restyle {
            if let Some(native) = native {
                native.ivars().code_highlights.borrow_mut().clear();
            }
        }
        Vec::new()
    };

    // The hidden syntax of this very text, for the gates that keep it whole.
    let structure = native.filter(|_| preview.is_none() && text.isEditable()).map(|_| {
        let drawn: Vec<DrawnImage> = image_specs.iter()
            .map(|spec| (spec.link.bytes.clone(), spec.separator.clone()))
            .collect();
        let grids: Vec<Range<usize>> = tables.iter()
            .map(|table| table.bytes.start..table.separator_line(source).map_or(table.bytes.end, |line| line.end))
            .collect();
        let naming = (selection.length == 0).then(|| offsets.byte_for_utf16(selection.location));
        std::rc::Rc::new(note_atoms(source, &syntax, blocks, codes, &grids, &rules, &drawn, naming))
    });

    let mut terminal = None;
    let mut touched: Vec<NSRange> = Vec::new();
    let quote_gaps = markdown_shortcuts::quote_gaps(source, blocks);
    if !skip_storage_restyle {
        // Style a detached copy; only the lines that come out different are
        // copied onto the note afterwards.
        let storage = objc2_foundation::NSMutableAttributedString::initWithString(
            objc2_foundation::NSMutableAttributedString::alloc(),
            &text.string(),
        );
        let base = crate::font::regular(NOTE_FONT_SIZE);
        let ink = ink();
        let indigo = crate::theme::accent_glow(1.0);
        let secondary = crate::theme::ink_muted();
        let paper = crate::theme::editor_code_bg();
        let mono = NSFont::monospacedSystemFontOfSize_weight(14.0, 0.0);

    // Determine localized dirty byte range if safe to restrict `apply_styles_in_range`.
    let localized_range: Option<Range<usize>> = if !composing && preview.is_none() {
        if let (Some(pm), Some(pk), Some(n)) = (prev_model_opt.as_ref(), prev_key_opt, native) {
            if pk.width == key.width
                && !image_layout_changed
                && pk.editable == key.editable
                && pk.windowed == key.windowed
                && pk.raw == key.raw
                && !n.ivars().end_attributes_touched.get()
                && sides.is_empty()
                && n.ivars().sides.borrow().is_empty()
                && n.ivars().typing_rule.get().is_none()
                && !n.ivars().visible_rule_marks.get()
                && pm.source != model.source
            {
                let prev_ast = pm.ast();
                let image_ranges: Vec<Range<usize>> = image_specs.iter().map(|i| i.link.bytes.clone()).collect();
                let prev_at_end = pk.caret_at_end;
                let now_at_end = key.caret_at_end;
                compute_localized_range(
                    &prev_ast,
                    pm.source.len(),
                    &ast,
                    source,
                    &tables,
                    &image_ranges,
                    &quote_gaps,
                    unchanged_prefix,
                    unchanged_suffix_old,
                    delta,
                    prev_at_end,
                    now_at_end,
                )
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let active_range = localized_range.clone().unwrap_or(0..source.len());
    let active_utf16 = offsets.utf16_range(active_range.clone());
    let in_active = |r: &Range<usize>| r.end > active_range.start && r.start < active_range.end;

    storage.addAttribute_value_range(NSFontAttributeName, &base, active_utf16);
    let paragraph = body_paragraph();
    storage.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, active_utf16);
    // A blank line keeps the caret of a line of text (see `blank_paragraph`),
    // and the one right below a written line takes less room (see
    // `parting_paragraph`).
    let (blank, parting) = (blank_paragraph(&paragraph), parting_paragraph(&paragraph));
    let parted: Retained<NSDictionary<NSString, AnyObject>> = NSDictionary::from_slices(
        &[NSParagraphStyleAttributeName, &*parting_key()],
        &[&*parting as &AnyObject, &*objc2_foundation::NSNumber::new_bool(true) as &AnyObject],
    );
    let mut offset = active_range.start;
    let mut written = if offset > 0 {
        let prev_start = source[..offset - 1].rfind('\n').map_or(0, |i| i + 1);
        !source[prev_start..offset].trim().is_empty()
    } else {
        false
    };
    for line in source[active_range.clone()].split_inclusive('\n') {
        let empty = line.trim().is_empty();
        if empty {
            let range = offsets.utf16_range(offset..offset + line.len());
            if written {
                storage.addAttributes_range(&parted, range);
            } else {
                storage.addAttribute_value_range(NSParagraphStyleAttributeName, &blank, range);
            }
        }
        written = !empty;
        offset += line.len();
    }
    storage.addAttribute_value_range(NSForegroundColorAttributeName, &ink, active_utf16);
    // The blank line that ends the note under a quote is hidden once a line
    // follows it (see `quote_tail`), and what is typed below it then stands
    // a whole row lower: the row the caret below it counts on.
    if let Some(tail) = markdown_shortcuts::quote_tail(source, blocks).filter(|tail| *tail < source.len() && active_range.end == source.len()) {
        let range = offsets.utf16_range(tail..source.len());
        storage.addAttribute_value_range(NSParagraphStyleAttributeName, &blank, range);
        storage.removeAttribute_range(&parting_key(), range);
    }
    for block in blocks.iter().filter(|block| block.quote_depth > 0 && in_active(&block.bytes)) {
        storage.addAttribute_value_range(
            NSForegroundColorAttributeName, &secondary,
            offsets.utf16_range(block.bytes.clone()),
        );
    }
    for span in all_spans.iter() {
        if !in_active(&span.bytes) {
            continue;
        }
        let range = offsets.utf16_range(span.bytes.clone());
        if range.length == 0 {
            continue;
        }
        match &span.treatment {
            Treatment::Heading(level) => {
                let size = heading_size(*level);
                storage.addAttribute_value_range(
                    NSFontAttributeName,
                    &crate::font::bold(size),
                    range,
                );
            }
            Treatment::Bold => apply_font_trait(&storage, range, NSFontTraitMask::BoldFontMask),
            Treatment::Italic => apply_font_trait(&storage, range, NSFontTraitMask::ItalicFontMask),
            Treatment::Highlight => storage.addAttribute_value_range(NSBackgroundColorAttributeName, &highlight_colour(), range),
            Treatment::Strike | Treatment::Underline => {
                let one = objc2_foundation::NSNumber::new_isize(1);
                let key = if span.treatment == Treatment::Underline {
                    NSUnderlineStyleAttributeName
                } else {
                    NSStrikethroughStyleAttributeName
                };
                storage.addAttribute_value_range(key, &one, range);
            }
            Treatment::Code | Treatment::CodeBlock | Treatment::Table => {
                storage.addAttribute_value_range(NSFontAttributeName, &mono, range);
                storage.addAttribute_value_range(NSBackgroundColorAttributeName, &paper, range);
            }
            // Quote color is applied from committed visual blocks below the
            // base attributes, before inline colors, rather than parser spans.
            Treatment::Quote => {}
            Treatment::List => {}
            Treatment::Link(url) => {
                storage.addAttribute_value_range(NSForegroundColorAttributeName, &indigo, range);
                if native.is_some() {
                    storage.addAttribute_value_range(NSUnderlineStyleAttributeName, &objc2_foundation::NSNumber::new_isize(1), range);
                }
                if written_as(url, &["https://", "http://"])
                    || ((!text.isEditable() || native.is_none()) && written_as(url, &["mailto:"])) {
                    storage.addAttribute_value_range(
                        NSLinkAttributeName,
                        &NSString::from_str(url),
                        range,
                    );
                }
            }
            Treatment::Image => {
                storage.addAttribute_value_range(NSForegroundColorAttributeName, &indigo, range)
            }
            Treatment::Rule => {
                storage.addAttribute_value_range(NSForegroundColorAttributeName, &secondary, range)
            }
        }
    }
    // SUIT draws directional arrows as chevrons. Substitute only those glyphs,
    // preserving the surrounding run's size and weight.
    let font_manager = NSFontManager::sharedFontManager(MainThreadMarker::new().unwrap());
    for (offset, ch) in source[active_range.clone()]
        .char_indices()
        .filter(|(_, ch)| matches!(ch, '→' | '←' | '↔' | '⇒' | '⇐' | '⇔'))
    {
        let byte = active_range.start + offset;
        let range = offsets.utf16_range(byte..byte + ch.len_utf8());
        let current: Retained<NSFont> = msg_send![&*storage, attribute:NSFontAttributeName, atIndex:range.location, effectiveRange:std::ptr::null_mut::<NSRange>()];
        let fallback = NSFont::systemFontOfSize(current.pointSize());
        let fallback = font_manager.convertFont_toHaveTrait(&fallback, font_manager.traitsOfFont(&current));
        storage.addAttribute_value_range(NSFontAttributeName, &fallback, range);
    }
    for rule in &rules {
        if !in_active(rule) {
            continue;
        }
        let range = offsets.utf16_range(rule.clone());
        conceal(&storage, range, false);
        // Hidden marker glyphs must not collapse the rule's line or pull the
        // following empty paragraph's caret onto the divider.
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setMinimumLineHeight(24.0);
        paragraph.setMaximumLineHeight(24.0);
        paragraph.setParagraphSpacing(RULE_SPACING);
        storage.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
    }
    // A theme has a dozen inks and a long block thousands of tokens.
    let mut inks: Vec<([u8; 3], Retained<NSColor>)> = Vec::new();
    for token in highlight_tokens {
        if !in_active(&token.bytes) {
            continue;
        }
        let known = inks.iter().position(|(rgb, _)| *rgb == token.rgb).unwrap_or_else(|| {
            let [r, g, b] = token.rgb;
            inks.push((token.rgb, NSColor::colorWithSRGBRed_green_blue_alpha(
                r as f64 / 255.0,
                g as f64 / 255.0,
                b as f64 / 255.0,
                1.0,
            )));
            inks.len() - 1
        });
        storage.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &inks[known].1,
            offsets.utf16_range(token.bytes),
        );
    }
    let mut hidden = syntax.hidden();
    for (index, block) in blocks.iter().enumerate() {
        if in_active(&block.bytes) {
            let paragraph = NSMutableParagraphStyle::new();
            paragraph.setFirstLineHeadIndent(block.indent);
            paragraph.setHeadIndent(block.indent);
            paragraph.setMinimumLineHeight(body_line_height());
            paragraph.setLineSpacing(6.0);
            if block.is_list {
                // Only reserve space when another item follows. Keeping it after
                // the paragraph also keeps custom markers on the first text row.
                if blocks.get(index + 1).is_some_and(|next| {
                    next.is_list && next.bytes.start == block.bytes.end
                }) {
                    paragraph.setParagraphSpacing(NOTE_LIST_SPACING);
                }
            } else {
                paragraph.setParagraphSpacing(NOTE_PARAGRAPH_SPACING);
            }
            storage.addAttribute_value_range(
                NSParagraphStyleAttributeName,
                &paragraph,
                offsets.utf16_range(block.bytes.clone()),
            );
        }
        if in_active(&block.prefix) {
            hidden.push(block.prefix.clone());
        }
    }
    conceal_editable_syntax_in_range(&storage, source, active_range.clone(), 0, hidden);
    for code in codes {
        if !in_active(&code.bytes) {
            continue;
        }
        let paragraph = NSMutableParagraphStyle::new();
        paragraph.setHeadIndent(48.0);
        paragraph.setFirstLineHeadIndent(48.0);
        paragraph.setTailIndent(-16.0);
        storage.addAttribute_value_range(
            NSParagraphStyleAttributeName,
            &paragraph,
            offsets.utf16_range(code.bytes.clone()),
        );
        for (fence, height) in [(&code.open, 38.0), (&code.close, 14.0)] {
            if fence.is_empty() {
                continue;
            }
            let range = offsets.utf16_range(fence.clone());
            conceal(&storage, range, false);
            let p = NSMutableParagraphStyle::new();
            p.setMinimumLineHeight(height);
            p.setMaximumLineHeight(height);
            storage.addAttribute_value_range(NSParagraphStyleAttributeName, &p, range);
        }
    }
    for side in &sides {
        if !in_active(&side.bytes) {
            continue;
        }
        adjust_paragraphs(&storage, source, side.bytes.clone(), |style| {
            style.setFirstLineHeadIndent(style.firstLineHeadIndent() + side.left);
            style.setHeadIndent(style.headIndent() + side.left);
            if let Some(right) = side.right {
                style.setTailIndent(right + style.tailIndent().min(0.0));
            }
        });
    }
    // The blank line Markdown needs after an attachment is not a writing row.
    // When it ends the note, TextKit still hangs the end-of-document caret
    // line below it; `terminal` lets that offset count toward the reserved room.
    for spec in &image_specs {
        if in_active(&spec.link.bytes) {
            conceal(&storage, spec.range, true);
            style_anchor(&storage, spec.range, spec.spacing);
        }
        if let Some(separator) = &spec.separator {
            if text.isEditable() && separator.end == source.len() && spec.spacing > 0.0 {
                let range = offsets.utf16_range(separator.clone());
                terminal = Some((spec.range, spec.spacing, range.location));
            }
            if in_active(separator) {
                conceal(&storage, offsets.utf16_range(separator.clone()), true);
            }
        }
    }
    for table in &tables {
        if in_active(&table.bytes) {
            conceal(&storage, offsets.utf16_range(table.bytes.clone()), true);
            style_anchor(&storage, table.anchor(source), table.spacing);
        }
        if let Some(separator) = table.separator_line(source) {
            let range = offsets.utf16_range(separator.clone());
            if text.isEditable() && separator.end == source.len() && table.spacing > 0.0 {
                terminal = Some((table.anchor(source), table.spacing, range.location));
            }
            if in_active(&separator) {
                conceal(&storage, range, true);
            }
        }
    }
    // Nor is the blank line that ends a quote.
    for gap in &quote_gaps {
        if !in_active(gap) {
            continue;
        }
        let range = offsets.utf16_range(gap.clone());
        conceal(&storage, range, true);
        // The panel of a code block begins where its first line does, right
        // under the bar of the quote: the hidden line keeps them apart.
        if codes.iter().any(|code| code.bytes.start == gap.end) {
            adjust_paragraphs(&storage, source, gap.clone(), |style| {
                style.setMinimumLineHeight(QUOTE_PANEL_GAP);
                style.setMaximumLineHeight(QUOTE_PANEL_GAP);
            });
        }
    }
    // The end of the note is laid out alike wherever the caret is (see
    // `keep_end_row`), and the blank line that ends it gives way to a caret
    // on the empty line below it.
    if active_range.end == source.len() {
        let (string, caret_below) = (text.string(), caret_ends_note(all.length, selection));
        settle_end_face(&storage, &string);
        settle_end_mark(&storage, &string, &body_paragraph(), caret_below);
        settle_end_blank(&storage, &string, &body_paragraph(), caret_below);
    }
    if !composing {
        touched = if localized_range.is_some() {
            apply_styles_in_range(&live, &storage, source, active_range.clone(), 0)
        } else {
            apply_styles(&live, &storage, source)
        };
    }
    // Later corrections depend on the laid-out note and go straight to it.
    if !composing {
        follow_typing_attributes(text);
        if active_range.end == source.len() {
            keep_end_row(text, false);
        }
    }
    } else {
        if !composing {
            follow_typing_attributes(text);
        }
    }
    let storage = live;
    let caret = offsets.byte_for_utf16(selection.location);
    // The room a column's last line holds open below itself, down to the end
    // of its attachment: the bytes of that line and how much it is.
    let mut held_open: Vec<(Range<usize>, f64)> = Vec::new();
    // Attribute edits can invalidate multiple downstream TextKit 2 fragments.
    // Complete only viewport + side-column + terminal layout synchronously.
    let mut extra_ranges: Vec<NSRange> = Vec::with_capacity(sides.len() + 3);
    extra_ranges.push(NSRange::new(selection.location, 0));
    if let Some((_, _, sep_loc)) = terminal {
        extra_ranges.push(NSRange::new(sep_loc.min(all.length), all.length.saturating_sub(sep_loc.min(all.length))));
    }
    for side in &sides {
        let side_end = offsets.utf16_offset(side.bytes.end);
        let lo = side.anchor.min(side_end);
        let hi = side.anchor.max(side_end);
        extra_ranges.push(NSRange::new(lo, hi - lo));
    }
    let vp_range: Option<(usize, usize)> = if let Some(manager) = text.textLayoutManager() {
        if let Some(content) = manager.textContentManager() {
            let mut vp = ensure_viewport_layout(text, &manager, &content, &touched, &extra_ranges);
            if let Some((anchor, spacing, separator)) = terminal.filter(|_| !composing) {
                // The caret line hangs below the hidden separator. Take what
                // it stands lower than a typed line would out of the room, so
                // the first typed character stays where the empty caret was.
                if let Some(fragment) = laid_out_fragment(text, separator) {
                    let lines = fragment.textLineFragments();
                    if lines.count() > 1 {
                        // Where that line stands once the caret is on it,
                        // whatever line the caret is on while this pass runs
                        // (see `last_line_paragraph`): a line's height below
                        // a separator of one line break, the room before a
                        // paragraph below one of two. A typed line starts
                        // below its 6pt line spacing; the caret line does not.
                        let first = lines.firstObject().unwrap();
                        let top = first.typographicBounds();
                        let caret_line = top.origin.y + if first.characterRange().length == 1 { body_line_height() } else { top.size.height + 6.0 };
                        let inset = caret_line - 6.0;
                        style_anchor(&storage, anchor, spacing - inset);
                        if let Some(native) = native {
                            native.ivars().end_room.set(Some((anchor, spacing)));
                        }
                        let tail_start = anchor.location.min(all.length);
                        ensure_utf16_range_layout(&manager, &content, NSRange::new(tail_start, all.length.saturating_sub(tail_start)));
                    }
                }
            }
            // A side block shorter than its attachment still ends the row
            // below it. Later rows only move down, so one pass is enough.
            for side in &sides {
                let Some(top) = laid_out_fragment_rect(text, side.anchor) else { continue };
                let end = offsets.utf16_offset(side.bytes.end);
                let bottom = if side.bytes.end < source.len() {
                    laid_out_fragment_rect(text, end).map(|r| r.origin.y)
                } else if source.ends_with('\n') {
                    // The note ends here: the empty caret line follows the
                    // spacing, 6pt above where a typed line would start.
                    laid_out_fragment(text, end.saturating_sub(1)).and_then(|fragment| {
                        let line = fragment.textLineFragments().lastObject()?.typographicBounds();
                        Some(text.textContainerOrigin().y + fragment.layoutFragmentFrame().origin.y + line.origin.y - 6.0)
                    })
                } else {
                    laid_out_fragment_rect(text, end.saturating_sub(1)).map(|r| r.origin.y + r.size.height)
                };
                let missing = bottom.map_or(0.0, |bottom| top.origin.y + side.reserve - bottom);
                if missing > 0.5 {
                    // The column's last line, which may be an empty one.
                    let column = &source[side.bytes.clone()];
                    let content_str = column.strip_suffix('\n').map_or(column, |rest| rest.strip_suffix('\r').unwrap_or(rest));
                    let last = side.bytes.start + content_str.rfind('\n').map_or(0, |n| n + 1);
                    if !composing && !skip_storage_restyle {
                        adjust_paragraphs(&storage, source, last..side.bytes.end, |style| {
                            style.setParagraphSpacing(style.paragraphSpacing() + missing);
                        });
                    }
                    // TextKit lays out no room below a line that ends the
                    // note without a line break.
                    held_open.push((last..side.bytes.end, if column.ends_with('\n') { missing } else { 0.0 }));
                }
            }
            if !held_open.is_empty() {
                let held_ranges: Vec<NSRange> = held_open.iter().map(|(r, _)| offsets.utf16_range(r.clone())).collect();
                vp = ensure_viewport_layout(text, &manager, &content, &held_ranges, &held_ranges);
            }
            vp
        } else {
            None
        }
    } else {
        None
    };
    let in_vp = |loc: usize| vp_range.is_none_or(|(s, e)| loc >= s && loc <= e);
    let span_in_vp = |s_loc: usize, e_loc: usize| vp_range.is_none_or(|(vs, ve)| e_loc >= vs && s_loc <= ve);
    let vis_bounds = visible_container_bounds(text);
    let tc_origin = text.textContainerOrigin();
    let vp_view_top = tc_origin.y + vis_bounds.origin.y;
    let vp_view_bottom = vp_view_top + vis_bounds.size.height;
    let last_img_before = vp_range.and_then(|(vs, _)| image_specs.iter().rposition(|s| s.range.location < vs));
    let last_tbl_before = vp_range.and_then(|(vs, _)| tables.iter().rposition(|t| t.anchor(source).location < vs));
    drop(undo_pause);
    let shift = |byte: usize| sides.iter().find(|s| s.bytes.contains(&byte)).map_or(0.0, |s| s.left);
    // Left edge and width of the column that holds this byte.
    let column = |byte: usize| {
        let full = (text.bounds().size.width - 2.0 * EDITOR_INSET).max(80.0);
        match sides.iter().find(|s| s.bytes.contains(&byte)) {
            Some(s) => (EDITOR_INSET + s.left, s.right.map_or(full - s.left, |right| right + LINE_PADDING)),
            None => (EDITOR_INSET, full),
        }
    };
    if let Some(native) = native {
        for rule in &rules {
            let loc = offsets.utf16_offset(rule.start);
            if !in_vp(loc) {
                continue;
            }
            if let Some(fragment) = laid_out_fragment(text, loc) {
                // The middle of the rule's own line and the space under it.
                // Its fragment also holds the empty last line of a note that
                // ends under the rule, so the fragment's middle is not it.
                let frame = fragment_rect(text, &fragment);
                let middle = fragment.textLineFragments().firstObject().map_or(frame.size.height / 2.0, |line| {
                    let line = line.typographicBounds();
                    line.origin.y + (line.size.height + RULE_SPACING) / 2.0
                });
                native.ivars().rule_bars.borrow_mut().push(NSRect::new(
                    NSPoint::new(EDITOR_INSET + LINE_PADDING, frame.origin.y + middle),
                    NSSize::new((text.bounds().size.width - 2.0 * (EDITOR_INSET + LINE_PADDING)).max(1.0), 1.0),
                ));
            }
        }
        for block in blocks {
            // Only an item of a list and a quote have something beside them.
            if block.label.is_none() && block.quote_depth == 0 {
                continue;
            }
            let block_start_u16 = offsets.utf16_offset(block.prefix.start);
            let block_end_u16 = offsets.utf16_offset(block.bytes.end);
            if !span_in_vp(block_start_u16, block_end_u16) {
                continue;
            }
            let fragment = laid_out_fragment(text, block_start_u16).or_else(|| {
                let manager = text.textLayoutManager()?;
                let content = manager.textContentManager()?;
                ensure_utf16_range_layout(&manager, &content, NSRange::new(block_start_u16, 1));
                laid_out_fragment(text, block_start_u16)
            });
            let Some(fragment) = fragment else {
                continue;
            };
            let frame = fragment_rect(text, &fragment);
            if let Some(label) = &block.label {
                let size = if label == "•" { (28.0_f64 - 4.0 * block.list_depth as f64).max(16.0) } else { 16.0 };
                let width = label.chars().count() as f64 * 9.0;
                let line_inset = fragment.textLineFragments().firstObject()
                    .map_or(0.0, |line| line.typographicBounds().origin.y);
                native.ivars().list_labels.borrow_mut().push((
                    label.clone(),
                    // A number is on the line of its item, the first line of
                    // the note too, which has no room above it. A bullet is
                    // as far from the text as the point of a number is.
                    NSPoint::new(
                        EDITOR_INSET + LINE_PADDING + shift(block.bytes.start) + block.indent - width - if label == "•" { 7.0 } else { 4.0 },
                        frame.origin.y + line_inset - if label == "•" { 3.0 + (size - 16.0) / 2.0 } else { 1.0 },
                    ),
                    size,
                ));
            }
            if block.quote_depth > 0 {
                // The bar stands beside the quote: not beside the empty line
                // that ends the note below it, nor beside the room the last
                // line of a column holds open down to the end of its
                // attachment.
                let held = held_open.iter().find(|(line, _)| line.contains(&block.prefix.start)).map_or(0.0, |(_, room)| *room);
                let height = paragraph_height(&fragment) - held;
                for depth in 0..block.quote_depth {
                    native.ivars().quote_bars.borrow_mut().push(NSRect::new(
                        NSPoint::new(
                            EDITOR_INSET + LINE_PADDING + shift(block.bytes.start) + depth as f64 * 20.0,
                            frame.origin.y + 2.0,
                        ),
                        NSSize::new(3.0, (height - 4.0).max(20.0)),
                    ));
                }
            }
        }
    }
    let image_frames: Vec<Option<NSRect>> = image_specs.iter().enumerate().map(|(idx, spec)| {
        let anchor_loc = spec.range.location;
        if vp_range.is_some_and(|(_, ve)| anchor_loc > ve) {
            return None;
        }
        let local = if in_vp(anchor_loc) {
            laid_out_fragment_rect(text, anchor_loc)?
        } else {
            let vs = vp_range.map_or(0, |(vs, _)| vs);
            laid_out_fragment_rect(text, anchor_loc).or_else(|| {
                if Some(idx) == last_img_before || vs.saturating_sub(anchor_loc) <= 512 {
                    let manager = text.textLayoutManager()?;
                    let content = manager.textContentManager()?;
                    ensure_utf16_range_layout(&manager, &content, NSRange::new(anchor_loc, 1));
                    laid_out_fragment_rect(text, anchor_loc)
                } else {
                    None
                }
            })?
        };
        let frame = NSRect::new(
            NSPoint::new(EDITOR_INSET + spec.x, (local.origin.y + IMAGE_PADDING).max(tc_origin.y)),
            spec.size,
        );
        if !in_vp(anchor_loc) && (frame.origin.y + frame.size.height < vp_view_top || frame.origin.y > vp_view_bottom) {
            return None;
        }
        Some(frame)
    }).collect();
    if text.window().is_some() {
        let mtm = MainThreadMarker::new().unwrap();
        for code in codes {
            let open_range = offsets.utf16_range(code.open.clone());
            let code_range = offsets.utf16_range(code.bytes.clone());
            let code_end = code_range.location + code_range.length;
            if !span_in_vp(open_range.location, code_end) {
                continue;
            }
            let top = laid_out_fragment_rect(text, open_range.location).or_else(|| {
                let manager = text.textLayoutManager()?;
                let content = manager.textContentManager()?;
                ensure_utf16_range_layout(&manager, &content, NSRange::new(open_range.location, 1));
                laid_out_fragment_rect(text, open_range.location)
            });
            let Some(top) = top else {
                continue;
            };
            let bottom_index = code_range.location + code_range.length.saturating_sub(1);
            let bottom = laid_out_fragment_rect(text, bottom_index)
                .or_else(|| vp_range.and_then(|(_, ve)| laid_out_fragment_rect(text, ve.min(bottom_index))))
                .unwrap_or(top);
            // A terminal closing fence and the extra editable EOF line share
            // one layout fragment. Keep the following caret outside the panel.
            let footer_height = if !code.close.is_empty() {
                laid_out_fragment(text, bottom_index)
                    .and_then(|f| f.textLineFragments().firstObject())
                    .map_or(bottom.size.height, |line| line.typographicBounds().size.height)
            } else { bottom.size.height };
            let (left, width) = column(code.bytes.start);
            let panel = NSRect::new(
                NSPoint::new(left, top.origin.y),
                NSSize::new(width, bottom.origin.y + footer_height - top.origin.y),
            );
            if let Some(native) = native {
                native.ivars().code_panels.borrow_mut().push(panel);
            }
            let canonical = code_highlight::canonical_language(&code.language);
            let listed = CODE_LANGUAGES.iter().find(|(id, _)| canonical == *id).map(|(_, title)| *title);
            // Only the first word of the info string is a language.
            // Keep indentation, fence, options and CRLF exactly as written.
            let info = &source[code.open.start + code.fence.len()..code.open.end];
            let info = info.trim_start_matches([' ', '\t']);
            let start = code.open.end - info.len();
            let len = info.find(char::is_whitespace).unwrap_or(info.len());
            let language_range = offsets.utf16_range(start..start + len);
            let language_frame = NSRect::new(NSPoint::new(panel.origin.x + 12.0, top.origin.y + 4.0), NSSize::new(160.0_f64.min(panel.size.width - 80.0).max(60.0), 28.0));
            // A menu already lists what its own language needs.
            let kept = old_languages.iter().position(|old| old.ivars().language == code.language);
            let button = match kept {
                Some(index) => {
                    let button = old_languages.remove(index);
                    button.ivars().range.set(language_range);
                    button.ivars().fingerprint.set(source_mark);
                    if button.frame() != language_frame {
                        button.setFrame(language_frame);
                    }
                    button
                }
                None => {
                    let allocated = CodeLanguageButton::alloc(mtm).set_ivars(CodeLanguageState {
                        text: Weak::new(text),
                        range: std::cell::Cell::new(language_range),
                        fingerprint: std::cell::Cell::new(source_mark),
                        language: code.language.clone(),
                    });
                    let button: Retained<CodeLanguageButton> = msg_send![super(allocated), initWithFrame:language_frame, pullsDown:false];
                    for (_, title) in CODE_LANGUAGES {
                        button.addItemWithTitle(&NSString::from_str(title));
                    }
                    if listed.is_none() {
                        button.addItemWithTitle(&NSString::from_str(&code.language));
                    }
                    button.setBordered(false);
                    button.setFont(Some(&crate::font::regular(13.0)));
                    button.setTarget(Some(&button));
                    button.setAction(Some(sel!(changeLanguage:)));
                    text.addSubview(&button);
                    button
                }
            };
            // A change the editor refused leaves the menu on another item.
            let title = listed.unwrap_or(&code.language);
            if button.titleOfSelectedItem().is_none_or(|selected| selected.to_string() != title) {
                button.selectItemWithTitle(&NSString::from_str(title));
            }
            if button.isEnabled() != text.isEditable() {
                button.setEnabled(text.isEditable());
            }
            let body_str = trim_code_newline(&source[code.open.end..code.close.start]);
            let copy_frame = NSRect::new(NSPoint::new(panel.origin.x + panel.size.width - 64.0, top.origin.y + 6.0), NSSize::new(52.0, 24.0));
            let copy = match old_copies.pop_front() {
                Some(copy) => {
                    if copy.frame() != copy_frame {
                        copy.setFrame(copy_frame);
                    }
                    // Styling again has always put "복사됨" back to "복사".
                    if copy.title().to_string() != "복사" {
                        copy.setTitle(&NSString::from_str("복사"));
                    }
                    copy
                }
                None => {
                    let allocated = CodeCopyButton::alloc(mtm).set_ivars(CodeCopyState { code: RefCell::new(String::new()) });
                    let copy: Retained<CodeCopyButton> = msg_send![super(allocated), initWithFrame:copy_frame];
                    copy.setTitle(&NSString::from_str("복사"));
                    copy.setBordered(false);
                    copy.setFont(Some(&crate::font::regular(12.0)));
                    copy.setTarget(Some(&copy));
                    copy.setAction(Some(sel!(copyCode:)));
                    text.addSubview(&copy);
                    copy
                }
            };
            code.update_copy_text(source, &ast, body_str, &mut copy.ivars().code.borrow_mut());
            let mut offset = code.open.end;
            for (number, line) in body_str.split_inclusive('\n').enumerate() {
                let loc = offsets.utf16_offset(offset);
                if in_vp(loc) {
                    if let (Some(native), Some(frame)) = (native, laid_out_fragment_rect(text, loc)) {
                        native.ivars().line_numbers.borrow_mut().push((
                            (number + 1).to_string(),
                            NSPoint::new(panel.origin.x + 12.0, frame.origin.y + 1.0),
                        ));
                    }
                }
                offset += line.len();
            }
        }
        if let Some((_, content, level)) = caret_heading {
            if content.is_empty() && focused {
                if let Some(frame) =
                    laid_out_fragment_rect(text, selection.location.saturating_sub(1))
                {
                    // Place the placeholder on the text row with the caret.
                    let line_inset = laid_out_fragment(text, selection.location.saturating_sub(1))
                        .and_then(|fragment| fragment.textLineFragments().firstObject())
                        .map_or(0.0, |line| line.typographicBounds().origin.y);
                    let allocated = HeadingPlaceholder::alloc(mtm).set_ivars(());
                    let label: Retained<HeadingPlaceholder> = msg_send![super(allocated), initWithFrame:NSRect::new(NSPoint::new(EDITOR_INSET + LINE_PADDING + shift(caret), frame.origin.y + line_inset), NSSize::new(240.0, heading_size(level) + 10.0))];
                    label.setStringValue(&NSString::from_str(&format!("제목 {level}")));
                    label.setFont(Some(&crate::font::bold(heading_size(level))));
                    label.setTextColor(Some(&NSColor::placeholderTextColor()));
                    label.setBezeled(false);
                    label.setDrawsBackground(false);
                    label.setEditable(false);
                    label.setSelectable(false);
                    text.addSubview(&label);
                }
            }
        }
        text.setNeedsDisplay(true);
        if native.is_some() { mark_overlay(text).setNeedsDisplay(true); }
        for (checked, bytes) in &ast.tasks {
            let byte = bytes.start;
            let range = offsets.utf16_range(bytes.clone());
            if !in_vp(range.location) {
                continue;
            }
            let Some(fragment) = laid_out_fragment(text, range.location) else {
                continue;
            };
            let local = fragment_rect(text, &fragment);
            let indent = blocks
                .get(blocks.partition_point(|b| b.bytes.end <= byte))
                .filter(|b| b.bytes.contains(&byte))
                .map_or(0.0, |b| b.indent);
            // The box is in the middle of the first line of its item.
            let line = fragment.textLineFragments().firstObject()
                .map_or(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 18.0)), |line| line.typographicBounds());
            let frame = NSRect::new(
                NSPoint::new(
                    EDITOR_INSET + LINE_PADDING + shift(byte) + indent - 24.0,
                    local.origin.y + line.origin.y + ((line.size.height - 18.0) / 2.0).round(),
                ),
                NSSize::new(18.0, 18.0),
            );
            let checkbox = match old_tasks.pop_front() {
                Some(checkbox) => {
                    checkbox.ivars().range.set(range);
                    checkbox.ivars().fingerprint.set(source_mark);
                    if checkbox.frame() != frame {
                        checkbox.setFrame(frame);
                    }
                    checkbox
                }
                None => {
                    let allocated = TaskCheckbox::alloc(mtm).set_ivars(CheckboxState {
                        text: Weak::new(text),
                        range: std::cell::Cell::new(range),
                        fingerprint: std::cell::Cell::new(source_mark),
                    });
                    let checkbox: Retained<TaskCheckbox> = msg_send![super(allocated),initWithFrame:frame];
                    checkbox.setTitle(&NSString::from_str(""));
                    checkbox.setButtonType(NSButtonType::Switch);
                    checkbox.setTarget(Some(&checkbox));
                    checkbox.setAction(Some(sel!(toggle:)));
                    text.addSubview(&checkbox);
                    checkbox
                }
            };
            let state = if *checked { 1 } else { 0 };
            if checkbox.state() != state {
                checkbox.setState(state);
            }
            if checkbox.isEnabled() != text.isEditable() {
                checkbox.setEnabled(text.isEditable());
            }
        }
        let mut reach: f64 = 0.0;
        for (tbl_idx, table) in tables.iter().enumerate() {
            let anchor_loc = table.anchor(source).location;
            if vp_range.is_some_and(|(_, ve)| anchor_loc > ve) {
                continue;
            }
            let local = if in_vp(anchor_loc) {
                let Some(local) = laid_out_fragment_rect(text, anchor_loc) else {
                    continue;
                };
                local
            } else {
                let vs = vp_range.map_or(0, |(vs, _)| vs);
                let local = laid_out_fragment_rect(text, anchor_loc).or_else(|| {
                    if Some(tbl_idx) == last_tbl_before || vs.saturating_sub(anchor_loc) <= 512 {
                        let manager = text.textLayoutManager()?;
                        let content = manager.textContentManager()?;
                        ensure_utf16_range_layout(&manager, &content, NSRange::new(anchor_loc, 1));
                        laid_out_fragment_rect(text, anchor_loc)
                    } else {
                        None
                    }
                });
                let Some(local) = local else {
                    continue;
                };
                local
            };
            let widths = table.widths(handle_room);
            let grid_width = widths.iter().sum::<f64>();
            let width = grid_width + handle_room;
            let frame = NSRect::new(
                NSPoint::new(EDITOR_INSET + table.x, local.origin.y + TABLE_TOP_PADDING),
                NSSize::new(width, table.height() + handle_room),
            );
            if !in_vp(anchor_loc) && (frame.origin.y + frame.size.height < vp_view_top || frame.origin.y > vp_view_bottom) {
                continue;
            }
            let table_range = offsets.utf16_range(table.bytes.clone());
            let built_from = table.built_from(source, handle_room, text.isEditable());
            // A drag preview has provisional sizes. A changed grid may
            // have deferred layout while Tab kept a cell editor active.
            let kept = old_tables.iter().enumerate()
                .filter(|(_, old)| {
                    preview.is_none()
                        && old.ivars().built_from == built_from
                        && old.ivars().base_directory.as_deref() == base_directory
                        && !old.ivars().needs_layout.get()
                })
                .min_by_key(|(_, old)| old.ivars().range.get().location.abs_diff(table_range.location))
                .map(|(index, _)| index);
            if let Some(view) = kept.map(|index| old_tables.swap_remove(index)) {
                view.ivars().range.set(table_range);
                if view.frame().origin != frame.origin {
                    view.setFrameOrigin(frame.origin);
                }
                for cell in view.cells() {
                    let (row, column) = cell.position();
                    cell.ivars().range.set(offsets.utf16_range(table.cell_ranges[row][column].clone()));
                    cell.ivars().fingerprint.set(source_mark);
                }
                // As when it was built again: only the grid that holds the
                // keyboard keeps its selected cells.
                let holds_keyboard = view.window().and_then(|w| w.firstResponder())
                    .is_some_and(|r| std::ptr::eq(Retained::as_ptr(&r) as *const AnyObject, Retained::as_ptr(&view) as *const AnyObject));
                if !holds_keyboard {
                    view.clear_selection();
                }
                reach = reach.max(frame.origin.y + frame.size.height);
                continue;
            }
            let allocated = InlineTable::alloc(mtm).set_ivars(InlineTableState {
                text: Weak::new(text),
                range: std::cell::Cell::new(table_range),
                base_directory: base_directory.map(Path::to_path_buf),
                built_from,
                needs_layout: Default::default(),
            });
            let view: Retained<InlineTable> = msg_send![super(allocated),initWithFrame:frame];
            if text.isEditable() {
                add_table_handle(&view, true, NSRect::new(NSPoint::new(grid_width, 0.0), NSSize::new(handle_room, table.height())));
                add_table_handle(&view, false, NSRect::new(NSPoint::new(0.0, table.height()), NSSize::new(grid_width, handle_room)));
            }
            let mut y = 0.;
            let mut previous_cell: Option<Retained<TableCell>> = None;
            for (row_index, row) in table.rows.iter().enumerate() {
                let mut x = 0.;
                let height = table.row_height(row_index);
                for (column, contents) in row.iter().enumerate() {
                    let cell_range = table.cell_ranges[row_index][column].clone();
                    let allocated = TableCell::alloc(mtm).set_ivars(TableCellState {
                        text: Weak::new(text),
                        range: std::cell::Cell::new(offsets.utf16_range(cell_range.clone())),
                        fingerprint: std::cell::Cell::new(source_mark),
                        row: row_index, column, selected: Default::default(),
                        original_display: RefCell::new(contents.clone()),
                        editing_markdown: Default::default(),
                        markdown: RefCell::new(grid_editable_source(&source[cell_range.clone()])),
                        committing: std::cell::Cell::new(false),
                    });
                    let cell: Retained<TableCell> = msg_send![super(allocated), initWithFrame:NSRect::new(
                        NSPoint::new(x, y),
                        NSSize::new(widths[column] - 1.0, height - 1.0),
                    )];
                    x += widths[column];
                    let centered: Retained<GridFieldCell> = msg_send![GridFieldCell::alloc(mtm), initTextCell:&*NSString::from_str(contents)];
                    centered.setUsesSingleLineMode(false);
                    centered.setWraps(true);
                    cell.setCell(Some(&centered));
                    cell.setAlignment(table.alignment(row_index, column));
                    cell.setStringValue(&NSString::from_str(contents));
                    cell.setBezeled(false);
                    // Parser-inserted missing cells have no actual source slot.
                    // Keep those selectable instead of corrupting another row.
                    cell.setEditable(
                        text.isEditable() && ((row_index == 0 && column == 0 && table.marker.is_some()) || table_cell_has_source_slot(source, &cell_range)),
                    );
                    cell.setSelectable(true);
                    cell.setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*cell)));
                    cell.setTarget(Some(&cell));
                    cell.setAction(Some(sel!(commitCell:)));
                    cell.setDrawsBackground(true);
                    cell.setBackgroundColor(Some(&crate::theme::table_cell_bg(row_index == 0, false)));
                    let font = if row_index == 0 {
                        crate::font::bold(13.0)
                    } else {
                        crate::font::regular(13.0)
                    };
                    cell.setFont(Some(&font));
                    cell.setTextColor(Some(&ink()));
                    render_grid_cell(&cell, &table);
                    if let Some(previous) = &previous_cell {
                        previous.setNextKeyView(Some(&cell));
                    }
                    previous_cell = Some(cell.clone());
                    view.addSubview(&cell);
                }
                y += height;
            }
            if text.isEditable() { add_grid_dividers(&view, &widths, &table); }
            text.addSubview(&view);
            reach = reach.max(frame.origin.y + frame.size.height);
            if let Some((_,selected)) = grid_focus.as_ref().filter(|(at,_)|*at == view.ivars().range.get().location) {
                if let (Some(a),Some(b)) = (selected.first(),selected.last()) {
                    view.select(*a,*b);
                    if let Some(w) = view.window() {w.makeFirstResponder(Some(&view));}
                }
            }
        }
        if image_layout_changed && !composing && preview.is_none() {
            if let Some(native) = native {
                let mut layout = native.ivars().image_layout.borrow_mut();
                layout.clear();
                layout.extend(image_specs.iter().map(|i| ImageLayout {
                    ordinal: i.ordinal, spacing: i.spacing, file: i.file.clone(),
                }));
            }
        }
        for (spec, frame) in image_specs.into_iter().zip(image_frames) {
            let Some(frame) = frame else {
                continue;
            };
            let Some(image) = spec.file.visible() else { continue };
            let is_diagram = image_edit::is_diagram_link(&spec.link.destination);
            let kept = old_images.iter().enumerate()
                .filter(|(_, old)| {
                    old.ivars().link.borrow().destination == spec.link.destination
                        && *old.ivars().base.borrow() == base_buf
                        && old.content_frame().size == frame.size
                })
                .min_by_key(|(_, old)| old.ivars().range.get().location.abs_diff(spec.range.location))
                .map(|(index, _)| index);
            if let Some(image_view) = kept.map(|index| old_images.swap_remove(index)) {
                *image_view.ivars().link.borrow_mut() = spec.link;
                image_view.ivars().fingerprint.set(source_mark);
                image_view.ivars().range.set(spec.range);
                image_view.ivars().limit.set(spec.limit);
                let image_changed = image_view
                    .image()
                    .is_none_or(|cur| Retained::as_ptr(&cur) != Retained::as_ptr(&image));
                if image_changed {
                    image_view.setImage(Some(&image));
                    if is_diagram {
                        set_image_label(&image_view, &image, true);
                    }
                }
                image_view.set_content_origin(frame.origin);
                image_view.sync_selection();
                reach = reach.max(frame.origin.y + frame.size.height);
                continue;
            }
            let allocated = InlineImage::alloc(mtm).set_ivars(ImageState {
                selected: Default::default(),
                text: Weak::new(text),
                range: std::cell::Cell::new(spec.range),
                limit: std::cell::Cell::new(spec.limit),
                base: RefCell::new(base_buf.clone()),
                link: RefCell::new(spec.link),
                fingerprint: std::cell::Cell::new(source_mark),
                targets: Default::default(),
                preview: Default::default(),
                drag: std::cell::Cell::new(None),
            });
            let image_view: Retained<InlineImage> = msg_send![super(allocated),initWithFrame:frame];
            image_view.setImage(Some(&image));
            image_view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            set_image_label(&image_view, &image, is_diagram);
            text.addSubview(&image_view);
            image_view.sync_selection();
            reach = reach.max(frame.origin.y + frame.size.height);
        }
        // An attachment taller than the note's last line must remain scrollable.
        if reach + 30.0 > text.frame().size.height {
            let mut size = text.frame().size;
            size.height = reach + 30.0;
            text.setFrameSize(size);
        }
    }
    for view in old_tables { view.removeFromSuperview(); }
    for view in old_images { view.removeFromSuperview(); }
    for view in old_tasks { view.removeFromSuperview(); }
    for view in old_languages { view.removeFromSuperview(); }
    for view in old_copies { view.removeFromSuperview(); }
    if let Some(native) = native {
        *native.ivars().sides.borrow_mut() = sides;
        native.refresh_blocks();
        // The pass after the composition styles its text: this one is not
        // remembered as a finished pass.
        if composing {
            return;
        }
        // A drag preview shows sizes the source does not have yet.
        native.ivars().rendered.set(preview.is_none().then_some(key));
        if preview.is_some() {
            native.ivars().last_styled_key.set(None);
        } else {
            *native.ivars().last_styled_model.borrow_mut() = Some(model.clone());
            native.ivars().last_styled_key.set(Some(key));
            native.ivars().end_attributes_touched.set(false);
            native.ivars().visible_rule_marks.set(all_spans.len() != ast.spans.len());
            *native.ivars().structure.borrow_mut() = structure.map(|structure| (key.text, key.length, structure));
            *native.ivars().links.borrow_mut() = (key.text, key.length, links);
            native.follow_link();
            if prev_key_opt.is_some_and(|previous| previous.width != key.width) {
                native.reposition_quick_tools();
            }
        }
    }
}

/// Include identical runs that TextKit actually touched. The start of the
/// unchanged suffix is expressed in the old text's coordinates.
fn diff_including_storage(
    old: &str,
    new: &str,
    offsets: &OffsetMap,
    edit: Option<NSRange>,
) -> (usize, usize, isize) {
    let (start, tail, delta) = diff_bytes(old, new);
    let Some(range) = edit else { return (start, tail, delta) };
    let first = offsets.byte_for_utf16(range.location);
    let last = offsets.byte_for_utf16(range.location + range.length);
    (start.min(first), tail.max(last.saturating_add_signed(-delta)), delta)
}

fn diff_bytes(old: &str, new: &str) -> (usize, usize, isize) {
    let a = old.as_bytes();
    let b = new.as_bytes();
    let min_len = a.len().min(b.len());
    let mut prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    while prefix > 0 && (!old.is_char_boundary(prefix) || !new.is_char_boundary(prefix)) {
        prefix -= 1;
    }
    let mut suffix = 0usize;
    let max_suffix = min_len - prefix;
    while suffix < max_suffix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        suffix += 1;
    }
    while suffix > 0 && (!old.is_char_boundary(a.len() - suffix) || !new.is_char_boundary(b.len() - suffix)) {
        suffix -= 1;
    }
    let unchanged_suffix_old = a.len() - suffix;
    let delta = b.len() as isize - a.len() as isize;
    (prefix, unchanged_suffix_old, delta)
}

unsafe fn visible_utf16_approx(text: &NSTextView, total_utf16: usize) -> (usize, usize) {
    // Estimate visible UTF-16 span from geometry before layout runs; querying
    // `textLayoutFragmentForPosition` prior to styling can force unstyled or
    // re-entrant layout during undo notifications.
    let visible = text.visibleRect();
    let doc_height = text.frame().size.height;
    if visible.size.height > 0.0 && doc_height > 0.0 && total_utf16 > 0 {
        let pad = (visible.size.height * 0.5).max(200.0);
        let top_frac = ((visible.origin.y - pad) / doc_height).clamp(0.0, 1.0);
        let bot_frac = ((visible.origin.y + visible.size.height + pad) / doc_height).clamp(0.0, 1.0);
        let start = (total_utf16 as f64 * top_frac).floor() as usize;
        let end = (total_utf16 as f64 * bot_frac).ceil() as usize;
        return (start.min(total_utf16), end.max(start).min(total_utf16));
    }
    (0, total_utf16)
}

struct CheckboxState {
    text: Weak<NSTextView>,
    range: std::cell::Cell<NSRange>,
    fingerprint: std::cell::Cell<u64>,
}
fn fingerprint(source: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut state = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut state);
    state.finish()
}
define_class!(
    #[unsafe(super(NSButton,NSControl,NSView,NSResponder))]
    #[name = "StologyMarkdownTaskCheckbox"]
    #[thread_kind = MainThreadOnly]
    #[ivars = CheckboxState]
    struct TaskCheckbox;
    impl TaskCheckbox {
        // The box is drawn here: the system's has no edge until it is
        // checked, and an empty one is hard to see on the page.
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) { unsafe {
            let bounds = self.bounds();
            let side = 15.0;
            let (x, y) = ((bounds.size.width - side) / 2.0, (bounds.size.height - side) / 2.0);
            let fade = if self.isEnabled() { 1.0 } else { 0.5 };
            if self.state() == 1 {
                NSColor::controlAccentColor().colorWithAlphaComponent(fade).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSRect::new(NSPoint::new(x, y), NSSize::new(side, side)), 4.0, 4.0).fill();
                // The view may count its rows from the top or from the bottom.
                let down = |offset: f64| if self.isFlipped() { y + offset } else { y + side - offset };
                let check = NSBezierPath::bezierPath();
                check.moveToPoint(NSPoint::new(x + 3.6, down(7.8)));
                check.lineToPoint(NSPoint::new(x + 6.4, down(10.6)));
                check.lineToPoint(NSPoint::new(x + 11.4, down(4.6)));
                check.setLineWidth(1.8);
                check.setLineCapStyle(NSLineCapStyle::Round);
                check.setLineJoinStyle(NSLineJoinStyle::Round);
                NSColor::whiteColor().setStroke();
                check.stroke();
            } else {
                let edge = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSRect::new(NSPoint::new(x + 0.75, y + 0.75), NSSize::new(side - 1.5, side - 1.5)), 3.5, 3.5);
                NSColor::whiteColor().setFill();
                edge.fill();
                edge.setLineWidth(1.5);
                NSColor::colorWithSRGBRed_green_blue_alpha(0.62, 0.63, 0.68, fade).setStroke();
                edge.stroke();
            }
        }}
        #[unsafe(method(toggle:))]
        fn toggle(&self,_sender:Option<&AnyObject>) { unsafe {
            let Some(text)=self.ivars().text.load() else {return;};
            if !text.isEditable() {return;}
            let marked:bool=msg_send![&*text,hasMarkedText];
            if marked {return;}
            let ok = with_text_model(&text, |source| fingerprint_for(source) == self.ivars().fingerprint.get());
            if !ok {return;}
            let selection=text.selectedRanges();
            let replacement=NSString::from_str(if self.state()==1 {"[x]"}else{"[ ]"});
            own_insert(&text, &replacement.to_string(), self.ivars().range.get());
            text.setSelectedRanges(&selection);
        }}
    }
);

// Cell edits replace only the corresponding Markdown cell, so delimiter rows,
// alignment, adjacent inline source, and native document undo are preserved.
use objc2_foundation::NSObjectProtocol;

struct TableCellState {
    row: usize, column: usize, selected: std::cell::Cell<bool>,
    text: Weak<NSTextView>,
    range: std::cell::Cell<NSRange>,
    fingerprint: std::cell::Cell<u64>,
    original_display: RefCell<String>,
    markdown: RefCell<String>,
    editing_markdown: std::cell::Cell<bool>,
    committing: std::cell::Cell<bool>,
}
unsafe fn table_cells(text: &NSTextView) -> Vec<Retained<TableCell>> {
    let mut cells = Vec::new();
    for table in text.subviews() {
        if !table.isKindOfClass(InlineTable::class()) {
            continue;
        }
        for cell in table.subviews() {
            if cell.isKindOfClass(TableCell::class()) {
                cells.push(Retained::retain(Retained::as_ptr(&cell) as *mut TableCell).unwrap());
            }
        }
    }
    cells
}
/// Restyling must not destroy the native field editor while a cell is composing.
pub unsafe fn table_cell_is_editing(text: &NSTextView) -> bool {
    for table in text.subviews() {
        if !table.isKindOfClass(InlineTable::class()) {
            continue;
        }
        for cell in table.subviews() {
            if let Ok(cell) = cell.downcast::<TableCell>() {
                if cell.currentEditor().is_some() || cell.ivars().committing.get() {
                    return true;
                }
            }
        }
    }
    false
}
/// A commit or a viewport change can occur while Tab moves between cells.
/// The idle timer need not visit a single grid when no layout was deferred.
pub unsafe fn table_cells_need_layout(text: &NSTextView) -> bool {
    if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
        return editor.ivars().pending_table_layout.get();
    }
    text.subviews().iter().any(|view| {
        view.downcast_ref::<InlineTable>().is_some_and(|table| table.ivars().needs_layout.get())
    })
}
fn table_cell_has_source_slot(source: &str, range: &Range<usize>) -> bool {
    if !range.is_empty() {
        return true;
    }
    // A short GFM row gets synthetic cells. Only a real pair of pipes can
    // receive an empty-cell insertion without changing the table structure.
    source[..range.start]
        .trim_end_matches([' ', '\t'])
        .ends_with('|')
        && source[range.end..]
            .trim_start_matches([' ', '\t'])
            .starts_with('|')
}
fn escaped_table_cell(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "\n")
        .replace(['\r', '\n'], "<br>")
}
fn table_cell_replacement(original: &str, value: &str) -> String {
    let escaped = escaped_table_cell(value);
    // Preserve a simple full-cell inline style. More complex inline Markdown
    // remains untouched until that cell is actually changed.
    for mark in ["**", "__", "~~", "*", "_", "`"] {
        if original.len() > mark.len() * 2
            && original.starts_with(mark)
            && original.ends_with(mark)
            && spans(original).iter().any(|span| {
                span.bytes == (0..original.len())
                    && matches!(
                        span.treatment,
                        Treatment::Bold | Treatment::Italic | Treatment::Strike | Treatment::Code
                    )
            })
        {
            return format!("{mark}{escaped}{mark}");
        }
    }
    escaped
}
unsafe fn commit_table_cell(cell: &TableCell) {
    let _keep_alive = Retained::retain(cell as *const TableCell as *mut TableCell).unwrap();
    let Some(text) = cell.ivars().text.load() else {
        return;
    };
    if !text.isEditable() || cell.ivars().committing.get() {
        return;
    }
    if let Some(editor) = cell.currentEditor() {
        // Leaving a cell mid-syllable keeps what was being composed.
        let marked: bool = msg_send![&*editor, hasMarkedText];
        if marked {
            let _: () = msg_send![&*editor, unmarkText];
        }
    }
    let value = cell.stringValue().to_string();
    let editing = cell.ivars().editing_markdown.get();
    if (editing && value == *cell.ivars().markdown.borrow()) || (!editing && value == *cell.ivars().original_display.borrow()) {
        return;
    }
    let range = cell.ivars().range.get();
    let Some((begin, replacement)) = with_text_model(&text, |source| {
        if fingerprint_for(source) != cell.ivars().fingerprint.get() {
            return None;
        }
        let begin = byte_for_utf16(source, range.location);
        let end = byte_for_utf16(source, range.location + range.length);
        let replacement = if editing { grid_encode_source(&value) } else { table_cell_replacement(&source[begin..end], &value) };
        Some((begin, replacement))
    }) else { return };
    let length = replacement.encode_utf16().count();
    let delta = length as isize - range.length as isize;
    let expected_length = text.string().length().saturating_add_signed(delta);
    let siblings = table_cells(&text);
    let selection: NSRange = msg_send![&*text, selectedRange];
    cell.ivars().committing.set(true);
    own_insert(&text, &replacement, range);
    let Some(new_fingerprint) = with_text_model(&text, |source| {
        (text.string().length() == expected_length && source.get(begin..begin + replacement.len()) == Some(&replacement))
            .then(|| fingerprint_for(source))
    }) else {
        cell.ivars().committing.set(false);
        return;
    };
    for sibling in siblings {
        let mut r = sibling.ivars().range.get();
        if std::ptr::eq(&*sibling, cell) {
            r.length = length;
        } else if r.location >= range.location + range.length {
            r.location = r.location.saturating_add_signed(delta);
        }
        sibling.ivars().range.set(r);
        sibling.ivars().fingerprint.set(new_fingerprint);
    }
    // Table-margin source navigation also needs current offsets while Tab
    // keeps another cell editor alive and layout is intentionally deferred.
    for view in text.subviews() {
        if !view.isKindOfClass(InlineTable::class()) {
            continue;
        }
        let table = &*(Retained::as_ptr(&view) as *const InlineTable);
        let mut r = table.ivars().range.get();
        if r.location <= range.location && range.location + range.length <= r.location + r.length {
            r.length = r.length.saturating_add_signed(delta);
            table.ivars().needs_layout.set(true);
        } else if r.location >= range.location + range.length {
            r.location = r.location.saturating_add_signed(delta);
        }
        table.ivars().range.set(r);
    }
    // insertText uses the main editor's typing attributes. Keep the backing
    // source concealed until the next layout pass without disturbing its row
    // spacing or the active cell's field editor.
    if let Some(storage) = text.textStorage() {
        let undo: Option<Retained<AnyObject>> = msg_send![&*text, undoManager];
        if let Some(undo) = &undo {
            let _: () = msg_send![undo, disableUndoRegistration];
        }
        conceal(&storage, NSRange::new(range.location, length), false);
        if let Some(undo) = &undo {
            let _: () = msg_send![undo, enableUndoRegistration];
        }
    }
    let remap = |offset: usize| {
        if offset >= range.location + range.length {
            offset.saturating_add_signed(delta)
        } else if offset > range.location {
            range.location + length
        } else {
            offset
        }
    };
    let start = remap(selection.location);
    let end = remap(selection.location + selection.length);
    text.setSelectedRange(NSRange::new(start, end.saturating_sub(start)));
    *cell.ivars().markdown.borrow_mut() = grid_editable_source(&replacement);
    *cell.ivars().original_display.borrow_mut() = value;
    cell.ivars().committing.set(false);
}
define_class!(
    #[unsafe(super(NSTextField, NSControl, NSView, NSResponder))]
    #[name = "StologyMarkdownTableCell"]
    #[thread_kind = MainThreadOnly]
    #[ivars = TableCellState]
    struct TableCell;
    unsafe impl NSObjectProtocol for TableCell {}
    unsafe impl NSControlTextEditingDelegate for TableCell {
        #[unsafe(method(control:textView:doCommandBySelector:))]
        unsafe fn command(&self, _: &NSControl, editor: &NSTextView, command: objc2::runtime::Sel) -> bool { guarded(false, || {
            let marked:bool = msg_send![editor,hasMarkedText];
            if !marked && command == sel!(deleteBackward:) && inline_backspace(editor,grid_inline_syntax) {
                true
            } else if !marked && (command == sel!(moveLeft:) || command == sel!(moveRight:)) {
                let left = command == sel!(moveLeft:);
                if left { editor.moveLeft(None); } else { editor.moveRight(None); }
                skip_inline_marker(editor,left,grid_inline_syntax);
                true
            } else if command == sel!(insertTab:) && !marked && tab_past_last_cell(self) {
                true
            } else if command == sel!(insertNewline:) && !marked {
                editor.insertNewlineIgnoringFieldEditor(None);
                true
            } else if command == sel!(cancelOperation:) && !marked {
                // Escape puts the cell back as it was and returns to cell selection.
                cancel_grid_edit(self);
                true
            } else { false }
        })}
        #[unsafe(method(controlTextDidChange:))]
        fn grid_text_changed(&self, _: &objc2_foundation::NSNotification) { guarded((), || unsafe {
            if let Some(editor) = self.currentEditor().and_then(|e|e.downcast::<NSTextView>().ok()) {
                restyle_grid_editor(self,&editor);
            }
        })}
        #[unsafe(method(controlTextDidEndEditing:))]
        fn did_end_editing(&self, _notification: &objc2_foundation::NSNotification) { guarded((), || unsafe {
            commit_table_cell(self);
            if self.ivars().editing_markdown.replace(false) {
                if let Some((_, _, table)) = self.grid().and_then(|view| grid_spec(&view)) {
                    render_grid_cell(self,&table);
                }
            }
        })}
    }
    unsafe impl NSTextFieldDelegate for TableCell {}
    impl TableCell {
        #[unsafe(method(drawRect:))]
        fn draw_cell(&self, dirty:NSRect) {unsafe {
            if let Some(background) = self.backgroundColor() {
                background.setFill();
                NSBezierPath::bezierPathWithRect(self.bounds()).fill();
            }
            let _:() = msg_send![super(self),drawRect:dirty];
        }}
        #[unsafe(method(mouseDown:))]
        fn grid_down(&self, event: &NSEvent) { guarded((), || unsafe {
            if event.clickCount() >= 2 && self.isEditable() {
                // Editing opens with the caret at the end. Nothing is selected,
                // so the next key adds to the cell instead of replacing it.
                self.selectText(None);
                if let Some(editor) = self.currentEditor() {
                    editor.setSelectedRange(NSRange::new(editor.string().length(), 0));
                }
            } else if self.ivars().text.load().is_some_and(|t| t.isEditable()) {
                track_grid_selection(self);
            } else { let _: () = msg_send![super(self), mouseDown:event]; }
        })}
        #[unsafe(method(rightMouseDown:))]
        fn context(&self, event: &NSEvent) { guarded((), || unsafe { grid_menu(self,event); }) }
        #[unsafe(method(gridAlign:))]
        fn align_cells(&self,item:&NSMenuItem) { guarded((), || unsafe { apply_grid_alignment(self,item.tag()); }) }
        #[unsafe(method(gridPlace:))]
        fn place_table(&self,item:&NSMenuItem) { guarded((), || unsafe { apply_grid_placement(self,item.tag()); }) }
        #[unsafe(method(gridShape:))]
        fn shape_table(&self,item:&NSMenuItem) { guarded((), || unsafe { apply_grid_shape(self,item.tag()); }) }
        #[unsafe(method(commitCell:))]
        fn commit_cell(&self, _sender: Option<&AnyObject>) {
            guarded((), || unsafe { commit_table_cell(self); })
        }
    }
);

include!("table_controls.rs");
include!("table_grid.rs");
include!("block_caret.rs");
include!("block_edit.rs");
include!("side_columns.rs");
include!("block_handles.rs");
include!("block_keys.rs");
include!("link_edit.rs");
include!("typing_feel.rs");
include!("quick_tools.rs");

const TABLE_COLUMN_WIDTH: f64 = 140.0;

struct InlineTableState {
    text: Weak<NSTextView>,
    range: std::cell::Cell<NSRange>,
    base_directory: Option<PathBuf>,
    /// What this grid was built from; see `InlineTableSpec::built_from`.
    built_from: u64,
    /// A committed cell can no longer reuse this grid's old presentation.
    needs_layout: std::cell::Cell<bool>,
}
define_class!(
    #[unsafe(super = NSView)]
    #[name = "StologyInlineMarkdownTable"]
    #[thread_kind = MainThreadOnly]
    #[ivars = InlineTableState]
    struct InlineTable;
    impl InlineTable {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts(&self) -> bool { true }
        // Selected cells own the keyboard. Nothing pressed here reaches the
        // note body behind the table.
        #[unsafe(method(keyDown:))]
        fn grid_key(&self,event:&NSEvent) { guarded((), || unsafe { grid_key_down(self, event) }) }
        #[unsafe(method(copy:))]
        fn copy_cells(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { copy_grid_cells(self); }) }
        #[unsafe(method(cut:))]
        fn cut_cells(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe {
            if copy_grid_cells(self) { clear_grid_cells(self); }
        })}
        #[unsafe(method(paste:))]
        fn paste_cells(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { paste_grid_cells(self) }) }
        #[unsafe(method(delete:))]
        fn delete_cells(&self, _sender: Option<&AnyObject>) { guarded((), || unsafe { clear_grid_cells(self) }) }
        #[unsafe(method(selectAll:))]
        fn select_all_cells(&self, _sender: Option<&AnyObject>) {
            guarded((), || self.select((0, 0), (usize::MAX - 1, usize::MAX - 1)))
        }
        // Between the cells there is nothing to edit, and the click must not
        // reach the note, where it would move the caret.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: Option<&NSEvent>) {}
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
    }
);
#[derive(Debug, Clone)]
struct InlineTableSpec {
    styles: std::collections::HashMap<(usize,usize),Vec<Span>>,
    layout: serde_json::Value, marker: Option<Range<usize>>,
    alignments: Vec<pulldown_cmark::Alignment>,
    bytes: Range<usize>,
    rows: Vec<Vec<String>>,
    cell_ranges: Vec<Vec<Range<usize>>>,
    /// Left edge within the note body and the width its column allows.
    x: f64,
    limit: f64,
    /// Room below the anchor line.
    spacing: f64,
}
impl InlineTableSpec {
    fn widths(&self, handle_room: f64) -> Vec<f64> {
        let columns = self.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let available = (self.limit - handle_room).max(40.0);
        let cell_width = TABLE_COLUMN_WIDTH.min(available / columns as f64);
        let mut widths: Vec<_> = (0..columns).map(|c| self.column_width(c, cell_width)).collect();
        let scale = (available / widths.iter().sum::<f64>()).min(1.);
        for width in &mut widths { *width *= scale; }
        widths
    }

    fn fit(&mut self, x: f64, limit: f64, handle_room: f64) -> f64 {
        self.x = x;
        self.limit = limit;
        self.widths(handle_room).iter().sum::<f64>() + handle_room
    }

    fn placement(&self) -> Placement {
        if self.layout["wrap"].as_bool() != Some(true) {
            Placement::Full
        } else if self.layout["side"].as_str() == Some("right") {
            Placement::Right
        } else {
            Placement::Left
        }
    }

    /// How many of the following blocks sit beside a placed table.
    fn beside(&self) -> usize {
        self.layout["beside"].as_u64().map_or(1, |count| (count as usize).clamp(1, 9999))
    }

    /// Everything a grid's views depend on apart from where the grid sits.
    /// A grid built from the same values is the same grid.
    fn built_from(&self, source: &str, handle_room: f64, editable: bool) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut state = std::collections::hash_map::DefaultHasher::new();
        crate::theme::current().key().hash(&mut state);
        source[self.bytes.clone()].hash(&mut state);
        (self.limit.to_bits(), handle_room.to_bits(), editable).hash(&mut state);
        state.finish()
    }

    /// The space a table and its controls take below the anchor line.
    fn reserve(&self, handle_room: f64) -> f64 {
        self.height() + TABLE_TOP_PADDING + handle_room + if handle_room > 0.0 { 2.0 } else { 6.0 }
    }

    fn height(&self) -> f64 {
        (0..self.rows.len()).map(|r| self.row_height(r)).sum()
    }
    fn anchor(&self, source: &str) -> NSRange {
        let content = source[self.bytes.clone()].trim_end_matches(['\r', '\n']);
        let start = self.bytes.start + content.rfind('\n').map(|n| n + 1).unwrap_or(0);
        utf16_range(source, start..self.bytes.start + content.len())
    }

    fn separator_line(&self, source: &str) -> Option<Range<usize>> {
        table_separator(source, self.bytes.end)
    }
}

fn table_separator(source: &str, start: usize) -> Option<Range<usize>> {
    let line = source[start..].split_inclusive('\n').next()?;
    (source[..start].ends_with('\n') && line.ends_with('\n') && line.trim_matches([' ', '\t', '\r', '\n']).is_empty())
        .then_some(start..start + line.len())
}
const TABLE_TOP_PADDING: f64 = 6.0;
/// The room between the bar of a quote and the panel of a code block below it.
const QUOTE_PANEL_GAP: f64 = 8.0;
const TABLE_HANDLE_SIZE: f64 = 22.0;

const IMAGE_PADDING: f64 = 6.0;
const COLUMN_GAP: f64 = 24.0;
const MIN_COLUMN_WIDTH: f64 = 160.0;

/// An attachment hangs below a collapsed anchor line that reserves its room.
unsafe fn style_anchor(storage: &objc2_foundation::NSMutableAttributedString, range: NSRange, spacing: f64) {
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setMinimumLineHeight(0.01);
    paragraph.setMaximumLineHeight(0.01);
    paragraph.setParagraphSpacing(spacing.max(0.0));
    storage.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
}

fn table_previews(source: &str) -> Vec<InlineTableSpec> {
    if let Some(tables) = with_current_model(source, |m| m.ast().tables.clone()) {
        return tables;
    }
    remembered(source, |parsed| &mut parsed.tables, || parse_table_previews(source))
}
fn parse_table_previews(source: &str) -> Vec<InlineTableSpec> {
    let mut tables = Vec::new();
    let mut table: Option<InlineTableSpec> = None;
    let mut row = Vec::new();
    let mut row_ranges = Vec::new();
    let mut cell_range = 0..0;
    let mut cell = String::new();
    let mut open_styles = Vec::new();
    let mut runs = Vec::new();
    for (event, bytes) in parse(source).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(alignments)) => {
                table = Some(InlineTableSpec {
                    styles:Default::default(), alignments, layout: serde_json::json!({}), marker: None,
                    bytes,
                    rows: Vec::new(),
                    cell_ranges: Vec::new(),
                    x: 0.0,
                    limit: f64::MAX,
                    spacing: 0.0,
                })
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                row.clear();
                row_ranges.clear();
            }
            Event::Start(Tag::TableCell) => {
                cell.clear(); open_styles.clear(); runs.clear();
                let raw = &source[bytes.clone()];
                let leading = raw.len() - raw.trim_start_matches([' ', '\t']).len();
                let trimmed = raw.trim_matches([' ', '\t']);
                cell_range = bytes.start + leading..bytes.start + leading + trimmed.len();
            }
            Event::Start(tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough)) if table.is_some() => {
                // A single tilde is a range mark, not a strike; see `spans`.
                if matches!(tag, Tag::Strikethrough) && !source[bytes.clone()].starts_with("~~") {
                    cell.push('~');
                    continue;
                }
                let kind = match tag { Tag::Strong => Treatment::Bold, Tag::Emphasis => Treatment::Italic, _ => Treatment::Strike };
                open_styles.push((kind,cell.len()));
            }
            Event::End(tag @ (TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough)) if table.is_some() => {
                if matches!(tag, TagEnd::Strikethrough) && !source[bytes.clone()].starts_with("~~") {
                    cell.push('~');
                    continue;
                }
                let kind = match tag { TagEnd::Strong => Treatment::Bold, TagEnd::Emphasis => Treatment::Italic, _ => Treatment::Strike };
                finish_grid_run(&mut open_styles,&mut runs,kind,cell.len());
            }
            Event::InlineHtml(value) if table.is_some() => {
                if let Some((kind,closing)) = grid_html_style(&value) {
                    if closing { finish_grid_run(&mut open_styles,&mut runs,kind,cell.len()); }
                    else { open_styles.push((kind,cell.len())); }
                    continue;
                }
                if matches!(value.to_ascii_lowercase().as_str(), "<br>"|"<br/>"|"<br />") { cell.push('\n'); }
                else if let Some(t) = table.as_mut() {
                    if t.rows.is_empty() && row.is_empty() && bytes.start == cell_range.start {
                        if let Some(json) = value.strip_prefix("<!--stology-grid ").and_then(|s| s.strip_suffix("-->")) {
                            if let Ok(v @ serde_json::Value::Object(_)) = serde_json::from_str(json) {
                                t.layout = v; cell_range.start = bytes.end; t.marker = Some(bytes);
                            }
                        }
                    }
                }
            }
            Event::Text(value) if table.is_some() => cell.push_str(&value),
            Event::Code(value) if table.is_some() => {
                let start = cell.len(); cell.push_str(&value);
                runs.push(Span{bytes:start..cell.len(), treatment:Treatment::Code});
            }
            Event::SoftBreak | Event::HardBreak if table.is_some() => cell.push(' '),
            Event::End(TagEnd::TableCell) => {
                if let Some(t) = &mut table {
                    if !runs.is_empty() { t.styles.insert((t.rows.len(),row.len()), std::mem::take(&mut runs)); }
                }
                row.push(cell.clone());
                row_ranges.push(cell_range.clone());
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                if let Some(t) = &mut table {
                    t.rows.push(row.clone());
                    t.cell_ranges.push(row_ranges.clone());
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(t) = table.take() {
                    if t.rows.len() <= 100 && t.rows.iter().all(|r| r.len() <= 16) {
                        tables.push(t);
                    }
                }
            }
            _ => {}
        }
    }
    tables
}

struct ImageLayout {
    ordinal: usize,
    spacing: f64,
    file: std::rc::Rc<image_edit::ImageFile>,
}

struct InlineImageSpec {
    ordinal: usize,
    link: image_edit::markdown::ImageLink,
    range: NSRange,
    file: std::rc::Rc<image_edit::ImageFile>,
    size: NSSize,
    /// Left edge within the note body, the widest its column allows, and the
    /// room below the anchor line.
    x: f64,
    limit: f64,
    spacing: f64,
    /// The blank line after a standalone image, hidden like a table's.
    separator: Option<Range<usize>>,
}
impl InlineImageSpec {
    fn fit(&mut self, x: f64, limit: f64) -> f64 {
        let natural = self.file.natural;
        let width = self.link.width.unwrap_or(natural.width.min(320.0)).min(limit.max(32.0));
        self.size = NSSize::new(width, natural.height * width / natural.width);
        self.x = x;
        self.limit = limit;
        width
    }
}
unsafe fn set_image_label(view: &InlineImage, image: &NSImage, is_diagram: bool) {
    let label = if is_diagram {
        let name = image.accessibilityDescription().map(|s| s.to_string()).unwrap_or_default();
        format!("다이어그램 {name} · 모서리와 가장자리로 크기 조절 · 우클릭으로 편집 또는 삭제")
    } else {
        "노트 이미지 · 모서리와 가장자리로 크기 조절 · 우클릭으로 삭제".to_owned()
    };
    view.setAccessibilityLabel(Some(&NSString::from_str(&label)));
}

unsafe fn inline_images_from_links(
    offsets: &OffsetMap,
    links: &[image_edit::markdown::ImageLink],
    base: Option<&Path>,
    max_width: f64,
    previous: &[ImageLayout],
) -> Vec<InlineImageSpec> {
    let mut images = Vec::new();
    let mut by_path = None;
    for (ordinal, link) in links.iter().enumerate() {
        let dest_url = &link.destination;
        let bytes = link.bytes.clone();
        if dest_url.contains("://") || dest_url.starts_with("data:") {
            continue;
        }
        let target = Path::new(dest_url);
        let path = if target.is_absolute() {
            target.to_path_buf()
        } else if let Some(base) = base {
            base.join(target)
        } else {
            continue;
        };
        // Typing normally leaves images in order. Build an index only when
        // inserting or moving a picture shifts unrelated images.
        let known = previous.get(previous.partition_point(|i| i.ordinal < ordinal))
            .filter(|i| i.ordinal == ordinal && i.file.path == path)
            .map(|i| &i.file)
            .or_else(|| {
                if previous.is_empty() { return None; }
                by_path.get_or_insert_with(|| previous.iter()
                    .map(|i| (i.file.path.as_path(), &i.file))
                    .collect::<std::collections::HashMap<_, _>>())
                    .get(path.as_path()).copied()
            });
        let Some(file) = image_edit::ImageFile::measure(path, known) else { continue };
        let mut spec = InlineImageSpec {
            ordinal,
            link: link.clone(),
            range: offsets.utf16_range(bytes),
            size: file.natural,
            file,
            x: 0.0,
            limit: max_width,
            spacing: 0.0,
            separator: None,
        };
        spec.fit(0.0, max_width);
        spec.spacing = spec.size.height + IMAGE_PADDING * 2.0;
        images.push(spec);
    }
    images
}

/// Jump to a UTF-8 source quote without splitting surrogate pairs.
pub unsafe fn locate(text: &NSTextView, quote: &str) {
    if quote.is_empty() {
        return;
    }
    let range = with_text_model(text, |source| {
        source.find(quote).map(|start| utf16_range(source, start..start + quote.len()))
    });
    if let Some(range) = range {
        text.setSelectedRange(range);
        text.scrollRangeToVisible(range);
    }
}

/// Navigate only within the recorded paragraph, so repeated quotes do not
/// accidentally select an unrelated occurrence. Uses extraction's CRLF and
/// blank-paragraph numbering, including gaps for empty paragraphs.
pub unsafe fn locate_paragraph(text: &NSTextView, quote: &str, index: usize) -> bool {
    if quote.is_empty() || index == 0 {
        return false;
    }
    let range = with_text_model(text, |source| {
        paragraph_quote_range(source, quote, index).map(|bytes| utf16_range(source, bytes))
    });
    let Some(range) = range else {
        return false;
    };
    text.setSelectedRange(range);
    text.scrollRangeToVisible(range);
    true
}
fn paragraph_quote_range(source: &str, quote: &str, index: usize) -> Option<Range<usize>> {
    if index == 0 || quote.is_empty() {
        return None;
    }
    let mut normalized = String::new();
    let mut offsets = Vec::with_capacity(source.len() + 1);
    for (offset, c) in source.char_indices() {
        if c == '\r' && source.as_bytes().get(offset + 1) == Some(&b'\n') {
            continue;
        }
        normalized.push(c);
        for byte in 0..c.len_utf8() {
            offsets.push(offset + byte);
        }
    }
    offsets.push(source.len());
    let mut begin = 0;
    for (i, paragraph) in normalized.split("\n\n").enumerate() {
        if i + 1 == index {
            let start = begin + paragraph.find(quote)?;
            return Some(offsets[start]..offsets[start + quote.len() - 1] + 1);
        }
        begin += paragraph.len() + 2;
    }
    None
}

/// In-window original viewer. PDF page numbers are one-based. Quick Look's
/// public view API does not provide PPTX slide navigation; callers show the
/// evidence slide number as a label instead of claiming a direct jump.
pub unsafe fn preview(
    path: &str,
    frame: NSRect,
    page: Option<usize>,
) -> Result<Retained<NSView>, String> {
    let mtm = MainThreadMarker::new().ok_or("미리보기는 메인 스레드에서 열어야 합니다.")?;
    let file = Path::new(path);
    if !file.is_file() {
        return Err("원본 파일을 찾을 수 없습니다.".into());
    }
    let ext = file
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let view: Retained<NSView> = match ext.as_str() {
        "pdf" => {
            let allocated: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
            let document: Option<Retained<AnyObject>> = msg_send![allocated, initWithURL: &*url];
            let document = document.ok_or("PDF가 손상되었거나 읽을 수 없습니다.")?;
            let locked: bool = msg_send![&*document, isLocked];
            if locked {
                return Err("암호로 잠긴 PDF입니다. 암호를 해제한 파일을 가져와 주세요.".into());
            }
            let count: usize = msg_send![&*document, pageCount];
            if count == 0 {
                return Err("표시할 페이지가 없는 PDF입니다.".into());
            }
            let allocated: Allocated<NSView> = msg_send![class!(PDFView), alloc];
            let view: Retained<NSView> = msg_send![allocated, initWithFrame: frame];
            let _: () = msg_send![&*view, setDocument: &*document];
            let _: () = msg_send![&*view, setAutoScales: true];
            crate::scrollbar::style_descendants(&view);
            if let Some(number) = page.filter(|n| *n > 0 && *n <= count) {
                let target: Option<Retained<AnyObject>> =
                    msg_send![&*document, pageAtIndex: number - 1];
                if let Some(target) = target {
                    let _: () = msg_send![&*view, goToPage: &*target];
                }
            }
            view
        }
        "png" | "jpg" | "jpeg" | "heic" | "heif" => {
            let image =
                NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(path))
                    .ok_or("이미지가 손상되었거나 macOS가 지원하지 않는 형식입니다.")?;
            let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), frame);
            view.setImage(Some(&image));
            view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
            Retained::into_super(Retained::into_super(view))
        }
        "pptx" | "ppt" => {
            let allocated: Allocated<NSView> = msg_send![class!(QLPreviewView), alloc];
            let view: Retained<NSView> = msg_send![allocated, initWithFrame: frame, style: 0isize];
            let _: () = msg_send![&*view, setAutostarts: true];
            let _: () = msg_send![&*view, setPreviewItem: &*url];
            view
        }
        _ => {
            return Err(format!(
                "이 파일 형식의 원본 미리보기는 지원하지 않습니다: {ext}"
            ))
        }
    };
    view.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    Ok(view)
}

/// Open the managed working PDF with editable standard annotations. Evidence
/// callers continue using `preview`, which never installs annotation controls.
pub unsafe fn editable_pdf(
    path: &str,
    frame: NSRect,
    document_id: &str,
) -> Result<Retained<NSView>, String> {
    let pdf = preview(path, NSRect::new(NSPoint::new(0.0, 0.0), frame.size), None)?;
    let document: Option<Retained<AnyObject>> = msg_send![&*pdf, document];
    let document = document.ok_or("PDF 문서를 열 수 없습니다")?;
    let allows: bool = msg_send![&*document, allowsCommenting];
    if !allows {
        return Err(
            "이 PDF는 주석 작성을 허용하지 않습니다. 권한이 있는 PDF를 사용해 주세요.".into(),
        );
    }
    // PDF signatures become invalid after any rewrite, and interactive forms
    // may carry calculation/signing behavior. Warn before first editing entry.
    let count: usize = msg_send![&*document, pageCount];
    let mut has_form = false;
    for index in 0..count {
        let page: Option<Retained<AnyObject>> = msg_send![&*document, pageAtIndex:index];
        if let Some(page) = page {
            let annotations: Retained<objc2_foundation::NSArray<AnyObject>> =
                msg_send![&*page, annotations];
            for annotation in annotations.iter() {
                let kind: Option<Retained<NSString>> = msg_send![&*annotation, type];
                if kind.is_some_and(|k| k.to_string() == "Widget") {
                    has_form = true;
                    break;
                }
            }
        }
        if has_form {
            break;
        }
    }
    if has_form {
        let alert = NSAlert::new(MainThreadMarker::new().unwrap());
        alert.setMessageText(&NSString::from_str("서명·양식이 포함된 PDF입니다"));
        alert.setInformativeText(&NSString::from_str("필기를 저장하면 디지털 서명이 무효화되거나 양식 동작이 달라질 수 있습니다. 같은 PDF를 갱신하며 깨끗한 원본 사본은 자동 보관하지 않습니다."));
        alert.addButtonWithTitle(&NSString::from_str("읽기만 하기"));
        alert.addButtonWithTitle(&NSString::from_str("필기 시작"));
        if alert.runModal() != 1001 {
            return Err("서명·양식 PDF를 읽기 전용으로 열었습니다.".into());
        }
    }
    let callback = crate::pdf_session::connect(document_id, document)?;
    let view = crate::pdf_annotations::create(&pdf, frame, callback);
    crate::pdf_session::attach(document_id, &view);
    Ok(view)
}

/// Release Quick Look renderer resources before removing a source preview.
pub unsafe fn close_preview(view: &NSView) {
    crate::pdf_session::detach(view);
    let is_quicklook: bool = msg_send![view, isKindOfClass: class!(QLPreviewView)];
    if is_quicklook {
        let _: () = msg_send![view, close];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_code_block_from_a_chat_answer_pastes_into_a_note_as_a_block() {
        let block = fenced_code("rust", "fn a() {}\n");
        assert_eq!(block, "```rust\nfn a() {}\n```\n");
        assert!(blocks_match_text(&block, "fn a() {}\n") && blocks_match_text(&block, "fn a() {}"));
        assert_eq!(fenced_code("", "x"), "```\nx\n```\n");
        let ticks = fenced_code("md", "```\ninner\n```\n");
        assert!(ticks.starts_with("````md\n") && ticks.ends_with("\n````\n"), "{ticks}");
        assert!(blocks_match_text(&ticks, "```\ninner\n```\n"));
        // 다른 앱이 남긴 글과 오래된 표시는 여전히 블록으로 붙지 않는다.
        assert!(!blocks_match_text(&block, "other"));
        assert!(!blocks_match_text("# 제목\n", "제목"));
        assert!(blocks_match_text("# 제목\n", "# 제목\n"));
    }
    #[test]
    fn table_cell_ranges_preserve_unedited_markdown() {
        let source = "| **열** | 값 |\r\n|:---|---:|\r\n| 한글 \\| 값 | 😀 |\r\n";
        let tables = table_previews(source);
        let table = &tables[0];
        assert_eq!(table.rows, vec![vec!["열", "값"], vec!["한글 | 값", "😀"]]);
        assert_eq!(&source[table.cell_ranges[0][0].clone()], "**열**");
        assert_eq!(&source[table.cell_ranges[1][0].clone()], "한글 \\| 값");
        let mut edited = source.to_string();
        edited.replace_range(
            table.cell_ranges[1][1].clone(),
            &escaped_table_cell("새 값 | 2"),
        );
        assert_eq!(
            edited,
            "| **열** | 값 |\r\n|:---|---:|\r\n| 한글 \\| 값 | 새 값 \\| 2 |\r\n"
        );
        assert_eq!(table_cell_replacement("**열**", "제목"), "**제목**");
        assert_eq!(table_cell_replacement("값", "a\nb"), "a<br>b");
    }
    #[test]
    fn table_empty_cells_have_source_slots() {
        let source = "| A | B |\n|---|---|\n|   | 값 |\n";
        let table = table_previews(source).remove(0);
        let range = table.cell_ranges[1][0].clone();
        assert_eq!(&source[range.clone()], "");
        assert!(range.start >= source.find("|   |").unwrap());
        let mut edited = source.to_string();
        edited.replace_range(range, "새 값");
        assert_eq!(table_previews(&edited)[0].rows[1][0], "새 값");
    }
    #[test]
    fn trailing_blank_lines_start_after_last_content_line() {
        assert_eq!(trailing_blank_start("본문\n\n---\n\n\n"), "본문\n\n---\n".len());
        assert_eq!(trailing_blank_start("본문\r\n  \r\n"), "본문\r\n".len());
        assert_eq!(trailing_blank_start("본문"), "본문".len());
        assert_eq!(trailing_blank_start("\n\n"), 0);
    }
    #[test]
    fn whole_selection_keeps_formatting_hidden() {
        let source = "# 제목\n\n**굵게** 문단\n\n- 항목";
        let hidden = hidden_syntax(source);
        assert!(hidden.iter().any(|r| &source[r.clone()] == "# "));
        assert!(hidden.iter().any(|r| &source[r.clone()] == "**"));
    }
    /// S-1 to S-8. What a format shortcut makes of the selection: the result
    /// and the text that stays selected.
    #[test]
    fn format_shortcuts_follow_the_selection() {
        let apply = |source: &str, selected: &[&str], kind: Treatment| -> (String, String) {
            let ranges: Vec<Range<usize>> = selected.iter().map(|part| {
                let start = source.find(part).unwrap_or_else(|| panic!("{part:?} in {source:?}"));
                start..start + part.len()
            }).collect();
            let (range, replacement, kept) = format_edit(source, &ranges, &kind).unwrap_or_else(|reason| panic!("{source:?}: {reason}"));
            let mut result = source.to_string();
            result.replace_range(range, &replacement);
            let kept = kept.into_iter().map(|range| result[range].to_string()).collect::<Vec<_>>().join("|");
            (result, kept)
        };
        let bold = |source: &str, selected: &str| apply(source, &[selected], Treatment::Bold);
        let pair = |result: &str, kept: &str| (result.to_string(), kept.to_string());
        // S-2. Spaces at the ends of the selection stay outside the marks.
        assert_eq!(bold("가 나다 라", " 나다 "), pair("가 **나다** 라", "나다"));
        // S-3. Where `**` cannot hug the text, tags are written; the same
        // shortcut takes them off again.
        assert_eq!(bold("중요(필수)는 꼭", "중요(필수)"), pair("<b>중요(필수)</b>는 꼭", "중요(필수)"));
        assert_eq!(bold("\"인용\"이라고 했다", "\"인용\"").0, "<b>\"인용\"</b>이라고 했다");
        assert_eq!(bold("정답.입니다", "정답.").0, "<b>정답.</b>입니다");
        assert_eq!(bold("<b>중요(필수)</b>는 꼭", "중요(필수)").0, "중요(필수)는 꼭");
        assert_eq!(apply("중요(필수)는", &["중요(필수)"], Treatment::Italic).0, "<i>중요(필수)</i>는");
        assert_eq!(apply("중요(필수)는", &["중요(필수)"], Treatment::Strike).0, "<s>중요(필수)</s>는");
        // S-4, S-5. A line selected with its line break, and several lines:
        // each line by itself, behind what marks its block.
        assert_eq!(bold("첫 줄\n둘째 줄\n", "첫 줄\n"), pair("**첫 줄**\n둘째 줄\n", "첫 줄"));
        assert_eq!(bold("- 하나\n\n## 둘\n> 셋\n1. 넷", "- 하나\n\n## 둘\n> 셋\n1. 넷").0, "- **하나**\n\n## **둘**\n> **셋**\n1. **넷**");
        assert_eq!(bold("**하나**\n**둘**", "**하나**\n**둘**").0, "하나\n둘");
        assert_eq!(bold("**하나**\n둘", "**하나**\n둘").0, "**하나**\n**둘**");
        // S-6. Inline code is formatted whole, alone or inside the selection.
        assert_eq!(bold("앞 `코드` 뒤", "앞 `코드` 뒤").0, "**앞 `코드` 뒤**");
        assert_eq!(bold("앞 `코드` 뒤", "코").0, "앞 **`코드`** 뒤");
        // S-8. Part of a formatted stretch loses the format, and only it.
        assert_eq!(apply("<u>가나다</u>", &["나"], Treatment::Underline), pair("<u>가</u>나<u>다</u>", "나"));
        assert_eq!(bold("**굵은 글자 일부**", "글자"), pair("**굵은** 글자 **일부**", "글자"));
        assert_eq!(bold("**중요(필수)는**", "는"), pair("<b>중요(필수)</b>는", "는"));
        assert_eq!(bold("**앞(필수)**", "앞"), pair("앞<b>(필수)</b>", "앞"));
        assert_eq!(bold("**가나다**", "나"), pair("**가**나**다**", "나"));
        assert_eq!(apply("*근거(1)도*", &["도"], Treatment::Italic), pair("<i>근거(1)</i>도", "도"));
        assert_eq!(apply("~~답(1)을~~", &["을"], Treatment::Strike), pair("<s>답(1)</s>을", "을"));
        assert_eq!(bold("**굵게**", "굵게"), pair("굵게", "굵게"));
        assert_eq!(bold("**굵게**", "**굵게**").0, "굵게");
        // S-1. Italic over bold is added to it and comes off alone.
        assert_eq!(apply("**굵게**", &["굵게"], Treatment::Italic), pair("***굵게***", "굵게"));
        assert_eq!(apply("***굵게***", &["굵게"], Treatment::Italic).0, "**굵게**");
        // Formats nest and never cross.
        assert_eq!(bold("*기울임* 뒤", "울임* 뒤").0, "***기울임* 뒤**");
        assert_eq!(bold("[글자](https://a.b) 뒤", "글").0, "[**글**자](https://a.b) 뒤");
        assert_eq!(bold("가 **나** 다", "가 **나** 다").0, "**가 나 다**");
        assert_eq!(apply("값 x 입니다", &["x"], Treatment::Code).0, "값 `x` 입니다");
        // Every selected range, as after ⌘A around a picture.
        assert_eq!(apply("가 ![그림](a.png) 나", &["가 ", " 나"], Treatment::Bold), pair("**가** ![그림](a.png) **나**", "가|나"));
        // Code blocks and tables are left alone, and say so.
        let code = "```\ncode\n```\n";
        assert!(format_edit(code, &[4..8], &Treatment::Bold).is_err());
        assert!(format_edit("글\n\n", &[3..5], &Treatment::Bold).is_err());
    }
    #[test]
    fn formatting_many_lines_keeps_nested_marks_and_skips_code() {
        let marked = "- [x] **공부 📝**\r\n".repeat(256);
        let plain = "- [x] 공부 📝\r\n".repeat(256);
        let code = "\r\n~~~md\r\n**그대로**\r\n~~~\r\n\r\n";
        let mut note = format!("{marked}{code}{marked}");
        let (range, replacement, kept) = format_edit(&note, &[0..note.len()], &Treatment::Bold).unwrap();
        note.replace_range(range, &replacement);
        assert_eq!(note, format!("{plain}{code}{plain}"));
        assert!(note[kept[0].clone()].starts_with("공부 📝"));
        assert!(note[kept[0].clone()].ends_with("공부 📝"));
        let (range, replacement, _) = format_edit(&note, &[0..note.len()], &Treatment::Bold).unwrap();
        note.replace_range(range, &replacement);
        assert_eq!(note, format!("{marked}{code}{marked}"));

        let mut note = "<u>**하나** 둘</u>\n".repeat(24);
        let start = note.rfind("둘").unwrap();
        let (range, replacement, _) = format_edit(&note, &[start..start + "둘".len()], &Treatment::Underline).unwrap();
        note.replace_range(range, &replacement);
        assert!(note.ends_with("<u>**하나**</u> 둘\n"));
    }

    #[test]
    fn syntax_stays_concealed_while_heading_is_edited() {
        let source = "# 제목\n\n**굵게**\n\n- [x] 완료";
        let hidden = hidden_syntax(source);
        assert!(hidden.iter().any(|r| &source[r.clone()] == "# "));
        assert!(hidden.iter().any(|r| source[r.clone()].contains("[x]")));
        for range in hidden {
            assert!(source.is_char_boundary(range.start) && source.is_char_boundary(range.end));
        }
    }
    #[test]
    fn heading_requires_space_and_never_restyles_code() {
        for raw in ["#", "##", "##제목", "####### 제목"] {
            assert!(!spans(raw)
                .iter()
                .any(|s| matches!(s.treatment, Treatment::Heading(_))));
        }
        for level in 1..=6 {
            let raw = format!("{} ", "#".repeat(level));
            assert!(spans(&raw)
                .iter()
                .any(|s| s.treatment == Treatment::Heading(level as u8)));
            assert_eq!(
                hidden_syntax(&raw),
                vec![0..raw.len()]
            );
        }
        assert!(!spans("```md\n# literal\n```")
            .iter()
            .any(|s| matches!(s.treatment, Treatment::Heading(_))));
    }
    #[test]
    fn underline_markers_never_restyle_the_previous_paragraph() {
        for ending in ["\n", "\r\n"] {
            for marker in ["-", "--", "---", "=", "==="] {
                let source = format!("한글 😀 본문{ending}{marker}");
                assert!(!spans(&source).iter().any(|span| matches!(span.treatment, Treatment::Heading(_))));
                assert!(hidden_syntax(&source).is_empty());
            }
        }
        assert!(spans("## 명시적 제목").iter().any(|span| span.treatment == Treatment::Heading(2)));
        assert!(spans("본문\n\n---").iter().any(|span| span.treatment == Treatment::Rule));
        // A rule does not depend on the block above it.
        for (source, rule) in [("본문\n---\n뒤", "---\n"), ("본문\r\n---", "---"), ("![a](a.png)\n---\n", "---\n"), ("- 항목\n  ---\n", "  ---\n")] {
            let found: Vec<_> = spans(source).into_iter().filter(|span| span.treatment == Treatment::Rule).collect();
            assert_eq!(found.len(), 1, "{source:?}");
            assert_eq!(&source[found[0].bytes.clone()], rule);
        }
        assert!(note_structure("본문\n---\n뒤").iter().map(|b| b.kind)
            .eq([note_blocks::Kind::Text, note_blocks::Kind::Rule, note_blocks::Kind::Text]));
    }

    #[test]
    fn code_panel_respects_indentation_and_real_closing_fence() {
        let source = "  ```java\n  int value = 1;\n  ```\n";
        let block = code_blocks(source).remove(0);
        assert_eq!(block.language, "java");
        assert_eq!(source[block.close.clone()].trim(), "```");
        for source in ["> ~~~rust\n> 글\n> ~~~\n\n문단", "> ~~~\r\n> ~~~\r\n", "- ~~~\n    글\n  ~~~"] {
            let block = code_blocks(source).remove(0);
            assert!(source[block.close.clone()].trim_end().ends_with("~~~"));
            let parsed = ParsedAst::parse(source);
            assert_eq!(block.close, parsed.codes[0].close);
        }
        let inside = "~~~markdown\n> ~~~";
        assert!(code_blocks(inside)[0].close.is_empty(), "a quoted marker is code in a top-level fence");
        for tail in ["~", "~~", "~~~", "``"] {
            let source = format!("```rust\nlet x = 1;\n{tail}");
            let block = code_blocks(&source).remove(0);
            assert!(block.close.is_empty());
            assert!(hidden_syntax(&source).is_empty());
        }
    }
    #[test]
    fn code_copy_strips_only_quoted_containers() {
        // The same button is reused for different visible panels.
        let mut copied = String::new();
        for (source, expected) in [
            ("> ~~~rust\n> old\n> ~~~\n\n뒤", "old"),
            ("> > ~~~\r\n>>   글 😀  \r\n> >\r\n> >> x\r\n> > ~~~", "  글 😀  \r\n\r\n> x"),
            ("> - ~~~\n>   x\n>     y\n>   ~~~", "x\n  y"),
            ("- 글\n  > ~~~\n  >    글\n  > ~~~", "   글"),
            ("> ~~~\n> old\n뒤", "old"),
            ("> ~~~\n>> literal\n> tail", "> literal\ntail"),
            ("> ~~~\n> x\n>\n> ~~~", "x\n"),
            ("> ~~~\r\n>\r\n> ~~~", ""),
            ("  ~~~\n  > literal\n   line  \n  ~~~", "  > literal\n   line  "),
            ("- ~~~\n  > literal\n   line  \n  ~~~", "  > literal\n   line  "),
            ("~~~\r\n> literal\r\n\t  \r\n~~~", "> literal\r\n\t  "),
            ("~~~\n\n~~~", ""),
        ] {
            let ast = ParsedAst::parse(source);
            let block = &ast.codes[0];
            let body = trim_code_newline(&source[block.open.end..block.close.start]);
            block.update_copy_text(source, &ast, body, &mut copied);
            assert_eq!(copied, expected, "{source:?}");
        }
    }

    #[test]
    fn quoted_code_selection_preserves_the_next_paragraph_and_blank_crlf() {
        let source = "> ~~~\r\n>\r\n> old\r\n뒤";
        let model = DocumentModel::new_ephemeral(source);
        let start = source.find(">\r\n").unwrap() + 1;
        let end = source.find("old").unwrap() + 3;
        let expected = model.offsets.utf16_range(start..end);
        assert_eq!(code_selection(&model, NSRange::new(start - 1, 0)), Some(expected));
        assert_eq!(code_selection(&model, NSRange::new(end + 2, 0)), None);
    }

    #[test]
    fn quote_prefix_visibility_matches_visual_block_commit() {
        for source in [">", ">>", ">text", "a >", "\\>", "> >", "> >>", "한글 😀\n>"] {
            assert!(hidden_syntax(source).is_empty(), "{source}");
            for block in block_lines(source) {
                let prefix = &source[block.prefix];
                assert!(prefix.ends_with(' '), "uncommitted prefix: {source}");
            }
        }
        for source in ["> ", "> 한글 😀", "> > nested", "  > quote", "> quote\r\n> next"] {
            assert!(hidden_syntax(source).is_empty(), "duplicate concealment: {source}");
            let blocks = block_lines(source);
            assert!(!blocks.is_empty(), "missing quote: {source}");
            assert!(blocks.iter().all(|block| block.quote_depth > 0));
        }
        assert_eq!(block_lines("> >")[0].prefix, 0..2);
        assert_eq!(block_lines("> > nested")[0].prefix, 0..4);
        assert!(block_lines("```\n> code\n```").is_empty());
    }
    /// The bar of a quote that ends the note stops above the empty line
    /// below it, where a quote among other lines ends. The first three are
    /// what TextKit lays out for `> 인용` followed by a line, by a line break
    /// at the end of the note, and by nothing.
    #[test]
    fn quote_bar_stops_above_the_empty_line_that_ends_the_note() {
        let among_lines = height_above_end_row(28.0, 1, Some((5, 0.0)));
        assert_eq!(among_lines, 28.0);
        assert_eq!(height_above_end_row(52.0, 2, Some((0, 34.0))), among_lines);
        assert_eq!(height_above_end_row(18.0, 1, Some((4, 0.0))), 18.0);
        // An empty note is one empty row, and that row is its paragraph.
        assert_eq!(height_above_end_row(18.0, 1, Some((0, 0.0))), 18.0);
        // A quote of two rows keeps both: 52pt of quote, then the empty line.
        assert_eq!(height_above_end_row(76.0, 3, Some((0, 58.0))), 52.0);
    }
    /// A list, a heading, a code fence and a rule right under a quote line,
    /// with no blank line between, begin a block of their own: the quote
    /// ends above them, for the parser and for the note alike.
    #[test]
    fn blocks_right_under_a_quote_begin_on_their_own() {
        for (source, treatment) in [
            ("> q\n- item", Treatment::List),
            ("> q\n1. item", Treatment::List),
            ("> q\n- [ ] 할 일", Treatment::List),
            ("> q\n# 제목", Treatment::Heading(1)),
            ("> q\n```\ncode\n```", Treatment::CodeBlock),
            ("> q\n---", Treatment::Rule),
        ] {
            let found = spans(source);
            assert!(found.iter().any(|span| span.treatment == Treatment::Quote && span.bytes == (0..4)), "the quote runs on in {source:?}");
            assert!(found.iter().any(|span| span.treatment == treatment && span.bytes == (4..source.len())), "no {treatment:?} in {source:?}");
            let quoted: Vec<_> = block_lines(source).into_iter().filter(|block| block.quote_depth > 0).map(|block| block.bytes).collect();
            assert_eq!(quoted, [0..4], "{source:?}");
        }
        let items = block_lines("> q\n- item");
        assert!(items[1].is_list && items[1].bytes == (4..10));
        assert_eq!(block_lines("> q\n1. item")[1].ordinal, Some(1));
        assert_eq!(hidden_syntax("> q\n- [ ] 할 일"), [4..10]);
        assert_eq!(hidden_syntax("> q\n# 제목"), [4..6]);
        let code = code_blocks("> q\n```\ncode\n```").remove(0);
        assert_eq!((code.open, code.close), (4..8, 13..16));
    }
    /// Text right under a quote line is more of the quote to the parser, as
    /// CommonMark has it. The note goes by the line: only a line with `> `
    /// has the bar, the indent and the colour of a quote, and the marks in
    /// the line under it are found as in any line of text.
    #[test]
    fn text_right_under_a_quote_is_a_line_of_text_in_the_note() {
        for source in ["> q\n다음", "> q\n다음\n", "> q\n**굵게** 다음", "> q\n![그림](a.png)"] {
            assert!(
                spans(source).iter().any(|span| span.treatment == Treatment::Quote && span.bytes == (0..source.len())),
                "the parser ends the quote in {source:?}"
            );
            let lines: Vec<_> = block_lines(source).into_iter().map(|block| (block.bytes, block.quote_depth)).collect();
            assert_eq!(lines, [(0..4, 1)], "{source:?}");
        }
        assert_eq!(hidden_syntax("> q\n**굵게** 다음"), [4..6, 12..14]);
        let picture = spans("> q\n![그림](a.png)").into_iter().find(|span| span.treatment == Treatment::Image).unwrap();
        assert!(standalone("> q\n![그림](a.png)", &picture.bytes));
        // With a blank line between, the quote ends for the parser too.
        assert!(spans("> q\n\n다음").iter().any(|span| span.treatment == Treatment::Quote && span.bytes == (0..4)));
    }
    /// A table needs a blank line above it under a quote or a list item:
    /// right under one, the parser reads its rows as more of that text and
    /// the note draws no table. Under a line of plain text it needs none.
    #[test]
    fn a_table_right_under_a_quote_or_an_item_is_text() {
        let table = "| a | b |\n|---|---|\n| 1 | 2 |";
        for above in ["> q", "- q", "1. q"] {
            let apart = format!("{above}\n\n{table}");
            assert_eq!(table_previews(&apart)[0].rows, [["a", "b"], ["1", "2"]], "{apart:?}");
            let under = format!("{above}\n{table}");
            assert!(table_previews(&under).is_empty(), "{under:?}");
            assert!(spans(&under).iter().all(|span| span.treatment != Treatment::Table), "{under:?}");
        }
        assert_eq!(table_previews(&format!("q\n{table}"))[0].rows.len(), 2);
    }
    /// The blank line under a quote is hidden where a line follows it, and
    /// is one unit with the quote's line break for the caret and for blocks.
    #[test]
    fn the_blank_line_under_a_quote_is_hidden_and_goes_with_the_quote() {
        use hidden_atoms::{Atom, Kind, Motion};
        for (source, gaps) in [
            ("> q\n\n다음", vec![4..5]),
            ("> q\n\n\n", vec![4..5]),
            ("> q\n  \n다음", vec![4..7]),
            ("> q\r\n\r\n다음", vec![5..7]),
            ("> a\n> b\n\n다음", vec![8..9]),
            ("> a\n\n> b\n\n끝", vec![4..5, 9..10]),
            ("> - 항목\n\n다음", vec![11..12]),
            // One that ends the note is the row to write on.
            ("> q\n\n", vec![]),
            ("> q\n", vec![]),
            // Text put right under a quote is left as it was written.
            ("> q\n다음\n\n끝", vec![]),
            ("```\n> code\n```\n\n다음", vec![]),
        ] {
            assert_eq!(markdown_shortcuts::quote_gaps(source, &block_lines(source)), gaps, "{source:?}");
        }
        let gap = |source: &str| atoms_of(source).atoms().iter().find(|atom| atom.kind == Kind::Gap).cloned();
        assert_eq!(gap("> q\n\n다음"), Some(Atom { bytes: 3..5, kind: Kind::Gap }));
        assert_eq!(gap("> q\r\n\r\n다음"), Some(Atom { bytes: 3..7, kind: Kind::Gap }));
        assert_eq!(gap("> **q**\n\n다음").map(|atom| atom.bytes), Some(7..9));
        assert_eq!(gap("> q\n\n"), None);
        // Where the quote ends the note the empty line under it is the row
        // to write on. The caret does not go below it, and what is written
        // there, or below it, gets the blank line that ends the quote.
        let tail = |source: &str| atoms_of(source).atoms().iter().find(|atom| matches!(atom.kind, Kind::Tail { .. })).cloned();
        assert_eq!(tail("> q\n\n"), Some(Atom { bytes: 3..5, kind: Kind::Tail { row: 4 } }));
        assert_eq!(tail("> q\n"), Some(Atom { bytes: 3..4, kind: Kind::Tail { row: 4 } }));
        assert_eq!(tail("> q\r\n\r\n"), Some(Atom { bytes: 3..7, kind: Kind::Tail { row: 5 } }));
        for source in ["> q", "> q\n\n\n", "> q\n\n다음", "> q\n다음\n", "- q\n\n"] {
            assert_eq!(tail(source), None, "{source:?}");
        }
        let (source, s) = ("> q\n\n", atoms_of("> q\n\n"));
        assert!(s.rests(3) && s.rests(4) && !s.rests(5));
        assert_eq!(s.rest(source, 4, 5, Motion::Line, &by_char(source)), 4);
        assert_eq!(s.rest(source, 5, 5, Motion::Point, &by_char(source)), 4);
        assert!(atoms_of("> q\n").rests(4));
        assert_eq!(gated("> q\n\n", 4..4, "글", None), "> q\n\n글\n");
        assert_eq!(gated("> q\n\n", 5..5, "글", None), "> q\n\n\n글");
        assert_eq!(gated("> q\n", 4..4, "글", None), "> q\n\n글");
        assert_eq!(gated("> q\r\n", 5..5, "글", None), "> q\r\n\r\n글");
        // Enter there is one line break more, and the caret ends the note.
        assert_eq!(gated("> q\n\n", 4..4, "\n", None), "> q\n\n\n");
        assert_eq!(gated("> q\n", 4..4, "\n", None), "> q\n\n\n");
        assert_eq!(gated("> q\n\n", 3..4, "", Some(4)), "> q\n");
        assert_eq!(gated("> q\n\n", 0..5, "", None), "");

        // → from the end of the quote is at the start of the line below, and
        // Backspace there joins that line to the quote.
        let source = "> **굵게**\n\n- 항목";
        let (s, step) = (atoms_of(source), by_char(source));
        let (inside, outside, item) = (source.find("**\n").unwrap(), source.find('\n').unwrap(), source.find("항목").unwrap());
        assert_eq!(s.rest(source, inside, inside + 1, Motion::Char, &step), outside);
        assert_eq!(s.rest(source, outside, outside + 1, Motion::Char, &step), item);
        assert_eq!(s.rest(source, item, item - 1, Motion::Char, &step), outside);
        assert_eq!(gated("> q\n\n다음", 4..5, "", Some(5)), "> q다음");
        assert_eq!(gated("> q\r\n\r\n다음", 5..7, "", Some(7)), "> q다음");
        // fn+Delete at the end of the quote takes the prefix of the line below too.
        assert_eq!(gated("> q\n\n- 항목", 3..4, "", Some(3)), "> q항목");
        // Above a table both line breaks stay: the table would stop being one.
        let table = "> q\n\n| a |\n|---|\n| 1 |\n";
        assert_eq!(gated(table, 3..4, "", Some(3)), table);

        // The quote and its blank line are one block.
        let texts = |source: &'static str| note_structure(source).into_iter().map(|block| &source[block.bytes]).collect::<Vec<_>>();
        assert_eq!(texts("앞\n> a\n> b\n\n다음\n"), ["앞\n", "> a\n", "> b\n\n", "다음\n"]);
        assert_eq!(texts("> q\n\n"), ["> q\n", "\n"]);
        let source = "> q\n\n다음\n";
        assert_eq!(note_blocks::reordered(source, &note_structure(source), &[1], Some(0)).unwrap().0, "다음\n> q\n");
        let source = "> q\n\n다음\n끝\n";
        assert_eq!(note_blocks::reordered(source, &note_structure(source), &[0], Some(2)).unwrap().0, "다음\n> q\n\n끝\n");
    }
    /// What is written after Enter in a quote is not read as more of the
    /// quote: a table typed there is a table.
    #[test]
    fn a_table_typed_after_enter_in_a_quote_is_a_table() {
        let table = "| a | b |\n|---|---|\n| 1 | 2 |";
        for (source, at) in [("> q", 3), ("> q\n", 3), ("> q\n\n", 3), ("> q\n> ", 6), ("> q\n다음", 3), ("> q\n\n다음", 3)] {
            let edit = markdown_input::command(source, at, markdown_input::Command::Enter).unwrap();
            let mut entered = source.to_owned();
            entered.replace_range(edit.range, &edit.replacement);
            let text = gated(&entered, edit.caret..edit.caret, table, None);
            // A table takes the line right under it for a row, wherever it is.
            assert_eq!(table_previews(&text)[0].rows[..2], [["a", "b"], ["1", "2"]], "{text:?}");
            assert!(spans(&text).iter().any(|span| span.treatment == Treatment::Quote && span.bytes == (0..4)), "{text:?}");
            // So is a paragraph: the quote ends above it for the parser too.
            let text = gated(&entered, edit.caret..edit.caret, "글", None);
            assert!(text.contains("\n\n글"), "{text:?}");
            assert!(spans(&text).iter().any(|span| span.treatment == Treatment::Quote && span.bytes == (0..4)), "{text:?}");
        }
    }
    #[test]
    fn korean_surrogates_use_utf16_native_ranges() {
        let source = "앞 😀 한글 받침 뒤";
        let start = source.find("한글 받침").unwrap();
        let r = utf16_range(source, start..start + "한글 받침".len());
        assert_eq!((r.location, r.length), (5, 5));
    }
    #[test]
    fn source_navigation_uses_recorded_paragraph() {
        let source = "같은 구절\r\n\r\n둘째 같은 구절\r\n\r\n\r\n\r\n마지막";
        let found = paragraph_quote_range(source, "같은 구절", 2).unwrap();
        assert_eq!(&source[found.clone()], "같은 구절");
        assert_eq!(found.start, source.find("둘째").unwrap() + "둘째 ".len());
        assert!(paragraph_quote_range(source, "같은 구절", 3).is_none());
        assert!(paragraph_quote_range(source, "마지막", 4).is_some());
    }
    #[test]
    fn table_preview_has_cells_and_last_row_anchor() {
        let source = "| 열 | 값 |\n|---|---|\n| 한글 | **둘** |\n";
        let tables = table_previews(source);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].rows, vec![vec!["열", "값"], vec!["한글", "둘"]]);
        let r = tables[0].anchor(source);
        assert_eq!(
            r.location,
            source[..source.find("| 한글").unwrap()]
                .encode_utf16()
                .count()
        );
    }
    #[test]
    fn table_preview_collapses_only_the_first_blank_line_after_the_table() {
        for separator in ["\n", "  \r\n", "\t\n"] {
            let source = format!("| 열 | 값 |\n|---|---|\n| 한글 | 😀 |\n{separator}\n본문");
            let table = table_previews(&source).remove(0);
            assert_eq!(&source[table.separator_line(&source).unwrap()], separator);
        }
        let source = "| 열 | 값 |\n|---|---|\n| 한글 | 😀 |\n";
        assert_eq!(table_previews(source)[0].separator_line(source), None);
    }
    #[test]
    fn markdown_coverage_and_byte_boundaries() {
        let source = "# 제목\n\n**굵게** *기울임* [링크](https://example.com) ![그림](image.png)\n\n- [ ] 체크\n\n> 인용\n\n```rust\nfn main() {}\n```\n\n| 열 | 값 |\n|---|---|\n| 한글 | 1 |\n";
        let s = spans(source);
        for needle in [
            Treatment::Heading(1),
            Treatment::Bold,
            Treatment::Italic,
            Treatment::Image,
            Treatment::List,
            Treatment::Quote,
            Treatment::CodeBlock,
            Treatment::Table,
        ] {
            assert!(
                s.iter().any(|s| s.treatment == needle),
                "missing {needle:?}"
            );
        }
        for span in s {
            let r = utf16_range(source, span.bytes);
            assert!(r.length > 0);
        }
    }

    /// The structure a styling pass builds, with every image link drawn.
    fn atoms_of(source: &str) -> hidden_atoms::Structure {
        let all = spans(source);
        let syntax = line_syntax(source, &all);
        let blocks = block_lines(source);
        let codes = code_blocks(source);
        let tables: Vec<_> = table_previews(source).iter()
            .map(|table| table.bytes.start..table.separator_line(source).map_or(table.bytes.end, |line| line.end))
            .collect();
        let rules: Vec<_> = all.iter().filter(|span| span.treatment == Treatment::Rule).map(|span| span.bytes.clone()).collect();
        let images: Vec<DrawnImage> = image_edit::markdown::images(source).into_iter().map(|image| {
            let line = source[image.bytes.end..].find('\n').map_or(source.len(), |n| image.bytes.end + n + 1);
            let blank = source[line..].split_inclusive('\n').next().filter(|next| next.ends_with('\n') && next.trim().is_empty());
            let separator = blank.filter(|_| standalone(source, &image.bytes)).map(|next| line..line + next.len());
            (image.bytes, separator)
        }).collect();
        note_atoms(source, &syntax, &blocks, &codes, &tables, &rules, &images, None)
    }
    fn by_char(source: &str) -> impl Fn(usize, bool) -> usize + '_ {
        move |at, forward| {
            if forward {
                at + source[at..].chars().next().map_or(0, char::len_utf8)
            } else {
                source[..at].char_indices().next_back().map_or(0, |(i, _)| i)
            }
        }
    }
    /// The note after a key, a paste or a drop asked to replace `range` with
    /// `text`. `caret` is where the caret stood when a delete key measured it.
    fn gated(source: &str, range: Range<usize>, text: &str, caret: Option<usize>) -> String {
        let mut result = source.to_owned();
        match atoms_of(source).guard(source, range.clone(), text, caret, &by_char(source)) {
            hidden_atoms::Guarded::Same => result.replace_range(range, text),
            hidden_atoms::Guarded::Edit { range, replacement, .. } => result.replace_range(range, &replacement),
            hidden_atoms::Guarded::Refuse => {}
        }
        result
    }

    #[test]
    fn c1_no_key_or_click_leaves_the_caret_in_hidden_syntax() {
        use hidden_atoms::Motion;
        // ⌘← and ⌘↑ on a line with a prefix stop where its text starts.
        for (source, text) in [("# 제목", "제목"), ("- 항목", "항목"), ("> 인용", "인용"), ("1. 하나", "하나"), ("- [ ] 할 일", "할 일")] {
            let s = atoms_of(source);
            let step = by_char(source);
            let start = source.find(text).unwrap();
            assert_eq!(s.rest(source, source.len(), 0, Motion::Jump, &step), start, "{source}");
            // ⌃B there has nowhere to go on the first line.
            assert_eq!(s.rest(source, start, start - 1, Motion::Char, &step), start, "{source}");
            // Text typed before the prefix lands in the line's text.
            assert_eq!(gated(source, 0..0, "X", Some(0)), format!("{}X{text}", &source[..start]), "{source}");
        }
        // ⌥→ before a link never stops in its hidden address, and a click on
        // the address continues the link text.
        let source = "앞 [링크](https://example.com/a-b) 뒤";
        let s = atoms_of(source);
        let step = by_char(source);
        let hidden = source.find("](").unwrap()..source.find(" 뒤").unwrap();
        for to in hidden.start + 1..hidden.end {
            assert_eq!(s.rest(source, hidden.start, to, Motion::Jump, &step), hidden.end);
            assert_eq!(s.rest(source, 0, to, Motion::Point, &step), hidden.start);
        }
        // Nor in the closing tag of underlined text.
        let source = "<u>밑줄</u> 뒤";
        let s = atoms_of(source);
        let close = source.find("</u>").unwrap();
        for to in close + 1..close + 4 {
            assert_eq!(s.rest(source, 0, to, Motion::Point, &by_char(source)), close);
        }
        // ↓ and → from the last line of a code block land in the text of what follows.
        for (next, text) in [("## 제목", "제목"), ("- 항목", "항목"), ("```\n다음 코드\n```", "다음 코드")] {
            let source = format!("```\ncode\n```\n{next}");
            let s = atoms_of(&source);
            let step = by_char(&source);
            let end = source.find("code").unwrap() + 4;
            for motion in [Motion::Char, Motion::Line] {
                assert_eq!(s.rest(&source, end, end + 1, motion, &step), source.find(text).unwrap(), "{next}");
            }
        }
    }

    #[test]
    fn c2_extending_a_selection_crosses_hidden_syntax_in_one_step() {
        use hidden_atoms::Motion;
        let source = "앞 [링크](https://example.com) 뒤";
        let s = atoms_of(source);
        let step = by_char(source);
        let anchor = source.find("링크").unwrap();
        let text_end = source.find("](").unwrap();
        let link_end = source.find(" 뒤").unwrap();
        // ⇧→ at the end of the link text selects the space after the link.
        assert_eq!(s.select(source, anchor..text_end, anchor..text_end + 1, Motion::Char, &step), anchor..link_end + 1);
        // ⇧← gives the space back, then takes the last letter of the link.
        assert_eq!(s.select(source, anchor..link_end + 1, anchor..link_end, Motion::Char, &step), anchor..link_end);
        assert_eq!(s.select(source, anchor..link_end, anchor..link_end - 1, Motion::Char, &step), anchor..text_end - "크".len());
        // A drag that ends in the address takes the whole link.
        assert_eq!(s.select(source, 0..0, 0..text_end + 5, Motion::Point, &step), 0..link_end);
        // From the end of the link text only the address lies before the
        // space: ⇧→ takes the space, and ⇧← gives back all of it.
        assert_eq!(s.select(source, text_end..text_end, text_end..text_end + 1, Motion::Char, &step), text_end..link_end + 1);
        assert_eq!(s.select(source, text_end..link_end + 1, text_end..link_end, Motion::Char, &step), text_end..text_end);
        // At the end of a line the selection goes on to the line break.
        let source = "[링크](a.md)\n뒤";
        let text_end = source.find("](").unwrap();
        let s = atoms_of(source);
        assert_eq!(s.select(source, text_end..text_end, text_end..text_end + 1, Motion::Char, &by_char(source)), text_end..source.find('뒤').unwrap());
    }

    #[test]
    fn c3_writing_leaves_formatted_text_at_the_end_of_a_note() {
        use hidden_atoms::Motion;
        let source = "**굵게**";
        let s = atoms_of(source);
        let step = by_char(source);
        let inside = source.len() - 2;
        assert_eq!(s.rest(source, inside, inside + 1, Motion::Char, &step), source.len());
        assert_eq!(gated(source, source.len()..source.len(), "x", Some(source.len())), "**굵게**x");
        assert_eq!(gated(source, inside..inside, "x", Some(inside)), "**굵게x**");
    }

    #[test]
    fn c4_a_drawn_table_is_stepped_over_whole() {
        use hidden_atoms::Motion;
        let source = "위\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n아래";
        let s = atoms_of(source);
        let step = by_char(source);
        let table = source.find("| A").unwrap();
        let below = source.find("아래").unwrap();
        assert_eq!(s.rest(source, table - 1, table, Motion::Char, &step), below);
        assert_eq!(s.rest(source, below, below - 1, Motion::Char, &step), table - 1);
        for to in table..below {
            for motion in [Motion::Jump, Motion::Line, Motion::Point] {
                assert_eq!(s.rest(source, 0, to, motion, &step), below, "{motion:?} to {to}");
            }
            assert_eq!(s.rest(source, source.len(), to, Motion::Line, &step), table - 1, "up to {to}");
        }
        // Neither delete key reaches into it. The blank line above may go.
        assert_eq!(gated(source, below - 1..below, "", Some(below)), source);
        assert_eq!(gated(source, table - 1..table, "", Some(table - 1)), source.replacen("\n\n", "\n", 1));
        assert_eq!(table_previews(&source.replacen("\n\n", "\n", 1)).len(), 1);
    }

    #[test]
    fn e2_no_delete_or_typed_replacement_breaks_hidden_structure() {
        // fn+Delete at the end of the last code line and of the line above a block.
        let source = "앞\n```\ncode\n```\n뒤 문단";
        let code_end = source.find("code").unwrap() + 4;
        assert_eq!(gated(source, code_end..code_end + 1, "", Some(code_end)), source);
        assert_eq!(gated(source, 3..4, "", Some(3)), source);
        // At the end of bold text and of link text it deletes what is visible next.
        let source = "**굵게** 뒤";
        let inside = source.find("게").unwrap() + 3;
        assert_eq!(gated(source, inside..inside + 1, "", Some(inside)), "**굵게**뒤");
        let source = "[링크](https://example.com)뒤";
        let inside = source.find("](").unwrap();
        assert_eq!(gated(source, inside..inside + 1, "", Some(inside)), "[링크](https://example.com)");
        // Above a table it changes nothing; above a heading it joins the text.
        let source = "위\n| A |\n|---|\n| 1 |\n";
        assert_eq!(table_previews(source).len(), 1);
        assert_eq!(gated(source, 3..4, "", Some(3)), source);
        assert_eq!(gated("위\n# 제목", 3..4, "", Some(3)), "위제목");
        // ⌥⌫ at the start of an item's text takes the bullet, not the line above.
        let source = "가나 다라\n- 항목";
        let text = source.find("항목").unwrap();
        assert_eq!(gated(source, source.find("다라").unwrap()..text, "", Some(text)), "가나 다라\n항목");
        // ⌥⌫ after bold text takes the text with its marks.
        let source = "앞 **굵게** 뒤";
        let (start, end) = (source.find("굵게").unwrap(), source.find(" 뒤").unwrap());
        assert_eq!(gated(source, start..end, "", Some(end)), "앞  뒤");
        // ⌃K in the middle of bold text and a selection from there out of
        // it keep the closing marks.
        let source = "**굵게** 뒤";
        let middle = source.find("게").unwrap();
        assert_eq!(gated(source, middle..source.len(), "", Some(middle)), "**굵**");
        assert_eq!(gated(source, middle..source.len() - 3, "", None), "**굵**뒤");
        // Typing over a triple-clicked last code line keeps its line break.
        let source = "```\ncode\n```\n뒤";
        let line = source.find("code").unwrap();
        assert_eq!(gated(source, line..line + 5, "x", None), "```\nx\n```\n뒤");
    }

    #[test]
    fn i1_a_drawn_image_is_one_block() {
        use hidden_atoms::Motion;
        let source = "위 글\n\n![이미지](a.png)\n\n아래 문단입니다";
        let s = atoms_of(source);
        let image = source.find("![").unwrap();
        let below = source.find("아래").unwrap();
        // Backspace below it takes the image with its hidden blank line.
        assert_eq!(s.drawn_before(below), Some(image..below));
        // A delete the editor does not handle changes nothing.
        assert_eq!(gated(source, below - 1..below, "", Some(below)), source);
        let source = "위 글\n![이미지](a.png)\n\n아래";
        assert_eq!(gated(source, 7..8, "", Some(7)), source);
        // ⌘↑ in a note that starts with an image goes below it, and text
        // typed where the image begins gets a line of its own.
        let source = "![이미지](a.png)\n\n아래";
        let s = atoms_of(source);
        assert_eq!(s.rest(source, source.len(), 0, Motion::Jump, &by_char(source)), source.find("아래").unwrap());
        assert_eq!(gated(source, 0..0, "x", Some(0)), format!("x\n{source}"));
    }

    /// Notes whose syntax is all hidden, so that any syntax character found
    /// in the visible text of a result was laid bare by the edit.
    const HIDDEN_NOTES: [&str; 3] = [
        "# 제목\n\n앞 **굵게** 가운데 글\n\n- 항목 하나\n- [ ] 할 일\n  - 안쪽 [링크](https://example.com) 뒤\n\n> 인용 <u>밑줄</u> 글\n\n1. 하나\n2. 둘\n\n```rust\nlet a = 1;\nlet b = 2;\n```\n\n| 열 | 값 |\n|---|---|\n| 가 | 나 |\n\n![이미지](a.png)\n\n---\n\n마지막 문단\n",
        "첫 줄 `코드` 뒤\n```\ncode\n```\n## 둘째 *기울임* 끝\n![이미지](a.png)\n\n아래 ~~취소~~ 글\n| A |\n|---|\n| 1 |\n",
        "```\n```\n글\n\n---\n- **굵게**\n> # 인용 제목\n",
    ];

    /// What the reader sees of a note: its text without hidden syntax, drawn
    /// blocks and code.
    fn visible(source: &str) -> String {
        let mut hidden: Vec<Range<usize>> = atoms_of(source).atoms().iter().map(|atom| atom.bytes.clone()).collect();
        hidden.extend(code_blocks(source).into_iter().map(|code| code.bytes));
        hidden.sort_by_key(|range| range.start);
        let mut text = String::new();
        let mut end = 0;
        for range in hidden {
            if range.start > end {
                text.push_str(&source[end..range.start]);
            }
            end = end.max(range.end);
        }
        text.push_str(&source[end.min(source.len())..]);
        text
    }

    #[test]
    fn guarded_edits_never_show_or_break_hidden_syntax() {
        for note in HIDDEN_NOTES {
            assert!(!visible(note).contains(['*', '`', '~', '|', '[', ']', '<', '#', '>']), "fixture shows syntax: {:?}", visible(note));
            let boundaries: Vec<usize> = note.char_indices().map(|(i, _)| i).chain([note.len()]).collect();
            let mut seed = 0x2545_f491_4f6c_dd1d_u64;
            let mut random = |below: usize| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed % below as u64) as usize
            };
            for _ in 0..6000 {
                let first = random(boundaries.len());
                let length = if random(3) == 0 { random(boundaries.len() - first) } else { random(4).min(boundaries.len() - 1 - first) };
                let (a, b) = (boundaries[first], boundaries[first + length]);
                let text = ["", "", "가", "x y", "새 글"][random(5)];
                let caret = [None, Some(a), Some(b)][random(3)];
                let result = gated(note, a..b, text, caret);
                let case = format!("{a}..{b} {text:?} {caret:?}\n--- before\n{note}\n--- after\n{result}");
                assert!(!visible(&result).contains(['*', '`', '~', '|', '[', ']', '<', '#', '>']), "syntax shows: {:?}\n{case}", visible(&result));
                assert!(code_blocks(&result).iter().all(|code| !code.close.is_empty()), "a code block lost its end\n{case}");
                let left = |blocks: Vec<Range<usize>>| blocks.into_iter().filter(|block| !(a <= block.start && block.end <= b)).count();
                assert!(code_blocks(&result).len() >= left(code_blocks(note).into_iter().map(|code| code.bytes).collect()), "a code block is gone\n{case}");
                assert!(table_previews(&result).len() >= left(table_previews(note).into_iter().map(|table| table.bytes).collect()), "a table is gone\n{case}");
                let pictures = |source: &str| image_edit::markdown::images(source).into_iter().map(|image| image.bytes).collect::<Vec<_>>();
                assert!(pictures(&result).len() >= left(pictures(note)), "an image is gone\n{case}");
            }
        }
    }

    #[test]
    fn offset_map_byte_for_utf16_clamps_out_of_bounds() {
        let empty = OffsetMap::new("");
        assert_eq!(empty.byte_for_utf16(0), 0);
        assert_eq!(empty.byte_for_utf16(1), 0);
        assert_eq!(empty.byte_for_utf16(usize::MAX), 0);

        let source = "앞 😀 한글\n";
        let total_utf16 = source.encode_utf16().count();
        let map = OffsetMap::new(source);
        for off in [total_utf16, total_utf16 + 1, total_utf16 + 50, usize::MAX] {
            let byte = map.byte_for_utf16(off);
            assert_eq!(byte, source.len(), "off={off}");
            let _ = &source[..byte];
            assert_eq!(byte_for_utf16(source, off), source.len());
        }
    }

    #[test]
    fn localized_range_expands_across_broken_multiline_constructs() {
        let helper = |prev_src: &str, new_src: &str| -> Option<Range<usize>> {
            let prev_model = DocumentModel::new_ephemeral(prev_src);
            let new_model = DocumentModel::new_ephemeral(new_src);
            let prev_ast = prev_model.ast();
            let new_ast = new_model.ast();
            let (prefix, suffix_old, delta) = diff_bytes(prev_src, new_src);
            let image_ranges: Vec<Range<usize>> = new_ast.images.iter().map(|i| i.bytes.clone()).collect();
            let quote_gaps = markdown_shortcuts::quote_gaps(new_src, &new_ast.lines);
            compute_localized_range(
                &prev_ast,
                prev_src.len(),
                &new_ast,
                new_src,
                &new_ast.tables,
                &image_ranges,
                &quote_gaps,
                prefix,
                suffix_old,
                delta,
                false,
                false,
            )
        };

        // Normal single-line edit stays localized and excludes untouched neighbors.
        let prev_plain = "앞 문단\n\n가운데 줄\n\n뒤 문단\n";
        let new_plain = "앞 문단\n\n가운데 수정\n\n뒤 문단\n";
        let r_plain = helper(prev_plain, new_plain).expect("plain single-line edit should localize");
        assert!(r_plain.start <= new_plain.find("가운데").unwrap());
        assert!(r_plain.end < new_plain.len());

        // Breaking a multi-line bold span by deleting closing `**` must cover the opening line too.
        let prev_bold = "머리말\n\n**첫째 줄\n둘째 줄\n셋째 줄**\n\n꼬리말\n";
        let new_bold = "머리말\n\n**첫째 줄\n둘째 줄\n셋째 줄\n\n꼬리말\n";
        let bold_start = new_bold.find("**첫째").unwrap();
        let bold_end_area = new_bold.find("셋째 줄").unwrap() + "셋째 줄".len();
        if let Some(r) = helper(prev_bold, new_bold) {
            assert!(r.start <= bold_start, "missed opening bold line: {r:?} vs start={bold_start}");
            assert!(r.end >= bold_end_area, "missed closing bold line: {r:?} vs end={bold_end_area}");
        }

        // Breaking a multi-line code block by removing its opening fence must cover the entire old block.
        let prev_code = "머리말\n\n```rust\nlet a = 1;\nlet b = 2;\nlet c = 3;\n```\n\n꼬리말\n";
        let new_code = "머리말\n\nlet a = 1;\nlet b = 2;\nlet c = 3;\n```\n\n꼬리말\n";
        let old_code_start = new_code.find("let a").unwrap();
        let old_code_end = new_code.find("```").unwrap() + 3;
        if let Some(r) = helper(prev_code, new_code) {
            assert!(r.start <= old_code_start, "missed start of broken code block: {r:?}");
            assert!(r.end >= old_code_end, "missed end of broken code block: {r:?}");
        }

        // Breaking a multi-line table must cover all rows of the previous table (or fall back to None).
        let prev_table = "머리말\n\n| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\n꼬리말\n";
        let new_table = "머리말\n\n| A | B |\n---\n| 1 | 2 |\n| 3 | 4 |\n\n꼬리말\n";
        let tbl_start = new_table.find("| A").unwrap();
        let tbl_end = new_table.find("| 3 | 4 |").unwrap() + "| 3 | 4 |".len();
        if let Some(r) = helper(prev_table, new_table) {
            assert!(r.start <= tbl_start, "missed start of broken table: {r:?}");
            assert!(r.end >= tbl_end, "missed end of broken table: {r:?}");
        }
    }
}

/// Editing an existing SVG updates the file without touching the note.
pub unsafe fn refresh_diagram(text: &NSTextView, base: &Path, destination: &str) {
    let path = base.join(destination);
    image_edit::invalidate_image(&path);
    if let Some(native) = text.downcast_ref::<MarkdownEditor>() {
        native.ivars().image_layout.borrow_mut().retain(|item| item.file.path != path);
    }
    invalidate_presentation(text);
    style_with_base(text, Some(base));
}

pub unsafe fn insert_diagram(
    text: &NSTextView,
    selection: NSRange,
    on_caret_line: bool,
    destination: &str,
    base: &Path,
    width: f64,
) {
    if on_caret_line {
        if let Some(editor) = text.downcast_ref::<MarkdownEditor>() {
            *editor.ivars().base_directory.borrow_mut() = Some(base.to_owned());
        }
        let markup = image_edit::attachment_markup("다이어그램", destination, width);
        insert_note_block(text, selection, &markup, markup.len());
        return;
    }
    image_edit::insert_attachment(text,NSRange::new(selection.location,0),"다이어그램",destination,base,width);
}
