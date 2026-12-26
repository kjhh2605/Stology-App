// What a writer finds without knowing a shortcut: the menu a `/` opens and
// the bar over selected words. Both are views of the note that never take
// the keyboard: the note keeps it, so an input method goes on composing.

#[derive(Clone, Copy, PartialEq)]
enum QuickRun {
    /// A block of `markdown_shortcuts::block_edit`.
    Block(u8),
    Quote,
    Rule,
    Code,
    Table,
    Diagram,
}

struct QuickCommand {
    title: &'static str,
    /// What is typed or pressed for the same.
    hint: &'static str,
    words: &'static [&'static str],
    run: QuickRun,
}

const QUICK_COMMANDS: &[QuickCommand] = &[
    QuickCommand { title: "제목 1", hint: "#", words: &["h1", "heading", "title"], run: QuickRun::Block(1) },
    QuickCommand { title: "제목 2", hint: "##", words: &["h2", "heading"], run: QuickRun::Block(2) },
    QuickCommand { title: "제목 3", hint: "###", words: &["h3", "heading"], run: QuickRun::Block(3) },
    QuickCommand { title: "불릿 목록", hint: "-", words: &["목록", "글머리", "bullet", "list", "ul"], run: QuickRun::Block(5) },
    QuickCommand { title: "번호 목록", hint: "1.", words: &["목록", "number", "list", "ol"], run: QuickRun::Block(6) },
    QuickCommand { title: "체크리스트", hint: "[]", words: &["할 일", "할일", "todo", "task", "check"], run: QuickRun::Block(4) },
    QuickCommand { title: "인용", hint: ">", words: &["quote"], run: QuickRun::Quote },
    QuickCommand { title: "코드 블록", hint: "```", words: &["code"], run: QuickRun::Code },
    QuickCommand { title: "표", hint: "⌘⇧A", words: &["table"], run: QuickRun::Table },
    QuickCommand { title: "구분선", hint: "---", words: &["선", "rule", "divider", "line", "hr"], run: QuickRun::Rule },
    QuickCommand { title: "다이어그램", hint: "⌘⇧D", words: &["그림", "diagram", "draw"], run: QuickRun::Diagram },
];

const SLASH_ROW: f64 = 28.0;
const SLASH_WIDTH: f64 = 228.0;
const SLASH_EDGE: f64 = 5.0;
/// The longest word a writer types to find a command.
const SLASH_QUERY: usize = 12;

struct SlashMenuState {
    text: Weak<NSTextView>,
    /// The commands listed, as places in `QUICK_COMMANDS`.
    rows: RefCell<Vec<usize>>,
    chosen: std::cell::Cell<usize>,
    first: std::cell::Cell<usize>,
    scroll: std::cell::Cell<f64>,
}

