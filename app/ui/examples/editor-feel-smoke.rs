//! Regression checks for how writing a note feels: commands during a Korean
//! composition, the typing rules for Markdown marks, pairs and pasted links,
//! the caret at the ends of formatted text, the `/` menu and the spacing of
//! blocks. Drives the real editor in a window that is never shown.
//! cargo run --locked --manifest-path app/ui/Cargo.toml --example editor-feel-smoke
//!
//! A composition here is `setMarkedText:` followed by a command, which is
//! what an input method sends. It does not prove what the macOS 두벌식 input
//! method itself does with a key: that is checked by hand in the built app.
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
use objc2::{class, msg_send, rc::Retained, runtime::{AnyObject, Sel}, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
use std::sync::atomic::{AtomicUsize, Ordering};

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
}

const COMMAND: NSEventModifierFlags = NSEventModifierFlags::Command;
const AT_CARET: NSRange = NSRange { location: isize::MAX as usize, length: 0 };

fn u16len(s: &str) -> usize { s.encode_utf16().count() }
fn u16pos(source: &str, needle: &str) -> usize {
    u16len(&source[..source.find(needle).unwrap_or_else(|| panic!("{needle:?} not in {source:?}"))])
}
fn u16end(source: &str, needle: &str) -> usize { u16pos(source, needle) + u16len(needle) }

unsafe fn spin(seconds: f64) {
    let rl: Retained<AnyObject> = msg_send![class!(NSRunLoop), currentRunLoop];
    let date: Retained<AnyObject> = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: seconds];
    let _: () = msg_send![&*rl, runUntilDate: &*date];
}
unsafe fn undo_manager(h: &H) -> Retained<AnyObject> { msg_send![&*h.text, undoManager] }
unsafe fn undo(h: &H) {
    let _: () = msg_send![&*undo_manager(h), undo];
    spin(0.02);
}
/// Put a note in the editor the way opening a document does.
unsafe fn show(h: &H, source: &str, caret: usize) {
    h.window.makeFirstResponder(Some(&*h.text));
    h.text.setString(&NSString::from_str(source));
    let _: () = msg_send![&*undo_manager(h), removeAllActions];
    h.text.setSelectedRange(NSRange::new(caret, 0));
    editor::style(&h.text);
    editor::take_notice();
}
unsafe fn string(h: &H) -> String { h.text.string().to_string() }
unsafe fn selection(h: &H) -> NSRange { msg_send![&*h.text, selectedRange] }
unsafe fn select(h: &H, location: usize, length: usize) { h.text.setSelectedRange(NSRange::new(location, length)); }
unsafe fn insert(h: &H, value: &str) {
    let range = selection(h);
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(value), replacementRange:range];
}
unsafe fn cmd(h: &H, s: Sel) { let _: () = msg_send![&*h.text, doCommandBySelector: s]; }
/// Each character through `insertText:`, Enter, Tab and Backspace (`\u{8}`)
/// through their commands.
unsafe fn type_keys(h: &H, keys: &str) {
    for ch in keys.chars() {
        match ch {
            '\n' => cmd(h, sel!(insertNewline:)),
            '\t' => cmd(h, sel!(insertTab:)),
            '\u{8}' => cmd(h, sel!(deleteBackward:)),
            _ => insert(h, &ch.to_string()),
        }
        spin(0.001);
    }
}
/// The steps of a syllable an input method is still composing.
unsafe fn mark(h: &H, steps: &[&str]) {
    for step in steps {
        let _: () = msg_send![&*h.text, setMarkedText:&*NSString::from_str(step), selectedRange:NSRange::new(u16len(step), 0), replacementRange:AT_CARET];
        spin(0.001);
    }
}
/// One syllable through an input method: each step marked, the last committed.
unsafe fn compose(h: &H, steps: &[&str]) {
    mark(h, steps);
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str(steps[steps.len() - 1]), replacementRange:AT_CARET];
    spin(0.001);
}
unsafe fn composing(h: &H) -> bool { msg_send![&*h.text, hasMarkedText] }
unsafe fn key_event(h: &H, code: u16, characters: &str, flags: NSEventModifierFlags) -> Retained<NSEvent> {
    NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::new(0.0, 0.0), flags, 0.0, h.window.windowNumber(), None,
        &NSString::from_str(characters), &NSString::from_str(characters), false, code,
    ).unwrap()
}
unsafe fn key_equivalent(h: &H, code: u16, flags: NSEventModifierFlags) -> bool {
    h.text.performKeyEquivalent(&key_event(h, code, "", flags))
}
/// Where characters of the note are drawn, in the note's own coordinates.
unsafe fn rect_of(h: &H, location: usize, length: usize) -> NSRect {
    let screen: NSRect = msg_send![&*h.text, firstRectForCharacterRange: NSRange::new(location, length), actualRange: std::ptr::null_mut::<NSRange>()];
    h.text.convertRect_fromView(h.window.convertRectFromScreen(screen), None)
}
unsafe fn font_size_at(h: &H, index: usize) -> f64 {
    let storage = h.text.textStorage().unwrap();
    let font: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSFontAttributeName, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()];
    font.map_or(0.0, |font| msg_send![&*font, pointSize])
}
unsafe fn bold_at(h: &H, index: usize) -> bool {
    let storage = h.text.textStorage().unwrap();
    let font: Option<Retained<NSFont>> = msg_send![&*storage, attribute:NSFontAttributeName, atIndex:index, effectiveRange:std::ptr::null_mut::<NSRange>()];
    let manager = NSFontManager::sharedFontManager(MainThreadMarker::new().unwrap());
    font.is_some_and(|font| manager.traitsOfFont(&font).contains(NSFontTraitMask::BoldFontMask))
}
unsafe fn checkboxes(h: &H) -> Vec<Retained<NSView>> {
    let mut boxes: Vec<Retained<NSView>> = h.text.subviews().into_iter().filter(|view| view.isKindOfClass(class!(StologyMarkdownTaskCheckbox))).collect();
    boxes.sort_by(|a, b| a.frame().origin.y.total_cmp(&b.frame().origin.y));
    boxes
}

