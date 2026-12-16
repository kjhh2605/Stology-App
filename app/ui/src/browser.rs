//! The in-app browser pane beside the note: tabs, an address bar, page zoom,
//! a start page for an empty tab and WKWebView pages. One pane per process,
//! owned by the main thread. The window's owner
//! frames it with `set_frames` and is told through the layout hook when the
//! pane itself changes the split.
use crate::browser_layout::{self as layout, Saved, SavedTab, Side, Split};
use crate::browser_pdf::{self, PdfTab, PdfViewMode};
use crate::{font, theme};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{class, define_class, msg_send, sel, AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message};
use objc2_app_kit::*;
use objc2_foundation::*;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

#[link(name = "WebKit", kind = "framework")]
unsafe extern "C" {}

/// The side of a square control.
const ROW: f64 = 28.;
const PAD: f64 = 12.;
/// The top of the card is a tinted band that holds the tabs, as in a browser
/// window; the active tab stands on the band's lower edge and joins the address row.
const BAND: f64 = 40.;
const TAB_HEIGHT: f64 = 32.;
const BAR_ROW: f64 = 30.;
/// Height of the tab band and the address row above the page.
const CHROME: f64 = BAND + 8. + BAR_ROW + 8.;
const TAB_MIN: f64 = 72.;
const TAB_MAX: f64 = 168.;
/// Room for `125%` at the end of the address pill.
const ZOOM_WIDTH: f64 = 44.;
/// What an empty tab offers besides the search field: a letter, a name, an address.
const SHORTCUTS: [(&str, &str, &str); 4] = [
    ("G", "Google", "https://www.google.com/"),
    ("N", "네이버", "https://www.naver.com/"),
    ("W", "위키백과", "https://ko.wikipedia.org/"),
    ("Y", "YouTube", "https://www.youtube.com/"),
];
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
const TRANSLATE_HANDLER_NAME: &str = "stologyTranslate";
const TRANSLATE_SCRIPT: &str = include_str!("browser_translate.js");

#[derive(Clone, Debug)]
pub struct TranslateRequest {
    pub job_id: String,
    pub text: String,
    pub page_title: String,
    pub page_url: String,
}

#[derive(Clone, Debug)]
pub struct TranslateLine {
    pub source: String,
    pub translation: String,
}

#[derive(Clone, Debug)]
pub struct TranslateResponse {
    pub translation: String,
    pub lines: Vec<TranslateLine>,
    pub provider: String,
    pub model: String,
}

pub type TranslateHook = fn(TranslateRequest) -> Result<TranslateResponse, String>;
pub type TranslateCancelHook = fn(String);

const TRANSLATE_PILL_HEIGHT: f64 = 30.;

#[derive(Clone, Copy, Debug)]
struct SelectionRect {
    top: f64,
    right: f64,
    bottom: f64,
}

struct ActiveSelection {
    tab_id: isize,
    frame: Option<Retained<AnyObject>>,
    pdf_anchor: Option<(usize, NSRect)>,
    from_pdf: bool,
    text: String,
    raw_text: String,
    has_english: bool,
    rect: Option<SelectionRect>,
}

struct LoadingPill {
    tab_id: isize,
    rect: SelectionRect,
    from_pdf: bool,
    req_id: Option<String>,
}

struct TranslatePill {
    view: Retained<NSView>,
    icon: Retained<NSImageView>,
    spinner: Retained<NSProgressIndicator>,
    label: Retained<NSTextField>,
    button: Retained<NSButton>,
}

struct PendingTranslation {
    tab_id: isize,
    req_id: String,
    job_id: String,
    frame: Option<Retained<AnyObject>>,
    pdf_anchor: Option<(usize, NSRect)>,
    rx: Receiver<Result<TranslateResponse, String>>,
}

struct PendingPdfLoad {
    tab_id: isize,
    generation: u64,
    url: String,
    cancel: Arc<AtomicBool>,
    rx: Receiver<(isize, u64, Result<browser_pdf::PreparedPdf, String>)>,
}

/// A WKWebView subclass that suppresses Apple's default context menu items
/// (Writing Tools, Look Up, Translate, Services, Share, Inspect, etc.) and shows
/// only Stology's own browser actions.
fn browser_web_view_class() -> &'static AnyClass {
    static CLASS: std::sync::OnceLock<&'static AnyClass> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| unsafe {
        let parent = AnyClass::get(c"WKWebView").expect("system WebKit");
        let mut builder = ClassBuilder::new(c"StologyBrowserWebView", parent)
            .expect("unique browser web view class");
        extern "C" fn will_open_menu(this: &AnyObject, _cmd: Sel, menu: &NSMenu, event: &NSEvent) {
            unsafe {
                let parent = AnyClass::get(c"WKWebView").expect("system WebKit");
                let _: () = msg_send![super(this, parent), willOpenMenu: menu, withEvent: event];
                populate_browser_menu(this, menu);
            }
        }
        builder.add_method(
            sel!(willOpenMenu:withEvent:),
            will_open_menu as extern "C" fn(_, _, _, _),
        );
        builder.register()
    })
}

unsafe fn populate_browser_menu(web: &AnyObject, menu: &NSMenu) {
    menu.setAllowsContextMenuPlugIns(false);
    menu.setAutoenablesItems(false);
    menu.removeAllItems();

    let web_ptr = web as *const AnyObject;
    let info = with(|b| {
        let tab_id = b.tab_id_for_web(web_ptr)?;
        let tab = b.tabs.iter().find(|t| t.id == tab_id)?;
        let sel = b.selection.as_ref().filter(|s| s.tab_id == tab_id);
        let has_english = sel.is_some_and(|s| s.has_english);
        let has_text = sel.is_some_and(|s| !s.text.is_empty());
        let pdf_back = tab.pdf.as_ref().map(|_| {
            tab.web.as_ref().is_some_and(|w| {
                let u = web_url(w);
                !u.is_empty() && u != "about:blank"
            })
        });
        Some((b.controller.clone(), has_english, has_text, pdf_back))
    })
    .flatten();
    let Some((controller, has_english, has_text, pdf_back)) = info else { return };

    let add_item = |title: &str, icon: &str, action: Sel, enabled: bool| {
        let label = NSString::from_str(title);
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm()),
            &label,
            Some(action),
            &NSString::from_str(""),
        );
        let img = symbol(icon, &label, 13.)
            .or_else(|| symbol("globe", &label, 13.));
        item.setImage(img.as_deref());
        item.setTarget(Some(&*controller));
        item.setEnabled(enabled);
        menu.addItem(&item);
    };

    if has_english {
        add_item("선택 영역 번역", "translate", sel!(translateSelection:), true);
    }
    if has_text {
        add_item("복사", "doc.on.doc", sel!(copySelection:), true);
        menu.addItem(&NSMenuItem::separatorItem(mtm()));
    }
    let (can_back, can_forward): (bool, bool) = match pdf_back {
        Some(back) => (back, false),
        None => (msg_send![web, canGoBack], msg_send![web, canGoForward]),
    };
    add_item("뒤로", "chevron.left", sel!(goBack:), can_back);
    add_item("앞으로", "chevron.right", sel!(goForward:), can_forward);
    add_item("새로고침", "arrow.clockwise", sel!(reloadPage:), true);
    crate::menu_icons::inline(menu);
}

unsafe fn on_pdf_mouse_up(pdf_ptr: *const AnyObject) {
    with(|b| b.sync_pdf_selection_for_view(pdf_ptr));
}

unsafe fn make_pdf_menu(pdf_ptr: *const AnyObject) -> Option<Retained<NSMenu>> {
    let info = with(|b| {
        b.sync_pdf_selection_for_view(pdf_ptr);
        let tab_id = b.tab_id_for_pdf(pdf_ptr)?;
        let tab = b.tabs.iter().find(|t| t.id == tab_id)?;
        let sel = b.selection.as_ref().filter(|s| s.tab_id == tab_id);
        let has_english = sel.is_some_and(|s| s.has_english);
        let has_text = sel.is_some_and(|s| !s.text.is_empty());
        let can_back = tab.web.as_ref().is_some_and(|w| {
            let u = web_url(w);
            !u.is_empty() && u != "about:blank"
        });
        Some((b.controller.clone(), has_english, has_text, can_back))
    })
    .flatten()?;
    let (controller, has_english, has_text, can_back) = info;

    let menu = NSMenu::new(mtm());
    menu.setAllowsContextMenuPlugIns(false);
    menu.setAutoenablesItems(false);
    let add_item = |title: &str, icon: &str, action: Sel, enabled: bool| {
        let label = NSString::from_str(title);
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm()),
            &label,
            Some(action),
            &NSString::from_str(""),
        );
        let img = symbol(icon, &label, 13.)
            .or_else(|| symbol("globe", &label, 13.));
        item.setImage(img.as_deref());
        item.setTarget(Some(&*controller));
        item.setEnabled(enabled);
        menu.addItem(&item);
    };

    if has_english {
        add_item("선택 영역 번역", "translate", sel!(translateSelection:), true);
    }
    if has_text {
        add_item("복사", "doc.on.doc", sel!(copySelection:), true);
        menu.addItem(&NSMenuItem::separatorItem(mtm()));
    }
    add_item("뒤로", "chevron.left", sel!(goBack:), can_back);
    add_item("앞으로", "chevron.right", sel!(goForward:), false);
    add_item("새로고침", "arrow.clockwise", sel!(reloadPage:), true);
    crate::menu_icons::inline(&menu);
    Some(menu)
}

static JOB_SEQ: AtomicU64 = AtomicU64::new(1);

