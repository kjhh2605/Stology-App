//! The in-app browser pane beside the note: tabs, an address bar and WKWebView
//! pages. One pane per process, owned by the main thread. The window's owner
//! frames it with `set_frames` and is told through the layout hook when the
//! pane itself changes the split.
use crate::browser_layout::{self as layout, Saved, SavedTab, Side, Split};
use crate::{font, theme};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{class, define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::{Cell, RefCell};

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

const ROW: f64 = 28.;
const PAD: f64 = 12.;
/// Height of the tab and address rows above the page.
const CHROME: f64 = 80.;
const TAB_MIN: f64 = 72.;
const TAB_MAX: f64 = 168.;
/// Sites that sniff the user agent expect Safari's suffix after WebKit's own.
const USER_AGENT_SUFFIX: &str = "Version/17.6 Safari/605.1.15";
/// Hides every page's scroll bars and leaves scrolling alone. The constructed
/// sheet comes first because a page's content policy can refuse an inline `<style>`.
const HIDE_SCROLL_BARS: &str = "(function(){\
const css='::-webkit-scrollbar{display:none!important}*{scrollbar-width:none!important}';\
try{const sheet=new CSSStyleSheet();sheet.replaceSync(css);\
document.adoptedStyleSheets=[...document.adoptedStyleSheets,sheet];}\
catch(error){const style=document.createElement('style');style.textContent=css;\
document.documentElement.appendChild(style);}})();";

thread_local! {
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
    static LAYOUT_HOOK: Cell<Option<fn(bool)>> = const { Cell::new(None) };
}

struct Tab {
    id: isize,
    /// The address this tab stands for; an error page keeps the address that failed.
    url: String,
    title: String,
    /// Made when the tab is first shown, so restored tabs load only when visited.
    web: Option<Retained<NSView>>,
    cell: Retained<NSView>,
    label: Retained<NSButton>,
    close: Retained<NSButton>,
}

struct Browser {
    key: Retained<NSString>,
    /// A store that forgets on exit; `None` keeps site logins like a browser does.
    session_store: Option<Retained<AnyObject>>,
    open: bool,
    side: Side,
    ratio: f64,
    tabs: Vec<Tab>,
    active: usize,
    next_id: isize,
    /// The split area in the parent's coordinates, for divider drags.
    region: (f64, f64),
    insets: [f64; 2],
    controller: Retained<Controller>,
    panel: Retained<NSView>,
    divider: Retained<Divider>,
    strip_scroll: Retained<NSScrollView>,
    strip: Retained<NSView>,
    new_tab: Retained<NSButton>,
    close_pane: Retained<NSButton>,
    /// The title bar's swap button, usable only while the pane is open.
    titlebar_swap: Option<Retained<NSButton>>,
    back: Retained<NSButton>,
    forward: Retained<NSButton>,
    reload: Retained<NSButton>,
    swap: Retained<NSButton>,
    address: Retained<NSTextField>,
    rule: Retained<NSView>,
    page: Retained<NSView>,
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("browser requires main thread")
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn with<R>(f: impl FnOnce(&mut Browser) -> R) -> Option<R> {
    BROWSER.with(|browser| browser.try_borrow_mut().ok()?.as_mut().map(f))
}
/// Tells the window's owner to frame the panes again; `settled` ends a drag or
/// is a one-off change, after which width-dependent content may be laid out once.
fn notify(settled: bool) {
    if let Some(hook) = LAYOUT_HOOK.with(Cell::get) {
        hook(settled);
    }
}
pub fn set_layout_hook(hook: fn(bool)) {
    LAYOUT_HOOK.with(|cell| cell.set(Some(hook)));
}

/// The browser's side and ratio while it is open.
pub fn placement() -> Option<(Side, f64)> {
    with(|b| b.open.then_some((b.side, b.ratio))).flatten()
}
/// What a relaunch restores.
pub fn snapshot() -> Option<Saved> {
    with(|b| b.saved())
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StologyBrowserController"]
    #[thread_kind = MainThreadOnly]
    struct Controller;
    unsafe impl NSObjectProtocol for Controller {}
    impl Controller {
        #[unsafe(method(togglePanel:))]
        fn toggle_panel(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.toggle() });
            notify(true);
        }
        #[unsafe(method(swapSides:))]
        fn swap_sides(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                b.side = b.side.other();
                b.save();
            });
            notify(true);
        }
        #[unsafe(method(newTab:))]
        fn new_tab(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.add_tab(String::new()) });
        }
        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: &NSControl) {
            let id = sender.tag();
            with(|b| unsafe {
                if let Some(index) = b.tabs.iter().position(|tab| tab.id == id) {
                    b.active = index;
                    b.show_active();
                    b.save();
                }
            });
        }
        #[unsafe(method(closeTab:))]
        fn close_tab(&self, sender: &NSControl) {
            let id = sender.tag();
            with(|b| unsafe {
                if let Some(index) = b.tabs.iter().position(|tab| tab.id == id) {
                    b.close_tab(index);
                }
            });
        }
        #[unsafe(method(go:))]
        fn go(&self, sender: &NSControl) {
            let input = sender.stringValue().to_string();
            with(|b| unsafe { b.navigate(&input) });
        }
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                if let Some(web) = &b.tabs[b.active].web {
                    let _: Option<Retained<AnyObject>> = msg_send![&**web, goBack];
                }
            });
        }
        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                if let Some(web) = &b.tabs[b.active].web {
                    let _: Option<Retained<AnyObject>> = msg_send![&**web, goForward];
                }
            });
        }
        #[unsafe(method(reloadPage:))]
        fn reload_page(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                let tab = &b.tabs[b.active];
                let Some(web) = &tab.web else { return };
                // An error page stands in for the address that failed; load that again.
                if web_url(web) == tab.url {
                    let _: Option<Retained<AnyObject>> = msg_send![&**web, reload];
                } else {
                    load(web, &tab.url);
                }
            });
        }
        /// A link or script asked for a new window: open it as a tab.
        #[unsafe(method(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view(
            &self,
            _web: &AnyObject,
            _configuration: &AnyObject,
            action: &AnyObject,
            _features: &AnyObject,
        ) -> *mut AnyObject {
            unsafe {
                let request: Retained<AnyObject> = msg_send![action, request];
                let url: Option<Retained<NSURL>> = msg_send![&request, URL];
                let url = url.and_then(|url| url.absoluteString()).map(|url| url.to_string());
                // Pages open web addresses only; local files are for the address bar.
                if let Some(url) = url.filter(|url| {
                    let lower = url.to_ascii_lowercase();
                    lower.starts_with("http://") || lower.starts_with("https://")
                }) {
                    with(|b| b.add_tab(url));
                }
            }
            std::ptr::null_mut()
        }
        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, web: &AnyObject, _navigation: *mut AnyObject, error: &AnyObject) {
            unsafe {
                let code: isize = msg_send![error, code];
                let domain: Retained<NSString> = msg_send![error, domain];
                // A newer navigation replaced this one, or the response became a download.
                if code == -999 || (code == 102 && domain.to_string() == "WebKitErrorDomain") {
                    return;
                }
                let reason: Retained<NSString> = msg_send![error, localizedDescription];
                let info: Retained<AnyObject> = msg_send![error, userInfo];
                let failing: Option<Retained<AnyObject>> =
                    msg_send![&info, objectForKey: &*NSString::from_str("NSErrorFailingURLStringKey")];
                let failing = failing.and_then(|value| value.downcast::<NSString>().ok());
                with(|b| {
                    let Some(index) = b.tabs.iter().position(|tab| {
                        tab.web.as_ref().is_some_and(|own| {
                            Retained::as_ptr(own) as *const AnyObject == web as *const AnyObject
                        })
                    }) else {
                        return;
                    };
                    if let Some(url) = failing {
                        b.tabs[index].url = url.to_string();
                        b.tabs[index].relabel();
                    }
                    let page = format!(
                        "<!doctype html><meta charset=\"utf-8\"><title>페이지를 열 수 없음</title>\
                         <body style=\"font:15px -apple-system;color:#4b5068;padding:56px 32px\">\
                         <h3>페이지를 열 수 없습니다</h3><p>{}</p><p style=\"color:#8a8fa8;word-break:break-all\">{}</p>",
                        escape(&reason.to_string()),
                        escape(&b.tabs[index].url)
                    );
                    let _: Option<Retained<AnyObject>> = msg_send![web,
                        loadHTMLString: &*NSString::from_str(&page), baseURL: std::ptr::null::<NSURL>()];
                    if index == b.active && b.address.currentEditor().is_none() {
                        b.address.setStringValue(&NSString::from_str(&b.tabs[index].url));
                    }
                    b.save();
                });
            }
        }
    }
);

