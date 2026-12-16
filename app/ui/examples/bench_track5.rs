//! Track 5 benchmark harness for 3D graph, PDF annotation drag, browser_pdf open, and dispatch latency.
//! Run: CARGO_BUILD_JOBS=2 cargo run --release --locked --manifest-path app/ui/Cargo.toml --example bench_track5
#![allow(deprecated, dead_code)]
#[path = "../src/font.rs"]
mod font;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/menu_icons.rs"]
mod menu_icons;
#[path = "../src/scrollbar.rs"]
mod scrollbar;
#[path = "../src/graph.rs"]
mod graph;
#[path = "../src/pdf_annotations.rs"]
mod pdf_annotations;
#[path = "../src/browser_pdf.rs"]
mod browser_pdf;
#[path = "../src/document_tree.rs"]
mod document_tree;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, define_class, msg_send, sel, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::f64::consts::TAU;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {}

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("macOS main thread required")
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn strv(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or("").to_owned()
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn stats(samples: &[f64]) -> Value {
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = if sorted.is_empty() {
        0.0
    } else {
        sorted.iter().sum::<f64>() / sorted.len() as f64
    };
    json!({
        "count": sorted.len(),
        "min_ms": sorted.first().copied().unwrap_or(0.0),
        "median_ms": percentile(&sorted, 0.50),
        "p95_ms": percentile(&sorted, 0.95),
        "max_ms": sorted.last().copied().unwrap_or(0.0),
        "mean_ms": mean,
    })
}

fn pump(seconds: f64) {
    let app = NSApplication::sharedApplication(mtm());
    let deadline = NSDate::dateWithTimeIntervalSinceNow(seconds);
    loop {
        let event = unsafe {
            app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&deadline),
                NSDefaultRunLoopMode,
                true,
            )
        };
        match event {
            Some(event) => app.sendEvent(&event),
            None => break,
        }
    }
}

fn make_graph_data(nodes: usize, links: usize) -> Value {
    let concepts: Vec<Value> = (0..nodes)
        .map(|i| json!({"id": format!("c{i:04}"), "name": format!("개념 {i}")}))
        .collect();
    let mut assertions = Vec::with_capacity(links);
    let mut state = 2026_1215u64;
    let mut next_rand = |bound: usize| -> usize {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state >> 33) as usize) % bound
    };
    for i in 0..links {
        let a = i % nodes;
        let community = (a / 40) * 40;
        let b = if next_rand(5) == 0 {
            next_rand(nodes)
        } else {
            (community + next_rand(40)).min(nodes - 1)
        };
        let b = if b == a { (a + 1) % nodes } else { b };
        let rel = match i % 3 {
            0 => "r0",
            1 => "r1",
            _ => "r2",
        };
        assertions.push(json!({
            "id": format!("a{i:04}"),
            "subject": format!("c{a:04}"),
            "object": format!("c{b:04}"),
            "relation": rel,
            "evidence": []
        }));
    }
    json!({
        "concepts": concepts,
        "relations": [
            {"id": "r0", "label": "연결된다", "directed": true},
            {"id": "r1", "label": "포함한다", "directed": true},
            {"id": "r2", "label": "관련된다", "directed": false}
        ],
        "assertions": assertions
    })
}