fn new_uuid_v4() -> String {
    let seq = JOB_SEQ.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = Sha256::new();
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(seq.to_le_bytes());
    hasher.update(now.to_le_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&hasher.finalize()[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn provider_label(provider: &str) -> &str {
    match provider {
        "codex" => "Codex",
        "claude" => "Claude",
        other => other,
    }
}

fn theme_js() -> String {
    let [r, g, b] = theme::palette().accent;
    let to_u8 = |c: f64| (c.clamp(0., 1.) * 255.).round() as u8;
    let (ri, gi, bi) = (to_u8(r), to_u8(g), to_u8(b));
    let payload = serde_json::json!({
        "accent": format!("#{ri:02x}{gi:02x}{bi:02x}"),
        "accentSoft": format!("rgba({ri},{gi},{bi},0.11)"),
        "accentBorder": format!("rgba({ri},{gi},{bi},0.32)"),
    });
    format!("window.__stologyTranslateTheme&&window.__stologyTranslateTheme({payload});")
}

unsafe fn translate_world() -> Retained<AnyObject> {
    msg_send![AnyClass::get(c"WKContentWorld").expect("system WebKit"), defaultClientWorld]
}

unsafe fn eval_in_world(web: &NSView, frame: Option<&AnyObject>, script: &str) {
    let world = translate_world();
    let frame_ptr = frame.map_or(std::ptr::null::<AnyObject>(), |f| f as *const AnyObject);
    let _: () = msg_send![
        web,
        evaluateJavaScript: &*NSString::from_str(script),
        inFrame: frame_ptr,
        inContentWorld: &*world,
        completionHandler: std::ptr::null::<AnyObject>()
    ];
}

thread_local! {
    static BROWSER: RefCell<Option<Browser>> = const { RefCell::new(None) };
    static LAYOUT_HOOK: Cell<Option<fn(bool)>> = const { Cell::new(None) };
    static TRANSLATE_HOOK: Cell<Option<TranslateHook>> = const { Cell::new(None) };
    static TRANSLATE_CANCEL_HOOK: Cell<Option<TranslateCancelHook>> = const { Cell::new(None) };
    static TRANSLATE_HANDLER: Retained<AnyObject> = unsafe {
        extern "C" fn receive(_this: &AnyObject, _cmd: Sel, _controller: &AnyObject, message: &AnyObject) {
            unsafe { handle_translate_message(message); }
        }
        let mut builder = ClassBuilder::new(c"StologyBrowserTranslateHandler", NSObject::class())
            .expect("unique browser translate handler class");
        if let Some(protocol) = objc2::runtime::AnyProtocol::get(c"WKScriptMessageHandler") {
            builder.add_protocol(protocol);
        }
        builder.add_method(
            sel!(userContentController:didReceiveScriptMessage:),
            receive as extern "C" fn(_, _, _, _),
        );
        msg_send![builder.register(), new]
    };
}

struct Tab {
    id: isize,
    /// The address this tab stands for; an error page keeps the address that failed.
    url: String,
    title: String,
    /// Made when the tab is first shown, so restored tabs load only when visited.
    web: Option<Retained<NSView>>,
    /// Native PDFKit viewer when the active URL resolves to a PDF document.
    pdf: Option<PdfTab>,
    /// The page zoom; 1 is the page's own size.
    zoom: f64,
    loading: bool,
    cell: Retained<TabCell>,
    /// The tab's surface: the paper of the active tab, the tint under the pointer.
    plate: Retained<NSView>,
    /// The hairline between this tab and the next while both lie flat.
    edge: Retained<NSView>,
    icon: Retained<NSImageView>,
    spinner: Retained<NSProgressIndicator>,
    label: Retained<NSButton>,
    close: Retained<NSButton>,
}

/// What an empty tab shows in place of a page.
struct Start {
    view: Retained<NSView>,
    heading: Retained<NSTextField>,
    pill: Retained<NSView>,
    icon: Retained<NSImageView>,
    field: Retained<Field>,
    tiles: Vec<Tile>,
    hint: Retained<NSTextField>,
}
struct Tile {
    view: Retained<NSView>,
    mark: Retained<NSView>,
    name: Retained<NSTextField>,
    button: Retained<NSButton>,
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
    /// The tab under the pointer.
    hover: Option<isize>,
    controller: Retained<Controller>,
    panel: Retained<NSView>,
    divider: Retained<Divider>,
    /// The tinted band across the top of the card, behind the tabs.
    track: Retained<NSView>,
    strip_scroll: Retained<NSScrollView>,
    strip: Retained<NSView>,
    new_tab: Retained<NSButton>,
    close_pane: Retained<NSButton>,
    /// The title bar's swap button, usable only while the pane is open.
    back: Retained<NSButton>,
    forward: Retained<NSButton>,
    reload: Retained<NSButton>,
    swap: Retained<NSButton>,
    address_pill: Retained<NSView>,
    address_icon: Retained<NSImageView>,
    address: Retained<Field>,
    pdf_mode: Retained<NSButton>,
    zoom: Retained<NSButton>,
    /// How far the active page has loaded, drawn along the top of the page.
    progress: Retained<NSView>,
    page: Retained<NSView>,
    start: Start,
    translate_pill: TranslatePill,
    selection: Option<ActiveSelection>,
    loading_pill: Option<LoadingPill>,
    translations: Vec<PendingTranslation>,
    pdf_loads: Vec<PendingPdfLoad>,
    pdf_load_gen: u64,
    tab_pdf_gen: HashMap<isize, u64>,
}

fn ink() -> Retained<NSColor> {
    theme::ink_editor()
}
fn quiet() -> Retained<NSColor> {
    theme::ink_muted()
}
/// The fill of the tab band and of the address pill at rest.
fn well() -> Retained<NSColor> {
    theme::browser_bar_bg()
}
fn hairline() -> Retained<NSColor> {
    theme::rgb_alpha(
        [theme::palette().document_border[0], theme::palette().document_border[1], theme::palette().document_border[2]],
        0.70,
    )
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
pub fn set_translate_hook(hook: TranslateHook) {
    TRANSLATE_HOOK.with(|cell| cell.set(Some(hook)));
}
pub fn set_translate_cancel_hook(hook: TranslateCancelHook) {
    TRANSLATE_CANCEL_HOOK.with(|cell| cell.set(Some(hook)));
}

unsafe fn handle_translate_message(message: &AnyObject) {
    let body: Option<Retained<AnyObject>> = msg_send![message, body];
    let Some(body) = body.and_then(|value| value.downcast::<NSString>().ok()) else { return };
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(&body.to_string()) else { return };
    let kind = payload["type"].as_str().unwrap_or("");
    if kind == "copy" {
        if let Some(text) = payload["text"].as_str() {
            let board = NSPasteboard::generalPasteboard();
            board.clearContents();
            board.setString_forType(&NSString::from_str(text), NSPasteboardTypeString);
        }
        return;
    }
    let web: Option<Retained<AnyObject>> = msg_send![message, webView];
    let Some(web) = web else { return };
    let frame: Option<Retained<AnyObject>> = msg_send![message, frameInfo];
    let web_ptr = Retained::as_ptr(&web);
    if kind == "clear" {
        with(|b| {
            if b.selection.as_ref().is_some_and(|s| b.tab_id_for_web(web_ptr) == Some(s.tab_id)) {
                b.clear_selection();
            }
        });
        return;
    }
    if kind == "selection" {
        let text = payload["text"].as_str().unwrap_or("").trim().to_owned();
        let has_english = payload["hasEnglish"].as_bool().unwrap_or(false);
        let rect = payload.get("rect").and_then(|r| {
            Some(SelectionRect {
                top: r["top"].as_f64()?,
                right: r["right"].as_f64()?,
                bottom: r["bottom"].as_f64()?,
            })
        });
        with(|b| {
            let Some(tab_id) = b.tab_id_for_web(web_ptr) else { return };
            if text.is_empty() {
                if b.selection.as_ref().is_some_and(|s| s.tab_id == tab_id) {
                    b.clear_selection();
                }
                return;
            }
            b.selection = Some(ActiveSelection {
                tab_id,
                frame,
                pdf_anchor: None,
                from_pdf: false,
                raw_text: text.clone(),
                text,
                has_english,
                rect,
            });
            b.sync_translate_pill();
        });
        return;
    }
    let req_id = payload["id"].as_str().unwrap_or("").to_owned();
    if req_id.is_empty() {
        return;
    }
    match kind {
        "cancel" => {
            with(|b| {
                let Some(tab_id) = b.tab_id_for_web(web_ptr) else { return };
                b.cancel_translation(tab_id, &req_id);
            });
        }
        "translate" => {
            let text = payload["text"].as_str().unwrap_or("").trim().to_owned();
            let page_title = payload["title"].as_str().unwrap_or("").to_owned();
            let page_url = payload["url"].as_str().unwrap_or("").to_owned();
            if text.is_empty() {
                return;
            }
            let Some(hook) = TRANSLATE_HOOK.with(Cell::get) else {
                with(|b| {
                    if let Some(w) = b.web_view_for_ptr(web_ptr) {
                        reject_translation(w, frame.as_deref(), &req_id, "번역 기능이 연결되어 있지 않아요");
                    }
                });
                return;
            };
            with(|b| {
                let Some(tab_id) = b.tab_id_for_web(web_ptr) else { return };
                let (fallback_title, fallback_url) = b.tabs.iter()
                    .find(|t| t.id == tab_id)
                    .map(|t| (t.title.clone(), t.url.clone()))
                    .unwrap_or_default();
                let page_title = if page_title.is_empty() { fallback_title } else { page_title };
                let page_url = if page_url.is_empty() || page_url == "about:blank" { fallback_url } else { page_url };
                let job_id = new_uuid_v4();
                let req = TranslateRequest {
                    job_id: job_id.clone(),
                    text,
                    page_title,
                    page_url,
                };
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(hook(req));
                });
                if let Some(lp) = &mut b.loading_pill {
                    if lp.tab_id == tab_id && lp.req_id.is_none() {
                        lp.req_id = Some(req_id.clone());
                    }
                }
                b.translations.push(PendingTranslation { tab_id, req_id, job_id, frame, pdf_anchor: None, rx });
            });
        }
        _ => {}
    }
}

unsafe fn resolve_translation(web: &NSView, frame: Option<&AnyObject>, req_id: &str, response: &TranslateResponse) {
    let label = if response.model.is_empty() {
        provider_label(&response.provider).to_owned()
    } else {
        format!("{} · {}", provider_label(&response.provider), response.model)
    };
    let lines: Vec<serde_json::Value> = response
        .lines
        .iter()
        .map(|l| serde_json::json!({"source": l.source, "translation": l.translation}))
        .collect();
    let payload = serde_json::json!({
        "translation": response.translation,
        "lines": lines,
    });
    let script = format!(
        "window.__stologyTranslateResolve&&window.__stologyTranslateResolve({},{},{});",
        serde_json::to_string(req_id).unwrap_or_else(|_| "\"\"".into()),
        payload,
        serde_json::to_string(&label).unwrap_or_else(|_| "\"\"".into()),
    );
    eval_in_world(web, frame, &script);
}

unsafe fn reject_translation(web: &NSView, frame: Option<&AnyObject>, req_id: &str, error: &str) {
    let script = format!(
        "window.__stologyTranslateReject&&window.__stologyTranslateReject({},{});",
        serde_json::to_string(req_id).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(error).unwrap_or_else(|_| "\"\"".into()),
    );
    eval_in_world(web, frame, &script);
}

fn dispatch_cancel_job(job_id: String) {
    if let Some(cancel) = TRANSLATE_CANCEL_HOOK.with(Cell::get) {
        std::thread::spawn(move || cancel(job_id));
    }
}

/// The browser's side and ratio while it is open.
pub fn placement() -> Option<(Side, f64)> {
    with(|b| b.open.then_some((b.side, b.ratio))).flatten()
}
/// What a relaunch restores.
pub fn snapshot() -> Option<Saved> {
    with(|b| b.saved())
}

/// Follow a note link without replacing a page or interpreting text as a search.
pub fn open_web_link(url: &NSURL) -> bool {
    let Some(scheme) = url.scheme() else { return false };
    if !matches!(scheme.to_string().to_ascii_lowercase().as_str(), "http" | "https")
        || url.host().is_none_or(|host| host.is_empty())
    {
        return false;
    }
    let Some(address) = url.absoluteString() else { return false };
    let address = address.to_string();
    let Some(revealed) = with(|b| unsafe {
        let revealed = !b.open;
        if revealed {
            // Choose the page before show_active so a restored tab stays unloaded.
            b.set_open(true);
        }
        if let Some(index) = b.tabs.iter().position(|tab| tab.url == address) {
            b.active = index;
        } else if b.tabs[b.active].url.is_empty() {
            b.tabs[b.active].url = address;
            b.tabs[b.active].relabel(true);
        } else {
            b.add_tab(address);
            return revealed;
        }
        b.show_active();
        b.save();
        revealed
    }) else { return false };
    if revealed {
        notify(true);
    }
    true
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
            let closed_pane = with(|b| unsafe {
                let Some(index) = b.tabs.iter().position(|tab| tab.id == id) else { return false };
                // Closing the only tab closes the browser, as a browser window
                // goes away with its last tab; it reopens on a blank tab.
                let last = b.tabs.len() == 1 && b.open;
                b.close_tab(index);
                if last {
                    b.toggle();
                }
                last
            });
            if closed_pane == Some(true) {
                notify(true);
            }
        }
        #[unsafe(method(go:))]
        fn go(&self, sender: &NSControl) {
            let input = sender.stringValue().to_string();
            with(|b| unsafe { b.navigate(&input) });
        }
        #[unsafe(method(openShortcut:))]
        fn open_shortcut(&self, sender: &NSControl) {
            let Some((_, _, url)) = SHORTCUTS.get(sender.tag() as usize) else { return };
            with(|b| unsafe { b.navigate(url) });
        }
        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.step_zoom(Some(true)) });
        }
        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.step_zoom(Some(false)) });
        }
        #[unsafe(method(zoomReset:))]
        fn zoom_reset(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.step_zoom(None) });
        }
        /// The zoom button opens the three zoom commands with their shortcuts.
        /// The menu runs after the pane is released: its commands borrow it again.
        #[unsafe(method(zoomMenu:))]
        fn zoom_menu(&self, sender: &NSView) {
            let Some(Some(zoom)) = with(|b| {
                let t = &b.tabs[b.active];
                (t.web.is_some() || t.pdf.is_some()).then_some(t.zoom)
            }) else { return };
            unsafe {
                let menu = zoom_menu(self, zoom);
                menu.popUpMenuPositioningItem_atLocation_inView(None, NSPoint::new(0., -4.), Some(sender));
            }
        }
        #[unsafe(method(goBack:))]
        fn go_back(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.go_back() });
        }
        #[unsafe(method(goForward:))]
        fn go_forward(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                if b.tabs[b.active].pdf.is_some() { return; }
                if let Some(web) = &b.tabs[b.active].web {
                    let _: Option<Retained<AnyObject>> = msg_send![&**web, goForward];
                }
            });
        }
        #[unsafe(method(translateSelection:))]
        fn translate_selection(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.on_translate_pill_click() });
        }
        #[unsafe(method(copySelection:))]
        fn copy_selection(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                if let Some(sel) = &b.selection {
                    let text = if !sel.raw_text.is_empty() { &sel.raw_text } else { &sel.text };
                    if !text.is_empty() {
                        let board = NSPasteboard::generalPasteboard();
                        board.clearContents();
                        board.setString_forType(&NSString::from_str(text), NSPasteboardTypeString);
                    }
                }
            });
        }
        #[unsafe(method(pdfViewportChanged:))]
        fn pdf_viewport_changed(&self, _note: Option<&NSNotification>) {
            with(|b| unsafe { b.on_pdf_viewport_changed() });
        }
        #[unsafe(method(pdfSelectionChanged:))]
        fn pdf_selection_changed(&self, _note: Option<&NSNotification>) {
            with(|b| unsafe { b.sync_active_pdf_selection() });
        }
        #[unsafe(method(copyPdfOverlay:))]
        fn copy_pdf_overlay(&self, sender: &NSControl) {
            let id = sender.tag();
            with(|b| unsafe {
                if let Some(pdf) = &b.tabs[b.active].pdf {
                    pdf.copy_overlay(id);
                }
            });
        }
        #[unsafe(method(closePdfOverlay:))]
        fn close_pdf_overlay(&self, sender: &NSControl) {
            let id = sender.tag();
            with(|b| unsafe {
                if let Some(pdf) = &mut b.tabs[b.active].pdf {
                    pdf.remove_overlay(id);
                }
            });
        }
        #[unsafe(method(togglePdfMode:))]
        fn toggle_pdf_mode(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe { b.toggle_pdf_mode() });
        }
        #[unsafe(method(reloadPage:))]
        fn reload_page(&self, _sender: Option<&AnyObject>) {
            with(|b| unsafe {
                let tab_id = b.tabs[b.active].id;
                b.cancel_tab_translations(tab_id);
                b.clear_loading_for_tab(tab_id);
                b.clear_selection();
                if let Some(pdf_url) = b.tabs[b.active].pdf.as_ref().map(|p| p.url.clone()) {
                    b.begin_pdf_load(tab_id, pdf_url);
                    return;
                }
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
        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            web: &AnyObject,
            navigation_response: &AnyObject,
            handler: &block2::Block<dyn Fn(isize)>,
        ) {
            unsafe {
                let is_main: bool = msg_send![navigation_response, isForMainFrame];
                let response: Retained<AnyObject> = msg_send![navigation_response, response];
                let mime: Option<Retained<NSString>> = msg_send![&response, MIMEType];
                let mime = mime.map(|m| m.to_string()).unwrap_or_default();
                let url: Option<Retained<NSURL>> = msg_send![&response, URL];
                let url = url.and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default();
                if is_main && !url.is_empty() && browser_pdf::is_pdf_mime(&mime, &url) {
                    handler.call((0isize,));
                    let web_ptr = web as *const AnyObject;
                    with(|b| {
                        if let Some(tab_id) = b.tab_id_for_main_web(web_ptr) {
                            b.begin_pdf_load(tab_id, url);
                        }
                    });
                    return;
                }
                if is_main {
                    let web_ptr = web as *const AnyObject;
                    with(|b| {
                        if let Some(tab_id) = b.tab_id_for_main_web(web_ptr) {
                            b.drop_tab_pdf(tab_id);
                        }
                    });
                }
                handler.call((1isize,));
            }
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
        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, web: &NSView, _navigation: *mut AnyObject) {
            unsafe {
                eval_in_world(web, None, TRANSLATE_SCRIPT);
                eval_in_world(web, None, &theme_js());
            }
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
                        b.tabs[index].relabel(index == b.active);
                    }
                    let page = format!(
                        "<!doctype html><meta charset=\"utf-8\"><title>페이지를 열 수 없음</title>\
                         <body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
                         background:#f8f8fc;font:15px -apple-system;color:#4b5068\">\
                         <div style=\"max-width:420px;padding:32px;text-align:center\">\
                         <h3 style=\"margin:0 0 10px;font-size:19px;color:#171826\">페이지를 열 수 없습니다</h3>\
                         <p style=\"margin:0 0 14px;line-height:1.5\">{}</p>\
                         <p style=\"margin:0;font-size:13px;color:#8a8fa8;word-break:break-all\">{}</p></div>",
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

define_class!(
    // A close button that lights a soft plate and darkens its mark while the
    // pointer is over it.
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyBrowserHoverButton"]
    #[thread_kind = MainThreadOnly]
    struct HoverButton;
    impl HoverButton {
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
            unsafe { lit(self, true) };
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            unsafe { lit(self, false) };
        }
        /// A pane hidden under the pointer never sends the exit.
        #[unsafe(method(viewDidHide))]
        fn did_hide(&self) {
            unsafe {
                let _: () = msg_send![super(self), viewDidHide];
                lit(self, false);
            }
        }
    }
);

unsafe fn lit(button: &NSButton, on: bool) {
    let fill = if on { theme::ink_muted_alpha(0.16) } else { NSColor::clearColor() };
    let _: () = msg_send![&theme::layer(button), setBackgroundColor: &*fill.CGColor()];
    button.setContentTintColor(Some(&*if on { ink() } else { quiet() }));
}

struct TabCellState {
    id: Cell<isize>,
}
define_class!(
    // A tab: it knows when the pointer is over it, and a click anywhere on it
    // that no control takes selects it.
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyBrowserTabCell"]
    #[thread_kind = MainThreadOnly]
    #[ivars = TabCellState]
    struct TabCell;
    impl TabCell {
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
            let id = self.ivars().id.get();
            with(|b| unsafe {
                b.hover = Some(id);
                b.style_tabs();
            });
        }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) {
            let id = self.ivars().id.get();
            with(|b| unsafe {
                if b.hover == Some(id) {
                    b.hover = None;
                    b.style_tabs();
                }
            });
        }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _event: &NSEvent) {
            let id = self.ivars().id.get();
            with(|b| unsafe { b.select(id) });
        }
        /// The tab's mark and spinner are part of the tab, not targets of their own.
        #[unsafe(method_id(hitTest:))]
        fn hit(&self, point: NSPoint) -> Option<Retained<NSView>> {
            unsafe {
                let hit: Option<Retained<NSView>> = msg_send![super(self), hitTest: point];
                hit.map(|hit| if hit.downcast_ref::<NSButton>().is_some() { hit } else { self.retain().into_super() })
            }
        }
    }
);

