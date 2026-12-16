//! Native PDFKit viewer and line-by-line translation overlays for PDF URLs
//! opened in the in-app browser.
use crate::{font, theme};
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{class, msg_send, sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use std::cell::Cell;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {
    static PDFViewScaleChangedNotification: &'static NSString;
    static PDFViewSelectionChangedNotification: &'static NSString;
}

pub const MAX_PDF_BYTES: usize = 100 * 1024 * 1024;
const MAX_TRANSLATE_CHARS: usize = 16_000;
const MAX_READER_PAGES: usize = 120;
const OVERLAY_MIN_WIDTH: f64 = 240.;
const OVERLAY_MAX_HEIGHT: f64 = 340.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfViewMode {
    Reader,
    Original,
}

pub type PdfSelectionCallback = unsafe fn(*const AnyObject);
pub type PdfMenuCallback = unsafe fn(*const AnyObject) -> Option<Retained<NSMenu>>;

thread_local! {
    static SELECTION_HOOK: Cell<Option<PdfSelectionCallback>> = const { Cell::new(None) };
    static MENU_HOOK: Cell<Option<PdfMenuCallback>> = const { Cell::new(None) };
}
static WAKE_HOOK: Mutex<Option<fn()>> = Mutex::new(None);

pub fn set_hooks(selection: PdfSelectionCallback, menu: PdfMenuCallback) {
    SELECTION_HOOK.with(|c| c.set(Some(selection)));
    MENU_HOOK.with(|c| c.set(Some(menu)));
}

pub fn set_wake_hook(hook: fn()) {
    if let Ok(mut g) = WAKE_HOOK.lock() {
        *g = Some(hook);
    }
}

fn wake_host() {
    if let Ok(g) = WAKE_HOOK.lock() {
        if let Some(f) = *g {
            f();
        }
    }
}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("browser_pdf requires main thread")
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// Same English filter as `browser_translate.js`.
pub fn has_english_to_translate(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() < 2 || trimmed.len() > MAX_TRANSLATE_CHARS {
        return false;
    }
    let latin = trimmed.bytes().filter(u8::is_ascii_alphabetic).count();
    if latin < 2 {
        return false;
    }
    let hangul = trimmed
        .chars()
        .filter(|&c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
        .count();
    latin >= hangul || latin >= 12
}

/// Cleans PDF hard line wraps and hyphenated line breaks so sentences translate
/// naturally instead of breaking mid-column.
pub fn normalize_pdf_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs = Vec::new();
    let mut current = String::new();
    for raw_line in normalized.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
            continue;
        }
        if current.is_empty() {
            current.push_str(line);
        } else if current.ends_with('-')
            && !current.ends_with("--")
            && line.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        {
            current.pop();
            current.push_str(line);
        } else {
            current.push(' ');
            current.push_str(line);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }
    paragraphs.join("\n\n")
}

pub fn url_is_pdf_path(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.to_ascii_lowercase().ends_with(".pdf")
}

pub fn is_pdf_mime(mime: &str, url: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    m == "application/pdf"
        || m == "application/x-pdf"
        || ((m.is_empty() || m == "application/octet-stream") && url_is_pdf_path(url))
}

pub fn filename_from_url(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    path.rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or("PDF 문서")
        .to_owned()
}

pub struct PreparedPdf {
    pub url: String,
    pub bytes: Vec<u8>,
    pub title: String,
    pub reader_html: Option<String>,
}

/// Parses raw PDF bytes on a worker thread using a worker-owned `PDFDocument`
/// with explicit `isLocked`/`isEncrypted` guards and per-page `autoreleasepool`.
pub fn prepare_pdf_from_bytes(
    url: String,
    bytes: Vec<u8>,
    cancel: Arc<AtomicBool>,
) -> Result<PreparedPdf, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("PDF 불러오기가 취소되었습니다.".into());
    }
    autoreleasepool(|_| unsafe {
        let data = NSData::with_bytes(&bytes);
        let allocated: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
        let document: Option<Retained<AnyObject>> = msg_send![allocated, initWithData: &*data];
        let document = document.ok_or_else(|| {
            "PDF를 열 수 없습니다. 파일이 손상되었거나 지원하지 않는 형식입니다.".to_owned()
        })?;
        let locked: bool = msg_send![&*document, isLocked];
        if locked {
            return Err("암호로 잠긴 PDF입니다.".into());
        }
        let encrypted: bool = msg_send![&*document, isEncrypted];
        let allows_copying: bool = msg_send![&*document, allowsCopying];
        let page_count: usize = msg_send![&*document, pageCount];
        if page_count == 0 {
            return Err("표시할 페이지가 없는 PDF입니다.".into());
        }
        let attrs: Option<Retained<NSDictionary<NSString, AnyObject>>> =
            msg_send![&*document, documentAttributes];
        let meta_title = attrs
            .and_then(|d| d.objectForKey(&NSString::from_str("Title")))
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string().trim().to_owned())
            .filter(|s| !s.is_empty());
        let title = meta_title.unwrap_or_else(|| filename_from_url(&url));
        let reader_html = if encrypted && !allows_copying {
            None
        } else {
            extract_reader_html_with_cancel(&document, &title, page_count, &cancel)
        };
        if cancel.load(Ordering::Acquire) {
            return Err("PDF 불러오기가 취소되었습니다.".into());
        }
        Ok(PreparedPdf {
            url,
            bytes,
            title,
            reader_html,
        })
    })
}