unsafe fn bench_graph_3d() -> Value {
    let data = make_graph_data(2000, 4000);
    let width = 1280.0;
    let height = 800.0;
    graph::allow_background_motion(true);
    let window = NSWindow::initWithContentRect_styleMask_backing_defer(
        NSWindow::alloc(mtm()),
        rect(40.0, 60.0, width, height),
        NSWindowStyleMask::Titled,
        NSBackingStoreType::Buffered,
        false,
    );
    window.setReleasedWhenClosed(false);
    window.setLevel(3);
    let map = graph::create(rect(0.0, 0.0, width, height), data);
    window.setContentView(Some(&map));
    window.orderFrontRegardless();

    let shown = Instant::now();
    while !window
        .occlusionState()
        .contains(NSWindowOcclusionState::Visible)
        && shown.elapsed().as_secs_f64() < 3.0
    {
        pump(0.01);
    }
    let visible = window
        .occlusionState()
        .contains(NSWindowOcclusionState::Visible);

    let overlay: Retained<NSView> = map.subviews().lastObject().expect("graph overlay");
    let direct_draw = visible && graph::metal_available();
    graph::settle_now();
    pump(0.05);

    // Warmup 3 frames
    for _ in 0..3 {
        objc2::rc::autoreleasepool(|_| {
            graph::rotate(TAU / 120.0);
            graph::settle_now();
            if !direct_draw {
                overlay.setNeedsDisplay(true);
                overlay.displayIfNeeded();
            }
        });
    }

    let before = graph::debug_snapshot("");
    let frames = 120usize;
    let mut frame_ms = Vec::with_capacity(frames);
    let total_start = Instant::now();
    for _ in 0..frames {
        let t0 = Instant::now();
        objc2::rc::autoreleasepool(|_| {
            graph::rotate(TAU / 120.0);
            graph::settle_now();
            if !direct_draw {
                overlay.setNeedsDisplay(true);
                overlay.displayIfNeeded();
            }
        });
        frame_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let total_wall_ms = total_start.elapsed().as_secs_f64() * 1000.0;
    let after = graph::debug_snapshot("");

    let draws = after["draws"].as_u64().unwrap_or(0) - before["draws"].as_u64().unwrap_or(0);
    let presented =
        after["presented"].as_u64().unwrap_or(0) - before["presented"].as_u64().unwrap_or(0);
    let compose_work_ms =
        (after["work"].as_f64().unwrap_or(0.0) - before["work"].as_f64().unwrap_or(0.0)) * 1000.0;

    let scale = window.backingScaleFactor();
    for _ in 0..3 {
        objc2::rc::autoreleasepool(|_| {
            graph::rotate(TAU / 120.0);
            graph::settle_now();
            let _ = graph::capture(width, height, scale).expect("offscreen warmup");
        });
    }
    let allocs_before = graph::buffer_alloc_count();
    let offscreen_frames = 120usize;
    let mut offscreen_ms = Vec::with_capacity(offscreen_frames);
    let offscreen_start = Instant::now();
    for _ in 0..offscreen_frames {
        let t0 = Instant::now();
        objc2::rc::autoreleasepool(|_| {
            graph::rotate(TAU / 120.0);
            graph::settle_now();
            let _ = graph::capture(width, height, scale).expect("offscreen capture");
        });
        offscreen_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let offscreen_wall_ms = offscreen_start.elapsed().as_secs_f64() * 1000.0;
    let allocs_after = graph::buffer_alloc_count();

    window.setContentView(None);
    window.close();
    graph::dispose();

    let mut summary = stats(&frame_ms);
    let mean_ms = summary["mean_ms"].as_f64().unwrap_or(1.0);
    summary["effective_fps"] = json!(if mean_ms > 0.0 { 1000.0 / mean_ms } else { 0.0 });
    summary["window_visible"] = json!(visible);
    summary["draws"] = json!(draws);
    summary["presented"] = json!(presented);
    summary["total_wall_ms"] = json!(total_wall_ms);
    summary["compose_cpu_mean_ms"] = json!(compose_work_ms / frames as f64);
    summary["metal_plus_overlay_mean_ms"] =
        json!((total_wall_ms - compose_work_ms).max(0.0) / frames as f64);
    let mut offscreen_summary = stats(&offscreen_ms);
    let off_mean_ms = offscreen_summary["mean_ms"].as_f64().unwrap_or(1.0);
    offscreen_summary["effective_fps"] =
        json!(if off_mean_ms > 0.0 { 1000.0 / off_mean_ms } else { 0.0 });
    offscreen_summary["total_wall_ms"] = json!(offscreen_wall_ms);
    offscreen_summary["mtl_buffer_allocs"] = json!(allocs_after.saturating_sub(allocs_before));
    summary["offscreen_120_frames"] = offscreen_summary;
    summary
}

fn make_text_pdf(page_count: usize, lines_per_page: usize) -> Vec<u8> {
    // Object 1: Catalog, Object 2: Pages, Object 3: Font (/F1 Helvetica)
    // Objects 4..4+page_count: Page objects
    // Objects 4+page_count..4+2*page_count: Content streams
    let mut objects: Vec<String> = Vec::with_capacity(3 + page_count * 2);
    let kids: Vec<String> = (0..page_count).map(|i| format!("{} 0 R", 4 + i)).collect();
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objects.push(format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids.join(" "),
        page_count
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for i in 0..page_count {
        let page_obj = 4 + i;
        let content_obj = 4 + page_count + i;
        let _ = page_obj;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>",
            content_obj
        ));
    }
    for i in 0..page_count {
        let mut stream = String::new();
        stream.push_str(&format!(
            "BT /F1 18 Tf 54 740 Td (Section {}: Performance Benchmark Chapter) Tj ET\n",
            i + 1
        ));
        for line in 0..lines_per_page {
            let y = 708 - (line as i32) * 24;
            stream.push_str(&format!(
                "BT /F1 11 Tf 54 {y} Td (Page {} line {}: Deterministic study material paragraph describing biological cellular metabolism and energy transfer pathways.) Tj ET\n",
                i + 1,
                line + 1
            ));
        }
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}endstream",
            stream.len(),
            stream
        ));
    }

    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![0usize];
    for (idx, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n", idx + 1, obj).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).as_bytes());
    for offset in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len()
        )
        .as_bytes(),
    );
    out
}

