//! Regression checks for the Markdown writing audit of 2026-11-28
//! (app/qa/runs/markdown-writing-audit-2026-11-28.md). Drives the real editor
//! in a window that is never shown. Every check asserts; IDs are the audit's.
//! cargo run --manifest-path app/ui/Cargo.toml --example markdown-writing-smoke
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/scrollbar.rs"]
#[allow(dead_code)]
mod scrollbar;
#[path = "../src/font.rs"]
#[allow(dead_code)]
mod font;
#[path = "../src/editor.rs"]
#[allow(dead_code)]
mod editor;
#[path = "../src/pdf_annotations.rs"]
#[allow(dead_code)]
mod pdf_annotations;
#[path = "../src/pdf_save.rs"]
#[allow(dead_code)]
mod pdf_save;
#[path = "../src/pdf_session.rs"]
#[allow(dead_code)]
mod pdf_session;
use objc2::{class, define_class, msg_send, rc::Retained, runtime::{AnyObject, NSObject, Sel}, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
use std::sync::atomic::{AtomicUsize, Ordering};

define_class!(
    // What a drag tells its destination: the pasteboard and the pointer.
    #[unsafe(super(NSObject))]
    #[name = "StologySmokeDrag"]
    #[ivars = (Retained<NSPasteboard>, NSPoint)]
    struct Drag;
    impl Drag {
        #[unsafe(method(draggingPasteboard))]
        fn board(&self) -> *mut NSPasteboard { Retained::autorelease_return(self.ivars().0.clone()) }
        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint { self.ivars().1 }
    }
);

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterFontsForURL(font_url: *const AnyObject, scope: u32, error: *mut *const AnyObject) -> bool;
}

/// Panics the editor's guard stopped. A check that passes while one of these
/// was swallowed has not passed.
static PANICS: AtomicUsize = AtomicUsize::new(0);

struct H {
    text: Retained<NSTextView>,
    window: Retained<NSWindow>,
    /// A folder that holds `pixel.png`, for notes with a picture.
    pictures: std::path::PathBuf,
}

fn u16len(s: &str) -> usize { s.encode_utf16().count() }
fn u16pos(source: &str, needle: &str) -> usize {
    u16len(&source[..source.find(needle).unwrap_or_else(|| panic!("{needle:?} not in {source:?}"))])
}
fn u16end(source: &str, needle: &str) -> usize { u16pos(source, needle) + u16len(needle) }
const NULL: *const AnyObject = std::ptr::null();

/// A mouse event at this moment. AppKit sorts what waits in the queue by
/// time: a release stamped zero is thrown out as stale when the text view
/// first waits to see whether a press on selected text becomes a drag.
unsafe fn mouse(h: &H, kind: NSEventType, at: NSPoint, flags: NSEventModifierFlags) -> Retained<NSEvent> {
    let process: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo];
    let now: f64 = msg_send![&*process, systemUptime];
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, at, flags, now, h.window.windowNumber(), None, 0, 1, 1.0,
    ).unwrap()
}
/// A click at a point of the note. A text view tracks its own clicks and
/// reads the release from the queue.
unsafe fn click(h: &H, point: NSPoint) {
    pointer(h, point, point, NSEventModifierFlags::empty());
}
unsafe fn pointer(h: &H, from: NSPoint, to: NSPoint, flags: NSEventModifierFlags) {
    let press = mouse(h, NSEventType::LeftMouseDown, h.text.convertPoint_toView(from, None), flags);
    let at = h.text.convertPoint_toView(to, None);
    let drag = mouse(h, NSEventType::LeftMouseDragged, at, flags);
    let release = mouse(h, NSEventType::LeftMouseUp, at, flags);
    h.window.discardEventsMatchingMask_beforeEvent(NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDragged, None);
    h.window.postEvent_atStart(&release, true);
    if from != to {
        h.window.postEvent_atStart(&drag, true);
    }
    let _: () = msg_send![&*h.text, mouseDown: &*press];
    let _: () = msg_send![&*h.text, mouseUp: &*release];
}
/// Where characters of the note are drawn, in the note's own coordinates.
unsafe fn rect_of(h: &H, location: usize, length: usize) -> NSRect {
    let screen: NSRect = msg_send![&*h.text, firstRectForCharacterRange: NSRange::new(location, length), actualRange: std::ptr::null_mut::<NSRange>()];
    h.text.convertRect_fromView(h.window.convertRectFromScreen(screen), None)
}
/// `show` for a note with pictures: links to `pixel.png` are drawn.
unsafe fn show_with_pictures(h: &H, source: &str, caret: usize) {
    h.window.makeFirstResponder(Some(&*h.text));
    h.text.setString(&NSString::from_str(source));
    let _: () = msg_send![&*undo_manager(h), removeAllActions];
    h.text.setSelectedRange(NSRange::new(caret, 0));
    editor::style_with_base(&h.text, Some(&h.pictures));
    editor::take_restyled_lines();
}

unsafe fn undo_manager(h: &H) -> Retained<AnyObject> { msg_send![&*h.text, undoManager] }
unsafe fn undo(h: &H) {
    let _: () = msg_send![&*undo_manager(h), undo];
    spin(0.05);
}
/// Put a note in the editor the way opening a document does.
unsafe fn show(h: &H, source: &str, caret: usize) {
    h.window.makeFirstResponder(Some(&*h.text));
    h.text.setString(&NSString::from_str(source));
    let _: () = msg_send![&*undo_manager(h), removeAllActions];
    h.text.setSelectedRange(NSRange::new(caret, 0));
    editor::style(&h.text);
    editor::take_restyled_lines();
}
unsafe fn string(h: &H) -> String { h.text.string().to_string() }
unsafe fn selection(h: &H) -> NSRange { msg_send![&*h.text, selectedRange] }
unsafe fn select(h: &H, location: usize, length: usize) { h.text.setSelectedRange(NSRange::new(location, length)); }
unsafe fn insert(h: &H, value: &str) {
    let range = selection(h);
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(value), replacementRange:range];
}
unsafe fn cmd(h: &H, s: Sel) { let _: () = msg_send![&*h.text, doCommandBySelector: s]; }
unsafe fn spin(seconds: f64) {
    let rl: Retained<AnyObject> = msg_send![class!(NSRunLoop), currentRunLoop];
    let date: Retained<AnyObject> = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: seconds];
    let _: () = msg_send![&*rl, runUntilDate: &*date];
}
/// Each character through `insertText:`, Enter and Tab through their commands.
unsafe fn type_keys(h: &H, keys: &str) {
    for ch in keys.chars() {
        match ch {
            '\n' => cmd(h, sel!(insertNewline:)),
            '\t' => cmd(h, sel!(insertTab:)),
            _ => insert(h, &ch.to_string()),
        }
        spin(0.001);
    }
}
/// One syllable through an input method: each step marked, the last committed.
unsafe fn compose(h: &H, steps: &[&str]) {
    let composing = NSRange::new(isize::MAX as usize, 0);
    for step in steps {
        let _: () = msg_send![&*h.text, setMarkedText:&*NSString::from_str(step), selectedRange:NSRange::new(u16len(step), 0), replacementRange:composing];
        spin(0.001);
    }
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(steps[steps.len() - 1]), replacementRange:composing];
    spin(0.001);
}
unsafe fn key_event(h: &H, code: u16, characters: &str, flags: NSEventModifierFlags) -> Retained<NSEvent> {
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::new(0.0, 0.0), flags, 0.0, h.window.windowNumber(), None,
        &NSString::from_str(characters), &NSString::from_str(characters), false, code,
    ).unwrap()
}
unsafe fn key_equivalent(h: &H, code: u16, flags: NSEventModifierFlags) -> bool {
    h.text.performKeyEquivalent(&key_event(h, code, "", flags))
}
unsafe fn font_size_at(h: &H, index: usize) -> f64 {
    let storage = h.text.textStorage().unwrap();
    let font: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSFontAttributeName, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()];
    font.map_or(0.0, |font| msg_send![&*font, pointSize])
}
unsafe fn struck_at(h: &H, index: usize) -> bool {
    let storage = h.text.textStorage().unwrap();
    let strike: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSStrikethroughStyleAttributeName, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()];
    strike.is_some()
}
unsafe fn grids(h: &H) -> Vec<Retained<NSView>> {
    h.text.subviews().into_iter().filter(|view| view.isKindOfClass(class!(StologyInlineMarkdownTable))).collect()
}
/// The one table of the note, with every cell selected and the keyboard on it.
unsafe fn grid_with_all_cells(h: &H) -> Retained<NSView> {
    editor::style_if_changed(&h.text, None);
    let grid = grids(h).pop().expect("the note shows a table");
    assert!(h.window.makeFirstResponder(Some(&grid)));
    let _: () = msg_send![&*grid, selectAll: NULL];
    grid
}
unsafe fn field_editor(h: &H) -> Retained<NSTextView> {
    h.window.firstResponder().and_then(|responder| responder.downcast::<NSTextView>().ok()).expect("a cell editor has the keyboard")
}

/// X-1. A single tilde marks a range. It is shown as typed, and no key near
/// it panics.
unsafe fn single_tilde(h: &H) {
    for source in ["월~금 9시~18시", "약 ~10분~ 걸림", "1~3주차: 개요, 4~6주차: 심화", "오전 9시~오후 6시, 월~금", "안녕~ 반가워~", "가격 10~20만원, 기간 1~2주"] {
        show(h, source, 0);
        for index in 0..u16len(source) {
            assert!(font_size_at(h, index) > 1.0 && !struck_at(h, index), "{source:?}: character {index} is hidden or struck");
        }
        for step in 1..=u16len(source) {
            cmd(h, sel!(moveRight:));
            assert_eq!(selection(h).location, step, "Right in {source:?}");
        }
        for step in (0..u16len(source)).rev() {
            cmd(h, sel!(moveLeft:));
            assert_eq!(selection(h).location, step, "Left in {source:?}");
        }
    }
    let struck = "~~취소~~ 뒤";
    show(h, struck, 0);
    assert!(font_size_at(h, 0) < 1.0 && font_size_at(h, 1) < 1.0, "`~~` is hidden");
    assert!(struck_at(h, 2) && !struck_at(h, 7), "`~~` strikes what it wraps");
    for (source, caret, expected) in [
        ("1~2장, 4~6장", 2, "12장, 4~6장"),
        ("1~2장, 4~6장", u16pos("1~2장, 4~6장", "~6"), "1~2장, ~6장"),
        ("메모 ~가나다~ 끝", u16end("메모 ~가나다~ 끝", "다~"), "메모 ~가나다 끝"),
        ("약 ~10분~ 걸림", u16end("약 ~10분~ 걸림", "분"), "약 ~10~ 걸림"),
    ] {
        show(h, source, caret);
        cmd(h, sel!(deleteBackward:));
        assert_eq!(string(h), expected, "Backspace at {caret} in {source:?}");
    }
    for (typed, expected) in [("월~금 9시~", "월~금 9시"), ("약 ~10분~", "약 ~10분")] {
        show(h, "", 0);
        type_keys(h, typed);
        cmd(h, sel!(deleteBackward:));
        assert_eq!(string(h), expected, "typing {typed:?} then Backspace");
    }
    let source = "메모 ~가나다~ 끝";
    show(h, source, u16pos(source, "가"));
    insert(h, "X");
    assert_eq!(string(h), "메모 ~X가나다~ 끝");
    // Cmd+Shift+S on text between single tildes must not panic either.
    let source = "월~금 9시~18시";
    show(h, source, 0);
    select(h, 2, 1);
    key_equivalent(h, 1, NSEventModifierFlags::Command | NSEventModifierFlags::Shift);
}

/// P-1. Typing changes at most the affected lines, also after switching notes.
unsafe fn restyled_lines(h: &H) {
    let note: String = (0..200).map(|i| format!("{}번째 줄입니다. 본문 문장을 조금 길게 적어 둔다.\n", i + 1)).collect::<String>() + "마지막 줄";
    show(h, &note, u16len(&note));
    insert(h, "가");
    let first = editor::take_restyled_lines();
    assert!(string(h).ends_with("마지막 줄가"));
    assert_eq!(font_at(h, u16len(&note)), font_at(h, u16len(&note) - 1));
    let other = note.replace("번째", "번");
    show(h, &other, u16len(&other));
    insert(h, "가");
    let over = editor::take_restyled_lines();
    insert(h, "나");
    let next = editor::take_restyled_lines();
    select(h, 0, 0);
    editor::style_if_changed(&h.text, None);
    let moved = editor::take_restyled_lines();
    assert!(first <= 2 && over <= 2 && next <= 2 && moved <= 2, "of 201 lines a key re-applied {first}, then {over} and {next} in a note opened over it; a caret move {moved}");
    println!("    lines re-applied of 201: first key {first}, in a note opened over another {over} then {next}, caret move {moved}");
    // Deleting at a line end leaves the other lines alone.
    let small = "첫 줄입니다\n둘째 줄입니다\n셋째 줄입니다\n넷째 줄입니다";
    show(h, small, u16end(small, "첫 줄입니다"));
    cmd(h, sel!(deleteBackward:));
    editor::take_restyled_lines();
    select(h, u16len(&string(h)), 0);
    editor::style_if_changed(&h.text, None);
    let moved = editor::take_restyled_lines();
    insert(h, "가");
    let typed = editor::take_restyled_lines();
    assert!(moved <= 1 && typed <= 2, "after Backspace at a line end a caret move re-applied {moved} lines and a key {typed}");
}