#[derive(Default)]
struct DividerState {
    hover: Cell<bool>,
    drag: Cell<bool>,
}
define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyBrowserDivider"]
    #[thread_kind = MainThreadOnly]
    #[ivars = DividerState]
    struct Divider;
    impl Divider {
        #[unsafe(method(resetCursorRects))]
        fn reset_cursors(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::resizeLeftRightCursor());
        }
        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) {
            unsafe {
                let _: () = msg_send![super(self), updateTrackingAreas];
                theme::track_bounds(self, NSTrackingAreaOptions::MouseEnteredAndExited
                    | NSTrackingAreaOptions::ActiveInKeyWindow);
            }
        }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) {
            self.ivars().hover.set(true);
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(false);
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            if self.ivars().hover.get() || self.ivars().drag.get() {
                theme::color(0.45, 0.46, 0.51, 0.55).setFill();
                let b = self.bounds();
                NSBezierPath::fillRect(rect((b.size.width - 2.) / 2., 12., 2., (b.size.height - 24.).max(0.)));
            }
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _event: &NSEvent) {
            self.ivars().drag.set(true);
            self.setNeedsDisplay(true);
        }
        #[unsafe(method(mouseDragged:))]
        fn dragged(&self, event: &NSEvent) {
            if !self.ivars().drag.get() {
                return;
            }
            let Some(parent) = (unsafe { self.superview() }) else { return };
            let pointer = parent.convertPoint_fromView(event.locationInWindow(), None).x;
            with(|b| b.ratio = layout::ratio_for_drag(b.region.0, b.region.1, b.side, pointer));
            notify(false);
        }
        #[unsafe(method(mouseUp:))]
        fn up(&self, _event: &NSEvent) {
            if !self.ivars().drag.replace(false) {
                return;
            }
            self.setNeedsDisplay(true);
            with(|b| unsafe { b.save() });
            notify(true);
        }
    }
);

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