/// H-1. A format, block or selection command during a composition writes the
/// syllable first and then acts on it.
unsafe fn commands_during_composition(h: &H) {
    show(h, "", 0);
    compose(h, &["ㅈ", "제"]);
    mark(h, &["ㅁ", "모", "목"]);
    assert!(composing(h));
    assert!(key_equivalent(h, 18, COMMAND | NSEventModifierFlags::Option), "H-1 ⌘⌥1 was not taken during a composition");
    assert!(!composing(h), "H-1 the syllable is still being composed");
    assert_eq!(string(h), "# 제목", "H-1 the heading did not take the composed syllable");

    show(h, "앞 ", 2);
    assert!(key_equivalent(h, 11, COMMAND));
    mark(h, &["ㄱ", "구", "굵"]);
    assert!(key_equivalent(h, 11, COMMAND), "H-1 ⌘B was not taken during a composition");
    assert!(!composing(h));
    assert_eq!(string(h), "앞 **굵**", "H-1 the waiting bold did not take the composed syllable");
    assert_eq!(selection(h), NSRange::new(u16len("앞 **굵**"), 0), "H-1 ⌘B after the syllable did not end the bold");
    type_keys(h, "x");
    assert_eq!(string(h), "앞 **굵**x");

    show(h, "하나 둘", u16len("하나 둘"));
    mark(h, &["ㅅ", "세", "셋"]);
    assert!(key_equivalent(h, 2, COMMAND), "H-1 ⌘D was not taken during a composition");
    assert!(!composing(h));
    assert_eq!(string(h), "하나 둘셋");
    assert_eq!(selection(h), NSRange::new(u16len("하나 "), 2), "H-1 ⌘D did not select the word that was being written");
}

/// H-2. What is drawn beside the text follows the lines while a syllable that
/// wrapped a line is still being composed, and when the note gets narrower.
unsafe fn drawings_follow_lines(h: &H) {
    let first = "- [ ] 가나다라 마바사아 자차카타 파하 가나다라 마바사아 자차카타 파하 가나다라 마바사아 자차카타 파하 가나다";
    let source = format!("{first}\n- [ ] 둘\n");
    show(h, &source, u16len(first));
    let second = u16pos(&source, "둘");
    let gap = |h: &H| checkboxes(h)[1].frame().origin.y - rect_of(h, second_now(h), 1).origin.y;
    unsafe fn second_now(h: &H) -> usize { u16pos(&string(h), "둘") }
    assert_eq!(checkboxes(h).len(), 2);
    let settled = gap(h);
    let before = rect_of(h, second, 1).origin.y;
    mark(h, &["ㄹ", "라", "랄", "랄ㄹ", "랄라랄라 마바사아 자차카타"]);
    assert!(composing(h));
    let during = rect_of(h, second_now(h), 1).origin.y;
    assert!(during > before + 10.0, "H-2 the composed text did not wrap the line: {before} → {during}");
    assert!((gap(h) - settled).abs() < 0.5, "H-2 the box stayed {} above its line while composing", settled - gap(h));
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str("랄라"), replacementRange:AT_CARET];
    assert!((gap(h) - settled).abs() < 0.5);

    show(h, &source, 0);
    let wide = h.window.contentView().unwrap().frame().size;
    let before = rect_of(h, second, 1).origin.y;
    h.window.setContentSize(NSSize::new(420.0, wide.height));
    h.window.contentView().unwrap().layoutSubtreeIfNeeded();
    let narrow = rect_of(h, second, 1).origin.y;
    assert!(narrow > before + 10.0, "H-2 the narrower note did not wrap the line: {before} → {narrow}");
    assert!((gap(h) - settled).abs() < 0.5, "H-2 the box stayed {} above its line after the note got narrower", settled - gap(h));
    h.window.setContentSize(wide);
    h.window.contentView().unwrap().layoutSubtreeIfNeeded();
    assert!((gap(h) - settled).abs() < 0.5);
}

