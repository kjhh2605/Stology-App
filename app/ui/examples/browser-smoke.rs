//! Run on macOS: cargo run --locked --example browser-smoke
//!
//! Shows a real window and drives the browser pane through its own controls,
//! with local files and a loopback HTTP page (search never waits on the network).
//!
//! Proves: the pane's toggle and, right of it, the side swap sit left of a `+`
//! placed like the app's, and the swap is enabled only while the pane is open;
//! toggling keeps the note's text and selection; the note and the browser share
//! the document area, the divider drag resizes them and stops at the minimums;
//! the title bar's and the pane's swap buttons exchange the sides; the pane's
//! close button closes it; the address bar loads addresses and turns
//! other input into a search; back, forward and reload work; a page shows no
//! scroll bars, gives them no room and still scrolls; tabs are added,
//! switched and closed; both panes narrow, without overlap or clipping, as the
//! sidebars slide in; a second process restores the saved tabs, side and ratio.
//! An empty tab shows the start page, whose search field and shortcuts open
//! pages; ⌘+, ⌘=, ⌘− and ⌘0 sent through the window zoom the active page while
//! the keyboard is in the pane and are left alone while it is in the note; the
//! zoom button shows a zoom that is not 100%; each tab keeps its own zoom and a
//! second process restores it; a tab shows its close button while it is active
//! or under the pointer, and a click on the tab beside its name selects it;
//! the tabs sit in a band across the top of the card and the active tab
//! stands on its lower edge. Note links reveal the pane and reuse or add tabs.
//!
//! Does not prove: the app's own window (its real title bar, sidebars and
//! document state), public websites, Korean IME input in the address bar, keys
//! typed on a keyboard (the key events here are made by hand), the zoom
//! button's menu (a menu blocks the run loop), or how any of it looks.
//!
//! With `STOLOGY_BROWSER_SHOTS=<folder>` it also captures its own window, and
//! only that window, into PNG files there, for a look at the tab row, the
//! address row and the start page.
#![allow(deprecated, dead_code)]
#[path = "../src/font.rs"]
mod font;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/editor.rs"]
mod editor;
use editor::menu_icons;
#[path = "../src/scrollbar.rs"]
mod scrollbar;
#[path = "../src/pdf_annotations.rs"]
mod pdf_annotations;
#[path = "../src/pdf_save.rs"]
mod pdf_save;
#[path = "../src/pdf_session.rs"]
mod pdf_session;
#[path = "../src/sidebar_layout.rs"]
mod sidebar_layout;
#[path = "../src/browser_layout.rs"]
mod browser_layout;
#[path = "../src/browser_pdf.rs"]
mod browser_pdf;
#[path = "../src/browser.rs"]
mod browser;

use browser_layout::{Saved, Side, MIN_BROWSER_WIDTH, MIN_NOTE_WIDTH};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

const KEY: &str = "StologyBrowserSmoke";

struct Stage {
    root: Retained<NSView>,
    left: Retained<NSView>,
    note: Retained<NSView>,
    right: Retained<NSView>,
    openness: Cell<[f64; 2]>,
    requested: Cell<[f64; 2]>,
    settled: Cell<usize>,
}
thread_local! { static STAGE: RefCell<Option<Stage>> = const { RefCell::new(None) }; }

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn max_x(frame: NSRect) -> f64 {
    frame.origin.x + frame.size.width
}
fn max_y(frame: NSRect) -> f64 {
    frame.origin.y + frame.size.height
}

/// The same framing the app's window does around `browser_layout::plan`.
fn relayout(settled: bool) {
    STAGE.with(|stage| unsafe {
        let stage = stage.borrow();
        let s = stage.as_ref().unwrap();
        if settled {
            s.settled.set(s.settled.get() + 1);
        }
        let size = s.root.bounds().size;
        let height = size.height - 28.;
        let [left, right] = s.requested.get();
        let plan = browser_layout::plan(size.width, s.openness.get(), left, right, 0., browser::placement());
        s.left.setFrame(rect(plan.sidebars.left_x, 14., plan.sidebars.left_width, height));
        s.right.setFrame(rect(plan.sidebars.right_x, 14., plan.sidebars.right_width, height));
        s.note.setFrame(rect(plan.note_x, 14., plan.note_width, height));
        if let Some((split, insets)) = &plan.browser {
            browser::set_frames(split, *insets, 14., height);
        }
    });
}

