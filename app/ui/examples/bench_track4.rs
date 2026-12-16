//! Track 4 reproducible benchmark harness for MarkdownEditor.
//! Measures single-char typing, Korean Hangul IME `setMarkedText:`, sidebar-slide
//! `setFrameSize:`, `hover_block` (`mouseMoved:`), and idle `capture_change()` /
//! `style_if_changed` checks on a deterministic ~5,000-line / ~150 KB Markdown note.
//!
//! Run in release mode:
//!   cargo run --release --locked --manifest-path app/ui/Cargo.toml --example bench_track4

#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/scrollbar.rs"]
#[allow(dead_code)]
mod scrollbar;
#[path = "../src/font.rs"]
#[allow(dead_code)]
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

use objc2::{class, msg_send, rc::Retained, runtime::AnyObject, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString};
use std::collections::HashSet;
use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontManagerRegisterFontsForURL(
        font_url: *const AnyObject,
        scope: u32,
        error: *mut *const AnyObject,
    ) -> bool;
}

/// Deterministic fallback 1x1 RGBA PNG in case fixture copy isn't used.
const FALLBACK_PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 4,
    0, 0, 0, 181, 28, 12, 2, 0, 0, 0, 11, 73, 68, 65, 84, 120, 218, 99, 252, 255, 31, 0, 3, 3, 2,
    0, 239, 154, 95, 91, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

const ANCHOR_LINE: &str = "벤치마크 중간 입력 지점: 여기서 단일 문자 입력과 한글 조합을 측정한다.";

/// Build a deterministic ~5,000-line / ~150 KB Markdown note with:
/// - 20 fenced code blocks (10 Rust, 10 Python)
/// - 5 Markdown tables
/// - 5 inline images (`img_0.png`..`img_4.png`)
fn build_fixture_note() -> String {
    let mut out = String::with_capacity(160_000);
    out.push_str("# Track 4 대용량 마크다운 편집기 벤치마크 노트\n\n");

    let total_sections = 228usize;
    let mid_section = total_sections / 2;

    for s in 0..total_sections {
        if s == mid_section {
            out.push_str("## 중간 편집 기준 섹션\n\n");
            out.push_str("| 대사 단계 | 세포 내 위치 | 생성 ATP | 비고 |\n");
            out.push_str("| --- | --- | --- | --- |\n");
            out.push_str(&format!("| 해당과정 ({s}) | 세포질 | 2 | 기질 수준 인산화 |\n"));
            out.push_str("| 시트르산 회로 | 미토콘드리아 기질 | 2 | NADH/FADH2 생성 |\n");
            out.push_str("| 산화적 인산화 | 미토콘드리아 내막 | 28 | 화학 삼투압 |\n\n");
            out.push_str("![도표 2](img_2.png)\n\n");
            out.push_str(ANCHOR_LINE);
            out.push_str("\n\n");
        }

        out.push_str(&format!("## {s}. 세포 호흡과 대사 경로 분석\n\n"));
        out.push_str(&format!(
            "미토콘드리아 내막의 **전자 전달계**는 NADH와 `FADH2`에서 전달된 전자를 산소까지 옮기며 *양성자 농도 기울기*를 형성한다. 참고 자료는 [생화학 정리 {s}](https://example.test/note/{s})에 기록되어 있다.\n\n"
        ));
        out.push_str("- 복합체 I: NADH 탈수소 효소 (`Complex I`)\n");
        out.push_str("- 복합체 II: 숙신산 탈수소 효소 경로\n");
        out.push_str("  - 철-황 클러스터와 유비퀴논 전달\n");
        out.push_str("- 복합체 IV: 시토크롬 c 산화 효소\n\n");
        out.push_str("1. 해당과정에서 피루브산이 생성된다.\n");
        out.push_str("2. 시트르산 회로가 조효소를 환원한다.\n\n");
        out.push_str(&format!("- [ ] 제{s}장 핵심 도표 복습\n"));
        out.push_str("- [x] 기출 문항 풀이 완료\n\n");
        out.push_str("> 핵심 요약: 화학 삼투압과 산화적 인산화는 막 전위 구배에 의존한다.\n\n");

        // Distribute 20 code blocks evenly (every 11 sections, s = 5, 16, ..., 214)
        if s % 11 == 5 && (s / 11) < 20 {
            let idx = s / 11;
            if idx % 2 == 0 {
                out.push_str("```rust\n");
                for line in 0..16 {
                    out.push_str(&format!(
                        "fn compute_flux_{idx}_{line}(nadh: f64, atp: usize) -> f64 {{ (nadh * {line}.5) + (atp as f64) }}\n"
                    ));
                }
                out.push_str("```\n\n");
            } else {
                out.push_str("```python\n");
                for line in 0..16 {
                    out.push_str(&format!(
                        "def pathway_step_{idx}_{line}(substrate, factor=2.5):\n    return substrate * factor + {line}  # 단계 {line}\n"
                    ));
                }
                out.push_str("```\n\n");
            }
        }

        // Distribute 5 tables evenly (table at mid_section is emitted right above ANCHOR_LINE)
        if matches!(s, 18 | 63 | 153 | 198) {
            out.push_str("| 대사 단계 | 세포 내 위치 | 생성 ATP | 비고 |\n");
            out.push_str("| --- | --- | --- | --- |\n");
            out.push_str(&format!("| 해당과정 ({s}) | 세포질 | 2 | 기질 수준 인산화 |\n"));
            out.push_str("| 시트르산 회로 | 미토콘드리아 기질 | 2 | NADH/FADH2 생성 |\n");
            out.push_str("| 산화적 인산화 | 미토콘드리아 내막 | 28 | 화학 삼투압 |\n\n");
        }

        // Distribute 5 inline images evenly (image 2 at mid_section is emitted right above ANCHOR_LINE)
        if let Some(img_idx) = match s {
            12 => Some(0),
            58 => Some(1),
            150 => Some(3),
            196 => Some(4),
            _ => None,
        } {
            out.push_str(&format!("![도표 {img_idx}](img_{img_idx}.png)\n\n"));
        }
    }

    out
}