/// R-1. Conversions that misfired: `<=` is not an arrow, a line of `***` or
/// `___` is text while it is typed, and Tab does not make a paragraph code.
unsafe fn misfires(h: &H) {
    show(h, "", 0);
    type_keys(h, "a <= b, c >= d");
    assert_eq!(string(h), "a <= b, c >= d", "R-1 less-or-equal became an arrow");
    show(h, "", 0);
    type_keys(h, "a <==> b <== c <=> d -> e");
    assert_eq!(string(h), "a ⇔ b ⇐ c ⇔ d → e");

    for (keys, written) in [("***굵기울*** 뒤", "***굵기울*** 뒤"), ("___ 은 세포의 발전소", "___ 은 세포의 발전소"), ("****", "****")] {
        show(h, "", 0);
        type_keys(h, keys);
        assert_eq!(string(h), written, "R-1 {keys:?} was not written as typed");
        show(h, "위\n\n아래", 2);
        type_keys(h, keys);
        assert_eq!(string(h), format!("위\n{written}\n아래"), "R-1 {keys:?} between two lines");
    }
    // The marks are text while the line is typed, and one Backspace is one mark.
    show(h, "", 0);
    type_keys(h, "***");
    assert_eq!(selection(h), NSRange::new(3, 0));
    assert!(font_size_at(h, 0) > 1.0, "R-1 the marks of a line being typed are hidden");
    type_keys(h, "\u{8}");
    assert_eq!(string(h), "**");
    // Enter ends the line: it is a rule from then on.
    type_keys(h, "*\n");
    assert_eq!(string(h), "***\n");
    assert!(font_size_at(h, 0) < 1.0, "R-1 the finished line is not drawn as a rule");
    for rule in ["***", "___"] {
        show(h, "\n\n첫 줄\n둘째 줄\n마지막", 0);
        type_keys(h, rule);
        assert!(font_size_at(h, 0) > 1.0);
        select(h, h.text.string().length(), 0);
        insert(h, "!");
        assert!(font_size_at(h, 0) < 1.0, "R-1 rule still visible after typing elsewhere");
    }
    // `---` is a rule at once, as before.
    show(h, "", 0);
    type_keys(h, "---본문");
    assert_eq!(string(h), "---\n본문");

    show(h, "문단", 0);
    type_keys(h, "\t");
    assert_eq!(string(h), "문단", "R-1 Tab indented a paragraph into a code block");
    assert!(editor::take_notice().is_some(), "R-1 the Tab that does nothing is not explained");
    for source in ["\t문단 **굵게**", "    문단"] {
        show(h, source, 0);
        assert_eq!(font_size_at(h, u16pos(source, "문단")), 16.0, "R-1 indented text is drawn as code: {source:?}");
    }
    show(h, "- 항목", u16len("- 항목"));
    type_keys(h, "\t");
    assert_eq!(string(h), "  - 항목", "R-1 Tab no longer nests a list item");
}

/// R-2. Backspace right after a conversion gives back the keys.
unsafe fn conversions_taken_back(h: &H) {
    show(h, "", 0);
    type_keys(h, "원인 ->");
    assert_eq!(string(h), "원인 →");
    type_keys(h, "\u{8}");
    assert_eq!(string(h), "원인 ->", "R-2 Backspace did not give the arrow's keys back");
    type_keys(h, " 결과");
    assert_eq!(string(h), "원인 -> 결과", "R-2 the keys were converted a second time");
    show(h, "", 0);
    type_keys(h, "a <->\u{8}");
    assert_eq!(string(h), "a <->");
    // Anything in between, and Backspace is Backspace.
    show(h, "", 0);
    type_keys(h, "원인 ->x\u{8}\u{8}");
    assert_eq!(string(h), "원인 ");
    show(h, "", 0);
    type_keys(h, "\" ");
    assert_eq!(string(h), "> ");
    type_keys(h, "\u{8}");
    assert_eq!(string(h), "\" ", "R-2 Backspace did not give the quote's keys back");
    show(h, "", 0);
    type_keys(h, "[] ");
    assert_eq!(string(h), "- [ ] ");
    assert_eq!(checkboxes(h).len(), 1);
    type_keys(h, "\u{8}");
    assert_eq!(string(h), "[] ");
}

/// R-3. A mark, bracket or quote typed over a selection goes around it.
unsafe fn wraps(h: &H) {
    for (typed, written) in [("*", "앞 *글자* 뒤"), ("_", "앞 _글자_ 뒤"), ("`", "앞 `글자` 뒤"), ("~", "앞 ~글자~ 뒤"), ("(", "앞 (글자) 뒤"), ("[", "앞 [글자] 뒤"), ("\"", "앞 \"글자\" 뒤"), ("'", "앞 '글자' 뒤")] {
        show(h, "앞 글자 뒤", 0);
        select(h, 2, 2);
        type_keys(h, typed);
        assert_eq!(string(h), written, "R-3 {typed:?} over a selection");
        let chosen = selection(h);
        assert_eq!(h.text.string().substringWithRange(chosen).to_string(), "글자", "R-3 the text is no longer selected after {typed:?}");
    }
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    type_keys(h, "**");
    assert_eq!(string(h), "앞 **글자** 뒤");
    assert!(bold_at(h, u16pos("앞 **글자** 뒤", "글자")));
    undo(h);
    undo(h);
    assert_eq!(string(h), "앞 글자 뒤", "R-3 two undos did not take the two marks back");
    // Any other character replaces the selection, as always.
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    type_keys(h, "x");
    assert_eq!(string(h), "앞 x 뒤");
    // A mark does not go around lines or into code.
    show(h, "하나\n둘", 0);
    select(h, 0, 4);
    type_keys(h, "*");
    assert_eq!(string(h), "*");
    show(h, "하나\n둘", 0);
    select(h, 0, 4);
    type_keys(h, "(");
    assert_eq!(string(h), "(하나\n둘)");
}

/// R-4. Brackets and quotes come in pairs; Markdown's marks do not.
unsafe fn pairs(h: &H) {
    show(h, "", 0);
    type_keys(h, "(");
    assert_eq!((string(h), selection(h).location), ("()".to_owned(), 1));
    type_keys(h, "괄호)");
    assert_eq!((string(h), selection(h).location), ("(괄호)".to_owned(), 4), "R-4 the typed closer did not step over the written one");
    type_keys(h, ")");
    assert_eq!(string(h), "(괄호))", "R-4 a closer of the writer's own was swallowed");
    show(h, "", 0);
    type_keys(h, "[링크](주소)");
    assert_eq!(string(h), "[링크](주소)");
    show(h, "", 0);
    type_keys(h, "(\u{8}");
    assert_eq!(string(h), "", "R-4 Backspace in an empty pair left the closer");
    show(h, "", 0);
    type_keys(h, "그는 \"안녕\" 했다");
    assert_eq!(string(h), "그는 \"안녕\" 했다");
    // Not in front of text, and never for a Markdown mark.
    show(h, "글자", 0);
    type_keys(h, "(");
    assert_eq!(string(h), "(글자");
    show(h, "", 0);
    type_keys(h, "*`~_");
    assert_eq!(string(h), "*`~_");
    // The caret left the pair: its closer is typed like any character.
    show(h, "", 0);
    type_keys(h, "(가");
    select(h, 0, 0);
    select(h, 2, 0);
    type_keys(h, ")");
    assert_eq!(string(h), "(가))");
    // A syllable goes between the pair, and the task shorthand still works.
    show(h, "", 0);
    type_keys(h, "(");
    compose(h, &["ㄱ", "가"]);
    type_keys(h, ")");
    assert_eq!(string(h), "(가)");
    show(h, "", 0);
    type_keys(h, "- [ ] 할 일");
    assert_eq!(string(h), "- [ ] 할 일");
    assert_eq!(checkboxes(h).len(), 1);
    show(h, "", 0);
    type_keys(h, "\" 인용");
    assert_eq!(string(h), "> 인용", "R-4 the quote shorthand kept the written closer");
}

