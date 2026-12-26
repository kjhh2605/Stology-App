//! selectAll: scope regression (code first, then every block of the note). Real Cmd+A/menu routing is verified in GUI QA.
//! cargo run --locked --manifest-path app/ui/Cargo.toml --example code-selection-smoke
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/scrollbar.rs"]
#[allow(dead_code)]
mod scrollbar;
#[path = "../src/font.rs"]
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

use objc2::{msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};
use std::ops::Range;

fn native_range(source: &str, bytes: Range<usize>) -> NSRange {
    NSRange::new(
        source[..bytes.start].encode_utf16().count(),
        source[bytes].encode_utf16().count(),
    )
}

unsafe fn select_all(text: &NSTextView) -> NSRange {
    let _: () = msg_send![text, selectAll:std::ptr::null::<AnyObject>()];
    msg_send![text, selectedRange]
}

unsafe fn fixture(text: &NSTextView, source: &str, selection: Range<usize>) {
    text.setString(&NSString::from_str(source));
    text.setSelectedRange(native_range(source, selection));
    editor::style(text);
}

/// ⌘A that takes the note: every block of it is selected, as blocks.
unsafe fn assert_whole_note(text: &NSTextView, what: &str) {
    assert_eq!(select_all(text).length, 0, "{what}: the blocks hold the selection, the text a caret");
    assert!(editor::selected_block_count(text) >= 2, "{what}: the note's blocks are selected");
}

unsafe fn assert_scoped(text: &NSTextView, source: &str, content: &str, selection: Range<usize>) {
    fixture(text, source, selection.clone());
    let start = source.find(content).expect("fixture code content");
    let expected = native_range(source, start..start + content.len());
    assert_eq!(select_all(text), expected, "wrong code scope: {source:?}");
    // The second press goes on to the note. Where it can be written in,
    // every block is selected and the text keeps a caret; a note that is
    // only read selects its text.
    if text.isEditable() {
        assert_whole_note(text, "the second select-all");
    } else {
        assert_eq!(select_all(text), NSRange::new(0, source.encode_utf16().count()), "the second select-all in a read-only note");
        assert_eq!(editor::selected_block_count(text), 0);
    }
    // Back in the code, one press selects the code again.
    fixture(text, source, selection);
    assert_eq!(editor::selected_block_count(text), 0);
    assert_eq!(select_all(text), expected, "wrong code scope: {source:?}");
    assert_eq!(
        text.string().to_string(),
        source,
        "selection changed Markdown"
    );
}

fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().expect("main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
        let (scroll, text) = editor::make_editor(frame);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setContentView(Some(&scroll));
        assert!(window.makeFirstResponder(Some(&text)));

        let source = "앞 😀\n\n```rust\nfn first() {}\n```\n\n중간\n\n```python\nprint(\"한글 😀\")\nprint(2)\n```\n\n끝";
        let code = "print(\"한글 😀\")\nprint(2)";
        let start = source.find(code).unwrap();
        assert_scoped(&text, source, code, start..start);
        let korean = source.find("한글").unwrap();
        assert_scoped(&text, source, code, korean..korean + "한글 😀".len());
        assert_scoped(&text, source, code, start + code.len()..start + code.len());
        assert_scoped(&text, source, code, start..start + code.len() + 1);

        // The selected code alone is replaceable; fence, first block and prose survive.
        let undo: Retained<AnyObject> = msg_send![&*text, undoManager];
        let _: () = msg_send![&*text, breakUndoCoalescing];
        let _: () = msg_send![&*undo, removeAllActions];
        let _: () = msg_send![&*text, insertText:&*NSString::from_str("replacement()"), replacementRange:NSRange::new(usize::MAX, 0)];
        assert_eq!(
            text.string().to_string(),
            source.replacen(code, "replacement()", 1)
        );
        let _: () = msg_send![&*undo, undo];
        assert_eq!(
            text.string().to_string(),
            source,
            "scoped replacement undo changed surrounding Markdown"
        );

        let crlf = "앞 😀\r\n\r\n~~~java\r\nString text = \"한글\";\r\nint n = 2;\r\n~~~\r\n\r\n뒤";
        let code = "String text = \"한글\";\r\nint n = 2;";
        let start = crlf.find(code).unwrap();
        assert_scoped(&text, crlf, code, start..start + 6);

        // Replacing quoted code must not take the line out of the quote.
        for (note, body) in [
            ("> ~~~rust\n> old\n> ~~~\n\n뒤", "old"),
            ("> > ~~~\r\n>>   old\r\n> > 글 😀\r\n> > ~~~\r\n\r\n뒤", "  old\r\n> > 글 😀"),
            ("앞\n\n> - ~~~\n>   old\n>   ~~~", "old"),
            ("앞\n\n- ~~~\n  old\n  ~~~", "old"),
            ("앞\n\n1. 글\n   ~~~\n     old\n   ~~~", "  old"),
            ("앞\n\n> ~~~\n> old\n뒤", "old"),
            ("앞\n\n> ~~~\n> old\n", "old\n"),
            ("앞\n\n  ~~~\n  > old  \n  ~~~", "  > old  "),
        ] {
            let at = note.find("old").unwrap();
            assert_scoped(&text, note, body, at..at);
            let _: () = msg_send![&*text, breakUndoCoalescing];
            let _: () = msg_send![&*undo, removeAllActions];
            let _: () = msg_send![&*text, insertText:&*NSString::from_str("x"), replacementRange:NSRange::new(usize::MAX, 0)];
            assert_eq!(text.string().to_string(), note.replace(body, "x"), "{note:?}");
            let _: () = msg_send![&*undo, undo];
            assert_eq!(text.string().to_string(), note, "{note:?}");
        }

        // An unfinished closing fence still has selectable code to EOF.
        let unclosed = "설명\n\n```js\nconst 값 = \"😀\";\n";
        let code = "const 값 = \"😀\";\n";
        let start = unclosed.find(code).unwrap();
        assert_scoped(&text, unclosed, code, start..start);

        // An empty code block has no code to take: ⌘A takes the note, and
        // the Markdown stays as it is.
        for empty in ["앞\n\n```java\n\n```\n\n뒤", "앞\n\n```java\n```\n\n뒤"] {
            let body = empty.find("```java\n").unwrap() + "```java\n".len();
            fixture(&text, empty, body..body);
            assert_whole_note(&text, "select-all in an empty code block");
            assert_eq!(text.string().to_string(), empty, "selection changed Markdown");
        }

        // Read-only evidence can still select/copy its code independently.
        let readonly = "앞\n\n```rust\nlet answer = 42;\n```\n\n뒤";
        let code = "let answer = 42;";
        let start = readonly.find(code).unwrap();
        text.setEditable(false);
        assert_scoped(&text, readonly, code, start..start);
        text.setEditable(true);

        // From a paragraph, and from a selection that spans blocks, ⌘A takes the note.
        fixture(&text, source, 0..0);
        assert_whole_note(&text, "select-all in a paragraph");
        let second = source.find("print(").unwrap();
        fixture(&text, source, source.find("중간").unwrap()..second + 5);
        assert_whole_note(&text, "select-all from a selection across blocks");
        // A fence that is still being typed is a line like any other.
        let not_committed = "앞\n\n```java";
        fixture(
            &text,
            not_committed,
            not_committed.len()..not_committed.len(),
        );
        assert_whole_note(&text, "select-all on an uncommitted fence");
        assert_eq!(text.string().to_string(), not_committed);

        window.setContentView(None);
        println!("PASS: code-only selectAll on the first press and the whole note on the second, partial selection, second block and Unicode, CRLF, quoted/nested/empty/imported-empty/unclosed blocks, read-only, replacement+Undo, whole-note selection from prose and across blocks.");
        println!("NOT TESTED: real Cmd+A/menu event routing, clipboard or actual IME keyboard input.");
    }
}