define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologySlashMenu"]
    #[thread_kind = MainThreadOnly]
    #[ivars = SlashMenuState]
    struct SlashMenu;
    unsafe impl NSObjectProtocol for SlashMenu {}
    impl SlashMenu {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool { true }
        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::arrowCursor());
        }
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) { guarded((), || unsafe {
            if let Some(row) = self.row_at(event) {
                self.choose(row);
            }
        })}
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) { guarded((), || unsafe {
            let count = self.ivars().rows.borrow().len();
            let visible = self.visible_rows();
            if count <= visible {
                let _: () = msg_send![super(self), scrollWheel:event];
                return;
            }
            let delta = event.scrollingDeltaY() * if event.hasPreciseScrollingDeltas() { 1.0 } else { SLASH_ROW };
            let pending = self.ivars().scroll.get() - delta;
            self.ivars().scroll.set(pending % SLASH_ROW);
            let step = (pending / SLASH_ROW) as isize;
            let first = self.ivars().first.get().saturating_add_signed(step).min(count - visible);
            if self.ivars().first.replace(first) != first {
                self.ivars().chosen.set(self.ivars().chosen.get().clamp(first, first + visible - 1));
                self.setNeedsDisplay(true);
            }
        })}
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { unsafe {
            let panel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(objc2_foundation::NSInsetRect(self.bounds(), 0.5, 0.5), 8.0, 8.0);
            NSColor::whiteColor().setFill();
            panel.fill();
            crate::theme::hairline().setStroke();
            panel.setLineWidth(1.0);
            panel.stroke();
            let title = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*crate::font::regular(13.0) as &AnyObject, &*ink() as &AnyObject]);
            let hint_ink = crate::theme::ink_muted();
            let hint = NSDictionary::from_slices(&[NSFontAttributeName, NSForegroundColorAttributeName], &[&*crate::font::regular(11.5) as &AnyObject, &*hint_ink as &AnyObject]);
            let first = self.ivars().first.get();
            let visible = self.visible_rows();
            let rows = self.ivars().rows.borrow();
            let width = self.bounds().size.width;
            for (row, command) in rows.iter().enumerate().skip(first).take(visible) {
                let top = SLASH_EDGE + (row - first) as f64 * SLASH_ROW;
                if row == self.ivars().chosen.get() {
                    crate::theme::table_cell_bg(true, false).setFill();
                    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(NSRect::new(NSPoint::new(SLASH_EDGE, top), NSSize::new(width - 2.0 * SLASH_EDGE, SLASH_ROW)), 5.0, 5.0).fill();
                }
                let command = &QUICK_COMMANDS[*command];
                NSString::from_str(command.title).drawAtPoint_withAttributes(NSPoint::new(SLASH_EDGE + 9.0, top + 6.0), Some(&title));
                let label = NSString::from_str(command.hint);
                let label_width = label.sizeWithAttributes(Some(&hint)).width;
                label.drawAtPoint_withAttributes(NSPoint::new(width - SLASH_EDGE - 9.0 - label_width, top + 7.5), Some(&hint));
            }
            if visible < rows.len() {
                let scale = visible as f64 * SLASH_ROW / rows.len() as f64;
                let track = NSRect::new(NSPoint::new(width - 4.0, SLASH_EDGE + first as f64 * scale), NSSize::new(2.0, scale * visible as f64));
                crate::theme::ink_muted_alpha(0.6).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(track, 1.0, 1.0).fill();
            }
        }}
        // A click on a row is that command; one anywhere on the menu is not
        // a click in the note under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) { guarded((), || unsafe {
            let Some(row) = self.row_at(event) else { return };
            self.choose(row);
            if let Some(editor) = self.ivars().text.load().and_then(|text| text.downcast::<MarkdownEditor>().ok()) {
                editor.slash_run();
            }
        })}
    }
);

impl SlashMenu {
    fn visible_rows(&self) -> usize {
        (((self.bounds().size.height - 2.0 * SLASH_EDGE) / SLASH_ROW).round() as usize).max(1)
    }

    unsafe fn row_at(&self, event: &NSEvent) -> Option<usize> {
        let point = self.convertPoint_fromView(event.locationInWindow(), None);
        let offset = ((point.y - SLASH_EDGE) / SLASH_ROW).floor();
        if offset < 0.0 || offset as usize >= self.visible_rows() {
            return None;
        }
        let row = self.ivars().first.get() + offset as usize;
        (row < self.ivars().rows.borrow().len()).then_some(row)
    }

    fn choose(&self, row: usize) {
        let visible = self.visible_rows();
        let last_start = self.ivars().rows.borrow().len().saturating_sub(visible);
        let first = self.ivars().first.get().clamp((row + 1).saturating_sub(visible), row).min(last_start);
        let changed = self.ivars().chosen.replace(row) != row;
        if self.ivars().first.replace(first) != first || changed {
            self.setNeedsDisplay(true);
        }
    }
}

const FORMAT_BAR_BUTTON: f64 = 30.0;
/// The formats of the bar with the symbol and the words of each button.
const FORMAT_BAR: [(&str, &str); 7] = [
    ("bold", "굵게 ⌘B"),
    ("italic", "기울임 ⌘I"),
    ("underline", "밑줄 ⌘U"),
    ("strikethrough", "취소선 ⌘⇧S"),
    ("chevron.left.forwardslash.chevron.right", "인라인 코드 ⌘⇧E"),
    ("highlighter", "형광펜 ⌘⇧H"),
    ("link", "링크 ⌘K"),
];

/// Keep the panel inside a narrow split view without shifting it away
/// from the text when there is room beside the selection.
fn quick_panel_x(visible: NSRect, anchor: f64, width: f64) -> f64 {
    let room = visible.size.width - width;
    let margin = (room / 2.0).min(EDITOR_INSET);
    anchor.min(visible.origin.x + room - margin).max(visible.origin.x + margin)
}