/// Backspace restores an automatic conversion only at the original edit.
unsafe fn fresh_typing_context(h: &H) {
    show(h, "앞 ", 2);
    type_keys(h, "->");
    assert_eq!(string(h), "앞 →");
    show(h, "새 글", 3);
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "새 ", "a conversion from another note replaced text");

    show(h, "앞 ", 2);
    type_keys(h, "->");
    select(h, 0, 0);
    select(h, 3, 0);
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "앞 ", "a later deletion restored a stale conversion");

    show(h, "앞 ", 2);
    type_keys(h, "->");
    editor::set_raw_view(&h.text, true);
    editor::set_raw_view(&h.text, false);
    cmd(h, sel!(deleteBackward:));
    assert_eq!(string(h), "앞 ");

    show(h, "", 0);
    type_keys(h, "(");
    show(h, "()", 1);
    type_keys(h, ")");
    assert_eq!(string(h), "())", "a closer in another note was swallowed");
}

/// A window key equivalent is offered to the editor even when another
/// field has focus. Only the active, editable note owns the drawing command.
unsafe fn diagram_focus(h: &H) {
    static OPENED: AtomicUsize = AtomicUsize::new(0);
    show(h, "수업", 2);
    editor::set_menu_diagram_action(&h.text, Some(|| { OPENED.fetch_add(1, Ordering::SeqCst); }));
    let press = || key_equivalent(h, 2, COMMAND | NSEventModifierFlags::Shift);
    h.window.makeFirstResponder(None);
    press();
    h.window.makeFirstResponder(Some(&h.text));
    editor::set_raw_view(&h.text, true);
    press();
    editor::set_raw_view(&h.text, false);
    h.text.setEditable(false);
    press();
    h.text.setEditable(true);
    h.window.makeFirstResponder(Some(&h.text));
    assert_eq!(OPENED.load(Ordering::SeqCst), 0);
    mark(h, &["ㅈ", "주", "중"]);
    assert!(press());
    assert!(!composing(h));
    assert_eq!(string(h), "수업중");
    assert_eq!(OPENED.load(Ordering::SeqCst), 1);
    editor::set_menu_diagram_action(&h.text, None);
}

/// A change at the start of several identical line endings must update
/// the affected heading and blank-line spacing immediately.
unsafe fn repeated_line_endings(h: &H) {
    for eol in ["\n", "\r\n"] {
        let note = ["# 수업", "", "", "", "## 요약", "뒤"].join(eol);
        show(h, &note, u16len("# 수업") + eol.len());
        cmd(h, sel!(deleteBackward:));
        assert_eq!(string(h), ["# 수업", "", "", "## 요약", "뒤"].join(eol));
        let _ = editor::take_restyled_lines();
        editor::refresh_theme(&h.text);
        assert_eq!(editor::take_restyled_lines(), 0, "stale heading after deleting a line break");
    }
    // A line no longer needed as a table separator should have normal
    // paragraph height again, even when the edit is several rows above.
    let note = "> 인용\n| 가 | 나 |\n\n|---|---|\n| A | B |\n| 가 | 나 |\n|---|---|\n| A | B |\n\n| 가 | 나 |\n|---|---|\n| A | B |\n끝";
    show(h, note, u16pos(note, "|---"));
    insert(h, ">");
    let _ = editor::take_restyled_lines();
    editor::refresh_theme(&h.text);
    assert_eq!(editor::take_restyled_lines(), 0, "table separator remained hidden");
    // Turning a quoted opener into text can turn its closer into an
    // opening fence. The former gap after the quote is then a real row.
    for eol in ["\n", "\r\n"] {
        let note = ["> 인용", "> ~~~rust", "> let x = 1;", "> ~~~", "> 인용끝", "", "다음"].join(eol);
        show(h, &note, u16pos(&note, "> ~~~rust"));
        insert(h, "*");
        let _ = editor::take_restyled_lines();
        editor::refresh_theme(&h.text);
        assert_eq!(editor::take_restyled_lines(), 0, "stale gap below a former quote");
        // A protected replacement can insert the same delimiters in the
        // same operation. TextKit still replaced their attributes.
        let note = ["- ~~~", "  old", "  ~~~", "```rs", "let x = 1;", "```", "뒤"].join(eol);
        let from = u16pos(&note, "old") + 3;
        show(h, &note, from);
        select(h, from, u16pos(&note, "let x") - from);
        insert(h, "끝");
        assert_eq!(string(h), note.replace("old", "old끝"));
        let _ = editor::take_restyled_lines();
        editor::refresh_theme(&h.text);
        assert_eq!(editor::take_restyled_lines(), 0, "next code opener became visible");
    }
    // Toggling the final caret line should restore the exact table height.
    let note = "앞\n\n| 가 | 나 |\n|---|---|\n| A | B |\n마지막";
    show(h, note, u16len(note));
    insert(h, " ");
    cmd(h, sel!(deleteBackward:));
    select(h, 0, 0);
    cmd(h, sel!(moveToEndOfDocument:));
    editor::style_if_changed(&h.text, None);
    let _ = editor::take_restyled_lines();
    editor::refresh_theme(&h.text);
    assert_eq!(editor::take_restyled_lines(), 0, "table height drift after a caret round trip");
}