/// Fetches a local or remote PDF asynchronously, prepares its reader HTML on a
/// background worker thread, and delivers `PreparedPdf` on `tx`.
pub unsafe fn fetch_and_prepare_pdf(
    tab_id: isize,
    generation: u64,
    cancel: Arc<AtomicBool>,
    url: &str,
    user_agent: &str,
    tx: mpsc::Sender<(isize, u64, Result<PreparedPdf, String>)>,
) {
    let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(url)) else {
        let _ = tx.send((tab_id, generation, Err("올바르지 않은 PDF 주소입니다.".into())));
        wake_host();
        return;
    };
    let url_owned = url.to_owned();
    if nsurl.isFileURL() {
        let Some(path) = nsurl.path().map(|p| p.to_string()) else {
            let _ = tx.send((tab_id, generation, Err("로컬 PDF 경로를 읽을 수 없습니다.".into())));
            wake_host();
            return;
        };
        std::thread::spawn(move || {
            let result = if cancel.load(Ordering::Acquire) {
                Err("PDF 불러오기가 취소되었습니다.".into())
            } else {
                std::fs::metadata(&path)
                    .map_err(|e| format!("PDF를 열 수 없습니다: {e}"))
                    .and_then(|meta| {
                        if meta.len() as usize > MAX_PDF_BYTES {
                            return Err("100MB를 넘는 PDF는 브라우저에서 열 수 없습니다.".into());
                        }
                        std::fs::read(&path).map_err(|e| format!("PDF를 읽을 수 없습니다: {e}"))
                    })
                    .and_then(|bytes| prepare_pdf_from_bytes(url_owned, bytes, cancel))
            };
            let _ = tx.send((tab_id, generation, result));
            wake_host();
        });
        return;
    }

    let req: Retained<AnyObject> = msg_send![
        class!(NSMutableURLRequest),
        requestWithURL: &*nsurl,
        cachePolicy: 0usize,
        timeoutInterval: 30.0f64
    ];
    let _: () = msg_send![
        &req,
        setValue: &*NSString::from_str(user_agent),
        forHTTPHeaderField: &*NSString::from_str("User-Agent")
    ];
    let _: () = msg_send![
        &req,
        setValue: &*NSString::from_str("application/pdf,*/*;q=0.8"),
        forHTTPHeaderField: &*NSString::from_str("Accept")
    ];
    let sender = Mutex::new(Some(tx));
    let block = block2::RcBlock::new(
        move |data: *mut NSData, response: *mut AnyObject, error: *mut AnyObject| {
            let Some(tx) = sender.lock().ok().and_then(|mut g| g.take()) else { return };
            if cancel.load(Ordering::Acquire) {
                return;
            }
            if let Some(err) = error.as_ref() {
                let desc: Retained<NSString> = msg_send![err, localizedDescription];
                let _ = tx.send((tab_id, generation, Err(desc.to_string())));
                wake_host();
                return;
            }
            if let Some(resp) = response.as_ref() {
                let is_http: bool = msg_send![resp, respondsToSelector: sel!(statusCode)];
                if is_http {
                    let status: isize = msg_send![resp, statusCode];
                    if !(200..300).contains(&status) {
                        let _ = tx.send((
                            tab_id,
                            generation,
                            Err(format!("PDF를 불러오지 못했습니다 (HTTP {status}).")),
                        ));
                        wake_host();
                        return;
                    }
                }
            }
            let Some(data) = data.as_ref() else {
                let _ = tx.send((tab_id, generation, Err("PDF 데이터가 비어 있습니다.".into())));
                wake_host();
                return;
            };
            let len = data.len();
            if len == 0 {
                let _ = tx.send((tab_id, generation, Err("PDF 데이터가 비어 있습니다.".into())));
                wake_host();
                return;
            }
            if len > MAX_PDF_BYTES {
                let _ = tx.send((
                    tab_id,
                    generation,
                    Err("100MB를 넘는 PDF는 브라우저에서 열 수 없습니다.".into()),
                ));
                wake_host();
                return;
            }
            let bytes = data.to_vec();
            let url = url_owned.clone();
            let cancel = Arc::clone(&cancel);
            std::thread::spawn(move || {
                let result = prepare_pdf_from_bytes(url, bytes, cancel);
                let _ = tx.send((tab_id, generation, result));
                wake_host();
            });
        },
    );
    let session: Retained<AnyObject> = msg_send![class!(NSURLSession), sharedSession];
    let task: Retained<AnyObject> =
        msg_send![&session, dataTaskWithRequest: &*req, completionHandler: &*block];
    let _: () = msg_send![&task, resume];
}

/// Fetches a local or remote PDF asynchronously and delivers raw bytes on `tx`.
#[allow(dead_code)]
pub unsafe fn fetch_pdf(url: &str, user_agent: &str, tx: mpsc::Sender<Result<Vec<u8>, String>>) {
    let Some(nsurl) = NSURL::URLWithString(&NSString::from_str(url)) else {
        let _ = tx.send(Err("올바르지 않은 PDF 주소입니다.".into()));
        return;
    };
    if nsurl.isFileURL() {
        let Some(path) = nsurl.path().map(|p| p.to_string()) else {
            let _ = tx.send(Err("로컬 PDF 경로를 읽을 수 없습니다.".into()));
            return;
        };
        std::thread::spawn(move || {
            let result = std::fs::metadata(&path)
                .map_err(|e| format!("PDF를 열 수 없습니다: {e}"))
                .and_then(|meta| {
                    if meta.len() as usize > MAX_PDF_BYTES {
                        return Err("100MB를 넘는 PDF는 브라우저에서 열 수 없습니다.".into());
                    }
                    std::fs::read(&path).map_err(|e| format!("PDF를 읽을 수 없습니다: {e}"))
                });
            let _ = tx.send(result);
        });
        return;
    }

    let req: Retained<AnyObject> = msg_send![
        class!(NSMutableURLRequest),
        requestWithURL: &*nsurl,
        cachePolicy: 0usize,
        timeoutInterval: 30.0f64
    ];
    let _: () = msg_send![
        &req,
        setValue: &*NSString::from_str(user_agent),
        forHTTPHeaderField: &*NSString::from_str("User-Agent")
    ];
    let _: () = msg_send![
        &req,
        setValue: &*NSString::from_str("application/pdf,*/*;q=0.8"),
        forHTTPHeaderField: &*NSString::from_str("Accept")
    ];
    let sender = Mutex::new(Some(tx));
    let block = block2::RcBlock::new(
        move |data: *mut NSData, response: *mut AnyObject, error: *mut AnyObject| {
            let Some(tx) = sender.lock().ok().and_then(|mut g| g.take()) else { return };
            if let Some(err) = error.as_ref() {
                let desc: Retained<NSString> = msg_send![err, localizedDescription];
                let _ = tx.send(Err(desc.to_string()));
                return;
            }
            if let Some(resp) = response.as_ref() {
                let is_http: bool = msg_send![resp, respondsToSelector: sel!(statusCode)];
                if is_http {
                    let status: isize = msg_send![resp, statusCode];
                    if !(200..300).contains(&status) {
                        let _ = tx.send(Err(format!("PDF를 불러오지 못했습니다 (HTTP {status}).")));
                        return;
                    }
                }
            }
            let Some(data) = data.as_ref() else {
                let _ = tx.send(Err("PDF 데이터가 비어 있습니다.".into()));
                return;
            };
            let len = data.len();
            if len == 0 {
                let _ = tx.send(Err("PDF 데이터가 비어 있습니다.".into()));
                return;
            }
            if len > MAX_PDF_BYTES {
                let _ = tx.send(Err("100MB를 넘는 PDF는 브라우저에서 열 수 없습니다.".into()));
                return;
            }
            let _ = tx.send(Ok(data.to_vec()));
        },
    );
    let session: Retained<AnyObject> = msg_send![class!(NSURLSession), sharedSession];
    let task: Retained<AnyObject> =
        msg_send![&session, dataTaskWithRequest: &*req, completionHandler: &*block];
    let _: () = msg_send![&task, resume];
}

fn browser_pdf_view_class() -> &'static AnyClass {
    static CLASS: std::sync::OnceLock<&'static AnyClass> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| unsafe {
        let parent = AnyClass::get(c"PDFView").expect("system PDFKit");
        let mut builder =
            ClassBuilder::new(c"StologyBrowserPDFView", parent).expect("unique browser PDF view");
        extern "C" fn mouse_up(this: &AnyObject, _cmd: Sel, event: &NSEvent) {
            unsafe {
                let parent = AnyClass::get(c"PDFView").expect("system PDFKit");
                let _: () = msg_send![super(this, parent), mouseUp: event];
                if let Some(hook) = SELECTION_HOOK.with(Cell::get) {
                    hook(this as *const AnyObject);
                }
            }
        }
        extern "C" fn menu_for_event(this: &AnyObject, _cmd: Sel, _event: &NSEvent) -> *mut NSMenu {
            unsafe {
                if let Some(hook) = MENU_HOOK.with(Cell::get) {
                    if let Some(menu) = hook(this as *const AnyObject) {
                        return Retained::autorelease_return(menu);
                    }
                }
                std::ptr::null_mut()
            }
        }
        builder.add_method(sel!(mouseUp:), mouse_up as extern "C" fn(_, _, _));
        builder.add_method(
            sel!(menuForEvent:),
            menu_for_event as extern "C" fn(_, _, _) -> *mut NSMenu,
        );
        builder.register()
    })
}

