//! Track 3 UI benchmark harness:
//! 1. Multi-turn conversation load (20 turns: 18 rich markdown/code/table/link + 2 mermaid turns)
//! 2. Streaming simulation (2,000-char markdown answer in 100 chunks after 10 prior turns)
//! 3. Cascading bubble re-update check (chat_messages.rs)
//!
//! Run: cargo run --release --locked --manifest-path app/ui/Cargo.toml --example bench_track3

#![allow(deprecated, dead_code)]

#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/scrollbar.rs"]
mod scrollbar;
#[path = "../src/font.rs"]
mod font;
#[path = "../src/editor.rs"]
mod editor;
#[path = "../src/pdf_annotations.rs"]
mod pdf_annotations;
#[path = "../src/pdf_save.rs"]
mod pdf_save;
#[path = "../src/pdf_session.rs"]
mod pdf_session;
#[path = "../src/chat_rich_text.rs"]
mod chat_rich_text;
#[path = "../src/chat_messages.rs"]
mod chat_messages;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
fn strv(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}
fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().unwrap()
}
unsafe fn view(frame: NSRect) -> Retained<NSView> {
    NSView::initWithFrame(NSView::alloc(mtm()), frame)
}
unsafe fn text_label(text: &str, frame: NSRect, size: f64, bold: bool) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm());
    label.setFrame(frame);
    let font = if bold {
        font::bold(size)
    } else {
        font::regular(size)
    };
    label.setFont(Some(&font));
    label.setTextColor(Some(&theme::ink_editor()));
    label
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterFontsForURL(
        font_url: *const AnyObject,
        scope: u32,
        error: *mut *const AnyObject,
    ) -> bool;
}

// --- Process RSS via mach_task_basic_info ---
#[repr(C)]
#[derive(Default)]
struct MachTimeValue {
    seconds: i32,
    microseconds: i32,
}

#[repr(C)]
#[derive(Default)]
struct MachTaskBasicInfo {
    virtual_size: u64,
    resident_size: u64,
    resident_size_max: u64,
    user_time: MachTimeValue,
    system_time: MachTimeValue,
    policy: i32,
    suspend_count: i32,
}

unsafe extern "C" {
    fn mach_task_self() -> u32;
    fn task_info(
        target_task: u32,
        flavor: u32,
        task_info_out: *mut MachTaskBasicInfo,
        task_info_out_cnt: *mut u32,
    ) -> i32;
}

fn rss_mib() -> f64 {
    const MACH_TASK_BASIC_INFO: u32 = 20;
    let mut info = MachTaskBasicInfo::default();
    let mut count = (std::mem::size_of::<MachTaskBasicInfo>() / std::mem::size_of::<u32>()) as u32;
    let kr = unsafe { task_info(mach_task_self(), MACH_TASK_BASIC_INFO, &mut info, &mut count) };
    if kr == 0 {
        info.resident_size as f64 / (1024.0 * 1024.0)
    } else {
        0.0
    }
}

// --- Obj-C runtime instrumentation for WKWebView and NSTextView ---
#[repr(C)]
struct ObjcMethod {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn class_getInstanceMethod(cls: *const AnyClass, name: Sel) -> *mut ObjcMethod;
    fn method_setImplementation(m: *mut ObjcMethod, imp: Imp) -> Imp;
}

static WKWEBVIEW_CREATED: AtomicUsize = AtomicUsize::new(0);
static WKWEBVIEW_LIVE: AtomicUsize = AtomicUsize::new(0);
static LOAD_HTML_CALLS: AtomicUsize = AtomicUsize::new(0);
static LOAD_HTML_BYTES: AtomicUsize = AtomicUsize::new(0);
static LOAD_HTML_FIRST_BYTES: AtomicUsize = AtomicUsize::new(0);
static JS_EVAL_CALLS: AtomicUsize = AtomicUsize::new(0);
static JS_EVAL_BYTES: AtomicUsize = AtomicUsize::new(0);
static TEXTVIEW_SET_STRING_CALLS: AtomicUsize = AtomicUsize::new(0);
static TEXTSTORAGE_REPLACE_CALLS: AtomicUsize = AtomicUsize::new(0);
static TEXTSTORAGE_REPLACE_UTF16_CHARS: AtomicUsize = AtomicUsize::new(0);

