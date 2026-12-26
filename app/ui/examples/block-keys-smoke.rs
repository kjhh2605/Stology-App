//! Block selection and block moves from the keyboard: ⌘A, Escape, the arrows,
//! ⌘⇧↑/↓, typing and pasting over blocks, and the handle with Shift and ⌘.
//! STOLOGY_DATA_DIR=<temp dir> cargo run --locked --manifest-path app/ui/Cargo.toml --example block-keys-smoke
//!
//! Proves what the editor does with the key and pointer events AppKit would
//! send it, in a window that is never shown. Does not prove the menu and key
//! routing of the running app, a real input method, or what the caret and
//! the selection look like on screen. `STOLOGY_BLOCK_KEYS_CAPTURE=<dir>`
//! writes pictures of the selection for a look by eye.
//! `STOLOGY_BLOCK_BENCH=1` runs only the warm event timings in a 3,000-line
//! note, excluding drawing and the pasteboard. Use `--release` for comparisons.
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/editor.rs"]
#[allow(dead_code)]
mod editor;
#[path = "../src/font.rs"]
mod font;
#[path = "../src/pdf_annotations.rs"]
#[allow(dead_code)]
mod pdf_annotations;
#[path = "../src/pdf_save.rs"]
#[allow(dead_code)]
mod pdf_save;
#[path = "../src/pdf_session.rs"]
#[allow(dead_code)]
mod pdf_session;
#[path = "../src/scrollbar.rs"]
#[allow(dead_code)]
mod scrollbar;
use objc2::{class, msg_send, rc::Retained, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSDictionary, NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
use std::path::Path;

/// Panics so far. The editor drops an action that panics and keeps running,
/// so a check that only reads the note afterwards can pass over one.
static PANICS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe fn overlays(text: &NSTextView, class: &objc2::runtime::AnyClass) -> Vec<NSRect> {
    let mut frames: Vec<_> = text.subviews().iter().filter(|v| v.isKindOfClass(class)).map(|v| v.frame()).collect();
    frames.sort_by(|a, b| a.origin.y.total_cmp(&b.origin.y).then(a.origin.x.total_cmp(&b.origin.x)));
    frames
}
unsafe fn images(text: &NSTextView) -> Vec<NSRect> {
    overlays(text, class!(StologyInlineMarkdownImage))
}
unsafe fn tables(text: &NSTextView) -> Vec<NSRect> {
    overlays(text, class!(StologyInlineMarkdownTable))
}
unsafe fn rect_at(text: &NSTextView, window: &NSWindow, needle: &str) -> NSRect {
    let source = text.string().to_string();
    let at = source[..source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {source:?}"))].encode_utf16().count();
    let screen: NSRect = msg_send![text, firstRectForCharacterRange:NSRange::new(at, 1), actualRange:std::ptr::null_mut::<NSRange>()];
    text.convertRect_fromView(window.convertRectFromScreen(screen), None)
}
/// Open another note, as the app does: no undo history and scrolled to the top.
unsafe fn show(text: &NSTextView, base: &Path, source: &str) {
    text.setString(&NSString::from_str(source));
    text.undoManager().unwrap().removeAllActions();
    text.setSelectedRange(NSRange::new(source.encode_utf16().count(), 0));
    editor::style_with_base(text, Some(base));
    text.sizeToFit();
    text.scrollPoint(NSPoint::ZERO);
}
unsafe fn mouse(window: &NSWindow, kind: NSEventType, point: NSPoint) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap()
}
/// Press at `from`, pass through `via` and release at the last point, the
/// way AppKit delivers a drag to the view under the press.
unsafe fn drag(view: &NSView, text: &NSTextView, window: &NSWindow, from: NSPoint, via: &[NSPoint]) {
    let to_window = |point: NSPoint| text.convertPoint_toView(point, None);
    let release = mouse(window, NSEventType::LeftMouseUp, to_window(*via.last().unwrap_or(&from)));
    // A text view tracks its own clicks and reads the release from the queue.
    window.discardEventsMatchingMask_beforeEvent(NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDragged, None);
    if via.is_empty() && view.isKindOfClass(class!(NSTextView)) {
        window.postEvent_atStart(&release, true);
    }
    let _: () = msg_send![view, mouseDown:&*mouse(window, NSEventType::LeftMouseDown, to_window(from))];
    for point in via {
        let _: () = msg_send![view, mouseDragged:&*mouse(window, NSEventType::LeftMouseDragged, to_window(*point))];
    }
    let _: () = msg_send![view, mouseUp:&*release];
}
unsafe fn click(text: &NSTextView, window: &NSWindow, point: NSPoint) {
    drag(text, text, window, point, &[]);
}
unsafe fn key(text: &NSTextView, window: &NSWindow, code: u16, characters: &str) {
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., window.windowNumber(), None,
        &NSString::from_str(characters), &NSString::from_str(characters), false, code).unwrap();
    text.keyDown(&event);
}
/// ⌘D as the window offers it to the note.
unsafe fn command_d(text: &NSTextView, window: &NSWindow) {
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::Command, 0., window.windowNumber(), None,
        &NSString::from_str("d"), &NSString::from_str("d"), false, 2).unwrap();
    assert!(text.performKeyEquivalent(&event), "⌘D reached the note");
}
unsafe fn insert(text: &NSTextView, value: &str) {
    let selection: NSRange = msg_send![text, selectedRange];
    let _: () = msg_send![text, insertText:&*NSString::from_str(value), replacementRange:selection];
}
unsafe fn caret(text: &NSTextView, window: &NSWindow) -> NSRect {
    let selection: NSRange = msg_send![text, selectedRange];
    let screen: NSRect = msg_send![text, firstRectForCharacterRange:selection, actualRange:std::ptr::null_mut::<NSRange>()];
    text.convertRect_fromView(window.convertRectFromScreen(screen), None)
}
unsafe fn image_view(text: &NSTextView) -> Retained<NSView> {
    text.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyInlineMarkdownImage))).expect("image overlay")
}
/// Hover the block that holds `needle` and return its handle.
unsafe fn handle_at(text: &NSTextView, window: &NSWindow, point: NSPoint) -> Retained<NSView> {
    let _: () = msg_send![text, mouseMoved:&*mouse(window, NSEventType::MouseMoved, text.convertPoint_toView(point, None))];
    let handle = text.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyBlockHandle))).expect("block handle");
    assert!(!handle.isHidden(), "no handle for the block at {point:?}");
    handle
}
unsafe fn undo(text: &NSTextView, base: &Path) {
    text.undoManager().unwrap().undo();
    editor::style_with_base(text, Some(base));
}
unsafe fn mid(rect: NSRect) -> NSPoint {
    NSPoint::new(rect.origin.x + rect.size.width / 2., rect.origin.y + rect.size.height / 2.)
}
unsafe fn capture(scroll: &NSScrollView, name: &str) {
    let Ok(directory) = std::env::var("STOLOGY_BLOCK_KEYS_CAPTURE") else { return };
    scroll.layoutSubtreeIfNeeded();
    let bitmap = scroll.bitmapImageRepForCachingDisplayInRect(scroll.bounds()).expect("offscreen bitmap");
    scroll.cacheDisplayInRect_toBitmapImageRep(scroll.bounds(), &bitmap);
    let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()).expect("PNG export");
    let output = format!("{directory}/{name}.png");
    assert!(png.writeToFile_atomically(&NSString::from_str(&output), true));
    println!("CAPTURE: {output}");
}