fn format_bar_frame(visible: NSRect, first: NSRect, last: NSRect) -> Option<NSRect> {
    let width = (visible.size.width - 8.0).min(FORMAT_BAR.len() as f64 * FORMAT_BAR_BUTTON + 8.0);
    let height = 32.0;
    let above = first.origin.y - height - 6.0;
    let below = last.origin.y + last.size.height + 6.0;
    let top = visible.origin.y;
    let bottom = top + visible.size.height;
    if width < 8.0 + 18.0 * FORMAT_BAR.len() as f64 {
        return None;
    }
    let y = if above >= top && above + height <= bottom {
        above
    } else if below >= top && below + height <= bottom {
        below
    } else {
        // A selection taller than the viewport leaves no room for a bar
        // without covering the words the writer is selecting.
        return None;
    };
    Some(NSRect::new(NSPoint::new(quick_panel_x(visible, first.origin.x, width), y), NSSize::new(width, height)))
}

define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyFormatBar"]
    #[thread_kind = MainThreadOnly]
    struct FormatBar;
    unsafe impl NSObjectProtocol for FormatBar {}
    impl FormatBar {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            let panel = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(objc2_foundation::NSInsetRect(self.bounds(), 0.5, 0.5), 8.0, 8.0);
            NSColor::whiteColor().setFill();
            panel.fill();
            crate::theme::hairline().setStroke();
            panel.setLineWidth(1.0);
            panel.stroke();
        }
        // A click between two buttons is not a click in the note under it.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {}
    }
);

impl FormatBar {
    unsafe fn new(editor: &MarkdownEditor) -> Retained<Self> {
        let mtm = editor.mtm();
        let size = NSSize::new(FORMAT_BAR.len() as f64 * FORMAT_BAR_BUTTON + 8.0, 32.0);
        let bar: Retained<Self> = msg_send![FormatBar::alloc(mtm), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), size)];
        for (index, (symbol, words)) in FORMAT_BAR.iter().enumerate() {
            let button = NSButton::initWithFrame(NSButton::alloc(mtm), NSRect::new(NSPoint::new(4.0 + index as f64 * FORMAT_BAR_BUTTON, 3.0), NSSize::new(FORMAT_BAR_BUTTON, 26.0)));
            button.setBordered(false);
            button.setTitle(&NSString::new());
            button.setContentTintColor(Some(&crate::theme::ink_editor()));
            let label = NSString::from_str(words);
            button.setImage(NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(symbol), Some(&label)).as_deref());
            button.setToolTip(Some(&label));
            button.setAccessibilityLabel(Some(&label));
            button.setTag(index as isize);
            // The note keeps the keyboard and its selection.
            button.setRefusesFirstResponder(true);
            button.setTarget(Some(editor));
            button.setAction(Some(sel!(formatFromBar:)));
            bar.addSubview(&button);
        }
        bar.setHidden(true);
        bar
    }

    unsafe fn show_at(&self, frame: NSRect) {
        if self.frame().size.width != frame.size.width {
            let width = (frame.size.width - 8.0) / FORMAT_BAR.len() as f64;
            for button in self.subviews().into_iter().filter_map(|view| view.downcast::<NSButton>().ok()) {
                let x = 4.0 + button.tag() as f64 * width;
                button.setFrame(NSRect::new(NSPoint::new(x, 3.0), NSSize::new(width, 26.0)));
            }
        }
        self.setFrame(frame);
        self.setHidden(false);
    }
}

impl MarkdownEditor {
    unsafe fn reposition_quick_tools(&self) {
        if self.slash_open() {
            self.slash_follow();
        } else {
            let selection: NSRange = msg_send![self, selectedRange];
            if selection.length > 0 {
                self.format_bar_follow(false);
            }
        }
    }

    unsafe fn slash_menu(&self) -> Option<Retained<SlashMenu>> {
        self.subviews().into_iter().find_map(|view| view.downcast::<SlashMenu>().ok())
    }

    /// The menu is open.
    unsafe fn slash_open(&self) -> bool {
        self.ivars().slash.get().is_some()
    }

    unsafe fn slash_close(&self) {
        self.ivars().slash.set(None);
        if let Some(menu) = self.slash_menu().filter(|menu| !menu.isHidden()) {
            menu.setHidden(true);
            menu.ivars().rows.borrow_mut().clear();
            menu.ivars().first.set(0);
            menu.ivars().scroll.set(0.0);
        }
    }