/// E-1. Tab over a selection moves list items and code lines and keeps the
/// selection. It never replaces the selected text with a tab.
unsafe fn selection_tab(h: &H) {
    for (source, indented) in [
        ("- 가\n- 나\n- 다", "- 가\n  - 나\n  - 다"),
        // Under `1.` the text begins three columns in, and the items that
        // went in count from one.
        ("1. 가\n2. 나\n3. 다", "1. 가\n   1. 나\n   2. 다"),
        ("- [ ] 가\n- [ ] 나\n- [ ] 다", "- [ ] 가\n  - [ ] 나\n  - [ ] 다"),
        ("```text\nlet a = 1;\nlet b = 2;\n```", "```text\n  let a = 1;\n  let b = 2;\n```"),
        ("문단 하나\n문단 둘", "문단 하나\n문단 둘"),
    ] {
        let from = u16pos(source, "\n") + 1;
        show(h, source, 0);
        select(h, from, u16len(source) - from);
        cmd(h, sel!(insertTab:));
        assert_eq!(string(h), indented, "Tab over a selection in {source:?}");
        assert!(selection(h).length > 0, "Tab dropped the selection in {source:?}");
        cmd(h, sel!(insertBacktab:));
        assert_eq!(string(h), source, "Shift+Tab after Tab in {source:?}");
        assert!(selection(h).length > 0, "Shift+Tab dropped the selection in {source:?}");
    }
}

/// S-1 and D-9. Cmd+I on bold text adds italic, and the note's shortcuts act
/// only while the note has the keyboard.
unsafe fn format_shortcuts(h: &H) {
    let command = NSEventModifierFlags::Command;
    show(h, "**굵게**", 0);
    select(h, 2, 2);
    assert!(key_equivalent(h, 34, command));
    assert_eq!(string(h), "***굵게***", "Cmd+I on bold text");
    assert!(key_equivalent(h, 34, command));
    assert_eq!(string(h), "**굵게**", "Cmd+I again");
    show(h, "가나다", 0);
    select(h, 0, 3);
    h.window.makeFirstResponder(None);
    assert!(!key_equivalent(h, 11, command), "Cmd+B was taken while the note had no keyboard");
    assert_eq!(string(h), "가나다");
    h.window.makeFirstResponder(Some(&*h.text));
}

/// S-2 to S-12. The format shortcuts on the selections of the audit: each
/// does what it says, or says on the status line why it does nothing.
unsafe fn format_selections(h: &H) {
    let (command, option) = (NSEventModifierFlags::Command, NSEventModifierFlags::Option);
    let pressed = |source: &str, selected: &str, code: u16, flags: NSEventModifierFlags| -> String {
        show(h, source, 0);
        select(h, u16pos(source, selected), u16len(selected));
        assert!(key_equivalent(h, code, flags), "key {code} on {source:?}");
        string(h)
    };
    assert_eq!(pressed("가 나다 라", " 나다 ", 11, command), "가 **나다** 라", "S-2");
    assert_eq!(pressed("중요(필수)는 꼭", "중요(필수)", 11, command), "<b>중요(필수)</b>는 꼭", "S-3");
    editor::style_if_changed(&h.text, None);
    assert!(font_size_at(h, 1) < 1.0 && font_at(h, 3).contains("Bold") && !font_at(h, 13).contains("Bold"),
        "S-3 the tags hide and their text is bold: {} / {} / {}", font_at(h, 1), font_at(h, 3), font_at(h, 13));
    assert!(key_equivalent(h, 11, command));
    assert_eq!(string(h), "중요(필수)는 꼭", "S-3 the same shortcut takes the tags off");
    assert_eq!(pressed("첫 줄\n둘째 줄", "첫 줄\n", 11, command), "**첫 줄**\n둘째 줄", "S-4");
    assert_eq!(pressed("- 하나\n## 둘", "- 하나\n## 둘", 11, command), "- **하나**\n## **둘**", "S-5");
    assert!(key_equivalent(h, 11, command));
    assert_eq!(string(h), "- 하나\n## 둘", "S-5 again takes it off every line");
    assert_eq!(pressed("앞 `코드` 뒤", "앞 `코드` 뒤", 11, command), "**앞 `코드` 뒤**", "S-6");
    assert_eq!(pressed("<u>가나다</u>", "나", 32, command), "<u>가</u>나<u>다</u>", "S-8");
    // S-7. With only a caret the format waits for what is typed next, by
    // the keyboard or through an input method, and typing goes on in it.
    show(h, "앞 ", 2);
    assert!(key_equivalent(h, 11, command));
    assert!(editor::take_notice().is_some_and(|said| said.contains("굵게")), "S-7 the status line says the format is on");
    insert(h, "가");
    assert_eq!((string(h).as_str(), selection(h).location), ("앞 **가**", 5), "S-7 typed text");
    insert(h, "나");
    assert_eq!(string(h), "앞 **가나**", "S-7 typing goes on inside the marks");
    show(h, "앞 ", 2);
    assert!(key_equivalent(h, 11, command));
    mark(h, "ㄱ");
    assert!(font_at(h, 2).contains("Bold"), "S-7 a syllable being composed shows the format: {}", font_at(h, 2));
    commit(h, "가");
    mark(h, "ㄴ");
    commit(h, "나");
    assert_eq!(string(h), "앞 **가나**", "S-7 through an input method");
    show(h, "앞 ", 2);
    assert!(key_equivalent(h, 11, command));
    select(h, 0, 0);
    insert(h, "가");
    assert_eq!(string(h), "가앞 ", "S-7 the format does not follow the caret elsewhere");
    // S-9 to S-12. Block shortcuts.
    assert_eq!(pressed("가\n\n나", "가\n\n나", 23, command | option), "- 가\n\n- 나", "S-9");
    show(h, "앞 `코드` 뒤", u16pos("앞 `코드` 뒤", "드"));
    assert!(key_equivalent(h, 18, command | option));
    assert_eq!(string(h), "# 앞 `코드` 뒤", "S-10 a heading from inside inline code");
    assert_eq!(pressed("- name: a\n# 설명", "- name: a\n# 설명", 28, command | option), "```text\n- name: a\n# 설명\n```", "S-11");
    let code = "```rust\nlet a = 1;\n```\n뒤";
    show(h, code, u16pos(code, "let"));
    assert!(key_equivalent(h, 29, command | option));
    assert_eq!(string(h), "let a = 1;\n뒤", "S-12 a code block made paragraphs");
    show(h, "## 제목", 4);
    assert!(key_equivalent(h, 19, command | option));
    assert_eq!(string(h), "제목", "S-12 the same heading shortcut takes the heading off");
    // A shortcut that cannot act leaves the note alone and says why.
    let _ = editor::take_notice();
    assert_eq!(pressed(code, "let a", 11, command), code);
    assert!(editor::take_notice().is_some(), "a refused shortcut says why");
    assert_eq!(pressed(code, "let a", 18, command | option), code);
    assert!(editor::take_notice().is_some(), "a refused block shortcut says why");
}

/// A-3, L-1, L-2. A numbered list starts with `1.`; the lists a key changes
/// keep their count, and an item goes in under the text of the one above.
unsafe fn numbered_lists(h: &H) {
    let source = "2025. 11. 28. 회의록";
    show(h, source, u16len(source));
    type_keys(h, "\n다음");
    assert_eq!(string(h), "2025. 11. 28. 회의록\n다음", "A-3 a date is no list");
    show(h, "1. a\n2. b", 4);
    type_keys(h, "\n새");
    assert_eq!(string(h), "1. a\n2. 새\n3. b", "L-1 an item written in the middle");
    let source = "1. a\n2. b\n3. c";
    show(h, source, u16end(source, "2. b"));
    type_keys(h, "\t");
    assert_eq!(string(h), "1. a\n   1. b\n2. c", "L-2 an item under another starts at one");
    cmd(h, sel!(insertBacktab:));
    assert_eq!(string(h), source, "L-2 and comes back out");
}

/// T-1. While cells are selected no key reaches the note body. Typing opens
/// the cell, Delete empties it, Escape cancels an edit.
unsafe fn table_keys(h: &H) {
    let plain = NSEventModifierFlags::empty();
    let source = "앞\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n";
    show(h, source, u16len(source));
    let grid = grids(h).pop().expect("the note shows a table");
    assert!(h.window.makeFirstResponder(Some(&grid)));
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 0, "a", plain)];
    assert_eq!(string(h), source, "a key pressed on a table without a selected cell changed the note");

    let grid = grid_with_all_cells(h);
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 51, "\u{7f}", plain)];
    assert_eq!(string(h), "앞\n\n|  |  |\n| - | - |\n|  |  |\n\n", "Backspace empties the selected cells");
    assert_eq!(grids(h).len(), 1, "the emptied table is still a table");
    undo(h);
    assert_eq!(string(h), source, "emptying cells is one undo step");

    let grid = grid_with_all_cells(h);
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 7, "x", plain)];
    assert!(editor::table_cell_is_editing(&h.text), "typing on a selected cell did not open it");
    let field = field_editor(h);
    assert_eq!(field.string().to_string(), "x", "the typed character replaces the cell");
    h.window.makeFirstResponder(Some(&*h.text));
    let typed = source.replace("| a |", "| x |");
    assert_eq!(string(h), typed, "the note body received the key");

    let grid = grid_with_all_cells(h);
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 36, "\r", plain)];
    let field = field_editor(h);
    let _: () = msg_send![&*field, insertText:&*NSString::from_str("yz"), replacementRange:NSRange::new(usize::MAX, 0)];
    assert_eq!(field.string().to_string(), "xyz", "Return opens the cell with the caret at its end");
    let _: () = msg_send![&*field, doCommandBySelector: sel!(cancelOperation:)];
    assert!(!editor::table_cell_is_editing(&h.text), "Escape left the cell editor open");
    assert_eq!(string(h), typed, "Escape kept what was typed in the cell");
    h.window.makeFirstResponder(Some(&*h.text));
    assert_eq!(string(h), typed);
}

/// U-1. Undo follows the writing: Enter, the end of a sentence and a pause
/// each start a new step, also while an input method composes.
unsafe fn undo_steps(h: &H) {
    show(h, "", 0);
    type_keys(h, "첫 문장. 둘째 문장.\n다음 문단");
    undo(h);
    assert_eq!(string(h), "첫 문장. 둘째 문장.", "Enter starts an undo step");
    undo(h);
    assert_eq!(string(h), "첫 문장. ", "the end of a sentence starts an undo step");
    undo(h);
    assert_eq!(string(h), "");

    show(h, "", 0);
    type_keys(h, "가나");
    spin(0.7);
    type_keys(h, "다라");
    undo(h);
    assert_eq!(string(h), "가나", "typing after a pause is its own undo step");

    show(h, "", 0);
    compose(h, &["ㅎ", "하", "한"]);
    compose(h, &["ㄱ", "그", "글"]);
    spin(0.7);
    compose(h, &["ㅇ", "이"]);
    assert_eq!(string(h), "한글이");
    undo(h);
    assert_eq!(string(h), "한글", "a composed syllable after a pause is its own undo step");
}

/// D-6. Text that changed in the note's file comes into the editor as one
/// undoable edit, and the caret stays with the text it was in.
unsafe fn outside_change(h: &H) {
    let source = "첫 줄\n둘째 줄\n셋째 줄";
    show(h, source, u16len(source));
    insert(h, "!");
    spin(0.001);
    let merged = "첫 줄\n바깥에서 고친 줄\n셋째 줄!";
    editor::replace_document(&h.text, merged);
    assert_eq!(string(h), merged);
    assert_eq!(selection(h).location, u16len(merged), "the caret stays at the end of the note");
    undo(h);
    assert_eq!(string(h), "첫 줄\n둘째 줄\n셋째 줄!", "taking in an outside change is one undo step");
    undo(h);
    assert_eq!(string(h), source);
    // An outside change that cuts through hidden syntax comes in as it is
    // written. Were it refused, the next save would put the old text back
    // over the file.
    let source = "앞 **굵게** 뒤\n\n```\ncode\n```\n";
    show(h, source, 0);
    let outside = "앞 **굵은 글** 뒤\n\n```rust\ncode\n```\n";
    editor::replace_document(&h.text, outside);
    assert_eq!(string(h), outside, "D-1 an outside change inside marks and on a fence line was refused");
}