unsafe fn find_all(view: &NSView, id: &str, found: &mut Vec<Retained<NSView>>) {
    for child in view.subviews().iter() {
        if child.identifier().is_some_and(|own| own.to_string() == id) {
            found.push(child.clone());
        }
        find_all(&child, id, found);
    }
}
unsafe fn find(view: &NSView, id: &str) -> Retained<NSView> {
    let mut found = Vec::new();
    find_all(view, id, &mut found);
    assert_eq!(found.len(), 1, "exactly one {id}");
    found.remove(0)
}
unsafe fn click(view: &NSView) {
    let button: &NSButton = view.downcast_ref().expect("a button");
    button.performClick(None);
}
unsafe fn pump(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}
unsafe fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    loop {
        pump(0.05);
        browser::tick();
        if done() {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}; state {:?}", browser::snapshot());
    }
}
fn state() -> Saved {
    browser::snapshot().expect("installed browser")
}
fn active_tab() -> browser_layout::SavedTab {
    let state = state();
    state.tabs[state.active].clone()
}
unsafe fn go(address: &NSView, input: &str) {
    let field: &NSTextField = address.downcast_ref().expect("address field");
    field.setStringValue(&NSString::from_str(input));
    let target = field.target().expect("address target");
    let sender: &AnyObject = field;
    assert!(NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
        .sendAction_to_from(field.action().expect("address action"), Some(&target), Some(sender)));
}
unsafe fn address_text(address: &NSView) -> String {
    address.downcast_ref::<NSTextField>().unwrap().stringValue().to_string()
}
unsafe fn mouse(view: &NSView, kind: NSEventType, x: f64) {
    let window = view.window().unwrap();
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        kind, NSPoint::new(x, 300.), NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 1, 1.,
    ).expect("mouse event");
    match kind {
        NSEventType::LeftMouseDown => { let _: () = msg_send![view, mouseDown: &*event]; }
        NSEventType::LeftMouseDragged => { let _: () = msg_send![view, mouseDragged: &*event]; }
        _ => { let _: () = msg_send![view, mouseUp: &*event]; }
    }
}
unsafe fn drag_divider(root: &NSView, to: f64) {
    let divider = find(root, "browser-divider");
    let from = divider.frame().origin.x + 6.;
    mouse(&divider, NSEventType::LeftMouseDown, from);
    mouse(&divider, NSEventType::LeftMouseDragged, (from + to) / 2.);
    mouse(&divider, NSEventType::LeftMouseDragged, to);
    mouse(&divider, NSEventType::LeftMouseUp, to);
}
/// The panes fill the document area between the sidebars, in order, at or above
/// their minimum widths, and the browser's controls stay inside its panel.
unsafe fn assert_panes(root: &NSView, context: &str) -> (f64, f64) {
    let (note, left, right, openness) = STAGE.with(|stage| {
        let stage = stage.borrow();
        let s = stage.as_ref().unwrap();
        (s.note.frame(), s.left.frame(), s.right.frame(), s.openness.get())
    });
    let panel = find(root, "browser-panel");
    let divider = find(root, "browser-divider").frame();
    assert!(!panel.isHidden(), "{context}: panel shown");
    let pane = panel.frame();
    assert!(note.size.width >= MIN_NOTE_WIDTH - 0.001, "{context}: note {note:?}");
    assert!(pane.size.width >= MIN_BROWSER_WIDTH - 0.001, "{context}: browser {pane:?}");
    let (first, second) = if state().side == Side::Right { (note, pane) } else { (pane, note) };
    assert!((max_x(first) - divider.origin.x).abs() < 0.001, "{context}: {first:?} {divider:?}");
    assert!((max_x(divider) - second.origin.x).abs() < 0.001, "{context}: {divider:?} {second:?}");
    assert!(first.origin.x >= 14. - 0.001 && max_x(second) <= root.bounds().size.width - 14. + 0.001, "{context}");
    if openness[0] == 1. {
        assert!((max_x(left) + 12. - first.origin.x).abs() < 0.001, "{context}: left sidebar {left:?} {first:?}");
    }
    if openness[1] == 1. {
        assert!((max_x(second) + 12. - right.origin.x).abs() < 0.001, "{context}: right sidebar {second:?} {right:?}");
    }
    // Each row's controls run left to right inside the panel without touching:
    // the tab row ends with new tab then close, the address row with the swap.
    for row in [&["browser-new-tab", "browser-close"][..],
        &["browser-back", "browser-forward", "browser-reload", "browser-address", "browser-swap"]] {
        let mut edge = 0.;
        for id in row {
            let frame = find(&panel, id).frame();
            assert!(frame.size.width >= 28. - 0.001 || *id == "browser-address", "{context}: {id} {frame:?}");
            assert!(frame.origin.x >= edge - 0.001 && max_x(frame) <= pane.size.width + 0.001, "{context}: {id} {frame:?}");
            edge = max_x(frame);
        }
    }
    assert!(find(&panel, "browser-new-tab").frame().origin.x >= 72. + 12., "{context}: room for a tab");
    assert!(find(&panel, "browser-address").frame().size.width >= 40., "{context}: address bar stays usable");
    let page = find(&panel, "browser-page").frame();
    assert!(page.origin.x >= 0. && max_x(page) <= pane.size.width + 0.001 && page.size.height > 100., "{context}: {page:?}");
    (note.size.width, pane.size.width)
}

/// Captures this window, and nothing else on screen, into a PNG when a folder was asked for.
unsafe fn shot(root: &NSView, name: &str) {
    let Some(folder) = std::env::var_os("STOLOGY_BROWSER_SHOTS") else { return };
    pump(0.6);
    let window = root.window().expect("window").windowNumber();
    let path = std::path::Path::new(&folder).join(format!("{name}.png"));
    let done = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-o", "-l", &window.to_string()]).arg(&path).status().expect("screencapture");
    assert!(done.success() && path.exists(), "capture {path:?}");
}
/// A command key as the window hands it to its views.
unsafe fn command_key(window: &NSWindow, key: &str, shift: bool) -> bool {
    let mut flags = NSEventModifierFlags::Command;
    if shift {
        flags |= NSEventModifierFlags::Shift;
    }
    let key = NSString::from_str(key);
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
        NSEventType::KeyDown, NSPoint::new(0., 0.), flags, 0., window.windowNumber(), None, &key, &key, false, 0,
    ).expect("key event");
    window.performKeyEquivalent(&event)
}
/// The zoom of the page on screen, as WebKit has it.
unsafe fn page_zoom(root: &NSView) -> f64 {
    let web = find(root, "browser-page").subviews().firstObject().expect("active page");
    msg_send![&web, pageZoom]
}
unsafe fn zoom_title(root: &NSView) -> String {
    find(root, "browser-zoom").downcast_ref::<NSButton>().unwrap().title().to_string()
}
unsafe fn tab_closes(root: &NSView) -> Vec<Retained<NSView>> {
    let mut closes = Vec::new();
    find_all(root, "browser-tab-close", &mut closes);
    closes
}

unsafe fn defaults() -> Retained<AnyObject> {
    msg_send![class!(NSUserDefaults), standardUserDefaults]
}

unsafe fn make_window(mtm: MainThreadMarker, title: &str) -> (Retained<NSWindow>, Retained<NSView>) {
    let window = NSWindow::initWithContentRect_styleMask_backing_defer(
        NSWindow::alloc(mtm),
        rect(80., 80., 1280., 820.),
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable,
        NSBackingStoreType::Buffered,
        false,
    );
    window.setReleasedWhenClosed(false);
    window.setTitle(&NSString::from_str(title));
    window.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
    let root = NSView::initWithFrame(NSView::alloc(mtm), rect(0., 0., 1280., 820.));
    theme::canvas(&root);
    window.setContentView(Some(&root));
    (window, root)
}

/// The relaunch half: a fresh process must come back with what the first one saved.
unsafe fn restore(expected: &str) {
    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let (window, root) = make_window(mtm, "브라우저 분할 · 복원 검증");
    browser::install(&root, KEY, true);
    window.orderFrontRegardless();
    let expected = Saved::from_json(expected);
    assert_eq!(state(), expected, "restored state");
    let (side, ratio) = browser::placement().expect("restored open");
    let plan = browser_layout::plan(1280., [1., 1.], 196., 340., 0., Some((side, ratio)));
    let (split, insets) = plan.browser.unwrap();
    browser::set_frames(&split, insets, 14., 792.);
    let panel = find(&root, "browser-panel");
    assert!(!panel.isHidden());
    assert_eq!(panel.frame().origin.x, split.browser_x);
    assert_eq!(address_text(&find(&root, "browser-address")), expected.tabs[expected.active].url);
    assert_eq!(find_all_count(&root, "browser-tab"), expected.tabs.len());
    // Only the active tab loads; it must come back as a live page, not a label.
    assert_eq!(find(&root, "browser-page").subviews().len(), 1);
    wait_loaded(&root);
    assert_eq!(state(), expected, "loading the restored page keeps the saved state");
    // The restored page comes back at its tab's zoom, and the pane says so.
    let zoom = expected.tabs[expected.active].zoom;
    assert!((zoom - 1.1).abs() < 0.0001 && (page_zoom(&root) - zoom).abs() < 0.0001, "{zoom} {}", page_zoom(&root));
    assert_eq!(zoom_title(&root), "110%");
    assert!(find(&root, "browser-start").isHidden());
}
unsafe fn find_all_count(root: &NSView, id: &str) -> usize {
    let mut found = Vec::new();
    find_all(root, id, &mut found);
    found.len()
}
unsafe fn wait_loaded(root: &NSView) {
    let page = find(root, "browser-page");
    let web = page.subviews().firstObject().expect("active page");
    wait("restored page finishes loading", || {
        let loading: bool = msg_send![&web, isLoading];
        let progress: f64 = msg_send![&web, estimatedProgress];
        !loading && progress >= 1.
    });
}