/// The old clip position can outlive the text during a fast note switch.
unsafe fn short_note_after_scroll(h: &H) {
    let long = "위 문단과 긴 글\n\n아래 글\n".repeat(80);
    let short = "# 수업\n\n1. 개념\n쓰기 *한글* 🧭\n첫 문단과 **굵은 글자**를 읽고\n문단\n- [ ] ";
    for offset in [1111.0, 1115.0] {
        show(h, &long, u16len(&long));
        spin(0.02);
        h.text.scrollPoint(NSPoint::new(0.0, offset));
        assert!(h.text.visibleRect().origin.y > 700.0);
        show(h, short, u16len(short));
        insert(h, "#");
        spin(0.04);
        editor::style_if_changed(&h.text, None);
        assert_eq!(string(h), format!("{short}#"));
        assert_eq!(selection(h), NSRange::new(u16len(short) + 1, 0));
        assert_eq!(checkboxes(h).len(), 1);
        assert!(h.text.visibleRect().origin.y < 200.0, "short note still scrolled offscreen");
    }
}

/// R-5. Marks that cannot hug their text are written as tags, and a space
/// at the end of formatted text never shows its marks.
unsafe fn marks_hold(h: &H) {
    show(h, "", 0);
    type_keys(h, "**중요(필수)**");
    assert_eq!(string(h), "**중요(필수)**");
    compose(h, &["ㄴ", "느", "는"]);
    assert_eq!(string(h), "<b>중요(필수)</b>는", "R-5 the particle undid the bold");
    assert!(bold_at(h, u16pos(&string(h), "중요")) && !bold_at(h, u16pos(&string(h), "는")));
    show(h, "", 0);
    type_keys(h, "**중요(필수)**는 꼭");
    assert_eq!(string(h), "<b>중요(필수)</b>는 꼭");
    show(h, "", 0);
    type_keys(h, "한글**(필수)** 뒤");
    assert_eq!(string(h), "한글<b>(필수)</b> 뒤", "R-5 marks that do not open were left as characters");
    // Where Markdown's marks hold they stay Markdown.
    show(h, "", 0);
    type_keys(h, "**굵게**는 ~~취소~~도 *기울임*도");
    assert_eq!(string(h), "**굵게**는 ~~취소~~도 *기울임*도");
    show(h, "", 0);
    type_keys(h, "2 * 3 * 4 = 24, a ** b");
    assert_eq!(string(h), "2 * 3 * 4 = 24, a ** b");

    // ⌘B, two words, ⌘B: one bold stretch, and no mark shows on the way.
    show(h, "앞 ", 2);
    assert!(key_equivalent(h, 11, COMMAND));
    type_keys(h, "굵게");
    type_keys(h, " ");
    assert_eq!(string(h), "앞 **굵게** ");
    for index in 0..u16len("앞 **굵게** ") {
        let hidden = (2..4).contains(&index) || (6..8).contains(&index);
        assert_eq!(font_size_at(h, index) < 1.0, hidden, "R-5 character {index} after the space");
    }
    type_keys(h, "다음");
    assert_eq!(string(h), "앞 **굵게 다음**", "R-5 the next word did not join the bold");
    assert!(bold_at(h, u16pos(&string(h), "다음")));
    type_keys(h, " ");
    compose(h, &["ㅅ", "세", "셋"]);
    assert_eq!(string(h), "앞 **굵게 다음 셋**", "R-5 a composed word did not join the bold");
    type_keys(h, " ");
    assert!(key_equivalent(h, 11, COMMAND));
    type_keys(h, "평문");
    assert_eq!(string(h), "앞 **굵게 다음 셋** 평문", "R-5 ⌘B after the space did not end the bold");
    assert!(!bold_at(h, u16pos(&string(h), "평문")));
}