unsafe fn symbol(name: &str, label: &NSString, size: f64) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(label))?;
    image.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(size, 0.))
}

unsafe fn icon_button(controller: &Controller, name: &str, size: f64, label: &str, id: &str, action: Sel) -> Retained<NSButton> {
    let label = NSString::from_str(label);
    let button = NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(controller), Some(action), mtm());
    button.setBordered(false);
    button.setImage(symbol(name, &label, size).as_deref());
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    button.setAccessibilityLabel(Some(&label));
    button.setToolTip(Some(&label));
    button.setIdentifier(Some(&NSString::from_str(id)));
    button
}

unsafe fn web_url(web: &NSView) -> String {
    let url: Option<Retained<NSURL>> = msg_send![web, URL];
    url.and_then(|url| url.absoluteString()).map(|url| url.to_string()).unwrap_or_default()
}

unsafe fn load(web: &NSView, url: &str) {
    let Some(target) = NSURL::URLWithString(&NSString::from_str(url)) else { return };
    if target.isFileURL() {
        // WebKit reads local pages only through a granted directory.
        let Some(folder) = target.URLByDeletingLastPathComponent() else { return };
        let _: Option<Retained<AnyObject>> = msg_send![web, loadFileURL: &*target, allowingReadAccessToURL: &*folder];
    } else {
        let request: Retained<AnyObject> = msg_send![class!(NSURLRequest), requestWithURL: &*target];
        let _: Option<Retained<AnyObject>> = msg_send![web, loadRequest: &*request];
    }
}