/// Click in a rendered note while the pane is closed, then with a page open.
unsafe fn note_links(window: &NSWindow, root: &NSView, text: &NSTextView) {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let mut request = [0; 2048];
            if let Ok(n) = stream.read(&mut request) {
                let path = std::str::from_utf8(&request[..n]).unwrap().split_whitespace().nth(1).unwrap_or("");
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>{path}</title>");
            }
        }
    });
    let source = format!("자료 [첫째]({base}/one) [둘째]({base}/two)");
    text.setString(&NSString::from_str(&source));
    window.makeFirstResponder(Some(text));
    editor::style(text);
    let follow = |label: &str, path: &str| {
        let index = source[..source.find(label).unwrap()].encode_utf16().count();
        let glyph: NSRect = msg_send![text, firstRectForCharacterRange:NSRange::new(index, 1), actualRange:std::ptr::null_mut::<NSRange>()];
        let point = window.convertPointFromScreen(NSPoint::new(glyph.origin.x + 2., glyph.origin.y + glyph.size.height / 2.));
        let event = |kind| NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, point, NSEventModifierFlags::empty(), NSProcessInfo::processInfo().systemUptime(), window.windowNumber(), None, 0, 1, 1.,
        ).unwrap();
        let down = event(NSEventType::LeftMouseDown);
        window.postEvent_atStart(&event(NSEventType::LeftMouseUp), true);
        text.mouseDown(&down);
        assert_panes(root, "note link");
        wait("note link in WebKit", || active_tab().title == path);
        assert_eq!(address_text(&find(root, "browser-address")), format!("{base}{path}"));
        assert_eq!(text.string().to_string(), source);
    };
    assert!(!state().open);
    follow("첫째", "/one");
    assert_eq!(state().tabs.len(), 1);
    follow("둘째", "/two");
    assert_eq!((state().tabs.len(), state().active), (2, 1));
    click(&find(root, "browser-close"));
    follow("첫째", "/one");
    assert_eq!((state().tabs.len(), state().active), (2, 0));
    assert_eq!(editor::EXCEPTIONS.load(std::sync::atomic::Ordering::Relaxed), 0);
    println!("PASS: note links open in WebKit, preserving pages and reusing the matching tab.");
}