fn find_scroll_view(view: &NSView) -> Option<Retained<NSScrollView>> {
    for child in view.subviews().iter() {
        if let Ok(scroll) = child.clone().downcast::<NSScrollView>() {
            return Some(scroll);
        }
        if let Some(found) = find_scroll_view(&child) {
            return Some(found);
        }
    }
    None
}

pub struct PdfSelectionInfo {
    pub text: String,
    pub raw_text: String,
    pub has_english: bool,
    pub page_index: usize,
    pub page_bounds: NSRect,
    pub end_line_view_rect: NSRect,
}

pub struct PdfOverlay {
    pub id: isize,
    pub page_index: usize,
    pub page_bounds: NSRect,
    pub view: Retained<NSView>,
    pub scroll: Retained<NSScrollView>,
    pub text_view: Retained<NSTextView>,
    pub copy_btn: Retained<NSButton>,
    pub close_btn: Retained<NSButton>,
    pub translation: String,
    pub lines: Vec<(String, String)>,
    pub error: Option<String>,
}

pub struct PdfTab {
    pub url: String,
    pub title: String,
    pub mode: PdfViewMode,
    pub has_reader: bool,
    pub reader_web: Option<Retained<NSView>>,
    pub view: Retained<NSView>,
    pub document: Retained<AnyObject>,
    pub base_scale: f64,
    pub overlays: Vec<PdfOverlay>,
    pub next_overlay_id: isize,
}

impl PdfTab {
    pub unsafe fn from_prepared(
        prepared: PreparedPdf,
        frame: NSRect,
        controller: &AnyObject,
        make_reader_web: impl FnOnce(&str) -> Retained<NSView>,
    ) -> Result<Self, String> {
        let data = NSData::with_bytes(&prepared.bytes);
        let allocated: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
        let document: Option<Retained<AnyObject>> = msg_send![allocated, initWithData: &*data];
        let document = document.ok_or_else(|| "PDF를 열 수 없습니다. 파일이 손상되었거나 지원하지 않는 형식입니다.".to_owned())?;
        let locked: bool = msg_send![&*document, isLocked];
        if locked {
            return Err("암호로 잠긴 PDF입니다.".into());
        }
        let page_count: usize = msg_send![&*document, pageCount];
        if page_count == 0 {
            return Err("표시할 페이지가 없는 PDF입니다.".into());
        }
        Self::build_tab(
            prepared.url,
            prepared.title,
            prepared.reader_html,
            document,
            frame,
            controller,
            make_reader_web,
        )
    }
    #[allow(dead_code)]
    pub unsafe fn from_bytes(
        url: String,
        bytes: &[u8],
        frame: NSRect,
        controller: &AnyObject,
        make_reader_web: impl FnOnce(&str) -> Retained<NSView>,
    ) -> Result<Self, String> {
        let data = NSData::with_bytes(bytes);
        let allocated: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
        let document: Option<Retained<AnyObject>> = msg_send![allocated, initWithData: &*data];
        let document = document.ok_or_else(|| "PDF를 열 수 없습니다. 파일이 손상되었거나 지원하지 않는 형식입니다.".to_owned())?;
        let locked: bool = msg_send![&*document, isLocked];
        if locked {
            return Err("암호로 잠긴 PDF입니다.".into());
        }
        let encrypted: bool = msg_send![&*document, isEncrypted];
        let allows_copying: bool = msg_send![&*document, allowsCopying];
        let page_count: usize = msg_send![&*document, pageCount];
        if page_count == 0 {
            return Err("표시할 페이지가 없는 PDF입니다.".into());
        }
        let attrs: Option<Retained<NSDictionary<NSString, AnyObject>>> =
            msg_send![&*document, documentAttributes];
        let meta_title = attrs
            .and_then(|d| d.objectForKey(&NSString::from_str("Title")))
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string().trim().to_owned())
            .filter(|s| !s.is_empty());
        let title = meta_title.unwrap_or_else(|| filename_from_url(&url));