unsafe fn find_button_with_tag(view: &NSView, tag: isize) -> Option<Retained<NSButton>> {
    for child in view.subviews().iter() {
        if let Ok(btn) = child.clone().downcast::<NSButton>() {
            if btn.tag() == tag {
                return Some(btn);
            }
        }
        if let Some(found) = find_button_with_tag(&child, tag) {
            return Some(found);
        }
    }
    None
}

unsafe fn find_overlay(view: &NSView) -> Option<Retained<NSView>> {
    for child in view.subviews().iter() {
        let name: Retained<NSString> = msg_send![&*child, className];
        if name.to_string() == "StologyPDFAnnotationOverlay" {
            return Some(child);
        }
        if let Some(found) = find_overlay(&child) {
            return Some(found);
        }
    }
    None
}

unsafe fn bench_pdf_annotation_drag() -> Value {
    let temp = tempfile::tempdir().expect("tempdir");
    let pdf_path = temp.path().join("drag-bench.pdf");
    std::fs::write(&pdf_path, make_text_pdf(1, 10)).expect("write pdf");

    let window = NSWindow::initWithContentRect_styleMask_backing_defer(
        NSWindow::alloc(mtm()),
        rect(60.0, 60.0, 800.0, 1000.0),
        NSWindowStyleMask::Titled,
        NSBackingStoreType::Buffered,
        false,
    );
    window.setReleasedWhenClosed(false);

    let url = NSURL::fileURLWithPath(&NSString::from_str(&pdf_path.to_string_lossy()));
    let doc_alloc: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
    let doc: Retained<AnyObject> = msg_send![doc_alloc, initWithURL: &*url];

    let pdf_alloc: Allocated<NSView> = msg_send![class!(PDFView), alloc];
    let pdf_view: Retained<NSView> = msg_send![pdf_alloc, initWithFrame: rect(0.0, 0.0, 800.0, 936.0)];
    let _: () = msg_send![&*pdf_view, setDocument: &*doc];
    let _: () = msg_send![&*pdf_view, setAutoScales: false];
    let _: () = msg_send![&*pdf_view, setScaleFactor: 1.0f64];

    let root = pdf_annotations::create(&pdf_view, rect(0.0, 0.0, 800.0, 1000.0), Rc::new(|_| Ok(())));
    window.setContentView(Some(&root));
    window.orderFrontRegardless();
    window.displayIfNeeded();

    // Populate 50 existing annotations on page 0.
    // The 50th annotation is at [200.0, 400.0, 120.0, 60.0] and will be dragged.
    for i in 0..49 {
        let x = 40.0 + ((i % 7) as f64) * 70.0;
        let y = 60.0 + ((i / 7) as f64) * 40.0;
        let kind = match i % 4 {
            0 => "box",
            1 => "area",
            2 => "ink",
            _ => "highlight",
        };
        let model = json!({
            "schema": 1,
            "id": format!("ann-{i:02}"),
            "page": 0,
            "type": kind,
            "bounds": [x, y, 50.0, 28.0],
            "points": [[x + 4.0, y + 4.0], [x + 42.0, y + 22.0]],
            "quads": [[x, y + 28.0], [x + 50.0, y + 28.0], [x, y], [x + 50.0, y]]
        });
        let cmd = json!({"id": model["id"], "page": 0, "before": null, "after": model});
        pdf_annotations::apply(&doc, &cmd).expect("seed annotation");
    }
    let target_model = json!({
        "schema": 1,
        "id": "ann-target",
        "page": 0,
        "type": "box",
        "bounds": [200.0, 400.0, 120.0, 60.0]
    });
    pdf_annotations::apply(
        &doc,
        &json!({"id": "ann-target", "page": 0, "before": null, "after": target_model}),
    )
    .expect("seed target");
    assert_eq!(pdf_annotations::read_page(&doc, 0).len(), 50);

    let select_btn = find_button_with_tag(&root, 1).expect("select tool button");
    select_btn.performClick(None);
    let overlay = find_overlay(&root).expect("overlay");

    let page: Retained<AnyObject> = msg_send![&*doc, pageAtIndex: 0usize];
    let to_window = |px: f64, py: f64| -> NSPoint {
        let in_pdf: NSPoint = msg_send![&*pdf_view, convertPoint: NSPoint::new(px, py), fromPage: &*page];
        pdf_view.convertPoint_toView(in_pdf, None)
    };

    let start_win = to_window(260.0, 430.0);
    let make_mouse = |kind: NSEventType, loc: NSPoint| -> Retained<NSEvent> {
        NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            loc,
            NSEventModifierFlags::empty(),
            0.0,
            window.windowNumber(),
            None,
            0,
            1,
            1.0,
        )
        .expect("mouse event")
    };

    let down_ev = make_mouse(NSEventType::LeftMouseDown, start_win);
    let _: () = msg_send![&*overlay, mouseDown: &*down_ev];

    let drags = 100usize;
    let mut drag_ms = Vec::with_capacity(drags);
    for step in 1..=drags {
        let offset = (step % 40) as f64 * 1.5;
        let loc = to_window(260.0 + offset, 430.0 + (step % 20) as f64 * 0.75);
        let drag_ev = make_mouse(NSEventType::LeftMouseDragged, loc);
        let t0 = Instant::now();
        objc2::rc::autoreleasepool(|_| {
            let _: () = msg_send![&*overlay, mouseDragged: &*drag_ev];
        });
        drag_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    let end_loc = to_window(260.0 + 30.0, 430.0 + 10.0);
    let up_ev = make_mouse(NSEventType::LeftMouseUp, end_loc);
    let _: () = msg_send![&*overlay, mouseUp: &*up_ev];

    let after_page = pdf_annotations::read_page(&doc, 0);
    assert_eq!(after_page.len(), 50);
    let moved = after_page
        .iter()
        .find(|v| v["id"] == "ann-target")
        .expect("target annotation after drag");
    let moved_x = moved["bounds"][0].as_f64().unwrap();
    assert!((moved_x - 200.0).abs() > 1.0, "target annotation did not move");

    window.setContentView(None);
    window.close();

    let mut summary = stats(&drag_ms);
    summary["existing_annotations"] = json!(50);
    summary["drag_events"] = json!(drags);
    summary
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct DummyPdfController;
    unsafe impl NSObjectProtocol for DummyPdfController {}
    impl DummyPdfController {
        #[unsafe(method(pdfViewportChanged:))]
        fn viewport_changed(&self, _n: &NSNotification) {}
        #[unsafe(method(pdfSelectionChanged:))]
        fn selection_changed(&self, _n: &NSNotification) {}
    }
);