unsafe fn make_tab(controller: &Controller, id: isize, url: String, title: String) -> Tab {
    let cell = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., TAB_MAX, ROW));
    let _: () = msg_send![&theme::layer(&cell), setCornerRadius: 8.0f64];
    let label = NSButton::buttonWithTitle_target_action(
        &NSString::from_str(&layout::tab_label(&title, &url)), Some(controller), Some(sel!(selectTab:)), mtm());
    label.setBordered(false);
    label.setAlignment(NSTextAlignment::Left);
    label.setFont(Some(&font::regular(12.)));
    if let Some(cell) = label.cell() {
        cell.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    label.setTag(id);
    label.setIdentifier(Some(&NSString::from_str("browser-tab")));
    let close = icon_button(controller, "xmark", 9., "탭 닫기", "browser-tab-close", sel!(closeTab:));
    close.setTag(id);
    cell.addSubview(&label);
    cell.addSubview(&close);
    Tab { id, url, title, web: None, cell, label, close }
}

impl Tab {
    unsafe fn relabel(&self) {
        self.label.setTitle(&NSString::from_str(&layout::tab_label(&self.title, &self.url)));
    }
}

impl Browser {
    fn saved(&self) -> Saved {
        Saved {
            open: self.open,
            side: self.side,
            ratio: self.ratio,
            active: self.active,
            tabs: self.tabs.iter()
                .map(|tab| SavedTab { url: tab.url.clone(), title: tab.title.clone() })
                .collect(),
        }
    }
    unsafe fn save(&self) {
        let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let _: () = msg_send![&defaults, setObject: &*NSString::from_str(&self.saved().to_json()), forKey: &*self.key];
    }
    unsafe fn make_web(&self) -> Retained<NSView> {
        let configuration: Retained<AnyObject> =
            msg_send![AnyClass::get(c"WKWebViewConfiguration").expect("system WebKit"), new];
        if let Some(store) = &self.session_store {
            let _: () = msg_send![&configuration, setWebsiteDataStore: &**store];
        }
        let _: () = msg_send![&configuration, setApplicationNameForUserAgent: &*NSString::from_str(USER_AGENT_SUFFIX)];
        let allocated: Allocated<AnyObject> = msg_send![AnyClass::get(c"WKUserScript").expect("system WebKit"), alloc];
        // Injection time 0 is document start; every frame gets it.
        let script: Retained<AnyObject> = msg_send![allocated,
            initWithSource: &*NSString::from_str(HIDE_SCROLL_BARS), injectionTime: 0isize, forMainFrameOnly: false];
        let content: Retained<AnyObject> = msg_send![&configuration, userContentController];
        let _: () = msg_send![&content, addUserScript: &*script];
        let allocated: Allocated<NSView> = msg_send![AnyClass::get(c"WKWebView").expect("system WebKit"), alloc];
        let web: Retained<NSView> = msg_send![allocated, initWithFrame: self.page.bounds(), configuration: &*configuration];
        web.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        let _: () = msg_send![&web, setUIDelegate: &*self.controller];
        let _: () = msg_send![&web, setNavigationDelegate: &*self.controller];
        let _: () = msg_send![&web, setAllowsBackForwardNavigationGestures: true];
        let _: () = msg_send![&web, setAllowsMagnification: true];
        web
    }
    /// Puts the active tab's page, address and tab highlight on screen.
    unsafe fn show_active(&mut self) {
        if self.open && self.tabs[self.active].web.is_none() && !self.tabs[self.active].url.is_empty() {
            let web = self.make_web();
            load(&web, &self.tabs[self.active].url);
            self.tabs[self.active].web = Some(web);
        }
        let tab = &self.tabs[self.active];
        for shown in self.page.subviews().iter() {
            if !tab.web.as_ref().is_some_and(|web| Retained::as_ptr(web) == Retained::as_ptr(&shown)) {
                shown.removeFromSuperview();
            }
        }
        if let Some(web) = tab.web.as_ref().filter(|web| web.superview().is_none()) {
            web.setFrame(self.page.bounds());
            self.page.addSubview(web);
        }
        self.address.setStringValue(&NSString::from_str(&tab.url));
        for (index, tab) in self.tabs.iter().enumerate() {
            let fill = if index == self.active { theme::color(0.925, 0.933, 0.985, 1.) } else { NSColor::clearColor() };
            let _: () = msg_send![&theme::layer(&tab.cell), setBackgroundColor: &*fill.CGColor()];
        }
        tab.cell.scrollRectToVisible(tab.cell.bounds());
        self.sync_navigation();
    }
    unsafe fn sync_navigation(&self) {
        let web = self.tabs[self.active].web.as_deref();
        let back: bool = web.is_some_and(|web| msg_send![web, canGoBack]);
        let forward: bool = web.is_some_and(|web| msg_send![web, canGoForward]);
        self.back.setEnabled(back);
        self.forward.setEnabled(forward);
        self.reload.setEnabled(web.is_some());
    }
    unsafe fn add_tab(&mut self, url: String) {
        let blank = url.is_empty();
        let tab = make_tab(&self.controller, self.next_id, url, String::new());
        self.next_id += 1;
        self.strip.addSubview(&tab.cell);
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        self.layout_tabs();
        self.show_active();
        if blank {
            if let Some(window) = self.panel.window() {
                window.makeFirstResponder(Some(&self.address));
            }
        }
        self.save();
    }
    unsafe fn close_tab(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        tab.cell.removeFromSuperview();
        if let Some(web) = &tab.web {
            web.removeFromSuperview();
        }
        if self.tabs.is_empty() {
            // The pane always has a tab to type an address into.
            let blank = make_tab(&self.controller, self.next_id, String::new(), String::new());
            self.next_id += 1;
            self.strip.addSubview(&blank.cell);
            self.tabs.push(blank);
        }
        if index < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.layout_tabs();
        self.show_active();
        self.save();
    }
    unsafe fn navigate(&mut self, input: &str) {
        let Some(url) = layout::resolve_address(input) else { return };
        self.tabs[self.active].url = url;
        self.tabs[self.active].relabel();
        if let Some(web) = &self.tabs[self.active].web {
            load(web, &self.tabs[self.active].url);
        }
        self.show_active();
        if let (Some(window), Some(web)) = (self.panel.window(), &self.tabs[self.active].web) {
            window.makeFirstResponder(Some(web));
        }
        self.save();
    }
    unsafe fn toggle(&mut self) {
        self.open = !self.open;
        self.panel.setHidden(!self.open);
        self.divider.setHidden(!self.open);
        if self.open {
            self.show_active();
        } else if let Some(window) = self.panel.window() {
            // A hidden pane must not keep receiving the keyboard.
            let inside = window.firstResponder()
                .and_then(|responder| responder.downcast::<NSView>().ok())
                .is_some_and(|view| view.isDescendantOf(&self.panel));
            if inside {
                window.makeFirstResponder(None);
            }
        }
        if let Some(swap) = &self.titlebar_swap {
            swap.setEnabled(self.open);
        }
        self.save();
    }
    unsafe fn layout_tabs(&self) {
        let visible = self.strip_scroll.frame().size.width;
        let width = (visible / self.tabs.len() as f64).clamp(TAB_MIN, TAB_MAX);
        self.strip.setFrame(rect(0., 0., (width * self.tabs.len() as f64).max(visible), ROW));
        for (index, tab) in self.tabs.iter().enumerate() {
            tab.cell.setFrame(rect(width * index as f64, 0., width - 4., ROW));
            tab.label.setFrame(rect(6., 4., width - 34., 20.));
            tab.close.setFrame(rect(width - 24., 6., 16., 16.));
        }
    }
    unsafe fn layout(&self) {
        let size = self.panel.bounds().size;
        let left = PAD + self.insets[0];
        let right = size.width - PAD - self.insets[1];
        let tabs_y = size.height - 10. - ROW;
        self.close_pane.setFrame(rect(right - ROW, tabs_y, ROW, ROW));
        self.new_tab.setFrame(rect(right - ROW * 2., tabs_y, ROW, ROW));
        self.strip_scroll.setFrame(rect(left, tabs_y, (right - ROW * 2. - 4. - left).max(0.), ROW));
        let bar_y = tabs_y - 6. - ROW;
        for (index, button) in [&self.back, &self.forward, &self.reload].into_iter().enumerate() {
            button.setFrame(rect(left + ROW * index as f64, bar_y, ROW, ROW));
        }
        self.swap.setFrame(rect(right - ROW, bar_y, ROW, ROW));
        let address_x = left + ROW * 3. + 4.;
        self.address.setFrame(rect(address_x, bar_y + 2., (right - ROW - 4. - address_x).max(0.), 24.));
        theme::resize_soft_divider(&self.rule, rect(TITLE_RULE_INSET, size.height - CHROME, (size.width - TITLE_RULE_INSET * 2.).max(0.), 1.));
        self.page.setFrame(rect(self.insets[0], 0.,
            (size.width - self.insets[0] - self.insets[1]).max(0.), (size.height - CHROME).max(0.)));
        self.layout_tabs();
    }
}
/// The rule under the address bar ends where the note's title rule does.
const TITLE_RULE_INSET: f64 = 14.;