#[derive(Default)]
struct FieldState {
    /// The rounded surface drawn behind the field, and whether it is the start page's.
    pill: RefCell<Option<(Retained<NSView>, bool)>>,
}
define_class!(
    // A borderless text field on a pill; the pill shows the keyboard focus.
    #[unsafe(super(NSTextField, NSControl, NSView, NSResponder))]
    #[name = "StologyBrowserField"]
    #[thread_kind = MainThreadOnly]
    #[ivars = FieldState]
    struct Field;
    impl Field {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first(&self) -> bool {
            unsafe {
                let took: bool = msg_send![super(self), becomeFirstResponder];
                if took {
                    self.show_focus(true);
                }
                took
            }
        }
        #[unsafe(method(textDidEndEditing:))]
        fn ended(&self, note: &NSNotification) {
            unsafe {
                let _: () = msg_send![super(self), textDidEndEditing: note];
                self.show_focus(false);
            }
        }
    }
);
impl Field {
    unsafe fn show_focus(&self, focused: bool) {
        if let Some((pill, raised)) = &*self.ivars().pill.borrow() {
            pill_style(pill, focused, *raised);
        }
    }
}

/// A pill at rest and with the keyboard in its field. The address pill sits in
/// the well's color and turns to paper; the start page's is paper already.
unsafe fn pill_style(pill: &NSView, focused: bool, raised: bool) {
    let layer = theme::layer(pill);
    let fill = if focused || raised { NSColor::whiteColor() } else { well() };
    let border = if focused { theme::accent_glow(0.60) } else if raised { hairline() } else { NSColor::clearColor() };
    let _: () = msg_send![&layer, setBackgroundColor: &*fill.CGColor()];
    let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
    let _: () = msg_send![&layer, setBorderWidth: if focused { 1.5f64 } else { 0.75f64 }];
}

define_class!(
    // The pane. While the keyboard is in it, the page zoom keys are its own.
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyBrowserPanel"]
    #[thread_kind = MainThreadOnly]
    struct Panel;
    impl Panel {
        #[unsafe(method(performKeyEquivalent:))]
        fn key_equivalent(&self, event: &NSEvent) -> bool {
            unsafe {
                zoom_key(self, event) || msg_send![super(self), performKeyEquivalent: event]
            }
        }
    }
);

/// ⌘+ (or ⌘=), ⌘− and ⌘0 zoom the page of the active tab while the keyboard is
/// in the pane. A key equivalent is offered to every view in the window, so
/// with the keyboard in the note or the diagram these keys stay theirs.
unsafe fn zoom_key(panel: &NSView, event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    if !flags.contains(NSEventModifierFlags::Command)
        || flags.intersects(NSEventModifierFlags::Control | NSEventModifierFlags::Option)
        || panel.isHiddenOrHasHiddenAncestor() {
        return false;
    }
    let inside = panel.window()
        .and_then(|window| window.firstResponder())
        .and_then(|responder| responder.downcast::<NSView>().ok())
        .is_some_and(|view| view.isDescendantOf(panel));
    if !inside {
        return false;
    }
    let key = event.charactersIgnoringModifiers().map(|key| key.to_string()).unwrap_or_default();
    let larger = match key.as_str() {
        "+" | "=" => Some(true),
        "-" => Some(false),
        "0" => None,
        _ => return false,
    };
    with(|b| b.step_zoom(larger)).unwrap_or(false)
}

/// The zoom commands, each with its shortcut; a command at its end is dimmed.
unsafe fn zoom_menu(controller: &Controller, zoom: f64) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm());
    menu.setAutoenablesItems(false);
    let now = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()),
        &NSString::from_str(&format!("현재 {}", layout::zoom_label(zoom))), None, &NSString::from_str(""));
    now.setEnabled(false);
    now.setImage(symbol("magnifyingglass", &now.title(), 13.).as_deref());
    menu.addItem(&now);
    menu.addItem(&NSMenuItem::separatorItem(mtm()));
    let levels = layout::ZOOM_LEVELS;
    for (title, icon, action, key, enabled) in [
        ("확대", "plus.magnifyingglass", sel!(zoomIn:), "+", zoom < levels[levels.len() - 1] - 0.001),
        ("축소", "minus.magnifyingglass", sel!(zoomOut:), "-", zoom > levels[0] + 0.001),
        ("원래 크기", "1.magnifyingglass", sel!(zoomReset:), "0", (zoom - 1.).abs() > 0.001),
    ] {
        let label = NSString::from_str(title);
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm()),
            &label, Some(action), &NSString::from_str(key));
        item.setImage(symbol(icon, &label, 13.).as_deref());
        item.setTarget(Some(controller));
        item.setEnabled(enabled);
        menu.addItem(&item);
    }
    crate::menu_icons::inline(&menu);
    menu
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

unsafe fn symbol(name: &str, label: &NSString, size: f64) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(label))?;
    image.imageWithSymbolConfiguration(&NSImageSymbolConfiguration::configurationWithPointSize_weight(size, 0.))
}

unsafe fn icon_button(controller: &Controller, name: &str, size: f64, label: &str, id: &str, action: Sel) -> Retained<NSButton> {
    let button = NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(controller), Some(action), mtm());
    dress(button, name, size, label, id)
}

/// An icon button that answers the pointer; see `HoverButton`.
unsafe fn hover_button(controller: &Controller, name: &str, size: f64, label: &str, id: &str, action: Sel, radius: f64) -> Retained<NSButton> {
    let button: Retained<HoverButton> = msg_send![<HoverButton as objc2::ClassType>::class(),
        buttonWithTitle: &*NSString::from_str(""), target: controller, action: action];
    let button = dress(button.into_super(), name, size, label, id);
    let _: () = msg_send![&theme::layer(&button), setCornerRadius: radius];
    button
}

unsafe fn dress(button: Retained<NSButton>, name: &str, size: f64, label: &str, id: &str) -> Retained<NSButton> {
    let label = NSString::from_str(label);
    button.setBordered(false);
    button.setImage(symbol(name, &label, size).as_deref());
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    button.setContentTintColor(Some(&quiet()));
    button.setAccessibilityLabel(Some(&label));
    button.setToolTip(Some(&label));
    button.setIdentifier(Some(&NSString::from_str(id)));
    button
}

/// A small decorative symbol in the quiet ink.
unsafe fn symbol_view(name: &str, size: f64) -> Retained<NSImageView> {
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm()), rect(0., 0., 16., 16.));
    view.setImage(symbol(name, &NSString::from_str(""), size).as_deref());
    view.setContentTintColor(Some(&quiet()));
    let _: () = msg_send![&view, setAccessibilityElement: false];
    view
}

unsafe fn text(string: &str, font: &NSFont, color: &NSColor) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(string), mtm());
    label.setFont(Some(font));
    label.setTextColor(Some(color));
    label.setAlignment(NSTextAlignment::Center);
    if let Some(cell) = label.cell() {
        cell.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    label
}