unsafe fn chord(text: &NSTextView, window: &NSWindow, code: u16, characters: &str, flags: NSEventModifierFlags) {
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, flags, 0., window.windowNumber(), None,
        &NSString::from_str(characters), &NSString::from_str(characters), false, code).unwrap();
    if flags.contains(NSEventModifierFlags::Command) && text.performKeyEquivalent(&event) { return; }
    text.keyDown(&event);
}
/// A key press with modifiers, sent as a key press only.
unsafe fn key_with(text: &NSTextView, window: &NSWindow, key: (u16, &str), flags: NSEventModifierFlags) {
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::ZERO, flags, 0., window.windowNumber(), None,
        &NSString::from_str(key.1), &NSString::from_str(key.1), false, key.0).unwrap();
    text.keyDown(&event);
}
/// Put the caret just inside the first `needle`.
unsafe fn place(text: &NSTextView, needle: &str) {
    let source = text.string().to_string();
    text.setSelectedRange(NSRange::new(source[..source.find(needle).unwrap()].encode_utf16().count() + 1, 0));
}
/// First line of each selected block that holds something.
unsafe fn picked(text: &NSTextView) -> Vec<String> {
    let source = text.string().to_string();
    editor::note_excerpt(text, "").map_or(Vec::new(), |excerpt| {
        excerpt.blocks.iter().map(|range| source[range.clone()].lines().next().unwrap_or("").to_owned()).collect()
    })
}
/// Let the run loop turn, which closes the undo group of the event before.
unsafe fn spin() {
    let run_loop: Retained<objc2::runtime::AnyObject> = msg_send![class!(NSRunLoop), currentRunLoop];
    let date: Retained<objc2::runtime::AnyObject> = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.01f64];
    let _: () = msg_send![&*run_loop, runUntilDate:&*date];
}
unsafe fn select_all(text: &NSTextView) {
    let _: () = msg_send![text, selectAll:std::ptr::null::<objc2::runtime::AnyObject>()];
}
unsafe fn selection(text: &NSTextView) -> (usize, usize) {
    let range: NSRange = msg_send![text, selectedRange];
    (range.location, range.length)
}
/// Where the caret is, as the text before it on its line.
unsafe fn before_caret(text: &NSTextView) -> String {
    let source = text.string().to_string();
    let units: Vec<u16> = source.encode_utf16().take(selection(text).0).collect();
    let before = String::from_utf16(&units).unwrap();
    before.rsplit('\n').next().unwrap_or("").to_owned()
}
/// Run with the pasteboard put back afterwards.
unsafe fn with_board<T>(run: impl FnOnce(&NSPasteboard) -> T) -> T {
    let board = NSPasteboard::generalPasteboard();
    let saved: Vec<_> = board.types().into_iter().flat_map(|types| types.to_vec())
        .filter_map(|kind| board.dataForType(&kind).map(|data| (kind, data))).collect();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&board)));
    board.clearContents();
    for (kind, data) in saved { board.setData_forType(Some(&data), &kind); }
    result.unwrap_or_else(|err| std::panic::resume_unwind(err))
}
unsafe fn copy(text: &NSTextView) {
    let _: () = msg_send![text, copy:std::ptr::null::<objc2::runtime::AnyObject>()];
}
unsafe fn paste(text: &NSTextView) {
    let _: () = msg_send![text, paste:std::ptr::null::<objc2::runtime::AnyObject>()];
}