/// Builds the pane in `parent`, hidden unless it was open at the last exit.
/// `key` names the saved state; `session_only` keeps site data out of the disk.
pub unsafe fn install(parent: &NSView, key: &str, session_only: bool) {
    let controller: Retained<Controller> = msg_send![Controller::alloc(mtm()), init];
    let key = NSString::from_str(key);
    let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let stored: Option<Retained<NSString>> = msg_send![&defaults, stringForKey: &*key];
    let saved = stored.map_or_else(Saved::default, |text| Saved::from_json(&text.to_string()));

    let panel = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., layout::MIN_BROWSER_WIDTH, 400.));
    theme::document(&panel);
    panel.setIdentifier(Some(&NSString::from_str("browser-panel")));
    let divider: Retained<Divider> = msg_send![
        super(Divider::alloc(mtm()).set_ivars(DividerState::default())),
        initWithFrame: rect(0., 0., layout::DIVIDER_WIDTH, 400.)];
    divider.setIdentifier(Some(&NSString::from_str("browser-divider")));
    let _: () = msg_send![&divider, setAccessibilityElement: true];
    let _: () = msg_send![&divider, setAccessibilityRole: &*NSString::from_str("AXSplitter")];
    let _: () = msg_send![&divider, setAccessibilityLabel: &*NSString::from_str("노트와 브라우저 너비 조절")];

    let strip_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), rect(0., 0., 100., ROW));
    strip_scroll.setDrawsBackground(false);
    strip_scroll.setHasHorizontalScroller(false);
    strip_scroll.setHasVerticalScroller(false);
    let strip = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., ROW));
    strip_scroll.setDocumentView(Some(&strip));
    let new_tab = icon_button(&controller, "plus", 12., "새 탭", "browser-new-tab", sel!(newTab:));
    let close_pane = icon_button(&controller, "xmark", 12., "브라우저 닫기", "browser-close", sel!(togglePanel:));
    let back = icon_button(&controller, "chevron.left", 13., "뒤로", "browser-back", sel!(goBack:));
    let forward = icon_button(&controller, "chevron.right", 13., "앞으로", "browser-forward", sel!(goForward:));
    let reload = icon_button(&controller, "arrow.clockwise", 12., "새로고침", "browser-reload", sel!(reloadPage:));
    let swap = icon_button(&controller, "arrow.left.arrow.right", 12., "노트와 브라우저 좌우 바꾸기", "browser-swap", sel!(swapSides:));

    let address = NSTextField::initWithFrame(NSTextField::alloc(mtm()), rect(0., 0., 100., 24.));
    address.setPlaceholderString(Some(&NSString::from_str("검색어 또는 주소 입력")));
    address.setBezelStyle(NSTextFieldBezelStyle::RoundedBezel);
    address.setFont(Some(&font::regular(12.5)));
    address.setTarget(Some(&controller));
    address.setAction(Some(sel!(go:)));
    address.setIdentifier(Some(&NSString::from_str("browser-address")));
    address.setAccessibilityLabel(Some(&NSString::from_str("주소 또는 검색어")));
    if let Some(cell) = address.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
    }

    let rule = theme::soft_divider(rect(0., 0., 100., 1.), true);
    let page = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., 100.));
    page.setIdentifier(Some(&NSString::from_str("browser-page")));
    let page_layer = theme::layer(&page);
    // Round only the bottom corners so pages follow the panel's silhouette.
    let _: () = msg_send![&page_layer, setCornerRadius: 22.0f64];
    let _: () = msg_send![&page_layer, setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![&page_layer, setMaskedCorners: 3usize];
    let _: () = msg_send![&page_layer, setMasksToBounds: true];

    for view in [&*strip_scroll as &NSView, &new_tab, &close_pane, &back, &forward, &reload, &address, &swap, &rule, &page] {
        panel.addSubview(view);
    }
    panel.setHidden(!saved.open);
    divider.setHidden(!saved.open);
    parent.addSubview(&panel);
    parent.addSubview(&divider);

    let session_store = session_only.then(|| {
        msg_send![AnyClass::get(c"WKWebsiteDataStore").expect("system WebKit"), nonPersistentDataStore]
    });
    let mut browser = Browser {
        key,
        session_store,
        open: saved.open,
        side: saved.side,
        ratio: saved.ratio,
        tabs: Vec::with_capacity(saved.tabs.len()),
        active: saved.active,
        next_id: 0,
        region: (0., layout::MIN_SPLIT),
        insets: [0., 0.],
        controller,
        panel,
        divider,
        strip_scroll,
        strip,
        new_tab,
        close_pane,
        titlebar_swap: None,
        back,
        forward,
        reload,
        swap,
        address,
        rule,
        page,
    };
    for tab in saved.tabs {
        let tab = make_tab(&browser.controller, browser.next_id, tab.url, tab.title);
        browser.next_id += 1;
        browser.strip.addSubview(&tab.cell);
        browser.tabs.push(tab);
    }
    browser.layout();
    browser.show_active();
    BROWSER.with(|slot| *slot.borrow_mut() = Some(browser));
}