/// A borderless field that draws nothing of its own; `pill` shows its focus.
unsafe fn field(controller: &Controller, pill: &NSView, raised: bool, size: f64, id: &str) -> Retained<Field> {
    let field: Retained<Field> = msg_send![
        super(Field::alloc(mtm()).set_ivars(FieldState::default())), initWithFrame: rect(0., 0., 100., 20.)];
    *field.ivars().pill.borrow_mut() = Some((pill.retain(), raised));
    field.setPlaceholderString(Some(&NSString::from_str("검색어 또는 주소 입력")));
    field.setBezeled(false);
    field.setBordered(false);
    field.setDrawsBackground(false);
    field.setFocusRingType(NSFocusRingType::None);
    field.setFont(Some(&font::regular(size)));
    field.setTextColor(Some(&ink()));
    field.setTarget(Some(controller));
    field.setAction(Some(sel!(go:)));
    field.setIdentifier(Some(&NSString::from_str(id)));
    field.setAccessibilityLabel(Some(&NSString::from_str("주소 또는 검색어")));
    if let Some(cell) = field.cell() {
        cell.setUsesSingleLineMode(true);
        cell.setScrollable(true);
    }
    field
}

unsafe fn pill(radius: f64, raised: bool) -> Retained<NSView> {
    let view = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., BAR_ROW));
    let layer = theme::layer(&view);
    let _: () = msg_send![&layer, setCornerRadius: radius];
    let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
    pill_style(&view, false, raised);
    let _: () = msg_send![&view, setAccessibilityElement: false];
    view
}

/// The title of a tab in the tab's own ink; the button's title stays the plain text.
unsafe fn tab_title(button: &NSButton, title: &str, active: bool, hovered: bool) {
    let font = font::weighted(12., if active { 0.12 } else { 0. });
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let title = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(), &NSString::from_str(title));
    let range = NSRange::new(0, title.length());
    let color = if active || hovered { ink() } else { quiet() };
    title.addAttribute_value_range(NSForegroundColorAttributeName, &color, range);
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    title.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
    button.setAttributedTitle(&title);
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

unsafe fn make_tab(controller: &Controller, id: isize, saved: SavedTab) -> Tab {
    let cell: Retained<TabCell> = msg_send![
        super(TabCell::alloc(mtm()).set_ivars(TabCellState { id: Cell::new(id) })),
        initWithFrame: rect(0., 0., TAB_MAX, TAB_HEIGHT)];
    let plate = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., TAB_MAX, TAB_HEIGHT));
    let _: () = msg_send![&theme::layer(&plate), setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![&plate, setAccessibilityElement: false];
    let edge = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 1., TAB_HEIGHT - 16.));
    let _: () = msg_send![&theme::layer(&edge), setBackgroundColor: &*theme::color(0.62, 0.64, 0.74, 0.45).CGColor()];
    let _: () = msg_send![&edge, setAccessibilityElement: false];
    let icon = symbol_view("globe", 11.5);
    let spinner = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm()), rect(0., 0., 12., 12.));
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(NSControlSize::Mini);
    spinner.setDisplayedWhenStopped(false);
    let label = NSButton::buttonWithTitle_target_action(
        &NSString::from_str(""), Some(controller), Some(sel!(selectTab:)), mtm());
    label.setBordered(false);
    label.setAlignment(NSTextAlignment::Left);
    if let Some(cell) = label.cell() {
        cell.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    }
    label.setTag(id);
    label.setIdentifier(Some(&NSString::from_str("browser-tab")));
    let close = hover_button(controller, "xmark", 8.5, "탭 닫기", "browser-tab-close", sel!(closeTab:), 5.);
    close.setTag(id);
    for view in [&*plate as &NSView, &edge, &icon, &spinner, &label, &close] {
        cell.addSubview(view);
    }
    let tab = Tab {
        id,
        url: saved.url,
        title: saved.title,
        web: None,
        pdf: None,
        zoom: layout::clamp_zoom(saved.zoom),
        loading: false,
        cell,
        plate,
        edge,
        icon,
        spinner,
        label,
        close,
    };
    tab.relabel(false);
    tab
}