const ESC: (u16, &str) = (53, "\u{1b}");
const UP: (u16, &str) = (126, "\u{f700}");
const DOWN: (u16, &str) = (125, "\u{f701}");
const LEFT: (u16, &str) = (123, "\u{f702}");
const RIGHT: (u16, &str) = (124, "\u{f703}");
const ENTER: (u16, &str) = (36, "\r");
const TAB: (u16, &str) = (48, "\t");
const BACKSPACE: (u16, &str) = (51, "\u{7f}");

/// Scroll between mouse events, as when carrying a block or extending a
/// selection beyond the original viewport. The note has more lines below.
unsafe fn scrolled_drags(text: &NSTextView, window: &NSWindow, base: &Path) {
    let lines: Vec<String> = (0..220).map(|i| format!("문단 {i:03}")).collect();
    let source = lines.join("\n") + "\n";
    let event = |kind, point| mouse(window, kind, text.convertPoint_toView(point, None));
    let reveal = |index: usize| {
        let byte = source.find(&lines[index]).unwrap();
        text.scrollRangeToVisible(NSRange::new(source[..byte].encode_utf16().count(), 1));
        editor::style_if_changed(text, Some(base));
        // TextKit may initially estimate the height of paragraphs above
        // the destination. Finish scrolling before the next mouse event.
        let mut rect = rect_at(text, window, &lines[index]);
        for _ in 0..4 {
            let top = (rect.origin.y - 250.).max(0.);
            text.scrollPoint(NSPoint::new(0., top));
            editor::style_if_changed(text, Some(base));
            let next = rect_at(text, window, &lines[index]);
            if next == rect { break; }
            rect = next;
        }
        let visible = text.visibleRect();
        assert!(rect.origin.y >= visible.origin.y && rect.origin.y + rect.size.height < visible.origin.y + visible.size.height);
        NSPoint::new(8., rect.origin.y + 5.)
    };
    show(text, base, &source);
    let start = reveal(2);
    let handle = handle_at(text, window, NSPoint::new(60., start.y));
    handle.mouseDown(&event(NSEventType::LeftMouseDown, mid(handle.frame())));
    handle.mouseDragged(&event(NSEventType::LeftMouseDragged, NSPoint::new(40., start.y + 12.)));
    let end = reveal(120);
    assert!(text.visibleRect().origin.y > start.y);
    handle.mouseDragged(&event(NSEventType::LeftMouseDragged, end));
    handle.mouseUp(&event(NSEventType::LeftMouseUp, end));
    let moved = text.string().to_string();
    let mut expected = lines.clone();
    let from = expected.remove(2);
    expected.insert(119, from);
    assert_eq!(moved.lines().position(|line| line == lines[2]), Some(119), "drop at the previewed line");
    assert_eq!(moved, expected.join("\n") + "\n");
    undo(text, base);
    assert_eq!(text.string().to_string(), source);

    for (from, to) in [(2, 120), (120, 2)] {
        show(text, base, &source);
        let start = reveal(from);
        text.mouseDown(&event(NSEventType::LeftMouseDown, start));
        text.mouseDragged(&event(NSEventType::LeftMouseDragged, NSPoint::new(14., start.y + 1.)));
        let end = reveal(to);
        text.mouseDragged(&event(NSEventType::LeftMouseDragged, end));
        text.mouseUp(&event(NSEventType::LeftMouseUp, end));
        assert_eq!(picked(text), lines[2..=120], "select continuously during a scroll from {from} to {to}");
        assert_eq!(text.string().to_string(), source);
    }
    select_all(text);
    key(text, window, DOWN.0, DOWN.1);
    assert_eq!(picked(text), [lines.last().unwrap().as_str()]);
    assert!(text.visibleRect().origin.y > 1_000., "↓ follows the selected last block");
    let last = rect_at(text, window, lines.last().unwrap());
    let visible = text.visibleRect();
    assert!(last.origin.y >= visible.origin.y && last.origin.y + last.size.height <= visible.origin.y + visible.size.height,
        "the selection must be on screen: {last:?}, {visible:?}");
}