static mut ORIG_WK_INIT: Option<
    unsafe extern "C" fn(*mut AnyObject, Sel, NSRect, *const AnyObject) -> *mut AnyObject,
> = None;
static mut ORIG_WK_DEALLOC: Option<unsafe extern "C" fn(*mut AnyObject, Sel)> = None;
static mut ORIG_WK_LOAD_HTML: Option<
    unsafe extern "C" fn(*mut AnyObject, Sel, *const NSString, *const AnyObject) -> *mut AnyObject,
> = None;
static mut ORIG_WK_EVAL_JS: Option<
    unsafe extern "C" fn(*mut AnyObject, Sel, *const NSString, *const AnyObject),
> = None;
static mut ORIG_TV_SET_STRING: Option<
    unsafe extern "C" fn(*mut AnyObject, Sel, *const NSString),
> = None;
static mut ORIG_TS_REPLACE: Option<
    unsafe extern "C" fn(*mut AnyObject, Sel, NSRange, *const NSAttributedString),
> = None;

unsafe extern "C" fn hook_wk_init(
    this: *mut AnyObject,
    cmd: Sel,
    frame: NSRect,
    config: *const AnyObject,
) -> *mut AnyObject {
    WKWEBVIEW_CREATED.fetch_add(1, Ordering::Relaxed);
    WKWEBVIEW_LIVE.fetch_add(1, Ordering::Relaxed);
    ORIG_WK_INIT.unwrap()(this, cmd, frame, config)
}

unsafe extern "C" fn hook_wk_dealloc(this: *mut AnyObject, cmd: Sel) {
    let _ = WKWEBVIEW_LIVE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
        Some(v.saturating_sub(1))
    });
    ORIG_WK_DEALLOC.unwrap()(this, cmd);
}

unsafe extern "C" fn hook_wk_load_html(
    this: *mut AnyObject,
    cmd: Sel,
    html: *const NSString,
    base_url: *const AnyObject,
) -> *mut AnyObject {
    if !html.is_null() {
        let len = (*html).len();
        LOAD_HTML_CALLS.fetch_add(1, Ordering::Relaxed);
        LOAD_HTML_BYTES.fetch_add(len, Ordering::Relaxed);
        let _ = LOAD_HTML_FIRST_BYTES.compare_exchange(0, len, Ordering::Relaxed, Ordering::Relaxed);
    }
    ORIG_WK_LOAD_HTML.unwrap()(this, cmd, html, base_url)
}

unsafe extern "C" fn hook_wk_eval_js(
    this: *mut AnyObject,
    cmd: Sel,
    script: *const NSString,
    handler: *const AnyObject,
) {
    if !script.is_null() {
        let len = (*script).len();
        JS_EVAL_CALLS.fetch_add(1, Ordering::Relaxed);
        JS_EVAL_BYTES.fetch_add(len, Ordering::Relaxed);
    }
    ORIG_WK_EVAL_JS.unwrap()(this, cmd, script, handler);
}

unsafe extern "C" fn hook_tv_set_string(
    this: *mut AnyObject,
    cmd: Sel,
    string: *const NSString,
) {
    TEXTVIEW_SET_STRING_CALLS.fetch_add(1, Ordering::Relaxed);
    ORIG_TV_SET_STRING.unwrap()(this, cmd, string);
}

unsafe extern "C" fn hook_ts_replace(
    this: *mut AnyObject,
    cmd: Sel,
    range: NSRange,
    attr: *const NSAttributedString,
) {
    TEXTSTORAGE_REPLACE_CALLS.fetch_add(1, Ordering::Relaxed);
    if !attr.is_null() {
        TEXTSTORAGE_REPLACE_UTF16_CHARS.fetch_add((*attr).length(), Ordering::Relaxed);
    }
    ORIG_TS_REPLACE.unwrap()(this, cmd, range, attr);
}