impl Tab {
    /// The tab's name in its ink, with the whole title and address as its tip.
    unsafe fn relabel(&self, active: bool) {
        let name = layout::tab_label(&self.title, &self.url);
        self.label.setTitle(&NSString::from_str(&name));
        tab_title(&self.label, &name, active, false);
        let tip = if self.url.is_empty() { name } else { format!("{name}\n{}", self.url) };
        self.label.setToolTip(Some(&NSString::from_str(&tip)));
        self.show_state();
    }
    /// The leading mark: a spinner while the page loads, else what the tab holds.
    /// A narrow tab gives the room to its name.
    unsafe fn show_state(&self) {
        let narrow = self.cell.frame().size.width < TAB_ICON_FROM;
        let name = if self.url.is_empty() {
            "magnifyingglass"
        } else if self.pdf.is_some() {
            "doc.richtext"
        } else {
            "globe"
        };
        self.icon.setImage(symbol(name, &NSString::from_str(""), 11.5).as_deref());
        self.icon.setHidden(narrow || self.loading);
        self.spinner.setHidden(narrow || !self.loading);
        if self.loading && !narrow {
            self.spinner.startAnimation(None);
        } else {
            self.spinner.stopAnimation(None);
        }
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
                .map(|tab| SavedTab { url: tab.url.clone(), title: tab.title.clone(), zoom: tab.zoom })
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
        theme::disable_writing_tools(&configuration);
        let allocated: Allocated<AnyObject> = msg_send![AnyClass::get(c"WKUserScript").expect("system WebKit"), alloc];
        // Injection time 0 is document start; every frame gets it.
        let script: Retained<AnyObject> = msg_send![allocated,
            initWithSource: &*NSString::from_str(HIDE_SCROLL_BARS), injectionTime: 0isize, forMainFrameOnly: false];
        let content: Retained<AnyObject> = msg_send![&configuration, userContentController];
        let _: () = msg_send![&content, addUserScript: &*script];
        let world = translate_world();
        let translate_alloc: Allocated<AnyObject> = msg_send![AnyClass::get(c"WKUserScript").expect("system WebKit"), alloc];
        // Isolated client world, document start, all frames (main + iframes).
        let translate_script: Retained<AnyObject> = msg_send![translate_alloc,
            initWithSource: &*NSString::from_str(TRANSLATE_SCRIPT),
            injectionTime: 0isize,
            forMainFrameOnly: false,
            inContentWorld: &*world];
        let _: () = msg_send![&content, addUserScript: &*translate_script];
        let theme_alloc: Allocated<AnyObject> = msg_send![AnyClass::get(c"WKUserScript").expect("system WebKit"), alloc];
        let theme_script: Retained<AnyObject> = msg_send![theme_alloc,
            initWithSource: &*NSString::from_str(&theme_js()),
            injectionTime: 0isize,
            forMainFrameOnly: false,
            inContentWorld: &*world];
        let _: () = msg_send![&content, addUserScript: &*theme_script];
        TRANSLATE_HANDLER.with(|handler| {
            let _: () = msg_send![
                &content,
                addScriptMessageHandler: &**handler,
                contentWorld: &*world,
                name: &*NSString::from_str(TRANSLATE_HANDLER_NAME)
            ];
        });
        let allocated: Allocated<NSView> = msg_send![browser_web_view_class(), alloc];
        let web: Retained<NSView> = msg_send![allocated, initWithFrame: self.page.bounds(), configuration: &*configuration];
        web.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        let _: () = msg_send![&web, setUIDelegate: &*self.controller];
        let _: () = msg_send![&web, setNavigationDelegate: &*self.controller];
        let _: () = msg_send![&web, setAllowsBackForwardNavigationGestures: true];
        let _: () = msg_send![&web, setAllowsMagnification: true];
        let _: () = msg_send![&web, setAllowsLinkPreview: false];
        web
    }
    /// Puts the active tab's page or the start page, its address, its zoom and
    /// the tab highlight on screen.
    unsafe fn show_active(&mut self) {
        if self.open
            && self.tabs[self.active].web.is_none()
            && self.tabs[self.active].pdf.is_none()
            && !self.tabs[self.active].url.is_empty()
        {
            let web = self.make_web();
            load(&web, &self.tabs[self.active].url);
            self.tabs[self.active].web = Some(web);
        }
        let active_view: Option<Retained<NSView>> = {
            let tab = &self.tabs[self.active];
            tab.pdf
                .as_ref()
                .map(|p| p.active_view().retain())
                .or_else(|| tab.web.clone())
        };
        for shown in self.page.subviews().iter() {
            if !active_view.as_ref().is_some_and(|v| Retained::as_ptr(v) == Retained::as_ptr(&shown)) {
                shown.removeFromSuperview();
            }
        }
        if let Some(view) = active_view.as_ref().filter(|v| v.superview().is_none()) {
            view.setFrame(self.page.bounds());
            self.page.addSubview(view);
        }
        let tab_zoom = self.tabs[self.active].zoom;
        let is_pdf_original = self.tabs[self.active].pdf.as_ref().is_some_and(|p| p.is_original());
        if is_pdf_original {
            if let Some(pdf) = &mut self.tabs[self.active].pdf {
                pdf.apply_zoom(tab_zoom);
            }
        } else if let Some(web) = self.active_web_for_tab(&self.tabs[self.active]) {
            let shown: f64 = msg_send![web, pageZoom];
            if (shown - tab_zoom).abs() > 0.001 {
                let _: () = msg_send![web, setPageZoom: tab_zoom];
            }
        }
        if let Some(view) = &active_view {
            // The keyboard does not stay in a start page that is no longer shown.
            if let Some(window) = self.panel.window() {
                let inside = window.firstResponder()
                    .and_then(|responder| responder.downcast::<NSView>().ok())
                    .is_some_and(|v| v.isDescendantOf(&self.start.view));
                if inside {
                    window.makeFirstResponder(Some(view));
                }
            }
        } else {
            self.start.field.setStringValue(&NSString::from_str(""));
        }
        let tab = &self.tabs[self.active];
        self.start.view.setHidden(active_view.is_some());
        self.address.setStringValue(&NSString::from_str(&tab.url));
        self.style_tabs();
        tab.cell.scrollRectToVisible(tab.cell.bounds());
        self.sync_navigation();
        self.layout_bar();
        self.sync_progress();
        self.sync_translate_pill();
    }
    unsafe fn teardown_web(web: &NSView) {
        let configuration: Retained<AnyObject> = msg_send![web, configuration];
        let content: Retained<AnyObject> = msg_send![&configuration, userContentController];
        let world = translate_world();
        let _: () = msg_send![
            &content,
            removeScriptMessageHandlerForName: &*NSString::from_str(TRANSLATE_HANDLER_NAME),
            contentWorld: &*world
        ];
        web.removeFromSuperview();
    }
    unsafe fn teardown_pdf(&self, pdf: &PdfTab) {
        if let Some(rw) = &pdf.reader_web {
            Self::teardown_web(rw);
        }
        pdf.detach_observers(&self.controller);
        pdf.view.removeFromSuperview();
    }
    unsafe fn toggle_pdf_mode(&mut self) {
        let Some(pdf) = &mut self.tabs[self.active].pdf else { return };
        if !pdf.has_reader {
            return;
        }
        pdf.mode = match pdf.mode {
            PdfViewMode::Reader => PdfViewMode::Original,
            PdfViewMode::Original => PdfViewMode::Reader,
        };
        let tab_id = self.tabs[self.active].id;
        if self.selection.as_ref().is_some_and(|s| s.tab_id == tab_id) {
            self.selection = None;
        }
        self.show_active();
    }
    fn cancel_pdf_loads_for_tab(&mut self, tab_id: isize) {
        self.pdf_loads.retain(|p| {
            if p.tab_id == tab_id {
                p.cancel.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        self.pdf_load_gen += 1;
        self.tab_pdf_gen.insert(tab_id, self.pdf_load_gen);
    }
    unsafe fn begin_pdf_load(&mut self, tab_id: isize, url: String) {
        self.cancel_pdf_loads_for_tab(tab_id);
        let generation = self.tab_pdf_gen.get(&tab_id).copied().unwrap_or(self.pdf_load_gen);
        self.cancel_tab_translations(tab_id);
        self.clear_loading_for_tab(tab_id);
        if self.selection.as_ref().is_some_and(|s| s.tab_id == tab_id) {
            self.clear_selection();
        }
        let Some(index) = self.tabs.iter().position(|t| t.id == tab_id) else { return };
        self.tabs[index].url = url.clone();
        self.tabs[index].title = browser_pdf::filename_from_url(&url);
        self.tabs[index].loading = true;
        self.tabs[index].relabel(index == self.active);
        if index == self.active && self.address.currentEditor().is_none() {
            self.address.setStringValue(&NSString::from_str(&url));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let ua = format!("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) {USER_AGENT_SUFFIX}");
        browser_pdf::fetch_and_prepare_pdf(tab_id, generation, Arc::clone(&cancel), &url, &ua, tx);
        self.pdf_loads.push(PendingPdfLoad { tab_id, generation, url, cancel, rx });
        if self.open {
            self.sync_progress();
        }
    }
    unsafe fn show_pdf_error(&mut self, index: usize, url: &str, reason: &str) {
        let tab_id = self.tabs[index].id;
        self.drop_tab_pdf(tab_id);
        if self.tabs[index].web.is_none() {
            self.tabs[index].web = Some(self.make_web());
        }
        self.tabs[index].url = url.to_owned();
        self.tabs[index].loading = false;
        self.tabs[index].relabel(index == self.active);
        let page = format!(
            "<!doctype html><meta charset=\"utf-8\"><title>PDF를 열 수 없음</title>\
             <body style=\"margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;\
             background:#f8f8fc;font:15px -apple-system;color:#4b5068\">\
             <div style=\"max-width:420px;padding:32px;text-align:center\">\
             <h3 style=\"margin:0 0 10px;font-size:19px;color:#171826\">PDF를 열 수 없습니다</h3>\
             <p style=\"margin:0 0 14px;line-height:1.5\">{}</p>\
             <p style=\"margin:0;font-size:13px;color:#8a8fa8;word-break:break-all\">{}</p></div>",
            escape(reason),
            escape(url)
        );
        if let Some(web) = &self.tabs[index].web {
            let _: Option<Retained<AnyObject>> = msg_send![&**web,
                loadHTMLString: &*NSString::from_str(&page), baseURL: std::ptr::null::<NSURL>()];
        }
        if index == self.active {
            let typed = self.address.currentEditor().is_some().then(|| self.address.stringValue());
            self.show_active();
            if let Some(typed) = typed {
                self.address.setStringValue(&typed);
            }
        }
        self.save();
    }
    unsafe fn poll_pdf_loads(&mut self) {
        let mut still_loading = Vec::with_capacity(self.pdf_loads.len());
        let mut finished = Vec::new();
        for pending in self.pdf_loads.drain(..) {
            match pending.rx.try_recv() {
                Ok((tab_id, generation, result)) => {
                    if !pending.cancel.load(Ordering::Acquire) {
                        finished.push((tab_id, generation, pending.url, result));
                    }
                }
                Err(TryRecvError::Empty) => still_loading.push(pending),
                Err(TryRecvError::Disconnected) => {
                    if !pending.cancel.load(Ordering::Acquire) {
                        finished.push((
                            pending.tab_id,
                            pending.generation,
                            pending.url,
                            Err("PDF 불러오기가 중단되었습니다.".into()),
                        ));
                    }
                }
            }
        }
        self.pdf_loads = still_loading;
        for (tab_id, generation, url, result) in finished {
            if self.tab_pdf_gen.get(&tab_id).copied() != Some(generation) {
                continue;
            }
            let Some(index) = self.tabs.iter().position(|t| t.id == tab_id) else { continue };
            match result {
                Ok(prepared) => {
                    let pdf_result = PdfTab::from_prepared(
                        prepared,
                        self.page.bounds(),
                        &self.controller,
                        |html| {
                            let w = self.make_web();
                            let _: Option<Retained<AnyObject>> = msg_send![
                                &*w,
                                loadHTMLString: &*NSString::from_str(html),
                                baseURL: std::ptr::null::<NSURL>()
                            ];
                            w
                        },
                    );
                    match pdf_result {
                        Ok(pdf) => {
                            if let Some(old) = self.tabs[index].pdf.take() {
                                self.teardown_pdf(&old);
                            }
                            self.tabs[index].url = pdf.url.clone();
                            self.tabs[index].title = pdf.title.clone();
                            self.tabs[index].loading = false;
                            self.tabs[index].pdf = Some(pdf);
                            self.tabs[index].relabel(index == self.active);
                            if index == self.active {
                                let typed = self.address.currentEditor().is_some().then(|| self.address.stringValue());
                                self.show_active();
                                if let Some(typed) = typed {
                                    self.address.setStringValue(&typed);
                                }
                            }
                            self.save();
                        }
                        Err(reason) => self.show_pdf_error(index, &url, &reason),
                    }
                }
                Err(reason) => self.show_pdf_error(index, &url, &reason),
            }
        }
    }
    unsafe fn drop_tab_pdf(&mut self, tab_id: isize) {
        self.cancel_pdf_loads_for_tab(tab_id);
        let old = self.tabs.iter_mut().find(|t| t.id == tab_id).and_then(|t| t.pdf.take());
        if let Some(pdf) = old {
            self.teardown_pdf(&pdf);
        }
    }
    unsafe fn go_back(&mut self) {
        let tab_id = self.tabs[self.active].id;
        if self.tabs[self.active].pdf.is_some() {
            self.cancel_tab_translations(tab_id);
            self.clear_loading_for_tab(tab_id);
            self.clear_selection();
            self.drop_tab_pdf(tab_id);
            let restored = self.tabs[self.active].web.as_ref().map(|web| {
                let url = web_url(web);
                let title: Option<Retained<NSString>> = msg_send![&**web, title];
                (url, title.map(|t| t.to_string()).unwrap_or_default())
            });
            if let Some((url, title)) = restored {
                if !url.is_empty() && url != "about:blank" {
                    self.tabs[self.active].url = url;
                }
                self.tabs[self.active].title = title;
            }
            self.tabs[self.active].relabel(true);
            self.show_active();
            self.save();
            return;
        }
        if let Some(web) = &self.tabs[self.active].web {
            let _: Option<Retained<AnyObject>> = msg_send![&**web, goBack];
        }
    }
    unsafe fn sync_pdf_selection_for_view(&mut self, pdf_ptr: *const AnyObject) {
        let Some(tab_id) = self.tab_id_for_pdf(pdf_ptr) else { return };
        self.sync_pdf_selection_for_tab(tab_id);
    }
    unsafe fn sync_active_pdf_selection(&mut self) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        if tab.pdf.as_ref().is_some_and(|p| p.is_original()) {
            let tab_id = tab.id;
            self.sync_pdf_selection_for_tab(tab_id);
        }
    }
    unsafe fn sync_pdf_selection_for_tab(&mut self, tab_id: isize) {
        let info = self.tabs.iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.pdf.as_ref())
            .filter(|pdf| pdf.is_original())
            .and_then(|pdf| pdf.current_selection());
        let Some(info) = info else {
            if self.selection.as_ref().is_some_and(|s| s.tab_id == tab_id && s.from_pdf) {
                self.clear_selection();
            }
            return;
        };
        let bounds = self.page.bounds();
        let r = info.end_line_view_rect;
        let visible = r.size.width > 0.
            && r.size.height > 0.
            && r.origin.y + r.size.height >= 0.
            && r.origin.y <= bounds.size.height
            && r.origin.x + r.size.width >= 0.
            && r.origin.x <= bounds.size.width;
        let sel_rect = visible.then(|| SelectionRect {
            top: bounds.size.height - (r.origin.y + r.size.height),
            right: r.origin.x + r.size.width,
            bottom: bounds.size.height - r.origin.y,
        });
        self.selection = Some(ActiveSelection {
            tab_id,
            frame: None,
            pdf_anchor: Some((info.page_index, info.page_bounds)),
            from_pdf: true,
            text: info.text,
            raw_text: info.raw_text,
            has_english: info.has_english,
            rect: sel_rect,
        });
        self.sync_translate_pill();
    }
    unsafe fn on_pdf_viewport_changed(&mut self) {
        if let Some(pdf) = self.tabs.get(self.active).and_then(|t| t.pdf.as_ref()).filter(|p| p.is_original()) {
            pdf.layout_overlays();
            self.sync_active_pdf_selection();
        }
    }
    unsafe fn clear_selection(&mut self) {
        self.selection = None;
        self.sync_translate_pill();
    }
    unsafe fn clear_loading_for_tab(&mut self, tab_id: isize) {
        if self.loading_pill.as_ref().is_some_and(|lp| lp.tab_id == tab_id) {
            self.loading_pill = None;
        }
    }
    unsafe fn sync_translate_pill(&self) {
        let Some(active_tab) = self.tabs.get(self.active) else {
            self.translate_pill.hide();
            return;
        };
        if !self.open || (active_tab.web.is_none() && active_tab.pdf.is_none()) {
            self.translate_pill.hide();
            return;
        }
        let active_is_original_pdf = active_tab.pdf.as_ref().is_some_and(|p| p.is_original());
        let (box_rect, loading, from_pdf) = if let Some(lp) = self
            .loading_pill
            .as_ref()
            .filter(|lp| lp.tab_id == active_tab.id && lp.from_pdf == active_is_original_pdf)
        {
            (lp.rect, true, lp.from_pdf)
        } else if let Some(sel) = self
            .selection
            .as_ref()
            .filter(|s| s.has_english && s.tab_id == active_tab.id && s.from_pdf == active_is_original_pdf)
        {
            let Some(r) = sel.rect else {
                self.translate_pill.hide();
                return;
            };
            (r, false, sel.from_pdf)
        } else {
            self.translate_pill.hide();
            return;
        };
        let pill_w = self.translate_pill.configure(loading);
        let page = self.page.frame();
        if page.size.width < pill_w + 16. || page.size.height < TRANSLATE_PILL_HEIGHT + 16. {
            self.translate_pill.hide();
            return;
        }
        let zoom = if from_pdf { 1.0 } else { active_tab.zoom.max(0.25) };
        let min_x = page.origin.x + 8.;
        let max_x = (page.origin.x + page.size.width - pill_w - 8.).max(min_x);
        let x = (page.origin.x + box_rect.right * zoom - pill_w).clamp(min_x, max_x);
        let min_y = page.origin.y + 8.;
        let max_y = (page.origin.y + page.size.height - TRANSLATE_PILL_HEIGHT - 8.).max(min_y);
        let mut y = page.origin.y + page.size.height - box_rect.bottom * zoom - TRANSLATE_PILL_HEIGHT - 8.;
        if y < min_y {
            y = page.origin.y + page.size.height - box_rect.top * zoom + 8.;
        }
        y = y.clamp(min_y, max_y);
        self.translate_pill.show_at(rect(x.round(), y.round(), pill_w, TRANSLATE_PILL_HEIGHT));
    }
    unsafe fn on_translate_pill_click(&mut self) {
        let active_tab_id = self.tabs[self.active].id;
        if let Some(lp) = self.loading_pill.as_ref().filter(|lp| lp.tab_id == active_tab_id) {
            let tab_id = lp.tab_id;
            let req_id = lp.req_id.clone();
            self.loading_pill = None;
            if let Some(id) = req_id {
                self.cancel_translation(tab_id, &id);
            } else {
                self.cancel_tab_translations(tab_id);
            }
            self.sync_translate_pill();
            return;
        }
        self.trigger_selection_translation();
    }
    unsafe fn trigger_selection_translation(&mut self) {
        let Some(sel) = self.selection.take() else { return };
        if sel.from_pdf {
            let Some(anchor) = sel.pdf_anchor else { return };
            let req_id = format!("pdf-{}", new_uuid_v4());
            let job_id = new_uuid_v4();
            if let Some(r) = sel.rect {
                self.loading_pill = Some(LoadingPill {
                    tab_id: sel.tab_id,
                    rect: r,
                    from_pdf: true,
                    req_id: Some(req_id.clone()),
                });
            }
            self.sync_translate_pill();
            let Some(hook) = TRANSLATE_HOOK.with(Cell::get) else {
                self.loading_pill = None;
                self.sync_translate_pill();
                if let Some(pdf) = self.tabs.iter_mut().find(|t| t.id == sel.tab_id).and_then(|t| t.pdf.as_mut()) {
                    pdf.add_overlay(
                        &self.controller,
                        anchor.0,
                        anchor.1,
                        Vec::new(),
                        String::new(),
                        Some("번역 기능이 연결되어 있지 않아요".into()),
                    );
                }
                return;
            };
            let (page_title, page_url) = self.tabs.iter()
                .find(|t| t.id == sel.tab_id)
                .map(|t| (t.title.clone(), t.url.clone()))
                .unwrap_or_default();
            let req = TranslateRequest {
                job_id: job_id.clone(),
                text: sel.text,
                page_title,
                page_url,
            };
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(hook(req));
            });
            self.translations.push(PendingTranslation {
                tab_id: sel.tab_id,
                req_id,
                job_id,
                frame: None,
                pdf_anchor: Some(anchor),
                rx,
            });
            return;
        }
        if let Some(r) = sel.rect {
            self.loading_pill = Some(LoadingPill {
                tab_id: sel.tab_id,
                rect: r,
                from_pdf: false,
                req_id: None,
            });
        }
        self.sync_translate_pill();
        let Some(web) = self.tabs.iter().find(|t| t.id == sel.tab_id).and_then(|t| self.active_web_for_tab(t)) else {
            self.loading_pill = None;
            self.sync_translate_pill();
            return;
        };
        eval_in_world(
            web,
            sel.frame.as_deref(),
            "window.__stologyTranslateStart&&window.__stologyTranslateStart();",
        );
    }
    unsafe fn sync_navigation(&self) {
        let tab = &self.tabs[self.active];
        let back: bool = if tab.pdf.is_some() {
            tab.web.as_ref().is_some_and(|w| {
                let u = web_url(w);
                !u.is_empty() && u != "about:blank"
            })
        } else {
            tab.web.as_deref().is_some_and(|web| msg_send![web, canGoBack])
        };
        let forward: bool = tab.pdf.is_none()
            && tab.web.as_deref().is_some_and(|web| msg_send![web, canGoForward]);
        self.back.setEnabled(back);
        self.forward.setEnabled(forward);
        self.reload.setEnabled(tab.web.is_some() || tab.pdf.is_some());
    }
    /// How far the active page has loaded, as a line under the address row.
    unsafe fn sync_progress(&self) {
        let tab = &self.tabs[self.active];
        let pdf_fetching = self.pdf_loads.iter().any(|p| p.tab_id == tab.id);
        let loaded: f64 = if self.open && tab.loading {
            if pdf_fetching {
                0.45
            } else if let Some(web) = &tab.web {
                msg_send![&**web, estimatedProgress]
            } else {
                0.
            }
        } else {
            0.
        };
        let page = self.page.frame();
        let width = (page.size.width * loaded.clamp(0.08, 1.)).round();
        let frame = rect(page.origin.x, page.size.height - 1., width, 2.);
        let showing = self.open && tab.loading && (tab.web.is_some() || tab.pdf.is_some() || pdf_fetching);
        // The line grows smoothly and starts over at once.
        let grows = showing && !self.progress.isHidden() && width > self.progress.frame().size.width;
        self.progress.setHidden(!showing);
        theme::position_view(&self.progress, frame, grows);
    }
    /// One level in or out, or back to the page's own size. The pane takes the
    /// command even with nothing to zoom, so the keys never fall through to a beep.
    unsafe fn step_zoom(&mut self, larger: Option<bool>) -> bool {
        let tab = &mut self.tabs[self.active];
        if tab.pdf.is_none() && tab.web.is_none() {
            return true;
        }
        let zoom = larger.map_or(1., |larger| layout::zoom_step(tab.zoom, larger));
        if (zoom - tab.zoom).abs() > 0.0001 {
            tab.zoom = zoom;
            if let Some(pdf) = &mut tab.pdf {
                if pdf.is_original() {
                    pdf.apply_zoom(zoom);
                } else if let Some(rw) = &pdf.reader_web {
                    let _: () = msg_send![&**rw, setPageZoom: zoom];
                }
            } else if let Some(web) = &tab.web {
                let _: () = msg_send![&**web, setPageZoom: zoom];
            }
            self.layout_bar();
            self.sync_active_pdf_selection();
            self.save();
        }
        true
    }
    unsafe fn select(&mut self, id: isize) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            self.active = index;
            self.show_active();
            self.save();
        }
    }
    unsafe fn add_tab(&mut self, url: String) {
        let blank = url.is_empty();
        let tab = make_tab(&self.controller, self.next_id, SavedTab { url, ..SavedTab::default() });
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
    fn active_web_for_tab<'a>(&self, tab: &'a Tab) -> Option<&'a NSView> {
        if let Some(pdf) = &tab.pdf {
            if !pdf.is_original() {
                return pdf.reader_web.as_deref();
            }
            return None;
        }
        tab.web.as_deref()
    }
    fn tab_id_for_main_web(&self, web_ptr: *const AnyObject) -> Option<isize> {
        self.tabs.iter().find_map(|tab| {
            tab.web
                .as_ref()
                .is_some_and(|own| Retained::as_ptr(own) as *const AnyObject == web_ptr)
                .then_some(tab.id)
        })
    }
    fn tab_id_for_web(&self, web_ptr: *const AnyObject) -> Option<isize> {
        self.tabs.iter().find_map(|tab| {
            let matches_main = tab.web
                .as_ref()
                .is_some_and(|own| Retained::as_ptr(own) as *const AnyObject == web_ptr);
            let matches_reader = tab.pdf
                .as_ref()
                .and_then(|pdf| pdf.reader_web.as_ref())
                .is_some_and(|own| Retained::as_ptr(own) as *const AnyObject == web_ptr);
            (matches_main || matches_reader).then_some(tab.id)
        })
    }
    fn web_view_for_ptr(&self, web_ptr: *const AnyObject) -> Option<&NSView> {
        for tab in &self.tabs {
            if let Some(w) = &tab.web {
                if Retained::as_ptr(w) as *const AnyObject == web_ptr {
                    return Some(w);
                }
            }
            if let Some(rw) = tab.pdf.as_ref().and_then(|p| p.reader_web.as_ref()) {
                if Retained::as_ptr(rw) as *const AnyObject == web_ptr {
                    return Some(rw);
                }
            }
        }
        None
    }
    fn tab_id_for_pdf(&self, pdf_ptr: *const AnyObject) -> Option<isize> {
        self.tabs.iter().find_map(|tab| {
            tab.pdf
                .as_ref()
                .is_some_and(|pdf| Retained::as_ptr(&pdf.view) as *const AnyObject == pdf_ptr)
                .then_some(tab.id)
        })
    }
    fn cancel_translation(&mut self, tab_id: isize, req_id: &str) {
        if let Some(pos) = self.translations.iter().position(|p| p.tab_id == tab_id && p.req_id == req_id) {
            let pending = self.translations.remove(pos);
            dispatch_cancel_job(pending.job_id);
        }
    }
    fn cancel_tab_translations(&mut self, tab_id: isize) {
        let mut kept = Vec::with_capacity(self.translations.len());
        for pending in self.translations.drain(..) {
            if pending.tab_id == tab_id {
                dispatch_cancel_job(pending.job_id);
            } else {
                kept.push(pending);
            }
        }
        self.translations = kept;
    }
    unsafe fn poll_translations(&mut self) {
        let mut still_running = Vec::with_capacity(self.translations.len());
        let mut completed = Vec::new();
        for pending in self.translations.drain(..) {
            match pending.rx.try_recv() {
                Ok(result) => completed.push((pending.tab_id, pending.frame, pending.pdf_anchor, pending.req_id, result)),
                Err(TryRecvError::Empty) => still_running.push(pending),
                Err(TryRecvError::Disconnected) => {
                    completed.push((
                        pending.tab_id,
                        pending.frame,
                        pending.pdf_anchor,
                        pending.req_id,
                        Err("번역 작업이 중단되었어요".into()),
                    ));
                }
            }
        }
        self.translations = still_running;
        let had_completed = !completed.is_empty();
        for (tab_id, frame, pdf_anchor, req_id, result) in completed {
            if self.loading_pill.as_ref().is_some_and(|lp| {
                lp.tab_id == tab_id && lp.req_id.as_deref().is_none_or(|id| id == req_id)
            }) {
                self.loading_pill = None;
            }
            if let Some((page_index, page_bounds)) = pdf_anchor {
                let controller = self.controller.clone();
                if let Some(pdf) = self.tabs.iter_mut().find(|t| t.id == tab_id).and_then(|t| t.pdf.as_mut()) {
                    match result {
                        Ok(response) => {
                            let lines: Vec<(String, String)> = response
                                .lines
                                .into_iter()
                                .map(|l| (l.source, l.translation))
                                .collect();
                            pdf.add_overlay(&controller, page_index, page_bounds, lines, response.translation, None);
                        }
                        Err(error) => {
                            pdf.add_overlay(&controller, page_index, page_bounds, Vec::new(), String::new(), Some(error));
                        }
                    }
                }
                continue;
            }
            let Some(web) = self.tabs.iter().find(|t| t.id == tab_id).and_then(|t| {
                t.pdf.as_ref().and_then(|p| p.reader_web.as_deref()).or(t.web.as_deref())
            }) else {
                continue;
            };
            match result {
                Ok(response) => resolve_translation(web, frame.as_deref(), &req_id, &response),
                Err(error) => reject_translation(web, frame.as_deref(), &req_id, &error),
            }
        }
        if had_completed {
            self.sync_translate_pill();
        }
    }
    unsafe fn close_tab(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        self.cancel_pdf_loads_for_tab(tab.id);
        self.tab_pdf_gen.remove(&tab.id);
        self.cancel_tab_translations(tab.id);
        self.clear_loading_for_tab(tab.id);
        if self.selection.as_ref().is_some_and(|s| s.tab_id == tab.id) {
            self.selection = None;
        }
        tab.cell.removeFromSuperview();
        if let Some(pdf) = &tab.pdf {
            self.teardown_pdf(pdf);
        }
        if let Some(web) = &tab.web {
            Self::teardown_web(web);
        }
        if self.tabs.is_empty() {
            // The pane always has a tab to type an address into.
            let blank = make_tab(&self.controller, self.next_id, SavedTab::default());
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
        let tab_id = self.tabs[self.active].id;
        self.drop_tab_pdf(tab_id);
        self.cancel_tab_translations(tab_id);
        self.clear_loading_for_tab(tab_id);
        self.clear_selection();
        self.tabs[self.active].url = url;
        self.tabs[self.active].relabel(true);
        if let Some(web) = &self.tabs[self.active].web {
            load(web, &self.tabs[self.active].url);
        }
        self.show_active();
        if let (Some(window), Some(web)) = (self.panel.window(), &self.tabs[self.active].web) {
            window.makeFirstResponder(Some(web));
        }
        self.save();
    }
    unsafe fn set_open(&mut self, open: bool) {
        self.open = open;
        self.panel.setHidden(!self.open);
        self.divider.setHidden(!self.open);
    }
    unsafe fn toggle(&mut self) {
        self.set_open(!self.open);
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
        self.save();
    }
    /// The active tab is paper that stands on the band's lower edge and runs
    /// into the address row; the tab under the pointer is tinted. A tab shows
    /// its close button when it is either, and a hairline parts two flat tabs.
    unsafe fn style_tabs(&self) {
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = index == self.active;
            let hovered = self.hover == Some(tab.id);
            let bounds = tab.cell.bounds();
            let layer = theme::layer(&tab.plate);
            // Corner masks: 12 is the two upper corners, 15 all four.
            let (frame, fill, radius, corners) = if active {
                (bounds, NSColor::whiteColor(), 10.0f64, 12usize)
            } else {
                let fill = if hovered { theme::browser_hover_bg() } else { NSColor::clearColor() };
                (rect(2., 4., (bounds.size.width - 4.).max(0.), (bounds.size.height - 8.).max(0.)), fill, 8., 15)
            };
            tab.plate.setFrame(frame);
            let _: () = msg_send![&layer, setBackgroundColor: &*fill.CGColor()];
            let _: () = msg_send![&layer, setCornerRadius: radius];
            let _: () = msg_send![&layer, setMaskedCorners: corners];
            tab.close.setAlphaValue(if active || hovered { 1. } else { 0. });
            tab_title(&tab.label, &layout::tab_label(&tab.title, &tab.url), active, hovered);
            let flat_next = self.tabs.get(index + 1)
                .is_some_and(|next| index + 1 != self.active && self.hover != Some(next.id));
            tab.edge.setHidden(active || hovered || !flat_next);
        }
    }
    /// Tabs share the band equally between their smallest and largest widths
    /// and scroll past that; the new tab button follows the last one and the
    /// pane's close button ends the band.
    unsafe fn layout_tabs(&self) {
        let band = self.track.frame();
        let left = PAD + self.insets[0];
        let right = band.size.width - PAD - self.insets[1];
        let room = (right - ROW - 4. - ROW - 2. - left).max(0.);
        let count = self.tabs.len() as f64;
        let width = (room / count).clamp(TAB_MIN, TAB_MAX).floor();
        let shown = (width * count).min(room);
        self.strip_scroll.setFrame(rect(left, band.origin.y, shown, TAB_HEIGHT));
        self.strip.setFrame(rect(0., 0., width * count, TAB_HEIGHT));
        let lead = if width >= TAB_ICON_FROM { 30. } else { 11. };
        for (index, tab) in self.tabs.iter().enumerate() {
            tab.cell.setFrame(rect(width * index as f64, 0., width, TAB_HEIGHT));
            tab.edge.setFrame(rect(width - 1., 8., 1., TAB_HEIGHT - 16.));
            tab.icon.setFrame(rect(10., (TAB_HEIGHT - 14.) / 2., 14., 14.));
            tab.spinner.setFrame(rect(11., (TAB_HEIGHT - 12.) / 2., 12., 12.));
            tab.label.setFrame(rect(lead, (TAB_HEIGHT - 20.) / 2., (width - lead - 26.).max(0.), 20.));
            tab.close.setFrame(rect(width - 24., (TAB_HEIGHT - 16.) / 2., 16., 16.));
            tab.show_state();
        }
        let control_y = band.origin.y + (TAB_HEIGHT - ROW) / 2.;
        self.new_tab.setFrame(rect(left + shown + 2., control_y, ROW, ROW));
        self.close_pane.setFrame(rect(right - ROW, control_y, ROW, ROW));
        self.style_tabs();
    }
    /// The address row: history and reload, the address pill, the side swap.
    /// The pill holds a mark, the address and, for a page, its zoom; a narrow
    /// pill keeps the address and gives up the rest.
    unsafe fn layout_bar(&self) {
        let size = self.panel.bounds().size;
        let left = PAD + self.insets[0];
        let right = size.width - PAD - self.insets[1];
        let bar_y = size.height - BAND - 8. - BAR_ROW;
        let button_y = bar_y + (BAR_ROW - ROW) / 2.;
        for (index, button) in [&self.back, &self.forward, &self.reload].into_iter().enumerate() {
            button.setFrame(rect(left + ROW * index as f64, button_y, ROW, ROW));
        }
        self.swap.setFrame(rect(right - ROW, button_y, ROW, ROW));
        let pill_x = left + ROW * 3. + 4.;
        let pill_width = (right - ROW - 4. - pill_x).max(0.);
        self.address_pill.setFrame(rect(pill_x, bar_y, pill_width, BAR_ROW));

        let tab = &self.tabs[self.active];
        let marked = pill_width >= 150.;
        let lead = if marked { 30. } else { 11. };
        let zoomed = (tab.zoom - 1.).abs() > 0.001;
        let zoom_width = if zoomed { ZOOM_WIDTH } else { 24. };
        let zoomable = (tab.web.is_some() || tab.pdf.is_some()) && pill_width - lead - zoom_width - 8. >= 64.;
        self.address_icon.setHidden(!marked);
        self.address_icon.setFrame(rect(pill_x + 10., bar_y + (BAR_ROW - 14.) / 2., 14., 14.));
        let mark = if tab.url.is_empty() {
            "magnifyingglass"
        } else if tab.pdf.is_some() {
            "doc.richtext"
        } else {
            "globe"
        };
        self.address_icon.setImage(symbol(mark, &NSString::from_str(""), 11.5).as_deref());
        self.zoom.setHidden(!zoomable);
        self.zoom.setFrame(rect(pill_x + pill_width - zoom_width - 4., bar_y + (BAR_ROW - 22.) / 2., zoom_width, 22.));
        let label = NSString::from_str(&format!("페이지 확대/축소, 현재 {}", layout::zoom_label(tab.zoom)));
        self.zoom.setAccessibilityLabel(Some(&label));
        self.zoom.setToolTip(Some(&label));
        let tint = if zoomed { theme::accent_glow(0.10) } else { NSColor::clearColor() };
        let _: () = msg_send![&theme::layer(&self.zoom), setBackgroundColor: &*tint.CGColor()];
        if zoomed {
            self.zoom.setImagePosition(NSCellImagePosition::NoImage);
            self.zoom.setTitle(&NSString::from_str(&layout::zoom_label(tab.zoom)));
            theme::row_title_sized(&self.zoom, &theme::indigo(), 0.25, 11.);
        } else {
            self.zoom.setTitle(&NSString::from_str(""));
            self.zoom.setImagePosition(NSCellImagePosition::ImageOnly);
        }
        let mut trail = if zoomable { zoom_width + 8. } else { 10. };
        let pdf_toggle = tab.pdf.as_ref().filter(|p| p.has_reader);
        let mode_width = 54.;
        let show_mode = pdf_toggle.is_some() && pill_width - lead - trail - mode_width - 4. >= 36.;
        self.pdf_mode.setHidden(!show_mode);
        if let Some(pdf) = pdf_toggle.filter(|_| show_mode) {
            let is_original = pdf.is_original();
            let title = if is_original { "읽기" } else { "원본 PDF" };
            let tip = if is_original {
                "인라인 번역 읽기 모드로 보기"
            } else {
                "원본 PDF 레이아웃으로 보기"
            };
            let mode_x = if zoomable {
                pill_x + pill_width - zoom_width - mode_width - 8.
            } else {
                pill_x + pill_width - mode_width - 4.
            };
            self.pdf_mode.setFrame(rect(mode_x, bar_y + (BAR_ROW - 22.) / 2., mode_width, 22.));
            self.pdf_mode.setTitle(&NSString::from_str(title));
            self.pdf_mode.setToolTip(Some(&NSString::from_str(tip)));
            self.pdf_mode.setAccessibilityLabel(Some(&NSString::from_str(tip)));
            let (bg, fg) = if is_original {
                (theme::accent_glow(0.12), theme::indigo())
            } else {
                (theme::ink_muted_alpha(0.10), quiet())
            };
            let _: () = msg_send![&theme::layer(&self.pdf_mode), setBackgroundColor: &*bg.CGColor()];
            theme::row_title_sized(&self.pdf_mode, &fg, 0.2, 10.5);
            trail += mode_width + 6.;
        }
        self.address.setFrame(rect(pill_x + lead, bar_y + (BAR_ROW - ADDRESS_HEIGHT) / 2. - 1.,
            (pill_width - lead - trail).max(0.), ADDRESS_HEIGHT));
    }
    /// The start page: a heading, the search field, the shortcuts and a hint,
    /// in a column a little above the middle. A short pane keeps the search
    /// field and lets go of the rest from the bottom up.
    unsafe fn layout_start(&self) {
        let frame = self.page.frame();
        let start = &self.start;
        start.view.setFrame(frame);
        let (width, height) = (frame.size.width, frame.size.height);
        let column = (width - 40.).clamp(0., 440.).floor();
        let x = ((width - column) / 2.).round();
        let (heading, tiles, hint) = (height >= 180., height >= 270., height >= 330.);
        let mut block = START_SEARCH;
        if heading {
            block += 28. + 18.;
        }
        if tiles {
            block += 26. + TILE_HEIGHT;
        }
        if hint {
            block += 22. + 16.;
        }
        let mut y = ((height + block) / 2. + (height * 0.06).min(36.)).round().min(height - 12.);
        start.heading.setHidden(!heading);
        if heading {
            y -= 28.;
            start.heading.setFrame(rect(x, y, column, 28.));
            y -= 18.;
        }
        y -= START_SEARCH;
        start.pill.setFrame(rect(x, y, column, START_SEARCH));
        start.icon.setFrame(rect(x + 15., y + (START_SEARCH - 16.) / 2., 16., 16.));
        start.field.setFrame(rect(x + 40., y + (START_SEARCH - 20.) / 2. - 1., (column - 54.).max(0.), 20.));
        let gap = 10.;
        let tile_width = ((column - gap * 3.) / 4.).min(78.).floor().max(0.);
        let first = x + ((column - tile_width * 4. - gap * 3.) / 2.).round();
        if tiles {
            y -= 26. + TILE_HEIGHT;
        }
        for (index, tile) in start.tiles.iter().enumerate() {
            tile.view.setHidden(!tiles);
            tile.view.setFrame(rect(first + (tile_width + gap) * index as f64, y, tile_width, TILE_HEIGHT));
            tile.mark.setFrame(rect(((tile_width - TILE_MARK) / 2.).round(), TILE_HEIGHT - TILE_MARK - 2., TILE_MARK, TILE_MARK));
            tile.name.setFrame(rect(0., 2., tile_width, 16.));
            tile.button.setFrame(rect(0., 0., tile_width, TILE_HEIGHT));
        }
        start.hint.setHidden(!hint);
        if hint {
            y -= 22. + 16.;
            start.hint.setFrame(rect(x, y, column, 16.));
        }
    }
    unsafe fn layout(&self) {
        let size = self.panel.bounds().size;
        self.track.setFrame(rect(0., size.height - BAND, size.width, BAND));
        self.layout_tabs();
        self.layout_bar();
        self.page.setFrame(rect(self.insets[0], 0.,
            (size.width - self.insets[0] - self.insets[1]).max(0.), (size.height - CHROME).max(0.)));
        self.layout_start();
        if let Some(pdf) = self.tabs.get(self.active).and_then(|t| t.pdf.as_ref()).filter(|p| p.is_original()) {
            pdf.layout_overlays();
        }
        self.sync_progress();
        self.sync_translate_pill();
    }
}
/// A tab at least this wide shows its mark before its name.
const TAB_ICON_FROM: f64 = 96.;
const ADDRESS_HEIGHT: f64 = 18.;
const START_SEARCH: f64 = 44.;
const TILE_HEIGHT: f64 = 68.;
const TILE_MARK: f64 = 42.;