/// Menu navigation stays inside the note even in a short window.
unsafe fn slash_menu(text: &NSTextView, window: &NSWindow, base: &Path) {
    let menu = || text.subviews().into_iter()
        .find(|v| v.isKindOfClass(class!(StologySlashMenu)) && !v.isHidden())
        .expect("slash menu");
    let original = window.contentView().unwrap().frame().size;
    window.setContentSize(NSSize::new(original.width, 235.));
    show(text, base, "");
    insert(text, "/");
    let visible = text.visibleRect();
    let frame = menu().frame();
    assert!(frame.origin.y >= visible.origin.y && frame.origin.y + frame.size.height <= visible.origin.y + visible.size.height,
        "the menu fits the visible note: {frame:?}, {visible:?}");
    key(text, window, UP.0, UP.1);
    capture(&text.enclosingScrollView().unwrap(), "short-menu");
    key(text, window, ENTER.0, ENTER.1);
    assert_eq!(text.string().to_string(), "---\n", "wrapped selection reaches the last command");
    window.setContentSize(original);
    show(text, base, "");
    insert(text, "/");
    key(text, window, ENTER.0, ENTER.1);
    assert_eq!(text.string().to_string(), "# ", "a new menu starts on the first row");
    show(text, base, "");
    insert(text, "/");
    let view = menu();
    let point = view.convertPoint_toView(NSPoint::new(40., 5. + 28. * 2.5), None);
    view.mouseMoved(&mouse(window, NSEventType::MouseMoved, point));
    key(text, window, ENTER.0, ENTER.1);
    assert_eq!(text.string().to_string(), "### ", "pointer and keyboard agree on the highlighted row");

    // In a narrow note all seven formatting buttons fit, including after
    // the same selection is resized. The panel never covers those words.
    show(text, base, "오늘의 복습");
    text.setSelectedRange(NSRange::new(4, 2));
    for width in [200., original.width] {
        window.setContentSize(NSSize::new(width, original.height));
        window.contentView().unwrap().layoutSubtreeIfNeeded();
        let visible = text.visibleRect();
        let bar = text.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyFormatBar)) && !v.isHidden()).unwrap();
        let frame = bar.frame();
        let line = rect_at(text, window, "복습");
        assert!(frame.origin.x >= visible.origin.x && frame.origin.x + frame.size.width <= visible.origin.x + visible.size.width,
            "format bar fits the narrow pane: {frame:?} in {visible:?}");
        assert!(frame.origin.y >= line.origin.y + line.size.height || frame.origin.y + frame.size.height <= line.origin.y);
        let buttons: Vec<_> = bar.subviews().into_iter().filter_map(|v| v.downcast::<NSButton>().ok()).collect();
        assert_eq!(buttons.len(), 7);
        assert!(buttons.iter().all(|b| b.frame().origin.x + b.frame().size.width <= frame.size.width));
        if width == 200. { capture(&text.enclosingScrollView().unwrap(), "narrow-format"); }
    }
}

unsafe fn benchmark_blocks(text: &NSTextView, window: &NSWindow, base: &Path) {
    let lines: Vec<String> = (0..3_000).map(|i| format!("복습 문단 {i:04} 여러 줄을 선택하고 이동하는 노트")).collect();
    let source = lines.join("\n") + "\n";
    show(text, base, &source);
    place(text, "문단 0000");
    let point = NSPoint::new(56., rect_at(text, window, "문단 0000").origin.y + 4.);
    let handle = handle_at(text, window, point);
    let bench = |label: &str, run: &dyn Fn()| {
        let mut times = Vec::new();
        for i in 0..14 {
            objc2::rc::autoreleasepool(|_| {
                let start = std::time::Instant::now();
                run();
                let elapsed = start.elapsed().as_secs_f64() * 1_000.;
                if i >= 3 { times.push(elapsed); }
            });
        }
        times.sort_by(f64::total_cmp);
        println!("{label}: {:.3} ms median, {:.3} ms max", times[5], times[10]);
    };
    bench("Handle click", &|| drag(&handle, text, window, mid(handle.frame()), &[]));
    assert_eq!(picked(text), [lines[0].as_str()]);
    bench("Select all 3,000 blocks", &|| select_all(text));
    assert_eq!(editor::selected_block_count(text), lines.len());
    key(text, window, ESC.0, ESC.1);
    place(text, "문단 0000");
    key(text, window, ESC.0, ESC.1);
    let extend = |key| key_with(text, window, key, NSEventModifierFlags::Shift);
    bench("Extend by five blocks and shrink back", &|| {
        for _ in 0..5 { extend(DOWN); }
        for _ in 0..5 { extend(UP); }
    });
    assert_eq!(picked(text), [lines[0].as_str()]);
    assert_eq!(text.string().to_string(), source);
    assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
    assert_eq!(PANICS.load(std::sync::atomic::Ordering::Relaxed), 0);
}