/// C-1 and K-10. No key and no click leaves the caret in hidden syntax. What
/// is typed next lands in the text, and the syntax stays whole.
unsafe fn caret_out_of_hidden_syntax(h: &H) {
    // Cmd+Left, Cmd+Up and their kin on a line that has a prefix.
    for (source, typed) in [("# 제목", "# X제목"), ("- 항목", "- X항목"), ("> 인용", "> X인용"), ("1. 항목", "1. X항목"), ("- [ ] 할 일", "- [ ] X할 일")] {
        for command in [sel!(moveToLeftEndOfLine:), sel!(moveToBeginningOfLine:), sel!(moveToBeginningOfParagraph:), sel!(moveToBeginningOfDocument:)] {
            show(h, source, u16len(source));
            cmd(h, command);
            insert(h, "X");
            assert_eq!(string(h), typed, "{command:?} in {source:?}");
        }
    }
    // Ctrl+B and Ctrl+F stop where the arrows stop.
    show(h, "# 제목", 4);
    for expected in [3, 2, 2] {
        cmd(h, sel!(moveBackward:));
        assert_eq!(selection(h).location, expected, "Ctrl+B in a heading");
    }
    cmd(h, sel!(moveForward:));
    assert_eq!(selection(h).location, 3, "Ctrl+F in a heading");
    // Option+Right walks a link by the words of its text, never into its address.
    let link = "앞 [링크 글자](https://example.com/a/b?c=d) 뒤";
    let address = u16pos(link, "](") + 1..u16end(link, "c=d)");
    show(h, link, 0);
    for _ in 0..8 {
        cmd(h, sel!(moveWordRight:));
        let at = selection(h).location;
        assert!(!address.contains(&at), "Option+Right stopped at {at}, in the address of the link");
    }
    show(h, link, u16pos(link, "["));
    cmd(h, sel!(moveWordRight:));
    insert(h, "X");
    assert!(string(h).contains("](https://example.com/a/b?c=d)"), "typing after Option+Right: {:?}", string(h));
    // Down and Right from the last line of a code block.
    for (below, typed) in [("## 제목", "## x제목"), ("- 항목", "- x항목"), ("```\n둘째\n```", "```\nx둘째\n```")] {
        for command in [sel!(moveDown:), sel!(moveRight:)] {
            let source = format!("```\ncode\n```\n{below}");
            show(h, &source, u16end(&source, "code"));
            cmd(h, command);
            insert(h, "x");
            assert_eq!(string(h), format!("```\ncode\n```\n{typed}"), "{command:?} from a code block onto {below:?}");
        }
    }
    // K-10. A code block that ends the note is left downwards, and what is
    // typed below it is text.
    let source = "앞\n```\ncode\n```";
    for command in [sel!(moveDown:), sel!(moveRight:)] {
        show(h, source, u16end(source, "code"));
        cmd(h, command);
        insert(h, "가");
        assert_eq!(string(h), "앞\n```\ncode\n```\n가", "{command:?} out of a code block that ends the note");
    }
    // A click right behind link text or underlined text stays out of what
    // is hidden there.
    for (source, last, hidden) in [("[문서](notes/a.md) 뒤", "서", "](notes/a.md)"), ("<u>밑줄</u> 뒤", "줄", "</u>")] {
        show(h, source, 0);
        let glyph = rect_of(h, u16pos(source, last), 1);
        for behind in [0.6, 3.0] {
            click(h, NSPoint::new(glyph.origin.x + glyph.size.width + behind, glyph.origin.y + glyph.size.height / 2.0));
            let at = selection(h).location;
            // Behind the text, and at an end of what is hidden or beyond it.
            assert!(at == u16end(source, last) || at >= u16end(source, hidden), "a click {behind}pt behind {last:?} put the caret at {at}, in {hidden:?}");
        }
        insert(h, "X");
        assert!(string(h).contains(hidden), "typing after the click broke {hidden:?}: {:?}", string(h));
    }
}

/// C-2 and C-3. One key is one visible character, also while selecting, and
/// the caret leaves formatted text at the end of a line.
unsafe fn marks_cost_no_keys(h: &H) {
    let link = "앞 [링크](https://example.com/a/b) 뒤";
    let (text_end, link_end) = (u16end(link, "링크"), u16end(link, "a/b)"));
    show(h, link, text_end);
    cmd(h, sel!(moveRightAndModifySelection:));
    let extended = selection(h);
    assert_eq!((extended.location, extended.length), (text_end, link_end + 1 - text_end), "Shift+Right at the end of link text");
    cmd(h, sel!(moveLeftAndModifySelection:));
    let back = selection(h);
    assert_eq!((back.location, back.length), (text_end, 0), "Shift+Left gives it back in one key");
    // Right at the end of link text passes one visible character like any
    // other key: the address behind the text costs nothing.
    show(h, link, text_end);
    cmd(h, sel!(moveRight:));
    assert_eq!(selection(h).location, link_end + 1, "Right at the end of link text");
    insert(h, "X");
    assert_eq!(string(h), "앞 [링크](https://example.com/a/b) X뒤");
    let bold = "**굵게** 뒤";
    show(h, bold, 4);
    cmd(h, sel!(moveRightAndModifySelection:));
    let extended = selection(h);
    assert_eq!((extended.location, extended.length), (4, 3), "Shift+Right at the end of bold text");
    show(h, "**굵게**", 4);
    cmd(h, sel!(moveRight:));
    assert_eq!(selection(h).location, 6, "Right at the end of bold text that ends its line");
    insert(h, "가");
    assert_eq!(string(h), "**굵게**가");
    show(h, bold, 7);
    cmd(h, sel!(moveLeft:));
    assert_eq!(selection(h).location, 6, "Left stops right behind the closing marks");
    insert(h, "X");
    assert_eq!(string(h), "**굵게**X 뒤");
}

/// C-4. Arrows step over a table whole, and its source is never shown.
unsafe fn table_stepped_over(h: &H) {
    let source = "위\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n아래";
    let (above, below) = (2, u16pos(source, "아래"));
    for (from, command, to) in [
        (below, sel!(moveLeft:), above), (below, sel!(moveUp:), above), (below, sel!(moveBackward:), above),
        (above, sel!(moveRight:), below), (above, sel!(moveDown:), below), (above, sel!(moveForward:), below),
    ] {
        show(h, source, from);
        cmd(h, command);
        editor::style_if_changed(&h.text, None);
        assert_eq!(selection(h).location, to, "{command:?} from {from}");
        assert_eq!(grids(h).len(), 1, "{command:?} took the table out of its grid");
        assert!(font_size_at(h, u16pos(source, "| A")) < 1.0, "{command:?} showed the source of the table");
        assert_eq!(string(h), source);
    }
}

/// E-2. No delete key and no typing over a selection leaves hidden syntax
/// in part: a code block stays closed and no mark comes into view.
unsafe fn deletes_keep_syntax_whole(h: &H) {
    let code = "앞\n```\ncode\n```\n뒤 문단";
    let bold = "**굵게** 뒤";
    let link = "[링크](https://example.com)뒤";
    let table = "위\n| A |\n|---|\n| 1 |\n";
    let item = "가나 다라\n- 항목";
    let inner = "앞 **굵게** 뒤";
    for (source, at, length, command, expected) in [
        (code, u16end(code, "code"), 0, sel!(deleteForward:), code),
        (code, 1, 0, sel!(deleteForward:), code),
        (bold, 4, 0, sel!(deleteForward:), "**굵게**뒤"),
        (link, 3, 0, sel!(deleteForward:), "[링크](https://example.com)"),
        (table, 1, 0, sel!(deleteForward:), table),
        ("위\n# 제목", 1, 0, sel!(deleteForward:), "위제목"),
        (item, u16pos(item, "항목"), 0, sel!(deleteWordBackward:), "가나 다라\n항목"),
        (inner, u16end(inner, "굵게**"), 0, sel!(deleteWordBackward:), "앞  뒤"),
        (bold, 3, 0, sel!(deleteToEndOfParagraph:), "**굵**"),
        (bold, 3, 4, sel!(deleteBackward:), "**굵**뒤"),
    ] {
        show(h, source, at);
        select(h, at, length);
        cmd(h, command);
        assert_eq!(string(h), expected, "{command:?} at {at}+{length} in {source:?}");
    }
    // Typing over a triple-clicked last line of code keeps its line break.
    let source = "```\ncode\n```\n뒤";
    show(h, source, 4);
    select(h, 4, 5);
    insert(h, "x");
    assert_eq!(string(h), "```\nx\n```\n뒤", "typing over a selected line of code");
}

/// K-1 and K-5. A fence typed by hand closes the block it is in, and a new
/// line of code stays in the list item or the quote of its block.
unsafe fn typed_fences(h: &H) {
    show(h, "앞\n\n뒤 문단\n또 문단", 2);
    type_keys(h, "```\ncode\n```");
    let typed = string(h);
    assert_eq!(typed, "앞\n```\ncode\n```\n\n\n뒤 문단\n또 문단", "a closing fence typed by hand");
    assert_eq!(selection(h).location, u16pos(&typed, "\n뒤 문단"), "the caret leaves below the block");
    // Backspace right after the third backtick takes the new block back.
    show(h, "앞\n\n뒤 문단", 2);
    type_keys(h, "```");
    assert_eq!(string(h), "앞\n```\n\n```\n뒤 문단");
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "앞\n``\n뒤 문단", "Backspace right after the third backtick");
    // No other delete key takes the marks from a block that is closed.
    for command in [sel!(deleteWordBackward:), sel!(deleteToBeginningOfLine:)] {
        show(h, "앞\n\n뒤 문단", 2);
        type_keys(h, "```");
        cmd(h, command);
        assert_eq!(string(h), "앞\n```\n\n```\n뒤 문단", "{command:?} right after the third backtick");
    }
    // The language typed behind the marks, then Enter, as the shortcut says.
    show(h, "앞\n\n뒤 문단", 2);
    type_keys(h, "```rs\nlet a = 1;");
    assert_eq!(string(h), "앞\n```rs\nlet a = 1;\n```\n뒤 문단", "backticks, a language and Enter");
    for (source, line, typed, expected) in [
        ("- 항목\n  ```rust\n  let a = 1;\n  ```\n- 다음", "let a = 1;", "\nlet b = 2;", "- 항목\n  ```rust\n  let a = 1;\n  let b = 2;\n  ```\n- 다음"),
        ("1. 항목\n   ```\n   code\n   ```\n\n뒤", "code", "\nmore", "1. 항목\n   ```\n   code\n   more\n   ```\n\n뒤"),
        ("> ```\n> code\n> ```\n\n뒤", "code", "\nmore", "> ```\n> code\n> more\n> ```\n\n뒤"),
    ] {
        show(h, source, u16end(source, line));
        type_keys(h, typed);
        assert_eq!(string(h), expected, "Enter in code inside {source:?}");
    }
}

/// I-1 and I-3. A drawn picture is one block: Backspace below it takes it
/// whole, and no shortcut after Cmd+A deletes the text around it.
unsafe fn picture_blocks(h: &H) {
    let source = "위 글\n\n![이미지](pixel.png)\n\n아래 문단입니다";
    show_with_pictures(h, source, u16pos(source, "아래"));
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "위 글\n\n아래 문단입니다", "Backspace below a picture takes the picture");
    undo(h);
    assert_eq!(string(h), source, "one undo brings the picture back");
    let source = "위 글\n![이미지](pixel.png)\n\n아래";
    show_with_pictures(h, source, u16end(source, "위 글"));
    cmd(h, sel!(deleteForward:));
    assert_eq!(string(h), source, "fn+Delete above a picture");
    // I-3. After Cmd+A the text around the picture is formatted, range by
    // range, and the picture stays as it is.
    let source = "첫 줄\n![이미지](pixel.png)\n\n아래 필기\n둘째 필기";
    let (command, option) = (NSEventModifierFlags::Command, NSEventModifierFlags::Option);
    for (code, flags, expected) in [
        (18, command | option, "# 첫 줄\n![이미지](pixel.png)\n\n# 아래 필기\n# 둘째 필기"),
        (23, command | option, "- 첫 줄\n![이미지](pixel.png)\n\n- 아래 필기\n- 둘째 필기"),
        (11, command, "**첫 줄**\n![이미지](pixel.png)\n\n**아래 필기**\n**둘째 필기**"),
    ] {
        show_with_pictures(h, source, 0);
        cmd(h, sel!(selectAll:));
        key_equivalent(h, code, flags);
        assert_eq!(string(h), expected, "key {code} after Cmd+A");
    }
}