/// Rounds the bottom corners of what fills the page area to the panel's silhouette.
unsafe fn round_to_panel(view: &NSView) {
    let layer = theme::layer(view);
    let _: () = msg_send![&layer, setCornerRadius: 22.0f64];
    let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![&layer, setMaskedCorners: 3usize];
    let _: () = msg_send![&layer, setMasksToBounds: true];
}

unsafe fn make_start(controller: &Controller) -> Start {
    let view = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., 100.));
    view.setIdentifier(Some(&NSString::from_str("browser-start")));
    round_to_panel(&view);
    // The same paper as the address row above it: nothing parts the two.
    let _: () = msg_send![&theme::layer(&view), setBackgroundColor: &*NSColor::whiteColor().CGColor()];
    let heading = text("무엇을 찾아볼까요?", &font::weighted(20., 0.3), &ink());
    let search = pill(14., true);
    let layer = theme::layer(&search);
    let _: () = msg_send![&layer, setShadowColor: &*theme::lift_shadow_ink().CGColor()];
    let _: () = msg_send![&layer, setShadowOpacity: 0.07f32];
    let _: () = msg_send![&layer, setShadowRadius: 10.0f64];
    let _: () = msg_send![&layer, setShadowOffset: NSSize::new(0., -3.)];
    let icon = symbol_view("magnifyingglass", 14.);
    let field = field(controller, &search, true, 14.5, "browser-start-search");
    let hint = text("페이지 확대 ⌘+  ·  축소 ⌘−  ·  원래 크기 ⌘0", &font::regular(11.5), &theme::color(0.55, 0.57, 0.66, 1.));
    for part in [&*heading as &NSView, &search, &icon, &field, &hint] {
        view.addSubview(part);
    }
    let mut tiles = Vec::with_capacity(SHORTCUTS.len());
    for (index, (letter, name, url)) in SHORTCUTS.iter().enumerate() {
        let tile = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 72., TILE_HEIGHT));
        let mark = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., TILE_MARK, TILE_MARK));
        let layer = theme::layer(&mark);
        let _: () = msg_send![&layer, setCornerRadius: 13.0f64];
        let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
        let _: () = msg_send![&layer, setBackgroundColor: &*NSColor::whiteColor().CGColor()];
        let _: () = msg_send![&layer, setBorderColor: &*hairline().CGColor()];
        let _: () = msg_send![&layer, setBorderWidth: 0.75f64];
        let initial = text(letter, &font::weighted(17., 0.4), &theme::indigo());
        initial.setFrame(rect(0., (TILE_MARK - 22.) / 2., TILE_MARK, 22.));
        mark.addSubview(&initial);
        let label = text(name, &font::regular(11.), &quiet());
        let button = NSButton::buttonWithTitle_target_action(
            &NSString::from_str(""), Some(controller), Some(sel!(openShortcut:)), mtm());
        button.setBordered(false);
        button.setTransparent(true);
        button.setTag(index as isize);
        button.setIdentifier(Some(&NSString::from_str("browser-shortcut")));
        button.setAccessibilityLabel(Some(&NSString::from_str(&format!("{name} 열기"))));
        button.setToolTip(Some(&NSString::from_str(url)));
        for part in [&*mark as &NSView, &label, &button] {
            tile.addSubview(part);
        }
        view.addSubview(&tile);
        tiles.push(Tile { view: tile, mark, name: label, button });
    }
    Start { view, heading, pill: search, icon, field, tiles, hint }
}