unsafe fn inline_translation(root: &NSView, dir: &std::path::Path) {
    browser::set_translate_hook(|req| {
        assert!(req.text.contains("Mitochondria"), "unexpected text: {}", req.text);
        Ok(browser::TranslateResponse {
            translation: "미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.\n또한 세포 대사를 조절합니다.".into(),
            lines: vec![
                browser::TranslateLine {
                    source: "Mitochondria generate ATP through cellular respiration.".into(),
                    translation: "미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.".into(),
                },
                browser::TranslateLine {
                    source: "They also regulate cellular metabolism.".into(),
                    translation: "또한 세포 대사를 조절합니다.".into(),
                },
            ],
            provider: "codex".into(),
            model: "gpt-6-luna".into(),
        })
    });
    let file = dir.join("english.html");
    std::fs::write(
        &file,
        "<!doctype html><meta charset=\"utf-8\"><title>English Article</title>\
         <body style=\"font:16px sans-serif;padding:24px;height:1400px\">\
         <p id=\"p1\">Mitochondria generate <a id=\"lnk\" href=\"#\">ATP</a> through cellular respiration. They also regulate cellular metabolism. Unselected third sentence stays here.</p>\
         <p id=\"p2\">Second paragraph follows here.</p>\
         <p id=\"ko\">한글 본문은 번역 버튼이 뜨지 않아야 합니다.</p>\
         <dialog id=\"dlg\"><p id=\"dp1\">Mitochondria inside a modal dialog.</p></dialog>\
         <iframe id=\"fr\" srcdoc=\"<!doctype html><meta charset='utf-8'><body style='font:15px sans-serif;margin:8px'><p id='fp1'>Mitochondria generate ATP inside an iframe.</p><p id='fp2'>After.</p></body>\" style=\"width:100%;height:220px;border:0\"></iframe></body>",
    ).unwrap();
    let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str().unwrap()))
        .absoluteString().unwrap().to_string();
    go(&find(root, "browser-address"), &url);
    wait("english page loaded", || active_tab().title == "English Article");
    let web = find(root, "browser-page").subviews().firstObject().expect("active web");
    let pill = find(root, "browser-translate-pill");
    assert!(pill.isHidden(), "pill starts hidden");

    // 1. Selecting Korean-only text keeps the native translate pill hidden.
    let korean_script = "\
        (function(){\
          var p=document.getElementById('ko');\
          var r=document.createRange();r.selectNodeContents(p);\
          var s=window.getSelection();s.removeAllRanges();s.addRange(r);\
          setTimeout(function(){document.title='ko:done';},220);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(korean_script), completionHandler: std::ptr::null::<AnyObject>()];
    wait("korean selection checked", || active_tab().title == "ko:done");
    assert!(pill.isHidden(), "Korean selection must not show translate pill");

    // 2. Selecting first 2 of 3 sentences (spanning an <a> link) inserts translations directly inside #p1.
    let english_script = "\
        (function(){\
          var p=document.getElementById('p1');\
          var last=p.lastChild;\
          var end=last.nodeValue.indexOf('Unselected');\
          var r=document.createRange();r.setStart(p.firstChild,0);r.setEnd(last,end);\
          var s=window.getSelection();s.removeAllRanges();s.addRange(r);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(english_script), completionHandler: std::ptr::null::<AnyObject>()];
    wait("native translate pill shown", || !pill.isHidden());

    // Verify right-click menu strips Apple defaults and exposes only Stology actions.
    let fake_menu = NSMenu::new(MainThreadMarker::new().unwrap());
    let apple_item = NSMenuItem::initWithTitle_action_keyEquivalent(
        NSMenuItem::alloc(MainThreadMarker::new().unwrap()),
        &NSString::from_str("Apple Writing Tools"),
        None,
        &NSString::from_str(""),
    );
    fake_menu.addItem(&apple_item);
    let dummy_event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown, NSPoint::new(20., 20.), NSEventModifierFlags::empty(), 0.,
        root.window().unwrap().windowNumber(), None, 0, 1, 1.,
    ).unwrap();
    let _: () = msg_send![&web, willOpenMenu: &*fake_menu, withEvent: &*dummy_event];
    assert!(!fake_menu.allowsContextMenuPlugIns(), "context menu plugins disabled");
    let titles: Vec<String> = fake_menu.itemArray().iter().map(|i| i.title().to_string()).collect();
    assert!(!titles.iter().any(|t| t.contains("Apple")), "Apple default items removed: {titles:?}");
    assert!(titles[0].ends_with("선택 영역 번역"), "unexpected first item: {titles:?}");
    assert!(titles[1].ends_with("복사"), "unexpected second item: {titles:?}");

    // Click the native translate pill: it turns into a loading indicator in place,
    // then hides once the two <stology-line-tr> nodes live INSIDE #p1.
    click(&pill);
    assert!(!pill.isHidden(), "pill stays visible in loading state at the button position");
    assert_eq!(
        NSAccessibility::accessibilityLabel(&*pill).unwrap().to_string(),
        "번역 중, 클릭하여 취소"
    );
    let watch_main = "\
        (function(){\
          var p=document.getElementById('p1');\
          var timer=setInterval(function(){\
            var trs=p.querySelectorAll('stology-line-tr');\
            if(trs.length===2){\
              var t0=trs[0].shadowRoot&&trs[0].shadowRoot.querySelector('.text');\
              var t1=trs[1].shadowRoot&&trs[1].shadowRoot.querySelector('.text');\
              if(t0&&t1&&t0.textContent&&t1.textContent){\
                clearInterval(timer);\
                var seq=Array.from(p.childNodes).map(function(n){\
                  if(n.nodeType===3)return 'T:'+n.nodeValue.trim();\
                  if(n.tagName==='STOLOGY-LINE-TR')return 'TR:'+n.shadowRoot.querySelector('.text').textContent;\
                  return n.tagName+':'+n.textContent;\
                }).filter(function(x){return x!=='T:';}).join('|');\
                document.title='ok|'+seq;\
              }\
            }\
          },40);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(watch_main), completionHandler: std::ptr::null::<AnyObject>()];
    wait("inline translation rendered", || active_tab().title.starts_with("ok|") && pill.isHidden());
    assert_eq!(
        active_tab().title,
        "ok|T:Mitochondria generate|A:ATP|T:through cellular respiration.|TR:미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.|T:They also regulate cellular metabolism.|TR:또한 세포 대사를 조절합니다.|T:Unselected third sentence stays here."
    );

    // 3. Selecting English text inside a top-layer modal <dialog> still shows the native pill and translates inline.
    let dialog_script = "\
        (function(){\
          var dlg=document.getElementById('dlg');\
          dlg.showModal();\
          var p=document.getElementById('dp1');\
          var r=document.createRange();r.selectNodeContents(p);\
          var s=window.getSelection();s.removeAllRanges();s.addRange(r);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(dialog_script), completionHandler: std::ptr::null::<AnyObject>()];
    wait("native pill shown over modal dialog", || !pill.isHidden());
    click(&pill);
    let watch_dialog = "\
        (function(){\
          var p=document.getElementById('dp1');\
          var timer=setInterval(function(){\
            var tr=p.querySelector('stology-line-tr');\
            if(!tr)return;\
            var txt=tr.shadowRoot&&tr.shadowRoot.querySelector('.text');\
            if(txt&&txt.textContent){\
              clearInterval(timer);\
              document.getElementById('dlg').close();\
              document.title='dlg-ok|'+txt.textContent;\
            }\
          },40);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(watch_dialog), completionHandler: std::ptr::null::<AnyObject>()];
    wait("dialog inline translation rendered", || active_tab().title.starts_with("dlg-ok|"));
    assert_eq!(active_tab().title, "dlg-ok|미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.");

    // 4. Selecting English text inside an iframe shows the native pill and translates inline inside the iframe.
    let iframe_script = "\
        (function(){\
          var doc=document.getElementById('fr').contentDocument;\
          var p=doc.getElementById('fp1');\
          var r=doc.createRange();r.selectNodeContents(p);\
          var s=doc.getSelection();s.removeAllRanges();s.addRange(r);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(iframe_script), completionHandler: std::ptr::null::<AnyObject>()];
    wait("native pill shown for iframe", || !pill.isHidden());
    click(&pill);
    let watch_iframe = "\
        (function(){\
          var doc=document.getElementById('fr').contentDocument;\
          var p=doc.getElementById('fp1');\
          var timer=setInterval(function(){\
            var tr=p.querySelector('stology-line-tr');\
            if(!tr)return;\
            var txt=tr.shadowRoot&&tr.shadowRoot.querySelector('.text');\
            if(txt&&txt.textContent){\
              clearInterval(timer);\
              document.title='ifr-ok|'+txt.textContent;\
            }\
          },40);\
        })();";
    let _: () = msg_send![&web, evaluateJavaScript: &*NSString::from_str(watch_iframe), completionHandler: std::ptr::null::<AnyObject>()];
    wait("iframe inline translation rendered", || active_tab().title.starts_with("ifr-ok|"));
    assert_eq!(active_tab().title, "ifr-ok|미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.");
}

fn make_english_pdf_bytes(lines: &[&str]) -> Vec<u8> {
    let mut stream = String::from("BT\n/F1 14 Tf\n72 700 Td\n20 TL\n");
    for (i, line) in lines.iter().enumerate() {
        let escaped = line.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
        if i == 0 {
            stream.push_str(&format!("({escaped}) Tj\n"));
        } else {
            stream.push_str(&format!("T* ({escaped}) Tj\n"));
        }
    }
    stream.push_str("ET\n");
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_owned(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
        format!("5 0 obj\n<< /Length {} >>\nstream\n{}endstream\nendobj\n", stream.len(), stream),
    ];
    let mut pdf = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::with_capacity(objs.len());
    for obj in &objs {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }
    let xref_pos = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n", objs.len() + 1).as_bytes(),
    );
    pdf
}