/// Adds the pane's toggle and, to its right, the side swap to the title bar,
/// both left of the `+` button. The swap is enabled while the pane is open.
pub unsafe fn add_titlebar_buttons(titlebar: &NSView, plus: &NSView) -> Option<[Retained<NSButton>; 2]> {
    let controller = with(|b| b.controller.clone())?;
    let toggle = icon_button(&controller, "globe", 14., "브라우저 열기 또는 닫기", "browser-toggle", sel!(togglePanel:));
    let swap = icon_button(&controller, "arrow.left.arrow.right", 13., "노트와 브라우저 좌우 바꾸기", "browser-titlebar-swap", sel!(swapSides:));
    let frame = plus.frame();
    for (button, slots) in [(&toggle, 2.), (&swap, 1.)] {
        button.setFrame(rect(frame.origin.x - 32. * slots, frame.origin.y, frame.size.width, frame.size.height));
        button.setAutoresizingMask(plus.autoresizingMask());
        titlebar.addSubview(button);
    }
    with(|b| {
        swap.setEnabled(b.open);
        b.titlebar_swap = Some(swap.clone());
    });
    Some([toggle, swap])
}

/// Frames the pane and its divider in the parent's coordinates. `insets` keep
/// the page clear of a collapsed sidebar's edge target on that side.
pub unsafe fn set_frames(split: &Split, insets: [f64; 2], y: f64, height: f64) {
    with(|b| {
        b.region = (split.note_x.min(split.browser_x), split.note_width + layout::DIVIDER_WIDTH + split.browser_width);
        b.insets = insets;
        b.panel.setFrame(rect(split.browser_x, y, split.browser_width, height));
        b.divider.setFrame(rect(split.divider_x, y, layout::DIVIDER_WIDTH, height));
        theme::sync_surface_shadow(&b.panel);
        b.layout();
    });
}

/// Follows what the pages did on their own: redirects, in-page navigation and
/// titles. Called from the owner's periodic timer.
pub unsafe fn tick() {
    with(|b| {
        let editing = b.address.currentEditor().is_some();
        let mut changed = false;
        for (index, tab) in b.tabs.iter_mut().enumerate() {
            let Some(web) = &tab.web else { continue };
            let url = web_url(web);
            let moved = !url.is_empty() && url != "about:blank" && url != tab.url;
            if moved {
                tab.url = url;
                if index == b.active && !editing {
                    b.address.setStringValue(&NSString::from_str(&tab.url));
                }
            }
            let title: Option<Retained<NSString>> = msg_send![&**web, title];
            let title = title.map(|title| title.to_string()).unwrap_or_default();
            // A page that is still loading has no title yet; keep the known one.
            let loading: bool = msg_send![&**web, isLoading];
            let retitled = title != tab.title && !(title.is_empty() && loading);
            if retitled {
                tab.title = title;
            }
            if moved || retitled {
                tab.relabel();
                changed = true;
            }
        }
        if b.open {
            b.sync_navigation();
        }
        if changed {
            b.save();
        }
    });
}