/// C-5. A click below a note that ends with ordinary text puts the caret at
/// its end and adds nothing. Only below a block that ends the note is the
/// clicked line written on.
unsafe fn click_below_note(h: &H) {
    let source = "| a |\n| - |\n| 1 |\n\n문단 하나\n둘째 문단";
    show(h, source, 0);
    let last = rect_of(h, u16len(source), 0);
    for _ in 0..2 {
        click(h, NSPoint::new(80.0, last.origin.y + last.size.height + 150.0));
        assert_eq!(string(h), source, "a click below the last line of text added lines");
        assert_eq!(selection(h).location, u16len(source), "the caret goes to the end of the note");
    }
    let source = "앞\n\n| a |\n| - |\n| 1 |";
    show(h, source, 0);
    let grid = grids(h).pop().expect("the note shows a table").frame();
    click(h, NSPoint::new(80.0, grid.origin.y + grid.size.height + 60.0));
    insert(h, "아래");
    let written = string(h);
    assert!(written.starts_with(source) && written.ends_with("\n아래"), "writing below a table that ends the note: {written:?}");
    editor::style_if_changed(&h.text, None);
    assert_eq!(grids(h).len(), 1, "the table is still a table: {written:?}");
}

/// Marked text as an input method leaves it: not committed yet.
unsafe fn mark(h: &H, step: &str) {
    let _: () = msg_send![&*h.text, setMarkedText:&*NSString::from_str(step), selectedRange:NSRange::new(u16len(step), 0), replacementRange:NSRange::new(isize::MAX as usize, 0)];
    spin(0.001);
}
unsafe fn commit(h: &H, text: &str) {
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(text), replacementRange:NSRange::new(isize::MAX as usize, 0)];
    spin(0.001);
}
unsafe fn font_at(h: &H, index: usize) -> String {
    let storage = h.text.textStorage().unwrap();
    let font: Option<Retained<NSFont>> = msg_send![&*storage, attribute:NSFontAttributeName, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()];
    font.map_or(String::new(), |font| format!("{} {}", font.fontName(), font.pointSize()))
}
unsafe fn caret_rect(h: &H) -> NSRect {
    rect_of(h, selection(h).location, 0)
}
fn same(a: f64, b: f64) -> bool { (a - b).abs() < 0.05 }

/// F-1 to F-11. Starting to write moves nothing: the caret stands where the
/// first character is drawn and is as tall as it, and a syllable an input
/// method is still composing has the look it keeps.
unsafe fn typing_feel(h: &H) {
    // F-1. The empty line after a paragraph.
    show(h, "가나다", 3);
    let text = rect_of(h, 0, 1);
    let line = text.size.height;
    type_keys(h, "\n");
    let caret = caret_rect(h);
    assert!(same(caret.size.height, line) && same(caret.origin.y, text.origin.y + line + 16.0), "F-1 caret {caret:?} below {text:?}");
    insert(h, "가");
    spin(0.01);
    let typed = rect_of(h, 4, 1);
    assert!(same(typed.origin.y, caret.origin.y) && same(typed.size.height, line), "F-1 typed {typed:?}, the caret was {caret:?}");

    // F-2. The blank line that parts two paragraphs has the caret of a line
    // of text, where the first character is drawn, and takes less room than
    // a written line: the room below a paragraph, which the lines below it
    // gain once the line is written on.
    let source = "첫 줄\n\n셋째 줄";
    let blank = u16end(source, "첫 줄\n");
    show(h, source, blank);
    let (above, caret, below) = (rect_of(h, 0, 1), caret_rect(h), rect_of(h, u16pos(source, "셋"), 1));
    assert!(same(caret.size.height, line), "F-2 caret on a blank line {caret:?}");
    assert!(same(caret.origin.y - above.origin.y, line + 16.0) && same(below.origin.y - caret.origin.y, line + 6.0), "F-2 a parting blank line: {above:?} {caret:?} {below:?}");
    mark(h, "ㄱ");
    assert!(same(rect_of(h, blank, 1).origin.y, caret.origin.y) && same(rect_of(h, blank + 2, 1).origin.y, below.origin.y), "F-2 composing moved a line");
    commit(h, "가");
    assert!(same(rect_of(h, blank, 1).origin.y, caret.origin.y) && same(rect_of(h, blank + 2, 1).origin.y, below.origin.y + 10.0), "F-2 committing moved the line, or the lines below by more than the room below a paragraph");
    // Enter and a first character in front of a parting line move nothing:
    // the new line takes the short row and the blank line below it a whole one.
    let source = "첫 줄\n\n셋째 줄";
    show(h, source, u16len("첫 줄"));
    type_keys(h, "\n");
    let (caret, below) = (caret_rect(h), rect_of(h, u16pos(&string(h), "셋"), 1));
    assert!(same(caret.origin.y - above.origin.y, line + 16.0) && same(below.origin.y - caret.origin.y, 2.0 * line + 22.0), "F-2 Enter in front of a blank line: {caret:?} {below:?}");
    mark(h, "ㄱ");
    commit(h, "가");
    let after = string(h);
    assert_eq!(after, "첫 줄\n가\n\n셋째 줄");
    assert!(same(rect_of(h, u16pos(&after, "가"), 1).origin.y, caret.origin.y) && same(rect_of(h, u16pos(&after, "셋"), 1).origin.y, below.origin.y), "F-2 the first character in front of a blank line moved a line");
    // A blank line below another one keeps its whole row.
    let source = "첫 줄\n\n\n넷째 줄";
    show(h, source, 0);
    let rows = [rect_of(h, 0, 1), rect_of(h, u16pos(source, "넷"), 1)];
    assert!(same(rows[1].origin.y - rows[0].origin.y, 3.0 * line + 38.0), "F-2 two blank lines: {rows:?}");

    // F-3. In front of a line of text.
    let source = "가나다\n라마바\n사아자";
    let (front, next) = (u16pos(source, "라"), u16pos(source, "사"));
    show(h, source, front);
    let (here, below) = (rect_of(h, front, 1), rect_of(h, next, 1));
    mark(h, "ㄱ");
    assert!(same(rect_of(h, front, 1).origin.y, here.origin.y) && same(rect_of(h, next + 1, 1).origin.y, below.origin.y), "F-3 composing in front of a line moved the lines below");
    commit(h, "가");

    // F-4, F-7. A syllable being composed has the look of the text it joins.
    for (source, inner) in [("앞 **굵게** 뒤", "굵"), ("앞 `code` 뒤", "cod"), ("본문\n# 제목", "제")] {
        let at = u16end(source, inner);
        show(h, source, 0);
        select(h, at, 0);
        let neighbour = font_at(h, at - 1);
        mark(h, "ㄱ");
        let composing = font_at(h, at);
        commit(h, "가");
        assert_eq!(composing, neighbour, "F-4 composing in {source:?}");
        assert_eq!(font_at(h, at), neighbour, "F-4 committed in {source:?}");
    }
    let source = "앞 ~~취소~~ 뒤";
    let at = u16end(source, "취");
    show(h, source, at);
    mark(h, "ㄱ");
    assert!(struck_at(h, at), "F-4 a syllable composed inside struck text is struck");
    commit(h, "가");

    // F-5. Below a table that ends the note.
    let source = "| A |\n| - |\n| 1 |\n\n";
    let end = u16len(source);
    show(h, source, end);
    mark(h, "ㄱ");
    let composing = rect_of(h, end, 1);
    commit(h, "가");
    let committed = rect_of(h, end, 1);
    let grid = grids(h).pop().expect("the note shows a table").frame();
    assert!(same(composing.origin.y, committed.origin.y), "F-5 composing {composing:?}, committed {committed:?}");
    assert!(composing.origin.y >= grid.origin.y + grid.size.height - 0.5, "F-5 the syllable is drawn over the table: {composing:?}, table {grid:?}");

    // F-6. From a heading down to the empty last line.
    let source = "# 제목\n";
    let end = u16len(source);
    show(h, source, 3);
    cmd(h, sel!(moveDown:));
    assert_eq!(selection(h), NSRange::new(end, 0));
    let caret = caret_rect(h);
    assert!(same(caret.size.height, line), "F-6 the caret below a heading is that of the heading: {caret:?}");
    mark(h, "ㄱ");
    assert_eq!(font_size_at(h, end), 16.0, "F-6 a syllable below a heading is composed as a heading");
    assert!(same(rect_of(h, end, 1).origin.y, caret.origin.y), "F-6 the syllable is not where the caret was: {caret:?}");
    commit(h, "가");

    // F-8. A line of inline code or of an arrow alone is as tall as any other.
    for (source, glyph) in [("본문\n`code`\n다음", 1), ("본문\n→\n다음", 0)] {
        show(h, source, 0);
        let middle = u16end(source, "본문\n") + glyph;
        let (first, second, third) = (rect_of(h, 0, 1), rect_of(h, middle, 1), rect_of(h, u16pos(source, "다음"), 1));
        assert!(same(second.size.height, line), "F-8 {source:?}: the line is {second:?}");
        assert!(same(third.origin.y - second.origin.y, second.origin.y - first.origin.y), "F-8 {source:?}: {first:?} {second:?} {third:?}");
    }

    // F-10. An empty list item: the caret is where its first character goes.
    show(h, "- ", 2);
    let caret = caret_rect(h);
    mark(h, "ㄱ");
    let composing = rect_of(h, 2, 1);
    commit(h, "가");
    let committed = rect_of(h, 2, 1);
    assert!((caret.origin.x - committed.origin.x).abs() < 0.5 && (composing.origin.x - committed.origin.x).abs() < 0.5, "F-10 caret {caret:?}, composing {composing:?}, committed {committed:?}");
    assert!(same(caret.size.height, line), "F-10 the caret of an empty item {caret:?}");

    // Check both ends of each syllable, starting *before* the first jamo.
    // Comparing only marked and committed text misses a shift on first input.
    show(h, "가다", 2);
    for steps in [["ㅎ", "하", "한"], ["ㄱ", "그", "글"]] {
        let at = selection(h).location;
        let before = caret_rect(h);
        let previous = rect_of(h, at - 1, 1);
        for step in steps {
            mark(h, step);
            let glyph = rect_of(h, at, 1);
            assert!((glyph.origin.x - before.origin.x).abs() < 0.01 && same(glyph.origin.y, before.origin.y),
                "F-11 {step} started at {glyph:?}, caret was {before:?}");
        }
        let marked = caret_rect(h);
        commit(h, steps[2]);
        let after = caret_rect(h);
        assert!((after.origin.x - marked.origin.x).abs() < 0.01 && same(after.origin.y, marked.origin.y),
            "F-11 committing {} moved the caret from {marked:?} to {after:?}", steps[2]);
        assert!(same(rect_of(h, at - 1, 1).size.width, previous.size.width));
    }

    // The macOS two-set input source can also compose via explicit
    // replacements: the last vowel in ㄱㅏㄴㅏ changes 간 to 가, then appends 나.
    show(h, "", 0);
    insert(h, "ㄱ");
    let right = caret_rect(h).origin.x;
    for syllable in ["가", "간", "가"] {
        let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(syllable), replacementRange:NSRange::new(0, 1)];
        assert_eq!(string(h), syllable);
        assert!((caret_rect(h).origin.x - right).abs() < 0.01);
    }
    insert(h, "나");
    assert_eq!(string(h), "가나");
    assert!((rect_of(h, 1, 1).origin.x - right).abs() < 0.01);
}

/// The character that now ends the note was written at the end of `source`.
/// It is drawn where the caret stood before, and is as tall as that caret.
unsafe fn lands(h: &H, source: &str, caret: NSRect, what: &str) {
    let glyph = rect_of(h, u16len(&string(h)) - 1, 1);
    assert!(
        same(glyph.origin.y, caret.origin.y) && same(glyph.size.height, caret.size.height) && (glyph.origin.x - caret.origin.x).abs() < 0.5,
        "{source:?}: {what} at {glyph:?}, the caret was {caret:?}"
    );
}