    /// A `/` typed at `caret` opens the menu where a line starts or a space
    /// stands before it: `1/2`, `그리고/또는` and an address open nothing.
    /// Not in code or a table, and not in a paste. The menu opens once the
    /// character is written (`slash_follow`).
    unsafe fn note_slash_typed(&self, source: &str, caret: usize, typed: &str) {
        if typed != "/" || self.raw() || !self.isEditable() || self.ivars().pasting.get() {
            return;
        }
        let line = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let before = &source[line..caret];
        if !(before.trim().is_empty() || before.ends_with(' ')) {
            return;
        }
        if spans(source).iter().any(|span| matches!(span.treatment, Treatment::CodeBlock | Treatment::Code | Treatment::Table) && span.bytes.start <= caret && caret <= span.bytes.end) {
            return;
        }
        self.ivars().slash_wanted.set(Some(utf16_offset(source, caret)));
    }

    /// What is typed behind the `/` so far, a syllable still being composed
    /// too: `None` once the caret has left it or it is no word to look for.
    unsafe fn slash_query(&self) -> Option<String> {
        let at = self.ivars().slash.get()?;
        let string = self.string();
        let selection: NSRange = msg_send![self, selectedRange];
        let marked: NSRange = msg_send![self, markedRange];
        let composing: bool = msg_send![self, hasMarkedText];
        let caret = if composing { marked.location + marked.length } else { selection.location };
        if (selection.length > 0 && !composing) || caret <= at || caret > string.length() || caret - at > SLASH_QUERY + 1 || !editor_focused(self) {
            return None;
        }
        let typed = string.substringWithRange(NSRange::new(at, caret - at)).to_string();
        let query = typed.strip_prefix('/')?;
        (!query.contains(char::is_whitespace)).then(|| query.to_owned())
    }

    /// Show the commands that begin with what is typed, under the `/`, or
    /// put the menu away. Called after every change of the text, of the
    /// syllable being composed and of the selection.
    unsafe fn slash_follow(&self) {
        if let Some(at) = self.ivars().slash_wanted.take() {
            let written = at < self.string().length() && self.string().characterAtIndex(at) == '/' as u16;
            self.ivars().slash.set(written.then_some(at));
        }
        let Some(at) = self.ivars().slash.get() else { return };
        let query = self.slash_query();
        // Nothing else is written on the line: a rule takes all of it.
        // A composing syllable changes on every key. Read just this line
        // instead of rebuilding a document model until it is committed.
        let line_empty = query.as_ref().is_some_and(|query| {
            let string = self.string();
            let line = string.lineRangeForRange(NSRange::new(at, 1));
            let after = at + 1 + query.encode_utf16().count();
            let end = line.location + line.length;
            after <= end
                && string.substringWithRange(NSRange::new(line.location, at - line.location)).to_string().trim().is_empty()
                && string.substringWithRange(NSRange::new(after, end - after)).to_string().trim().is_empty()
        });
        let rows: Vec<usize> = match query {
            Some(query) => QUICK_COMMANDS.iter().enumerate()
                .filter(|(_, command)| match command.run {
                    QuickRun::Diagram => self.ivars().create_diagram.get().is_some(),
                    // A rule is a line of its own.
                    QuickRun::Rule => line_empty,
                    _ => true,
                })
                .filter(|(_, command)| std::iter::once(&command.title).chain(command.words).any(|word| typing_rules::begins_with_typed(word, &query)))
                .map(|(index, _)| index)
                .collect(),
            None => Vec::new(),
        };
        let Some(window) = self.window().filter(|_| !rows.is_empty()) else { return self.slash_close() };
        let screen: NSRect = msg_send![self, firstRectForCharacterRange: NSRange::new(at, 0), actualRange: std::ptr::null_mut::<NSRange>()];
        if screen.size.height <= 0.0 {
            return self.slash_close();
        }
        let line = self.convertRect_fromView(window.convertRectFromScreen(screen), None);
        let visible = self.visibleRect();
        // Prefer below. If neither side can hold the whole list, show
        // complete rows on the roomier side and keep the choice in view.
        let below = line.origin.y + line.size.height + 4.0;
        let above = line.origin.y - 4.0;
        let room_below = visible.origin.y + visible.size.height - below;
        let room_above = above - visible.origin.y;
        let room = room_below.max(room_above);
        let count = (((room - 2.0 * SLASH_EDGE) / SLASH_ROW).floor() as usize).clamp(1, rows.len());
        let size = NSSize::new(SLASH_WIDTH.min(visible.size.width), count as f64 * SLASH_ROW + 2.0 * SLASH_EDGE);
        let y = if room_below >= size.height { below } else { above - size.height };
        let x = quick_panel_x(visible, line.origin.x, size.width);
        let menu = self.slash_menu().unwrap_or_else(|| {
            let state = SlashMenuState {
                text: Weak::new(self), rows: RefCell::new(Vec::new()), chosen: Default::default(),
                first: Default::default(), scroll: Default::default(),
            };
            let menu: Retained<SlashMenu> = msg_send![super(SlashMenu::alloc(self.mtm()).set_ivars(state)), initWithFrame: NSRect::new(NSPoint::new(x, y), size)];
            menu.setAccessibilityLabel(Some(&NSString::from_str("블록 삽입 메뉴")));
            crate::theme::track_bounds(&menu, NSTrackingAreaOptions::MouseMoved | NSTrackingAreaOptions::ActiveInKeyWindow);
            menu
        });
        // The command chosen stays chosen while it is still listed.
        let kept = menu.ivars().rows.borrow().get(menu.ivars().chosen.get()).and_then(|chosen| rows.iter().position(|row| row == chosen));
        menu.ivars().rows.replace(rows);
        menu.setFrame(NSRect::new(NSPoint::new(x, y), size));
        menu.choose(kept.unwrap_or(0));
        menu.setHidden(false);
        menu.setNeedsDisplay(true);
        // Tables and pictures are put back on every pass: the menu goes on top.
        self.addSubview(&menu);
    }