unsafe fn install_hooks() {
    let wk_cls = AnyClass::get(c"WKWebView").expect("WKWebView class");
    let m_init = class_getInstanceMethod(wk_cls, sel!(initWithFrame:configuration:));
    if !m_init.is_null() {
        let orig = method_setImplementation(m_init, std::mem::transmute::<*const (), Imp>(hook_wk_init as *const ()));
        ORIG_WK_INIT = Some(std::mem::transmute(orig));
    }
    let m_dealloc = class_getInstanceMethod(wk_cls, sel!(dealloc));
    if !m_dealloc.is_null() {
        let orig = method_setImplementation(m_dealloc, std::mem::transmute::<*const (), Imp>(hook_wk_dealloc as *const ()));
        ORIG_WK_DEALLOC = Some(std::mem::transmute(orig));
    }
    let m_load = class_getInstanceMethod(wk_cls, sel!(loadHTMLString:baseURL:));
    if !m_load.is_null() {
        let orig = method_setImplementation(m_load, std::mem::transmute::<*const (), Imp>(hook_wk_load_html as *const ()));
        ORIG_WK_LOAD_HTML = Some(std::mem::transmute(orig));
    }
    let m_eval = class_getInstanceMethod(wk_cls, sel!(evaluateJavaScript:completionHandler:));
    if !m_eval.is_null() {
        let orig = method_setImplementation(m_eval, std::mem::transmute::<*const (), Imp>(hook_wk_eval_js as *const ()));
        ORIG_WK_EVAL_JS = Some(std::mem::transmute(orig));
    }

    let tv_cls = NSTextView::class();
    let m_set_str = class_getInstanceMethod(tv_cls, sel!(setString:));
    if !m_set_str.is_null() {
        let orig = method_setImplementation(m_set_str, std::mem::transmute::<*const (), Imp>(hook_tv_set_string as *const ()));
        ORIG_TV_SET_STRING = Some(std::mem::transmute(orig));
    }

    let probe_tv = NSTextView::initWithFrame(NSTextView::alloc(mtm()), rect(0., 0., 10., 10.));
    if let Some(storage) = probe_tv.textStorage() {
        let ts_cls = storage.class();
        let m_replace = class_getInstanceMethod(
            ts_cls,
            sel!(replaceCharactersInRange:withAttributedString:),
        );
        if !m_replace.is_null() {
            let orig = method_setImplementation(
                m_replace,
                std::mem::transmute::<*const (), Imp>(hook_ts_replace as *const ()),
            );
            ORIG_TS_REPLACE = Some(std::mem::transmute(orig));
        }
    }
}

fn reset_op_counters() {
    LOAD_HTML_CALLS.store(0, Ordering::Relaxed);
    LOAD_HTML_BYTES.store(0, Ordering::Relaxed);
    LOAD_HTML_FIRST_BYTES.store(0, Ordering::Relaxed);
    JS_EVAL_CALLS.store(0, Ordering::Relaxed);
    JS_EVAL_BYTES.store(0, Ordering::Relaxed);
    TEXTVIEW_SET_STRING_CALLS.store(0, Ordering::Relaxed);
    TEXTSTORAGE_REPLACE_CALLS.store(0, Ordering::Relaxed);
    TEXTSTORAGE_REPLACE_UTF16_CHARS.store(0, Ordering::Relaxed);
    chat_rich_text::reset_perf_counters();
}

unsafe fn count_ready_diagram_images(root: &NSView) -> usize {
    let img_cls = NSImageView::class();
    let mut count = 0;
    let is_img: bool = msg_send![root, isKindOfClass: img_cls];
    if is_img && !root.isHidden() {
        let img: Option<Retained<NSImage>> = msg_send![root, image];
        if img.is_some() {
            count += 1;
        }
    }
    for child in root.subviews().iter() {
        count += count_ready_diagram_images(&child);
    }
    count
}

unsafe fn count_wkwebviews_in_tree(root: &NSView) -> usize {
    let wk_cls = AnyClass::get(c"WKWebView").unwrap();
    let mut count = 0;
    let is_wk: bool = msg_send![root, isKindOfClass: wk_cls];
    if is_wk {
        count += 1;
    }
    for child in root.subviews().iter() {
        count += count_wkwebviews_in_tree(&child);
    }
    count
}