/// F-1, F-9. The caret on the empty line that ends the note is as tall as a
/// line of text and stands where the first character typed there is drawn,
/// whatever the line above it is. An input method composes there without a
/// move, and the blank line above keeps its row for a caret that returns.
unsafe fn last_line_caret(h: &H) {
    show(h, "가", 0);
    let line = rect_of(h, 0, 1).size.height;
    let row = line + 16.0;
    for (source, pictures) in [
        ("가나다\n", false),
        // F-1: Enter twice and more at the end of the note.
        ("가나다\n\n", false),
        ("가나다\n\n\n", false),
        ("가나다\n \n", false),
        ("가나다\r\n\r\n", false),
        // A note of line breaks alone: its first line takes no room before it.
        ("\n", false),
        ("\n\n", false),
        ("# 제목\n", false),
        ("# 제목\n\n", false),
        ("- 항목\n\n", false),
        ("> 인용\n\n", false),
        // Enter in a quote leaves the hidden blank line and an empty row.
        ("> 인용\n\n\n", false),
        // F-9: below a code block and a rule.
        ("```\ncode\n```\n", false),
        ("```\ncode\n```\n\n", false),
        ("가\n\n---\n", false),
        ("가\n\n---\n\n", false),
        // Below a table and a picture the line was in place and the caret too tall.
        ("| A |\n| - |\n| 1 |\n\n", false),
        ("| A |\r\n| - |\r\n| 1 |\r\n\r\n", false),
        ("![이미지](pixel.png \"stology:width=120;wrap=0\")\n\n", true),
    ] {
        let end = u16len(source);
        let open = |h: &H| if pictures { show_with_pictures(h, source, end) } else { show(h, source, end) };
        open(h);
        let caret = caret_rect(h);
        assert!(same(caret.size.height, line), "{source:?}: the caret on the last line is {caret:?}");
        insert(h, "가");
        spin(0.01);
        lands(h, source, caret, "typed");
        open(h);
        let caret = caret_rect(h);
        mark(h, "ㄱ");
        lands(h, source, caret, "composing");
        commit(h, "가");
        spin(0.01);
        lands(h, source, caret, "committed");
    }
    // A code block left open goes on in the last line: a line of code.
    let source = "```\ncode\n";
    show(h, source, u16len(source));
    let (code, caret) = (rect_of(h, u16pos(source, "code"), 1), caret_rect(h));
    assert!(same(caret.size.height, code.size.height) && (caret.origin.x - code.origin.x).abs() < 0.5, "the caret in an open code block {caret:?}, its code {code:?}");
    insert(h, "x");
    spin(0.01);
    lands(h, source, caret, "typed code");

    // The blank line above gives way only while the caret is below it.
    let source = "가나다\n\n";
    show(h, source, 5);
    let first = rect_of(h, 0, 1);
    // The blank line right below the paragraph is a parting one: a row
    // without the room below a paragraph.
    let parted = 2.0 * row - 10.0;
    assert!(same(caret_rect(h).origin.y, first.origin.y + parted), "the last line is not a row and a parting line below the first: {:?}", caret_rect(h));
    cmd(h, sel!(moveUp:));
    assert_eq!(selection(h), NSRange::new(4, 0));
    let blank = caret_rect(h);
    assert!(same(blank.origin.y, first.origin.y + row) && same(blank.size.height, line), "back on the blank line the caret is {blank:?}");
    mark(h, "ㄱ");
    assert!(same(rect_of(h, 4, 1).origin.y, blank.origin.y), "composing on the blank line that ends the note moved it");
    commit(h, "가");
    assert!(same(rect_of(h, 4, 1).origin.y, blank.origin.y), "writing on the blank line that ends the note moved it");
    show(h, source, 4);
    cmd(h, sel!(moveDown:));
    assert_eq!(selection(h), NSRange::new(5, 0));
    assert!(same(caret_rect(h).origin.y, first.origin.y + parted), "down to the last line again: {:?}", caret_rect(h));
    // A selection that reaches the end is no caret there.
    cmd(h, sel!(moveUpAndModifySelection:));
    assert_eq!(selection(h), NSRange::new(4, 1));
    assert!(same(rect_of(h, 4, 1).origin.y, first.origin.y + row), "the selected blank line is not in its row: {:?}", rect_of(h, 4, 1));
    // A note that is one line break moves down as a whole instead, and
    // back as the caret leaves its second line or another note is shown.
    show(h, "\n", 1);
    assert!(same(caret_rect(h).origin.y, first.origin.y + row), "the second line of a note of one line break: {:?}", caret_rect(h));
    cmd(h, sel!(moveUp:));
    assert_eq!(selection(h), NSRange::new(0, 0));
    assert!(same(caret_rect(h).origin.y, first.origin.y), "back on its first line the caret is {:?}", caret_rect(h));
    show(h, "\n", 1);
    show(h, "가나다", 3);
    assert!(same(rect_of(h, 0, 1).origin.y, first.origin.y), "the next note does not start at the top: {:?}", rect_of(h, 0, 1));
    // Writing there, deleting the line break and taking that back each
    // leave the room above the note that the caret needs.
    let above = || h.text.textContainerInset().height;
    let rest = above();
    show(h, "\n", 1);
    let lowered = above();
    assert!(lowered > rest, "a note of one line break did not move down: {lowered} against {rest}");
    insert(h, "a");
    spin(0.01);
    assert!(same(above(), rest) && same(rect_of(h, 1, 1).origin.y, first.origin.y + row), "written on: {} above the note, the letter at {:?}", above(), rect_of(h, 1, 1));
    show(h, "\n", 1);
    cmd(h, sel!(deleteBackward:));
    spin(0.01);
    assert_eq!(string(h), "");
    assert!(same(above(), rest) && same(caret_rect(h).origin.y, first.origin.y), "the emptied note: {} above it, the caret at {:?}", above(), caret_rect(h));
    undo(h);
    assert_eq!((string(h).as_str(), selection(h)), ("\n", NSRange::new(1, 0)));
    assert!(same(above(), lowered) && same(caret_rect(h).origin.y, first.origin.y + row), "the line break taken back: {} above the note, the caret at {:?}", above(), caret_rect(h));
    show(h, "가나다", 3);
    assert!(same(above(), rest), "the next note has {} above it", above());

    // The note is as tall wherever the caret is: scrolled to its end, it
    // does not move in the window as the caret reaches or leaves its last
    // line. `at` is a place in the note where a letter changes no row.
    let tall = |h: &H| {
        let manager = h.text.textLayoutManager().expect("a TextKit 2 note");
        manager.ensureLayoutForRange(&manager.textContentManager().expect("the note's content").documentRange());
        let used = manager.usageBoundsForTextContainer();
        used.origin.y + used.size.height
    };
    let keeps_height = |h: &H, source: &str, at: usize| {
        let end = u16len(source);
        let pictures = source.contains("pixel.png");
        let open = |h: &H, caret: usize| if pictures { show_with_pictures(h, source, caret) } else { show(h, source, caret) };
        let mut seen = Vec::new();
        open(h, end);
        seen.push(("the caret on its last line", tall(h)));
        select(h, end - 1, 0);
        seen.push(("the caret a character before", tall(h)));
        if pictures { editor::style_with_base(&h.text, Some(&h.pictures)) } else { editor::style(&h.text) };
        seen.push(("styled with the caret there", tall(h)));
        select(h, 0, 0);
        seen.push(("the caret at the top", tall(h)));
        select(h, 0, end);
        seen.push(("all of it selected", tall(h)));
        select(h, end, 0);
        seen.push(("the caret back on its last line", tall(h)));
        open(h, 0);
        seen.push(("opened", tall(h)));
        select(h, at, 0);
        insert(h, "x");
        spin(0.01);
        seen.push(("written in", tall(h)));
        select(h, end + 1, 0);
        seen.push(("the caret on its last line after that", tall(h)));
        assert!(seen.iter().all(|(_, height)| same(*height, seen[0].1)), "{source:?} is not as tall wherever the caret is: {seen:?}");
    };
    for (source, at) in [
        ("가나다\n\n", 1), ("가나다\n\n\n", 1), ("가나다\n", 1), ("가나다\n\n라마바\n\n", 1), ("가나다\r\n\r\n", 1),
        ("# 제목\n", 3), ("# 제목\n\n", 3), ("가나다\n\n## 제목\n", 1), ("- 항목\n", 3), ("- 항목\n\n", 3), ("1. 항목\n", 4), ("> 인용\n", 3),
        ("> 인용\n\n", 3), ("> 인용\n\n\n", 3), ("> 인용\n\n다음\n", 3),
        ("가나다\n\n---\n", 1), ("가나다\n\n---\n\n", 1), ("```\ncode\n```\n", 5), ("```\ncode\n```\n\n", 5), ("```\ncode\n", 5), ("```\ncode\n\n", 5),
        ("가나다\n\n| a | b |\n| - | - |\n| 1 | 2 |\n", 1), ("가나다\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\n", 1),
        ("가나다\n\n![이미지](pixel.png \"stology:width=120;wrap=0\")\n", 1), ("가나다\n\n![이미지](pixel.png \"stology:width=120;wrap=0\")\n\n", 1),
    ] {
        keeps_height(h, source, at);
    }
    // What stands in for the end of one note does not shape the next: an
    // empty note has the caret of a line of text, where its first letter
    // appears.
    for before in ["가나다\n\n", "```\ncode\n\n", "```\ncode\n```\n"] {
        show(h, before, 0);
        show(h, "", 0);
        let caret = caret_rect(h);
        assert!(same(caret.origin.y, first.origin.y) && same(caret.size.height, line), "an empty note after {before:?}: the caret is {caret:?}");
        insert(h, "가");
        spin(0.01);
        let typed = rect_of(h, 0, 1);
        assert!(same(typed.origin.y, first.origin.y) && same(typed.size.height, line), "the first letter of a note after {before:?} is at {typed:?}");
    }
    // So the view of a long note keeps its size as the caret steps off its
    // last line and back.
    let long = format!("{}\n", "줄\n".repeat(40));
    let end = u16len(&long);
    let view = |h: &H| {
        let manager = h.text.textLayoutManager().expect("a TextKit 2 note");
        let viewport: Retained<AnyObject> = msg_send![&*manager, textViewportLayoutController];
        let _: () = msg_send![&*viewport, layoutViewport];
        h.text.frame().size.height
    };
    let shown = h.text.enclosingScrollView().expect("the note scrolls").contentSize().height;
    show(h, &long, end);
    let with_caret = view(h);
    assert!(with_caret > shown, "the note does not scroll: {with_caret} tall in {shown}");
    cmd(h, sel!(moveUp:));
    assert_eq!(selection(h), NSRange::new(end - 1, 0));
    let one_up = view(h);
    cmd(h, sel!(moveUp:));
    let two_up = view(h);
    cmd(h, sel!(moveDown:));
    cmd(h, sel!(moveDown:));
    assert_eq!(selection(h), NSRange::new(end, 0));
    let back = view(h);
    assert!(same(one_up, with_caret) && same(two_up, with_caret) && same(back, with_caret), "the view of a long note is {with_caret} tall with the caret on its last line, {one_up} a line up, {two_up} two lines up and {back} back there");
    show(h, "가나다", 3);

    // The source view: every caret is that of a line of its text. A drawn
    // note is laid out whole by its pass; here the window does that as it
    // draws, and this stands in for it.
    let laid_out = |h: &H| {
        let manager = h.text.textLayoutManager().expect("a TextKit 2 note");
        manager.ensureLayoutForRange(&manager.textContentManager().expect("the note's content").documentRange());
    };
    editor::set_raw_view(&h.text, true);
    show(h, "가나다", 0);
    let plain = rect_of(h, 0, 1).size.height;
    for (source, at) in [("가나다\n\n라마바", 4), ("가나다\n\n", 4), ("가나다\n\n", 5), ("가나다\n\n\n", 6), ("가나다\n", 4), ("\n", 1)] {
        show(h, source, at);
        laid_out(h);
        let caret = caret_rect(h);
        assert!(same(caret.size.height, plain), "source view, {source:?} at {at}: the caret is {caret:?}");
        mark(h, "ㄱ");
        laid_out(h);
        let composing = rect_of(h, at, 1);
        commit(h, "가");
        spin(0.01);
        laid_out(h);
        let committed = rect_of(h, at, 1);
        assert!(same(composing.origin.y, caret.origin.y) && same(committed.origin.y, caret.origin.y), "source view, {source:?} at {at}: caret {caret:?}, composing {composing:?}, committed {committed:?}");
    }
    for (source, at) in [("가나다\n\n", 1), ("가나다\n\n\n", 1), ("가나다\n", 1), ("# 제목\n", 3), ("```\ncode\n```\n", 5), ("가나다\r\n\r\n", 1)] {
        keeps_height(h, source, at);
    }
    show(h, "가나다", 3);
    editor::set_raw_view(&h.text, false);
}