/// Builds the pane in `parent`, hidden unless it was open at the last exit.
/// `key` names the saved state; `session_only` keeps site data out of the disk.
pub unsafe fn install(parent: &NSView, key: &str, session_only: bool) {
    let controller: Retained<Controller> = msg_send![Controller::alloc(mtm()), init];
    let key = NSString::from_str(key);
    let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
    let stored: Option<Retained<NSString>> = msg_send![&defaults, stringForKey: &*key];
    let saved = stored.map_or_else(Saved::default, |text| Saved::from_json(&text.to_string()));

    let panel: Retained<Panel> = msg_send![Panel::alloc(mtm()), initWithFrame: rect(0., 0., layout::MIN_BROWSER_WIDTH, 400.)];
    let panel: Retained<NSView> = panel.into_super();
    theme::document(&panel);
    panel.setIdentifier(Some(&NSString::from_str("browser-panel")));
    let divider: Retained<Divider> = msg_send![
        super(Divider::alloc(mtm()).set_ivars(DividerState::default())),
        initWithFrame: rect(0., 0., layout::DIVIDER_WIDTH, 400.)];
    divider.setIdentifier(Some(&NSString::from_str("browser-divider")));
    let _: () = msg_send![&divider, setAccessibilityElement: true];
    let _: () = msg_send![&divider, setAccessibilityRole: &*NSString::from_str("AXSplitter")];
    let _: () = msg_send![&divider, setAccessibilityLabel: &*NSString::from_str("노트와 브라우저 너비 조절")];

    let track = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., BAND));
    track.setIdentifier(Some(&NSString::from_str("browser-tab-band")));
    let layer = theme::layer(&track);
    // Only the upper corners, so the band follows the card's silhouette.
    let _: () = msg_send![&layer, setCornerRadius: 22.0f64];
    let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![&layer, setMaskedCorners: 12usize];
    let _: () = msg_send![&layer, setBackgroundColor: &*well().CGColor()];
    let _: () = msg_send![&track, setAccessibilityElement: false];
    let strip_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), rect(0., 0., 100., TAB_HEIGHT));
    strip_scroll.setDrawsBackground(false);
    strip_scroll.setHasHorizontalScroller(false);
    strip_scroll.setHasVerticalScroller(false);
    let strip = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., TAB_HEIGHT));
    strip_scroll.setDocumentView(Some(&strip));
    let new_tab = icon_button(&controller, "plus", 11.5, "새 탭", "browser-new-tab", sel!(newTab:));
    let close_pane = hover_button(&controller, "xmark", 11.5, "브라우저 닫기", "browser-close", sel!(togglePanel:), 7.);
    let back = icon_button(&controller, "chevron.left", 13., "뒤로", "browser-back", sel!(goBack:));
    let forward = icon_button(&controller, "chevron.right", 13., "앞으로", "browser-forward", sel!(goForward:));
    let reload = icon_button(&controller, "arrow.clockwise", 12., "새로고침", "browser-reload", sel!(reloadPage:));
    let swap = icon_button(&controller, "arrow.left.arrow.right", 12., "노트와 브라우저 좌우 바꾸기", "browser-swap", sel!(swapSides:));

    let address_pill = pill(10., false);
    let address_icon = symbol_view("magnifyingglass", 11.5);
    let address = field(&controller, &address_pill, false, 12.5, "browser-address");
    let pdf_mode = NSButton::buttonWithTitle_target_action(
        &NSString::from_str("원본 PDF"),
        Some(&controller),
        Some(sel!(togglePdfMode:)),
        mtm(),
    );
    pdf_mode.setBordered(false);
    pdf_mode.setIdentifier(Some(&NSString::from_str("browser-pdf-mode")));
    let _: () = msg_send![&theme::layer(&pdf_mode), setCornerRadius: 6.0f64];
    let _: () = msg_send![&theme::layer(&pdf_mode), setCornerCurve: &*NSString::from_str("continuous")];
    pdf_mode.setHidden(true);
    let zoom = icon_button(&controller, "plus.magnifyingglass", 11.5, "페이지 확대/축소", "browser-zoom", sel!(zoomMenu:));
    let _: () = msg_send![&theme::layer(&zoom), setCornerRadius: 7.0f64];

    let page = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 100., 100.));
    page.setIdentifier(Some(&NSString::from_str("browser-page")));
    // Round only the bottom corners so pages follow the panel's silhouette.
    round_to_panel(&page);
    let start = make_start(&controller);
    let progress = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 0., 2.));
    let layer = theme::layer(&progress);
    let _: () = msg_send![&layer, setBackgroundColor: &*theme::indigo().CGColor()];
    let _: () = msg_send![&layer, setCornerRadius: 1.0f64];
    let _: () = msg_send![&progress, setAccessibilityElement: false];
    progress.setHidden(true);

    let translate_pill = make_translate_pill(&controller);

    for view in [&*track as &NSView, &strip_scroll, &new_tab, &close_pane, &back, &forward, &reload,
        &address_pill, &address_icon, &address, &pdf_mode, &zoom, &swap, &page, &start.view, &progress, &translate_pill.view] {
        panel.addSubview(view);
    }
    panel.setHidden(!saved.open);
    divider.setHidden(!saved.open);
    parent.addSubview(&panel);
    parent.addSubview(&divider);

    browser_pdf::set_hooks(on_pdf_mouse_up, make_pdf_menu);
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
        hover: None,
        controller,
        panel,
        divider,
        track,
        strip_scroll,
        strip,
        new_tab,
        close_pane,
        back,
        forward,
        reload,
        swap,
        address_pill,
        address_icon,
        address,
        pdf_mode,
        zoom,
        progress,
        page,
        start,
        translate_pill,
        selection: None,
        loading_pill: None,
        translations: Vec::new(),
        pdf_loads: Vec::new(),
        pdf_load_gen: 0,
        tab_pdf_gen: HashMap::new(),
    };
    for tab in saved.tabs {
        let tab = make_tab(&browser.controller, browser.next_id, tab);
        browser.next_id += 1;
        browser.strip.addSubview(&tab.cell);
        browser.tabs.push(tab);
    }
    browser.layout();
    browser.show_active();
    BROWSER.with(|slot| *slot.borrow_mut() = Some(browser));
}

