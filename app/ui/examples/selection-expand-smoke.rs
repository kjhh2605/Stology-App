//! Native expandSelection: (⌘D) regression against AppKit's real word ranges.
//! cargo run --manifest-path app/ui/Cargo.toml --example selection-expand-smoke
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

use objc2::{msg_send, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};

/// Put the caret at `|` and return what one ⌘D selects.
unsafe fn expanded(text: &NSTextView, marked: &str) -> String {
    let caret = marked.find('|').expect("caret mark");
    let source = marked.replacen('|', "", 1);
    text.setString(&NSString::from_str(&source));
    text.setSelectedRange(NSRange::new(source[..caret].encode_utf16().count(), 0));
    editor::style(text);
    let _: () = msg_send![text, expandSelection:std::ptr::null::<AnyObject>()];
    let selected: NSRange = msg_send![text, selectedRange];
    assert_eq!(text.string().to_string(), source, "selection changed Markdown");
    let units: Vec<u16> = source.encode_utf16().skip(selected.location).take(selected.length).collect();
    String::from_utf16(&units).expect("selection splits a character")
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

        for (marked, expected) in [
            // Inside or in front of a word: that word.
            ("세포 호|흡은 중요하다", "호흡은"),
            ("세포 |호흡은 중요하다", "호흡은"),
            ("cell res|piration matters", "respiration"),
            // At the end of a word the caret still touches it: never the space after it.
            ("세포| 호흡은 중요하다", "세포"),
            ("cell| respiration matters", "cell"),
            // Punctuation after the caret.
            ("세포 호흡|, 그리고 광합성.", "호흡"),
            ("(cell respiration|) matters", "respiration"),
            // End of a line and end of the note.
            ("세포 호흡|\n다음 줄", "호흡"),
            ("first line|\nsecond", "line"),
            ("다음 줄|", "줄"),
            // Punctuation is not a word: the smallest structure, never spacing alone.
            ("세포 호흡은 중요하다.|\n다음 줄", "세포 호흡은 중요하다."),
            ("cell,| respiration\nnext", "cell, respiration"),
            // A sign the caret touches is taken alone; a word beside it comes first.
            ("다음 |→ 단계", "→"),
            ("다음 →| 단계", "→"),
            ("좋아요 😀|", "😀"),
            ("끝 ❤️|\n다음", "❤️"),
            ("세포|→ 호흡", "세포"),
            ("세포 →|호흡", "호흡"),
            // An empty line holds nothing to select.
            ("앞 문단\n|\n뒤 문단", ""),
            ("앞 문단\n|", ""),
            ("앞\n\n```rust\na\n|\nb\n```\n\n뒤", ""),
        ] {
            assert_eq!(expanded(&text, marked), expected, "{marked:?}");
        }

        let press = |text: &NSTextView| {
            let _: () = msg_send![text, expandSelection:std::ptr::null::<AnyObject>()];
        };
        // The selected text and the number of blocks selected as blocks.
        let state = |text: &NSTextView, source: &str| {
            let selected: NSRange = msg_send![text, selectedRange];
            let units: Vec<u16> = source.encode_utf16().skip(selected.location).take(selected.length).collect();
            (String::from_utf16(&units).unwrap(), editor::selected_block_count(text))
        };
        let show = |text: &NSTextView, source: &str, caret: usize| {
            text.setString(&NSString::from_str(source));
            text.setSelectedRange(NSRange::new(source[..caret].encode_utf16().count(), 0));
            editor::style(text);
        };

        // Text grows to the whole line, then the line is selected as a block,
        // then the blocks of its paragraph, and last every block of the note.
        let source = "첫 문장. 둘째 문장.\n이어지는 줄\n\n끝 문단\n";
        show(&text, source, 0);
        for expected in [
            ("첫", 0),
            ("첫 문장.", 0),
            ("첫 문장. 둘째 문장.", 0),
            ("", 1),
            ("", 2),
            ("", 3),
            ("", 3),
        ] {
            press(&text);
            assert_eq!(state(&text, source), (expected.0.to_string(), expected.1));
        }

        // Blocks chosen with the mouse grow the same way.
        show(&text, source, 0);
        let second = source.find("이어지는").unwrap();
        assert!(editor::reveal_blocks(&text, &[second..source.find("\n끝").unwrap()], &["이어지는 줄".to_string()]));
        assert_eq!(editor::selected_block_count(&text), 1);
        press(&text);
        assert_eq!(state(&text, source), (String::new(), 2));
        press(&text);
        assert_eq!(state(&text, source), (String::new(), 3));

        // An empty line stays empty however often ⌘D is pressed.
        show(&text, source, source.find("\n\n").unwrap() + 1);
        for _ in 0..3 {
            press(&text);
            assert_eq!(state(&text, source), (String::new(), 0));
        }

        // A quote or list line. The hidden prefix stays out of a text
        // selection, so after the line's text comes the block itself; then
        // the blocks around it and every block of the note, where it rests.
        // Each entry is the selected text and the blocks selected as blocks.
        let walk = |text: &NSTextView, source: &str, word: &str| {
            show(text, source, source.find(word).unwrap());
            let mut seen: Vec<(String, Vec<String>)> = Vec::new();
            for _ in 0..12 {
                press(text);
                let blocks = editor::note_excerpt(text, "노트").map_or(Vec::new(), |excerpt| {
                    excerpt.blocks.iter().map(|range| source[range.clone()].to_string()).collect()
                });
                seen.push((state(text, source).0, blocks));
            }
            // Twelve presses end at rest: the last steps repeat.
            assert_eq!(seen[10], seen[11], "{source:?} never rests: {seen:?}");
            seen.dedup();
            seen
        };
        let step = |selected: &str, blocks: &[&str]| (selected.to_string(), blocks.iter().map(|block| block.to_string()).collect::<Vec<_>>());
        for (source, word, expected) in [
            ("앞 줄\n> 인용\n다음\n", "인용", vec![step("인용", &[]), step("", &["> 인용\n"]), step("", &["> 인용\n", "다음\n"]), step("", &["앞 줄\n", "> 인용\n", "다음\n"])]),
            ("앞 줄\n- 인용\n다음\n", "인용", vec![step("인용", &[]), step("", &["- 인용\n"]), step("", &["- 인용\n", "다음\n"]), step("", &["앞 줄\n", "- 인용\n", "다음\n"])]),
            ("앞 줄\n1. 인용\n다음\n", "인용", vec![step("인용", &[]), step("", &["1. 인용\n"]), step("", &["1. 인용\n", "다음\n"]), step("", &["앞 줄\n", "1. 인용\n", "다음\n"])]),
            ("앞 줄\n- [ ] 인용\n다음\n", "인용", vec![step("인용", &[]), step("", &["- [ ] 인용\n"]), step("", &["- [ ] 인용\n", "다음\n"]), step("", &["앞 줄\n", "- [ ] 인용\n", "다음\n"])]),
            // The quote takes the hidden blank line that ends it.
            ("앞 줄\n> 인용\n\n다음\n", "인용", vec![step("인용", &[]), step("", &["> 인용\n\n"]), step("", &["앞 줄\n", "> 인용\n\n", "다음\n"])]),
            // Marks around a word are taken whole, as before.
            ("앞 줄\n> 글 **굵게** 끝\n\n다음\n", "굵게", vec![step("굵게", &[]), step("**굵게**", &[]), step("글 **굵게** 끝", &[]), step("", &["> 글 **굵게** 끝\n\n"]), step("", &["앞 줄\n", "> 글 **굵게** 끝\n\n", "다음\n"])]),
            // A note of one such line shows without its prefix, so its block
            // is where ⌘D rests: that is the whole note already.
            ("- 인용", "인용", vec![step("인용", &[]), step("", &["- 인용"])]),
            ("> 인용", "인용", vec![step("인용", &[]), step("", &["> 인용"])]),
        ] {
            assert_eq!(walk(&text, source, word), expected, "{source:?}");
        }
        // The text step still leaves the prefix alone: typing keeps the quote.
        let quoted = "앞 줄\n> 인용\n다음\n";
        show(&text, quoted, quoted.find("인용").unwrap());
        press(&text);
        let selected: NSRange = msg_send![&*text, selectedRange];
        let _: () = msg_send![&*text, insertText:&*NSString::from_str("새 글"), replacementRange:selected];
        assert_eq!(text.string().to_string(), "앞 줄\n> 새 글\n다음\n");

        // A note that cannot be edited and the Markdown source view have no
        // block selection: the text grows through the paragraph to the note.
        for raw in [false, true] {
            show(&text, source, 0);
            if raw { editor::set_raw_view(&text, true); } else { text.setEditable(false); }
            let mut seen = Vec::new();
            for _ in 0..8 {
                press(&text);
                let (selected, blocks) = state(&text, source);
                assert_eq!(blocks, 0);
                seen.push(selected);
            }
            if raw { editor::set_raw_view(&text, false); } else { text.setEditable(true); }
            assert!(seen.contains(&"첫 문장. 둘째 문장.\n이어지는 줄".to_string()), "{seen:?}");
            assert_eq!(seen.last().map(String::as_str), Some(source));
        }
        println!("selection-expand-smoke: ok");
    }
}