unsafe fn bench_browser_pdf_open() -> Value {
    let pdf_bytes = make_text_pdf(30, 24);
    let temp = tempfile::tempdir().expect("tempdir");
    let pdf_path = temp.path().join("bench30.pdf");
    std::fs::write(&pdf_path, &pdf_bytes).expect("write bench pdf");
    let file_url = NSURL::fileURLWithPath(&NSString::from_str(&pdf_path.to_string_lossy()))
        .absoluteString()
        .expect("file url")
        .to_string();

    let controller: Retained<DummyPdfController> = msg_send![DummyPdfController::alloc(mtm()), init];
    let frame = rect(0.0, 0.0, 900.0, 800.0);

    let runs = 7usize;
    let warmup = 1usize;
    let mut main_open_ms = Vec::with_capacity(runs);
    let mut bg_prepare_ms = Vec::with_capacity(runs);
    let mut html_bytes = 0usize;

    for run in 0..(warmup + runs) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let t_bg = Instant::now();
        browser_pdf::fetch_and_prepare_pdf(
            1,
            (run + 1) as u64,
            cancel,
            &file_url,
            "bench",
            tx,
        );
        let (_tab_id, _gen, prepared) = rx.recv().expect("prepared pdf");
        let prepared = prepared.expect("prepare_pdf_from_bytes");
        let bg_elapsed_ms = t_bg.elapsed().as_secs_f64() * 1000.0;

        let t_main = Instant::now();
        let tab = objc2::rc::autoreleasepool(|_| {
            browser_pdf::PdfTab::from_prepared(
                prepared,
                frame,
                &controller,
                |html| {
                    html_bytes = html.len();
                    NSView::initWithFrame(NSView::alloc(mtm()), frame)
                },
            )
            .expect("PdfTab::from_prepared")
        });
        let main_elapsed_ms = t_main.elapsed().as_secs_f64() * 1000.0;
        assert!(tab.has_reader, "expected reader html");
        tab.detach_observers(&controller);
        drop(tab);
        if run >= warmup {
            main_open_ms.push(main_elapsed_ms);
            bg_prepare_ms.push(bg_elapsed_ms);
        }
    }

    let mut summary = stats(&main_open_ms);
    summary["mode"] = json!("off_main_thread_prepare_plus_from_prepared");
    summary["background_prepare"] = stats(&bg_prepare_ms);
    summary["pages"] = json!(30);
    summary["pdf_bytes"] = json!(pdf_bytes.len());
    summary["reader_html_bytes"] = json!(html_bytes);
    summary
}