unsafe fn cells(grid: &NSView) -> Vec<Retained<NSView>> {
    grid.subviews().into_iter().filter(|view| view.isKindOfClass(class!(StologyMarkdownTableCell))).collect()
}
/// One entry of the cell menu, chosen on the cell at `index` in reading order.
unsafe fn shape(h: &H, index: usize, tag: isize) {
    editor::style_if_changed(&h.text, None);
    let grid = grids(h).pop().expect("the note shows a table");
    let item = NSMenuItem::new(MainThreadMarker::new().unwrap());
    item.setTag(tag);
    let _: () = msg_send![&*cells(&grid)[index], gridShape: &*item];
}

/// T-4 and T-5. Rows and columns go in, come out and move from the cell
/// menu, and Tab in the last cell adds a row. The table source is no longer
/// shown for this, so the menu and the key are the only way.
unsafe fn table_shape(h: &H) {
    let plain = NSEventModifierFlags::empty();
    let table = |rows: &str| format!("앞\n\n{rows}\n뒤\n");
    let source = table("| a | b |\n| - | - |\n| 1 | 2 |\n");
    for (index, tag, rows, what) in [
        (2, 0, "| a | b |\n| - | - |\n|  |  |\n| 1 | 2 |\n", "a row above"),
        (0, 1, "| a | b |\n| - | - |\n|  |  |\n| 1 | 2 |\n", "a row below the header"),
        (2, 2, "| 1 | 2 |\n| - | - |\n| a | b |\n", "the row moved up"),
        (1, 3, "| 1 | 2 |\n| - | - |\n| a | b |\n", "the header moved down"),
        (3, 4, "| a | b |\n| - | - |\n", "the row taken out"),
        (1, 5, "| a |  | b |\n| - | --- | - |\n| 1 |  | 2 |\n", "a column on the left"),
        (3, 6, "| a | b |  |\n| - | - | --- |\n| 1 | 2 |  |\n", "a column on the right"),
        (3, 7, "| b | a |\n| - | - |\n| 2 | 1 |\n", "the column moved left"),
        (0, 8, "| b | a |\n| - | - |\n| 2 | 1 |\n", "the column moved right"),
        (2, 9, "| b |\n| - |\n| 2 |\n", "the column taken out"),
    ] {
        show(h, &source, 0);
        shape(h, index, tag);
        assert_eq!(string(h), table(rows), "T-4 {what}");
        assert_eq!(grids(h).len(), 1, "T-4 {what}: the table is still one table");
        undo(h);
        assert_eq!(string(h), source, "T-4 {what}: one undo");
    }
    // A table keeps its last row and its last column.
    let single = table("| a |\n| - |\n");
    for tag in [4, 9] {
        show(h, &single, 0);
        shape(h, 0, tag);
        assert_eq!(string(h), single, "T-4 the only row or column was taken out");
    }

    // T-5. Tab walks the cells; in the last one it adds a row and goes on.
    show(h, &source, 0);
    let grid = grid_with_all_cells(h);
    for _ in 0..3 {
        let _: () = msg_send![&*grid, keyDown: &*key_event(h, 48, "\t", plain)];
    }
    assert_eq!(string(h), source, "T-5 Tab between cells changed the note");
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 48, "\t", plain)];
    let longer = table("| a | b |\n| - | - |\n| 1 | 2 |\n|  |  |\n");
    assert_eq!(string(h), longer, "T-5 Tab in the last cell adds a row");
    // The keyboard is on the new row: a typed character opens its first cell.
    let grid = h.window.firstResponder().and_then(|responder| responder.downcast::<NSView>().ok()).expect("the grid has the keyboard");
    assert!(grid.isKindOfClass(class!(StologyInlineMarkdownTable)), "T-5 the new row's grid lost the keyboard");
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 7, "x", plain)];
    assert_eq!(field_editor(h).string().to_string(), "x");
    h.window.makeFirstResponder(Some(&*h.text));
    // A cell's padding is its own business: the cells are compared.
    let unpadded = |source: String| source.replace(' ', "");
    assert_eq!(unpadded(string(h)), unpadded(table("|a|b|\n|-|-|\n|1|2|\n|x||\n")), "T-5 the first cell of the new row took the key");
    // The same from inside the editor of the last cell: what was typed is
    // kept, and the next row is being written.
    let grid = grid_with_all_cells(h);
    for _ in 0..5 {
        let _: () = msg_send![&*grid, keyDown: &*key_event(h, 48, "\t", plain)];
    }
    let _: () = msg_send![&*grid, keyDown: &*key_event(h, 16, "y", plain)];
    let field = field_editor(h);
    assert_eq!(field.string().to_string(), "y", "T-5 the last cell did not open");
    let _: () = msg_send![&*field, doCommandBySelector: sel!(insertTab:)];
    assert!(editor::table_cell_is_editing(&h.text), "T-5 Tab in the last cell's editor did not go on in a new row");
    let _: () = msg_send![&*field_editor(h), insertText:&*NSString::from_str("z"), replacementRange:NSRange::new(usize::MAX, 0)];
    h.window.makeFirstResponder(Some(&*h.text));
    assert_eq!(unpadded(string(h)), unpadded(table("|a|b|\n|-|-|\n|1|2|\n|x|y|\n|z||\n")), "T-5 Tab from the last cell's editor");
}

/// D-14. The whole note as its Markdown source: nothing hidden, nothing
/// drawn over it, keys write what they say, and the note is the same note.
unsafe fn raw_view(h: &H) {
    let source = "# 제목\n\n**굵게** [링크](https://example.com)\n\n- 하나\n\n| a |\n| - |\n| 1 |\n\n끝\n";
    show(h, source, 0);
    assert_eq!(grids(h).len(), 1);
    assert!(font_size_at(h, 0) < 1.0, "the heading mark is hidden in the drawn note");
    editor::set_raw_view(&h.text, true);
    assert!(editor::raw_view(&h.text));
    assert_eq!(string(h), source, "D-14 showing the source changed the note");
    assert!(grids(h).is_empty(), "D-14 a table is still drawn over its source");
    for index in 0..u16len(source) {
        assert!(font_size_at(h, index) >= 12.0, "D-14 character {index} is hidden in the source view");
    }
    // The caret rests between the marks, and keys are plain keys.
    select(h, 1, 0);
    assert_eq!(selection(h).location, 1, "D-14 the caret was moved out of the marks");
    select(h, u16end(source, "- 하나"), 0);
    type_keys(h, "\n");
    assert_eq!(string(h), source.replace("- 하나\n", "- 하나\n\n"), "D-14 Enter continued the list in the source view");
    assert!(font_size_at(h, 0) >= 12.0, "D-14 a key hid the marks again");
    undo(h);
    assert_eq!(string(h), source);
    select(h, u16pos(source, "끝"), 1);
    key_equivalent(h, 11, NSEventModifierFlags::Command);
    assert_eq!(string(h), source, "D-14 a format shortcut wrote marks in the source view");
    select(h, 1, 0);
    editor::set_raw_view(&h.text, false);
    assert!(!editor::raw_view(&h.text));
    assert_eq!(string(h), source, "D-14 leaving the source view changed the note");
    assert_eq!(grids(h).len(), 1, "D-14 the table is drawn again");
    assert!(font_size_at(h, 0) < 1.0, "D-14 the marks are hidden again");
    assert_ne!(selection(h).location, 1, "D-14 the caret stayed inside a hidden mark");
    let _ = editor::take_notice();
}

unsafe fn link_boxes(h: &H) -> Vec<Retained<NSView>> {
    h.text.subviews().into_iter().filter(|view| view.isKindOfClass(class!(StologyLinkBox)) && !view.isHidden()).collect()
}
unsafe fn address_field(link_box: &NSView) -> Retained<NSTextField> {
    link_box.subviews().into_iter().find_map(|view| view.downcast::<NSTextField>().ok()).expect("the link box has an address field")
}
unsafe fn enter_address(h: &H, link_box: &NSView, address: &str) {
    let field = address_field(link_box);
    field.setStringValue(&NSString::from_str(address));
    let _: bool = msg_send![link_box, control: &*field, textView: &*h.text, doCommandBySelector: sel!(insertNewline:)];
    spin(0.01);
}

/// TextKit follows the label on click, while a drag selects and Option edits.
/// Capture the browser callback without making network requests.
unsafe fn web_links(h: &H) {
    thread_local! {
        static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    editor::set_web_link_opener(&h.text, |url| {
        OPENED.with(|list| list.borrow_mut().push(url.absoluteString().unwrap().to_string()));
        true
    });
    let opened = || OPENED.with(|list| std::mem::take(&mut *list.borrow_mut()));
    let source = "😀 [웹 링크](https://example.com/a?x=1&amp;y=2 \"제목\") 뒤\n";
    show(h, source, 0);
    let at = u16pos(source, "웹");
    let glyph = rect_of(h, at, 1);
    let point = NSPoint::new(glyph.origin.x + 2., glyph.origin.y + glyph.size.height / 2.);
    let target = "https://example.com/a?x=1&y=2";
    click(h, point);
    assert_eq!(opened(), [target]);
    assert_eq!(string(h), source);
    let last = rect_of(h, u16pos(source, "크"), 1);
    let behind = NSPoint::new(last.origin.x + last.size.width + 2., point.y);
    click(h, behind);
    assert!(opened().is_empty(), "the concealed address opened");
    pointer(h, point, behind, NSEventModifierFlags::empty());
    assert!(selection(h).length > 0 && opened().is_empty(), "a drag should select text");
    select(h, 0, 0);
    pointer(h, point, point, NSEventModifierFlags::Shift);
    assert!(selection(h).length > 0 && opened().is_empty(), "Shift-click should select text");
    select(h, 0, 0);
    pointer(h, point, point, NSEventModifierFlags::Option);
    assert!(opened().is_empty());
    assert_eq!(selection(h), NSRange::new(at, 0));
    let _: () = msg_send![&*link_boxes(h)[0], openLink: NULL];
    assert_eq!(opened(), [target]);
    for (source, label, target) in [
        ("앞 [참고][ref]\n\n[ref]: http://example.com/\n", "참고", "http://example.com/"),
        ("앞 <https://example.com/>\n", "example", "https://example.com/"),
        ("앞 https://example.com/a_b?x=1&y=2. 뒤\n", "example", "https://example.com/a_b?x=1&y=2"),
        ("앞 [https://label.example/](https://dest.example/)\n", "label", "https://dest.example/"),
        ("앞 `https://code.example/`\n", "code", ""),
        ("앞 [파일](file:///tmp/a.md)\n", "파일", ""),
        ("앞 [문서](notes/a.md)\n", "문서", ""),
        ("앞 [실행](javascript:alert)\n", "실행", ""),
        ("앞 `[코드](https://example.com/)`\n", "코드", ""),
    ] {
        show(h, source, 0);
        let glyph = rect_of(h, u16pos(source, label), 1);
        click(h, NSPoint::new(glyph.origin.x + 2., glyph.origin.y + glyph.size.height / 2.));
        assert_eq!(opened(), if target.is_empty() { vec![] } else { vec![target] }, "{source}");
    }
    show(h, source, 0);
    editor::set_raw_view(&h.text, true);
    let glyph = rect_of(h, at, 1);
    click(h, NSPoint::new(glyph.origin.x + 2., glyph.origin.y + glyph.size.height / 2.));
    assert!(opened().is_empty(), "a link opened in source view");
    editor::set_raw_view(&h.text, false);
}

/// N-1, N-2 and N-6. With the caret in a link a box shows the address,
/// takes a new one, and takes the link off the text.
unsafe fn link_box(h: &H) {
    let source = "앞 [링크](https://example.com/a) 뒤\n";
    show(h, source, 0);
    assert!(link_boxes(h).is_empty(), "the link box shows away from the link");
    let at = u16pos(source, "링크");
    let storage = h.text.textStorage().unwrap();
    let link: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSLinkAttributeName, atIndex:at, effectiveRange:std::ptr::null_mut::<NSRange>()];
    assert!(link.is_some(), "the web link is not clickable");
    let hidden: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSLinkAttributeName, atIndex:u16pos(source, "https"), effectiveRange:std::ptr::null_mut::<NSRange>()];
    assert!(hidden.is_none(), "the hidden address is clickable");
    let underline: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSUnderlineStyleAttributeName, atIndex:at, effectiveRange:std::ptr::null_mut::<NSRange>()];
    assert!(underline.is_some(), "N-6 link text is no longer underlined");

    select(h, at + 1, 0);
    let boxes = link_boxes(h);
    assert_eq!(boxes.len(), 1, "N-1 the caret in a link shows no box");
    assert_eq!(address_field(&boxes[0]).stringValue().to_string(), "https://example.com/a");
    let below = rect_of(h, at, 1);
    assert!(boxes[0].frame().origin.y >= below.origin.y + below.size.height, "N-1 the box covers the link: {:?} {below:?}", boxes[0].frame());
    // A domain is enough (N-2), and the change is one undo step.
    enter_address(h, &boxes[0], "example.org/b");
    assert_eq!(string(h), "앞 [링크](https://example.org/b) 뒤\n", "N-1 the address typed in the box");
    undo(h);
    assert_eq!(string(h), source);
    // What cannot be an address is refused, with the reason.
    select(h, at + 1, 0);
    let _ = editor::take_notice();
    enter_address(h, &link_boxes(h)[0], "그냥 글");
    assert_eq!(string(h), source, "N-2 text that is no address was written into the link");
    assert!(editor::take_notice().is_some_and(|notice| notice.contains("주소")), "N-2 a refused address is not explained");
    // Away from the link the box goes.
    h.window.makeFirstResponder(Some(&*h.text));
    select(h, 0, 0);
    assert!(link_boxes(h).is_empty(), "N-1 the box stays after the caret left the link");
    // Put away, the box is not read out either.
    let read_out: Option<Retained<objc2_foundation::NSArray<NSView>>> = msg_send![&*h.text, accessibilityChildren];
    assert!(!read_out.is_some_and(|views| views.iter().any(|view| view.isKindOfClass(class!(StologyLinkBox)))), "N-1 the link box is read out while it is put away");
    // `열기` is for an address written out as one: a file beside the note is no host.
    let file_link = "앞 [문서](script.py) 뒤\n";
    show(h, file_link, 0);
    select(h, u16pos(file_link, "문서") + 1, 0);
    let open = link_boxes(h)[0].subviews().into_iter().filter_map(|view| view.downcast::<NSButton>().ok()).find(|button| button.title().to_string() == "열기").expect("the link box has 열기");
    assert!(!open.isEnabled(), "N-6 열기 would look up a file name as a host");
    show(h, source, 0);
    // Taking the link off leaves its text.
    select(h, at + 1, 0);
    let _: () = msg_send![&*link_boxes(h)[0], removeLink: NULL];
    assert_eq!(string(h), "앞 링크 뒤\n", "N-1 removing the link");
    assert!(link_boxes(h).is_empty(), "N-1 the box stays without a link");
    undo(h);
    assert_eq!(string(h), source);
    // N-5. A hidden address has no width: the text after the link follows it.
    let long = format!("앞 [링크](https://example.com/{}) 뒤\n", "a".repeat(120));
    show(h, &long, 0);
    let (link_end, next) = (rect_of(h, u16pos(&long, "크"), 1), rect_of(h, u16pos(&long, "뒤"), 1));
    let gap = next.origin.x - (link_end.origin.x + link_end.size.width);
    assert!((0.0..10.0).contains(&gap), "N-5 a gap of {gap}pt stands behind a link with a long address");
}