    /// The keys of an open menu: up and down choose, Enter and Tab run the
    /// command chosen, Escape puts the menu away and leaves what was typed.
    /// An input method has written its syllable before any of them arrives.
    unsafe fn slash_command(&self, command: objc2::runtime::Sel) -> bool {
        if !self.slash_open() {
            return false;
        }
        let Some(menu) = self.slash_menu().filter(|menu| !menu.isHidden()) else {
            self.slash_close();
            return false;
        };
        let count = menu.ivars().rows.borrow().len();
        let chosen = menu.ivars().chosen.get();
        if command == sel!(moveDown:) || command == sel!(moveUp:) {
            let step = if command == sel!(moveDown:) { 1 } else { count - 1 };
            menu.choose((chosen + step) % count);
            true
        } else if command == sel!(insertNewline:) || command == sel!(insertTab:) {
            self.slash_run();
            true
        } else if command == sel!(cancelOperation:) || command == sel!(complete:) {
            self.slash_close();
            true
        } else {
            false
        }
    }

    /// Run the command chosen: what was typed for the menu goes, and the
    /// line becomes the block. One step to undo.
    unsafe fn slash_run(&self) {
        let chosen = self.slash_menu().and_then(|menu| menu.ivars().rows.borrow().get(menu.ivars().chosen.get()).copied());
        commit_composition(self);
        let Some((at, run)) = self.ivars().slash.get().zip(chosen.map(|chosen| QUICK_COMMANDS[chosen].run)) else { return self.slash_close() };
        let selection: NSRange = msg_send![self, selectedRange];
        self.slash_close();
        if selection.location <= at || self.string().characterAtIndex(at) != '/' as u16 {
            return;
        }
        let undo = self.undoManager();
        self.breakUndoCoalescing();
        if let Some(undo) = &undo { undo.beginUndoGrouping(); }
        {
            let _own = OwnEdit::begin();
            own_insert(self, "", NSRange::new(at, selection.location - at));
            self.setSelectedRange(NSRange::new(at, 0));
        }
        let source = self.string().to_string();
        let caret = byte_for_utf16(&source, at);
        let start = source[..caret].rfind('\n').map_or(0, |n| n + 1);
        let end = source[caret..].find('\n').map_or(source.len(), |n| caret + n);
        match run {
            QuickRun::Block(kind) => {
                if let Some(edit) = markdown_shortcuts::block_edit(&source, caret..caret, kind) {
                    apply_source_edit(self, edit);
                }
            }
            QuickRun::Quote => {
                if !source[start..end].trim_start().starts_with('>') {
                    apply_source_edit(self, markdown_shortcuts::Edit { range: start..start, replacement: "> ".to_owned(), selection: caret + 2..caret + 2 });
                }
            }
            // Only a line with nothing written on it becomes a rule. The
            // caret goes to the line under it.
            QuickRun::Rule if source[start..end].trim().is_empty() => {
                let below = start + "---\n".len();
                apply_source_edit(self, markdown_shortcuts::Edit { range: start..end, replacement: "---\n".to_owned(), selection: below..below });
            }
            QuickRun::Rule => {}
            QuickRun::Code => { let _: () = msg_send![self, insertNoteCode: std::ptr::null::<AnyObject>()]; }
            QuickRun::Table => { let _: () = msg_send![self, insertNoteTable: std::ptr::null::<AnyObject>()]; }
            QuickRun::Diagram => {}
        }
        if let Some(undo) = &undo { undo.endUndoGrouping(); }
        self.breakUndoCoalescing();
        // The canvas opens once the note is as it stays.
        if run == QuickRun::Diagram {
            let _: () = msg_send![self, createNoteDiagram: std::ptr::null::<AnyObject>()];
        }
    }