unsafe fn pdf_translation(root: &NSView) {
    use std::io::{Read, Write};
    let pdf_bytes = make_english_pdf_bytes(&[
        "Mitochondria generate ATP through cellular respiration.",
        "They also regulate cellular metabolism.",
    ]);
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let pdf_url = format!("http://{}/itknows.pdf", server.local_addr().unwrap());
    let served = pdf_bytes.clone();
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            let mut req = [0; 2048];
            if stream.read(&mut req).is_ok() {
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    served.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&served);
            }
        }
    });

    // Navigate from the current HTML tab to the HTTP PDF URL.
    go(&find(root, "browser-address"), &pdf_url);
    let page = find(root, "browser-page");
    let mode_btn = find(root, "browser-pdf-mode");
    wait("PDF reader mode mounted with 원본 PDF toggle", || {
        !mode_btn.isHidden() && active_tab().url == pdf_url
    });
    assert_eq!(active_tab().title, "itknows.pdf");
    assert_eq!(
        mode_btn.downcast_ref::<NSButton>().unwrap().title().to_string(),
        "원본 PDF"
    );
    let reader_web = page.subviews().firstObject().expect("PDF reader webview");
    assert!(!reader_web.isKindOfClass(class!(PDFView)), "starts in HTML reader mode");

    // Wait for reader HTML DOM to finish loading, then select English paragraph and translate inline.
    wait("PDF reader DOM ready", || {
        let loading: bool = msg_send![&reader_web, isLoading];
        !loading
    });
    let select_pdf_para = "\
        (function(){\
          var ps=Array.from(document.querySelectorAll('main p:not(.doc-hint)'));\
          var p=ps.find(function(el){return el.textContent.indexOf('Mitochondria')!==-1;});\
          if(!p)return;\
          var r=document.createRange();r.selectNodeContents(p);\
          var s=window.getSelection();s.removeAllRanges();s.addRange(r);\
        })();";
    let _: () = msg_send![&reader_web, evaluateJavaScript: &*NSString::from_str(select_pdf_para), completionHandler: std::ptr::null::<AnyObject>()];

    let pill = find(root, "browser-translate-pill");
    wait("native translate pill shown for PDF reader selection", || !pill.isHidden());

    // Click translate pill -> loading state -> inline <stology-line-tr> inserted right inside <p>.
    click(&pill);
    assert!(!pill.isHidden(), "PDF translate pill enters loading state");
    assert_eq!(
        NSAccessibility::accessibilityLabel(&*pill).unwrap().to_string(),
        "번역 중, 클릭하여 취소"
    );
    let watch_pdf_inline = "\
        (function(){\
          var timer=setInterval(function(){\
            var trs=document.querySelectorAll('stology-line-tr');\
            if(trs.length===2){\
              var t0=trs[0].shadowRoot&&trs[0].shadowRoot.querySelector('.text');\
              var t1=trs[1].shadowRoot&&trs[1].shadowRoot.querySelector('.text');\
              if(t0&&t1&&t0.textContent&&t1.textContent){\
                clearInterval(timer);\
                document.title='pdf-inline|'+t0.textContent+'|'+t1.textContent;\
              }\
            }\
          },40);\
        })();";
    let _: () = msg_send![&reader_web, evaluateJavaScript: &*NSString::from_str(watch_pdf_inline), completionHandler: std::ptr::null::<AnyObject>()];
    wait("PDF inline translation rendered inside DOM", || {
        let t: Option<Retained<NSString>> = msg_send![&reader_web, title];
        t.is_some_and(|s| s.to_string().starts_with("pdf-inline|")) && pill.isHidden()
    });
    let inline_title: Retained<NSString> = msg_send![&reader_web, title];
    assert_eq!(
        inline_title.to_string(),
        "pdf-inline|미토콘드리아는 세포 호흡을 통해 ATP를 생성합니다.|또한 세포 대사를 조절합니다."
    );

    // Toggle to 원본 PDF view -> PDFView mounts cleanly, toggle label flips to "읽기 모드".
    click(&mode_btn);
    wait("switched to original PDFView", || {
        page.subviews()
            .firstObject()
            .is_some_and(|v| v.isKindOfClass(class!(PDFView)))
    });
    assert_eq!(
        mode_btn.downcast_ref::<NSButton>().unwrap().title().to_string(),
        "읽기"
    );
    let pdf_view = page.subviews().firstObject().expect("PDFView");
    let dummy_event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::RightMouseDown, NSPoint::new(40., 40.), NSEventModifierFlags::empty(), 0.,
        root.window().unwrap().windowNumber(), None, 0, 1, 1.,
    ).unwrap();
    let menu: Option<Retained<NSMenu>> = msg_send![&pdf_view, menuForEvent: &*dummy_event];
    let menu = menu.expect("PDF context menu");
    assert!(!menu.allowsContextMenuPlugIns(), "PDF context menu plugins disabled");

    // Toggle back to 읽기 모드 -> original reader_web returns immediately.
    click(&mode_btn);
    wait("switched back to PDF reader mode", || {
        page.subviews()
            .firstObject()
            .is_some_and(|v| !v.isKindOfClass(class!(PDFView)))
    });
    assert_eq!(
        mode_btn.downcast_ref::<NSButton>().unwrap().title().to_string(),
        "원본 PDF"
    );

    // Back button returns from PDF to the previous HTML page and hides PDF mode toggle.
    click(&find(root, "browser-back"));
    wait("back from PDF hides mode toggle", || mode_btn.isHidden());
    println!("PASS: HTTP PDF opens in inline reader mode, translates line-by-line inside DOM, toggles 원본 PDF <-> 읽기 모드, strips Apple menu defaults, and supports Back.");
}