unsafe fn count_ready_wkwebviews_in_tree(root: &NSView) -> (usize, usize) {
    let wk_cls = AnyClass::get(c"WKWebView").unwrap();
    let mut total = 0;
    let mut ready = 0;
    let is_wk: bool = msg_send![root, isKindOfClass: wk_cls];
    if is_wk {
        total += 1;
        let title: Option<Retained<NSString>> = msg_send![root, title];
        if title.is_some_and(|t| t.to_string().starts_with("stology:")) {
            ready += 1;
        }
    }
    for child in root.subviews().iter() {
        let (t, r) = count_ready_wkwebviews_in_tree(&child);
        total += t;
        ready += r;
    }
    (total, ready)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct DummyTarget;
    unsafe impl NSObjectProtocol for DummyTarget {}
    impl DummyTarget {
        #[unsafe(method(chatAction:))]
        fn chat_action(&self, _sender: &AnyObject) {}
    }
);

fn rich_markdown_turn(idx: usize) -> String {
    format!(
        "## {idx}. 세포 호흡과 에너지 대사 정리\n\n\
        미토콘드리아의 **전자전달계**는 `NADH`와 *FADH2*에서 전자를 받아 산소로 전달합니다. \
        자세한 안내는 [참고 문서](https://example.org/bio/{idx}) 및 https://example.org/notes/{idx} 에서 볼 수 있습니다.\n\n\
        - 복합체 I: NADH 탈수소효소\n\
        - 복합체 II: 숙신산 탈수소효소\n\
        - [x] 핵심 경로 확인 #{idx}\n\n\
        | 단계 | 장소 | 생성 ATP |\n\
        |---|---|---|\n\
        | 해당과정 | 세포질 | 2 |\n\
        | 시트르산 회로 | 기질 | 2 |\n\
        | 산화적 인산화 | 내막 | 28 |\n\n\
        ```rust\n\
        pub fn atp_yield_{idx}(cycles: usize) -> usize {{\n\
            let base = 32;\n\
            cycles * base + {idx}\n\
        }}\n\
        ```\n\n\
        > 시험 포인트 #{idx}: 산소가 최종 전자 수용체 역할을 합니다.\n"
    )
}

fn mermaid_turn(idx: usize) -> String {
    format!(
        "### {idx}. 대사 경로 다이어그램\n\n\
        아래 다이어그램은 포도당에서 ATP까지의 흐름을 나타냅니다.\n\n\
        ```mermaid\n\
        flowchart TD\n\
          G[포도당 #{idx}] --> P[피루브산]\n\
          P --> A[아세틸-CoA]\n\
          A --> K[시트르산 회로]\n\
          K --> E[전자전달계 & ATP]\n\
        ```\n\n\
        각 단계의 효소 조절도 함께 확인하세요.\n"
    )
}

fn build_20_turns() -> Value {
    let mut turns = Vec::with_capacity(20);
    for i in 0..20 {
        let answer = if i == 4 || i == 14 {
            mermaid_turn(i)
        } else {
            rich_markdown_turn(i)
        };
        turns.push(json!({
            "id": format!("turn-{i:02}"),
            "run_id": format!("run-{i:02}"),
            "user": format!("질문 #{i}: 세포 호흡 단계와 핵심 반응을 정리해 주세요."),
            "answer": answer,
            "state": "completed",
            "error": "",
            "mark": "",
            "distill": "",
            "images": 0,
            "context": null,
            "followup": null
        }));
    }
    json!({ "turns": turns })
}

fn build_10_turns() -> Value {
    let mut turns = Vec::with_capacity(10);
    for i in 0..10 {
        turns.push(json!({
            "id": format!("prior-{i:02}"),
            "run_id": format!("prior-run-{i:02}"),
            "user": format!("이전 질문 #{i}: 주요 개념을 요약해 주세요."),
            "answer": rich_markdown_turn(i),
            "state": "completed",
            "error": "",
            "mark": "",
            "distill": "",
            "images": 0,
            "context": null,
            "followup": null
        }));
    }
    json!({ "turns": turns })
}

