//! Native block layout checks: attachment rows, side blocks and block moves.
//! cargo run --manifest-path app/ui/Cargo.toml --example block-smoke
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
    let Ok(directory) = std::env::var("STOLOGY_BLOCK_CAPTURE") else { return };
    scroll.layoutSubtreeIfNeeded();
    let bitmap = scroll.bitmapImageRepForCachingDisplayInRect(scroll.bounds()).expect("offscreen bitmap");
    scroll.cacheDisplayInRect_toBitmapImageRep(scroll.bounds(), &bitmap);
    let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()).expect("PNG export");
    let output = format!("{directory}/{name}.png");
    assert!(png.writeToFile_atomically(&NSString::from_str(&output), true));
    println!("CAPTURE: {output}");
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
        // Events queued for a window that was never shown come back measured
        // from the top of the screen. Put the window there so clicks land.
        if let Some(screen) = NSScreen::mainScreen(mtm) {
            window.setFrameTopLeftPoint(NSPoint::new(0., screen.frame().origin.y + screen.frame().size.height));
        }
        window.setContentView(Some(&scroll));
        window.makeFirstResponder(Some(&text));
        let base = tempfile::tempdir().unwrap();
        std::fs::write(base.path().join("a.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120"><rect width="200" height="120" fill="#6556D9"/></svg>"##).unwrap();
        let image = |placement: &str| format!("![그림](<a.svg> \"stology:width=200;{placement}\")");
        let long = "옆 칸 안에서만 줄바꿈하는 긴 문단입니다. ".repeat(6);

        // Left attachment: one side block, the next block starts below the row.
        let source = format!("위 문단\n{}\n\n옆글 {long}\n아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        capture(&scroll, "left-text");
        let picture = images(&text)[0];
        let side = rect_at(&text, &window, "옆글");
        let below = rect_at(&text, &window, "아래 문단");
        assert_eq!(picture.origin.x, 25.);
        assert!(side.origin.x >= picture.origin.x + picture.size.width + 20., "side text starts in the right column");
        assert!((side.origin.y - picture.origin.y).abs() < 8., "side text starts at the attachment's top");
        assert!(below.origin.y >= picture.origin.y + picture.size.height, "next block clears the attachment");
        assert!(below.origin.x < 40., "next block returns to the full width");

        // A short side block still ends the row below the attachment.
        let source = format!("{}\n\n짧은 옆글\n아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        capture(&scroll, "left-short");
        let picture = images(&text)[0];
        let below = rect_at(&text, &window, "아래 문단");
        assert!(below.origin.y >= picture.origin.y + picture.size.height);
        assert!(below.origin.y < picture.origin.y + picture.size.height + 30., "no extra gap below the row: {below:?}");

        // Right attachment: starts at the right column's left edge, text ends before it.
        let source = format!("{}\n\n왼글 {long}\n아래 문단\n", image("x=1.000;wrap=1"));
        show(&text, base.path(), &source);
        capture(&scroll, "right-text");
        let picture = images(&text)[0];
        let side = rect_at(&text, &window, "왼글");
        assert!(picture.origin.x > 380. && picture.origin.x < 420., "right column starts at the middle: {picture:?}");
        assert!(side.origin.x < 40.);
        let tail = rect_at(&text, &window, "아래 문단");
        assert!(tail.origin.y >= picture.origin.y + picture.size.height);

        // Whole row: nothing beside, following text below.
        let source = format!("{}\n\n아래 문단\n", image("x=0.700;wrap=0"));
        show(&text, base.path(), &source);
        capture(&scroll, "full");
        let picture = images(&text)[0];
        let below = rect_at(&text, &window, "아래 문단");
        assert_eq!(picture.origin.x, 25.);
        assert!(below.origin.y >= picture.origin.y + picture.size.height && below.origin.x < 40.);

        // Two attachments share a row; the table starts at its column's left edge.
        let table = "| 가 | 나 |\n| --- | --- |\n| 1 | 2 |\n\n";
        let source = format!("{}\n\n{table}아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        capture(&scroll, "image-table");
        let (picture, grid) = (images(&text)[0], tables(&text)[0]);
        let below = rect_at(&text, &window, "아래 문단");
        assert!((grid.origin.x - (picture.origin.x + picture.size.width + 24.)).abs() < 1.);
        assert!((grid.origin.y - picture.origin.y).abs() < 1.);
        assert!(below.origin.y >= picture.origin.y + picture.size.height && below.origin.y >= grid.origin.y + grid.size.height - 24.);

        // A table on the right with text on the left, then a code block beside an image.
        let right_table = "| <!--stology-grid {\"side\":\"right\",\"wrap\":true}-->가 | 나 |\n| --- | --- |\n| 1 | 2 |\n\n";
        let source = format!("{right_table}왼글 {long}\n\n{}\n\n```rust\nlet a = 1;\n```\n- 목록\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        capture(&scroll, "right-table-code");
        let grid = tables(&text)[0];
        assert!(grid.origin.x > 380. && grid.origin.x < 420.);
        assert!(rect_at(&text, &window, "왼글").origin.x < 40.);
        let picture = images(&text)[0];
        let code = rect_at(&text, &window, "let a");
        assert!(code.origin.x > picture.origin.x + picture.size.width + 24.);
        assert!(rect_at(&text, &window, "목록").origin.y >= picture.origin.y + picture.size.height);
        assert_eq!(text.string().to_string(), source, "layout never edits the note");

        // Dragging an image past the middle moves it to the right column and
        // the block after it comes up beside it. One undo restores the note.
        let source = format!("위 문단\n{}\n\n아래 문단\n", image("x=0.000;wrap=0"));
        show(&text, base.path(), &source);
        let view = image_view(&text);
        let start = mid(view.frame());
        let events = [(NSEventType::LeftMouseDown, 0.), (NSEventType::LeftMouseDragged, 200.), (NSEventType::LeftMouseDragged, 420.), (NSEventType::LeftMouseUp, 420.)];
        for (kind, dx) in events {
            let event = mouse(&window, kind, text.convertPoint_toView(NSPoint::new(start.x + dx, start.y), None));
            match kind {
                NSEventType::LeftMouseDown => view.mouseDown(&event),
                NSEventType::LeftMouseDragged => {
                    view.mouseDragged(&event);
                    assert_eq!(text.string().to_string(), source, "a drag only previews");
                }
                _ => view.mouseUp(&event),
            }
        }
        let moved = text.string().to_string();
        assert!(moved.contains("x=1.000;wrap=1") && !moved.contains(";y="), "{moved:?}");
        assert!(text.subviews().iter().all(|v| v.downcast_ref::<NSTextView>().is_none()), "preview removed");
        let picture = images(&text)[0];
        let beside = rect_at(&text, &window, "아래 문단");
        // The moved image stays selected, so its frame includes the selection margin.
        assert!(picture.origin.x > 380. && (beside.origin.y - picture.origin.y).abs() < 14. && beside.origin.x < 40., "{picture:?} {beside:?}");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);

        // Dragging down moves the image between blocks; its separator goes with it.
        let source = format!("{}\n\n가 문단\n나 문단\n다 문단\n", image("x=0.000;wrap=0"));
        show(&text, base.path(), &source);
        let view = image_view(&text);
        let start = mid(view.frame());
        let target = rect_at(&text, &window, "다 문단").origin.y + 4.;
        let dy = target - view.frame().origin.y;
        for (kind, progress) in [(NSEventType::LeftMouseDown, 0.), (NSEventType::LeftMouseDragged, 0.5), (NSEventType::LeftMouseDragged, 1.), (NSEventType::LeftMouseUp, 1.)] {
            let event = mouse(&window, kind, text.convertPoint_toView(NSPoint::new(start.x, start.y + dy * progress), None));
            match kind {
                NSEventType::LeftMouseDown => view.mouseDown(&event),
                NSEventType::LeftMouseDragged => view.mouseDragged(&event),
                _ => view.mouseUp(&event),
            }
        }
        assert_eq!(text.string().to_string(), format!("가 문단\n나 문단\n{}\n\n다 문단\n", image("x=0.000;wrap=0")));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);

        // The attachment menu sets the placement and marks the current one.
        let view = image_view(&text);
        let menu: Retained<NSMenu> = msg_send![&*view, menuForEvent:&*mouse(&window, NSEventType::RightMouseDown, NSPoint::ZERO)];
        // AppKit can expose the attributed menu icon and its spacer in title().
        let titles: Vec<_> = (0..menu.numberOfItems()).map(|i| {
            let title = menu.itemAtIndex(i).unwrap().title().to_string();
            title.strip_prefix("\u{fffc}\u{2002}").unwrap_or(&title).to_owned()
        }).collect();
        assert_eq!(titles, ["한 줄 전체", "왼쪽에 배치", "오른쪽에 배치", "", "삭제"]);
        assert_eq!(menu.itemAtIndex(0).unwrap().state(), 1);
        menu.performActionForItemAtIndex(2);
        assert!(text.string().to_string().contains("x=1.000;wrap=1"));
        let view = image_view(&text);
        let menu: Retained<NSMenu> = msg_send![&*view, menuForEvent:&*mouse(&window, NSEventType::RightMouseDown, NSPoint::ZERO)];
        assert_eq!(menu.itemAtIndex(2).unwrap().state(), 1);
        menu.performActionForItemAtIndex(0);
        assert_eq!(text.string().to_string(), source);

        // Clicking the empty space beside a whole-row attachment opens one
        // side block there. The text that followed stays below the row.
        for block in [image("x=0.000;wrap=0") + "\n\n", table.to_owned()] {
            let source = format!("{block}아래 문단\n");
            show(&text, base.path(), &source);
            let frame = text.subviews().into_iter()
                .find(|v| v.isKindOfClass(class!(StologyInlineMarkdownImage)) || v.isKindOfClass(class!(StologyInlineMarkdownTable)))
                .unwrap().frame();
            click(&text, &window, NSPoint::new(frame.origin.x + frame.size.width + 120., frame.origin.y + 30.));
            insert(&text, "옆에 쓴 글");
            let written = text.string().to_string();
            assert!(written.ends_with("옆에 쓴 글\n아래 문단\n") && (written.contains("wrap=1") || written.contains("\"wrap\":true")), "{written:?}");
            let side = rect_at(&text, &window, "옆에 쓴 글");
            let below = rect_at(&text, &window, "아래 문단");
            assert!(side.origin.x > frame.origin.x + frame.size.width && side.origin.y < frame.origin.y + frame.size.height, "{side:?} beside {frame:?}");
            assert!(below.origin.x < 40. && below.origin.y >= frame.origin.y + frame.size.height - 24., "{below:?} below {frame:?}");
            // A second click in the filled column only moves the caret.
            click(&text, &window, NSPoint::new(frame.origin.x + frame.size.width + 120., frame.origin.y + frame.size.height - 12.));
            assert_eq!(text.string().to_string(), written);
            insert(&text, "!");
            assert!(text.string().to_string().contains("옆에 쓴 글!\n아래 문단"));
        }

        // The page margin beside an attachment is not a column: a click there
        // leaves the note alone.
        let source = format!("{}\n\n아래 문단\n", image("x=0.000;wrap=0"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        click(&text, &window, NSPoint::new(8., picture.origin.y + 30.));
        click(&text, &window, NSPoint::new(text.bounds().size.width - 6., picture.origin.y + 30.));
        assert_eq!(text.string().to_string(), source);

        // The cell menu's table actions move the whole table; its handles stay
        // on the table's right and bottom edges.
        let source = format!("{table}옆 문단\n아래 문단\n");
        show(&text, base.path(), &source);
        text.setSelectedRange(NSRange::new(source.encode_utf16().count(), 0));
        let place = |tag: isize| {
            let grid = text.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyInlineMarkdownTable))).unwrap();
            let cell = grid.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyMarkdownTableCell))).unwrap();
            let item = NSMenuItem::new(mtm);
            item.setTag(tag);
            let _: () = msg_send![&*cell, gridPlace:&*item];
        };
        place(2);
        let placed = text.string().to_string();
        assert!(placed.contains("\"side\":\"right\"") && placed.contains("\"wrap\":true"), "{placed:?}");
        let grid = tables(&text)[0];
        let beside = rect_at(&text, &window, "옆 문단");
        let below = rect_at(&text, &window, "아래 문단");
        assert!(grid.origin.x > 380. && beside.origin.x < 40. && (beside.origin.y - grid.origin.y).abs() < 12., "{grid:?} {beside:?}");
        assert!(below.origin.y >= grid.origin.y + grid.size.height - 24. && below.origin.x < 40., "{below:?} below {grid:?}");
        let view = text.subviews().into_iter().find(|v| v.isKindOfClass(class!(StologyInlineMarkdownTable))).unwrap();
        let handles: Vec<NSRect> = view.subviews().iter().filter(|v| v.isKindOfClass(class!(StologyTableHandle))).map(|v| v.frame()).collect();
        assert!(handles.len() == 2 && handles.iter().any(|h| h.origin.x > 200. && h.origin.y == 0.) && handles.iter().any(|h| h.origin.x == 0. && h.origin.y > 40.), "{handles:?}");
        capture(&scroll, "right-table");
        place(1);
        assert!(!text.string().to_string().contains("side") && text.string().to_string().contains("\"wrap\":true"));
        assert!(tables(&text)[0].origin.x == 25. && rect_at(&text, &window, "옆 문단").origin.x > 300.);
        place(0);
        assert!(!text.string().to_string().contains("wrap") && rect_at(&text, &window, "옆 문단").origin.x < 40.);
        for _ in 0..3 { text.undoManager().unwrap().undo(); }
        assert_eq!(text.string().to_string(), source);

        // The last line can sit beside an attachment. A click below the row
        // starts a paragraph under it.
        let source = format!("{}\n\n옆 글", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        click(&text, &window, NSPoint::new(80., picture.origin.y + picture.size.height + 20.));
        insert(&text, "아래에 쓴 글");
        let below = rect_at(&text, &window, "아래에 쓴 글");
        assert!(text.string().to_string().ends_with("옆 글\n아래에 쓴 글") && below.origin.x < 40. && below.origin.y >= picture.origin.y + picture.size.height, "{:?} {below:?}", text.string().to_string());

        // After a finished side line, the end-of-note caret is below the row.
        let source = format!("{}\n\n옆 글\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        let end = caret(&text, &window);
        assert!(end.origin.y >= picture.origin.y + picture.size.height && end.origin.x < 40., "{end:?} below {picture:?}");
        insert(&text, "끝");
        let typed = rect_at(&text, &window, "끝");
        assert!((typed.origin.y - end.origin.y).abs() < 2., "typing does not move the line: {typed:?} after {end:?}");

        // Arrow keys never leave the caret in an image's hidden lines.
        let source = format!("위 문단\n{}\n\n아래 문단\n", image("x=0.000;wrap=0"));
        show(&text, base.path(), &source);
        text.setSelectedRange(NSRange::new(1, 0));
        let _: () = msg_send![&*text, moveDown:std::ptr::null::<objc2::runtime::AnyObject>()];
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection.location, source[..source.find("아래").unwrap()].encode_utf16().count());
        let _: () = msg_send![&*text, moveLeft:std::ptr::null::<objc2::runtime::AnyObject>()];
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection.location, "위 문단".encode_utf16().count());

        // The handle appears beside the hovered block and moves it between
        // blocks; a click on it selects the block.
        let source = "가 문단\n- 나 목록\n  - 나의 하위\n다 문단\n라 문단\n";
        show(&text, base.path(), source);
        let item = rect_at(&text, &window, "나 목록");
        let handle = handle_at(&text, &window, NSPoint::new(item.origin.x + 30., item.origin.y + 8.));
        assert!(handle.frame().origin.x < item.origin.x && (handle.frame().origin.y - item.origin.y).abs() < 14., "{:?} beside {item:?}", handle.frame());
        capture(&scroll, "handle");
        let end = rect_at(&text, &window, "라 문단");
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., item.origin.y + 40.), NSPoint::new(40., end.origin.y + 2.)]);
        assert_eq!(text.string().to_string(), "가 문단\n다 문단\n- 나 목록\n  - 나의 하위\n라 문단\n", "a list item moves with its nested items");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        let first = rect_at(&text, &window, "가 문단");
        let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[]);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), "- 나 목록\n  - 나의 하위\n다 문단\n라 문단\n", "Backspace deletes the selected block");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);

        // Dropping a block on an attachment's right edge puts it beside the attachment.
        let source = format!("{}\n\n가 문단\n나 문단\n", image("x=0.000;wrap=0"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        let line = rect_at(&text, &window, "나 문단");
        let handle = handle_at(&text, &window, NSPoint::new(line.origin.x + 30., line.origin.y + 8.));
        let edge = NSPoint::new(picture.origin.x + picture.size.width - 6., picture.origin.y + picture.size.height / 2.);
        if std::env::var("STOLOGY_BLOCK_CAPTURE").is_ok() {
            let to_window = |point: NSPoint| text.convertPoint_toView(point, None);
            let _: () = msg_send![&*handle, mouseDown:&*mouse(&window, NSEventType::LeftMouseDown, to_window(mid(handle.frame())))];
            let _: () = msg_send![&*handle, mouseDragged:&*mouse(&window, NSEventType::LeftMouseDragged, to_window(edge))];
            capture(&scroll, "drop-beside");
            let _: () = msg_send![&*handle, mouseDragged:&*mouse(&window, NSEventType::LeftMouseDragged, to_window(NSPoint::new(120., picture.origin.y - 2.)))];
            capture(&scroll, "drop-before");
            let _: () = msg_send![&*handle, mouseDragged:&*mouse(&window, NSEventType::LeftMouseDragged, to_window(mid(handle.frame())))];
            let _: () = msg_send![&*handle, mouseUp:&*mouse(&window, NSEventType::LeftMouseUp, to_window(mid(handle.frame())))];
            key(&text, &window, 53, "\u{1b}");
            assert_eq!(text.string().to_string(), source, "a drag back to the start changes nothing");
        }
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(120., line.origin.y), edge]);
        assert_eq!(text.string().to_string(), format!("{}\n\n나 문단\n가 문단\n", image("x=0.000;wrap=1")));
        let picture = images(&text)[0];
        let beside = rect_at(&text, &window, "나 문단");
        let below = rect_at(&text, &window, "가 문단");
        assert!(beside.origin.x > picture.origin.x + picture.size.width && below.origin.y >= picture.origin.y + picture.size.height);
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);

        // A note that ends with a blank line. Where the caret goes restyles
        // that line between passes and leaves it without layout; blocks are
        // measured all the same. A block dropped beside or below the image
        // lands there and stays selected, so Backspace takes it.
        let source = format!("가 문단\n{}\n\n나 문단\n\n", image("x=0.000;wrap=0"));
        for (beside, moved) in [(true, "x=0.000;wrap=1"), (false, "x=0.000;wrap=0")] {
            show(&text, base.path(), &source);
            let picture = images(&text)[0];
            let first = rect_at(&text, &window, "가 문단");
            let below = rect_at(&text, &window, "나 문단");
            let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
            let drop = if beside {
                NSPoint::new(picture.origin.x + picture.size.width - 6., picture.origin.y + picture.size.height / 2.)
            } else {
                NSPoint::new(40., below.origin.y + 2.)
            };
            drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., first.origin.y + 40.), drop]);
            assert_eq!(text.string().to_string(), format!("{}\n\n가 문단\n나 문단\n\n", image(moved)), "the block moved next to the image");
            key(&text, &window, 51, "\u{7f}");
            assert_eq!(text.string().to_string(), format!("{}\n\n나 문단\n\n", image(moved)), "the moved block was selected");
        }
        // The caret leaves the end of that note without a pass in between.
        // The image still moves between blocks and the handle still appears.
        show(&text, base.path(), &source);
        text.setSelectedRange(NSRange::new(0, 0));
        let view = image_view(&text);
        let start = mid(view.frame());
        let dy = rect_at(&text, &window, "가 문단").origin.y - view.frame().origin.y;
        for (kind, progress) in [(NSEventType::LeftMouseDown, 0.), (NSEventType::LeftMouseDragged, 0.5), (NSEventType::LeftMouseDragged, 1.), (NSEventType::LeftMouseUp, 1.)] {
            let event = mouse(&window, kind, text.convertPoint_toView(NSPoint::new(start.x, start.y + dy * progress), None));
            match kind {
                NSEventType::LeftMouseDown => view.mouseDown(&event),
                NSEventType::LeftMouseDragged => view.mouseDragged(&event),
                _ => view.mouseUp(&event),
            }
        }
        assert_eq!(text.string().to_string(), format!("{}\n\n가 문단\n나 문단\n\n", image("x=0.000;wrap=0")), "the image moved above the first block");
        show(&text, base.path(), &source);
        let below = rect_at(&text, &window, "나 문단");
        text.setSelectedRange(NSRange::new(0, 0));
        let handle = handle_at(&text, &window, NSPoint::new(below.origin.x + 30., below.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., below.origin.y - 20.), NSPoint::new(40., 2.)]);
        assert_eq!(text.string().to_string(), format!("나 문단\n가 문단\n{}\n\n\n", image("x=0.000;wrap=0")), "the block moved to the top");
        assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on an exception");
        assert_eq!(PANICS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on a panic");

        // A column of side text. Enter beside an attachment stacks the next
        // line beside it, and the attachment counts the lines it holds
        // (`beside`). A note written before that opens as it was: one side
        // block, the rest below, and opening it never edits the file.
        let caret_after = |text: &NSTextView, needle: &str| {
            let source = text.string().to_string();
            let at = source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {source:?}")) + needle.len();
            text.setSelectedRange(NSRange::new(source[..at].encode_utf16().count(), 0));
        };
        let caret_before = |text: &NSTextView, needle: &str| {
            let source = text.string().to_string();
            let at = source.find(needle).unwrap_or_else(|| panic!("{needle:?} in {source:?}"));
            text.setSelectedRange(NSRange::new(source[..at].encode_utf16().count(), 0));
        };
        let enter = |text: &NSTextView| key(text, &window, 36, "\r");
        let old = format!("{}\n\n옆 첫 줄\n아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &old);
        assert_eq!(text.string().to_string(), old, "opening a note written before columns does not edit it");
        let picture = images(&text)[0];
        let (right, bottom) = (picture.origin.x + picture.size.width, picture.origin.y + picture.size.height);
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom, "and its second block is still below the row");
        caret_after(&text, "옆 첫 줄");
        enter(&text);
        assert_eq!(text.string().to_string(), format!("{}\n\n옆 첫 줄\n\n아래 문단\n", image("x=0.000;wrap=1;beside=2")));
        let first = rect_at(&text, &window, "옆 첫 줄");
        let line = caret(&text, &window);
        assert!(line.origin.x >= right + 20. && line.origin.y > first.origin.y && line.origin.y < first.origin.y + 40., "the caret is beside the image, right under the line: {line:?} under {first:?}");
        insert(&text, "둘째 줄");
        let second = rect_at(&text, &window, "둘째 줄");
        assert!(second.origin.x >= right + 20. && (second.origin.y - line.origin.y).abs() < 8., "typing stays where the caret was: {second:?} after {line:?}");
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom && rect_at(&text, &window, "아래 문단").origin.x < 40., "the text below stays below");
        capture(&scroll, "column-two-lines");
        // Undo takes the line and the count back together.
        while text.string().to_string() != old && text.undoManager().unwrap().canUndo() {
            undo(&text, base.path());
        }
        assert_eq!(text.string().to_string(), old);
        show(&text, base.path(), &old);
        caret_after(&text, "옆 첫 줄");
        enter(&text);
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), old, "one undo takes back Enter and the count it wrote");

        // Enter keeps stacking lines until the column reaches the bottom of
        // the image. From then on Enter on its last line starts below the row.
        show(&text, base.path(), &old);
        let beside_count = |text: &NSTextView| {
            let source = text.string().to_string();
            source.find("beside=").map_or(1, |at| source[at + 7..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse::<usize>().unwrap())
        };
        let mut last = "옆 첫 줄".to_owned();
        let mut stacked = 1;
        for number in 2..12 {
            caret_after(&text, &last);
            enter(&text);
            last = format!("{number}번 줄");
            insert(&text, &last);
            if beside_count(&text) == stacked {
                break;
            }
            stacked = beside_count(&text);
            assert_eq!(stacked, number);
            let line = rect_at(&text, &window, &last);
            assert!(line.origin.x >= right + 20. && line.origin.y < bottom, "line {number} is beside the image: {line:?}");
        }
        assert!((3..10).contains(&stacked), "the column fills at the image's height: {stacked}");
        let outside = rect_at(&text, &window, &last);
        assert!(outside.origin.x < 40. && outside.origin.y >= bottom, "the line after a full column is below the image: {outside:?}");
        assert!(text.string().to_string().ends_with(&format!("{last}\n아래 문단\n")), "{:?}", text.string().to_string());
        capture(&scroll, "column-full");
        // A line split above the last one stays in the full column.
        caret_after(&text, "옆 첫 줄");
        enter(&text);
        assert_eq!(beside_count(&text), stacked + 1);

        // Enter on the empty last line of a column leaves the column.
        show(&text, base.path(), &old);
        caret_after(&text, "옆 첫 줄");
        enter(&text);
        enter(&text);
        assert_eq!(text.string().to_string(), format!("{}\n\n옆 첫 줄\n\n아래 문단\n", image("x=0.000;wrap=1")), "the empty line is the first block below the row");
        let line = caret(&text, &window);
        assert!(line.origin.x < 40. && line.origin.y >= bottom, "and the caret is on it, below the image: {line:?}");
        insert(&text, "밖에 쓴 글");
        assert!(text.string().to_string().ends_with("옆 첫 줄\n밖에 쓴 글\n아래 문단\n"));
        assert!(rect_at(&text, &window, "밖에 쓴 글").origin.y >= bottom);
        // The only side line, left empty, stays the side block: writing goes on below.
        let source = format!("{}\n\n\n아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        caret_before(&text, "\n아래 문단");
        enter(&text);
        insert(&text, "밖");
        assert_eq!(text.string().to_string(), format!("{}\n\n\n밖\n아래 문단\n", image("x=0.000;wrap=1")));
        assert!(rect_at(&text, &window, "밖").origin.y >= bottom && rect_at(&text, &window, "밖").origin.x < 40.);

        // An empty line inside the column is a line of the column: it stays,
        // and Enter on it adds another one beside the image.
        let spaced = format!("{}\n\n첫 줄\n\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=3"));
        show(&text, base.path(), &spaced);
        assert_eq!(text.string().to_string(), spaced);
        let third = rect_at(&text, &window, "셋째 줄");
        assert!(third.origin.x >= right + 20. && third.origin.y < bottom && third.origin.y - rect_at(&text, &window, "첫 줄").origin.y > 40., "the empty line keeps its room: {third:?}");
        caret_before(&text, "\n셋째 줄");
        enter(&text);
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n\n\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=4")));
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom);

        // One undo takes Enter back with the count it changed, digit for digit.
        show(&text, base.path(), &spaced);
        caret_after(&text, "첫 줄");
        enter(&text);
        assert!(text.string().to_string().contains("beside=4"));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), spaced, "undo restores the line and the count");
        text.undoManager().unwrap().redo();
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n\n\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=4")), "redo writes both again");

        // In the app, undo and redo put text back through the editor's
        // change gate (a view in a window that was never shown skips it, so
        // the undo steps above do not exercise the gate). The gate lets them
        // through unchanged: a count is inside the picture's hidden markup,
        // where typing is turned away to the text after it.
        show(&text, base.path(), &spaced);
        let digit = spaced[..spaced.find("beside=3").unwrap() + 7].encode_utf16().count();
        let asked = std::rc::Rc::new(std::cell::Cell::new(None));
        let answer = asked.clone();
        let replay = block2::RcBlock::new(move |target: std::ptr::NonNull<objc2::runtime::AnyObject>| {
            let allowed: bool = msg_send![target.as_ptr(), shouldChangeTextInRange:NSRange::new(digit, 1), replacementString:&*NSString::from_str("2")];
            answer.set(Some(allowed));
        });
        let manager = text.undoManager().unwrap();
        let _: () = msg_send![&*manager, registerUndoWithTarget:&*text, handler:&*replay];
        manager.undo();
        assert_eq!(asked.get(), Some(true), "undo may put a count back");
        assert_eq!(text.string().to_string(), spaced, "and the gate writes nothing of its own");
        text.didChangeText();

        // Lines joined, deleted or pasted inside a column keep the text below
        // it below: the count follows the lines.
        let three = format!("{}\n\n첫 줄\n둘째 줄\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=3"));
        show(&text, base.path(), &three);
        caret_before(&text, "둘째 줄");
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄둘째 줄\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=2")));
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom && rect_at(&text, &window, "셋째 줄").origin.y < bottom);
        show(&text, base.path(), &three);
        let (from, to) = (three.find("줄\n둘째").unwrap(), three.find("째 줄\n아래").unwrap());
        text.setSelectedRange(NSRange::new(three[..from].encode_utf16().count(), three[from..to].encode_utf16().count()));
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 째 줄\n아래 문단\n", image("x=0.000;wrap=1")));
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom);
        show(&text, base.path(), &three);
        caret_after(&text, "둘째 줄");
        insert(&text, " 가\n나\n다");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n둘째 줄 가\n나\n다\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=5")));
        // The last side line joined to the line below takes that line up.
        show(&text, base.path(), &three);
        caret_before(&text, "아래 문단");
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n둘째 줄\n셋째 줄아래 문단\n", image("x=0.000;wrap=1;beside=3")));

        // List items stack like any line of text; Enter goes through the
        // editor's own list command.
        let list = format!("{}\n\n- 첫 항목\n아래 문단\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &list);
        caret_after(&text, "첫 항목");
        enter(&text);
        insert(&text, "둘째 항목");
        assert_eq!(text.string().to_string(), format!("{}\n\n- 첫 항목\n- 둘째 항목\n아래 문단\n", image("x=0.000;wrap=1;beside=2")));
        let item = rect_at(&text, &window, "둘째 항목");
        assert!(item.origin.x >= right + 20. && item.origin.y < bottom && rect_at(&text, &window, "아래 문단").origin.y >= bottom, "{item:?}");

        // The same on the left of an image placed right.
        let source = format!("{}\n\n왼 첫 줄\n아래 문단\n", image("x=1.000;wrap=1"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        caret_after(&text, "왼 첫 줄");
        enter(&text);
        insert(&text, "왼 둘째 줄");
        assert_eq!(text.string().to_string(), format!("{}\n\n왼 첫 줄\n왼 둘째 줄\n아래 문단\n", image("x=1.000;wrap=1;beside=2")));
        let second = rect_at(&text, &window, "왼 둘째 줄");
        assert!(second.origin.x < 40. && second.origin.y < picture.origin.y + picture.size.height && rect_at(&text, &window, "아래 문단").origin.y >= picture.origin.y + picture.size.height, "{second:?}");

        // A column that ends the note without a line break: Enter opens the
        // next line of the column there, not the line below the row.
        let source = format!("{}\n\n옆 끝줄", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        enter(&text);
        assert_eq!(text.string().to_string(), format!("{}\n\n옆 끝줄\n\n", image("x=0.000;wrap=1;beside=2")));
        // Before anything is typed the caret is on the column's next line,
        // right under the line above. For an empty paragraph that ends the
        // note, `firstRectForCharacterRange` reports the page's left edge
        // whatever the paragraph's indent is (x = 30 here), while the app
        // draws the caret at the indent: so the row is read from the caret
        // and the column from the paragraph the caret is in.
        let line = caret(&text, &window);
        let above = rect_at(&text, &window, "옆 끝줄");
        assert!(line.origin.y > above.origin.y && line.origin.y < above.origin.y + 40. && line.origin.y < picture.origin.y + picture.size.height, "the caret is right under the side line: {line:?} under {above:?}");
        let storage = text.textStorage().unwrap();
        let indent = |at: usize| {
            let style: Option<Retained<NSParagraphStyle>> = msg_send![&*storage, attribute:NSParagraphStyleAttributeName, atIndex:at, effectiveRange:std::ptr::null_mut::<NSRange>()];
            style.map_or(0., |style| style.firstLineHeadIndent())
        };
        let now = text.string().to_string();
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection.location, now.encode_utf16().count() - 1, "the caret is on the empty line, not past the note's last line break");
        let column = indent(now[..now.find("옆 끝줄").unwrap()].encode_utf16().count());
        assert!(column >= picture.size.width + 20. && indent(selection.location) == column, "the empty line is in the column: {} of {column}", indent(selection.location));
        insert(&text, "새 줄");
        let typed = rect_at(&text, &window, "새 줄");
        assert!(text.string().to_string().ends_with("옆 끝줄\n새 줄\n") && typed.origin.x >= right + 20. && (typed.origin.y - line.origin.y).abs() < 8., "{typed:?} after {line:?}");

        // Only lines of text stack. A code block, a table or a picture in the
        // middle ends the column, and first after the attachment it is the
        // whole column. A rule never sits beside an attachment.
        let source = format!("{}\n\n첫 줄\n```\ncode\n```\n아래 문단\n", image("x=0.000;wrap=1;beside=4"));
        show(&text, base.path(), &source);
        let picture = images(&text)[0];
        let bottom = picture.origin.y + picture.size.height;
        assert!(rect_at(&text, &window, "첫 줄").origin.y < bottom && rect_at(&text, &window, "code").origin.y >= bottom && rect_at(&text, &window, "code").origin.x < 80.);
        let source = format!("{}\n\n```\ncode\n```\n아래 문단\n", image("x=0.000;wrap=1;beside=4"));
        show(&text, base.path(), &source);
        assert!(rect_at(&text, &window, "code").origin.x > right && rect_at(&text, &window, "아래 문단").origin.y >= bottom && rect_at(&text, &window, "아래 문단").origin.x < 40.);
        let source = format!("{}\n\n첫 줄\n\n---\n아래 문단\n", image("x=0.000;wrap=1;beside=4"));
        show(&text, base.path(), &source);
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom && rect_at(&text, &window, "아래 문단").origin.x < 40.);
        assert_eq!(text.string().to_string(), source, "a count the note cannot fill is left alone");
        // A block that cannot stack, put into a column, ends it for good.
        show(&text, base.path(), &three);
        caret_after(&text, "첫 줄");
        insert(&text, "\n```\ncode\n```");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n```\ncode\n```\n둘째 줄\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1")));
        assert!(rect_at(&text, &window, "code").origin.y >= bottom && rect_at(&text, &window, "둘째 줄").origin.x < 40.);

        // Block handles: a line dropped among the lines of a column joins it,
        // and a line dropped below the row leaves it.
        let two = format!("{}\n\n첫 줄\n둘째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=2"));
        show(&text, base.path(), &two);
        let picture = images(&text)[0];
        let (right, bottom) = (picture.origin.x + picture.size.width, picture.origin.y + picture.size.height);
        let below = rect_at(&text, &window, "아래 문단");
        let second = rect_at(&text, &window, "둘째 줄");
        let handle = handle_at(&text, &window, NSPoint::new(below.origin.x + 30., below.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(right + 120., bottom - 6.), NSPoint::new(right + 120., second.origin.y + second.size.height + 12.)]);
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n둘째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=3")), "dropped at the end of the column");
        assert!(rect_at(&text, &window, "아래 문단").origin.x >= right + 20. && rect_at(&text, &window, "아래 문단").origin.y < bottom);
        key(&text, &window, 53, "\u{1b}");
        let first = rect_at(&text, &window, "첫 줄");
        let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
        assert!(handle.frame().origin.x > right - 10., "a side line has its handle in its own column: {:?}", handle.frame());
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., bottom + 10.), NSPoint::new(40., bottom + 60.)]);
        assert_eq!(text.string().to_string(), format!("{}\n\n둘째 줄\n아래 문단\n첫 줄\n", image("x=0.000;wrap=1;beside=2")), "dropped below the row");
        assert!(rect_at(&text, &window, "첫 줄").origin.y >= bottom && rect_at(&text, &window, "첫 줄").origin.x < 40.);
        key(&text, &window, 53, "\u{1b}");
        // Between two lines of the column.
        let (top, target) = (rect_at(&text, &window, "둘째 줄"), rect_at(&text, &window, "아래 문단"));
        let handle = handle_at(&text, &window, NSPoint::new(40., rect_at(&text, &window, "첫 줄").origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(right + 120., bottom - 6.), NSPoint::new(right + 120., (top.origin.y + target.origin.y) / 2. + 6.)]);
        assert_eq!(text.string().to_string(), format!("{}\n\n둘째 줄\n첫 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=3")), "dropped between the column's lines");
        while text.undoManager().unwrap().canUndo() { undo(&text, base.path()); }
        assert_eq!(text.string().to_string(), two, "undo takes every move and its count back");

        // A selected side block is deleted with its place in the column, in
        // one undo step.
        show(&text, base.path(), &three);
        let second = rect_at(&text, &window, "둘째 줄");
        let handle = handle_at(&text, &window, NSPoint::new(second.origin.x + 30., second.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[]);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), format!("{}\n\n첫 줄\n셋째 줄\n아래 문단\n", image("x=0.000;wrap=1;beside=2")));
        assert!(rect_at(&text, &window, "아래 문단").origin.y >= bottom);
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), three);

        // The placement menu moves the image and keeps the column; a whole
        // row has no column and drops the count. Deleting the image leaves
        // its side lines as ordinary text.
        let view = image_view(&text);
        let menu: Retained<NSMenu> = msg_send![&*view, menuForEvent:&*mouse(&window, NSEventType::RightMouseDown, NSPoint::ZERO)];
        menu.performActionForItemAtIndex(2);
        assert_eq!(text.string().to_string(), three.replace("x=0.000;wrap=1;beside=3", "x=1.000;wrap=1;beside=3"));
        let picture = images(&text)[0];
        assert!(rect_at(&text, &window, "셋째 줄").origin.x < 40. && rect_at(&text, &window, "셋째 줄").origin.y < picture.origin.y + picture.size.height);
        let view = image_view(&text);
        let menu: Retained<NSMenu> = msg_send![&*view, menuForEvent:&*mouse(&window, NSEventType::RightMouseDown, NSPoint::ZERO)];
        menu.performActionForItemAtIndex(0);
        assert_eq!(text.string().to_string(), three.replace("x=0.000;wrap=1;beside=3", "x=0.000;wrap=0"));
        show(&text, base.path(), &three);
        let view = image_view(&text);
        let menu: Retained<NSMenu> = msg_send![&*view, menuForEvent:&*mouse(&window, NSEventType::RightMouseDown, NSPoint::ZERO)];
        menu.performActionForItemAtIndex(4);
        let plain = text.string().to_string();
        assert!(images(&text).is_empty() && plain.ends_with("첫 줄\n둘째 줄\n셋째 줄\n아래 문단\n") && !plain.contains("stology"), "{plain:?}");
        assert!(rect_at(&text, &window, "셋째 줄").origin.x < 40.);

        // Text beside a table stacks the same way; the table's grid comment
        // holds the count.
        let left_table = "| <!--stology-grid {\"wrap\":true}-->가 | 나 |\n| --- | --- |\n| 1 | 2 |\n\n";
        let source = format!("{left_table}표 옆 첫 줄\n아래 문단\n");
        show(&text, base.path(), &source);
        assert_eq!(text.string().to_string(), source);
        let grid = tables(&text)[0];
        caret_after(&text, "표 옆 첫 줄");
        enter(&text);
        insert(&text, "표 옆 둘째 줄");
        assert_eq!(text.string().to_string(), format!("{}표 옆 첫 줄\n표 옆 둘째 줄\n아래 문단\n", left_table.replace("{\"wrap\":true}", "{\"beside\":2,\"wrap\":true}")));
        let second = rect_at(&text, &window, "표 옆 둘째 줄");
        assert!(second.origin.x > grid.origin.x + grid.size.width && second.origin.y < grid.origin.y + grid.size.height, "{second:?} beside {grid:?}");
        assert!(rect_at(&text, &window, "아래 문단").origin.x < 40. && rect_at(&text, &window, "아래 문단").origin.y >= grid.origin.y + grid.size.height - 24.);
        while text.undoManager().unwrap().canUndo() { undo(&text, base.path()); }
        assert_eq!(text.string().to_string(), source);
        assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on an exception");
        assert_eq!(PANICS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on a panic");

        // A drag from the page margin selects whole blocks; Escape lets go,
        // Backspace deletes them in one undo step and copy takes their Markdown.
        let source = "가 문단\n나 문단\n다 문단\n라 문단\n";
        show(&text, base.path(), source);
        let (second, third) = (rect_at(&text, &window, "나 문단"), rect_at(&text, &window, "다 문단"));
        let sweep = |text: &NSTextView| drag(text, text, &window, NSPoint::new(8., second.origin.y + 6.), &[NSPoint::new(12., second.origin.y + 12.), NSPoint::new(14., third.origin.y + 8.)]);
        sweep(&text);
        capture(&scroll, "selected");
        key(&text, &window, 53, "\u{1b}");
        key(&text, &window, 51, "\u{7f}");
        assert_ne!(text.string().to_string(), "가 문단\n라 문단\n", "Escape cleared the block selection");
        show(&text, base.path(), source);
        sweep(&text);
        let board = NSPasteboard::generalPasteboard();
        let saved: Vec<_> = board.types().into_iter().flat_map(|types| types.to_vec())
            .filter_map(|t| board.dataForType(&t).map(|d| (t, d))).collect();
        let _: () = msg_send![&*text, copy:std::ptr::null::<objc2::runtime::AnyObject>()];
        let copied = board.stringForType(NSPasteboardTypeString).map(|s| s.to_string());
        board.clearContents();
        for (t, d) in saved { board.setData_forType(Some(&d), &t); }
        assert_eq!(copied.as_deref(), Some("나 문단\n다 문단\n"));
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), "가 문단\n라 문단\n");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        // A plain click in the margin is still an ordinary click.
        click(&text, &window, NSPoint::new(8., second.origin.y + 6.));
        insert(&text, "!");
        assert!(text.string().to_string().contains("!나 문단") || text.string().to_string().contains("나 문단!"), "{:?}", text.string().to_string());
        let _ = caret(&text, &window);

        // A quote and the hidden blank line under it are one block. They
        // move, go and are copied together, so what comes to stand under
        // the quote is never read as more of it.
        let source = "가 문단\n> 인용\n\n다 문단\n라 문단\n";
        show(&text, base.path(), source);
        let (quote, third, last) = (rect_at(&text, &window, "인용"), rect_at(&text, &window, "다 문단"), rect_at(&text, &window, "라 문단"));
        assert!((third.origin.y - quote.origin.y - (last.origin.y - third.origin.y)).abs() < 0.5, "the blank line under a quote takes room: {quote:?} {third:?} {last:?}");
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        assert!((handle.frame().origin.y - quote.origin.y).abs() < 14., "{:?} beside {quote:?}", handle.frame());
        // Between the quote and the next line there is no block to hover.
        let between = handle_at(&text, &window, NSPoint::new(third.origin.x + 30., third.origin.y - 3.));
        assert!((between.frame().origin.y - quote.origin.y).abs() < 14. || (between.frame().origin.y - third.origin.y).abs() < 14., "a handle of its own for the hidden line: {:?}", between.frame());
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., third.origin.y + 20.), NSPoint::new(40., last.origin.y + last.size.height + 30.)]);
        // At the end of the note the quote parts from nothing: the line goes.
        assert_eq!(text.string().to_string(), "가 문단\n다 문단\n라 문단\n> 인용\n", "a quote moves to the end without its blank line");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[]);
        let board = NSPasteboard::generalPasteboard();
        let saved: Vec<_> = board.types().into_iter().flat_map(|types| types.to_vec())
            .filter_map(|t| board.dataForType(&t).map(|d| (t, d))).collect();
        let _: () = msg_send![&*text, copy:std::ptr::null::<objc2::runtime::AnyObject>()];
        let copied = board.stringForType(NSPasteboardTypeString).map(|s| s.to_string());
        board.clearContents();
        for (t, d) in saved { board.setData_forType(Some(&d), &t); }
        assert_eq!(copied.as_deref(), Some("> 인용\n\n"));
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), "가 문단\n다 문단\n라 문단\n", "a quote goes with its blank line");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        // A block moved under the quote stands a row below it.
        let first = rect_at(&text, &window, "가 문단");
        let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., quote.origin.y + 20.), NSPoint::new(40., third.origin.y + 2.)]);
        assert_eq!(text.string().to_string(), "> 인용\n\n가 문단\n다 문단\n라 문단\n");
        undo(&text, base.path());
        // The note ends with a quote: with the blank line that ends it, shown
        // as the row to write on, and with the empty row Enter leaves below
        // the hidden one. A block moved to that end stands under the quote.
        for (source, moved) in [
            ("가 문단\n나 문단\n> 인용\n\n", "나 문단\n> 인용\n\n가 문단\n"),
            ("가 문단\n나 문단\n> 인용\n\n\n", "나 문단\n> 인용\n\n\n가 문단\n"),
            ("가 문단\n나 문단\n> 인용\n", "나 문단\n> 인용\n\n가 문단\n"),
        ] {
            show(&text, base.path(), source);
            let (first, quote) = (rect_at(&text, &window, "가 문단"), rect_at(&text, &window, "인용"));
            let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
            drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., quote.origin.y), NSPoint::new(40., quote.origin.y + 160.)]);
            assert_eq!(text.string().to_string(), moved, "{source:?}");
            let (quote, landed) = (rect_at(&text, &window, "인용"), rect_at(&text, &window, "가 문단"));
            assert!(landed.origin.y > quote.origin.y, "{source:?}: {landed:?} under {quote:?}");
            let _ = caret(&text, &window);
            undo(&text, base.path());
            assert_eq!(text.string().to_string(), source);
        }

        // ⌘D grows the text selection to its line and then selects the block
        // itself. Backspace, copy, the question box and the handle take it
        // like a block chosen with the mouse.
        let source = "가 문단\n나 문단\n\n다 문단\n라 문단\n";
        let to_block = |text: &NSTextView, word: &str| {
            show(text, base.path(), source);
            text.setSelectedRange(NSRange::new(source[..source.find(word).unwrap()].encode_utf16().count(), 0));
            for _ in 0..6 {
                if editor::selected_block_count(text) > 0 { return; }
                command_d(text, &window);
            }
            panic!("⌘D never selected the block of {word:?}");
        };
        to_block(&text, "다 문단");
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!((editor::selected_block_count(&text), selection.length), (1, 0), "the block holds the selection, the text a caret");
        capture(&scroll, "command-d-block");
        let excerpt = editor::note_excerpt(&text, "노트").expect("selected block for the question box");
        assert_eq!(excerpt.blocks.len(), 1);
        let board = NSPasteboard::generalPasteboard();
        let saved: Vec<_> = board.types().into_iter().flat_map(|types| types.to_vec())
            .filter_map(|t| board.dataForType(&t).map(|d| (t, d))).collect();
        let _: () = msg_send![&*text, copy:std::ptr::null::<objc2::runtime::AnyObject>()];
        let copied = board.stringForType(NSPasteboardTypeString).map(|s| s.to_string());
        board.clearContents();
        for (t, d) in saved { board.setData_forType(Some(&d), &t); }
        assert_eq!(copied.as_deref(), Some("다 문단\n"));
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), "가 문단\n나 문단\n\n라 문단\n", "Backspace deletes the block ⌘D selected");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        // Escape lets go of it and leaves the text alone.
        to_block(&text, "다 문단");
        key(&text, &window, 53, "\u{1b}");
        key(&text, &window, 51, "\u{7f}");
        assert!(editor::selected_block_count(&text) == 0 && text.string().to_string().contains("라 문단"), "{:?}", text.string().to_string());
        // Once more takes the paragraph's other line, and the handle moves both.
        to_block(&text, "가 문단");
        command_d(&text, &window);
        assert_eq!(editor::selected_block_count(&text), 2);
        let (first, end) = (rect_at(&text, &window, "가 문단"), rect_at(&text, &window, "라 문단"));
        let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., first.origin.y + 40.), NSPoint::new(40., end.origin.y + end.size.height + 20.)]);
        let moved = text.string().to_string();
        let at = |needle: &str| moved.find(needle).unwrap();
        assert!(at("라 문단") < at("가 문단") && at("가 문단") < at("나 문단"), "both lines moved below: {moved:?}");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), source);
        // The last step is the whole note: every block of it, and a
        // further press changes nothing.
        to_block(&text, "가 문단");
        command_d(&text, &window);
        for _ in 0..2 {
            command_d(&text, &window);
            let selection: NSRange = msg_send![&*text, selectedRange];
            assert_eq!((editor::selected_block_count(&text), selection.length), (4, 0));
        }
        key(&text, &window, 53, "\u{1b}");

        // A rule does not depend on the block above it: typed right under a
        // text line it is the same rule, and that line stays body text.
        show(&text, base.path(), "본문\n\n---\n뒤\n");
        let spaced = (rect_at(&text, &window, "본문"), rect_at(&text, &window, "---"), rect_at(&text, &window, "뒤"));
        show(&text, base.path(), "본문\n--");
        insert(&text, "-");
        insert(&text, "뒤");
        editor::style_with_base(&text, Some(base.path()));
        assert_eq!(text.string().to_string(), "본문\n---\n뒤");
        capture(&scroll, "rule-under-text");
        let tight = (rect_at(&text, &window, "본문"), rect_at(&text, &window, "---"), rect_at(&text, &window, "뒤"));
        assert_eq!(tight.0.size.height, spaced.0.size.height, "the line above stays body text");
        assert_eq!(tight.2.origin.y - tight.1.origin.y, spaced.2.origin.y - spaced.1.origin.y, "same rule row");
        assert_eq!(tight.1.origin.y - tight.0.origin.y, spaced.0.size.height.max(26.) + 2., "the rule starts right under the text line");

        // The caret treats a rule as one block: arrows and clicks pass over
        // its hidden marks, and Backspace below it removes it at once.
        let rule_at = "본문\n".encode_utf16().count();
        let position = |text: &NSTextView| { let range: NSRange = msg_send![text, selectedRange]; range.location };
        let nil = std::ptr::null::<objc2::runtime::AnyObject>();
        let _: () = msg_send![&*text, moveLeft:nil];
        assert_eq!(position(&text), rule_at + 4, "left from 뒤 stops at the start of its line");
        let _: () = msg_send![&*text, moveLeft:nil];
        assert_eq!(position(&text), rule_at - 1, "left again lands at the end of 본문");
        let _: () = msg_send![&*text, moveRight:nil];
        assert_eq!(position(&text), rule_at + 4, "right crosses the rule in one step");
        let _: () = msg_send![&*text, moveUp:nil];
        assert!(position(&text) < rule_at, "up crosses the rule");
        let _: () = msg_send![&*text, moveDown:nil];
        assert!(position(&text) >= rule_at + 4, "down crosses the rule");
        click(&text, &window, NSPoint::new(300., tight.1.origin.y + tight.1.size.height / 2.));
        assert_eq!(position(&text), rule_at + 4, "a click on the rule puts the caret below it");
        // Reopen so the undo step holds only the Backspace.
        show(&text, base.path(), "본문\n---\n뒤");
        text.setSelectedRange(NSRange::new(rule_at + 4, 0));
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), "본문\n뒤", "one Backspace removes the rule");
        assert_eq!(position(&text), rule_at);
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), "본문\n---\n뒤", "one undo restores it");
        // However undo leaves the selection, a rule never stays highlighted.
        text.setSelectedRange(NSRange::new(rule_at, 4));
        let _: () = msg_send![&*text, stologySettleRule:nil];
        let after: NSRange = msg_send![&*text, selectedRange];
        assert_eq!((after.location, after.length), (rule_at + 4, 0), "the restored rule is not left selected");
        // Undo restyles by itself, without waiting for the app's next pass:
        // a restored table gets its overlay back straight away.
        let table = "앞\n\n| 가 | 나 |\n| --- | --- |\n| 1 | 2 |\n\n뒤";
        show(&text, base.path(), table);
        text.setSelectedRange(NSRange::new(table.encode_utf16().count() - 1, 0));
        key(&text, &window, 51, "\u{7f}");
        assert!(tables(&text).is_empty() && !text.string().to_string().contains("가"), "Backspace removed the table");
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), table);
        assert_eq!(tables(&text).len(), 1, "undo redraws what it restores");
        text.undoManager().unwrap().redo();
        assert!(tables(&text).is_empty(), "redo redraws too");
        // Quotes in a column of side text. A quote and the hidden blank line
        // under it are one block, and the attachment counts blocks: that
        // line is never a line of its own beside it, and the text below the
        // row never moves up into the column.
        let column = |count: &str, body: &str| format!("{}\n\n{body}", image(&format!("x=0.000;wrap=1{count}")));
        let is_beside = |text: &NSTextView, needle: &str| {
            let (line, picture) = (rect_at(text, &window, needle), images(text)[0]);
            line.origin.x >= picture.origin.x + picture.size.width + 20. && line.origin.y < picture.origin.y + picture.size.height
        };
        let is_below = |text: &NSTextView, needle: &str| {
            let (line, picture) = (rect_at(text, &window, needle), images(text)[0]);
            line.origin.x < 40. && line.origin.y >= picture.origin.y + picture.size.height
        };
        let rewind = |text: &NSTextView, to: &str| {
            while text.string().to_string() != to && text.undoManager().unwrap().canUndo() {
                undo(text, base.path());
            }
            assert_eq!(text.string().to_string(), to, "undo takes the text and the count back together");
        };
        let (right, bottom) = (225., 144.);
        // Enter at the end of a quote: the blank line that ends it and the
        // line to write on. One block more beside the image.
        let lone = column("", "> 인용\n아래\n");
        show(&text, base.path(), &lone);
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"));
        caret_after(&text, "인용");
        enter(&text);
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n\n아래\n"), "Enter in a side quote counts the quote and the new line");
        let (quote, line) = (rect_at(&text, &window, "인용"), caret(&text, &window));
        assert!(line.origin.x >= right + 20. && line.origin.y > quote.origin.y && line.origin.y < quote.origin.y + 40., "the caret is beside the image, a row under the quote: {line:?} under {quote:?}");
        assert!(is_below(&text, "아래"), "the text below the row stays below");
        insert(&text, "새 글");
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n새 글\n아래\n"));
        assert!(is_beside(&text, "새 글") && is_below(&text, "아래"));
        capture(&scroll, "column-quote");
        rewind(&text, &lone);
        show(&text, base.path(), &lone);
        caret_after(&text, "인용");
        enter(&text);
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), lone, "one undo takes back Enter in a quote and the count it wrote");
        // Enter inside the quote's text: the rest is the next line of the column.
        show(&text, base.path(), &lone);
        caret_after(&text, "> 인");
        enter(&text);
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인\n\n용\n아래\n"));
        assert!(is_beside(&text, "용\n") && is_below(&text, "아래"));
        // Shift+Enter keeps writing the quote, on the column's next line.
        show(&text, base.path(), &lone);
        caret_after(&text, "인용");
        let _: () = msg_send![&*text, insertLineBreak:std::ptr::null::<objc2::runtime::AnyObject>()];
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n> \n아래\n"));
        assert!(is_below(&text, "아래"));

        // The quote is the column's last line and has its blank line: the
        // line break Enter writes goes behind that line, behind the column,
        // and the line it opens is the column's next one all the same.
        let ends = column(";beside=2", "옆 줄\n> 인용\n\n아래\n");
        show(&text, base.path(), &ends);
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"), "the hidden line under the column's last quote is no line of its own");
        caret_after(&text, "인용");
        enter(&text);
        assert_eq!(text.string().to_string(), column(";beside=3", "옆 줄\n> 인용\n\n\n아래\n"));
        let (quote, line) = (rect_at(&text, &window, "인용"), caret(&text, &window));
        assert!(line.origin.x >= right + 20. && line.origin.y > quote.origin.y && line.origin.y < quote.origin.y + 40., "the caret is in the column, under the quote: {line:?} under {quote:?}");
        assert!(is_below(&text, "아래"));
        // Enter on that empty line leaves the column, as under any side line.
        enter(&text);
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n> 인용\n\n\n아래\n"));
        let line = caret(&text, &window);
        assert!(line.origin.x < 40. && line.origin.y >= bottom, "the caret is below the image: {line:?}");
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"));
        rewind(&text, &ends);
        // In a column that reaches the bottom of the image, that line starts
        // below the row.
        let filled = column(";beside=4", "가 줄\n나 줄\n다 줄\n> 인용\n아래\n");
        show(&text, base.path(), &filled);
        assert!(is_beside(&text, "인용"));
        caret_after(&text, "인용");
        enter(&text);
        assert_eq!(text.string().to_string(), column(";beside=4", "가 줄\n나 줄\n다 줄\n> 인용\n\n\n아래\n"));
        let line = caret(&text, &window);
        assert!(line.origin.x < 40. && line.origin.y >= bottom, "the line after a full column is below the image: {line:?}");
        rewind(&text, &filled);

        // A line that becomes a quote hides the blank line under it. When
        // that line was one of the column's, the column has a line less; the
        // text below does not move up into its place. Undone, or with the
        // mark taken away again, the blank line is back in the column.
        let plain = column(";beside=3", "옆 줄\n인용\n\n아래\n");
        let marked = column(";beside=2", "옆 줄\n> 인용\n\n아래\n");
        show(&text, base.path(), &plain);
        caret_before(&text, "인용");
        insert(&text, ">");
        insert(&text, " ");
        assert_eq!(text.string().to_string(), marked, "the hidden line is no longer counted");
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"), "and the text below stays below");
        rewind(&text, &plain);
        show(&text, base.path(), &marked);
        caret_before(&text, "인용");
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), plain, "the line shown again is a line of the column");
        assert!(is_below(&text, "아래"));
        rewind(&text, &marked);
        // Below the column, the blank line was no line of it and is none now.
        show(&text, base.path(), &column(";beside=2", "옆 줄\n인용\n\n아래\n"));
        caret_before(&text, "인용");
        insert(&text, ">");
        insert(&text, " ");
        assert_eq!(text.string().to_string(), marked);
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"));

        // Backspace on the line under a quote takes the hidden line with the
        // line break: one block less in the column, or the same blocks when
        // the line joined was the first one below the row.
        let under = column(";beside=3", "옆 줄\n> 인용\n\n다음\n아래\n");
        show(&text, base.path(), &under);
        assert!(is_beside(&text, "다음") && is_below(&text, "아래"));
        caret_before(&text, "다음");
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n> 인용다음\n아래\n"));
        assert!(is_beside(&text, "다음") && is_below(&text, "아래"));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), under, "one undo puts the line, its hidden line and the count back");
        let edge = column(";beside=2", "옆 줄\n> 인용\n\n아래\n끝 문단\n");
        show(&text, base.path(), &edge);
        caret_before(&text, "아래");
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n> 인용아래\n끝 문단\n"));
        assert!(is_beside(&text, "아래") && is_below(&text, "끝 문단"));
        rewind(&text, &edge);

        // The block handle takes a quote with its hidden line into a column
        // and out of it. At the end of the note the quote parts from nothing
        // and the line goes.
        let outside = column(";beside=2", "옆 줄\n둘째 줄\n> 인용\n\n아래\n");
        show(&text, base.path(), &outside);
        let (first, second, quote) = (rect_at(&text, &window, "옆 줄"), rect_at(&text, &window, "둘째 줄"), rect_at(&text, &window, "인용"));
        assert!(quote.origin.y >= bottom);
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(right + 120., bottom - 6.), NSPoint::new(right + 120., (first.origin.y + second.origin.y) / 2. + 6.)]);
        assert_eq!(text.string().to_string(), column(";beside=3", "옆 줄\n> 인용\n\n둘째 줄\n아래\n"), "a quote dropped between the column's lines is one more block of it");
        assert!(is_beside(&text, "인용") && is_beside(&text, "둘째 줄") && is_below(&text, "아래"));
        key(&text, &window, 53, "\u{1b}");
        let quote = rect_at(&text, &window, "인용");
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., bottom + 10.), NSPoint::new(40., bottom + 90.)]);
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n둘째 줄\n아래\n> 인용\n"), "dropped below the row it leaves the column");
        assert!(is_beside(&text, "둘째 줄") && is_below(&text, "아래") && rect_at(&text, &window, "인용").origin.y >= bottom);
        key(&text, &window, 53, "\u{1b}");
        rewind(&text, &outside);
        // A side line taken from between a quote and an empty line: the
        // empty line stays a line of the column and does not become the
        // quote's hidden one, which would leave the column a block short.
        let bare = column(";beside=3", "> 인용\n가 줄\n\n아래\n");
        show(&text, base.path(), &bare);
        assert!(is_beside(&text, "가 줄") && is_below(&text, "아래"));
        let line = rect_at(&text, &window, "가 줄");
        let handle = handle_at(&text, &window, NSPoint::new(line.origin.x + 30., line.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., bottom + 10.), NSPoint::new(40., bottom + 90.)]);
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n\n아래\n가 줄\n"));
        assert!(is_beside(&text, "인용") && is_below(&text, "아래") && is_below(&text, "가 줄"));
        key(&text, &window, 53, "\u{1b}");
        rewind(&text, &bare);
        let line = rect_at(&text, &window, "가 줄");
        let handle = handle_at(&text, &window, NSPoint::new(line.origin.x + 30., line.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[]);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n\n아래\n"), "and so when the line is deleted");
        assert!(is_below(&text, "아래"));
        rewind(&text, &bare);

        // The note ends in the column's quote. The blank line that ends the
        // quote is shown there, as the row to write on: it is the column's
        // next line, and what is written on it stays beside the image.
        for open in ["> 인용", "> 인용\n"] {
            let open = column("", open);
            show(&text, base.path(), &open);
            caret_after(&text, "인용");
            enter(&text);
            assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n"), "{open:?}");
            let (quote, line) = (rect_at(&text, &window, "인용"), caret(&text, &window));
            assert!(line.origin.y > quote.origin.y && line.origin.y < quote.origin.y + 40., "{open:?}: the caret is a row under the quote: {line:?} under {quote:?}");
            insert(&text, "새 글");
            assert_eq!(text.string().to_string(), column(";beside=2", "> 인용\n\n새 글\n"), "{open:?}");
            let written = rect_at(&text, &window, "새 글");
            assert!(is_beside(&text, "새 글") && (written.origin.y - line.origin.y).abs() < 8., "{open:?}: writing stays where the caret was: {written:?} after {line:?}");
            rewind(&text, &open);
        }

        // Beside a table the quote counts the same way, in the grid comment.
        let source = format!("{left_table}> 표 옆 인용\n아래 문단\n");
        show(&text, base.path(), &source);
        let grid = tables(&text)[0];
        caret_after(&text, "표 옆 인용");
        enter(&text);
        insert(&text, "표 옆 둘째 줄");
        assert_eq!(text.string().to_string(), format!("{}> 표 옆 인용\n\n표 옆 둘째 줄\n아래 문단\n", left_table.replace("{\"wrap\":true}", "{\"beside\":2,\"wrap\":true}")));
        let second = rect_at(&text, &window, "표 옆 둘째 줄");
        assert!(second.origin.x > grid.origin.x + grid.size.width && second.origin.y < grid.origin.y + grid.size.height, "{second:?} beside {grid:?}");
        assert!(rect_at(&text, &window, "아래 문단").origin.x < 40. && rect_at(&text, &window, "아래 문단").origin.y >= grid.origin.y + grid.size.height - 24.);
        rewind(&text, &source);

        // ⌘D in a column: the side line it selects goes, or moves, with its
        // place in the column, like one chosen with the mouse.
        let stacked = column(";beside=3", "옆 줄\n둘째 줄\n셋째 줄\n아래\n");
        let pick = |text: &NSTextView, source: &str, word: &str| {
            show(text, base.path(), source);
            text.setSelectedRange(NSRange::new(source[..source.find(word).unwrap()].encode_utf16().count(), 0));
            for _ in 0..6 {
                if editor::selected_block_count(text) > 0 { return; }
                command_d(text, &window);
            }
            panic!("⌘D never selected the block of {word:?}");
        };
        pick(&text, &stacked, "둘째 줄");
        assert_eq!(editor::selected_block_count(&text), 1);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n셋째 줄\n아래\n"), "Backspace on a side line ⌘D selected");
        assert!(is_beside(&text, "셋째 줄") && is_below(&text, "아래"));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), stacked);
        pick(&text, &stacked, "둘째 줄");
        let second = rect_at(&text, &window, "둘째 줄");
        let handle = handle_at(&text, &window, NSPoint::new(second.origin.x + 30., second.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., bottom + 10.), NSPoint::new(40., bottom + 90.)]);
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n셋째 줄\n아래\n둘째 줄\n"), "the handle moves the side line ⌘D selected out of the column");
        assert!(is_beside(&text, "셋째 줄") && is_below(&text, "아래") && is_below(&text, "둘째 줄"));
        key(&text, &window, 53, "\u{1b}");
        rewind(&text, &stacked);
        // Once more takes the lines around it, the one below the row too.
        pick(&text, &stacked, "둘째 줄");
        command_d(&text, &window);
        let taken = editor::selected_block_count(&text);
        assert!(taken > 1, "{taken}");
        key(&text, &window, 51, "\u{7f}");
        let left = text.string().to_string();
        assert!(!left.contains("둘째 줄") && left.contains("![그림]"), "{left:?}");
        let (remaining, counted) = (["옆 줄", "셋째 줄"].iter().filter(|line| left.contains(**line)).count(), beside_count(&text));
        assert!(counted == remaining.max(1) && (!left.contains("아래") || is_below(&text, "아래")), "{taken} blocks went, {remaining} side lines stay: {left:?}");
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), stacked);
        // The side line under a quote, selected so, goes the same way; and a
        // side quote selected by its handle goes with its hidden line, as
        // the one block of the column it is.
        pick(&text, &under, "다음");
        assert_eq!(editor::selected_block_count(&text), 1);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n> 인용\n\n아래\n"));
        assert!(is_beside(&text, "인용") && is_below(&text, "아래"));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), under);
        let quote = rect_at(&text, &window, "인용");
        let handle = handle_at(&text, &window, NSPoint::new(quote.origin.x + 30., quote.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[]);
        key(&text, &window, 51, "\u{7f}");
        assert_eq!(text.string().to_string(), column(";beside=2", "옆 줄\n다음\n아래\n"));
        assert!(is_beside(&text, "다음") && is_below(&text, "아래"));
        undo(&text, base.path());
        assert_eq!(text.string().to_string(), under);
        // A side quote or list item that ⌘D selected goes the way one chosen
        // by its handle does: the column counts one line fewer, and one undo
        // brings back the line and the count together. Beside a table too.
        let listed = column(";beside=3", "옆 줄\n- 목록\n다음\n아래\n");
        let counted_table = left_table.replace("{\"wrap\":true}", "{\"beside\":2,\"wrap\":true}");
        let table_quote = format!("{counted_table}> 표 옆 인용\n\n표 옆 둘째 줄\n아래 문단\n");
        let table_list = format!("{counted_table}- 표 옆 목록\n표 옆 둘째 줄\n아래 문단\n");
        for (source, word, left) in [
            (&under, "인용", column(";beside=2", "옆 줄\n다음\n아래\n")),
            (&listed, "목록", column(";beside=2", "옆 줄\n다음\n아래\n")),
            (&table_quote, "표 옆 인용", format!("{left_table}표 옆 둘째 줄\n아래 문단\n")),
            (&table_list, "표 옆 목록", format!("{left_table}표 옆 둘째 줄\n아래 문단\n")),
        ] {
            pick(&text, source, word);
            assert_eq!(editor::selected_block_count(&text), 1, "{word}");
            key(&text, &window, 51, "\u{7f}");
            assert_eq!(text.string().to_string(), left, "Backspace on the side {word} ⌘D selected");
            undo(&text, base.path());
            assert_eq!(text.string().to_string(), **source, "one undo brings back {word} and its place in the column");
        }

        // The note ends in a quote, with or without the row under it, and
        // the caret is on its last row: a block or the image moved to that
        // end stands under the quote, and nothing is dropped on the way.
        for tail in ["> 인용\n\n", "> 인용\n\n\n", "> 인용\n", "> 인용"] {
            let source = format!("가 문단\n{}\n\n나 문단\n{tail}", image("x=0.000;wrap=0"));
            for needle in ["가 문단", "![그림]"] {
                show(&text, base.path(), &source);
                let _ = caret(&text, &window);
                let quote = rect_at(&text, &window, "인용");
                let from = if needle == "가 문단" { rect_at(&text, &window, needle) } else { images(&text)[0] };
                let handle = handle_at(&text, &window, NSPoint::new(from.origin.x + 30., from.origin.y + 8.));
                drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., quote.origin.y), NSPoint::new(40., quote.origin.y + 160.)]);
                let moved = text.string().to_string();
                assert!(moved.find(needle) > moved.find("인용") && moved.len() >= source.trim_end().len(), "{tail:?}: {needle} moved to the end: {moved:?}");
                let landed = if needle == "가 문단" { rect_at(&text, &window, needle) } else { images(&text)[0] };
                assert!(landed.origin.y > rect_at(&text, &window, "인용").origin.y, "{tail:?}: {needle} is under the quote");
                let _ = caret(&text, &window);
                key(&text, &window, 53, "\u{1b}");
                rewind(&text, &source);
            }
        }
        // A note that ends with a blank line, the caret on it: the same moves.
        let source = format!("가 문단\n{}\n\n> 인용\n\n나 문단\n\n", image("x=0.000;wrap=1"));
        show(&text, base.path(), &source);
        let _ = caret(&text, &window);
        let (first, last) = (rect_at(&text, &window, "가 문단"), rect_at(&text, &window, "나 문단"));
        let handle = handle_at(&text, &window, NSPoint::new(first.origin.x + 30., first.origin.y + 8.));
        drag(&handle, &text, &window, mid(handle.frame()), &[NSPoint::new(40., last.origin.y), NSPoint::new(40., last.origin.y + 160.)]);
        let moved = text.string().to_string();
        assert!(moved.find("가 문단") > moved.find("나 문단"), "{moved:?}");
        key(&text, &window, 53, "\u{1b}");
        rewind(&text, &source);
        assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on an exception");
        assert_eq!(PANICS.load(std::sync::atomic::Ordering::Relaxed), 0, "no action was dropped on a panic");
        println!("PASS: attachment rows (left/right/whole row, pairs, right tables, code beside an image), image drag and menu placement, table placement from the cell menu, side blocks by click and drop, columns of side text (Enter, full column, leaving, joins, pastes, lists, tables, handles, delete, placement, undo), block handle moves, block and image moves in a note that ends with a blank line, margin selection with delete/copy/undo, ⌘D block selection with delete/copy/attach/move, quotes in a column (Enter, leaving, hidden line shown and hidden, joins, handles, note end, beside a table), ⌘D on side lines, moves to the end of a note that ends in a quote, hidden image lines skipped");
    }
}