struct DirectDispatchState {
    handled_at: RefCell<Option<Instant>>,
    mode: Cell<u8>, // 0 = idle, 1 = wait document_tree, 2 = wait graph selection, 3 = wait chat delta
    deferred_queued: Cell<bool>,
    chat_rx: RefCell<Option<mpsc::Receiver<Value>>>,
}

thread_local! {
    static DISPATCH_TARGET: RefCell<Option<Retained<DirectDispatchTarget>>> = const { RefCell::new(None) };
}
static BENCH_BG_WAKEUP_QUEUED: AtomicBool = AtomicBool::new(false);

extern "C" {
    static _dispatch_main_q: std::ffi::c_void;
    fn dispatch_async_f(
        queue: *const std::ffi::c_void,
        context: *mut std::ffi::c_void,
        work: extern "C" fn(*mut std::ffi::c_void),
    );
}
extern "C" fn bench_on_bg_wakeup(_ctx: *mut std::ffi::c_void) {
    BENCH_BG_WAKEUP_QUEUED.store(false, Ordering::Release);
    bench_wake_immediate();
}
fn bench_wake_from_background() {
    if !BENCH_BG_WAKEUP_QUEUED.swap(true, Ordering::AcqRel) {
        unsafe {
            dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), bench_on_bg_wakeup);
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DirectDispatchState]
    struct DirectDispatchTarget;
    unsafe impl NSObjectProtocol for DirectDispatchTarget {}
    impl DirectDispatchTarget {
        #[unsafe(method(dispatchPending:))]
        fn dispatch_pending(&self, _sender: Option<&AnyObject>) {
            self.ivars().deferred_queued.set(false);
            self.handle_now();
        }
    }
);