fn dropped_picture(bytes: &[u8], extension: &str) -> Result<(String, std::path::PathBuf), String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let folder = std::env::temp_dir().join(format!("stology-writing-smoke-{}", std::process::id()));
    let name = format!("dropped-{}.{extension}", COUNT.fetch_add(1, Ordering::SeqCst) + 1);
    std::fs::write(folder.join(&name), bytes).map_err(|error| error.to_string())?;
    Ok((name, folder))
}

/// I-5. Picture files dragged onto the note become pictures of the note,
/// each a block of its own after the block they were dropped on.
unsafe fn dropped_pictures(h: &H) {
    editor::set_image_importer(dropped_picture);
    let source = "위 문단\n둘째 줄\n\n아래\n";
    show_with_pictures(h, source, 0);
    let board = NSPasteboard::pasteboardWithUniqueName();
    board.clearContents();
    let file = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(h.pictures.join("pixel.png").to_str().unwrap()));
    assert!(board.setString_forType(&file.absoluteString().unwrap(), &NSString::from_str("public.file-url")));
    let over = rect_of(h, u16pos(source, "둘째"), 1);
    let pointer = h.text.convertPoint_toView(NSPoint::new(over.origin.x + 2.0, over.origin.y + over.size.height / 2.0), None);
    let drag: Retained<Drag> = msg_send![super(Drag::alloc().set_ivars((board.clone(), pointer))), init];
    let offered: NSDragOperation = msg_send![&*h.text, draggingUpdated: &*drag];
    assert_eq!(offered, NSDragOperation::Copy, "I-5 a picture file is not taken");
    let taken: bool = msg_send![&*h.text, performDragOperation: &*drag];
    assert!(taken, "I-5 the dropped picture was refused");
    let written = string(h);
    assert!(written.starts_with("위 문단\n둘째 줄\n\n![이미지](<dropped-1.png> "), "I-5 the picture is not a block after the paragraph: {written:?}");
    assert!(written.ends_with(")\n\n아래\n"), "I-5 the text below was changed: {written:?}");
    let drawn = h.text.subviews().into_iter().filter(|view| view.isKindOfClass(class!(StologyInlineMarkdownImage))).count();
    assert_eq!(drawn, 1, "I-5 the dropped picture is not drawn");
    undo(h);
    assert_eq!(string(h), source, "I-5 one undo takes the dropped picture out");
    // A file that is no picture is left to the text view.
    std::fs::write(h.pictures.join("메모.txt"), "글").unwrap();
    let file = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(h.pictures.join("메모.txt").to_str().unwrap()));
    board.clearContents();
    assert!(board.setString_forType(&file.absoluteString().unwrap(), &NSString::from_str("public.file-url")));
    let offered: NSDragOperation = msg_send![&*h.text, draggingUpdated: &*drag];
    assert_ne!(offered, NSDragOperation::Copy, "I-5 a text file is offered as a picture");
    // A file with a picture's name and no picture in it is refused, and the
    // status line says why: an alert would hold up the drag where it began.
    std::fs::write(h.pictures.join("가짜.png"), "글").unwrap();
    let file = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(h.pictures.join("가짜.png").to_str().unwrap()));
    board.clearContents();
    assert!(board.setString_forType(&file.absoluteString().unwrap(), &NSString::from_str("public.file-url")));
    let _ = editor::take_notice();
    let taken: bool = msg_send![&*h.text, performDragOperation: &*drag];
    assert!(!taken, "I-5 a file that is no picture was taken");
    assert!(editor::take_notice().is_some_and(|notice| notice.contains("넣지 못했습니다")), "I-5 a refused drop is not explained");
    assert_eq!(string(h), source);
    let _: () = msg_send![&*board, releaseGlobally];
}

/// D-6. ⌘F opens the find bar of the note.
unsafe fn find_bar(h: &H) {
    let source = "세포 호흡\n\n해당과정은 세포질에서 일어난다\n";
    show(h, source, 0);
    assert!(h.text.usesFindBar() && h.text.isIncrementalSearchingEnabled(), "D-6 the note has no find bar");
    let item = NSMenuItem::new(MainThreadMarker::new().unwrap());
    item.setTag(1);
    let _: () = msg_send![&*h.text, performTextFinderAction: &*item];
    spin(0.05);
    let scroll = h.text.enclosingScrollView().expect("the note scrolls");
    assert!(scroll.isFindBarVisible(), "D-6 the find bar did not open");
    let searching: *mut AnyObject = msg_send![&*h.window, firstResponder];
    assert!(searching != Retained::as_ptr(&h.text) as *mut AnyObject, "D-6 the find bar did not take the keyboard");
    assert_eq!(string(h), source);
    item.setTag(11);
    let _: () = msg_send![&*h.text, performTextFinderAction: &*item];
    spin(0.05);
    assert!(!scroll.isFindBarVisible(), "D-6 the find bar did not close");
    // Writing goes on in the note without a click.
    let writing: *mut AnyObject = msg_send![&*h.window, firstResponder];
    assert!(writing == Retained::as_ptr(&h.text) as *mut AnyObject, "D-6 the keyboard did not come back to the note");
}

/// Q-2. The bar of a quote beside a picture or a table stands beside the
/// rows of the quote. The last line of a column holds the row open down to
/// the end of the attachment, and that room is not the quote's: the bar is
/// what it is with another line of the column under the quote.
unsafe fn quote_bars_beside(h: &H) {
    let count = |lines: usize| if lines > 1 { lines.to_string() } else { String::new() };
    let picture = |x: &str, lines: usize| {
        let beside = count(lines);
        format!("![이미지](pixel.png \"stology:width=120;x={x};wrap=1{}{beside}\")\n\n", if beside.is_empty() { "" } else { ";beside=" })
    };
    let table = |side: &str, lines: usize| {
        let beside = count(lines);
        format!("| <!--stology-grid {{{}{beside}{}{side}\"wrap\":true}}-->가 | 나 |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n| 5 | 6 |\n\n", if beside.is_empty() { "" } else { "\"beside\":" }, if beside.is_empty() { "" } else { "," })
    };
    let attachments: [(&str, &dyn Fn(usize) -> String); 4] = [
        ("a picture on the left", &|lines| picture("0.000", lines)),
        ("a picture on the right", &|lines| picture("1.000", lines)),
        ("a table on the left", &|lines| table("", lines)),
        ("a table on the right", &|lines| table("\"side\":\"right\",", lines)),
    ];
    let long = "> 옆 칸의 너비보다 긴 인용문은 칸 안에서 접히고 접힌 줄도 인용의 줄이라 선이 그 줄까지 내려옵니다 그리고 한 번 더 접힙니다";
    for (beside, attachment) in attachments {
        for quote in ["> 인용", long, "> 가 인용\n> 나 인용"] {
            let lines: Vec<&str> = quote.lines().map(|line| &line[2..]).collect();
            // The bars of the quote with `rest` under it and `more` lines of
            // the column below it, the caret at the top of the note or at
            // its end: one a line, each beside the rows of its line and no
            // further.
            let measure = |rest: &str, more: usize, at_end: bool| {
                let source = format!("{}{quote}{rest}", attachment(lines.len() + more));
                show_with_pictures(h, &source, if at_end { u16len(&source) } else { 0 });
                let bars = editor::quote_bars(&h.text);
                assert_eq!(bars.len(), lines.len(), "{beside}, {source:?}: {bars:?}");
                for (bar, line) in bars.iter().zip(&lines) {
                    let (first, last) = (rect_of(h, u16pos(&source, line), 1), rect_of(h, u16end(&source, line) - 1, 1));
                    let (top, bottom, end) = (bar.origin.y, bar.origin.y + bar.size.height, last.origin.y + last.size.height);
                    assert!(
                        top > first.origin.y - 4.5 && top < first.origin.y + 2.5 && bottom > end - 2.5 && bottom < end + 8.5,
                        "{beside}, {source:?}: the bar of {line:?} runs from {top} to {bottom}, its rows from {} to {end}", first.origin.y,
                    );
                }
                (source, bars)
            };
            let (_, wanted) = measure("\n\n옆 줄\n아래\n", 1, false);
            if quote == long {
                assert!(wanted[0].size.height > 50.0, "{beside}: the long quote does not wrap: {wanted:?}");
            }
            // Right above the text below the row, with its hidden blank line,
            // above a list, and at the end of the note without and with the
            // row to write on.
            for (rest, at_end) in ["\n아래\n", "\n\n아래\n", "\n- 항목\n", "\n", "\n\n"].into_iter().flat_map(|rest| [(rest, false), (rest, true)]) {
                let (source, bars) = measure(rest, 0, at_end);
                for (bar, wanted) in bars.iter().zip(&wanted) {
                    assert!(
                        same(bar.origin.x, wanted.origin.x) && same(bar.origin.y, wanted.origin.y) && same(bar.size.height, wanted.size.height),
                        "{beside}, {source:?}, the caret at the end {at_end}: the bar of the column's last quote is {bar:?}, with a line under it {wanted:?}",
                    );
                }
            }
            // A quote that nothing follows, not even a line break.
            measure("", 0, false);
            measure("", 0, true);
        }
    }
}