/// Adds the pane's toggle to the title bar, left of the `+` button.
pub unsafe fn add_titlebar_buttons(titlebar: &NSView, plus: &NSView) -> Option<Retained<NSButton>> {
    let controller = with(|b| b.controller.clone())?;
    let toggle = icon_button(&controller, "globe", 14., "브라우저 열기 또는 닫기", "browser-toggle", sel!(togglePanel:));
    let frame = plus.frame();
    toggle.setFrame(rect(frame.origin.x - 32., frame.origin.y, frame.size.width, frame.size.height));
    toggle.setAutoresizingMask(plus.autoresizingMask());
    titlebar.addSubview(&toggle);
    Some(toggle)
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

pub unsafe fn poll_pdf_loads() {
    with(|b| {
        b.poll_pdf_loads();
        if b.open {
            b.sync_progress();
        }
    });
}

/// Follows what the pages did on their own: redirects, in-page navigation,
/// titles and loading. Called from the owner's periodic timer.
pub unsafe fn tick() {
    with(|b| {
        b.poll_pdf_loads();
        let editing = b.address.currentEditor().is_some();
        let mut changed = false;
        let mut moved_tabs = Vec::new();
        for (index, tab) in b.tabs.iter_mut().enumerate() {
            if tab.pdf.is_some() || b.pdf_loads.iter().any(|p| p.tab_id == tab.id) {
                continue;
            }
            let Some(web) = &tab.web else { continue };
            let url = web_url(web);
            let moved = !url.is_empty() && url != "about:blank" && url != tab.url;
            if moved {
                tab.url = url;
                moved_tabs.push(tab.id);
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
            let turned = loading != tab.loading;
            tab.loading = loading;
            if moved || retitled {
                tab.relabel(index == b.active);
                changed = true;
            } else if turned {
                tab.show_state();
            }
        }
        for tab_id in moved_tabs {
            b.cancel_tab_translations(tab_id);
            b.clear_loading_for_tab(tab_id);
            if b.selection.as_ref().is_some_and(|s| s.tab_id == tab_id) {
                b.clear_selection();
            } else {
                b.sync_translate_pill();
            }
        }
        b.poll_translations();
        if b.open {
            b.sync_navigation();
            b.sync_progress();
        }
        if changed {
            b.save();
        }
    });
}

pub unsafe fn refresh_theme() {
    with(|b| {
        theme::document(&b.panel);
        let _: () = msg_send![&theme::layer(&b.track), setBackgroundColor: &*well().CGColor()];
        let _: () = msg_send![&theme::layer(&b.progress), setBackgroundColor: &*theme::accent().CGColor()];
        b.translate_pill.apply_theme();
        let js = theme_js();
        for tab in &b.tabs {
            if let Some(web) = &tab.web {
                eval_in_world(web, None, &js);
            }
            if let Some(pdf) = &tab.pdf {
                if let Some(rw) = &pdf.reader_web {
                    eval_in_world(rw, None, &js);
                }
                pdf.refresh_theme();
            }
        }
        b.layout();
        b.panel.setNeedsDisplay(true);
    });
}

impl TranslatePill {
    unsafe fn hide(&self) {
        self.spinner.stopAnimation(None);
        self.view.setHidden(true);
        self.button.setHidden(true);
    }
    unsafe fn configure(&self, loading: bool) -> f64 {
        let text = if loading { "번역 중…" } else { "번역" };
        self.label.setStringValue(&NSString::from_str(text));
        self.label.setTextColor(Some(&*if loading { quiet() } else { ink() }));
        let text_w = self.label.fittingSize().width.ceil();
        let (lead_w, gap, min_w) = if loading { (12., 5., 92.) } else { (13., 4., 68.) };
        let content_w = lead_w + gap + text_w;
        let width = (content_w + 26.).max(min_w).round();
        let start_x = ((width - content_w) / 2.).round();

        self.icon.setHidden(loading);
        self.spinner.setHidden(!loading);
        if loading {
            self.spinner.setFrame(rect(start_x, (TRANSLATE_PILL_HEIGHT - 12.) / 2., 12., 12.));
            self.spinner.startAnimation(None);
            self.button.setAccessibilityLabel(Some(&NSString::from_str("번역 중, 클릭하여 취소")));
        } else {
            self.spinner.stopAnimation(None);
            self.icon.setFrame(rect(start_x, (TRANSLATE_PILL_HEIGHT - 14.) / 2., 14., 14.));
            self.button.setAccessibilityLabel(Some(&NSString::from_str("선택한 영어 본문 번역")));
        }
        let text_h = self.label.fittingSize().height.ceil().max(15.);
        self.label.setFrame(rect(
            start_x + lead_w + gap,
            ((TRANSLATE_PILL_HEIGHT - text_h) / 2.).round(),
            text_w + 2.,
            text_h,
        ));
        self.button.setFrame(rect(0., 0., width, TRANSLATE_PILL_HEIGHT));
        width
    }
    unsafe fn show_at(&self, frame: NSRect) {
        self.view.setFrame(frame);
        self.view.setHidden(false);
        self.button.setHidden(false);
    }
    unsafe fn apply_theme(&self) {
        let icon = symbol("translate", &NSString::from_str("번역"), 12.5)
            .or_else(|| symbol("globe", &NSString::from_str("번역"), 12.5));
        self.icon.setImage(icon.as_deref());
        self.icon.setContentTintColor(Some(&theme::accent()));
        let layer = theme::layer(&self.view);
        let _: () = msg_send![&layer, setCornerRadius: TRANSLATE_PILL_HEIGHT / 2.];
        let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
        let _: () = msg_send![&layer, setBackgroundColor: &*NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.98).CGColor()];
        let _: () = msg_send![&layer, setBorderColor: &*theme::accent_glow(0.36).CGColor()];
        let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
        let _: () = msg_send![&layer, setShadowColor: &*theme::lift_shadow_ink().CGColor()];
        let _: () = msg_send![&layer, setShadowOpacity: 0.20f32];
        let _: () = msg_send![&layer, setShadowRadius: 8.0f64];
        let _: () = msg_send![&layer, setShadowOffset: NSSize::new(0., -3.)];
    }
}

unsafe fn make_translate_pill(controller: &Controller) -> TranslatePill {
    let view = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 68., TRANSLATE_PILL_HEIGHT));
    let icon = NSImageView::initWithFrame(NSImageView::alloc(mtm()), rect(0., 0., 14., 14.));
    let _: () = msg_send![&icon, setAccessibilityElement: false];
    let spinner = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm()), rect(0., 0., 12., 12.));
    spinner.setStyle(NSProgressIndicatorStyle::Spinning);
    spinner.setControlSize(NSControlSize::Mini);
    spinner.setDisplayedWhenStopped(false);
    spinner.setHidden(true);
    let label = NSTextField::labelWithString(&NSString::from_str("번역"), mtm());
    label.setFont(Some(&font::weighted(12.5, 0.2)));
    label.setTextColor(Some(&ink()));
    label.setAlignment(NSTextAlignment::Left);
    let _: () = msg_send![&label, setAccessibilityElement: false];

    let button = NSButton::buttonWithTitle_target_action(
        &NSString::from_str(""),
        Some(controller),
        Some(sel!(translateSelection:)),
        mtm(),
    );
    button.setFrame(rect(0., 0., 68., TRANSLATE_PILL_HEIGHT));
    button.setBordered(false);
    button.setTransparent(true);
    button.setIdentifier(Some(&NSString::from_str("browser-translate-pill")));
    button.setAccessibilityLabel(Some(&NSString::from_str("선택한 영어 본문 번역")));
    let _: () = msg_send![&button, setRefusesFirstResponder: true];

    for child in [&*icon as &NSView, &spinner, &label, &button] {
        view.addSubview(child);
    }
    let pill = TranslatePill { view, icon, spinner, label, button };
    pill.apply_theme();
    pill.configure(false);
    pill.hide();
    pill
}