fn main() {
    unsafe {
        let report = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            report(info);
        }));
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        // Match the note window, including on a Mac using Dark Mode.
        app.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(800., 700.));
        let (scroll, text) = editor::make_editor(frame);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false);
        window.setReleasedWhenClosed(false);
        if let Some(screen) = NSScreen::mainScreen(mtm) {
            window.setFrameTopLeftPoint(NSPoint::new(0., screen.frame().origin.y + screen.frame().size.height));
        }
        window.setContentView(Some(&scroll));
        window.makeFirstResponder(Some(&text));
        let base = tempfile::tempdir().unwrap();
        if std::env::var_os("STOLOGY_BLOCK_BENCH").is_some() {
            return benchmark_blocks(&text, &window, base.path());
        }
        std::fs::write(base.path().join("a.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><rect width="200" height="120" fill="#6556D9"/></svg>"##).unwrap();
        let none = NSEventModifierFlags::empty();
        scrolled_drags(&text, &window, base.path());
        slash_menu(&text, &window, base.path());
        let command = NSEventModifierFlags::Command;
        let shift = NSEventModifierFlags::Shift;
        let press = |key: (u16, &str), flags: NSEventModifierFlags| chord(&text, &window, key.0, key.1, flags);
        let note = "# 제목\n첫 문단입니다.\n- 항목 하나\n  - 하위 항목\n- 항목 둘\n> 인용\n\n```rs\nlet a = 1;\nlet b = 2;\n```\n![그림](<a.svg> \"stology:width=200;x=0.000;wrap=0\")\n\n| 가 | 나 |\n| --- | --- |\n| 1 | 2 |\n\n마지막 문단\n";
        let every = ["# 제목", "첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "- 항목 둘", "> 인용", "```rs", "![그림](<a.svg> \"stology:width=200;x=0.000;wrap=0\")", "| 가 | 나 |", "마지막 문단"];

        // ⌘A takes the note in one press: every block, the picture, the
        // table and the code with the text.
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        select_all(&text);
        assert_eq!(picked(&text), every, "⌘A selects every block");
        assert_eq!(selection(&text).1, 0, "the blocks hold the selection, the text only a caret");
        let caret_drawn: bool = msg_send![&*text, shouldDrawInsertionPoint];
        assert!(!caret_drawn, "no caret blinks beside selected blocks");
        capture(&scroll, "select-all");
        let copied = with_board(|board| { copy(&text); board.stringForType(NSPasteboardTypeString).map(|value| value.to_string()) });
        assert_eq!(copied.as_deref(), Some(note), "⌘A ⌘C copies the note as it is written");
        press(BACKSPACE, none);
        assert_eq!(text.string().to_string(), "", "⌘A Backspace empties the note, pictures and tables too");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), note, "one undo brings the note back");
        // A second ⌘A changes nothing, and Escape lets go.
        select_all(&text);
        select_all(&text);
        assert_eq!(picked(&text), every);
        press(ESC, none);
        assert!(picked(&text).is_empty(), "Escape lets go of the blocks");
        assert_eq!(text.string().to_string(), note);

        // What is typed over the whole note takes its place.
        select_all(&text);
        press((7, "x"), none);
        assert_eq!(text.string().to_string(), "x", "a key typed over ⌘A leaves only what was typed");
        assert!(picked(&text).is_empty());
        undo(&text, base.path());
        if text.string().to_string() != note { undo(&text, base.path()); }
        assert_eq!(text.string().to_string(), note, "undo brings the note back");
        // Text that arrives without a key, as dictation does, replaces too.
        select_all(&text);
        let _: () = msg_send![&*text, insertText:&*NSString::from_str("받아쓴 글"), replacementRange:NSRange::new(usize::MAX, 0)];
        assert_eq!(text.string().to_string(), "받아쓴 글");
        // A syllable is composed where the blocks stood. (The messages an
        // input method sends, not an input method itself.)
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        press(ESC, none);
        let _: () = msg_send![&*text, setMarkedText:&*NSString::from_str("ㅎ"), selectedRange:NSRange::new(1, 0), replacementRange:NSRange::new(usize::MAX, 0)];
        let _: () = msg_send![&*text, setMarkedText:&*NSString::from_str("하"), selectedRange:NSRange::new(1, 0), replacementRange:NSRange::new(usize::MAX, 0)];
        let _: () = msg_send![&*text, insertText:&*NSString::from_str("한"), replacementRange:NSRange::new(usize::MAX, 0)];
        assert!(text.string().to_string().starts_with("# 제목\n한\n- 항목 하나\n"), "a composed syllable replaces the selected block: {:?}", text.string().to_string());

        // In a code block the first ⌘A takes the code, the second the note.
        show(&text, base.path(), note);
        place(&text, "let a");
        select_all(&text);
        let source = text.string().to_string();
        let (at, length) = selection(&text);
        let code: String = String::from_utf16(&source.encode_utf16().skip(at).take(length).collect::<Vec<_>>()).unwrap();
        assert_eq!(code.trim_end(), "let a = 1;\nlet b = 2;", "the first ⌘A in code selects the code");
        assert!(picked(&text).is_empty());
        select_all(&text);
        assert_eq!(picked(&text), every, "the second ⌘A selects the note");
        press(ESC, none);

        // Escape while writing selects the caret's block; the arrows walk.
        place(&text, "첫 문단");
        press(ESC, none);
        assert_eq!(picked(&text), ["첫 문단입니다."], "Escape selects the block the caret is in");
        capture(&scroll, "escape-block");
        press(DOWN, none);
        assert_eq!(picked(&text), ["- 항목 하나", "  - 하위 항목"], "↓ selects the next block, a list item with its items");
        press(DOWN, none);
        assert_eq!(picked(&text), ["  - 하위 항목"], "↓ from an item goes to its first deeper item");
        press(DOWN, none);
        assert_eq!(picked(&text), ["- 항목 둘"]);
        press(UP, none);
        press(UP, none);
        press(UP, none);
        assert_eq!(picked(&text), ["첫 문단입니다."], "↑ walks back");
        press(UP, none);
        press(UP, none);
        assert_eq!(picked(&text), ["# 제목"], "↑ stops at the first block");
        // Shift grows from where the selection began, and shrinks again.
        press(DOWN, none);
        press(DOWN, shift);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목"], "⇧↓ adds the next block with its items");
        press(DOWN, shift);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "- 항목 둘"], "⇧↓ passes the items already taken");
        press(UP, shift);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목"], "⇧↑ gives the last one back");
        press(UP, shift);
        assert_eq!(picked(&text), ["첫 문단입니다."]);
        press(UP, shift);
        assert_eq!(picked(&text), ["# 제목", "첫 문단입니다."], "⇧↑ past the start grows the other way");
        // ↓ from several blocks lets go of all but the last.
        press(DOWN, shift);
        press(DOWN, shift);
        press(DOWN, none);
        assert_eq!(picked(&text), ["- 항목 하나", "  - 하위 항목"], "↓ from several blocks keeps the last");
        // → leaves the blocks with the caret at their end, ← at their start.
        press(RIGHT, none);
        assert!(picked(&text).is_empty());
        assert_eq!((before_caret(&text).as_str(), selection(&text).1), ("  - 하위 항목", 0), "→ puts the caret at the end of the blocks");
        press(ESC, none);
        assert_eq!(picked(&text), ["  - 하위 항목"]);
        press(UP, none);
        press(LEFT, none);
        assert!(picked(&text).is_empty());
        // The caret cannot stand inside the hidden list marker: it is before the item's text.
        assert_eq!((before_caret(&text).as_str(), selection(&text).1), ("- ", 0), "← puts the caret at the start of the blocks");
        let _ = caret(&text, &window);
        // Enter goes back to writing at the end of the block.
        place(&text, "첫 문단");
        press(ESC, none);
        press(ENTER, none);
        assert!(picked(&text).is_empty());
        assert_eq!(before_caret(&text), "첫 문단입니다.", "Enter edits the block, the caret after its text");
        assert_eq!(text.string().to_string(), note, "Enter over a block changes nothing");
        // Enter on a code block edits the code.
        place(&text, "let a");
        press(ESC, none);
        assert_eq!(picked(&text), ["```rs"], "Escape in code selects the code block");
        press(ENTER, none);
        assert_eq!(before_caret(&text), "let b = 2;", "Enter on a code block puts the caret in the code");

        // Typing over a selected block replaces it where it stood.
        place(&text, "첫 문단");
        press(ESC, none);
        press((7, "x"), none);
        insert(&text, " 바뀐 문단");
        let typed = text.string().to_string();
        assert!(typed.starts_with("# 제목\nx 바뀐 문단\n- 항목 하나\n"), "typing replaces the selected block in place: {typed:?}");

        // Tab moves the selected list item in, ⇧Tab out; it stays selected.
        show(&text, base.path(), note);
        place(&text, "항목 둘");
        press(ESC, none);
        assert_eq!(picked(&text), ["- 항목 둘"]);
        press(TAB, none);
        assert!(text.string().to_string().contains("\n  - 항목 둘\n"), "Tab indents the selected item: {:?}", text.string().to_string());
        assert_eq!(picked(&text), ["  - 항목 둘"], "the item stays selected");
        press(TAB, shift);
        assert_eq!(text.string().to_string(), note, "⇧Tab moves it back");
        assert_eq!(picked(&text), ["- 항목 둘"]);
        press(ESC, none);

        // ⌘⇧↓ moves the line the caret is in, and the caret with it.
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        press(DOWN, command | shift);
        let moved = text.string().to_string();
        assert!(moved.starts_with("# 제목\n- 항목 하나\n  - 하위 항목\n첫 문단입니다.\n- 항목 둘\n"), "⌘⇧↓ passes the list item with its items: {moved:?}");
        assert_eq!(before_caret(&text), "첫", "the caret stays where it was in the moved line");
        assert!(picked(&text).is_empty(), "a move while writing selects nothing");
        // Each key press is an event of its own, and so an undo step of its own.
        spin();
        press(UP, command | shift);
        assert_eq!(text.string().to_string(), note, "⌘⇧↑ moves it back");
        assert_eq!(before_caret(&text), "첫");
        undo(&text, base.path());
        assert!(text.string().to_string().starts_with("# 제목\n- 항목 하나\n  - 하위 항목\n첫 문단입니다.\n"), "each move is one undo step: {:?}", text.string().to_string());
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), note);
        // A list item moves with its deeper items.
        place(&text, "항목 하나");
        press(DOWN, command | shift);
        assert!(text.string().to_string().starts_with("# 제목\n첫 문단입니다.\n- 항목 둘\n- 항목 하나\n  - 하위 항목\n> 인용\n"), "an item moves with its items: {:?}", text.string().to_string());
        press(UP, command | shift);
        assert_eq!(text.string().to_string(), note);
        // At the top there is nowhere to go.
        place(&text, "제목");
        press(UP, command | shift);
        assert_eq!(text.string().to_string(), note, "⌘⇧↑ on the first block changes nothing");
        // Selected blocks move and stay selected, through the picture and the table.
        place(&text, "let a");
        press(ESC, none);
        press(DOWN, command | shift);
        let moved = text.string().to_string();
        assert!(moved.find("![그림]") < moved.find("```rs"), "the code block passed the picture: {moved:?}");
        assert_eq!(picked(&text), ["```rs"], "the moved block stays selected");
        capture(&scroll, "moved-code");
        press(DOWN, command | shift);
        let moved = text.string().to_string();
        assert!(moved.find("| 1 | 2 |") < moved.find("```rs") && moved.find("```rs") < moved.find("마지막 문단"), "then the table: {moved:?}");
        press(DOWN, command | shift);
        press(DOWN, command | shift);
        let moved = text.string().to_string();
        assert!(moved.find("마지막 문단") < moved.find("```rs"), "it reaches the end and stays there: {moved:?}");
        assert_eq!(picked(&text), ["```rs"]);
        for _ in 0..3 { press(UP, command | shift); }
        assert_eq!(text.string().to_string(), note, "and comes back the same way");
        assert_eq!(picked(&text), ["```rs"]);
        // The same key when it comes as a plain key press, not offered as a
        // key equivalent first: the selected block moves, not the caret's line.
        key_with(&text, &window, DOWN, command | shift);
        let moved = text.string().to_string();
        assert!(moved.find("![그림]") < moved.find("```rs") && picked(&text) == ["```rs"], "⌘⇧↓ as a key press moves the selected block: {moved:?}");
        key_with(&text, &window, UP, command | shift);
        assert_eq!(text.string().to_string(), note);
        // Several blocks move together.
        press(ESC, none);
        place(&text, "첫 문단");
        press(ESC, none);
        press(DOWN, shift);
        press(UP, command | shift);
        assert!(text.string().to_string().starts_with("첫 문단입니다.\n- 항목 하나\n  - 하위 항목\n# 제목\n- 항목 둘\n"), "several blocks move together: {:?}", text.string().to_string());
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목"]);
        press(DOWN, command | shift);
        assert_eq!(text.string().to_string(), note);
        press(ESC, none);

        // Beside a picture: a line moves inside its column first, leaves it
        // at the column's end, and a line below passes the whole row.
        // A column of one line is written without a count.
        let image = |count: usize| format!("![그림](<a.svg> \"stology:width=200;x=0.000;wrap=1{}\")", if count > 1 { format!(";beside={count}") } else { String::new() });
        let column = format!("위 문단\n{}\n\n옆 하나\n옆 둘\n아래 문단\n", image(2));
        show(&text, base.path(), &column);
        place(&text, "옆 하나");
        press(ESC, none);
        insert(&text, "새 줄");
        assert_eq!(text.string().to_string(), column.replace("옆 하나", "새 줄"), "replacement stays in the original column");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), column);
        show(&text, base.path(), &column);
        place(&text, "옆 하나");
        press(DOWN, command | shift);
        assert_eq!(text.string().to_string(), format!("위 문단\n{}\n\n옆 둘\n옆 하나\n아래 문단\n", image(2)), "a side line steps inside its column");
        assert_eq!(before_caret(&text), "옆");
        press(DOWN, command | shift);
        let left = text.string().to_string();
        assert_eq!(left, format!("위 문단\n{}\n\n옆 둘\n옆 하나\n아래 문단\n", image(1)), "at the column's end the line leaves the column where it stands");
        press(DOWN, command | shift);
        assert!(text.string().to_string().ends_with("옆 둘\n아래 문단\n옆 하나\n"), "then it goes on below: {:?}", text.string().to_string());
        show(&text, base.path(), &column);
        place(&text, "아래 문단");
        press(UP, command | shift);
        assert_eq!(text.string().to_string(), format!("위 문단\n아래 문단\n{}\n\n옆 하나\n옆 둘\n", image(2)), "a line below passes the picture with its column");
        press(DOWN, command | shift);
        assert_eq!(text.string().to_string(), column, "and comes back under the row");
        // The picture itself moves with its column.
        place(&text, "위 문단");
        press(DOWN, command | shift);
        assert_eq!(text.string().to_string(), format!("{}\n\n옆 하나\n옆 둘\n위 문단\n아래 문단\n", image(2)), "a line above passes the whole row");
        let _ = caret(&text, &window);

        // ⌘B over selected blocks makes their text bold.
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        press(ESC, none);
        press((11, "b"), command);
        assert!(text.string().to_string().contains("\n**첫 문단입니다.**\n"), "⌘B formats the selected block: {:?}", text.string().to_string());
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), note);

        // A line must not disappear inside the unfinished code below it.
        let open = "앞 문단\n이동할 줄\n```rs\nlet a = 1;\n";
        show(&text, base.path(), open);
        place(&text, "이동할 줄");
        press(DOWN, command | shift);
        assert_eq!(text.string().to_string(), open);
        let handle = handle_at(&text, &window, mid(rect_at(&text, &window, "이동할 줄")));
        let beyond = rect_at(&text, &window, "let a").origin.y + 100.;
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., beyond)]);
        assert_eq!(text.string().to_string(), open);

        // Empty pasteboards and unknown data cannot erase a block selection.
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        press(ESC, none);
        with_board(|board| {
            board.clearContents();
            paste(&text);
            board.setString_forType(&NSString::from_str(""), NSPasteboardTypeString);
            paste(&text);
        });
        assert_eq!(text.string().to_string(), note);
        assert_eq!(picked(&text), ["첫 문단입니다."]);

        // Copied blocks come back as blocks: below the block the caret is
        // in, not in the middle of its line.
        show(&text, base.path(), note);
        place(&text, "항목 하나");
        press(ESC, none);
        with_board(|_| {
            copy(&text);
            press(ESC, none);
            place(&text, "마지막");
            paste(&text);
            assert!(text.string().to_string().ends_with("\n마지막 문단\n- 항목 하나\n  - 하위 항목\n"), "pasted blocks land under the caret's block: {:?}", text.string().to_string());
            undo(&text, base.path());
            assert_eq!(text.string().to_string(), note, "a block paste is one undo step");
            // Over selected blocks the clipboard takes their place.
            place(&text, "첫 문단");
            press(ESC, none);
            paste(&text);
            assert!(text.string().to_string().starts_with("# 제목\n- 항목 하나\n  - 하위 항목\n- 항목 하나\n  - 하위 항목\n- 항목 둘\n"), "paste replaces the selected block: {:?}", text.string().to_string());
            let crlf = "위\r\n\r\n아래\r\n";
            show(&text, base.path(), crlf);
            text.setSelectedRange(NSRange::new("위\r\n".encode_utf16().count(), 0));
            paste(&text);
            assert_eq!(text.string().to_string(), "위\r\n- 항목 하나\r\n  - 하위 항목\r\n아래\r\n");
            undo(&text, base.path());
            assert_eq!(text.string().to_string(), crlf);
            // A quoted fence cannot capture a paste in the prose below.
            for quote in ["> ~~~rust\n> 코드\n> ~~~", "> ~~~\n> 인용 안에서 끝"] {
                let source = format!("{quote}\n\n일반 문단\n");
                show(&text, base.path(), &source);
                place(&text, "일반");
                paste(&text);
                assert_eq!(text.string().to_string(), format!("{source}- 항목 하나\n  - 하위 항목\n"));
            }
        });
        // Text from elsewhere over selected blocks replaces them too.
        show(&text, base.path(), note);
        place(&text, "첫 문단");
        press(ESC, none);
        with_board(|board| {
            board.clearContents();
            board.setString_forType(&NSString::from_str("다른 앱의 글"), NSPasteboardTypeString);
            paste(&text);
        });
        assert!(text.string().to_string().starts_with("# 제목\n다른 앱의 글\n- 항목 하나\n"), "outside text replaces the selected block: {:?}", text.string().to_string());

        // The handle: Shift takes the blocks in between, ⌘ adds or lets go of one.
        show(&text, base.path(), note);
        let handle_for = |needle: &str| {
            let rect = rect_at(&text, &window, needle);
            handle_at(&text, &window, NSPoint::new(rect.origin.x + 30., rect.origin.y + 8.))
        };
        let click_handle = |needle: &str, flags: NSEventModifierFlags| {
            let handle = handle_for(needle);
            let point = text.convertPoint_toView(mid(handle.frame()), None);
            let event = |kind| NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, point, flags, 0., window.windowNumber(), None, 0, 1, 1.).unwrap();
            let _: () = msg_send![&*handle, mouseDown:&*event(NSEventType::LeftMouseDown)];
            let _: () = msg_send![&*handle, mouseUp:&*event(NSEventType::LeftMouseUp)];
        };
        text.setSelectedRange(NSRange::new(2, 2));
        click_handle("첫 문단", none);
        assert_eq!(selection(&text).1, 0, "the handle takes the selection away from selected words");
        assert!(text.subviews().iter().all(|v| !v.isKindOfClass(class!(StologyFormatBar)) || v.isHidden()));
        assert_eq!(picked(&text), ["첫 문단입니다."]);
        click_handle("인용", shift);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "- 항목 둘", "> 인용"], "Shift-click selects through to the clicked block");
        click_handle("항목 둘", shift);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "- 항목 둘"], "another Shift-click runs from the same first block");
        click_handle("마지막", command);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "- 항목 둘", "마지막 문단"], "⌘-click adds a block that is apart");
        click_handle("항목 둘", command);
        assert_eq!(picked(&text), ["첫 문단입니다.", "- 항목 하나", "  - 하위 항목", "마지막 문단"], "⌘-click lets go of a selected block");
        capture(&scroll, "handle-pick");
        // A dragged block shows as selected while it is carried.
        press(ESC, none);
        let handle = handle_for("첫 문단");
        let target = rect_at(&text, &window, "마지막");
        let to_window = |point: NSPoint| text.convertPoint_toView(point, None);
        let _: () = msg_send![&*handle, mouseDown:&*mouse(&window, NSEventType::LeftMouseDown, to_window(mid(handle.frame())))];
        let _: () = msg_send![&*handle, mouseDragged:&*mouse(&window, NSEventType::LeftMouseDragged, to_window(NSPoint::new(40., target.origin.y)))];
        assert_eq!(picked(&text), ["첫 문단입니다."], "the carried block is marked during the drag");
        capture(&scroll, "drag-carry");
        let _: () = msg_send![&*handle, mouseUp:&*mouse(&window, NSEventType::LeftMouseUp, to_window(NSPoint::new(40., target.origin.y)))];
        let moved = text.string().to_string();
        assert!(moved.find("첫 문단") > moved.find("| 1 | 2 |"), "the drag moved the block: {moved:?}");
        assert_eq!(picked(&text), ["첫 문단입니다."]);

        // A place the app jumps to takes the selection from the blocks:
        // what is typed next goes there and replaces nothing.
        show(&text, base.path(), note);
        select_all(&text);
        assert_eq!(picked(&text), every);
        place(&text, "마지막");
        assert!(picked(&text).is_empty(), "a caret set by the app lets go of the blocks");
        insert(&text, "!");
        assert_eq!(text.string().to_string(), note.replace("마지막", "마!지막"), "and what is typed goes to that caret");
        // Another note opened over selected blocks starts with none selected.
        select_all(&text);
        show(&text, base.path(), note);
        assert!(picked(&text).is_empty());

        // A read-only note keeps the ordinary text selection.
        show(&text, base.path(), note);
        text.setEditable(false);
        select_all(&text);
        assert!(picked(&text).is_empty() && selection(&text).1 > 0, "⌘A in a note that cannot be edited selects its text");
        text.setEditable(true);

        assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on an exception");
        assert_eq!(PANICS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on a panic");
        println!("PASS: ⌘A selects every block (copy, delete, undo, typing over, code first), Escape selects the caret's block, ↑/↓ and ⇧↑/⇧↓ walk and grow, ←/→/Enter go back to writing, typing and paste replace selected blocks, Tab indents, ⌘⇧↑/↓ move the caret's line and selected blocks (lists, picture, table, undo), ⌘B over blocks, blocks pasted as blocks, handle Shift-range and ⌘-toggle, carried blocks marked, an app-set caret and a newly opened note let go of the blocks");
        println!("NOT TESTED: the running app's menu and key routing, a real input method, the caret and selection as drawn on screen.");
    }
}
