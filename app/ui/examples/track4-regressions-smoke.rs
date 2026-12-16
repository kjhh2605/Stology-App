//! Track 4 regression checks for viewport scroll observer, InlineImage disk
//! replacement/deletion, and selected InlineImage reuse.
//!
//! Run:
//!   cargo run --locked --manifest-path app/ui/Cargo.toml --example track4-regressions-smoke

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

use objc2::{class, msg_send, rc::Retained, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSDictionary, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use std::path::Path;
use std::sync::atomic::Ordering;

fn make_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut data = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        data.extend_from_slice(&rgba);
    }
    unsafe {
        let rep = NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            (width * 4) as isize,
            32,
        )
        .expect("bitmap rep");
        std::ptr::copy_nonoverlapping(data.as_ptr(), rep.bitmapData(), data.len());
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
            .expect("png data")
            .to_vec()
    }
}

unsafe fn make_window_editor(
    width: f64,
    height: f64,
) -> (Retained<NSWindow>, Retained<NSScrollView>, Retained<NSTextView>) {
    let mtm = MainThreadMarker::new().unwrap();
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height));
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
    window.orderBack(None);
    window.displayIfNeeded();
    (window, scroll, text)
}

unsafe fn inline_images(text: &NSTextView) -> Vec<Retained<NSView>> {
    text.subviews()
        .into_iter()
        .filter(|v| v.isKindOfClass(class!(StologyInlineMarkdownImage)))
        .collect()
}

unsafe fn check_scroll_observer_fires(dir: &Path) -> Result<(), String> {
    let (_w, scroll, text) = make_window_editor(760.0, 500.0);
    let mut doc = String::from("# Scroll Check\n\n");
    for i in 0..80 {
        doc.push_str(&format!("- [ ] Task {i}\n\nParagraph {i}\n\n"));
    }
    doc.push_str("![Bottom](img_check.png)\n");
    std::fs::write(dir.join("img_check.png"), make_png(200, 100, [10, 80, 200, 255])).unwrap();

    text.setString(&NSString::from_str(&doc));
    editor::style_with_base(&text, Some(dir));
    let rl = objc2_foundation::NSRunLoop::currentRunLoop();
    rl.runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.05));

    let clip = scroll.contentView();
    clip.scrollToPoint(NSPoint::new(0.0, 1800.0));
    scroll.reflectScrolledClipView(&clip);
    rl.runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(0.02));

    let first_task_y = text
        .subviews()
        .into_iter()
        .find(|v| v.isKindOfClass(class!(StologyMarkdownTaskCheckbox)))
        .map(|v| v.frame().origin.y);
    if first_task_y.is_none_or(|y| y < 1000.0) {
        return Err(format!(
            "stologyViewportScrolled: did not update viewport overlays on clip scroll (first_task_y={first_task_y:?})"
        ));
    }
    Ok(())
}

unsafe fn check_image_file_replace_and_delete(dir: &Path) -> Result<(), String> {
    let (_w, _s, text) = make_window_editor(700.0, 600.0);
    let img_path = dir.join("img_dyn.png");
    std::fs::write(&img_path, make_png(120, 80, [255, 0, 0, 255])).unwrap();
    let doc = "앞\n\n![동적](img_dyn.png)\n\n뒤\n";
    text.setString(&NSString::from_str(doc));
    editor::style_with_base(&text, Some(dir));

    let imgs0 = inline_images(&text);
    if imgs0.len() != 1 {
        return Err(format!("expected 1 initial image, got {}", imgs0.len()));
    }

    // Overwrite file on disk with different dimensions (240x160)
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&img_path, make_png(240, 160, [0, 0, 255, 255])).unwrap();
    editor::replace_document(&text, "앞\n\n![동적](img_dyn.png)\n\n뒤 수정\n");
    let imgs1 = inline_images(&text);
    if imgs1.len() != 1 || (imgs1[0].frame().size.width - 240.0).abs() > 1.0 {
        return Err(format!(
            "InlineImage kept stale image after disk replacement: size={:?}, expected ~240x160",
            imgs1.first().map(|v| v.frame().size)
        ));
    }

    // Delete file on disk
    std::fs::remove_file(&img_path).unwrap();
    editor::replace_document(&text, "앞\n\n![동적](img_dyn.png)\n\n뒤 삭제\n");
    let imgs2 = inline_images(&text);
    if !imgs2.is_empty() {
        return Err(format!(
            "InlineImage remained visible ({} views) after image file deleted from disk",
            imgs2.len()
        ));
    }
    Ok(())
}

unsafe fn check_selected_image_reuse(dir: &Path) -> Result<(), String> {
    let (_w, _s, text) = make_window_editor(700.0, 600.0);
    std::fs::write(dir.join("img_sel.png"), make_png(200, 100, [40, 180, 90, 255])).unwrap();
    let doc = "앞\n\n![선택](img_sel.png)\n\n뒤\n";
    text.setString(&NSString::from_str(doc));
    editor::style_with_base(&text, Some(dir));

    let img0 = inline_images(&text).pop().unwrap();
    let ptr0 = Retained::as_ptr(&img0) as usize;
    let f0 = img0.frame();
    let pt_in_img = NSPoint::new(f0.size.width / 2.0, f0.size.height / 2.0);
    let pt_in_win = img0.convertPoint_toView(pt_in_img, None);
    let down = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseDown, pt_in_win, NSEventModifierFlags::empty(), 0.0, 0, None, 0, 1, 1.0,
    ).unwrap();
    let up = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp, pt_in_win, NSEventModifierFlags::empty(), 0.0, 0, None, 0, 1, 1.0,
    ).unwrap();
    let _: () = msg_send![&*img0, mouseDown: &*down];
    let _: () = msg_send![&*img0, mouseUp: &*up];

    editor::replace_document(&text, "앞\n\n![선택](img_sel.png)\n\n뒤!\n");
    let img1 = inline_images(&text).pop().unwrap();
    let ptr1 = Retained::as_ptr(&img1) as usize;
    if ptr0 != ptr1 {
        return Err(format!(
            "Selected InlineImage was reallocated instead of reused ({ptr0:#x} -> {ptr1:#x})"
        ));
    }
    Ok(())
}

fn main() {
    unsafe {
        let mtm = MainThreadMarker::new().unwrap();
        let _app = NSApplication::sharedApplication(mtm);
        let temp_dir = tempfile::Builder::new()
            .prefix("stology-t4-reg-")
            .tempdir()
            .unwrap();
        std::env::set_var("STOLOGY_DATA_DIR", temp_dir.path());

        let checks = [
            ("scroll_observer_fires", check_scroll_observer_fires(temp_dir.path())),
            ("image_file_replace_and_delete", check_image_file_replace_and_delete(temp_dir.path())),
            ("selected_image_reuse", check_selected_image_reuse(temp_dir.path())),
        ];
        let mut failed = 0usize;
        for (name, res) in checks {
            match res {
                Ok(()) => println!("PASS: {name}"),
                Err(msg) => {
                    println!("FAIL: {name}: {msg}");
                    failed += 1;
                }
            }
        }
        assert_eq!(editor::EXCEPTIONS.load(Ordering::Relaxed), 0);
        if failed > 0 {
            std::process::exit(1);
        }
    }
}
