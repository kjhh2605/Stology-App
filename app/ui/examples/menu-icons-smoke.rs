//! Opens the note editor's context menus on screen and captures each one while
//! it is open, to look at the icons beside their items.
//! Proves: the editor's own menus carry images and AppKit draws them.
//! Does not prove: the sidebar, graph or browser menus of the installed app.
//! cargo run --manifest-path app/ui/Cargo.toml --example menu-icons-smoke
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
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

thread_local! {
    static OPEN: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
    static NAME: RefCell<String> = const { RefCell::new(String::new()) };
    static REGION: Cell<(f64, f64, f64, f64)> = const { Cell::new((0., 0., 0., 0.)) };
    static TICKS: Cell<u32> = const { Cell::new(0) };
}

/// Capture the screen once the open menu has drawn, then close it.
unsafe fn tick() {
    let Some(menu) = OPEN.with_borrow(|m| m.clone()) else { return };
    TICKS.set(TICKS.get() + 1);
    if TICKS.get() < 3 { return; }
    let (x, y, w, h) = REGION.get();
    let path = NAME.with_borrow(|n| format!("/tmp/menuqa-{n}.png"));
    let _ = std::process::Command::new("screencapture")
        .args(["-x", "-R", &format!("{x},{y},{w},{h}"), &path]).status();
    let items: Vec<String> = menu.itemArray().iter()
        .filter(|i| !i.isSeparatorItem())
        .map(|i| format!("{}{}", if i.attributedTitle().is_some_and(|t| t.string().to_string().starts_with("\u{fffc}")) { "[icon] " } else { "[NONE] " }, i.title()))
        .collect();
    println!("{path}\n  {}", items.join("\n  "));
    OPEN.with_borrow_mut(|m| *m = None);
    TICKS.set(0);
    menu.cancelTracking();
}

unsafe fn right_click(window: &NSWindow, point: NSPoint) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown, point, NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.).unwrap()
}

unsafe fn spin(seconds: f64) {
    let date = NSDate::dateWithTimeIntervalSinceNow(seconds);
    NSRunLoop::currentRunLoop().runUntilDate(&date);
}

unsafe fn show(text: &NSTextView, source: &str) {
    text.setString(&NSString::from_str(source));
    text.setSelectedRange(NSRange::new(0, 0));
    editor::style(text);
    spin(0.3);
}

fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        let frame = NSRect::new(NSPoint::new(300., 300.), NSSize::new(700., 500.));
        let (scroll, text) = editor::make_editor(NSRect::new(NSPoint::ZERO, frame.size));
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false);
        window.setReleasedWhenClosed(false);
        window.setContentView(Some(&scroll));
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        window.makeFirstResponder(Some(&text));
        let screen_h = NSScreen::mainScreen(mtm).unwrap().frame().size.height;
        let f = window.frame();
        REGION.set((f.origin.x - 50., screen_h - (f.origin.y + f.size.height) - 50., f.size.width + 400., f.size.height + 400.));

        let center = NSNotificationCenter::defaultCenter();
        let observer = block2::RcBlock::new(|note: std::ptr::NonNull<NSNotification>| {
            let note = note.as_ref();
            if let Some(menu) = note.object().and_then(|o| o.downcast::<NSMenu>().ok()) {
                OPEN.with_borrow_mut(|m| *m = Some(menu));
            }
        });
        let _token = center.addObserverForName_object_queue_usingBlock(
            Some(NSMenuDidBeginTrackingNotification), None, None, &observer);
        let timer = NSTimer::timerWithTimeInterval_repeats_block(0.25, true, &block2::RcBlock::new(|_t: std::ptr::NonNull<NSTimer>| tick()));
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);

        let note = "# 메뉴 확인\n\n첫 문단입니다.\n\n| 열 | 값 |\n|---|---|\n| 가 | 1 |\n| 나 | 2 |\n\n마지막 문단.\n";
        show(&text, note);
        spin(0.5);

        // 1. Text without a block selection: the insert menu.
        NAME.with_borrow_mut(|n| *n = "insert".into());
        let event = right_click(&window, NSPoint::new(200., 300.));
        let menu: Option<Retained<NSMenu>> = msg_send![&*text, menuForEvent: &*event];
        let menu = menu.expect("insert menu");
        NSMenu::popUpContextMenu_withEvent_forView(&menu, &event, &text);
        spin(0.2);

        // 2. Selected blocks: the block menu.
        let source = text.string().to_string();
        let at = source.find("첫 문단").unwrap();
        text.setSelectedRange(NSRange::new(source[..at].encode_utf16().count() + 1, 0));
        let esc = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., window.windowNumber(), None,
            &NSString::from_str("\u{1b}"), &NSString::from_str("\u{1b}"), false, 53).unwrap();
        text.keyDown(&esc);
        spin(0.2);
        println!("selected blocks: {}", editor::selected_block_count(&text));
        NAME.with_borrow_mut(|n| *n = "blocks".into());
        let menu: Option<Retained<NSMenu>> = msg_send![&*text, menuForEvent: &*event];
        let menu = menu.expect("block menu");
        NSMenu::popUpContextMenu_withEvent_forView(&menu, &event, &text);
        spin(0.2);

        // 3. A table cell: the table menu, which the cell opens itself.
        show(&text, note);
        let cell = text.subviews().into_iter()
            .filter(|v| v.isKindOfClass(class!(StologyInlineMarkdownTable)))
            .flat_map(|t| t.subviews().into_iter())
            .find(|c| c.isKindOfClass(class!(StologyMarkdownTableCell)))
            .expect("table cell");
        let mid = cell.convertPoint_toView(NSPoint::new(cell.frame().size.width / 2., cell.frame().size.height / 2.), None);
        NAME.with_borrow_mut(|n| *n = "table".into());
        let _: () = msg_send![&*cell, rightMouseDown: &*right_click(&window, mid)];
        spin(0.2);
        let _ = &timer as &AnyObject;
        window.close();
    }
}
