//! Native image paste, placement, deletion, undo and read-only regression checks.
//! Pass `--drag-perf` to measure synthetic AppKit drags without touching the
//! clipboard. This times event handlers and layout, not screen presentation.
//! Pass `--drop-files` to exercise a Finder-style drop on a private pasteboard.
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
use objc2::{class, define_class, msg_send, rc::Retained, runtime::{NSObject, ProtocolObject}, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSData, NSPoint, NSRange, NSRect, NSSize, NSString, NSURL};
use std::path::PathBuf;
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StologyImageSmokeDrag"]
    #[ivars = (Retained<NSPasteboard>, NSPoint)]
    struct Drag;
    impl Drag {
        #[unsafe(method(draggingPasteboard))]
        fn board(&self) -> *mut NSPasteboard { Retained::autorelease_return(self.ivars().0.clone()) }
        #[unsafe(method(draggingLocation))]
        fn location(&self) -> NSPoint { self.ivars().1 }
    }
);
fn import(bytes: &[u8], _: &str) -> Result<(String, PathBuf), String> {
    let base = PathBuf::from(std::env::var("STOLOGY_IMAGE_TEST_DIR").unwrap());
    std::fs::create_dir_all(base.join("이미지")).unwrap();
    std::fs::write(base.join("이미지/test.png"), bytes).unwrap();
    Ok(("이미지/test.png".into(), base))
}
unsafe fn rect_of(text: &NSTextView, window: &NSWindow, needle: &str) -> NSRect {
    let source = text.string().to_string();
    let at = source[..source.find(needle).unwrap()].encode_utf16().count();
    let screen: NSRect = msg_send![text, firstRectForCharacterRange:NSRange::new(at, 1), actualRange:std::ptr::null_mut::<NSRange>()];
    text.convertRect_fromView(window.convertRectFromScreen(screen), None)
}
unsafe fn image(text: &NSTextView) -> Retained<NSView> {
    text.subviews()
        .iter()
        .find(|v| {
            let yes: bool = msg_send![&**v,isKindOfClass:class!(StologyInlineMarkdownImage)];
            yes
        })
        .expect("image overlay")
        .clone()
}
unsafe fn drop_batch(text: &NSTextView, window: &NSWindow) {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../qa/fixtures").canonicalize().unwrap();
    editor::set_image_importer(|bytes, ext| {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../qa/fixtures");
        let file = format!("diagram.{ext}");
        assert_eq!(std::fs::read(base.join(&file)).unwrap(), bytes);
        Ok((file, base))
    });
    let board = NSPasteboard::pasteboardWithUniqueName();
    let writers = ["diagram.jpg", "diagram.png"].map(|name| {
        let file = NSString::from_str(fixtures.join(name).to_str().unwrap());
        let item = NSPasteboardItem::new();
        assert!(item.setString_forType(&NSURL::fileURLWithPath(&file).absoluteString().unwrap(), &NSString::from_str("public.file-url")));
        ProtocolObject::from_retained(item)
    });
    assert!(board.writeObjects(&NSArray::from_retained_slice(&writers)));
    let tail = "~~~rust\n코드\n~~~\n아래";
    let source = format!("😀 위\n본문\n\n{tail}");
    text.setString(&NSString::from_str(&source));
    text.setSelectedRange(NSRange::new(0, 0));
    editor::style_with_base(text, None);
    text.undoManager().unwrap().removeAllActions();
    let point = text.convertPoint_toView(rect_of(text, window, "본문").mid(), None);
    let drag: Retained<Drag> = msg_send![super(Drag::alloc().set_ivars((board.clone(), point))), init];
    let taken: bool = msg_send![text, performDragOperation: &*drag];
    let _: () = msg_send![&*board, releaseGlobally];
    assert!(taken);
    let run_loop: Retained<objc2::runtime::AnyObject> = msg_send![class!(NSRunLoop), currentRunLoop];
    let date: Retained<objc2::runtime::AnyObject> = msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.02_f64];
    let _: () = msg_send![&*run_loop, runUntilDate: &*date];
    assert_eq!(text.undoManager().unwrap().groupingLevel(), 0);
    let image = |ext| format!("![이미지](<diagram.{ext}> \"stology:width=280;x=0.000;wrap=0\")\n\n");
    let one = format!("😀 위\n본문\n\n{}{tail}", image("jpg"));
    let two = format!("😀 위\n본문\n\n{}{}{tail}", image("jpg"), image("png"));
    assert_eq!(text.string().to_string(), two);
    text.undoManager().unwrap().undo();
    assert_eq!(text.string().to_string(), one);
    text.undoManager().unwrap().undo();
    assert_eq!(text.string().to_string(), source);
    text.undoManager().unwrap().redo();
    assert_eq!(text.string().to_string(), one);
    text.undoManager().unwrap().redo();
    assert_eq!(text.string().to_string(), two);
    assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
    println!("PASS: multiple-file drop / order / one undo and redo per image");
}
unsafe fn drag_perf(text: &NSTextView, window: &NSWindow) {
    use std::time::Instant;
    let base = tempfile::tempdir().unwrap();
    std::fs::write(base.path().join("a.png"), include_bytes!("../../qa/fixtures/diagram.png")).unwrap();
    let source = format!("![그림](a.png \"stology:width=240;x=0;wrap=0\")\n\n옆 글\n{}",
        "강의 **필기**\n- 다시 볼 내용과 참조 `p.37`\n- 확인할 내용\n\n".repeat(250));
    text.setString(&NSString::from_str(&source));
    text.setSelectedRange(NSRange::new(0, 0));
    editor::style_with_base(text, Some(base.path()));
    let view = image(text);
    let center = view.convertPoint_toView(view.bounds().mid(), None);
    let event = |kind, dx| NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, NSPoint::new(center.x + dx, center.y), NSEventModifierFlags::empty(),
        0., window.windowNumber(), None, 0, 1, 1.).unwrap();
    let down = event(NSEventType::LeftMouseDown, 0.);
    let up = event(NSEventType::LeftMouseUp, 0.);
    let drag = |dx| view.mouseDragged(&event(NSEventType::LeftMouseDragged, dx));
    editor::take_parse_runs();
    let at = Instant::now();
    view.mouseDown(&down);
    view.mouseUp(&up);
    let click = at.elapsed();
    let click_parses = editor::take_parse_runs();
    view.mouseDown(&down);
    let at = Instant::now();
    drag(300.);
    let first = at.elapsed();
    let preview = || text.subviews().into_iter().find_map(|v| v.downcast::<NSTextView>().ok());
    let right = preview().unwrap();
    assert!(right.string().to_string().contains("x=1.000;wrap=1"));
    editor::take_parse_runs();
    editor::take_restyled_lines();
    let mut ms = Vec::new();
    for dx in 301..=340 {
        let at = Instant::now();
        drag(dx as f64);
        ms.push(at.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    let (parses, lines) = (editor::take_parse_runs(), editor::take_restyled_lines());
    println!("{} B, click {click:?} ({click_parses} parses), first preview {first:?}, 40 same-side moves p50={:.3}ms p95={:.3}ms ({parses} parses, {lines} restyled lines)", source.len(), ms[20], ms[38]);
    assert_eq!((click_parses, parses, lines), (0, 0, 0));
    assert_eq!(preview().unwrap(), right);
    drag(0.);
    view.mouseUp(&up);
    assert!(preview().is_none());
    assert_eq!(text.string().to_string(), source);
    // Cross the initially laid-out viewport while holding the picture.
    let link = "![그림](a.png \"stology:width=240;x=0;wrap=0\")\n\n";
    let body: String = (0..90).map(|n| format!("필기 {n}\n")).collect();
    let note = format!("{link}{body}");
    text.setString(&NSString::from_str(&note));
    text.setSelectedRange(NSRange::new(0, 0));
    editor::style_with_base(text, Some(base.path()));
    // The off-screen window has no run loop to size the document view.
    let manager = text.textLayoutManager().unwrap();
    manager.ensureLayoutForRange(&manager.textContentManager().unwrap().documentRange());
    text.setFrameSize(NSSize::new(800., 3700.));
    text.undoManager().unwrap().removeAllActions();
    let view = image(text);
    let original = view.frame();
    let point = |kind, y| {
        let p = text.convertPoint_toView(NSPoint::new(original.mid().x, y + original.size.height / 2.), None);
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, p, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap()
    };
    view.mouseDown(&point(NSEventType::LeftMouseDown, original.origin.y));
    view.mouseDragged(&point(NSEventType::LeftMouseDragged, 300.));
    text.scrollPoint(NSPoint::new(0., 1320.));
    let y = rect_of(text, window, "필기 38").origin.y + 4.;
    assert!(text.visibleRect().origin.y > 1000.);
    view.mouseDragged(&point(NSEventType::LeftMouseDragged, y));
    let expected = body.replace("필기 38", &format!("{link}필기 38"));
    assert_eq!(preview().unwrap().string().to_string(), expected);
    view.mouseUp(&point(NSEventType::LeftMouseUp, y));
    assert_eq!(text.string().to_string(), expected);
    text.undoManager().unwrap().undo();
    assert_eq!(text.string().to_string(), note);
    assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
}
/// Drag an image by its middle. Returns whether the drag changed the note;
/// a drag that changes it must have shown the same result before mouse-up.
unsafe fn drag_body(view: &NSView, window: &NSWindow, dx: f64, dy: f64) -> bool {
    let center = view.convertPoint_toView(view.bounds().mid(), None);
    let parent = view.superview().unwrap().downcast::<NSTextView>().unwrap();
    let before = parent.string().to_string();
    let original = view.frame();
    let mut predicted = None;
    for (kind, progress) in [(NSEventType::LeftMouseDown, 0.), (NSEventType::LeftMouseDragged, 0.5),
                             (NSEventType::LeftMouseDragged, 1.), (NSEventType::LeftMouseUp, 1.)] {
        let point = NSPoint::new(center.x + dx * progress, center.y - dy * progress);
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap();
        match kind {
            NSEventType::LeftMouseDown => view.mouseDown(&event),
            NSEventType::LeftMouseDragged => {
                view.mouseDragged(&event);
                assert_eq!(parent.string().to_string(), before);
                predicted = parent.subviews().into_iter().find_map(|child| child.downcast::<NSTextView>().ok())
                    .map(|preview| (preview.string().to_string(), image(&preview).frame()));
                assert!(predicted.as_ref().is_none_or(|(source, _)| *source != before));
            }
            _ => {
                view.mouseUp(&event);
                assert!(parent.subviews().iter().all(|v| v.downcast_ref::<NSTextView>().is_none()));
                match &predicted {
                    Some((source, frame)) => {
                        assert_eq!(parent.string().to_string(), *source);
                        assert_eq!(image(&parent).frame(), *frame);
                    }
                    // Nothing to change: the image returns to where it was,
                    // now selected with its 11pt handle margin.
                    None => {
                        assert_eq!(parent.string().to_string(), before);
                        let selected = NSRect::new(NSPoint::new(original.origin.x - 11., original.origin.y - 11.),
                            NSSize::new(original.size.width + 22., original.size.height + 22.));
                        assert!([original, selected].contains(&image(&parent).frame()), "{:?} after {original:?}", image(&parent).frame());
                    }
                }
            }
        }
    }
    predicted.is_some()
}
fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().unwrap();
        let _app = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(800., 600.));
        let (scroll, text) = editor::make_editor(frame);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window.setContentView(Some(&scroll));
        window.makeFirstResponder(Some(&text));
        if std::env::args().any(|arg| arg == "--drag-perf") {
            return drag_perf(&text, &window);
        }
        if std::env::args().any(|arg| arg == "--drop-files") {
            return drop_batch(&text, &window);
        }
        editor::set_image_importer(import);
        let fixture = std::fs::read(std::env::var("STOLOGY_IMAGE_FIXTURE").unwrap()).unwrap();
        let jpeg = NSString::from_str("public.jpeg");
        let kind = if fixture.starts_with(&[0xff, 0xd8, 0xff]) { &*jpeg } else { NSPasteboardTypePNG };
        let board = NSPasteboard::generalPasteboard();
        // Preserve the general pasteboard across this native test, including image representations.
        let saved: Vec<_> = board
            .types()
            .into_iter()
            .flat_map(|types| types.to_vec())
            .filter_map(|t| board.dataForType(&t).map(|d| (t, d)))
            .collect();
        board.clearContents();
        board.setData_forType(Some(&NSData::with_bytes(&fixture)), kind);
        text.setString(&NSString::from_str("앞 문단\n\n뒷 문단"));
        text.setSelectedRange(NSRange::new(6, 0));
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("붙여넣기"),
            Some(objc2::sel!(paste:)),
            &NSString::from_str("v"),
        );
        let enabled: bool = msg_send![&*text,validateUserInterfaceItem:&*item];
        assert!(enabled, "image-only clipboard must enable Cmd+V");
        let _: () = msg_send![&*text,paste:std::ptr::null::<objc2::runtime::AnyObject>()];
        let click_image = || {
            let view = image(&text);
            let point = view.convertPoint_toView(view.bounds().mid(), None);
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap();
                if kind == NSEventType::LeftMouseDown { view.mouseDown(&event); } else { view.mouseUp(&event); }
            }
        };
        text.undoManager().unwrap().removeAllActions();
        let before_copy = text.string().to_string();
        click_image();
        let copy_item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str("복사"),
            Some(objc2::sel!(copy:)),
            &NSString::from_str("c"),
        );
        board.clearContents();
        let can_copy: bool = msg_send![&*text,validateUserInterfaceItem:&*copy_item];
        let _: () = msg_send![&*text,copy:std::ptr::null::<objc2::runtime::AnyObject>()];
        let copied_image = board.dataForType(kind).map(|d| d.to_vec());
        let can_paste: bool = msg_send![&*text,validateUserInterfaceItem:&*item];
        let _: () = msg_send![&*text,paste:std::ptr::null::<objc2::runtime::AnyObject>()];
        board.clearContents();
        for (t, d) in saved {
            board.setData_forType(Some(&d), &t);
        }
        assert!(can_copy && can_paste);
        assert_eq!(copied_image.as_deref(), Some(fixture.as_slice()));
        assert_eq!(text.string().to_string().matches("이미지/test.png").count(), 2);
        text.undoManager().unwrap().undo();
        editor::style_with_base(&text, None);
        let pasted = text.string().to_string();
        assert_eq!(pasted, before_copy);
        assert!(pasted.contains("이미지/test.png"));
        assert!(pasted.contains("앞 문단"));
        assert!(pasted.contains("뒷 문단"));
        // A pasted image takes a whole row at the left edge.
        assert!(pasted.contains("x=0.000;wrap=0"), "{pasted}");
        assert!(image(&text).frame().size.width > 200.);
        assert_eq!(image(&text).frame().origin.x, 25.);
        // The first press in the 32pt resize strip must not become a move
        // when selection adds 11pt to the bounds. The left edge can grow too.
        for dx in [-36.0_f64, 36.] {
            let view = image(&text);
            let size = view.bounds().size;
            let point = NSPoint::new(if dx < 0. { 27. } else { size.width - 27. }, size.height / 2.);
            let start = view.convertPoint_toView(point, None);
            let event = |kind, delta| NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind, NSPoint::new(start.x + delta, start.y), NSEventModifierFlags::empty(),
                0., window.windowNumber(), None, 0, 1, 1.).unwrap();
            view.mouseDown(&event(NSEventType::LeftMouseDown, 0.));
            view.mouseDragged(&event(NSEventType::LeftMouseDragged, dx));
            view.mouseUp(&event(NSEventType::LeftMouseUp, dx));
            assert!(text.string().to_string().contains("width=316;x=0.000;wrap=0"));
            text.undoManager().unwrap().undo();
            editor::style_with_base(&text, None);
            assert_eq!(text.string().to_string(), pasted);
        }
        let original=image(&text);
        // Dragged past the middle it moves to the right column.
        assert!(drag_body(&original, &window, 800., 0.));
        assert!(text.string().to_string().contains("x=1.000;wrap=1"));
        text.undoManager().unwrap().removeAllActions();
        let right = image(&text);
        assert!(right.frame().origin.x > 300.);
        for (key, characters) in [(51, "\u{7f}"), (117, "\u{f728}")] {
            click_image();
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., window.windowNumber(), None,
                &NSString::from_str(characters), &NSString::from_str(characters), false, key).unwrap();
            text.keyDown(&event);
            assert_eq!(text.string().to_string(), "앞 문단\n\n뒷 문단", "no hidden separator left behind");
            text.undoManager().unwrap().undo();
            editor::style_with_base(&text, None);
            assert!(text.string().to_string().contains("!["));
        }
        let right = image(&text);
        let _: () = msg_send![&*right,deleteImage:std::ptr::null::<objc2::runtime::AnyObject>()];
        assert!(!text.string().to_string().contains("!["));
        let undo = text.undoManager().unwrap();
        undo.undo();
        editor::style_with_base(&text, None);
        assert!(text.string().to_string().contains("!["));
        image(&text);
        text.setEditable(false);
        let before = text.string().to_string();
        let _: () =
            msg_send![&*image(&text),deleteImage:std::ptr::null::<objc2::runtime::AnyObject>()];
        assert_eq!(text.string().to_string(), before);
        text.setEditable(true);
        let block=text.string().to_string().replace("wrap=1","wrap=0");
        text.setString(&NSString::from_str(&block));
        editor::style_with_base(&text,None);
        assert!(text.string().to_string().contains("wrap=0"));
        assert_eq!(image(&text).frame().origin.x, 25., "a whole-row image starts at the left edge");
        // Verify actual TextKit line geometry: one block beside the image,
        // wrapping inside its column even below the image's bottom.
        let base = PathBuf::from(std::env::var("STOLOGY_IMAGE_TEST_DIR").unwrap());
        let source = format!(
            "![이미지](이미지/test.png \"stology:width=240;x=0.000;wrap=1\")\n\n{}",
            "이미지 옆에 이어지는 필기 문장입니다. ".repeat(40)
        );
        text.setString(&NSString::from_str(&source));
        editor::style_with_base(&text, Some(&base));
        let manager = text.textLayoutManager().unwrap();
        let content = manager.textContentManager().unwrap();
        let offset = source.find("이미지 옆").unwrap();
        let location = content
            .locationFromLocation_withOffset(
                &content.documentRange().location(),
                source[..offset].encode_utf16().count() as isize,
            )
            .unwrap();
        let fragment = manager.textLayoutFragmentForLocation(&location).unwrap();
        let line = fragment
            .textLineFragments()
            .objectAtIndex(0)
            .typographicBounds();
        let origin = text.textContainerOrigin();
        let img = image(&text).frame();
        println!(
            "image={img:?}, first text line={line:?}, fragment={:?}, origin={origin:?}",
            fragment.layoutFragmentFrame()
        );
        let lines = fragment.textLineFragments();
        let last = lines.objectAtIndex(lines.count() - 1).typographicBounds();
        for line in [line, last] {
            assert!(
                line.origin.x + fragment.layoutFragmentFrame().origin.x + origin.x
                    >= img.origin.x + img.size.width,
                "text overlaps the image's column"
            );
        }
        assert!(origin.y + fragment.layoutFragmentFrame().origin.y + last.origin.y > img.origin.y + img.size.height,
            "the side block is long enough to pass the image's bottom");
        // Real mouse events through the native overlay, followed by a fresh layout.
        text.undoManager().unwrap().removeAllActions();
        // A small drag picks no other side or block, so nothing is stored.
        assert!(!drag_body(&image(&text), &window, 40., 64.));
        assert_eq!(text.string().to_string(), source);
        // A vertical offset stored by an older version is ignored and dropped on the next edit.
        // A short note, so the move cannot bring in a scroll bar and narrow the page.
        let legacy = format!("{}\n\n짧은 필기", source.split_once("\n\n").unwrap().0.replace("wrap=1", "wrap=1;y=64"));
        text.setString(&NSString::from_str(&legacy));
        editor::style_with_base(&text, Some(&base));
        assert_eq!(image(&text).frame(), img);
        text.undoManager().unwrap().removeAllActions();
        assert!(drag_body(&image(&text), &window, 800., 0.));
        let moved = text.string().to_string();
        assert!(moved.contains("x=1.000;wrap=1\"") && !moved.contains(";y="), "{moved}");
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), legacy);

        let paragraphs = format!("{}\n\n첫 문단\n\n둘째 문단\n\n셋째 문단", source.split_once("\n\n").unwrap().0);
        text.setString(&NSString::from_str(&paragraphs));
        editor::style_with_base(&text, Some(&base));
        text.undoManager().unwrap().removeAllActions();
        // Dragged down, the image moves between blocks with its separator.
        let third = rect_of(&text, &window, "셋째 문단").origin.y + 4. - image(&text).frame().origin.y;
        assert!(drag_body(&image(&text), &window, 0., third));
        let relocated = text.string().to_string();
        assert!(relocated.starts_with("첫 문단\n\n둘째 문단\n\n!["), "{relocated}");
        assert!(relocated.ends_with("\n\n셋째 문단"));
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), paragraphs);
        // An image with a column of side lines, dragged away alone, leaves the
        // column behind: where it lands it has one side block, as a newly
        // placed image has. Undo puts the image and its count back.
        let column = format!("{}\n\n첫 줄\n둘째 줄\n셋째 줄\n넷째 문단\n다섯째 문단",
            source.split_once("\n\n").unwrap().0.replace("wrap=1", "wrap=1;beside=3"));
        text.setString(&NSString::from_str(&column));
        editor::style_with_base(&text, Some(&base));
        text.undoManager().unwrap().removeAllActions();
        let picture = image(&text).frame();
        let third = rect_of(&text, &window, "셋째 줄");
        assert!(third.origin.x >= picture.origin.x + picture.size.width && third.origin.y < picture.origin.y + picture.size.height, "three lines beside the image: {third:?}");
        let fifth = rect_of(&text, &window, "다섯째 문단").origin.y + 4. - picture.origin.y;
        assert!(drag_body(&image(&text), &window, 0., fifth));
        let relocated = text.string().to_string();
        assert!(relocated.starts_with("첫 줄\n둘째 줄\n셋째 줄\n넷째 문단\n![") && relocated.ends_with("wrap=1\")\n\n다섯째 문단"), "{relocated}");
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), column);
        // Code blocks and tables are single blocks: the image lands in front of one, never inside.
        for protected in ["```rust\nlet a = 1;\n```", "| 항목 | 값 |\n|---|---|\n| 가 | 나 |"] {
            let link = source.split_once("\n\n").unwrap().0;
            let before = format!("{link}\n\n첫 문단\n\n{protected}");
            text.setString(&NSString::from_str(&before));
            // Keep the caret out of the table so it stays drawn as a grid.
            text.setSelectedRange(NSRange::new(0, 0));
            editor::style_with_base(&text, Some(&base));
            let inside = match text.subviews().iter().find(|v| { let yes: bool = msg_send![&***v,isKindOfClass:class!(StologyInlineMarkdownTable)]; yes }) {
                Some(table) => table.frame().origin.y + 20.,
                None => rect_of(&text, &window, "let a").origin.y,
            };
            assert!(drag_body(&image(&text), &window, 0., inside - image(&text).frame().origin.y));
            assert_eq!(text.string().to_string(), format!("첫 문단\n\n{link}\n\n{protected}"));
        }
        let frames_of = |text: &NSTextView| {
            let mut frames: Vec<NSRect> = text
                .subviews()
                .iter()
                .filter(|v| {
                    let yes: bool = msg_send![&***v,isKindOfClass:class!(StologyInlineMarkdownImage)];
                    yes
                })
                .map(|v| v.frame())
                .collect();
            frames.sort_by(|a, b| a.origin.y.total_cmp(&b.origin.y).then(a.origin.x.total_cmp(&b.origin.x)));
            frames
        };
        // Whole-row images stack; a placed image takes the next one beside it.
        for (placement, beside) in [("wrap=0", false), ("wrap=1", true)] {
            let multiple = format!("![one](이미지/test.png \"stology:width=240;x=0;{placement}\")\n\n![two](이미지/test.png \"stology:width=240;x=0;{placement}\")\n\n필기");
            text.setString(&NSString::from_str(&multiple));
            editor::style_with_base(&text, Some(&base));
            let frames = frames_of(&text);
            assert_eq!(frames.len(), 2);
            if beside {
                assert!((frames[1].origin.y - frames[0].origin.y).abs() < 1.
                    && frames[1].origin.x >= frames[0].origin.x + frames[0].size.width + 20., "{frames:?}");
            } else {
                assert!(frames[1].origin.y >= frames[0].origin.y + frames[0].size.height && frames[1].origin.x == frames[0].origin.x,
                    "consecutive images overlap: {frames:?}");
            }
            let note = rect_of(&text, &window, "필기");
            assert!(frames.iter().all(|f| note.origin.y >= f.origin.y + f.size.height) && note.origin.x < 40.,
                "text after the images starts below them: {note:?} {frames:?}");
            editor::style_with_base(&text, Some(&base));
            assert_eq!(frames, frames_of(&text), "image layout drifts between ticks");
        }
        // Cmd+A takes the whole note: the pictures are selected with the
        // text, and are copied, deleted and written over with it.
        let select_source="앞 😀 필기\n\n![one](이미지/test.png)\n\n중간 필기\n\n![two](이미지/test.png)\n\n끝 필기";
        let select_all = |source: &str| {
            text.setString(&NSString::from_str(source));
            text.setSelectedRange(NSRange::new(0, 0));
            editor::style_with_base(&text, Some(&base));
            text.undoManager().unwrap().removeAllActions();
            let _: () = msg_send![&*text,selectAll:std::ptr::null::<objc2::runtime::AnyObject>()];
        };
        select_all(select_source);
        assert_eq!(text.selectedRanges().count(), 1, "the blocks hold the selection, the text one caret");
        assert_eq!(editor::selected_block_count(&text), 5, "Cmd+A selects the three lines and the two pictures");
        let copy_backup: Vec<_> = board
            .types()
            .into_iter()
            .flat_map(|types| types.to_vec())
            .filter_map(|t| board.dataForType(&t).map(|d| (t, d)))
            .collect();
        let _: () = msg_send![&*text,copy:std::ptr::null::<objc2::runtime::AnyObject>()];
        let copied = board
            .stringForType(NSPasteboardTypeString)
            .unwrap()
            .to_string();
        // A failed import leaves even a whole-note selection intact. The
        // same paste after recovery must still replace exactly that selection.
        board.clearContents();
        board.setData_forType(Some(&NSData::with_bytes(&fixture)), kind);
        editor::set_image_importer(|_, _| Err("저장 실패".into()));
        let paste = || {
            let _: () = msg_send![&*text, paste:std::ptr::null::<objc2::runtime::AnyObject>()];
        };
        paste();
        let after_failure = (text.string().to_string(), editor::selected_block_count(&text), editor::take_notice());
        editor::set_image_importer(import);
        paste();
        let after_success = text.string().to_string();
        text.undoManager().unwrap().undo();
        board.clearContents();
        for (t, d) in copy_backup {
            board.setData_forType(Some(&d), &t);
        }
        assert_eq!(copied, select_source, "Cmd+A Cmd+C copies the note as it is written, pictures included");
        assert_eq!(after_failure.0, select_source);
        assert_eq!(after_failure.1, 5);
        assert!(after_failure.2.is_some_and(|notice| notice.contains("저장 실패")));
        assert!(after_success.starts_with("![이미지]") && !after_success.contains("필기"));
        assert_eq!(text.string().to_string(), select_source, "one undo restores the selected blocks");
        select_all(select_source);
        let delete = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., window.windowNumber(), None,
            &NSString::from_str("\u{7f}"), &NSString::from_str("\u{7f}"), false, 51).unwrap();
        text.keyDown(&delete);
        assert_eq!(text.string().to_string(), "", "Cmd+A Backspace empties the note");
        text.undoManager().unwrap().undo();
        editor::style_with_base(&text, Some(&base));
        assert_eq!(text.string().to_string(), select_source, "one undo brings the text and the pictures back");
        select_all(select_source);
        let _: () = msg_send![&*text,insertText:&*NSString::from_str("새 필기"),replacementRange:NSRange::new(usize::MAX,0)];
        assert_eq!(text.string().to_string(), "새 필기", "typing over Cmd+A replaces the note");
        select_all(select_source);
        let _: () = msg_send![&*text,setMarkedText:&*NSString::from_str("ㅎ"),selectedRange:NSRange::new(1,0),replacementRange:NSRange::new(usize::MAX,0)];
        let _: () = msg_send![&*text,insertText:&*NSString::from_str("한글"),replacementRange:NSRange::new(usize::MAX,0)];
        assert_eq!(text.string().to_string(), "한글", "a composition over Cmd+A replaces the note");
        select_all("![only](이미지/test.png)");
        assert_eq!(editor::selected_block_count(&text), 1, "a note that is one picture is selected by Cmd+A");
        text.keyDown(&delete);
        assert_eq!(text.string().to_string(), "");
        let diagram_dir = base.join(".diagram");
        std::fs::create_dir_all(&diagram_dir).unwrap();
        std::fs::write(diagram_dir.join("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.svg"),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"80\"><rect width=\"120\" height=\"80\" fill=\"red\"/></svg>").unwrap();
        let diagram = "![도형](<.diagram/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.svg>)\n\n본문";
        for (key, characters) in [(51, "\u{7f}"), (117, "\u{f728}")] {
            text.setString(&NSString::from_str(diagram));
            editor::style_with_base(&text, Some(&base));
            text.undoManager().unwrap().removeAllActions();
            let view = image(&text);
            let point = view.convertPoint_toView(view.bounds().mid(), None);
            for kind in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap();
                if kind == NSEventType::LeftMouseDown { view.mouseDown(&event); } else { view.mouseUp(&event); }
            }
            let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., window.windowNumber(), None,
                &NSString::from_str(characters), &NSString::from_str(characters), false, key).unwrap();
            text.keyDown(&event);
            assert_eq!(text.string().to_string(), "본문");
            text.undoManager().unwrap().undo();
            assert_eq!(text.string().to_string(), diagram);
        }
        assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
        println!("PASS: paste / failed paste over blocks / edge resize / column geometry / placement / block moves / legacy offset / delete / undo / read-only");
    }
}
