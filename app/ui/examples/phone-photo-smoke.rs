//! A photo that arrives from the phone, in a real text view: it goes on the
//! line under the one being written and the caret stays in its sentence,
//! photos keep their order, each is one undo step, a syllable being composed
//! holds it back, a HEIC photo is kept as JPEG, and the menu offers the
//! session. It does not prove the QR popover, the phone page, or that a
//! phone on Wi-Fi reaches the Mac.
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
use objc2::{msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSPoint, NSRange, NSRect, NSSize, NSString};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

thread_local! {
    static COUNT: Cell<usize> = const { Cell::new(0) };
    static KEPT: RefCell<Vec<(String, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}
fn import(bytes: &[u8], extension: &str) -> Result<(String, PathBuf), String> {
    let n = COUNT.with(|count| count.replace(count.get() + 1));
    KEPT.with(|kept| kept.borrow_mut().push((extension.to_owned(), bytes[..3].to_vec())));
    let base = std::env::temp_dir().join("stology-phone-photo-smoke");
    std::fs::create_dir_all(base.join(".images")).unwrap();
    let name = format!(".images/photo{n}.{extension}");
    std::fs::write(base.join(&name), bytes).unwrap();
    Ok((name, base))
}
fn toggled() {}
/// One turn of the run loop: the app takes each photo in a turn of its own,
/// and the undo manager closes a step with the turn.
unsafe fn turn() {
    let soon: objc2::rc::Retained<objc2::runtime::AnyObject> = msg_send![objc2::class!(NSDate), dateWithTimeIntervalSinceNow: 0.02f64];
    let run_loop: objc2::rc::Retained<objc2::runtime::AnyObject> = msg_send![objc2::class!(NSRunLoop), currentRunLoop];
    let _: () = msg_send![&*run_loop, runUntilDate: &*soon];
}
unsafe fn menu_titles(text: &NSTextView, window: &NSWindow) -> Vec<String> {
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown, NSPoint::new(40., 40.), NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap();
    let menu: Option<objc2::rc::Retained<NSMenu>> = msg_send![text, menuForEvent: &*event];
    menu.map(|menu| menu.itemArray().iter().map(|item| item.title().to_string()).collect()).unwrap_or_default()
}
fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().unwrap();
        let _app = NSApplication::sharedApplication(mtm);
        let frame = NSRect::new(NSPoint::new(0., 0.), NSSize::new(800., 600.));
        let (scroll, text) = editor::make_editor(frame);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false);
        window.setReleasedWhenClosed(false);
        window.setContentView(Some(&scroll));
        window.makeFirstResponder(Some(&text));
        editor::set_image_importer(import);
        let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../qa/fixtures");
        let png = std::fs::read(fixtures.join("diagram.png")).unwrap();
        let jpeg = std::fs::read(fixtures.join("diagram.jpg")).unwrap();
        let heic = std::fs::read(fixtures.join("diagram.heic")).unwrap();
        let link = |n: usize, extension: &str| format!("![이미지](<.images/photo{n}.{extension}> \"stology:width=280;x=0.000;wrap=0\")");

        // Under the line being written; the caret does not move.
        let original = "앞 문단\n쓰는 중\n뒷 문단";
        text.setString(&NSString::from_str(original));
        text.undoManager().unwrap().removeAllActions();
        let caret = NSRange::new("앞 문단\n쓰는".encode_utf16().count(), 0);
        text.setSelectedRange(caret);
        turn();
        assert_eq!(editor::insert_phone_picture(&text, &png), Some(Ok(())));
        turn();
        let one = format!("앞 문단\n쓰는 중\n\n{}\n\n뒷 문단", link(0, "png"));
        assert_eq!(text.string().to_string(), one);
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection, caret, "the caret stays in the sentence");

        // The next photo goes under the first, and typing goes on where it was.
        assert_eq!(editor::insert_phone_picture(&text, &jpeg), Some(Ok(())));
        let two = format!("앞 문단\n쓰는 중\n\n{}\n\n{}\n\n뒷 문단", link(0, "png"), link(1, "jpg"));
        assert_eq!(text.string().to_string(), two);
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection, caret);
        turn();
        let _: () = msg_send![&*text, insertText: &*NSString::from_str("!"), replacementRange: caret];
        assert!(text.string().to_string().starts_with("앞 문단\n쓰는! 중\n\n!["));
        turn();
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), two);

        // Each photo is one undo step.
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), one);
        text.undoManager().unwrap().undo();
        assert_eq!(text.string().to_string(), original);

        // An empty line is the photo's line, and the caret goes under it.
        text.setString(&NSString::from_str("앞 문단\n"));
        text.setSelectedRange(NSRange::new(text.string().length(), 0));
        assert_eq!(editor::insert_phone_picture(&text, &png), Some(Ok(())));
        assert_eq!(editor::insert_phone_picture(&text, &png), Some(Ok(())));
        assert_eq!(text.string().to_string(), format!("앞 문단\n\n{}\n\n{}\n\n", link(2, "png"), link(3, "png")));
        let selection: NSRange = msg_send![&*text, selectedRange];
        assert_eq!(selection, NSRange::new(text.string().length(), 0));

        // A syllable being composed holds the photo back and is not broken.
        text.setString(&NSString::from_str("쓰는 "));
        let end = NSRange::new(text.string().length(), 0);
        text.setSelectedRange(end);
        let _: () = msg_send![&*text, setMarkedText: &*NSString::from_str("주"), selectedRange: NSRange::new(1, 0), replacementRange: end];
        let marked: bool = msg_send![&*text, hasMarkedText];
        assert!(marked);
        assert_eq!(editor::insert_phone_picture(&text, &png), None);
        assert_eq!(text.string().to_string(), "쓰는 주");
        let _: () = msg_send![&*text, insertText: &*NSString::from_str("중"), replacementRange: NSRange::new(usize::MAX, 0)];
        assert_eq!(editor::insert_phone_picture(&text, &png), Some(Ok(())));
        assert_eq!(text.string().to_string(), format!("쓰는 중\n\n{}\n\n", link(4, "png")));

        // A phone's HEIC is kept as JPEG; what is no picture is refused.
        text.setString(&NSString::from_str("쓰는 중"));
        text.setSelectedRange(NSRange::new(0, 0));
        assert_eq!(editor::insert_phone_picture(&text, &heic), Some(Ok(())));
        assert_eq!(KEPT.with(|kept| kept.borrow().last().cloned()), Some(("jpg".to_owned(), vec![0xff, 0xd8, 0xff])));
        let before = text.string().to_string();
        assert!(matches!(editor::insert_phone_picture(&text, b"not a picture"), Some(Err(_))));
        assert_eq!(text.string().to_string(), before);

        // A note that cannot be edited takes none.
        text.setEditable(false);
        assert!(matches!(editor::insert_phone_picture(&text, &png), Some(Err(_))));
        assert_eq!(text.string().to_string(), before);
        text.setEditable(true);

        // The menu offers the session only when the app has an action for it.
        text.setSelectedRange(NSRange::new(0, 0));
        assert!(!menu_titles(&text, &window).iter().any(|title| title.contains("휴대폰")));
        editor::set_phone_photo_action(Some(toggled));
        assert!(menu_titles(&text, &window).iter().any(|title| title.ends_with("휴대폰으로 사진 촬영")));
        editor::set_phone_photo_active(true);
        assert!(menu_titles(&text, &window).iter().any(|title| title.ends_with("휴대폰 촬영 끝내기")));
        println!("PASS: under the written line / caret kept / order / undo / empty line / composition waits / HEIC as JPEG / refused input / read-only / menu");
    }
}
