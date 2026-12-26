//! Reproducible native API smoke test. Does not replace real keyboard/IME QA.
//! cargo run --manifest-path local-app/ui/Cargo.toml --example editor-smoke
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
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSDictionary, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
unsafe fn font_at(text: &NSTextView, index: usize) -> Retained<NSFont> {
    let storage = text.textStorage().unwrap();
    msg_send![&*storage,attribute:NSFontAttributeName,atIndex:index,effectiveRange:std::ptr::null_mut::<NSRange>()]
}
unsafe fn color_at(text: &NSTextView, index: usize) -> Retained<NSColor> {
    let storage = text.textStorage().unwrap();
    msg_send![&*storage,attribute:NSForegroundColorAttributeName,atIndex:index,effectiveRange:std::ptr::null_mut::<NSRange>()]
}
unsafe fn native_insert(text: &NSTextView, value: &str) {
    let range: NSRange = msg_send![text, selectedRange];
    let _: () = msg_send![text,insertText:&*NSString::from_str(value),replacementRange:range];
}
unsafe fn code_language_button(text: &NSTextView) -> Retained<NSView> {
    text.subviews()
        .iter()
        .find(|v| {
            let found: bool = msg_send![&**v,isKindOfClass:class!(StologyCodeLanguageButton)];
            found
        })
        .expect("code language menu missing")
}
unsafe fn table_count(text: &NSTextView) -> usize {
    text.subviews()
        .iter()
        .filter(|v| {
            let result: bool = msg_send![&**v,isKindOfClass:class!(StologyInlineMarkdownTable)];
            result
        })
        .count()
}
unsafe fn button_count(text: &NSTextView) -> usize {
    text.subviews()
        .iter()
        .filter(|v| {
            let result: bool = msg_send![&**v,isKindOfClass:class!(NSButton)];
            result
        })
        .count()
}
fn position(source: &str, needle: &str) -> usize {
    source[..source.find(needle).unwrap()]
        .encode_utf16()
        .count()
}
fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().expect("main thread");
        let _app = NSApplication::sharedApplication(mtm);
        let directory = std::env::temp_dir().join(format!(
            "stology-editor-smoke-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let png = directory.join("pixel.png");
        std::fs::write(
            &png,
            [
                137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0,
                1, 8, 4, 0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252,
                255, 31, 0, 3, 3, 2, 0, 239, 154, 95, 91, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96,
                130,
            ],
        )
        .unwrap();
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
        let undo: Option<Retained<AnyObject>> = msg_send![&*text, undoManager];
        let undo = undo.expect("native undo manager");

        // A selected insertion point needs normal TextKit geometry even if
        // the row has no visible characters yet.
        let check_caret = |case: &str| -> NSRect {
            let selection: NSRange = msg_send![&*text, selectedRange];
            let rect: NSRect = msg_send![&*text, firstRectForCharacterRange:selection, actualRange:std::ptr::null_mut::<NSRange>()];
            assert!(rect.size.height >= 16.0, "{case}: invisible caret {rect:?}");
            text.convertRect_fromView(window.convertRectFromScreen(rect), None)
        };
        let show = |source: &str| {
            text.setString(&NSString::from_str(source));
            text.setSelectedRange(NSRange::new(source.encode_utf16().count(), 0));
            editor::style_with_base(&text, Some(&directory));
        };
        for marker in ["#", "##", "###", "####", "#####", "######", ">", "> >"] {
            show(marker);
            native_insert(&text, " ");
            assert_eq!(text.string().to_string(), format!("{marker} "));
            check_caret(marker);
        }
        show("> 인용");
        let _: () = msg_send![&*text, insertLineBreak:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), "> 인용\n> ");
        check_caret("quote continuation");
        for (source, continued) in [
            ("- 본문", "- 본문\n- "),
            ("1. 본문", "1. 본문\n2. "),
            ("- [x] 본문", "- [x] 본문\n- [ ] "),
        ] {
            show(source);
            let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
            assert_eq!(text.string().to_string(), continued);
            check_caret(continued);
        }
        // Enter ends a quote and goes one row down. The source keeps the
        // blank line that ends the quote, so a table written there, by hand
        // or from the menu, is a table.
        show("가나");
        let first = check_caret("paragraph");
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        let row = check_caret("next paragraph").origin.y - first.origin.y;
        show("> 인용");
        let quote = check_caret("quote");
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), "> 인용\n\n");
        let below = check_caret("below a quote");
        assert!((below.origin.y - quote.origin.y - row).abs() < 0.5, "Enter in a quote: {quote:?} to {below:?}, a row is {row}");
        native_insert(&text, "| a | b |\n|---|---|\n| 1 | 2 |");
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(table_count(&text), 1, "a table typed after Enter in a quote: {:?}", text.string().to_string());
        for (source, written) in [
            ("> 인용", "> 인용\n\n|  |  |\n| --- | --- |\n|  |  |\n\n"),
            ("- 항목", "- 항목\n\n|  |  |\n| --- | --- |\n|  |  |\n\n"),
        ] {
            show(source);
            let _: () = msg_send![&*text, insertNoteTable:std::ptr::null::<AnyObject>()];
            editor::style_with_base(&text, Some(&directory));
            assert_eq!(text.string().to_string(), written);
            assert_eq!(table_count(&text), 1, "a table from the menu under {source:?}");
        }
        show("> 인용");
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        let _: () = msg_send![&*text, insertNoteTable:std::ptr::null::<AnyObject>()];
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(text.string().to_string(), "> 인용\n\n|  |  |\n| --- | --- |\n|  |  |\n\n");
        assert_eq!(table_count(&text), 1, "a table from the menu after Enter in a quote");
        // Deleting all a wrapper holds takes the wrapper with it, so nothing
        // hidden is left behind. Typing over the same selection keeps it.
        for (source, typed) in [
            ("<u>한</u>", "<u>새</u>"),
            ("[한](https://example.test)", "[새](https://example.test)"),
        ] {
            show(source);
            text.setSelectedRange(NSRange::new(position(source, "한"), 1));
            let _: () = msg_send![&*text, deleteBackward:std::ptr::null::<AnyObject>()];
            assert_eq!(text.string().to_string(), "");
            check_caret("emptied wrapper");
            show(source);
            text.setSelectedRange(NSRange::new(position(source, "한"), 1));
            native_insert(&text, "새");
            assert_eq!(text.string().to_string(), typed);
        }
        for (source, separator, overlay_class) in [
            ("본문\n\n![](pixel.png)", "\n\n", class!(StologyInlineMarkdownImage)),
            ("본문\r\n\r\n| H |\r\n| --- |\r\n| X |", "\r\n\r\n", class!(StologyInlineMarkdownTable)),
        ] {
            show(source);
            text.setSelectedRange(NSRange::new(0, 0));
            editor::style_with_base(&text, Some(&directory));
            let _: () = msg_send![&*undo, removeAllActions];
            let moved = format!("{source}{separator}");
            for _ in 0..2 {
                let _: () = msg_send![&*text, moveToEndOfDocument:std::ptr::null::<AnyObject>()];
                assert_eq!(text.string().to_string(), moved);
                let overlay = text.subviews().into_iter().find(|view| view.isKindOfClass(overlay_class)).unwrap();
                let frame = overlay.frame();
                assert!(check_caret(source).origin.y >= frame.origin.y + frame.size.height - 1.0);
            }
            let _: () = msg_send![&*undo, undo];
            assert_eq!(text.string().to_string(), source);
        }
        // A missing file or a remote link is ordinary text. Jumping to
        // its end must not change the note or leave a new undo step.
        for source in [
            "본문\n\n![없음](missing.png)",
            "본문\r\n\r\n![](https://example.invalid/picture.png)",
            "![](pixel.png)\n\n![](missing.png)",
            "본문 안의 그림 ![](pixel.png)",
        ] {
            show(source);
            text.setSelectedRange(NSRange::new(0, 0));
            let _: () = msg_send![&*undo, removeAllActions];
            for _ in 0..2 {
                let _: () = msg_send![&*text, moveToEndOfDocument:std::ptr::null::<AnyObject>()];
                assert_eq!(text.string().to_string(), source);
            }
            let changed: bool = msg_send![&*undo, canUndo];
            assert!(!changed, "jump unexpectedly edited {source:?}");
        }
        let removed = directory.join("removed.png");
        std::fs::copy(&png, &removed).unwrap();
        let source = "본문\n\n![사라짐](removed.png)";
        show(source);
        assert!(font_at(&text, position(source, "사라짐")).pointSize() < 1.0);
        text.setSelectedRange(NSRange::new(0, 0));
        std::fs::remove_file(removed).unwrap();
        let _: () = msg_send![&*text, moveToEndOfDocument:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), source);
        assert!(font_at(&text, position(source, "사라짐")).pointSize() >= 1.0);
        // A valid picture at the end still gets a writing row even when
        // its view is far outside the current viewport.
        let distant = format!("{}![](pixel.png)", "본문\n".repeat(160));
        text.setString(&NSString::from_str(&distant));
        text.setSelectedRange(NSRange::new(0, 0));
        editor::style_with_base(&text, Some(&directory));
        assert!(!text.subviews().iter().any(|v| v.isKindOfClass(class!(StologyInlineMarkdownImage))));
        let _: () = msg_send![&*undo, removeAllActions];
        let _: () = msg_send![&*text, moveToEndOfDocument:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), format!("{distant}\n\n"));
        let _: () = msg_send![&*undo, undo];
        assert_eq!(text.string().to_string(), distant);
        show("");
        let _: () = msg_send![&*undo, removeAllActions];
        println!("PASS: caret geometry on empty Markdown writing rows and below end-of-document attachments.");

        // Invoke real NSTextView editing selectors. No manual style/timer tick
        // is allowed between typing and the immediate presentation assertions.
        native_insert(&text, "##");
        assert_eq!(
            font_at(&text, 0).pointSize(),
            16.0,
            "bare hashes converted before space"
        );
        native_insert(&text, " ");
        assert!(
            font_at(&text, 0).pointSize() < 0.1,
            "committed heading marker is visible"
        );
        native_insert(&text, "한글 😀 제목");
        let heading = text.string().to_string();
        assert_eq!(heading, "## 한글 😀 제목");
        assert_eq!(font_at(&text, 3).pointSize(), 24.0);
        assert!(
            font_at(&text, 0).pointSize() < 0.1,
            "active heading revealed hashes"
        );
        let _: () = msg_send![&*text, moveToBeginningOfLine:std::ptr::null::<AnyObject>()];
        let visual_start: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            visual_start.location, 3,
            "Home/Cmd-Left entered hidden heading prefix"
        );
        let _: () = msg_send![&*text, moveLeft:std::ptr::null::<AnyObject>()];
        let left_at_start: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            left_at_start.location, 3,
            "Left arrow entered hidden heading prefix at document start"
        );
        text.setSelectedRange(NSRange::new(3, 0));
        let _: () = msg_send![&*text, breakUndoCoalescing];
        let _: () = msg_send![&*undo, removeAllActions];
        let _: () = msg_send![&*text, deleteBackward:std::ptr::null::<AnyObject>()];
        assert_eq!(
            text.string().to_string(),
            "한글 😀 제목",
            "Backspace did not remove entire prefix"
        );
        let _: () = msg_send![&*undo, undo];
        assert_eq!(
            text.string().to_string(),
            heading,
            "heading Backspace undo lost source"
        );
        editor::style(&text);
        assert!(font_at(&text, 0).pointSize() < 0.1);
        text.setSelectedRange(NSRange::new(heading.encode_utf16().count(), 0));
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        native_insert(&text, "본문");
        let after_heading = text.string().to_string();
        assert_eq!(after_heading, format!("{heading}\n본문"));
        assert_eq!(
            font_at(&text, position(&after_heading, "본문")).pointSize(),
            16.0
        );

        text.setString(&NSString::from_str(""));
        text.setSelectedRange(NSRange::new(0, 0));
        editor::style(&text);
        native_insert(&text, "```java");
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), "```java\n\n```");
        let code_selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(code_selection.location, "```java\n".len());
        assert!(
            font_at(&text, 0).pointSize() < 0.1,
            "opening fence remains visible"
        );
        let _: () = msg_send![&*text, insertTab:std::ptr::null::<AnyObject>()];
        native_insert(&text, "public class Demo { String s = \"한글\"; }");
        let java = text.string().to_string();
        assert_eq!(
            java,
            "```java\n  public class Demo { String s = \"한글\"; }\n```"
        );
        let code_end: NSRange = msg_send![&*text, selectedRange];
        text.setSelectedRange(NSRange::new("```java\n".len(), 0));
        let _: () = msg_send![&*text, deleteBackward:std::ptr::null::<AnyObject>()];
        assert_eq!(
            text.string().to_string(),
            java,
            "code-start Backspace corrupted opening fence"
        );
        let after_boundary: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(after_boundary.location, "```java\n".len());
        text.setSelectedRange(code_end);
        let keyword = color_at(&text, position(&java, "public"));
        let string = color_at(&text, position(&java, "한글"));
        let same: bool = msg_send![&*keyword, isEqual:&*string];
        assert!(
            !same,
            "Java keywords and strings have no syntax distinction"
        );
        let popup = code_language_button(&text);
        let old_selection: NSRange = msg_send![&*text, selectedRange];
        let _: () = msg_send![&*popup, selectItemWithTitle:&*NSString::from_str("Plain Text")];
        let _: () = msg_send![&*popup, changeLanguage:std::ptr::null::<AnyObject>()];
        let plain = text.string().to_string();
        assert_eq!(
            plain,
            java.replacen("```java", "```text", 1),
            "language choice changed code content"
        );
        let plain_keyword = color_at(&text, position(&plain, "public"));
        let plain_string = color_at(&text, position(&plain, "한글"));
        let same: bool = msg_send![&*plain_keyword, isEqual:&*plain_string];
        assert!(same, "Plain Text kept stale language coloring");
        let new_selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            new_selection, old_selection,
            "same-length language change moved selection"
        );
        let popup = code_language_button(&text);
        let _: () = msg_send![&*popup, selectItemWithTitle:&*NSString::from_str("Python")];
        let _: () = msg_send![&*popup, changeLanguage:std::ptr::null::<AnyObject>()];
        let python = text.string().to_string();
        assert_eq!(python, java.replacen("```java", "```python", 1));
        let shifted_selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            shifted_selection.location,
            old_selection.location + 2,
            "language length change lost code caret"
        );
        let popup = code_language_button(&text);
        let _: () = msg_send![&*popup, selectItemWithTitle:&*NSString::from_str("Java")];
        let _: () = msg_send![&*popup, changeLanguage:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), java);
        let popup = code_language_button(&text);
        text.setEditable(false);
        let _: () = msg_send![&*popup, selectItemWithTitle:&*NSString::from_str("Rust")];
        let _: () = msg_send![&*popup, changeLanguage:std::ptr::null::<AnyObject>()];
        assert_eq!(
            text.string().to_string(),
            java,
            "read-only code language was modified"
        );
        text.setEditable(true);
        editor::style(&text);
        let copies = text
            .subviews()
            .iter()
            .filter(|view| {
                let copy: bool = msg_send![&**view,isKindOfClass:class!(StologyCodeCopyButton)];
                copy
            })
            .count();
        assert_eq!(copies, 1, "code copy action missing or duplicated");
        // Do not write the real user's clipboard from this API smoke process.
        let _: () = msg_send![&*text, insertLineBreak:std::ptr::null::<AnyObject>()];
        native_insert(&text, "코드 밖");
        assert_eq!(text.string().to_string(), format!("{java}\n\n코드 밖"));
        let full = text.string().to_string();
        assert_eq!(font_at(&text, position(&full, "코드 밖")).pointSize(), 16.0);

        // Switching languages must keep fence metadata, Windows line
        // endings and a selection above the code block.
        let annotated = "머리말 토론\r\n\r\n~~~  rust title=예제\r\nlet x = 1;\r\n~~~\r\n";
        text.setString(&NSString::from_str(annotated));
        editor::style(&text);
        let above = NSRange::new(0, 3);
        text.setSelectedRange(above);
        let popup = code_language_button(&text);
        let _: () = msg_send![&*popup, selectItemWithTitle:&*NSString::from_str("Python")];
        let _: () = msg_send![&*popup, changeLanguage:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), annotated.replacen("rust", "python", 1));
        let kept: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(kept, above);

        for (source, expected) in [
            ("**한😀**", "**한**"),
            ("**한**", ""),
            ("`😀`", ""),
            ("~~한~~", ""),
            ("***😀***", ""),
            ("**가👨‍👩‍👧‍👦**", "**가**"),
            (
                "[한😀](https://example.com/a_(b))",
                "[한](https://example.com/a_(b))",
            ),
        ] {
            text.setString(&NSString::from_str(source));
            text.setSelectedRange(NSRange::new(source.encode_utf16().count(), 0));
            editor::style(&text);
            let _: () = msg_send![&*text, breakUndoCoalescing];
            let _: () = msg_send![&*undo, removeAllActions];
            let _: () = msg_send![&*text, deleteBackward:std::ptr::null::<AnyObject>()];
            assert_eq!(
                text.string().to_string(),
                expected,
                "inline Backspace corrupted {source:?}"
            );
            let _: () = msg_send![&*undo, undo];
            assert_eq!(
                text.string().to_string(),
                source,
                "inline undo corrupted {source:?}"
            );
        }
        let inline = "앞 **한😀** 뒤";
        text.setString(&NSString::from_str(inline));
        editor::style(&text);
        for (from, backwards, expected) in
            [(9, true, 5), (7, false, 10), (4, true, 1), (2, false, 5)]
        {
            text.setSelectedRange(NSRange::new(from, 0));
            if backwards {
                let _: () = msg_send![&*text, moveLeft:std::ptr::null::<AnyObject>()];
            } else {
                let _: () = msg_send![&*text, moveRight:std::ptr::null::<AnyObject>()];
            }
            let moved: NSRange = msg_send![&*text, selectedRange];
            assert_eq!(
                moved.location, expected,
                "inline arrow from {from} left={backwards} entered hidden syntax"
            );
            assert_eq!(text.string().to_string(), inline);
        }

        let task = "- [x] 첫 항목";
        text.setString(&NSString::from_str(task));
        text.setSelectedRange(NSRange::new(task.encode_utf16().count(), 0));
        editor::style(&text);
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), "- [x] 첫 항목\n- [ ] ");
        let _: () = msg_send![&*text, insertNewline:std::ptr::null::<AnyObject>()];
        assert_eq!(text.string().to_string(), "- [x] 첫 항목\n");
        let _: () = msg_send![&*text, breakUndoCoalescing];
        let _: () = msg_send![&*undo, removeAllActions];

        let body = "# 한글 제목\n\n**굵게** 😀 [링크](https://example.com)\n";
        text.setString(&NSString::from_str(body));
        text.setSelectedRange(NSRange::new(3, 2));
        editor::style(&text);
        assert_eq!(text.string().to_string(), body);
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!((selection.location, selection.length), (3, 2));
        let manager: *mut AnyObject = msg_send![&*text, textLayoutManager];
        assert!(!manager.is_null(), "TextKit 2 manager absent");
        assert!(editor::locate_paragraph(&text, "굵게", 2));
        assert!(!editor::locate_paragraph(&text, "굵게", 1));

        let body = "# **굵게 *기울임***\n\n![원본](pixel.png)\n\n| 열 | 값 |\n|---|---|\n| 한글 | 1 |\n\n- [ ] 확인\n";
        text.setString(&NSString::from_str(body));
        assert!(window.makeFirstResponder(Some(&text)));
        text.setSelectedRange(NSRange::new(0, 0));
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(text.string().to_string(), body);
        let nested = font_at(&text, position(body, "기울임"));
        assert_eq!(nested.pointSize(), 30.0, "nested heading font size changed");
        let traits = NSFontManager::sharedFontManager(mtm).traitsOfFont(&nested);
        assert!(
            traits.contains(NSFontTraitMask::BoldFontMask)
                && traits.contains(NSFontTraitMask::ItalicFontMask)
        );
        let table_start = position(body, "| 열");
        let task_start = position(body, "[ ]");
        assert!(
            font_at(&text, table_start).pointSize() < 0.1,
            "inactive table source remains visible"
        );
        assert!(
            font_at(&text, task_start).pointSize() < 0.1,
            "inactive task syntax remains visible"
        );
        // A table stays a grid wherever the caret is asked to go. Its source
        // is never shown in place, and a caret sent into it comes to rest in
        // the text below.
        text.setSelectedRange(NSRange::new(table_start, 0));
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(table_count(&text), 1, "a table left its grid for the caret");
        assert!(
            font_at(&text, table_start).pointSize() < 0.1,
            "table source shown in place"
        );
        let placed: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            (placed.location, placed.length),
            (position(body, "확인"), 0),
            "a caret sent into a table did not land below it"
        );
        let table = text
            .subviews()
            .iter()
            .find(|v| {
                let result: bool = msg_send![&**v,isKindOfClass:class!(StologyInlineMarkdownTable)];
                result
            })
            .unwrap();
        // A click on the grid is for its cells. It does not open the source.
        let _: () = msg_send![&*table,mouseDown:std::ptr::null::<NSEvent>()];
        let clicked: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(
            (clicked.location, clicked.length),
            (placed.location, 0),
            "a click on the grid moved the caret into table source"
        );
        assert_eq!(table_count(&text), 1, "a click on the grid removed it");
        assert!(
            font_at(&text, table_start).pointSize() < 0.1,
            "table source shown after a click"
        );
        assert_eq!(
            text.subviews()
                .iter()
                .filter(|v| {
                    let image: bool = msg_send![&**v,isKindOfClass:class!(NSImageView)];
                    image
                })
                .count(),
            1,
            "relative image base lost during click restyle"
        );
        assert_eq!(text.string().to_string(), body);
        let attrs = text.typingAttributes();
        let typing_font: Retained<NSFont> = msg_send![&*attrs,objectForKey:NSFontAttributeName];
        assert!(
            typing_font.pointSize() > 10.0,
            "concealed font leaked into typing attributes"
        );
        text.setSelectedRange(NSRange::new(task_start, 0));
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(button_count(&text), 1, "active task must keep one checkbox");
        assert!(
            font_at(&text, task_start).pointSize() < 0.1,
            "active task reveals source marker"
        );
        text.setSelectedRange(NSRange::new(0, 0));
        editor::style_with_base(&text, Some(&directory));
        assert_eq!(
            text.string().to_string(),
            body,
            "selection-driven styles changed Markdown"
        );
        let image_count = text
            .subviews()
            .iter()
            .filter(|v| {
                let result: bool = msg_send![&**v,isKindOfClass:class!(NSImageView)];
                result
            })
            .count();
        assert_eq!(image_count, 1);
        let table_count = text
            .subviews()
            .iter()
            .filter(|v| {
                let result: bool = msg_send![&**v,isKindOfClass:class!(StologyInlineMarkdownTable)];
                result
            })
            .count();
        assert_eq!(table_count, 1);
        let buttons: Vec<_> = text
            .subviews()
            .iter()
            .filter(|v| {
                let result: bool = msg_send![&**v,isKindOfClass:class!(NSButton)];
                result
            })
            .collect();
        assert_eq!(buttons.len(), 1);
        let _: () = msg_send![&*buttons[0],performClick:std::ptr::null::<AnyObject>()];
        assert!(text.string().to_string().contains("- [x] 확인"));
        let undo: Option<Retained<AnyObject>> = msg_send![&*text, undoManager];
        let undo = undo.expect("native undo manager");
        let _: () = msg_send![&*undo, undo];
        assert_eq!(text.string().to_string(), body);
        text.setEditable(false);
        let _: () = msg_send![&*buttons[0],performClick:std::ptr::null::<AnyObject>()];
        assert_eq!(
            text.string().to_string(),
            body,
            "immutable evidence changed"
        );
        text.setEditable(true);

        // Exercise marked-text APIs; this is not a real Korean IME keystroke run.
        text.setSelectedRange(NSRange::new(0, 0));
        let _: () = msg_send![&*text,setMarkedText:&*NSString::from_str("한"),selectedRange:NSRange::new(1,0),replacementRange:NSRange::new(usize::MAX,0)];
        let marked: bool = msg_send![&*text, hasMarkedText];
        assert!(marked);
        let composing = text.string().to_string();
        let range: NSRange = msg_send![&*text, markedRange];
        editor::style(&text);
        assert_eq!(text.string().to_string(), composing);
        let after: NSRange = msg_send![&*text, markedRange];
        assert_eq!(
            (range.location, range.length),
            (after.location, after.length)
        );
        let _: () = msg_send![&*text, unmarkText];

        // Open actual native image and generated PDF views in the same process.
        let image_view = editor::preview(png.to_str().unwrap(), frame, None).unwrap();
        editor::close_preview(&image_view);
        let pdf = directory.join("source.pdf");
        let page = NSView::initWithFrame(NSView::alloc(mtm), frame);
        assert!(page
            .dataWithPDFInsideRect(frame)
            .writeToFile_atomically(&NSString::from_str(pdf.to_str().unwrap()), true));
        let pdf_view = editor::preview(pdf.to_str().unwrap(), frame, Some(1)).unwrap();
        editor::close_preview(&pdf_view);
        assert!(
            editor::preview(directory.join("missing.pdf").to_str().unwrap(), frame, None).is_err()
        );
        {
            let fixture="# 세포와 에너지\n\n엽록체는 광합성이 일어나는 세포 소기관이다.\n\n빛이 있을 때 엽록체에서 광합성이 일어난다.\n\n- [x] **광합성**과 세포 호흡 비교\n- 미토콘드리아는 ATP를 생성한다.\n\n| 개념 | 역할 |\n|---|---|\n| 엽록체 | 광합성 |\n\n> 원본과 근거를 함께 기록합니다.";
            text.setString(&NSString::from_str(fixture));
            text.setSelectedRange(NSRange::new(fixture.encode_utf16().count(), 0));
            window.makeFirstResponder(Some(&text));
            editor::style(&text);
            scroll.layoutSubtreeIfNeeded();
            let rect_at = |needle: &str| {
                let index = position(fixture, needle);
                let screen: NSRect = msg_send![&*text,firstRectForCharacterRange:NSRange::new(index,1),actualRange:std::ptr::null_mut::<NSRange>()];
                text.convertRect_fromView(window.convertRectFromScreen(screen), None)
            };
            let checkbox = text
                .subviews()
                .iter()
                .find(|v| {
                    let yes: bool = msg_send![&**v,isKindOfClass:class!(NSButton)];
                    yes
                })
                .unwrap();
            let table = text
                .subviews()
                .iter()
                .find(|v| {
                    let yes: bool =
                        msg_send![&**v,isKindOfClass:class!(StologyInlineMarkdownTable)];
                    yes
                })
                .unwrap();
            let checklist = rect_at("광합성**과");
            let preceding = rect_at("미토콘드리아는");
            let following = rect_at("원본과 근거");
            println!(
                "GEOMETRY checkbox={:?} checklist={:?} preceding={:?} table={:?} following={:?}",
                checkbox.frame(),
                checklist,
                preceding,
                table.frame(),
                following
            );
            assert!(
                (checkbox.frame().origin.y - checklist.origin.y).abs() < 6.0,
                "checkbox placed on another paragraph"
            );
            assert!(
                table.frame().origin.y >= preceding.origin.y + preceding.size.height,
                "table overlaps preceding visible line"
            );
            assert!(
                table.frame().origin.y + table.frame().size.height <= following.origin.y,
                "table overlaps following visible line"
            );
            assert_eq!(text.string().to_string(), fixture);
            if let Ok(output) = std::env::var("STOLOGY_EDITOR_CAPTURE") {
                let bitmap = scroll
                    .bitmapImageRepForCachingDisplayInRect(scroll.bounds())
                    .expect("offscreen bitmap");
                scroll.cacheDisplayInRect_toBitmapImageRep(scroll.bounds(), &bitmap);
                let png = bitmap
                    .representationUsingType_properties(
                        NSBitmapImageFileType::PNG,
                        &NSDictionary::new(),
                    )
                    .expect("PNG export");
                assert!(png.writeToFile_atomically(&NSString::from_str(&output), true));
                println!("CAPTURE: {output}");
            }
        }
        // Verify actual TextKit geometry, including a wrapped list item. Extra
        // item/paragraph spacing must not become spacing on every wrapped row.
        {
            let fixture = format!(
                "### 첫 제목\n본문 첫째\n본문 둘째\n\n1. 첫 항목\n2. 두 번째 {}끝표시\n- [ ] 확인 항목\n### 다음 제목\n마지막 본문\n```rust\nlet value = 1;\n```\n",
                "한글과 이모지 😀로 길게 이어지는 설명 ".repeat(12),
            );
            text.setString(&NSString::from_str(&fixture));
            text.setSelectedRange(NSRange::new(fixture.encode_utf16().count(), 0));
            editor::style(&text);
            scroll.layoutSubtreeIfNeeded();
            let rect_at = |needle: &str| {
                let screen: NSRect = msg_send![&*text,firstRectForCharacterRange:NSRange::new(position(&fixture, needle),1),actualRange:std::ptr::null_mut::<NSRange>()];
                text.convertRect_fromView(window.convertRectFromScreen(screen), None)
            };
            let paragraph_at = |needle: &str| -> Retained<NSParagraphStyle> {
                let storage = text.textStorage().unwrap();
                msg_send![&*storage,attribute:NSParagraphStyleAttributeName,atIndex:position(&fixture, needle),effectiveRange:std::ptr::null_mut::<NSRange>()]
            };
            let body_pitch = rect_at("본문 둘째").origin.y - rect_at("본문 첫째").origin.y;
            let item_pitch = rect_at("두 번째").origin.y - rect_at("첫 항목").origin.y;
            // An 18pt line with 6pt line spacing, then paragraph or item spacing.
            assert!((body_pitch - 34.0).abs() < 0.1, "body pitch: {body_pitch}");
            assert!((item_pitch - 28.0).abs() < 0.1, "list pitch: {item_pitch}");
            let wrap_height = rect_at("끝표시").origin.y - rect_at("두 번째").origin.y;
            assert!(wrap_height >= 24.0);
            assert!((wrap_height / 24.0 - (wrap_height / 24.0).round()).abs() < 0.01, "wrapped list height: {wrap_height}");
            // A heading keeps the spacing of body text: none before, 10pt after.
            assert_eq!(paragraph_at("첫 제목").paragraphSpacingBefore(), 0.0);
            assert_eq!(paragraph_at("다음 제목").paragraphSpacingBefore(), 0.0);
            assert_eq!(paragraph_at("다음 제목").paragraphSpacing(), 10.0);
            assert_eq!(paragraph_at("두 번째").paragraphSpacing(), 4.0);
            assert_eq!(paragraph_at("확인 항목").paragraphSpacing(), 0.0);
            // A blank line has the caret of a line of text: what a line of
            // text has as line spacing stands before it. The one that parts
            // two blocks has no room below it.
            let blank = paragraph_at("\n1. 첫 항목");
            assert_eq!((blank.paragraphSpacingBefore(), blank.lineSpacing(), blank.paragraphSpacing()), (6.0, 0.0, 0.0));
            let blank_pitch = rect_at("첫 항목").origin.y - rect_at("본문 둘째").origin.y;
            assert!((blank_pitch - (2.0 * body_pitch - 10.0)).abs() < 0.1, "blank line pitch: {blank_pitch}");
            assert_eq!(paragraph_at("let value").paragraphSpacing(), 0.0);
            assert_eq!(text.string().to_string(), fixture);
            println!("PASS: B note spacing; body pitch={body_pitch}, item pitch={item_pitch}, wrapped height={wrap_height}; heading/blank/task/code boundaries and source preserved.");
        }
        {
            let source = "본문\n### ";
            text.setString(&NSString::from_str(source));
            let selection = NSRange::new(source.encode_utf16().count(), 0);
            text.setSelectedRange(selection);
            editor::style(&text);
            let placeholder = text.subviews().into_iter()
                .find(|view| {
                    let yes: bool = msg_send![&**view,isKindOfClass:class!(StologyHeadingPlaceholder)];
                    yes
                })
                .expect("empty heading placeholder");
            let screen: NSRect = msg_send![&*text,firstRectForCharacterRange:selection,actualRange:std::ptr::null_mut::<NSRange>()];
            let caret = text.convertRect_fromView(window.convertRectFromScreen(screen), None);
            assert!((placeholder.frame().origin.y - caret.origin.y).abs() < 6.0,
                "heading placeholder {:?} does not follow its caret {caret:?}", placeholder.frame());
            println!("PASS: empty heading placeholder follows spaced heading caret.");
        }
        text.setString(&NSString::from_str(""));
        editor::style(&text);
        let remaining = text
            .subviews()
            .iter()
            .filter(|v| {
                let button: bool = msg_send![&**v,isKindOfClass:class!(NSButton)];
                let image: bool = msg_send![&**v,isKindOfClass:class!(NSImageView)];
                button || image
            })
            .count();
        assert_eq!(remaining, 0, "blank document retained overlays");
        window.setContentView(None);
        std::fs::remove_dir_all(directory).unwrap();
        println!("PASS: native TextKit2; immediate heading input/Backspace/undo; heading Enter; code fence/Tab/ShiftEnter; language menu and color updates; task continuation/exit; Unicode/selection; paragraph evidence; active/inactive table and task presentation; click-to-source; nested heading traits; local image/table source retention; checkbox/undo/read-only guard; marked-text API guard; image/PDF preview; blank overlay cleanup.");
        println!(
            "NOT TESTED: real keyboard Korean IME, PPTX Quick Look rendering, visual layout QA."
        );
    }
}