    unsafe fn format_bar(&self) -> Option<Retained<FormatBar>> {
        self.subviews().into_iter().find_map(|view| view.downcast::<FormatBar>().ok())
    }

    /// The bar stands over selected words and is put away everywhere else:
    /// while the pointer is still selecting, in the source view, over code,
    /// and while blocks are selected.
    unsafe fn format_bar_follow(&self, selecting: bool) {
        let existing = self.format_bar();
        let put_away = |bar: Option<Retained<FormatBar>>| {
            if let Some(bar) = bar.filter(|bar| !bar.isHidden()) {
                bar.setHidden(true);
            }
        };
        let selection: NSRange = msg_send![self, selectedRange];
        let marked: bool = msg_send![self, hasMarkedText];
        let shown = !selecting && !marked && selection.length > 0 && self.selectedRanges().count() == 1
            && self.isEditable() && !self.raw() && editor_focused(self)
            && self.ivars().selected_blocks.borrow().1.is_empty();
        let Some(window) = self.window().filter(|_| shown) else { return put_away(existing) };
        let model = self.document_model();
        let _guard = DocumentModelGuard::push(model.clone());
        let source = &*model.source;
        let bytes = model.offsets.byte_for_utf16(selection.location)..model.offsets.byte_for_utf16(selection.location + selection.length);
        let fixed = model.ast().spans.iter().any(|span| matches!(span.treatment, Treatment::CodeBlock | Treatment::Table) && span.bytes.start < bytes.end && bytes.start < span.bytes.end);
        if fixed || source[bytes].trim().is_empty() {
            return put_away(existing);
        }
        let rect_at = |location: usize| -> Option<NSRect> {
            let screen: NSRect = msg_send![self, firstRectForCharacterRange: NSRange::new(location, 0), actualRange: std::ptr::null_mut::<NSRange>()];
            (screen.size.height > 0.0).then(|| self.convertRect_fromView(window.convertRectFromScreen(screen), None))
        };
        let end = self.string().rangeOfComposedCharacterSequenceAtIndex(selection.location + selection.length - 1);
        let (Some(first), Some(last)) = (rect_at(selection.location), rect_at(end.location)) else { return put_away(existing) };
        let Some(frame) = format_bar_frame(self.visibleRect(), first, last) else { return put_away(existing) };
        let bar = existing.unwrap_or_else(|| FormatBar::new(self));
        bar.show_at(frame);
        self.addSubview(&bar);
    }

    /// A button of the bar: the format its shortcut gives.
    unsafe fn format_from_bar(&self, sender: Option<&AnyObject>) {
        let Some(sender) = sender else { return };
        let tag: isize = msg_send![sender, tag];
        let kind = match tag {
            0 => Treatment::Bold,
            1 => Treatment::Italic,
            2 => Treatment::Underline,
            3 => Treatment::Strike,
            4 => Treatment::Code,
            5 => Treatment::Highlight,
            _ => {
                add_link(self);
                return;
            }
        };
        apply_inline_format(self, kind);
        self.format_bar_follow(false);
    }
}