fn build_streaming_answer_2000() -> String {
    let base = concat!(
        "# 스트리밍 학습 정리: 산화적 인산화\n\n",
        "**화학삼투**는 내막을 경계로 형성된 `H+` 농도 기울기를 이용해 ATP를 합성하는 메커니즘입니다.\n\n",
        "## 핵심 요약\n",
        "1. NADH 1분자는 약 2.5 ATP를 생성합니다.\n",
        "2. FADH2 1분자는 약 1.5 ATP를 생성합니다.\n",
        "3. 산소가 없으면 전자전달계가 멈추어 발효로 전환됩니다.\n\n",
        "- [x] 미토콘드리아 구조 확인\n",
        "- [ ] 짝풀림제(uncoupler) 효과 복습\n\n",
        "| 운반체 | 유입 위치 | 상대적 ATP 수율 |\n",
        "|---|---|---|\n",
        "| NADH | 복합체 I | 2.5 |\n",
        "| FADH2 | 복합체 II | 1.5 |\n\n",
        "```rust\n",
        "fn estimate_atp(nadh: f64, fadh2: f64) -> f64 {\n",
        "    // 산화적 인산화에서의 근사 환산 비율\n",
        "    nadh * 2.5 + fadh2 * 1.5\n",
        "}\n",
        "```\n\n",
        "참고 링크: [생화학 노트](https://example.org/biochem/oxphos) 및 https://example.org/atp-synthase\n\n",
        "> 요약: 전자 전달과 양성자 펌핑이 짝지어져 ATP 합성효소를 구동합니다.\n\n",
    );
    let mut out = String::from(base);
    while out.chars().count() < 2000 {
        out.push_str("전자전달계 복합체 I, III, IV는 양성자를 막간공간으로 능동 수송하며 전기화학적 기울기를 유지합니다. ");
    }
    out.chars().take(2000).collect()
}

fn percentile(mut samples: Vec<f64>, p: usize) -> f64 {
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    samples[(samples.len() * p / 100).min(samples.len().saturating_sub(1))]
}

unsafe fn pump_runloop(seconds: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(seconds));
}

