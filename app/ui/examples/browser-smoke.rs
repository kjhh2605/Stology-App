//! Run on macOS: cargo run --locked --example browser-smoke
//!
//! Shows a real window and drives the browser pane through its own controls,
//! with local `file://` pages only (the search check never waits on the network).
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
//!
//! Does not prove: the app's own window (its real title bar, sidebars and
//! editor), pages from the network, or Korean IME input in the address bar.
#![allow(deprecated, dead_code)]
#[path = "../src/font.rs"]
mod font;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/sidebar_layout.rs"]
mod sidebar_layout;
#[path = "../src/browser_layout.rs"]
mod browser_layout;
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
        let text = NSTextView::initWithFrame(NSTextView::alloc(mtm), rect(24., 58., 300., 600.));
        text.setString(&NSString::from_str("세포 호흡 노트\n해당 과정 → 시트르산 회로"));
        text.setSelectedRange(NSRange::new(3, 2));
        note.addSubview(&text);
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
        let [toggle, title_swap] = browser::add_titlebar_buttons(&titlebar, &plus).expect("installed browser");
        assert_eq!(toggle.frame(), rect(plus.frame().origin.x - 64., plus.frame().origin.y, 28., 22.));
        assert_eq!(title_swap.frame(), rect(plus.frame().origin.x - 32., plus.frame().origin.y, 28., 22.));
        assert!(max_x(toggle.frame()) <= title_swap.frame().origin.x && max_x(title_swap.frame()) <= plus.frame().origin.x);
        assert_eq!(title_swap.autoresizingMask(), plus.autoresizingMask());
        assert!(title_swap.image().is_some() && !title_swap.isEnabled());
        title_swap.performClick(None);
        assert!(browser::placement().is_none(), "the swap does nothing while the pane is closed");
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
        assert!(title_swap.isEnabled());
        assert_eq!(settled(), 1);
        let (note_width, pane_width) = assert_panes(&root, "opened");
        assert_eq!((note_width, pane_width), (340., 340.));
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

        // 2 · the title bar's swap and the pane's own exchange the sides and keep the widths.
        let widths = assert_panes(&root, "before swap");
        title_swap.performClick(None);
        assert_eq!(state().side, Side::Left);
        assert!(find(&root, "browser-panel").frame().origin.x < note.frame().origin.x);
        assert_eq!(assert_panes(&root, "browser left"), widths);
        click(&find(&root, "browser-swap"));
        assert!(find(&root, "browser-panel").frame().origin.x > note.frame().origin.x);
        assert_eq!(assert_panes(&root, "browser right again"), widths);
        title_swap.performClick(None);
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

        // 5 · tabs: add, switch, close.
        click(&find(&root, "browser-new-tab"));
        assert_eq!((state().tabs.len(), state().active), (2, 1));
        assert_eq!(address_text(&address), "");
        assert!(address.downcast_ref::<NSTextField>().unwrap().currentEditor().is_some(), "a new tab starts in the address bar");
        assert!(find(&root, "browser-page").subviews().is_empty(), "a blank tab shows no other tab's page");
        go(&address, &one);
        wait("first page in the second tab", || active_tab().title == "첫 페이지");
        let second_page = find(&root, "browser-page").subviews().firstObject().unwrap();
        let mut tabs = Vec::new();
        find_all(&root, "browser-tab", &mut tabs);
        assert_eq!(tabs.len(), 2);
        click(&tabs[0]);
        assert_eq!(state().active, 0);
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
        let mut closes = Vec::new();
        find_all(&root, "browser-tab-close", &mut closes);
        assert_eq!(closes.len(), 3);
        click(&closes[2]);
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
        assert!(!title_swap.isEnabled());
        assert_eq!(settled(), before + 1);
        assert!(find(&root, "browser-panel").isHidden() && find(&root, "browser-divider").isHidden());
        assert_eq!(note.frame(), closed_note);
        assert_eq!((text.string().to_string(), NSTextInputClient::selectedRange(&*text)),
            ("세포 호흡 노트\n해당 과정 → 시트르산 회로".to_owned(), NSRange::new(3, 2)));
        toggle.performClick(None);
        assert_eq!(browser::placement(), Some((Side::Left, ratio)));
        assert!(title_swap.isEnabled());
        assert_eq!(state().tabs, saved.tabs);

        // 5 · closing the last tab leaves one blank tab to type into.
        for _ in 0..2 {
            let mut closes = Vec::new();
            find_all(&root, "browser-tab-close", &mut closes);
            click(&closes[0]);
        }
        assert_eq!(state().tabs, vec![browser_layout::SavedTab::default()]);
        assert_eq!(find_all_count(&root, "browser-tab"), 1);
        assert!(find(&root, "browser-page").subviews().is_empty());

        let name = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let _: () = msg_send![&defaults(), removePersistentDomainForName: &*NSString::from_str(&name)];
        println!("PASS: toggle and swap left of +, swap enabled only while open; split, divider drag and minimums; side swap from the title bar and the pane; pane close button; address, search, back/forward/reload; tabs add/switch/close; panes narrow with the sidebars at 1280pt and 1100pt; state restored in a second process; note text and selection kept.");
    }
}