#[derive(Clone, Copy)]
struct Stats {
    min: f64,
    p50: f64,
    p95: f64,
    max: f64,
    mean: f64,
}

fn summarize(samples: &[f64]) -> Stats {
    assert!(!samples.is_empty());
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = sorted.len();
    let p95_idx = ((n as f64) * 0.95).ceil() as usize;
    let p95_idx = p95_idx.saturating_sub(1).min(n - 1);
    let mean = sorted.iter().sum::<f64>() / (n as f64);
    Stats {
        min: sorted[0],
        p50: sorted[n / 2],
        p95: sorted[p95_idx],
        max: sorted[n - 1],
        mean,
    }
}

unsafe fn clear_undo(text: &NSTextView) {
    let undo: Option<Retained<AnyObject>> = msg_send![text, undoManager];
    if let Some(undo) = undo {
        let _: () = msg_send![&*undo, removeAllActions];
    }
}

unsafe fn insert_char(text: &NSTextView, value: &str) {
    let range: NSRange = msg_send![text, selectedRange];
    let _: () = msg_send![text, insertText:&*NSString::from_str(value), replacementRange:range];
}

unsafe fn inline_image_views(text: &NSTextView) -> Vec<Retained<NSView>> {
    text.subviews()
        .into_iter()
        .filter(|v| v.isKindOfClass(class!(StologyInlineMarkdownImage)))
        .collect()
}

unsafe fn inline_table_count(text: &NSTextView) -> usize {
    text.subviews()
        .into_iter()
        .filter(|v| v.isKindOfClass(class!(StologyInlineMarkdownTable)))
        .count()
}

unsafe fn mouse_moved_event(window: &NSWindow, point_in_window: NSPoint) -> Retained<NSEvent> {
    NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::MouseMoved,
        point_in_window,
        NSEventModifierFlags::empty(),
        0.0,
        window.windowNumber(),
        None,
        0,
        1,
        1.0,
    )
    .expect("mouseMoved event")
}

unsafe fn reset_document(text: &NSTextView, source: &str, base_dir: &Path, width: f64) {
    let mut size = text.frame().size;
    if (size.width - width).abs() > 0.01 {
        size.width = width;
        text.setFrameSize(size);
    }
    text.setString(&NSString::from_str(source));
    clear_undo(text);
    let anchor_end = source
        .find(ANCHOR_LINE)
        .expect("anchor line missing")
        + ANCHOR_LINE.len();
    let utf16_pos = source[..anchor_end].encode_utf16().count();
    text.setSelectedRange(NSRange::new(utf16_pos, 0));
    editor::style_with_base(text, Some(base_dir));
    text.sizeToFit();
    text.scrollRangeToVisible(NSRange::new(utf16_pos, 0));
    editor::style_if_changed(text, Some(base_dir));
}

fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().expect("main thread");
        let _app = NSApplication::sharedApplication(mtm);

        // Register SUIT fonts from repo assets so Korean glyphs match production metrics.
        for weight in ["Regular", "Medium", "SemiBold", "Bold"] {
            let path = format!(
                "{}/../assets/fonts/SUIT-{weight}.otf",
                env!("CARGO_MANIFEST_DIR")
            );
            let url = objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&path));
            assert!(
                CTFontManagerRegisterFontsForURL(
                    Retained::as_ptr(&url).cast(),
                    1,
                    std::ptr::null_mut()
                ),
                "SUIT font missing: {path}"
            );
        }

        // Prepare isolated temp dir with 5 deterministic PNGs.
        let temp_root = tempfile::Builder::new()
            .prefix("stology-track4-bench-")
            .tempdir()
            .expect("tempdir");
        std::env::set_var("STOLOGY_DATA_DIR", temp_root.path());

        let fixture_png = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../qa/fixtures/diagram.png");
        let png_bytes = std::fs::read(&fixture_png).unwrap_or_else(|_| FALLBACK_PNG.to_vec());
        for i in 0..5 {
            std::fs::write(temp_root.path().join(format!("img_{i}.png")), &png_bytes)
                .expect("write fixture png");
        }

        let source = build_fixture_note();
        let line_count = source.lines().count();
        let byte_count = source.len();
        let utf16_count = source.encode_utf16().count();
        let code_block_count = source.matches("```rust").count() + source.matches("```python").count();

        let base_width = 760.0;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(base_width, 700.0));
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
        assert!(window.makeFirstResponder(Some(&text)));

        // Warm-up / initial cold style measurement
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let _ = editor::take_highlight_runs();
        let _ = editor::take_restyled_lines();
        let cold_start = Instant::now();
        reset_document(&text, &source, temp_root.path(), base_width);
        let cold_style_ms = cold_start.elapsed().as_secs_f64() * 1000.0;
        let cold_parse_runs = editor::take_parse_runs();
        let cold_utf8_copies = editor::take_utf8_copy_runs();
        let cold_highlight_runs = editor::take_highlight_runs();
        let cold_restyled_lines = editor::take_restyled_lines();

        let initial_images = inline_image_views(&text).len();
        let initial_tables = inline_table_count(&text);
        if initial_images == 0 || initial_tables == 0 {
            let tf = text.frame();
            let vr = text.visibleRect();
            eprintln!(
                "DEBUG text.frame=({},{},{}x{}), visibleRect=({},{},{}x{}), images={initial_images}, tables={initial_tables}",
                tf.origin.x, tf.origin.y, tf.size.width, tf.size.height,
                vr.origin.x, vr.origin.y, vr.size.width, vr.size.height
            );
        }
        assert!(
            (1..=5).contains(&initial_images),
            "expected visible inline images (viewport-culled), got {initial_images}"
        );
        assert!(
            (1..=5).contains(&initial_tables),
            "expected visible inline tables (viewport-culled), got {initial_tables}"
        );
        assert_eq!(code_block_count, 20, "expected 20 code blocks");

        println!("=== Track 4 Benchmark Fixture ===");
        println!(
            "lines={line_count}, bytes={byte_count} (~{:.1} KB), utf16_units={utf16_count}, code_blocks={code_block_count}, visible_tables={initial_tables}/5, visible_images={initial_images}/5",
            byte_count as f64 / 1024.0
        );
        println!(
            "initial_cold_style: {cold_style_ms:.2} ms (parse_runs={cold_parse_runs}, utf8_copies={cold_utf8_copies}, highlight_runs={cold_highlight_runs}, restyled_lines={cold_restyled_lines})"
        );

        // ------------------------------------------------------------------
        // 1. 50 single-character insertions (typing mid-document)
        // ------------------------------------------------------------------
        reset_document(&text, &source, temp_root.path(), base_width);
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let _ = editor::take_highlight_runs();
        let _ = editor::take_restyled_lines();
        let mut typing_image_ptrs: HashSet<usize> = inline_image_views(&text)
            .iter()
            .map(|v| Retained::as_ptr(v) as usize)
            .collect();
        let mut typing_kept_views: Vec<Retained<NSView>> = inline_image_views(&text);
        let mut typing_new_image_allocs = 0usize;

        let mut typing_ms = Vec::with_capacity(50);
        for _ in 0..50 {
            let t0 = Instant::now();
            insert_char(&text, "a");
            typing_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

            for v in inline_image_views(&text) {
                let ptr = Retained::as_ptr(&v) as usize;
                if typing_image_ptrs.insert(ptr) {
                    typing_new_image_allocs += 1;
                    typing_kept_views.push(v);
                }
            }
        }
        let typing_parse_runs = editor::take_parse_runs();
        let typing_utf8_copies = editor::take_utf8_copy_runs();
        let typing_highlight_runs = editor::take_highlight_runs();
        let typing_restyled_lines = editor::take_restyled_lines();
        let typing_stats = summarize(&typing_ms);
        drop(typing_kept_views);

        println!("\n=== 1. 50 Single-Char Insertions (mid-document) ===");
        println!(
            "latency_ms: p50={:.3} ms, p95={:.3} ms, min={:.3} ms, max={:.3} ms, mean={:.3} ms",
            typing_stats.p50, typing_stats.p95, typing_stats.min, typing_stats.max, typing_stats.mean
        );
        println!(
            "parse_runs_total={typing_parse_runs}, utf8_copies_total={typing_utf8_copies}, highlight_runs_total={typing_highlight_runs}, restyled_lines_total={typing_restyled_lines}, inline_image_allocs_total={typing_new_image_allocs}"
        );

        // ------------------------------------------------------------------
        // 2. 20 Korean Hangul IME `setMarkedText:` jamo updates
        // ------------------------------------------------------------------
        reset_document(&text, &source, temp_root.path(), base_width);
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let _ = editor::take_highlight_runs();
        let _ = editor::take_restyled_lines();

        let initial_views = inline_image_views(&text);
        let initial_ime_view_count = initial_views.len();
        let mut ime_seen_ptrs: HashSet<usize> = initial_views
            .iter()
            .map(|v| Retained::as_ptr(v) as usize)
            .collect();
        // Hold old Retained<NSView> so freed allocations cannot alias new ones.
        let mut ime_kept_views: Vec<Retained<NSView>> = initial_views;
        let mut ime_new_image_allocs = 0usize;
        let mut ime_view_counts = Vec::with_capacity(20);

        let jamo_steps = [
            "ㄱ", "가", "각", "각ㄴ", "각나", "각난", "각난ㄷ", "각난다", "각난달", "각난달ㄹ",
            "각난달라", "각난달락", "각난달락ㅁ", "각난달락마", "각난달락막", "각난달락막ㅂ",
            "각난달락막바", "각난달락막박", "각난달락막박ㅅ", "각난달락막박사",
        ];
        assert_eq!(jamo_steps.len(), 20);

        let mut ime_ms = Vec::with_capacity(20);
        let at_caret = NSRange::new(usize::MAX, 0);
        for step in jamo_steps {
            let s = NSString::from_str(step);
            let sel = NSRange::new(step.encode_utf16().count(), 0);
            let t0 = Instant::now();
            let _: () = msg_send![&*text, setMarkedText:&*s, selectedRange:sel, replacementRange:at_caret];
            ime_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

            let current_views = inline_image_views(&text);
            ime_view_counts.push(current_views.len());
            for v in current_views {
                let ptr = Retained::as_ptr(&v) as usize;
                if ime_seen_ptrs.insert(ptr) {
                    ime_new_image_allocs += 1;
                    ime_kept_views.push(v);
                }
            }
        }
        let marked_active: bool = msg_send![&*text, hasMarkedText];
        assert!(marked_active, "expected active marked text after 20 setMarkedText calls");
        let ime_parse_runs = editor::take_parse_runs();
        let ime_utf8_copies = editor::take_utf8_copy_runs();
        let ime_highlight_runs = editor::take_highlight_runs();
        let ime_restyled_lines = editor::take_restyled_lines();
        let ime_stats = summarize(&ime_ms);
        // Commit cleanly
        insert_char(&text, "각난달락막박사");
        let still_marked: bool = msg_send![&*text, hasMarkedText];
        assert!(!still_marked, "expected composition committed");
        assert_eq!(inline_image_views(&text).len(), initial_ime_view_count);
        drop(ime_kept_views);

        println!("\n=== 2. 20 Korean Hangul IME `setMarkedText:` Updates ===");
        println!(
            "latency_ms: p50={:.3} ms, p95={:.3} ms, min={:.3} ms, max={:.3} ms, mean={:.3} ms",
            ime_stats.p50, ime_stats.p95, ime_stats.min, ime_stats.max, ime_stats.mean
        );
        println!(
            "inline_image_view_count_per_step={:?}, inline_image_reallocations_during_composition={ime_new_image_allocs}, parse_runs={ime_parse_runs}, utf8_copies={ime_utf8_copies}, highlight_runs={ime_highlight_runs}, restyled_lines={ime_restyled_lines}",
            ime_view_counts.first().copied().unwrap_or(0)
        );

        // ------------------------------------------------------------------
        // 3. 15 `setFrameSize:` resize frames (simulating `animate_sidebar`)
        // ------------------------------------------------------------------
        reset_document(&text, &source, temp_root.path(), base_width);
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let _ = editor::take_highlight_runs();
        let _ = editor::take_restyled_lines();
        let mut resize_image_ptrs: HashSet<usize> = inline_image_views(&text)
            .iter()
            .map(|v| Retained::as_ptr(v) as usize)
            .collect();
        let mut resize_kept_views: Vec<Retained<NSView>> = inline_image_views(&text);
        let mut resize_new_image_allocs = 0usize;

        let mut resize_ms = Vec::with_capacity(15);
        editor::set_defer_restyle(&text, true);
        for frame_idx in 1..=15 {
            let w = base_width - (frame_idx as f64) * 13.0;
            let h = text.frame().size.height;
            let t0 = Instant::now();
            text.setFrameSize(NSSize::new(w, h));
            resize_ms.push(t0.elapsed().as_secs_f64() * 1000.0);

            for v in inline_image_views(&text) {
                let ptr = Retained::as_ptr(&v) as usize;
                if resize_image_ptrs.insert(ptr) {
                    resize_new_image_allocs += 1;
                    resize_kept_views.push(v);
                }
            }
        }
        let resize_parse_runs = editor::take_parse_runs();
        let resize_utf8_copies = editor::take_utf8_copy_runs();
        let resize_highlight_runs = editor::take_highlight_runs();
        let resize_restyled_lines = editor::take_restyled_lines();
        let t_settle = Instant::now();
        editor::set_defer_restyle(&text, false);
        editor::style_with_base(&text, Some(temp_root.path()));
        let resize_settle_ms = t_settle.elapsed().as_secs_f64() * 1000.0;
        let resize_stats = summarize(&resize_ms);
        drop(resize_kept_views);

        println!("\n=== 3. 15 `setFrameSize:` Resize Frames (sidebar slide) ===");
        println!(
            "latency_ms: p50={:.3} ms, p95={:.3} ms, min={:.3} ms, max={:.3} ms, mean={:.3} ms (final_settle={resize_settle_ms:.3} ms)",
            resize_stats.p50, resize_stats.p95, resize_stats.min, resize_stats.max, resize_stats.mean
        );
        println!(
            "during_motion: parse_runs={resize_parse_runs}, utf8_copies={resize_utf8_copies}, highlight_runs={resize_highlight_runs}, restyled_lines={resize_restyled_lines}, inline_image_reallocs={resize_new_image_allocs}"
        );

        // ------------------------------------------------------------------
        // 4. 30 `hover_block` / `mouseMoved:` checks
        // ------------------------------------------------------------------
        reset_document(&text, &source, temp_root.path(), base_width);
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let vis_top = text.visibleRect().origin.y;
        let mut hover_us = Vec::with_capacity(30);
        for i in 0..30 {
            let pt_in_text = NSPoint::new(140.0, vis_top + 24.0 + (i as f64) * 20.0);
            let pt_in_win = text.convertPoint_toView(pt_in_text, None);
            let ev = mouse_moved_event(&window, pt_in_win);
            let t0 = Instant::now();
            let _: () = msg_send![&*text, mouseMoved:&*ev];
            hover_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let hover_parse_runs = editor::take_parse_runs();
        let hover_utf8_copies = editor::take_utf8_copy_runs();
        let hover_all = summarize(&hover_us);
        let hover_warm = summarize(&hover_us[1..]);

        println!("\n=== 4. 30 `hover_block` / `mouseMoved:` Checks ===");
        println!(
            "all_30_us:  p50={:.1} us ({:.3} ms), p95={:.1} us ({:.3} ms), min={:.1} us, max={:.1} us, mean={:.1} us",
            hover_all.p50, hover_all.p50 / 1000.0,
            hover_all.p95, hover_all.p95 / 1000.0,
            hover_all.min, hover_all.max, hover_all.mean
        );
        println!(
            "cold_first={:.1} us ({:.3} ms) | warm_29_us: p50={:.1} us ({:.3} ms), p95={:.1} us ({:.3} ms) | parse_runs={hover_parse_runs}, utf8_copies={hover_utf8_copies}",
            hover_us[0], hover_us[0] / 1000.0,
            hover_warm.p50, hover_warm.p50 / 1000.0,
            hover_warm.p95, hover_warm.p95 / 1000.0
        );

        // ------------------------------------------------------------------
        // 5. 50 idle `capture_change()` / `is_dirty` checks
        // ------------------------------------------------------------------
        reset_document(&text, &source, temp_root.path(), base_width);
        let _ = editor::take_parse_runs();
        let _ = editor::take_utf8_copy_runs();
        let last_gen = editor::edit_generation(&text);

        // 5a. Track 4 `capture_change()` edit_generation O(1) check (main.rs:2975-2978)
        let mut capture_only_us = Vec::with_capacity(50);
        for _ in 0..50 {
            let t0 = Instant::now();
            let changed = editor::edit_generation(&text) != last_gen;
            black_box(changed);
            capture_only_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let capture_only_stats = summarize(&capture_only_us);

        // 5b. Track 4 `editor::style_if_changed` idle check
        let mut style_if_changed_us = Vec::with_capacity(50);
        for _ in 0..50 {
            let t0 = Instant::now();
            editor::style_if_changed(&text, Some(temp_root.path()));
            style_if_changed_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let style_if_changed_stats = summarize(&style_if_changed_us);

        // 5c. Combined idle tick check (capture_change check + style_if_changed)
        let mut combined_idle_us = Vec::with_capacity(50);
        for _ in 0..50 {
            let t0 = Instant::now();
            let changed = editor::edit_generation(&text) != last_gen;
            black_box(changed);
            editor::style_if_changed(&text, Some(temp_root.path()));
            combined_idle_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
        let idle_parse_runs = editor::take_parse_runs();
        let idle_utf8_copies = editor::take_utf8_copy_runs();
        let combined_idle_stats = summarize(&combined_idle_us);

        println!("\n=== 5. 50 Idle `capture_change()` / `is_dirty` Checks ===");
        println!(
            "capture_change_gen_chk_us: p50={:.1} us ({:.3} ms), p95={:.1} us ({:.3} ms), min={:.1} us, max={:.1} us",
            capture_only_stats.p50, capture_only_stats.p50 / 1000.0,
            capture_only_stats.p95, capture_only_stats.p95 / 1000.0,
            capture_only_stats.min, capture_only_stats.max
        );
        println!(
            "style_if_changed_idle_us:  p50={:.1} us ({:.3} ms), p95={:.1} us ({:.3} ms), min={:.1} us, max={:.1} us",
            style_if_changed_stats.p50, style_if_changed_stats.p50 / 1000.0,
            style_if_changed_stats.p95, style_if_changed_stats.p95 / 1000.0,
            style_if_changed_stats.min, style_if_changed_stats.max
        );
        println!(
            "combined_idle_tick_us:     p50={:.1} us ({:.3} ms), p95={:.1} us ({:.3} ms), min={:.1} us, max={:.1} us (parse_runs={idle_parse_runs}, utf8_copies={idle_utf8_copies})",
            combined_idle_stats.p50, combined_idle_stats.p50 / 1000.0,
            combined_idle_stats.p95, combined_idle_stats.p95 / 1000.0,
            combined_idle_stats.min, combined_idle_stats.max
        );

        let exceptions = editor::EXCEPTIONS.load(Ordering::Relaxed);
        assert_eq!(exceptions, 0, "Objective-C exceptions occurred: {exceptions}");
        println!("\nexceptions={exceptions}");
    }
}