        let reader_html = if encrypted && !allows_copying {
            None
        } else {
            extract_reader_html(&document, &title, page_count)
        };
        Self::build_tab(
            url,
            title,
            reader_html,
            document,
            frame,
            controller,
            make_reader_web,
        )
    }
    unsafe fn build_tab(
        url: String,
        title: String,
        reader_html: Option<String>,
        document: Retained<AnyObject>,
        frame: NSRect,
        controller: &AnyObject,
        make_reader_web: impl FnOnce(&str) -> Retained<NSView>,
    ) -> Result<Self, String> {
        let (has_reader, mode, reader_web) = match reader_html {
            Some(html) => (true, PdfViewMode::Reader, Some(make_reader_web(&html))),
            None => (false, PdfViewMode::Original, None),
        };

        let allocated: Allocated<NSView> = msg_send![browser_pdf_view_class(), alloc];
        let view: Retained<NSView> = msg_send![allocated, initWithFrame: frame];
        view.setAutoresizingMask(
            NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        let _: () = msg_send![&*view, setDocument: &*document];
        let _: () = msg_send![&*view, setDisplayMode: 1isize];
        let _: () = msg_send![&*view, setDisplaysPageBreaks: true];
        let _: () = msg_send![&*view, setAutoScales: true];
        let _: () = msg_send![&*view, setBackgroundColor: &*NSColor::whiteColor()];
        theme::disable_writing_tools(&view);

        // Hide scroll bars cleanly like HTML browser pages, and observe scroll/scale for overlays.
        if let Some(scroll) = find_scroll_view(&view) {
            scroll.setHasVerticalScroller(false);
            scroll.setHasHorizontalScroller(false);
            let clip = scroll.contentView();
            clip.setPostsBoundsChangedNotifications(true);
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                controller,
                sel!(pdfViewportChanged:),
                Some(NSViewBoundsDidChangeNotification),
                Some(&clip),
            );
        }
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            controller,
            sel!(pdfViewportChanged:),
            Some(PDFViewScaleChangedNotification),
            Some(&view),
        );
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            controller,
            sel!(pdfSelectionChanged:),
            Some(PDFViewSelectionChangedNotification),
            Some(&view),
        );

        let base_scale: f64 = msg_send![&*view, scaleFactorForSizeToFit];
        let base_scale = if base_scale.is_finite() && base_scale > 0.1 {
            base_scale
        } else {
            1.0
        };

        Ok(Self {
            url,
            title,
            mode,
            has_reader,
            reader_web,
            view,
            document,
            base_scale,
            overlays: Vec::new(),
            next_overlay_id: 1,
        })
    }

    pub fn active_view(&self) -> &NSView {
        if self.mode == PdfViewMode::Reader {
            if let Some(web) = &self.reader_web {
                return web;
            }
        }
        &self.view
    }

    pub fn is_original(&self) -> bool {
        self.mode == PdfViewMode::Original || self.reader_web.is_none()
    }

    pub unsafe fn detach_observers(&self, controller: &AnyObject) {
        let center = NSNotificationCenter::defaultCenter();
        if let Some(scroll) = find_scroll_view(&self.view) {
            let clip = scroll.contentView();
            center.removeObserver_name_object(
                controller,
                Some(NSViewBoundsDidChangeNotification),
                Some(&clip),
            );
        }
        center.removeObserver_name_object(
            controller,
            Some(PDFViewScaleChangedNotification),
            Some(&self.view),
        );
        center.removeObserver_name_object(
            controller,
            Some(PDFViewSelectionChangedNotification),
            Some(&self.view),
        );
    }

    pub unsafe fn apply_zoom(&mut self, zoom: f64) {
        if (zoom - 1.0).abs() < 0.001 {
            let _: () = msg_send![&*self.view, setAutoScales: true];
            let fit: f64 = msg_send![&*self.view, scaleFactorForSizeToFit];
            if fit.is_finite() && fit > 0.1 {
                self.base_scale = fit;
            }
        } else {
            let fit: f64 = msg_send![&*self.view, scaleFactorForSizeToFit];
            if fit.is_finite() && fit > 0.1 {
                self.base_scale = fit;
            }
            let _: () = msg_send![&*self.view, setAutoScales: false];
            let _: () = msg_send![&*self.view, setScaleFactor: (self.base_scale * zoom).clamp(0.25, 6.0)];
        }
        self.layout_overlays();
    }

    pub unsafe fn current_selection(&self) -> Option<PdfSelectionInfo> {
        let sel: Option<Retained<AnyObject>> = msg_send![&*self.view, currentSelection];
        let sel = sel?;
        let raw_ns: Option<Retained<NSString>> = msg_send![&*sel, string];
        let raw_text = raw_ns?.to_string();
        let trimmed_raw = raw_text.trim();
        if trimmed_raw.is_empty() {
            return None;
        }
        let text = normalize_pdf_text(trimmed_raw);
        let has_english = has_english_to_translate(&text);
        let pages: Retained<NSArray<AnyObject>> = msg_send![&*sel, pages];
        let last_page = pages.lastObject()?;
        let page_index: usize = msg_send![&*self.document, indexForPage: &*last_page];
        let page_bounds: NSRect = msg_send![&*sel, boundsForPage: &*last_page];

        // Anchor the floating pill right below the last selected line.
        let lines: Retained<NSArray<AnyObject>> = msg_send![&*sel, selectionsByLine];
        let end_page_rect = lines
            .lastObject()
            .map(|line_sel| {
                let r: NSRect = msg_send![&*line_sel, boundsForPage: &*last_page];
                if r.size.width > 0. || r.size.height > 0. { r } else { page_bounds }
            })
            .unwrap_or(page_bounds);
        let end_line_view_rect: NSRect =
            msg_send![&*self.view, convertRect: end_page_rect, fromPage: &*last_page];

        Some(PdfSelectionInfo {
            text,
            raw_text: trimmed_raw.to_owned(),
            has_english,
            page_index,
            page_bounds,
            end_line_view_rect,
        })
    }

    pub unsafe fn add_overlay(
        &mut self,
        controller: &AnyObject,
        page_index: usize,
        page_bounds: NSRect,
        lines: Vec<(String, String)>,
        translation: String,
        error: Option<String>,
    ) {
        // Replace any previous overlay anchored to nearly the same spot on the same page.
        self.overlays.retain(|existing| {
            let same = existing.page_index == page_index
                && (existing.page_bounds.origin.y - page_bounds.origin.y).abs() < 12.
                && (existing.page_bounds.origin.x - page_bounds.origin.x).abs() < 24.;
            if same {
                existing.view.removeFromSuperview();
            }
            !same
        });

        let id = self.next_overlay_id;
        self.next_overlay_id += 1;

        let container = NSView::initWithFrame(NSView::alloc(mtm()), rect(0., 0., 280., 80.));
        container.setIdentifier(Some(&NSString::from_str("browser-pdf-translation")));
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), rect(0., 0., 280., 80.));
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(false);
        scroll.setAutohidesScrollers(true);

        let text_view = NSTextView::initWithFrame(NSTextView::alloc(mtm()), rect(0., 0., 260., 60.));
        text_view.setEditable(false);
        text_view.setSelectable(true);
        text_view.setDrawsBackground(false);
        text_view.setVerticallyResizable(true);
        text_view.setHorizontallyResizable(false);
        text_view.setTextContainerInset(NSSize::new(10., 10.));
        if let Some(tc) = text_view.textContainer() {
            tc.setLineFragmentPadding(2.);
            tc.setWidthTracksTextView(true);
        }
        theme::disable_writing_tools(&text_view);
        scroll.setDocumentView(Some(&text_view));

        let make_btn = |title: &str, action: Sel| {
            let btn = NSButton::buttonWithTitle_target_action(
                &NSString::from_str(title),
                Some(controller),
                Some(action),
                mtm(),
            );
            btn.setBordered(false);
            btn.setTag(id);
            btn.setFont(Some(&font::weighted(11., 0.15)));
            btn.setContentTintColor(Some(&theme::ink_muted()));
            let _: () = msg_send![&btn, setRefusesFirstResponder: true];
            btn
        };
        let copy_btn = make_btn("복사", sel!(copyPdfOverlay:));
        copy_btn.setHidden(error.is_some());
        let close_btn = make_btn("×", sel!(closePdfOverlay:));

        container.addSubview(&scroll);
        container.addSubview(&copy_btn);
        container.addSubview(&close_btn);
        self.view.addSubview(&container);

        let overlay = PdfOverlay {
            id,
            page_index,
            page_bounds,
            view: container,
            scroll,
            text_view,
            copy_btn,
            close_btn,
            translation,
            lines,
            error,
        };
        style_overlay(&overlay);
        self.overlays.push(overlay);
        self.layout_overlays();
    }

    pub unsafe fn copy_overlay(&self, id: isize) {
        if let Some(ov) = self.overlays.iter().find(|o| o.id == id) {
            if !ov.translation.is_empty() {
                let board = NSPasteboard::generalPasteboard();
                board.clearContents();
                board.setString_forType(&NSString::from_str(&ov.translation), NSPasteboardTypeString);
            }
        }
    }

    pub unsafe fn remove_overlay(&mut self, id: isize) {
        if let Some(pos) = self.overlays.iter().position(|o| o.id == id) {
            let ov = self.overlays.remove(pos);
            ov.view.removeFromSuperview();
        }
    }

    pub unsafe fn refresh_theme(&self) {
        for ov in &self.overlays {
            style_overlay(ov);
        }
    }

    pub unsafe fn layout_overlays(&self) {
        let bounds = self.view.bounds();
        if bounds.size.width < 120. || bounds.size.height < 80. {
            for ov in &self.overlays {
                ov.view.setHidden(true);
            }
            return;
        }
        let max_width = (bounds.size.width - 24.).max(OVERLAY_MIN_WIDTH.min(bounds.size.width - 16.));
        let max_height = (bounds.size.height * 0.55).clamp(96., OVERLAY_MAX_HEIGHT);
        for ov in &self.overlays {
            let page: Option<Retained<AnyObject>> =
                msg_send![&*self.document, pageAtIndex: ov.page_index];
            let Some(page) = page else {
                ov.view.setHidden(true);
                continue;
            };
            let anchor: NSRect =
                msg_send![&*self.view, convertRect: ov.page_bounds, fromPage: &*page];
            let visible = anchor.origin.y + anchor.size.height >= -20.
                && anchor.origin.y <= bounds.size.height + 20.;
            if !visible {
                ov.view.setHidden(true);
                continue;
            }
            let width = anchor.size.width.max(OVERLAY_MIN_WIDTH).min(max_width).round();
            ov.text_view.setFrame(rect(0., 0., width, 100.));
            if let Some(tc) = ov.text_view.textContainer() {
                tc.setContainerSize(NSSize::new((width - 24.).max(120.), f64::MAX));
            }
            let measured_h = ov
                .text_view
                .layoutManager()
                .and_then(|lm| {
                    let tc = ov.text_view.textContainer()?;
                    lm.ensureLayoutForTextContainer(&tc);
                    Some(lm.usedRectForTextContainer(&tc).size.height)
                })
                .unwrap_or(44.)
                .ceil();
            let top_bar = 22.;
            let content_h = (measured_h + 20.).max(44.);
            let height = (content_h + top_bar).min(max_height).round();
            let x = anchor
                .origin
                .x
                .clamp(12., (bounds.size.width - width - 12.).max(12.))
                .round();
            let mut y = (anchor.origin.y - height - 6.).round();
            if y < 8. {
                let above = (anchor.origin.y + anchor.size.height + 6.).round();
                if above + height <= bounds.size.height - 8. {
                    y = above;
                } else {
                    y = 8.;
                }
            }
            ov.view.setFrame(rect(x, y, width, height));
            ov.scroll.setFrame(rect(0., 0., width, (height - top_bar).max(24.)));
            ov.text_view.setFrame(rect(0., 0., width, content_h.max(height - top_bar)));
            ov.close_btn.setFrame(rect(width - 26., height - 22., 22., 20.));
            ov.copy_btn.setFrame(rect(width - 62., height - 22., 34., 20.));
            ov.view.setHidden(false);
        }
    }
}