impl DirectDispatchTarget {
    fn handle_now(&self) {
        match self.ivars().mode.get() {
            1 => {
                if !document_tree::drain().is_empty() && self.ivars().handled_at.borrow().is_none()
                {
                    *self.ivars().handled_at.borrow_mut() = Some(Instant::now());
                }
            }
            2 => {
                if graph::take_node_selection() && self.ivars().handled_at.borrow().is_none() {
                    *self.ivars().handled_at.borrow_mut() = Some(Instant::now());
                }
            }
            3 => {
                if let Some(rx) = self.ivars().chat_rx.borrow().as_ref() {
                    for ev in rx.try_iter() {
                        if ev["event"] == "text_delta"
                            && self.ivars().handled_at.borrow().is_none()
                        {
                            *self.ivars().handled_at.borrow_mut() = Some(Instant::now());
                        }
                    }
                }
            }
            _ => {
                let _ = document_tree::drain();
                let _ = graph::take_node_selection();
            }
        }
    }
}

fn bench_wake_immediate() {
    DISPATCH_TARGET.with(|cell| {
        if let Some(target) = cell.borrow().as_ref() {
            target.handle_now();
        }
    });
}

fn bench_wake_deferred() {
    DISPATCH_TARGET.with(|cell| {
        if let Some(target) = cell.borrow().as_ref() {
            if target.ivars().deferred_queued.replace(true) {
                return;
            }
            unsafe {
                let modes = NSArray::from_slice(&[NSRunLoopCommonModes]);
                let _: () = msg_send![
                    &**target,
                    performSelectorOnMainThread: sel!(dispatchPending:)
                    withObject: std::ptr::null::<AnyObject>()
                    waitUntilDone: false
                    modes: &*modes
                ];
            }
        }
    });
}