/// Q-1. Enter ends a quote and the caret goes one row down. The source keeps
/// the blank line Markdown needs under the quote. The note does not show
/// that line: it takes no row, and the caret, the arrows and Backspace take
/// it together with the quote's own line break.
unsafe fn quote_gap(h: &H) {
    show(h, "가\n나", 0);
    let row = rect_of(h, 2, 1).origin.y - rect_of(h, 0, 1).origin.y;
    let one_row = |from: NSRect, to: NSRect| same(to.origin.y, from.origin.y + row) && same(to.size.height, from.size.height);

    // At the end of a quote that ends the note.
    let source = "> 인용";
    show(h, source, u16len(source));
    let quote = caret_rect(h);
    type_keys(h, "\n");
    assert_eq!(string(h), "> 인용\n\n");
    assert_eq!(selection(h), NSRange::new(5, 0));
    let below = caret_rect(h);
    assert!(one_row(quote, below), "Enter in a quote took the caret from {quote:?} to {below:?}; a row is {row}");
    // What is written there is drawn where the caret stood.
    insert(h, "가");
    spin(0.01);
    assert_eq!(string(h), "> 인용\n\n가\n");
    let typed = rect_of(h, 6, 1);
    assert!(same(typed.origin.y, below.origin.y) && (typed.origin.x - below.origin.x).abs() < 0.5, "typed under a quote at {typed:?}, the caret was {below:?}");
    show(h, "> 인용\n\n", 5);
    let below = caret_rect(h);
    mark(h, "ㄱ");
    assert!(same(rect_of(h, 6, 1).origin.y, below.origin.y), "composing under a quote moved the line");
    commit(h, "가");
    spin(0.01);
    assert_eq!(string(h), "> 인용\n\n가\n");
    assert!(same(rect_of(h, 6, 1).origin.y, below.origin.y), "writing under a quote moved the line");
    // One undo takes the key back.
    show(h, source, u16len(source));
    type_keys(h, "\n");
    undo(h);
    assert_eq!(string(h), source);

    // Inside the text of a quote, above a line, and where the blank line is
    // there already: one row down each time, on a line that is no quote.
    for (source, at, written, caret) in [
        ("> 앞뒤", 3, "> 앞\n\n뒤", 5),
        ("> 인용\n다음", 4, "> 인용\n\n\n다음", 6),
        ("> 인용\n\n다음", 4, "> 인용\n\n\n다음", 6),
        ("> 인용\n\n", 4, "> 인용\n\n\n", 6),
    ] {
        show(h, source, at);
        let quote = caret_rect(h);
        type_keys(h, "\n");
        assert_eq!(string(h), written, "{source:?}");
        assert_eq!(selection(h), NSRange::new(caret, 0), "{source:?}");
        let below = caret_rect(h);
        assert!(one_row(quote, below), "{source:?}: Enter took the caret from {quote:?} to {below:?}");
        insert(h, "가");
        spin(0.01);
        let typed = rect_of(h, caret, 1);
        assert!(same(typed.origin.y, below.origin.y), "{source:?}: typed at {typed:?}, the caret was {below:?}");
    }
    // A quote line with nothing written, under a quote line: the quote ends
    // in that row.
    let source = "> 인용\n> ";
    show(h, source, u16len(source));
    let empty = caret_rect(h);
    type_keys(h, "\n");
    assert_eq!(string(h), "> 인용\n\n");
    assert_eq!(selection(h), NSRange::new(5, 0));
    assert!(same(caret_rect(h).origin.y, empty.origin.y), "ending an empty quote line moved the caret from {empty:?} to {:?}", caret_rect(h));

    // The hidden line takes no row, and no key stops on it.
    let source = "> 인용문 한 줄\n\n다음 줄입니다\n";
    let (end, next) = (u16end(source, "한 줄"), u16pos(source, "다음"));
    show(h, source, end);
    assert!(same(rect_of(h, next, 1).origin.y, rect_of(h, 2, 1).origin.y + row), "the line under a quote is not one row below it");
    cmd(h, sel!(moveRight:));
    assert_eq!(selection(h), NSRange::new(next, 0));
    cmd(h, sel!(moveLeft:));
    assert_eq!(selection(h), NSRange::new(end, 0));
    cmd(h, sel!(moveRightAndModifySelection:));
    assert_eq!(selection(h), NSRange::new(end, next - end));
    // ↓ and ↑ keep their column over it.
    select(h, 5, 0);
    let column = caret_rect(h).origin.x;
    cmd(h, sel!(moveDown:));
    let down = selection(h);
    assert!(down.length == 0 && down.location > next && down.location < u16len(source) - 1, "↓ from a quote went to {down:?}");
    assert!((caret_rect(h).origin.x - column).abs() < 10.0, "↓ from a quote left its column {column} for {:?}", caret_rect(h));
    cmd(h, sel!(moveUp:));
    assert_eq!(selection(h), NSRange::new(5, 0), "↑ to a quote left its column");
    // Backspace at the start of the line below joins it to the quote, and
    // so does fn+Delete at the end of the quote: both line breaks go.
    for (at, key) in [(next, sel!(deleteBackward:)), (end, sel!(deleteForward:))] {
        show(h, source, at);
        cmd(h, key);
        assert_eq!(string(h), "> 인용문 한 줄다음 줄입니다\n");
        assert_eq!(selection(h), NSRange::new(end, 0));
        undo(h);
        assert_eq!(string(h), source);
        // Undo selects what it brought back. Those line breaks show no
        // selection, so the caret stands below them: typing takes nothing.
        spin(0.01);
        assert_eq!(selection(h), NSRange::new(next, 0), "after undo the hidden line breaks are selected");
    }
    // A click on the line below is on that line.
    show(h, source, 0);
    let below = rect_of(h, next, 1);
    click(h, NSPoint::new(below.origin.x + 1.0, below.origin.y + below.size.height / 2.0));
    assert_eq!(selection(h), NSRange::new(next, 0));

    // The blank line that ends the note under a quote is the row to write
    // on: it is shown, the caret does not go below it, and what is written
    // on it stays in its row, under the blank line the source keeps.
    let source = "> 인용\n\n";
    show(h, source, 4);
    let quote = caret_rect(h);
    cmd(h, sel!(moveDown:));
    assert_eq!(selection(h), NSRange::new(5, 0));
    let below = caret_rect(h);
    assert!(one_row(quote, below), "the blank line that ends a note under a quote is at {below:?}");
    for key in [sel!(moveDown:), sel!(moveRight:), sel!(moveToEndOfDocument:)] {
        cmd(h, key);
        assert_eq!(selection(h), NSRange::new(5, 0), "the caret went below the row to write on");
    }
    // Enter there is one row more and no row below it.
    cmd(h, sel!(insertNewline:));
    assert_eq!(string(h), "> 인용\n\n\n");
    assert_eq!(selection(h), NSRange::new(7, 0));
    let lower = caret_rect(h);
    assert!(one_row(below, lower), "Enter on the row under a quote took the caret from {below:?} to {lower:?}");
    insert(h, "가");
    spin(0.01);
    assert_eq!(string(h), "> 인용\n\n\n가");
    assert!(same(rect_of(h, 7, 1).origin.y, lower.origin.y), "typed two rows under a quote at {:?}, the caret was {lower:?}", rect_of(h, 7, 1));
    // With no blank line the empty last line is that row.
    let source = "> 인용\n";
    show(h, source, 5);
    let below = caret_rect(h);
    assert!(one_row(quote, below), "the empty last line under a quote is at {below:?}");
    insert(h, "가");
    spin(0.01);
    assert_eq!(string(h), "> 인용\n\n가");
    assert!(same(rect_of(h, 6, 1).origin.y, below.origin.y), "typed under a quote at {:?}, the caret was {below:?}", rect_of(h, 6, 1));
    // The row is given up with Backspace, as Enter made it.
    show(h, "> 인용\n\n", 5);
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "> 인용\n");
    assert_eq!(selection(h), NSRange::new(4, 0));
    // Text put right under a quote is left as it was written.
    let source = "> 인용\n다음\n";
    show(h, source, 0);
    assert!(same(rect_of(h, 5, 1).origin.y, rect_of(h, 2, 1).origin.y + row));
    select(h, 5, 0);
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "> 인용다음\n");
    // A table typed by hand after Enter in a quote is a table as soon as
    // its second line says so. The caret leaves the grid then, and not for
    // the quote: nothing more is written into it.
    show(h, "> 인용", u16len("> 인용"));
    type_keys(h, "\n| a | b |\n|---|---|");
    spin(0.02);
    assert!(string(h).starts_with("> 인용\n\n| a | b |\n|---|-"), "a table typed under a quote: {:?}", string(h));
}

/// R-1. A rule's bar stays where it is while the line under it gets its
/// first character: an empty last line does not drag it down.
unsafe fn rule_bar_still(h: &H) {
    let bar = |h: &H| {
        spin(0.05);
        let bars = editor::rule_bars(&h.text);
        assert_eq!(bars.len(), 1, "{:?}: {bars:?}", string(h));
        bars[0].origin.y
    };
    for typed in [false, true] {
        let start = "차이가 현재 의사결정에\n\n";
        show(h, start, u16len(start));
        if typed { type_keys(h, "---"); } else { insert(h, "---\n"); }
        let empty = bar(h);
        mark(h, "ㄷ");
        let composing = bar(h);
        commit(h, "다");
        let written = bar(h);
        assert!((empty - composing).abs() < 0.5, "typed={typed}: the bar moved from {empty} to {composing} while a syllable was composed under it");
        assert!((empty - written).abs() < 0.5, "typed={typed}: the bar moved from {empty} to {written} when the line under it got text");
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        PANICS.fetch_add(1, Ordering::SeqCst);
        eprintln!("{info}");
    }));
    unsafe {
        let mtm = MainThreadMarker::new().expect("main thread");
        let _app = NSApplication::sharedApplication(mtm);
        // The app registers SUIT from its bundle. Without it Korean text falls
        // back to another font and measured heights mislead.
        for weight in ["Regular", "Medium", "SemiBold", "Bold"] {
            let path = format!("{}/../assets/fonts/SUIT-{weight}.otf", env!("CARGO_MANIFEST_DIR"));
            let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&path));
            assert!(CTFontManagerRegisterFontsForURL(Retained::as_ptr(&url).cast(), 1, std::ptr::null_mut()), "SUIT not registered: {path}");
        }
        assert_eq!(font::regular(16.0).fontName().to_string(), "SUIT-Regular");
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(760.0, 700.0));
        let (scroll, text) = editor::make_editor(frame);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false,
        );
        window.setContentView(Some(&scroll));
        assert!(window.makeFirstResponder(Some(&text)));
        let pictures = std::env::temp_dir().join(format!("stology-writing-smoke-{}", std::process::id()));
        std::fs::create_dir_all(&pictures).unwrap();
        // One transparent pixel.
        std::fs::write(pictures.join("pixel.png"), [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11,
            73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3, 2, 0, 239, 154, 95, 91, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
        ]).unwrap();
        let h = H { text, window, pictures };
        let checks: [(&str, unsafe fn(&H)); 27] = [
            ("R-1 rule bar under an empty last line", rule_bar_still),
            ("X-1 single tilde", single_tilde),
            ("P-1 restyled lines", restyled_lines),
            ("E-1 Tab over a selection", selection_tab),
            ("S-1 D-9 format shortcuts", format_shortcuts),
            ("S-2 to S-12 format shortcuts on selections", format_selections),
            ("A-3 L-1 L-2 numbered lists", numbered_lists),
            ("T-1 table keys", table_keys),
            ("U-1 undo steps", undo_steps),
            ("D-6 outside change", outside_change),
            ("C-1 K-10 caret out of hidden syntax", caret_out_of_hidden_syntax),
            ("C-2 C-3 marks cost no keys", marks_cost_no_keys),
            ("C-4 table stepped over", table_stepped_over),
            ("C-5 click below the note", click_below_note),
            ("E-2 deletes keep syntax whole", deletes_keep_syntax_whole),
            ("K-1 K-5 typed fences", typed_fences),
            ("I-1 I-3 picture blocks", picture_blocks),
            ("F-1 to F-11 typing feel", typing_feel),
            ("F-1 F-9 caret on the last line", last_line_caret),
            ("Q-1 the blank line under a quote", quote_gap),
            ("Q-2 quote bars beside a picture or a table", quote_bars_beside),
            ("T-4 T-5 table rows and columns", table_shape),
            ("D-14 source view", raw_view),
            ("web link clicks", web_links),
            ("N-1 N-2 N-6 link box", link_box),
            ("I-5 dropped pictures", dropped_pictures),
            ("D-6 find bar", find_bar),
        ];
        // `ONLY=<part of a name>` runs the checks with that in their name.
        let only = std::env::var("ONLY").ok();
        for (name, check) in checks {
            if only.as_ref().is_some_and(|only| !name.contains(only.as_str())) { continue; }
            check(&h);
            assert_eq!(PANICS.load(Ordering::SeqCst), 0, "{name}: the editor's guard stopped a panic");
            assert_eq!(editor::EXCEPTIONS.load(Ordering::SeqCst), 0, "{name}: the editor's guard stopped an exception");
            println!("ok  {name}");
        }
        h.window.setContentView(None);
        let _ = std::fs::remove_dir_all(&h.pictures);
        match &only {
            Some(only) => println!("ONLY {only}: the other checks did not run."),
            None => println!("PASS: markdown writing audit regressions."),
        }
        println!("NOT TESTED: a real keyboard, input method or pointer; the question box (D-2).");
    }
}