unsafe fn style_overlay(ov: &PdfOverlay) {
    let layer = theme::layer(&ov.view);
    let _: () = msg_send![&layer, setCornerRadius: 10.0f64];
    let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![
        &layer,
        setBackgroundColor: &*NSColor::colorWithSRGBRed_green_blue_alpha(0.99, 0.99, 1.0, 0.96).CGColor()
    ];
    let _: () = msg_send![&layer, setBorderColor: &*theme::accent_glow(0.35).CGColor()];
    let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
    let _: () = msg_send![&layer, setShadowColor: &*theme::lift_shadow_ink().CGColor()];
    let _: () = msg_send![&layer, setShadowOpacity: 0.16f32];
    let _: () = msg_send![&layer, setShadowRadius: 10.0f64];
    let _: () = msg_send![&layer, setShadowOffset: NSSize::new(0., -3.)];

    let attributed = build_overlay_text(ov);
    if let Some(storage) = ov.text_view.textStorage() {
        storage.setAttributedString(&attributed);
    }
}

unsafe fn build_overlay_text(ov: &PdfOverlay) -> Retained<NSMutableAttributedString> {
    let out = NSMutableAttributedString::new();
    let append = |text: &str, font: &NSFont, color: &NSColor, spacing_after: f64, indent: f64| {
        let p = NSMutableParagraphStyle::new();
        p.setLineSpacing(3.5);
        p.setParagraphSpacing(spacing_after);
        p.setFirstLineHeadIndent(indent);
        p.setHeadIndent(indent);
        let chunk = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &NSString::from_str(text),
        );
        let range = NSRange::new(0, chunk.length());
        chunk.addAttribute_value_range(NSFontAttributeName, font, range);
        chunk.addAttribute_value_range(NSForegroundColorAttributeName, color, range);
        chunk.addAttribute_value_range(NSParagraphStyleAttributeName, &p, range);
        out.appendAttributedString(&chunk);
    };

    if let Some(err) = &ov.error {
        append(err, &font::regular(12.5), &NSColor::systemRedColor(), 0., 0.);
        return out;
    }

    let src_font = font::weighted(12.5, 0.15);
    let dst_font = font::regular(12.5);
    let src_color = theme::ink_editor();
    let dst_color = theme::color(0.20, 0.24, 0.36, 0.94);

    if ov.lines.is_empty() {
        append(&ov.translation, &dst_font, &dst_color, 0., 0.);
        return out;
    }
    for (idx, (src, dst)) in ov.lines.iter().enumerate() {
        let last = idx + 1 == ov.lines.len();
        append(&format!("{src}\n"), &src_font, &src_color, 2.5, 0.);
        let dst_line = if last { dst.clone() } else { format!("{dst}\n") };
        append(
            &dst_line,
            &dst_font,
            &dst_color,
            if last { 0. } else { 9. },
            6.,
        );
    }
    out
}