unsafe fn bench_dispatch_latency() -> Value {
    let target = DirectDispatchTarget::alloc(mtm()).set_ivars(DirectDispatchState {
        handled_at: RefCell::new(None),
        mode: Cell::new(0),
        deferred_queued: Cell::new(false),
        chat_rx: RefCell::new(None),
    });
    let target: Retained<DirectDispatchTarget> = msg_send![super(target), init];
    DISPATCH_TARGET.with(|cell| *cell.borrow_mut() = Some(target.clone()));
    document_tree::set_wake_hooks(bench_wake_immediate, bench_wake_deferred);
    graph::set_wake_hook(bench_wake_immediate);

    let tree_data = json!({
        "folders": [{"path": "folder"}],
        "entries": [
            {"id": "a", "title": "Note A", "path": "a.md", "kind": "md"},
            {"id": "b", "title": "Note B", "path": "folder/b.md", "kind": "md"}
        ]
    });
    let open_folders: HashSet<String> = ["folder".to_string()].into_iter().collect();
    let (scroll, _controller) = document_tree::build(
        &tree_data,
        None,
        &open_folders,
        &Default::default(),
        rect(0.0, 0.0, 280.0, 400.0),
    );
    let outline: Retained<NSOutlineView> = Retained::cast_unchecked(scroll.documentView().unwrap());
    let _ = document_tree::drain();

    let node = |wanted: &str| -> Retained<AnyObject> {
        (0..outline.numberOfRows())
            .filter_map(|r| outline.itemAtRow(r))
            .find(|item| {
                let s: Retained<NSString> = msg_send![&**item, description];
                s.to_string() == wanted
            })
            .expect("node")
    };
    let doc_a = node("doc:a");
    let folder = node("folder:folder");

    let runloop = NSRunLoop::currentRunLoop();

    // 1. Document tree click / folder toggle latency with direct + NSRunLoopCommonModes dispatch
    let trials = 20usize;
    let mut tree_ms = Vec::with_capacity(trials);
    target.ivars().mode.set(1);
    for i in 0..trials {
        let phase_ms = (i as u64) * 5;
        std::thread::sleep(Duration::from_millis(phase_ms));
        *target.ivars().handled_at.borrow_mut() = None;
        let t_enqueue = Instant::now();
        if i % 3 == 0 {
            let row = outline.rowForItem(Some(&doc_a)) as usize;
            outline.selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(row), false);
        } else if i % 3 == 1 {
            outline.collapseItem(Some(&folder));
        } else {
            outline.expandItem(Some(&folder));
        }
        while target.ivars().handled_at.borrow().is_none() {
            runloop.runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.005),
            );
        }
        let handled = target.ivars().handled_at.borrow().unwrap();
        tree_ms.push(handled.duration_since(t_enqueue).as_secs_f64() * 1000.0);
        // Reset selection so next selectRowIndexes triggers Open again.
        outline.deselectAll(None);
        let _ = document_tree::drain();
    }

    // 2. Graph selection -> inspector direct dispatch latency
    let graph_view = graph::create(rect(0.0, 0.0, 600.0, 400.0), make_graph_data(20, 30));
    let mut graph_ms = Vec::with_capacity(trials);
    target.ivars().mode.set(2);
    for i in 0..trials {
        let phase_ms = (i as u64) * 5;
        std::thread::sleep(Duration::from_millis(phase_ms));
        *target.ivars().handled_at.borrow_mut() = None;
        let t_enqueue = Instant::now();
        graph::select(&format!("c{:04}", i % 10));
        while target.ivars().handled_at.borrow().is_none() {
            runloop.runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.005),
            );
        }
        let handled = target.ivars().handled_at.borrow().unwrap();
        graph_ms.push(handled.duration_since(t_enqueue).as_secs_f64() * 1000.0);
    }
    drop(graph_view);
    graph::dispose();

    // 3. Chat stream delta background thread -> wake_from_background() -> main dispatch latency
    let (chat_tx, chat_rx) = mpsc::channel();
    let (trigger_tx, trigger_rx) = mpsc::channel::<Instant>();
    *target.ivars().chat_rx.borrow_mut() = Some(chat_rx);
    target.ivars().mode.set(3);
    let chat_worker = std::thread::spawn(move || {
        for (seq, _start) in trigger_rx.into_iter().enumerate() {
            let event = json!({
                "event": "text_delta",
                "run_id": "bench-run",
                "sequence": seq + 1,
                "text": "청크 "
            });
            if chat_tx.send(event).is_err() {
                break;
            }
            bench_wake_from_background();
        }
    });
    let mut chat_ms = Vec::with_capacity(trials);
    for i in 0..trials {
        let phase_ms = (i as u64) * 5;
        std::thread::sleep(Duration::from_millis(phase_ms));
        *target.ivars().handled_at.borrow_mut() = None;
        let t_enqueue = Instant::now();
        trigger_tx.send(t_enqueue).expect("trigger chat worker");
        while target.ivars().handled_at.borrow().is_none() {
            runloop.runMode_beforeDate(
                NSDefaultRunLoopMode,
                &NSDate::dateWithTimeIntervalSinceNow(0.005),
            );
        }
        let handled = target.ivars().handled_at.borrow().unwrap();
        chat_ms.push(handled.duration_since(t_enqueue).as_secs_f64() * 1000.0);
    }
    drop(trigger_tx);
    let _ = chat_worker.join();
    *target.ivars().chat_rx.borrow_mut() = None;
    DISPATCH_TARGET.with(|cell| *cell.borrow_mut() = None);

    json!({
        "dispatch_mode": "direct_plus_runloop_common_modes",
        "document_tree_dispatch": stats(&tree_ms),
        "graph_selection_dispatch": stats(&graph_ms),
        "chat_delta_dispatch": stats(&chat_ms),
    })
}

fn main() {
    unsafe {
        let app = NSApplication::sharedApplication(mtm());
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let graph_3d = bench_graph_3d();
        let pdf_drag = bench_pdf_annotation_drag();
        let browser_pdf = bench_browser_pdf_open();
        let dispatch = bench_dispatch_latency();

        let report = json!({
            "graph_3d_2000n_4000l": graph_3d,
            "pdf_annotation_drag_50_existing": pdf_drag,
            "browser_pdf_open_30_pages": browser_pdf,
            "event_dispatch_latency": dispatch,
        });
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    }
}