fn main() {
    unsafe {
        let args: Vec<String> = std::env::args().collect();
        if args.get(1).map(String::as_str) == Some("--restore") {
            restore(&args[2]);
            return;
        }
        let mtm = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let _: () = msg_send![&defaults(), removeObjectForKey: &*NSString::from_str(KEY)];

        let pages = tempfile::Builder::new().prefix("stology-browser-").tempdir().unwrap();
        let folder = pages.path().canonicalize().unwrap();
        let page = |name: &str, title: &str| {
            std::fs::write(folder.join(name), format!("<!doctype html><meta charset=\"utf-8\"><title>{title}</title><p>{title}</p>")).unwrap();
            format!("file://{}", folder.join(name).display())
        };
        let one = page("one.html", "첫 페이지");
        let two = page("two.html", "둘째 페이지");
        // A page that overflows both ways and reports, in its title, the room its
        // scroll bars take, the bar style in effect, and how far it scrolled.
        std::fs::write(folder.join("bars.html"), "<!doctype html><meta charset=\"utf-8\"><title>측정 전</title>\
<div id=\"box\" style=\"width:120px;height:120px;overflow:scroll\"><div style=\"width:400px;height:400px\"></div></div>\
<div style=\"width:4000px;height:4000px\"></div>\
<script>addEventListener('load',()=>{const box=document.getElementById('box');const root=document.documentElement;\
scrollTo(0,300);box.scrollTop=50;\
document.title=['bars',box.offsetWidth-box.clientWidth,box.offsetHeight-box.clientHeight,\
innerWidth-root.clientWidth,innerHeight-root.clientHeight,getComputedStyle(box,'::-webkit-scrollbar').display,\
scrollY,box.scrollTop].join(' ');});</script>").unwrap();
        let bars = format!("file://{}", folder.join("bars.html").display());

        let (window, root) = make_window(mtm, "브라우저 분할 · 실제 창 검증");
        let side_panel = |frame| {
            let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
            theme::glass_panel(&view);
            view
        };
        let left = side_panel(rect(14., 14., 196., 792.));
        let right = side_panel(rect(926., 14., 340., 792.));
        let note = NSView::initWithFrame(NSView::alloc(mtm), rect(222., 14., 692., 792.));
        theme::document(&note);
        let (scroll, text) = editor::make_editor(note.bounds());
        editor::set_web_link_opener(&text, browser::open_web_link);
        text.setString(&NSString::from_str("세포 호흡 노트\n해당 과정 → 시트르산 회로"));
        text.setSelectedRange(NSRange::new(3, 2));
        note.addSubview(&scroll);
        for view in [&left, &note, &right] {
            root.addSubview(view);
        }
        browser::install(&root, KEY, true);
        STAGE.with(|stage| *stage.borrow_mut() = Some(Stage {
            root: root.clone(), left, note: note.clone(), right,
            openness: Cell::new([1., 1.]), requested: Cell::new([196., 340.]), settled: Cell::new(0),
        }));
        browser::set_layout_hook(relayout);
        let settled = || STAGE.with(|stage| stage.borrow().as_ref().unwrap().settled.get());
        let set_sidebars = |openness: [f64; 2], requested: [f64; 2]| {
            STAGE.with(|stage| {
                let stage = stage.borrow();
                stage.as_ref().unwrap().openness.set(openness);
                stage.as_ref().unwrap().requested.set(requested);
            });
            relayout(false);
        };
        relayout(false);
        window.orderFrontRegardless();

        // 3 · the toggle and the swap sit left of `+`; closed, the swap is disabled.
        let titlebar = window.standardWindowButton(NSWindowButton::CloseButton).unwrap().superview().unwrap();
        let close = window.standardWindowButton(NSWindowButton::CloseButton).unwrap().frame();
        let plus = NSButton::initWithFrame(NSButton::alloc(mtm),
            rect(titlebar.bounds().size.width - 106., close.origin.y - 3., 28., 22.));
        plus.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin | NSAutoresizingMaskOptions::ViewMinXMargin);
        titlebar.addSubview(&plus);
        let toggle = browser::add_titlebar_buttons(&titlebar, &plus).expect("installed browser");
        assert_eq!(toggle.frame(), rect(plus.frame().origin.x - 32., plus.frame().origin.y, 28., 22.));
        assert!(max_x(toggle.frame()) <= plus.frame().origin.x);
        assert!(find_all_count(&titlebar, "browser-titlebar-swap") == 0, "the title bar has no side swap");
        assert_eq!(toggle.autoresizingMask(), plus.autoresizingMask());
        assert!(toggle.image().is_some());
        assert_eq!(NSAccessibility::accessibilityLabel(&*toggle).unwrap().to_string(), "브라우저 열기 또는 닫기");
        assert!(browser::placement().is_none());
        assert!(find(&root, "browser-panel").isHidden() && find(&root, "browser-divider").isHidden());
        let closed_note = note.frame();
        assert_eq!(closed_note, rect(222., 14., 692., 792.));

        // 1 · opening splits the document area between the note and the browser.
        toggle.performClick(None);
        assert_eq!(browser::placement(), Some((Side::Right, 0.5)));
        assert_eq!(settled(), 1);
        let (note_width, pane_width) = assert_panes(&root, "opened");
        assert_eq!((note_width, pane_width), (340., 340.));

        // 8 · an empty tab shows the start page over the whole page area, with
        // a search field and the shortcuts inside it, and nothing to zoom.
        let start = find(&root, "browser-start");
        assert!(!start.isHidden());
        assert_eq!(start.frame(), find(&root, "browser-page").frame());
        let search = find(&start, "browser-start-search");
        let field = search.frame();
        assert!(field.origin.x >= 20. && max_x(field) <= start.frame().size.width - 20. && field.size.width >= 120., "{field:?}");
        let mut shortcuts = Vec::new();
        find_all(&start, "browser-shortcut", &mut shortcuts);
        assert_eq!(shortcuts.len(), 4);
        let mut edge = 0.;
        for shortcut in &shortcuts {
            let tile = shortcut.superview().unwrap();
            assert!(!tile.isHidden() && tile.frame().origin.x >= edge && max_x(tile.frame()) <= start.frame().size.width, "{:?}", tile.frame());
            assert!(max_x(tile.frame()) - tile.frame().origin.x >= 44. && tile.frame().origin.y + tile.frame().size.height < field.origin.y);
            edge = max_x(tile.frame());
        }
        assert!(find(&root, "browser-zoom").isHidden(), "an empty tab has no page to zoom");
        // The new tab button follows the last tab instead of sitting at the far end.
        let panel = find(&root, "browser-panel");
        let tab = find(&root, "browser-tab").superview().unwrap();
        let tab_end = max_x(panel.convertRect_fromView(tab.bounds(), Some(&tab)));
        let plus_x = find(&root, "browser-new-tab").frame().origin.x;
        assert!(plus_x >= tab_end && plus_x - tab_end <= 8., "{tab_end} {plus_x}");
        // 11 · the tabs sit in a band cut from the top of the card, edge to
        // edge, and the active tab stands on the band's lower edge, where the
        // address row begins.
        let band = find(&root, "browser-tab-band").frame();
        assert_eq!((band.origin.x, band.size.width, max_y(band)), (0., panel.frame().size.width, panel.frame().size.height));
        let tab_frame = panel.convertRect_fromView(tab.bounds(), Some(&tab));
        assert!(tab_frame.origin.y == band.origin.y && max_y(tab_frame) < max_y(band), "{tab_frame:?} {band:?}");
        assert!(max_y(find(&root, "browser-address").frame()) < band.origin.y);
        let gap = find(&root, "browser-address").frame().origin.y - max_y(find(&root, "browser-page").frame());
        assert!(gap > 0. && gap <= 16., "the page starts right under the address row: {gap}");
        shot(&root, "1-start");
        assert_eq!((text.string().to_string(), NSTextInputClient::selectedRange(&*text)),
            ("세포 호흡 노트\n해당 과정 → 시트르산 회로".to_owned(), NSRange::new(3, 2)));

        // 1 · the divider drag resizes both panes and stops at each minimum.
        drag_divider(&root, 222. + 420. + 6.);
        let (note_width, pane_width) = assert_panes(&root, "dragged");
        assert!((note_width - 420.).abs() < 0.001 && (pane_width - 260.).abs() < 0.001, "{note_width} {pane_width}");
        drag_divider(&root, 1260.);
        assert!((assert_panes(&root, "browser minimum").1 - MIN_BROWSER_WIDTH).abs() < 0.001);
        drag_divider(&root, 0.);
        assert!((assert_panes(&root, "note minimum").0 - MIN_NOTE_WIDTH).abs() < 0.001);
        drag_divider(&root, 222. + 380. + 6.);
        let ratio = state().ratio;
        assert!((ratio - 300. / 680.).abs() < 0.0001, "{ratio}");

        // 2 · the pane's swap exchanges the sides and keep the widths.
        let widths = assert_panes(&root, "before swap");
        click(&find(&root, "browser-swap"));
        assert_eq!(state().side, Side::Left);
        assert!(find(&root, "browser-panel").frame().origin.x < note.frame().origin.x);
        assert_eq!(assert_panes(&root, "browser left"), widths);
        click(&find(&root, "browser-swap"));
        assert!(find(&root, "browser-panel").frame().origin.x > note.frame().origin.x);
        assert_eq!(assert_panes(&root, "browser right again"), widths);
        click(&find(&root, "browser-swap"));
        assert_eq!(state().side, Side::Left);

        // 4 · the address bar loads a page; back, forward and reload follow.
        let address = find(&root, "browser-address");
        let (back, forward) = (find(&root, "browser-back"), find(&root, "browser-forward"));
        assert_eq!(find_all_count(&root, "browser-tab"), 1);
        // Pages show no scroll bars, take no room for them, and still scroll.
        go(&address, &bars);
        wait("scroll bar report", || active_tab().title.starts_with("bars "));
        assert_eq!(active_tab().title, "bars 0 0 0 0 none 300 50");
        go(&address, &one);
        wait("first page", || active_tab().title == "첫 페이지");
        assert_eq!(active_tab().url, one);
        assert_eq!(find(&root, "browser-page").subviews().len(), 1);
        go(&address, &format!("  {two} "));
        wait("second page", || active_tab().title == "둘째 페이지");
        assert_eq!((active_tab().url, address_text(&address)), (two.clone(), two.clone()));
        wait("back enabled", || back.downcast_ref::<NSButton>().unwrap().isEnabled());
        click(&back);
        wait("back to the first page", || active_tab().url == one && active_tab().title == "첫 페이지");
        assert_eq!(address_text(&address), one);
        wait("forward enabled", || forward.downcast_ref::<NSButton>().unwrap().isEnabled());
        click(&forward);
        wait("forward to the second page", || active_tab().url == two && active_tab().title == "둘째 페이지");
        page("two.html", "둘째 페이지 다시");
        click(&find(&root, "browser-reload"));
        wait("reloaded page", || active_tab().title == "둘째 페이지 다시");
        assert_eq!(active_tab().url, two);
        assert!(find(&root, "browser-start").isHidden(), "a page takes the start page's place");

        // 9 · zoom. The page has the keyboard after a visit, so the keys are the pane's.
        let zoom = find(&root, "browser-zoom");
        assert!(!zoom.isHidden() && zoom_title(&root).is_empty());
        assert_eq!((active_tab().zoom, page_zoom(&root)), (1., 1.));
        for (key, shift, expected, title) in [("=", false, 1.1, "110%"), ("+", true, 1.25, "125%"),
            ("-", false, 1.1, "110%"), ("-", false, 1., ""), ("-", false, 0.9, "90%"), ("0", false, 1., "")] {
            assert!(command_key(&window, key, shift), "⌘{key} is the pane's while the keyboard is in it");
            assert!((active_tab().zoom - expected).abs() < 0.0001 && (page_zoom(&root) - expected).abs() < 0.0001,
                "⌘{key}: {} {}", active_tab().zoom, page_zoom(&root));
            assert_eq!(zoom_title(&root), title);
            assert_panes(&root, &format!("zoom {title}"));
            if title == "125%" {
                shot(&root, "3-zoom");
            }
        }
        // The smallest and the largest levels stay.
        for _ in 0..20 {
            assert!(command_key(&window, "=", false));
        }
        assert_eq!((active_tab().zoom, zoom_title(&root)), (3., "300%".to_owned()));
        for _ in 0..20 {
            assert!(command_key(&window, "-", false));
        }
        assert_eq!((active_tab().zoom, zoom_title(&root)), (0.5, "50%".to_owned()));
        assert!(command_key(&window, "0", false));
        // Another command key changes nothing here (the page itself may take it).
        command_key(&window, "9", false);
        assert_eq!((active_tab().zoom, page_zoom(&root)), (1., 1.));
        // With the keyboard in the note the keys are left alone.
        assert!(window.makeFirstResponder(Some(&text)));
        for key in ["=", "-", "0"] {
            assert!(!command_key(&window, key, false), "⌘{key} stays the note's");
        }
        assert_eq!((active_tab().zoom, page_zoom(&root)), (1., 1.));
        // The address bar is in the pane: zooming works while typing an address.
        assert!(window.makeFirstResponder(Some(&address)));
        shot(&root, "4-address");
        assert!(command_key(&window, "=", false));
        assert_eq!(active_tab().zoom, 1.1);
        assert!(command_key(&window, "0", false));
        // The zoom button's commands do the same; this tab stays at 110%.
        let commands = zoom.downcast_ref::<NSButton>().unwrap().target().expect("zoom target");
        let _: () = msg_send![&commands, zoomIn: std::ptr::null::<AnyObject>()];
        let _: () = msg_send![&commands, zoomIn: std::ptr::null::<AnyObject>()];
        let _: () = msg_send![&commands, zoomOut: std::ptr::null::<AnyObject>()];
        assert_eq!((active_tab().zoom, page_zoom(&root), zoom_title(&root)), (1.1, 1.1, "110%".to_owned()));
        let _: () = msg_send![&commands, zoomReset: std::ptr::null::<AnyObject>()];
        assert_eq!((active_tab().zoom, zoom_title(&root)), (1., String::new()));
        let _: () = msg_send![&commands, zoomIn: std::ptr::null::<AnyObject>()];
        assert_eq!((active_tab().zoom, page_zoom(&root)), (1.1, 1.1));

        // 5 · tabs: add, switch, close.
        click(&find(&root, "browser-new-tab"));
        assert_eq!((state().tabs.len(), state().active), (2, 1));
        assert_eq!(address_text(&address), "");
        assert!(address.downcast_ref::<NSTextField>().unwrap().currentEditor().is_some(), "a new tab starts in the address bar");
        assert!(find(&root, "browser-page").subviews().is_empty(), "a blank tab shows no other tab's page");
        // 8 · the new tab is a start page again; its own search field opens a page.
        assert!(!start.isHidden() && find(&root, "browser-zoom").isHidden());
        assert!(command_key(&window, "=", false), "the pane takes the key with nothing to zoom");
        assert_eq!(active_tab().zoom, 1.);
        go(&search, &one);
        wait("first page in the second tab", || active_tab().title == "첫 페이지");
        assert!(start.isHidden());
        assert_eq!(address_text(&address), one);
        // 9 · each tab has its own zoom.
        assert_eq!((active_tab().zoom, page_zoom(&root), zoom_title(&root)), (1., 1., String::new()));
        let second_page = find(&root, "browser-page").subviews().firstObject().unwrap();
        let mut tabs = Vec::new();
        find_all(&root, "browser-tab", &mut tabs);
        assert_eq!(tabs.len(), 2);
        // 10 · the active tab shows its close button; another does under the pointer.
        let closes = tab_closes(&root);
        assert_eq!((closes[0].alphaValue(), closes[1].alphaValue()), (0., 1.));
        let first_cell = tabs[0].superview().unwrap();
        let pointer = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::MouseMoved, NSPoint::new(0., 0.), NSEventModifierFlags::empty(), 0., window.windowNumber(), None, 0, 0, 0.,
        ).expect("pointer event");
        let _: () = msg_send![&first_cell, mouseEntered: &*pointer];
        assert_eq!((closes[0].alphaValue(), closes[1].alphaValue()), (1., 1.));
        shot(&root, "2-tabs");
        let _: () = msg_send![&first_cell, mouseExited: &*pointer];
        assert_eq!(closes[0].alphaValue(), 0.);
        // A click on the tab itself, beside its name, selects it.
        let _: () = msg_send![&first_cell, mouseDown: &*pointer];
        assert_eq!(state().active, 0);
        click(&tabs[1]);
        assert_eq!(state().active, 1);
        click(&tabs[0]);
        assert_eq!(state().active, 0);
        assert_eq!((active_tab().zoom, page_zoom(&root), zoom_title(&root)), (1.1, 1.1, "110%".to_owned()));
        assert_eq!(address_text(&address), two);
        let first_page = find(&root, "browser-page").subviews().firstObject().unwrap();
        assert_eq!(find(&root, "browser-page").subviews().len(), 1);
        assert!(Retained::as_ptr(&first_page) != Retained::as_ptr(&second_page), "each tab has its own page");
        assert_eq!(tabs[0].downcast_ref::<NSButton>().unwrap().title().to_string(), "둘째 페이지 다시");
        assert_eq!(tabs[1].downcast_ref::<NSButton>().unwrap().title().to_string(), "첫 페이지");

        // 4 · anything that is not an address becomes a search, in a third tab.
        click(&find(&root, "browser-new-tab"));
        go(&address, "세포 호흡");
        assert_eq!(active_tab().url, "https://www.google.com/search?q=%EC%84%B8%ED%8F%AC+%ED%98%B8%ED%9D%A1");
        let closes = tab_closes(&root);
        assert_eq!(closes.len(), 3);
        click(&closes[2]);
        assert_eq!((state().tabs.len(), state().active), (2, 1));
        // 8 · a shortcut on the start page opens its site in that tab.
        click(&find(&root, "browser-new-tab"));
        assert!(!start.isHidden());
        click(&shortcuts[2]);
        assert_eq!(active_tab().url, "https://ko.wikipedia.org/");
        assert!(start.isHidden());
        click(&tab_closes(&root)[2]);
        assert_eq!((state().tabs.len(), state().active), (2, 1));
        click(&tabs[0]);

        // 6 · both panes narrow together as the sidebars slide in, down to the minimums.
        for (width, requested) in [(1280., [196., 340.]), (1100., [196., 340.]), (1100., [420., 600.])] {
            window.setContentSize(NSSize::new(width, 820.));
            for side in [Side::Left, Side::Right] {
                if state().side != side {
                    click(&find(&root, "browser-swap"));
                }
                let mut previous = (f64::MAX, f64::MAX);
                for step in 0..=12 {
                    let open = step as f64 / 12.;
                    set_sidebars([open, open], requested);
                    let now = assert_panes(&root, &format!("{width} {requested:?} {side:?} sidebars {open:.2}"));
                    assert!(now.0 <= previous.0 + 0.001 && now.1 <= previous.1 + 0.001, "{previous:?} -> {now:?}");
                    previous = now;
                }
                set_sidebars([0., 0.], requested);
                let wide = assert_panes(&root, "sidebars hidden");
                assert!(wide.0 > previous.0 && wide.1 > previous.1, "hiding the sidebars gives the room back");
                // Each sidebar on its own narrows them too.
                for openness in [[1., 0.], [0., 1.]] {
                    set_sidebars(openness, requested);
                    let now = assert_panes(&root, &format!("{width} {side:?} {openness:?}"));
                    assert!(now.0 < wide.0 && now.1 < wide.1 && now.0 >= previous.0 - 0.001 && now.1 >= previous.1 - 0.001);
                }
            }
        }
        window.setContentSize(NSSize::new(1280., 820.));
        set_sidebars([1., 1.], [196., 340.]);
        assert_eq!(state().side, Side::Right);
        click(&find(&root, "browser-swap"));

        // 7 · a second process restores the tabs, the side and the ratio.
        let saved = state();
        assert_eq!((saved.open, saved.side, saved.tabs.len(), saved.active), (true, Side::Left, 2, 0));
        assert_eq!((saved.tabs[0].zoom, saved.tabs[1].zoom), (1.1, 1.));
        assert_eq!(saved.ratio, ratio);
        let stored: Option<Retained<NSString>> = msg_send![&defaults(), stringForKey: &*NSString::from_str(KEY)];
        assert_eq!(Saved::from_json(&stored.expect("saved state").to_string()), saved);
        let _: bool = msg_send![&defaults(), synchronize];
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--restore").arg(saved.to_json()).status().unwrap();
        assert!(child.success(), "restore in a second process: {child}");

        // 3 · the pane's close button keeps the note as it was and hands the whole area back.
        let before = settled();
        click(&find(&root, "browser-close"));
        assert!(browser::placement().is_none());
        assert_eq!(settled(), before + 1);
        assert!(find(&root, "browser-panel").isHidden() && find(&root, "browser-divider").isHidden());
        assert_eq!(note.frame(), closed_note);
        assert_eq!((text.string().to_string(), NSTextInputClient::selectedRange(&*text)),
            ("세포 호흡 노트\n해당 과정 → 시트르산 회로".to_owned(), NSRange::new(3, 2)));
        toggle.performClick(None);
        assert_eq!(browser::placement(), Some((Side::Left, ratio)));
        assert_eq!(state().tabs, saved.tabs);

        // 5 · closing the last tab leaves one blank tab to type into.
        for _ in 0..2 {
            let mut closes = Vec::new();
            find_all(&root, "browser-tab-close", &mut closes);
            click(&closes[0]);
        }
        assert_eq!(state().tabs, vec![browser_layout::SavedTab::default()]);
        assert_eq!(find_all_count(&root, "browser-tab"), 1);
        assert!(!start.isHidden() && find(&root, "browser-zoom").isHidden(), "the last tab closed leaves a start page");
        assert!(find(&root, "browser-page").subviews().is_empty());
        note_links(&window, &root, &text);
        inline_translation(&root, &folder);
        pdf_translation(&root);
        assert_eq!(browser::placement(), Some((Side::Left, ratio)));

        let name = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let _: () = msg_send![&defaults(), removePersistentDomainForName: &*NSString::from_str(&name)];
        println!("PASS: toggle left of + with no title-bar swap; split, divider drag and minimums; side swap from the pane; pane close button; address, search, back/forward/reload; tabs add/switch/close; panes narrow with the sidebars at 1280pt and 1100pt; state restored in a second process; note text and selection kept; tab band across the top of the card; start page with search and shortcuts on an empty tab; ⌘+/⌘=/⌘−/⌘0 zoom in the pane only, per tab, restored; tab close buttons on the active and hovered tab.");
    }
}