#[derive(Clone, Debug)]
struct PdfLine {
    text: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    font_size: f64,
    bold: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColTag {
    Full,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PdfBlockKind {
    Heading1,
    Heading2,
    Paragraph,
    ListItem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PdfBlock {
    kind: PdfBlockKind,
    text: String,
}

unsafe fn extract_reader_html_with_cancel(
    document: &AnyObject,
    title: &str,
    page_count: usize,
    cancel: &AtomicBool,
) -> Option<String> {
    let limit = page_count.min(MAX_READER_PAGES);
    let mut raw_pages = Vec::with_capacity(limit);
    for idx in 0..limit {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let page_lines = autoreleasepool(|_| {
            let page: Option<Retained<AnyObject>> = msg_send![document, pageAtIndex: idx];
            page.map(|p| extract_page_lines(&p))
        });
        if let Some(lines) = page_lines {
            raw_pages.push(lines);
        }
    }
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    let body_size = estimate_body_font_size(&raw_pages);
    let mut page_blocks = Vec::with_capacity(raw_pages.len());
    for (pw, ph, lines) in raw_pages {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let ordered = order_page_lines(pw, ph, lines);
        let blocks = build_page_blocks(&ordered, body_size);
        page_blocks.push(blocks);
    }
    render_pdf_reader_html(title, page_count, &page_blocks, page_count > limit)
}

unsafe fn extract_reader_html(document: &AnyObject, title: &str, page_count: usize) -> Option<String> {
    let never = AtomicBool::new(false);
    extract_reader_html_with_cancel(document, title, page_count, &never)
}

unsafe fn extract_page_lines(page: &AnyObject) -> (f64, f64, Vec<PdfLine>) {
    let mut box_rect: NSRect = msg_send![page, boundsForBox: 1isize];
    if box_rect.size.width <= 1. || box_rect.size.height <= 1. {
        box_rect = msg_send![page, boundsForBox: 0isize];
    }
    let (pw, ph) = (box_rect.size.width.max(1.), box_rect.size.height.max(1.));
    let full: Option<Retained<NSString>> = msg_send![page, string];
    let Some(full) = full else {
        return (pw, ph, Vec::new());
    };
    let len = full.length();
    if len == 0 {
        return (pw, ph, Vec::new());
    }
    let sel: Option<Retained<AnyObject>> = msg_send![page, selectionForRange: NSRange::new(0, len)];
    let Some(sel) = sel else {
        return (pw, ph, Vec::new());
    };
    let line_sels: Retained<NSArray<AnyObject>> = msg_send![&*sel, selectionsByLine];
    let mut lines = Vec::with_capacity(line_sels.count());
    for i in 0..line_sels.count() {
        let ls = line_sels.objectAtIndex(i);
        let raw_ns: Option<Retained<NSString>> = msg_send![&*ls, string];
        let Some(raw_ns) = raw_ns else { continue };
        let text = collapse_inline_whitespace(&raw_ns.to_string());
        if text.is_empty() {
            continue;
        }
        let b: NSRect = msg_send![&*ls, boundsForPage: page];
        let (mut font_size, mut bold) = (b.size.height.clamp(8.0, 48.0), false);
        let attr: Option<Retained<NSAttributedString>> = msg_send![&*ls, attributedString];
        if let Some(attr) = attr {
            let attr_len = attr.length();
            if attr_len > 0 {
                let s = attr.string().to_string();
                let mut probe_utf16 = 0usize;
                for ch in s.chars() {
                    if !ch.is_whitespace() {
                        break;
                    }
                    probe_utf16 += ch.len_utf16();
                }
                let probe = probe_utf16.min(attr_len - 1);
                let font: Option<Retained<NSFont>> = msg_send![
                    &*attr,
                    attribute: NSFontAttributeName,
                    atIndex: probe,
                    effectiveRange: std::ptr::null_mut::<NSRange>()
                ];
                if let Some(font) = font {
                    let pt = font.pointSize();
                    if pt.is_finite() && pt > 4.0 && pt < 96.0 {
                        font_size = pt;
                    }
                    let traits: u32 = msg_send![&*font.fontDescriptor(), symbolicTraits];
                    // NSFontDescriptorTraitBold = 1 << 1
                    bold = (traits & (1 << 1)) != 0;
                }
            }
        }
        lines.push(PdfLine {
            text,
            x: b.origin.x - box_rect.origin.x,
            y: b.origin.y - box_rect.origin.y,
            w: b.size.width.max(1.0),
            h: b.size.height.max(font_size),
            font_size,
            bold,
        });
    }
    (pw, ph, lines)
}

fn collapse_inline_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn estimate_body_font_size(pages: &[(f64, f64, Vec<PdfLine>)]) -> f64 {
    let mut weights: Vec<(i32, usize)> = Vec::new();
    let mut total = 0usize;
    for (_, _, lines) in pages {
        for line in lines {
            let w = line.text.chars().count();
            if w == 0 {
                continue;
            }
            let bucket = (line.font_size * 10.0).round() as i32;
            weights.push((bucket, w));
            total += w;
        }
    }
    if total == 0 {
        return 11.0;
    }
    weights.sort_by_key(|(b, _)| *b);
    let half = total / 2;
    let mut acc = 0usize;
    for (bucket, w) in weights {
        acc += w;
        if acc >= half {
            return (bucket as f64 / 10.0).clamp(8.0, 24.0);
        }
    }
    11.0
}

fn is_isolated_page_number(line: &PdfLine, page_h: f64) -> bool {
    let in_margin = line.y < page_h * 0.065 || line.y > page_h * 0.935;
    if !in_margin || line.text.len() > 10 {
        return false;
    }
    let digits = line.text.chars().filter(|c| c.is_ascii_digit()).count();
    digits > 0 && line.text.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '–' | '—' | ' ' | '/'))
}

fn merge_same_baseline(mut lines: Vec<PdfLine>, page_w: f64) -> Vec<PdfLine> {
    lines.sort_by(|a, b| {
        b.y.partial_cmp(&a.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut out: Vec<PdfLine> = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(prev) = out.last_mut() {
            let y_tol = prev.h.max(line.h).max(8.0) * 0.42;
            let same_y = (prev.y - line.y).abs() <= y_tol;
            let gap = line.x - (prev.x + prev.w);
            let same_run = same_y && gap >= -4.0 && gap <= page_w * 0.032;
            if same_run {
                let starts_punct = line
                    .text
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '.' | ',' | ';' | ':' | ')' | ']' | '?' | '!'));
                if gap > 1.2 && !starts_punct && !prev.text.ends_with('-') {
                    prev.text.push(' ');
                }
                let prev_len = prev.text.len();
                prev.text.push_str(&line.text);
                let right = (prev.x + prev.w).max(line.x + line.w);
                prev.x = prev.x.min(line.x);
                prev.w = (right - prev.x).max(1.0);
                prev.y = prev.y.min(line.y);
                prev.h = prev.h.max(line.h);
                if line.text.len() > prev_len {
                    prev.font_size = line.font_size;
                }
                prev.bold = prev.bold && line.bold;
                continue;
            }
        }
        out.push(line);
    }
    out
}

fn order_page_lines(page_w: f64, page_h: f64, raw_lines: Vec<PdfLine>) -> Vec<(ColTag, PdfLine)> {
    let filtered: Vec<PdfLine> = raw_lines
        .into_iter()
        .filter(|l| !is_isolated_page_number(l, page_h))
        .collect();
    let merged = merge_same_baseline(filtered, page_w);
    if merged.is_empty() {
        return Vec::new();
    }
    let mid = page_w * 0.5;
    let margin = page_w * 0.025;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut full = Vec::new();
    for line in merged {
        if line.w < page_w * 0.48 && line.x + line.w <= mid + margin {
            left.push(line);
        } else if line.w < page_w * 0.48 && line.x >= mid - margin {
            right.push(line);
        } else {
            full.push(line);
        }
    }
    let two_col = left.len() >= 3 && right.len() >= 3 && {
        let l_min = left.iter().map(|l| l.y).fold(f64::INFINITY, f64::min);
        let l_max = left.iter().map(|l| l.y).fold(f64::NEG_INFINITY, f64::max);
        let r_min = right.iter().map(|l| l.y).fold(f64::INFINITY, f64::min);
        let r_max = right.iter().map(|l| l.y).fold(f64::NEG_INFINITY, f64::max);
        l_max > r_min && r_max > l_min
    };
    if !two_col {
        let mut all = Vec::with_capacity(left.len() + right.len() + full.len());
        all.extend(left);
        all.extend(right);
        all.extend(full);
        all.sort_by(|a, b| {
            b.y.partial_cmp(&a.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        return all.into_iter().map(|l| (ColTag::Full, l)).collect();
    }

    let sort_top_down = |v: &mut Vec<PdfLine>| {
        v.sort_by(|a, b| {
            b.y.partial_cmp(&a.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
    };
    sort_top_down(&mut full);
    sort_top_down(&mut left);
    sort_top_down(&mut right);

    // Emit horizontal bands separated by full-width lines (titles, wide figures, footnotes).
    let mut out = Vec::with_capacity(left.len() + right.len() + full.len());
    let mut upper_y = f64::INFINITY;
    for f_line in full {
        let lower_y = f_line.y;
        for l in left.iter().filter(|l| l.y < upper_y && l.y >= lower_y) {
            out.push((ColTag::Left, l.clone()));
        }
        for r in right.iter().filter(|r| r.y < upper_y && r.y >= lower_y) {
            out.push((ColTag::Right, r.clone()));
        }
        out.push((ColTag::Full, f_line));
        upper_y = lower_y;
    }
    for l in left.into_iter().filter(|l| l.y < upper_y) {
        out.push((ColTag::Left, l));
    }
    for r in right.into_iter().filter(|r| r.y < upper_y) {
        out.push((ColTag::Right, r));
    }
    out
}

fn append_wrapped_text(buf: &mut String, line: &str) {
    if buf.is_empty() {
        buf.push_str(line);
        return;
    }
    if buf.ends_with('-')
        && !buf.ends_with("--")
        && line.chars().next().is_some_and(|c| c.is_ascii_lowercase())
    {
        buf.pop();
        buf.push_str(line);
    } else {
        buf.push(' ');
        buf.push_str(line);
    }
}

fn ends_sentence(text: &str) -> bool {
    let t = text.trim_end_matches(|c| matches!(c, '"' | '\'' | '”' | '’' | ')' | ']'));
    t.ends_with('.') || t.ends_with('?') || t.ends_with('!') || t.ends_with(':')
}

fn is_bullet_line(text: &str) -> bool {
    for prefix in ["• ", "◦ ", "▪ ", "▪", "● ", "- ", "– ", "— ", "* "] {
        if text.starts_with(prefix) {
            return true;
        }
    }
    false
}

fn classify_line_kind(line: &PdfLine, body_size: f64) -> PdfBlockKind {
    let chars = line.text.chars().count();
    if line.font_size >= body_size * 1.36 && chars <= 200 {
        return PdfBlockKind::Heading1;
    }
    if line.font_size >= body_size * 1.15 && chars <= 180 {
        return PdfBlockKind::Heading2;
    }
    if line.bold
        && chars <= 110
        && !line.text.ends_with(',')
        && !line.text.ends_with(';')
        && !is_bullet_line(&line.text)
    {
        return PdfBlockKind::Heading2;
    }
    if is_bullet_line(&line.text) {
        return PdfBlockKind::ListItem;
    }
    PdfBlockKind::Paragraph
}

fn build_page_blocks(ordered: &[(ColTag, PdfLine)], body_size: f64) -> Vec<PdfBlock> {
    if ordered.is_empty() {
        return Vec::new();
    }
    let mut gaps = Vec::new();
    for pair in ordered.windows(2) {
        if pair[0].0 == pair[1].0 {
            let g = pair[0].1.y - pair[1].1.y;
            if g >= body_size * 0.85 && g <= body_size * 2.2 {
                gaps.push(g);
            }
        }
    }
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let typical_gap = if gaps.is_empty() {
        body_size * 1.3
    } else {
        gaps[gaps.len() / 2]
    }
    .clamp(body_size * 1.05, body_size * 1.65);

    let col_bounds = |tag: ColTag| -> (f64, f64) {
        let mut xs: Vec<f64> = ordered.iter().filter(|(t, _)| *t == tag).map(|(_, l)| l.x).collect();
        let mut rights: Vec<f64> = ordered
            .iter()
            .filter(|(t, _)| *t == tag)
            .map(|(_, l)| l.x + l.w)
            .collect();
        if xs.is_empty() {
            return (0.0, 500.0);
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        rights.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let left_x = xs[xs.len() / 4];
        let right_x = rights[(rights.len() * 3) / 4];
        (left_x, right_x)
    };
    let bounds_full = col_bounds(ColTag::Full);
    let bounds_left = col_bounds(ColTag::Left);
    let bounds_right = col_bounds(ColTag::Right);
    let bounds_for = |tag: ColTag| match tag {
        ColTag::Full => bounds_full,
        ColTag::Left => bounds_left,
        ColTag::Right => bounds_right,
    };

    let mut blocks: Vec<PdfBlock> = Vec::new();
    let mut prev_tag: Option<ColTag> = None;
    let mut prev_line: Option<&PdfLine> = None;

    for (tag, line) in ordered {
        let kind = classify_line_kind(line, body_size);
        let (col_left, col_right) = bounds_for(*tag);

        let should_join = if let (Some(last), Some(p_tag), Some(p_line)) =
            (blocks.last(), prev_tag, prev_line)
        {
            if kind == PdfBlockKind::ListItem {
                false
            } else if matches!(kind, PdfBlockKind::Heading1 | PdfBlockKind::Heading2) {
                // Multi-line heading continuation when same column & close spacing.
                last.kind == kind
                    && p_tag == *tag
                    && (p_line.y - line.y) <= line.font_size * 1.65
                    && (p_line.y - line.y) >= 0.0
            } else if last.kind == PdfBlockKind::Paragraph || last.kind == PdfBlockKind::ListItem {
                if p_tag == *tag {
                    let gap = p_line.y - line.y;
                    let indented = line.x - col_left > body_size * 1.15;
                    let prev_short = (p_line.x + p_line.w) < col_right - body_size * 3.2;
                    gap >= -2.0
                        && gap <= typical_gap * 1.48
                        && !(indented && (prev_short || ends_sentence(&p_line.text)))
                        && !(prev_short && ends_sentence(&p_line.text) && gap > typical_gap * 1.08)
                } else if p_tag == ColTag::Left && *tag == ColTag::Right {
                    // Seamlessly join a sentence that wraps from bottom of Left column to top of Right column.
                    !ends_sentence(&last.text)
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if should_join {
            if let Some(last) = blocks.last_mut() {
                append_wrapped_text(&mut last.text, &line.text);
            }
        } else {
            blocks.push(PdfBlock {
                kind,
                text: line.text.clone(),
            });
        }
        prev_tag = Some(*tag);
        prev_line = Some(line);
    }
    blocks
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_pdf_reader_html(
    title: &str,
    page_count: usize,
    pages: &[Vec<PdfBlock>],
    truncated: bool,
) -> Option<String> {
    let text_chars: usize = pages
        .iter()
        .flat_map(|p| p.iter())
        .map(|b| {
            b.text
                .chars()
                .filter(|c| c.is_alphanumeric() || ('\u{AC00}'..='\u{D7A3}').contains(c))
                .count()
        })
        .sum();
    if text_chars < 40 {
        return None;
    }

    let mut body = String::with_capacity(text_chars * 2 + 2048);
    body.push_str("<header class=\"doc-head\">");
    body.push_str("<div class=\"doc-meta\"><span class=\"badge\">PDF 읽기 모드</span>");
    body.push_str(&format!("<span class=\"pages\">{page_count}페이지</span></div>"));
    body.push_str(&format!("<h1 class=\"doc-title\">{}</h1>", escape_html(title)));
    body.push_str("<p class=\"doc-hint\">영문 문장을 드래그하면 일반 웹페이지처럼 본문 안쪽에 문장별 번역이 들어갑니다. 수식·그림 원본은 주소창의 ‘원본 PDF’에서 볼 수 있어요.</p>");
    body.push_str("</header>");

    let mut in_list = false;
    for (idx, blocks) in pages.iter().enumerate() {
        if blocks.is_empty() {
            continue;
        }
        if idx > 0 {
            if in_list {
                body.push_str("</ul>");
                in_list = false;
            }
            body.push_str(&format!(
                "<div class=\"page-break\" aria-label=\"{}페이지\"><span>p. {}</span></div>",
                idx + 1,
                idx + 1
            ));
        }
        for block in blocks {
            if block.kind == PdfBlockKind::ListItem {
                if !in_list {
                    body.push_str("<ul>");
                    in_list = true;
                }
                let cleaned = block
                    .text
                    .trim_start_matches(['•', '◦', '▪', '●', '-', '–', '—', '*'])
                    .trim_start();
                body.push_str(&format!("<li>{}</li>", escape_html(cleaned)));
                continue;
            }
            if in_list {
                body.push_str("</ul>");
                in_list = false;
            }
            match block.kind {
                PdfBlockKind::Heading1 => {
                    body.push_str(&format!("<h2>{}</h2>", escape_html(&block.text)));
                }
                PdfBlockKind::Heading2 => {
                    body.push_str(&format!("<h3>{}</h3>", escape_html(&block.text)));
                }
                PdfBlockKind::Paragraph => {
                    body.push_str(&format!("<p>{}</p>", escape_html(&block.text)));
                }
                PdfBlockKind::ListItem => unreachable!(),
            }
        }
    }
    if in_list {
        body.push_str("</ul>");
    }
    if truncated {
        body.push_str(&format!(
            "<p class=\"doc-notice\">처음 {MAX_READER_PAGES}페이지만 읽기 모드로 표시했습니다. 이후 페이지는 주소창의 ‘원본 PDF’ 보기에서 확인할 수 있습니다.</p>"
        ));
    }

    Some(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{title}</title>\
         <style>\
         :root{{color-scheme:light;}}\
         *{{box-sizing:border-box;}}\
         body{{margin:0;background:#ffffff;color:#171826;\
           font:15.5px/1.72 -apple-system,BlinkMacSystemFont,\"Apple SD Gothic Neo\",\"Helvetica Neue\",sans-serif;\
           -webkit-font-smoothing:antialiased;}}\
         main{{max-width:720px;margin:0 auto;padding:24px 26px 84px;}}\
         .doc-head{{padding-bottom:16px;margin-bottom:20px;border-bottom:1px solid #eceef5;}}\
         .doc-meta{{display:flex;align-items:center;gap:8px;margin-bottom:8px;font-size:12px;color:#6c7288;}}\
         .badge{{display:inline-block;padding:2px 8px;border-radius:999px;background:#f1f3fa;color:#3d4663;font-weight:600;}}\
         .doc-title{{margin:0 0 8px;font-size:20px;line-height:1.35;font-weight:700;color:#121420;word-break:break-word;}}\
         .doc-hint{{margin:0;font-size:12.5px;line-height:1.5;color:#787f96;}}\
         h2{{margin:26px 0 10px;font-size:18px;line-height:1.4;font-weight:700;color:#141624;}}\
         h3{{margin:20px 0 8px;font-size:16px;line-height:1.45;font-weight:650;color:#1c2033;}}\
         p{{margin:0 0 13px;word-break:break-word;}}\
         ul{{margin:0 0 14px;padding-left:20px;}}\
         li{{margin:0 0 6px;}}\
         .page-break{{display:flex;align-items:center;gap:10px;margin:26px 0 18px;color:#9399ae;font-size:11.5px;user-select:none;}}\
         .page-break::before,.page-break::after{{content:\"\";flex:1;height:1px;background:#eceef5;}}\
         .doc-notice{{margin-top:24px;padding:12px 14px;border-radius:10px;background:#f7f8fc;color:#5c637a;font-size:13px;}}\
         </style></head><body><main>{body}</main></body></html>",
        title = escape_html(title),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_pdf_hyphenation_and_column_wraps() {
        let raw = "Case-based rea-\nsoning helps stu-\ndents solve\ncomplex tasks.\n\nSecond para-\ngraph starts here.";
        assert_eq!(
            normalize_pdf_text(raw),
            "Case-based reasoning helps students solve complex tasks.\n\nSecond paragraph starts here."
        );
    }

    #[test]
    fn detects_pdf_mime_and_urls() {
        assert!(is_pdf_mime("application/pdf", "https://arxiv.org/pdf/2301.00001"));
        assert!(is_pdf_mime("application/octet-stream", "https://example.org/itknows.pdf?download=1"));
        assert!(!is_pdf_mime("text/html", "https://example.org/article"));
        assert_eq!(filename_from_url("https://intranet.csc.liv.ac.uk/~tbc/publications/itknows.pdf"), "itknows.pdf");
    }

    #[test]
    fn english_filter_matches_browser_js() {
        assert!(has_english_to_translate("Mitochondria generate ATP."));
        assert!(!has_english_to_translate("한글 본문입니다."));
    }

    #[test]
    fn reader_orders_two_column_paper_and_joins_column_wrap() {
        let lines = vec![
            // Full-width title
            PdfLine { text: "Knowledge Graphs in Education".into(), x: 72., y: 720., w: 460., h: 18., font_size: 18., bold: true },
            // Left column (3 lines, ending mid-sentence with hyphen)
            PdfLine { text: "1. Introduction".into(), x: 54., y: 660., w: 120., h: 12., font_size: 12., bold: true },
            PdfLine { text: "Mitochondria generate ATP through".into(), x: 54., y: 640., w: 220., h: 10., font_size: 10., bold: false },
            PdfLine { text: "cellular respiration and regula-".into(), x: 54., y: 626., w: 220., h: 10., font_size: 10., bold: false },
            // Right column (3 lines, continuing sentence then starting new paragraph)
            PdfLine { text: "tion of metabolism in cells.".into(), x: 320., y: 660., w: 220., h: 10., font_size: 10., bold: false },
            PdfLine { text: "Second paragraph explains more.".into(), x: 320., y: 632., w: 220., h: 10., font_size: 10., bold: false },
            PdfLine { text: "It adds further evidence.".into(), x: 320., y: 618., w: 180., h: 10., font_size: 10., bold: false },
            // Isolated page number at bottom
            PdfLine { text: "1".into(), x: 300., y: 20., w: 8., h: 10., font_size: 10., bold: false },
        ];
        let ordered = order_page_lines(612., 792., lines);
        let blocks = build_page_blocks(&ordered, 10.);
        assert_eq!(blocks.len(), 4, "{blocks:?}");
        assert_eq!(blocks[0].kind, PdfBlockKind::Heading1);
        assert_eq!(blocks[0].text, "Knowledge Graphs in Education");
        assert_eq!(blocks[1].kind, PdfBlockKind::Heading2);
        assert_eq!(blocks[1].text, "1. Introduction");
        assert_eq!(
            blocks[2].text,
            "Mitochondria generate ATP through cellular respiration and regulation of metabolism in cells."
        );
        assert_eq!(blocks[3].text, "Second paragraph explains more. It adds further evidence.");

        let html = render_pdf_reader_html("itknows.pdf", 1, &[blocks], false).expect("reader html");
        assert!(html.contains("Knowledge Graphs in Education"));
        assert!(html.contains("regulation of metabolism in cells."));
    }

    #[test]
    fn scanned_pdf_without_text_returns_none_for_reader() {
        let html = render_pdf_reader_html("scan.pdf", 3, &[Vec::new(), Vec::new()], false);
        assert!(html.is_none());
    }
}