fn main() {
    unsafe {
        let mtm = mtm();
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        // Register bundled SUIT fonts so text measurement matches app behavior.
        for weight in ["Regular", "Medium", "SemiBold", "Bold"] {
            let path = format!("{}/../assets/fonts/SUIT-{weight}.otf", env!("CARGO_MANIFEST_DIR"));
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path));
            assert!(
                CTFontManagerRegisterFontsForURL(Retained::as_ptr(&url).cast(), 1, std::ptr::null_mut()),
                "SUIT font missing: {path}"
            );
        }

        install_hooks();

        let frame = rect(0., 0., 460., 760.);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);

        let menu = NSMenu::new(mtm);
        let target: Retained<DummyTarget> = msg_send![DummyTarget::alloc(mtm), init];
        let target_obj: &AnyObject = &*Retained::cast_unchecked::<AnyObject>(target.clone());

        let mut messages = chat_messages::Messages::new(&menu);
        messages.frame(rect(0., 0., 460., 700.));
        window.setContentView(Some(&messages.scroll));
        window.orderBack(None);
        window.contentView().unwrap().layoutSubtreeIfNeeded();

        let rss_before_mib = rss_mib();

        // =========================================================================
        // 1. Multi-turn conversation load (20 turns: 18 rich MD + 2 Mermaid)
        // =========================================================================
        reset_op_counters();
        WKWEBVIEW_CREATED.store(0, Ordering::Relaxed);
        let data_20 = build_20_turns();

        let t_load_start = Instant::now();
        let t_first_update = Instant::now();
        let _ = messages.update(&data_20, None, "codex", target_obj);
        let initial_update_ms = t_first_update.elapsed().as_secs_f64() * 1000.0;

        // Pump RunLoop for WebKit initialization + ResizeObserver + Mermaid SVG settlement
        let settle_deadline = Instant::now() + Duration::from_secs(12);
        let mut last_evals = JS_EVAL_CALLS.load(Ordering::Relaxed);
        let mut quiet_ticks = 0usize;
        let mut settle_ticks = 0usize;
        let mut all_webviews_ready = false;

        while Instant::now() < settle_deadline {
            pump_runloop(0.02);
            settle_ticks += 1;
            let mut changed = messages.update(&data_20, None, "codex", target_obj);
            changed |= messages.poll_diagrams();
            let (wv_total, wv_ready) = count_ready_wkwebviews_in_tree(&messages.scroll);
            let ready_diagrams = count_ready_diagram_images(&messages.scroll);
            let cur_evals = JS_EVAL_CALLS.load(Ordering::Relaxed);
            if wv_total > 0 && wv_ready == wv_total {
                all_webviews_ready = true;
            }
            if !changed
                && cur_evals == last_evals
                && (wv_total == 0 || (all_webviews_ready && ready_diagrams >= 2))
            {
                quiet_ticks += 1;
                if quiet_ticks >= 12 {
                    break;
                }
            } else {
                quiet_ticks = 0;
                last_evals = cur_evals;
            }
        }
        window.contentView().unwrap().layoutSubtreeIfNeeded();
        let settle_wall_ms = t_load_start.elapsed().as_secs_f64() * 1000.0;

        let rss_after_load_mib = rss_mib();
        let tree_wkwebview_count = count_wkwebviews_in_tree(&messages.scroll);
        let wkwebview_created_load = WKWEBVIEW_CREATED.load(Ordering::Relaxed);
        let wkwebview_created_internal_load = chat_rich_text::wkwebview_created_count();
        let wkwebview_live_load = WKWEBVIEW_LIVE.load(Ordering::Relaxed);
        let html_calls_load = LOAD_HTML_CALLS.load(Ordering::Relaxed);
        let html_bytes_per_view_load = LOAD_HTML_FIRST_BYTES.load(Ordering::Relaxed);
        let html_total_bytes_load = LOAD_HTML_BYTES.load(Ordering::Relaxed);
        let js_eval_calls_load = JS_EVAL_CALLS.load(Ordering::Relaxed);
        let js_eval_bytes_load = JS_EVAL_BYTES.load(Ordering::Relaxed);
        let tv_set_string_load = TEXTVIEW_SET_STRING_CALLS.load(Ordering::Relaxed);
        let ts_replace_calls_load = TEXTSTORAGE_REPLACE_CALLS.load(Ordering::Relaxed);
        let ts_replace_utf16_load = TEXTSTORAGE_REPLACE_UTF16_CHARS.load(Ordering::Relaxed);
        let tail_parse_load = chat_rich_text::markdown_tail_parse_count();
        let has_diagram_web_view_load = messages.has_diagram_web_view();
        let mermaid_loaded_load = messages.mermaid_loaded();
        let diagram_images_ready_load = count_ready_diagram_images(&messages.scroll);
        assert!(
            diagram_images_ready_load >= 2,
            "multi_turn_20 timed out before mermaid diagrams finished rendering: diagram_images_ready={diagram_images_ready_load} (expected >= 2, all_webviews_ready={all_webviews_ready}, mermaid_loaded={mermaid_loaded_load}, settle_wall_ms={settle_wall_ms:.2})"
        );

        // Clear conversation before streaming test
        messages.clear();
        pump_runloop(0.05);
        let wkwebview_live_after_clear = WKWEBVIEW_LIVE.load(Ordering::Relaxed);

        // =========================================================================
        // 2. Streaming simulation (10 prior turns + 2,000-char answer in 100 chunks)
        // =========================================================================
        let data_10 = build_10_turns();
        let _ = messages.update(&data_10, None, "codex", target_obj);
        let prior_deadline = Instant::now() + Duration::from_secs(8);
        let mut quiet = 0usize;
        while Instant::now() < prior_deadline {
            pump_runloop(0.02);
            let changed = messages.update(&data_10, None, "codex", target_obj);
            let (wv_total, wv_ready) = count_ready_wkwebviews_in_tree(&messages.scroll);
            if !changed && (wv_total == 0 || wv_ready == wv_total) {
                quiet += 1;
                if quiet >= 8 {
                    break;
                }
            } else {
                quiet = 0;
            }
        }

        // Prime the pending turn with an empty running state so its bubble + view are allocated,
        // or measure from first chunk onward. First, create the running bubble (waiting -> first chunk).
        let stream_answer = build_streaming_answer_2000();
        let char_offsets: Vec<usize> = stream_answer
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(stream_answer.len()))
            .collect();
        let total_chars = char_offsets.len() - 1;
        assert_eq!(total_chars, 2000);

        // Create initial running bubble and settle its WebView (if baseline uses WKWebView per bubble)
        let init_pending = json!({
            "id": "turn-stream",
            "run_id": "run-stream",
            "user": "산화적 인산화와 ATP 합성효소 원리를 정리해 주세요.",
            "answer": "",
            "state": "running",
            "error": "",
            "mark": "",
            "distill": "",
            "images": 0,
            "context": null,
            "followup": null
        });
        let _ = messages.update(&data_10, Some(&init_pending), "codex", target_obj);
        let stream_init_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < stream_init_deadline {
            pump_runloop(0.015);
            let _ = messages.update(&data_10, Some(&init_pending), "codex", target_obj);
            let (wv_total, wv_ready) = count_ready_wkwebviews_in_tree(&messages.scroll);
            if wv_total == 0 || wv_ready == wv_total {
                break;
            }
        }

        reset_op_counters();
        let chunks = 100usize;
        let mut chunk_latencies_ms = Vec::with_capacity(chunks);
        let stream_start = Instant::now();

        for step in 1..=chunks {
            let byte_end = char_offsets[(step * total_chars / chunks).min(total_chars)];
            let pending = json!({
                "id": "turn-stream",
                "run_id": "run-stream",
                "user": "산화적 인산화와 ATP 합성효소 원리를 정리해 주세요.",
                "answer": &stream_answer[..byte_end],
                "state": "running",
                "error": "",
                "mark": "",
                "distill": "",
                "images": 0,
                "context": null,
                "followup": null
            });
            let t0 = Instant::now();
            let _ = messages.update(&data_10, Some(&pending), "codex", target_obj);
            chunk_latencies_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let stream_total_ms = stream_start.elapsed().as_secs_f64() * 1000.0;

        // Finalize turn to completed
        let mut data_11 = data_10.clone();
        data_11["turns"].as_array_mut().unwrap().push(json!({
            "id": "turn-stream",
            "run_id": "run-stream",
            "user": "산화적 인산화와 ATP 합성효소 원리를 정리해 주세요.",
            "answer": stream_answer,
            "state": "completed",
            "error": "",
            "mark": "",
            "distill": "",
            "images": 0,
            "context": null,
            "followup": null
        }));
        let t_fin = Instant::now();
        let _ = messages.update(&data_11, None, "codex", target_obj);
        let stream_finalize_ms = t_fin.elapsed().as_secs_f64() * 1000.0;
        pump_runloop(0.05);

        let stream_js_eval_calls = JS_EVAL_CALLS.load(Ordering::Relaxed);
        let stream_js_eval_bytes = JS_EVAL_BYTES.load(Ordering::Relaxed);
        let stream_tv_set_string_calls = TEXTVIEW_SET_STRING_CALLS.load(Ordering::Relaxed);
        let stream_ts_replace_calls = TEXTSTORAGE_REPLACE_CALLS.load(Ordering::Relaxed);
        let stream_ts_replace_utf16 = TEXTSTORAGE_REPLACE_UTF16_CHARS.load(Ordering::Relaxed);
        let stream_tail_parse_count = chat_rich_text::markdown_tail_parse_count();
        let stream_wkwebview_created = chat_rich_text::wkwebview_created_count();

        // =========================================================================
        // 3. Cascading re-update probe on 11-turn conversation (mutate turn 0 only)
        // =========================================================================
        reset_op_counters();
        let mut data_11_mut = data_11.clone();
        data_11_mut["turns"][0]["mark"] = json!("later");
        let t_cascade = Instant::now();
        let _ = messages.update(&data_11_mut, None, "codex", target_obj);
        let cascade_update_ms = t_cascade.elapsed().as_secs_f64() * 1000.0;
        let cascade_tv_set_string_calls = TEXTVIEW_SET_STRING_CALLS.load(Ordering::Relaxed);
        let cascade_ts_replace_calls = TEXTSTORAGE_REPLACE_CALLS.load(Ordering::Relaxed);
        let cascade_tail_parse_count = chat_rich_text::markdown_tail_parse_count();
        let cascade_js_eval_calls = JS_EVAL_CALLS.load(Ordering::Relaxed);

        let stream_min_ms = chunk_latencies_ms.iter().copied().fold(f64::INFINITY, f64::min);
        let stream_max_ms = chunk_latencies_ms.iter().copied().fold(0.0f64, f64::max);
        let stream_median_ms = percentile(chunk_latencies_ms.clone(), 50);
        let stream_p95_ms = percentile(chunk_latencies_ms, 95);

        let report = json!({
            "benchmark": "track3_ui",
            "multi_turn_20": {
                "turns": 20,
                "rich_markdown_turns": 18,
                "mermaid_turns": 2,
                "wkwebview_created_count": wkwebview_created_load,
                "wkwebview_created_internal": wkwebview_created_internal_load,
                "wkwebview_live_count": wkwebview_live_load,
                "wkwebview_in_view_tree": tree_wkwebview_count,
                "wkwebview_live_after_clear": wkwebview_live_after_clear,
                "has_diagram_web_view": has_diagram_web_view_load,
                "mermaid_loaded": mermaid_loaded_load,
                "diagram_images_ready": diagram_images_ready_load,
                "all_webviews_ready": all_webviews_ready,
                "initial_html_load_calls": html_calls_load,
                "initial_html_bytes_per_view": html_bytes_per_view_load,
                "initial_html_total_bytes": html_total_bytes_load,
                "initial_html_total_mib": html_total_bytes_load as f64 / (1024.0 * 1024.0),
                "js_eval_calls": js_eval_calls_load,
                "js_eval_total_bytes": js_eval_bytes_load,
                "textview_set_string_calls": tv_set_string_load,
                "textstorage_replace_calls": ts_replace_calls_load,
                "textstorage_replace_utf16_chars": ts_replace_utf16_load,
                "markdown_tail_parse_count": tail_parse_load,
                "initial_update_ms": initial_update_ms,
                "settle_wall_ms": settle_wall_ms,
                "settle_ticks": settle_ticks,
                "rss_before_mib": rss_before_mib,
                "rss_after_load_mib": rss_after_load_mib,
                "rss_delta_mib": rss_after_load_mib - rss_before_mib
            },
            "streaming_100_chunks": {
                "prior_turns": 10,
                "answer_chars": total_chars,
                "chunks": chunks,
                "chunk_min_ms": stream_min_ms,
                "chunk_median_ms": stream_median_ms,
                "chunk_p95_ms": stream_p95_ms,
                "chunk_max_ms": stream_max_ms,
                "total_streaming_render_ms": stream_total_ms,
                "finalize_update_ms": stream_finalize_ms,
                "js_eval_calls": stream_js_eval_calls,
                "js_eval_total_bytes": stream_js_eval_bytes,
                "textview_set_string_calls": stream_tv_set_string_calls,
                "textstorage_replace_calls": stream_ts_replace_calls,
                "textstorage_replace_utf16_chars": stream_ts_replace_utf16,
                "markdown_tail_parse_count": stream_tail_parse_count,
                "wkwebview_created_during_stream": stream_wkwebview_created
            },
            "cascading_reupdate_probe": {
                "total_turns": 11,
                "total_bubbles": 22,
                "mutated_turn_index": 0,
                "update_ms": cascade_update_ms,
                "textview_set_string_calls": cascade_tv_set_string_calls,
                "textstorage_replace_calls": cascade_ts_replace_calls,
                "markdown_tail_parse_count": cascade_tail_parse_count,
                "js_eval_calls": cascade_js_eval_calls
            }
        });

        println!("TRACK3_UI_RESULT: {}", serde_json::to_string_pretty(&report).unwrap());
    }
}