/// R-6. `==text==` and ⇧⌘H highlight; a pasted address links the selection.
unsafe fn highlight_and_links(h: &H) {
    show(h, "", 0);
    type_keys(h, "앞 ==형광== 뒤");
    assert_eq!(string(h), "앞 <mark>형광</mark> 뒤");
    let source = string(h);
    assert!(font_size_at(h, u16pos(&source, "<mark>")) < 1.0 && font_size_at(h, u16pos(&source, "형광")) == 16.0);
    let storage = h.text.textStorage().unwrap();
    let colour: Option<Retained<AnyObject>> = msg_send![&*storage, attribute:NSBackgroundColorAttributeName, atIndex:u16pos(&source, "형광"), effectiveRange:std::ptr::null_mut::<NSRange>()];
    assert!(colour.is_some(), "R-6 highlighted text has no background");
    show(h, "a == b == c", u16len("a == b == c"));
    type_keys(h, " ==");
    assert_eq!(string(h), "a == b == c ==");
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    assert!(key_equivalent(h, 4, COMMAND | NSEventModifierFlags::Shift), "R-6 ⇧⌘H was not taken");
    assert_eq!(string(h), "앞 <mark>글자</mark> 뒤");
    assert!(key_equivalent(h, 4, COMMAND | NSEventModifierFlags::Shift));
    assert_eq!(string(h), "앞 글자 뒤");

    // Restore non-text representations as well as text.
    let board = NSPasteboard::generalPasteboard();
    let kept: Vec<_> = board.types().into_iter().flat_map(|types| types.to_vec())
        .filter_map(|kind| board.dataForType(&kind).map(|data| (kind, data))).collect();
    let copy = |value: &str| {
        board.clearContents();
        assert!(board.setString_forType(&NSString::from_str(value), NSPasteboardTypeString));
    };
    copy("https://example.com/a?b=1");
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    let _: () = msg_send![&*h.text, paste: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 [글자](https://example.com/a?b=1) 뒤", "R-6 the pasted address did not link the selection");
    undo(h);
    assert_eq!(string(h), "앞 글자 뒤");
    select(h, 2, 2);
    let _: () = msg_send![&*h.text, pasteAsPlainText: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 https://example.com/a?b=1 뒤", "R-6 the plain paste did not write the address");
    // With only a caret, or with other text, a paste is a paste.
    show(h, "앞 ", 2);
    let _: () = msg_send![&*h.text, paste: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 https://example.com/a?b=1");
    copy("https://example.com/a)나");
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    let _: () = msg_send![&*h.text, paste: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 [글자](https://example.com/a%29나) 뒤");
    type_keys(h, "!");
    assert_eq!(string(h), "앞 [글자](https://example.com/a%29나)! 뒤");
    copy("https://example.com/세포_(생물학)");
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    let _: () = msg_send![&*h.text, paste: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 [글자](https://example.com/세포_(생물학)) 뒤");
    copy("그냥 글");
    show(h, "앞 글자 뒤", 0);
    select(h, 2, 2);
    let _: () = msg_send![&*h.text, paste: std::ptr::null::<AnyObject>()];
    assert_eq!(string(h), "앞 그냥 글 뒤");
    board.clearContents();
    for (kind, data) in kept {
        board.setData_forType(Some(&data), &kind);
    }
}

/// S-1. Spacing: the blank line that parts two blocks is a short row, a
/// quote and a code block stand apart, the words of a table stand under the
/// words of the note, and a box is in the middle of its line.
unsafe fn spacing(h: &H) {
    let source = "첫 문단\n\n둘째 문단\n셋째 줄";
    show(h, source, 0);
    let rows = [rect_of(h, 0, 1), rect_of(h, u16pos(source, "둘"), 1), rect_of(h, u16pos(source, "셋"), 1)];
    let row = rows[2].origin.y - rows[1].origin.y;
    assert!((rows[1].origin.y - rows[0].origin.y - (2.0 * row - 10.0)).abs() < 0.1, "S-1 two paragraphs a blank line apart: {rows:?}");

    let source = "> 인용\n\n```\ncode\n```\n";
    show(h, source, 0);
    spin(0.02);
    let quote = rect_of(h, u16pos(source, "인용"), 1);
    let fence = rect_of(h, u16pos(source, "```"), 1);
    assert!(fence.origin.y - (quote.origin.y + quote.size.height) >= 14.0, "S-1 a code block right under a quote: {quote:?} {fence:?}");

    let source = "본문\n\n| 가 | 나 |\n| --- | --- |\n| 1 | 2 |\n";
    show(h, source, 0);
    spin(0.02);
    let body = rect_of(h, 0, 1);
    let table = h.text.subviews().into_iter().find(|view| { let table: bool = msg_send![&**view, isKindOfClass: class!(StologyInlineMarkdownTable)]; table }).expect("S-1 the table");
    let cell = table.subviews().into_iter().find_map(|view| view.downcast::<NSTextField>().ok()).expect("S-1 a cell");
    let words: NSRect = msg_send![&*cell.cell().unwrap(), drawingRectForBounds: cell.bounds()];
    let words = cell.convertRect_toView(words, Some(&h.text));
    // A field draws its words two points inside its drawing rect.
    assert!((words.origin.x + 2.0 - body.origin.x).abs() < 1.0, "S-1 the words of a cell at {words:?}, those of the note at {body:?}");

    for source in ["- [ ] 할 일", "본문\n\n- [ ] 할 일"] {
        show(h, source, 0);
        spin(0.02);
        let line = rect_of(h, u16pos(source, "할"), 1);
        let boxes = checkboxes(h);
        let frame = boxes[0].frame();
        let (middle, of_line) = (frame.origin.y + frame.size.height / 2.0, line.origin.y + line.size.height / 2.0);
        assert!((middle - of_line).abs() <= 1.0, "S-1 the box of {source:?} is at {frame:?}, its line at {line:?}");
    }
}

/// S-2. A note that reaches the foot of its window has room under its last
/// line, and the line that is written stays clear of the foot. A short note
/// is as tall as its window and does not scroll.
unsafe fn end_room(h: &H) {
    let scroll = h.text.enclosingScrollView().unwrap();
    let shown = scroll.contentView().bounds().size.height;
    show(h, "짧은 노트\n", 0);
    spin(0.02);
    assert!(h.text.frame().size.height <= shown + 0.5, "S-2 a short note is {} tall in a window of {shown}: it scrolls", h.text.frame().size.height);

    let source = "줄\n".repeat(60);
    show(h, &source, u16len(&source));
    spin(0.02);
    type_keys(h, "끝");
    spin(0.02);
    let visible = h.text.visibleRect();
    let foot = visible.origin.y + visible.size.height;
    assert!(h.text.frame().size.height - (rect_of(h, selection(h).location - 1, 1).origin.y + 20.0) >= 150.0, "S-2 no room under the last line: the note is {} tall", h.text.frame().size.height);
    let written = rect_of(h, selection(h).location - 1, 1);
    let clear = foot - (written.origin.y + written.size.height);
    assert!(clear >= 60.0, "S-2 the line being written is {clear} above the foot of the window");
    // Typing in the middle of the window moves nothing.
    show(h, &source, 0);
    h.text.scrollPoint(NSPoint::new(0.0, 0.0));
    spin(0.02);
    let before = h.text.visibleRect();
    assert_eq!(before.origin.y, 0.0);
    type_keys(h, "처음");
    assert_eq!(h.text.visibleRect().origin.y, before.origin.y, "S-2 typing at the top scrolled the note");
}

/// A view of the note of the class `name` that is shown.
unsafe fn shown(h: &H, name: &str) -> Option<Retained<NSView>> {
    let class = objc2::runtime::AnyClass::get(&std::ffi::CString::new(name).unwrap())?;
    h.text.subviews().into_iter().find(|view| { let is: bool = msg_send![&**view, isKindOfClass: class]; is && !view.isHidden() })
}
/// How many commands the `/` menu lists: none while it is put away.
unsafe fn listed(h: &H) -> usize {
    shown(h, "StologySlashMenu").map_or(0, |menu| ((menu.frame().size.height - 10.0) / 28.0).round() as usize)
}

/// D-1. The `/` menu: where it opens, how it lists while a syllable is
/// composed, and what its keys do.
unsafe fn slash_menu(h: &H) {
    show(h, "", 0);
    type_keys(h, "/");
    assert_eq!(string(h), "/");
    let all = listed(h);
    assert!(all >= 10, "D-1 the menu lists {all} commands");
    // It lists by the syllable as an input method composes it: ㅈ, 제, 젬.
    for step in ["ㅈ", "제", "젬"] {
        mark(h, &[step]);
        assert_eq!(listed(h), 3, "D-1 the three headings while {step:?} is composed");
    }
    let _: () = msg_send![&*h.text, insertText:&*NSString::from_str("제"), replacementRange:AT_CARET];
    compose(h, &["ㅁ", "모", "목"]);
    assert_eq!((string(h), listed(h)), ("/제목".to_owned(), 3));
    type_keys(h, "\n");
    assert_eq!(string(h), "# ", "D-1 Enter did not make the line a heading");
    assert_eq!(listed(h), 0);
    undo(h);
    assert_eq!(string(h), "/제목", "D-1 one undo did not give the typed line back");

    // Down chooses the next command, Tab runs it; what the line holds stays.
    show(h, "", 0);
    type_keys(h, "할 일 /");
    cmd(h, sel!(moveDown:));
    cmd(h, sel!(moveDown:));
    type_keys(h, "\t");
    assert_eq!(string(h), "### 할 일 ");
    // English words find a command too.
    show(h, "", 0);
    type_keys(h, "/todo\n");
    assert_eq!(string(h), "- [ ] ");
    assert_eq!(checkboxes(h).len(), 1);
    show(h, "위\n", 2);
    type_keys(h, "/인용\n");
    assert_eq!(string(h), "위\n> ");
    show(h, "", 0);
    type_keys(h, "/구분\n글");
    assert_eq!(string(h), "---\n글");
    // A rule takes a whole line: it is not offered in front of written text,
    // and what stands there is never replaced.
    show(h, "남는 글", 0);
    type_keys(h, "/");
    let beside = listed(h);
    type_keys(h, "구분");
    assert_eq!((string(h), listed(h)), ("/구분남는 글".to_owned(), 0), "D-1 a rule was offered on a written line");
    show(h, "", 0);
    type_keys(h, "/");
    assert_eq!(listed(h), beside + 1, "D-1 the rule is listed on an empty line only");
    show(h, "", 0);
    type_keys(h, "/코드\n");
    assert!(string(h).starts_with("```text\n"), "D-1 the code block: {:?}", string(h));
    show(h, "", 0);
    type_keys(h, "/표\n");
    assert!(string(h).contains("| --- |"), "D-1 the table: {:?}", string(h));

    // Escape puts the menu away and keeps what was typed; so do a space, a
    // word no command begins with, and a caret that leaves.
    show(h, "", 0);
    type_keys(h, "/제");
    assert!(listed(h) > 0);
    h.text.keyDown(&key_event(h, 53, "\u{1b}", NSEventModifierFlags::empty()));
    assert_eq!((string(h), listed(h)), ("/제".to_owned(), 0));
    type_keys(h, "\n");
    assert_eq!(string(h), "/제\n", "D-1 Enter ran a menu that was put away");
    show(h, "", 0);
    type_keys(h, "/ ");
    assert_eq!((string(h), listed(h)), ("/ ".to_owned(), 0));
    show(h, "", 0);
    type_keys(h, "/usr");
    assert_eq!((string(h), listed(h)), ("/usr".to_owned(), 0));
    show(h, "", 0);
    type_keys(h, "/");
    type_keys(h, "\u{8}");
    assert_eq!((string(h), listed(h)), (String::new(), 0));
    show(h, "첫 줄\n", 4);
    type_keys(h, "/");
    select(h, 0, 0);
    assert_eq!(listed(h), 0, "D-1 the menu stayed after the caret left");

    // Not inside a word, in code, or in the source view.
    for (source, at) in [("1", 1), ("그리고", 3), ("```\ncode\n```", 5), ("`a", 2)] {
        show(h, source, at);
        type_keys(h, "/");
        assert_eq!(listed(h), 0, "D-1 a `/` typed in {source:?} opened the menu");
    }
}

/// D-2. The bar over selected words gives the formats of the shortcuts.
unsafe fn format_bar(h: &H) {
    show(h, "앞 글자 뒤", 0);
    assert!(shown(h, "StologyFormatBar").is_none(), "D-2 the bar is shown with only a caret");
    select(h, 2, 2);
    let bar = shown(h, "StologyFormatBar").expect("D-2 no bar over the selection");
    let line = rect_of(h, 2, 2);
    assert!(bar.frame().origin.y != line.origin.y && (bar.frame().origin.y + bar.frame().size.height <= line.origin.y || bar.frame().origin.y >= line.origin.y + line.size.height), "D-2 the bar covers the selection: {:?} {line:?}", bar.frame());
    let buttons: Vec<Retained<NSButton>> = bar.subviews().into_iter().filter_map(|view| view.downcast::<NSButton>().ok()).collect();
    assert_eq!(buttons.len(), 7);
    buttons[0].performClick(None);
    assert_eq!(string(h), "앞 **글자** 뒤", "D-2 the first button did not make the words bold");
    assert_eq!(h.text.string().substringWithRange(selection(h)).to_string(), "글자");
    assert!(shown(h, "StologyFormatBar").is_some(), "D-2 the bar left a selection it changed");
    buttons[0].performClick(None);
    assert_eq!(string(h), "앞 글자 뒤");
    buttons[5].performClick(None);
    assert_eq!(string(h), "앞 <mark>글자</mark> 뒤");
    // A caret, a selection of code and the source view have no bar.
    select(h, 0, 0);
    assert!(shown(h, "StologyFormatBar").is_none(), "D-2 the bar stayed over a caret");
    let source = "```\ncode\n```\n";
    show(h, source, 0);
    select(h, u16pos(source, "code"), 4);
    assert!(shown(h, "StologyFormatBar").is_none(), "D-2 the bar is shown over code");
}

const SNAPSHOT_NOTE: &str = "# 세포 호흡\n\n포도당을 분해해 **ATP**를 만드는 과정이다. <mark>세 단계</mark>로 나뉜다.\n\n## 단계\n\n1. 해당 과정\n2. 시트르산 회로\n3. 산화적 인산화\n\n- 세포질에서 일어난다\n- 산소가 필요 없다\n  - 중첩 항목\n\n- [ ] 복습하기\n- [x] 정리하기\n\n> 미토콘드리아는 세포의 발전소다.\n\n```python\nprint(\"ATP\")\n```\n\n| 단계 | 장소 | ATP |\n| --- | --- | --- |\n| 해당 과정 | 세포질 | 2 |\n| 시트르산 회로 | 기질 | 2 |\n\n---\n\n마지막 문단이다.\n다음 줄은 Enter 한 번으로 썼다.\n";

fn main() {
    std::panic::set_hook(Box::new(|info| {
        PANICS.fetch_add(1, Ordering::SeqCst);
        eprintln!("{info}");
    }));
    unsafe {
        let mtm = MainThreadMarker::new().expect("main thread");
        let app = NSApplication::sharedApplication(mtm);
        // The app draws light whatever the system is set to (main.rs).
        app.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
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
            NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable, NSBackingStoreType::Buffered, false,
        );
        window.setContentView(Some(&scroll));
        assert!(window.makeFirstResponder(Some(&text)));
        let h = H { text, window };
        // `SNAPSHOT=<file.png>` draws a note of every kind of block into that
        // file and runs no check: `SNAPSHOT_NOTE=<file.md>` draws that note.
        if let Ok(output) = std::env::var("SNAPSHOT") {
            let note = match std::env::var("SNAPSHOT_NOTE") {
                Ok(path) => std::fs::read_to_string(path).expect("the note to draw"),
                Err(_) => SNAPSHOT_NOTE.to_owned(),
            };
            show(&h, &note, 0);
            // `SNAPSHOT_KEYS=<text>` types at the end of the note and
            // `SNAPSHOT_SELECT=<words>` selects them: the note keeps the
            // keyboard, so the `/` menu or the bar is in the picture.
            let keys = std::env::var("SNAPSHOT_KEYS").ok();
            let words = std::env::var("SNAPSHOT_SELECT").ok();
            if let Some(keys) = &keys {
                let end = h.text.string().length();
                select(&h, end, 0);
                type_keys(&h, keys);
            }
            if let Some(words) = &words {
                select(&h, u16pos(&note, words), words.encode_utf16().count());
            }
            if keys.is_none() && words.is_none() {
                let _: bool = msg_send![&*h.window, makeFirstResponder: std::ptr::null::<AnyObject>()];
            }
            spin(0.05);
            let view = h.window.contentView().unwrap();
            view.layoutSubtreeIfNeeded();
            let bitmap = view.bitmapImageRepForCachingDisplayInRect(view.bounds()).unwrap();
            view.cacheDisplayInRect_toBitmapImageRep(view.bounds(), &bitmap);
            let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &objc2_foundation::NSDictionary::new()).unwrap();
            assert!(png.writeToFile_atomically(&NSString::from_str(&output), true));
            println!("SNAPSHOT {output}: no check ran.");
            return;
        }
        let checks: &[(&str, unsafe fn(&H))] = &[
            ("H-1 commands during a composition", commands_during_composition),
            ("H-2 drawings follow the lines", drawings_follow_lines),
            ("R-1 conversions that misfired", misfires),
            ("R-2 conversions taken back", conversions_taken_back),
            ("R-3 marks around a selection", wraps),
            ("R-4 pairs", pairs),
            ("R-5 marks that hold", marks_hold),
            ("R-6 highlight and pasted links", highlight_and_links),
            ("R-7 fresh typing context", fresh_typing_context),
            ("S-3 repeated line endings", repeated_line_endings),
            ("S-4 short note after scroll", short_note_after_scroll),
            ("D-3 diagram focus", diagram_focus),
            ("S-1 spacing", spacing),
            ("S-2 room under the last line", end_room),
            ("D-1 the / menu", slash_menu),
            ("D-2 the bar over a selection", format_bar),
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
        match &only {
            Some(only) => println!("ONLY {only}: the other checks did not run."),
            None => println!("PASS: editor feel regressions."),
        }
        println!("NOT TESTED: a real keyboard, the macOS input method or the pointer.");
    }
}
