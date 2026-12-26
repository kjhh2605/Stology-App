//! Track 4 regression checks for viewport scroll observer, InlineImage disk
//! replacement/deletion, selected InlineImage reuse, and the place of images
//! above the line being written at the end of a note.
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
    let doc = "앞\n\n![동적](img_dyn.png)\n\n뒤\n다음 문단\n여기에서 입력";
    text.setString(&NSString::from_str(doc));
    editor::style_with_base(&text, Some(dir));
    let write_at_end = |value: &str| {
        use objc2_foundation::NSRange;
        let end = NSRange::new(text.string().length(), 0);
        text.setSelectedRange(end);
        let _: () = msg_send![&*text, insertText:&*NSString::from_str(value), replacementRange:end];
        editor::style_if_changed(&text, Some(dir));
    };
    // An unresolved image displays its alt text between the hidden brackets.
    let alt_font = || {
        let storage = text.textStorage().unwrap();
        let font: Retained<NSFont> = msg_send![&*storage, attribute:NSFontAttributeName,
            atIndex:5usize, effectiveRange:std::ptr::null_mut::<objc2_foundation::NSRange>()];
        font.pointSize()
    };

    let imgs0 = inline_images(&text);
    if imgs0.len() != 1 {
        return Err(format!("expected 1 initial image, got {}", imgs0.len()));
    }

    // Overwrite file on disk with different dimensions (240x160)
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&img_path, make_png(240, 160, [0, 0, 255, 255])).unwrap();
    write_at_end(" 수정");
    let imgs1 = inline_images(&text);
    if imgs1.len() != 1 || (imgs1[0].frame().size.width - 240.0).abs() > 1.0 {
        return Err(format!(
            "InlineImage kept stale image after disk replacement: size={:?}, expected ~240x160",
            imgs1.first().map(|v| v.frame().size)
        ));
    }

    // Delete file on disk
    std::fs::remove_file(&img_path).unwrap();
    write_at_end(" 삭제");
    let imgs2 = inline_images(&text);
    if !imgs2.is_empty() {
        return Err(format!(
            "InlineImage remained visible ({} views) after image file deleted from disk",
            imgs2.len()
        ));
    }
    if alt_font() < 1.0 {
        return Err("the link to a deleted image is still invisible".to_owned());
    }
    std::fs::write(&img_path, make_png(120, 80, [255, 0, 0, 255])).unwrap();
    write_at_end(" 복구");
    if alt_font() >= 1.0 || inline_images(&text).len() != 1 {
        return Err("the restored image overlaps its source".to_owned());
    }
    text.setString(&NSString::from_str("앞\n\n![](missing.png)\n"));
    editor::style_with_base(&text, Some(dir));
    if alt_font() < 1.0 || !inline_images(&text).is_empty() {
        return Err("a broken image without a label left an invisible line".to_owned());
    }
    Ok(())
}

unsafe fn check_image_directory(dir: &Path) -> Result<(), String> {
    let (_w, _s, text) = make_window_editor(700.0, 600.0);
    let sub = dir.join("다른 폴더");
    std::fs::create_dir(&sub).unwrap();
    for (base, width) in [(dir, 120), (sub.as_path(), 240)] {
        std::fs::write(base.join("same.png"), make_png(width, 80, [40, 180, 90, 255])).unwrap();
    }
    let doc = "앞\n\n![사진](same.png)\n\n뒤";
    text.setString(&NSString::from_str(doc));
    editor::style_with_base(&text, Some(dir));
    editor::style_if_changed(&text, Some(&sub));
    let width = || inline_images(&text).first().map(|v| v.frame().size.width.round() as usize);
    if width() != Some(240) {
        return Err(format!("the previous folder's image survived a move: {:?}", width()));
    }
    editor::refresh_theme(&text);
    let _: () = msg_send![&*text, insertText:&*NSString::from_str("글"), replacementRange:objc2_foundation::NSRange::new(text.string().length(), 0)];
    if width() != Some(240) {
        return Err("the relative image disappeared after changing theme and typing".into());
    }
    Ok(())
}

unsafe fn check_diagram_refresh(dir: &Path) -> Result<(), String> {
    use stology_core::diagram_svg::{Diagram, Element, Kind};
    let (_w, _s, text) = make_window_editor(700.0, 600.0);
    let name = ".diagram/abcd1234-1234-1234-1234-123456789012.svg";
    std::fs::create_dir_all(dir.join(".diagram")).unwrap();
    let doc = format!("수업\n\n![그림](<{name}>)\n\n아래");
    let mut shape = Element::new(1, Kind::Rect, [20., 20.]);
    shape.b = [140., 95.];
    let diagram = Diagram(vec![shape]);
    let write = |title| std::fs::write(dir.join(name), diagram.svg(title).unwrap()).unwrap();
    write("처음");
    text.setString(&NSString::from_str(&doc));
    editor::style_with_base(&text, Some(dir));
    let first = inline_images(&text).pop().ok_or("missing diagram")?;
    let before = first.downcast_ref::<NSImageView>().unwrap().image().unwrap();
    write("수정");
    editor::refresh_diagram(&text, dir, name);
    let view = inline_images(&text).pop().ok_or("missing updated diagram")?;
    let after = view.downcast_ref::<NSImageView>().unwrap().image().unwrap();
    let title: Retained<NSString> = msg_send![&*view, accessibilityLabel];
    if Retained::as_ptr(&before) == Retained::as_ptr(&after) || !title.to_string().contains("수정") {
        return Err("a same-sized diagram kept its old picture or title".into());
    }
    assert_eq!(text.string().to_string(), doc);
    Ok(())
}

/// A sequential scan of more than 256 files used to evict every image,
/// including the one on screen, on each keystroke.
unsafe fn check_many_images(dir: &Path) -> Result<(), String> {
    use objc2_foundation::NSRange;
    let (_w, _s, text) = make_window_editor(700.0, 500.0);
    let mut note = String::from("여기에서 쓴다\n\n");
    let bytes = make_png(60, 45, [10, 80, 200, 255]);
    for i in 0..257 {
        std::fs::write(dir.join(format!("pic-{i}.png")), &bytes).unwrap();
        note.push_str(&format!("![사진](pic-{i}.png)\n\n"));
    }
    std::fs::write(dir.join("pic-256.png"), make_png(127, 91, [255, 0, 0, 255])).unwrap();
    note.push_str("마지막 문단");
    text.setString(&NSString::from_str(&note));
    text.setSelectedRange(NSRange::new(0, 0));
    editor::style_with_base(&text, Some(dir));
    let first = || -> Retained<NSImage> {
        let view = inline_images(&text).into_iter()
            .min_by(|a, b| a.frame().origin.y.total_cmp(&b.frame().origin.y)).unwrap();
        msg_send![&*view, image]
    };
    let visible = first();
    let mut elapsed = Vec::new();
    for _ in 0..12 {
        let start = std::time::Instant::now();
        let at: NSRange = msg_send![&*text, selectedRange];
        let _: () = msg_send![&*text, insertText:&*NSString::from_str("가"), replacementRange:at];
        elapsed.push(start.elapsed());
    }
    elapsed.sort_unstable();
    println!("257 linked images, typing p50 {:?}", elapsed[elapsed.len() / 2]);
    if Retained::as_ptr(&visible) != Retained::as_ptr(&first()) {
        return Err("a visible image was loaded again while typing".into());
    }
    assert_eq!(text.string().to_string(), format!("{}{note}", "가".repeat(12)));
    // Prepending an image changes the ordinal of every other image.
    // The first original image is still visible and can keep its bitmap.
    std::fs::write(dir.join("new.png"), make_png(33, 26, [255, 0, 0, 255])).unwrap();
    let prefix = NSString::from_str("![추가](new.png)\n\n");
    let _: () = msg_send![&*text, insertText:&*prefix, replacementRange:NSRange::new(0, 0)];
    if !inline_images(&text).iter().any(|view| {
        let bitmap: Retained<NSImage> = msg_send![&**view, image];
        Retained::as_ptr(&visible) == Retained::as_ptr(&bitmap)
    }) {
        return Err("prepending a picture evicted unrelated visible pictures".into());
    }
    let _: () = msg_send![&*text, moveToEndOfDocument:std::ptr::null::<objc2::runtime::AnyObject>()];
    spin(0.05);
    editor::style_if_changed(&text, Some(dir));
    if !inline_images(&text).iter().any(|view| (view.frame().size.width - 127.0).abs() < 1.0) {
        return Err(format!("last image missing after scroll: {:?} of {:?}, images {:?}",
            text.visibleRect(), text.frame(), image_frames(&text)));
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

unsafe fn spin(seconds: f64) {
    objc2_foundation::NSRunLoop::currentRunLoop()
        .runUntilDate(&objc2_foundation::NSDate::dateWithTimeIntervalSinceNow(seconds));
}

unsafe fn image_frames(text: &NSTextView) -> Vec<[i64; 4]> {
    let mut frames: Vec<_> = inline_images(text)
        .iter()
        .map(|v| v.frame())
        .map(|f| [f.origin.y, f.origin.x, f.size.width, f.size.height].map(|n| n.round() as i64))
        .collect();
    frames.sort();
    frames
}

/// Typing on the last line of a note, with images scrolled off above it,
/// leaves every image, the height of the note and the scroll where they were,
/// and restyles no more than the lines around the caret.
unsafe fn check_images_stay_while_typing_at_end(dir: &Path) -> Result<(), String> {
    for (name, width, height) in [("a", 1344, 630), ("b", 622, 610), ("c", 560, 606), ("d", 618, 268)] {
        std::fs::write(dir.join(format!("{name}.png")), make_png(width, height, [40, 44, 52, 255])).unwrap();
    }
    let blocks = "### 문제 상황\n본문\n### 대안\n\
        ![이미지](<a.png> \"stology:width=672;x=0.000;wrap=0\")\n\n\
        ![이미지](<b.png> \"stology:width=311;x=0.000;wrap=1\")\n\n\
        ![이미지](<c.png> \"stology:width=280;x=1.000;wrap=1\")\n\n\
        비용 비교\n![이미지](<d.png> \"stology:width=309;x=0.000;wrap=0\")\n\n\n\n---\n### 정책\n* 항목";
    let in_sentence = "머리\n\n앞 ![이미지](<a.png> \"stology:width=672\") 뒤\n\n\
        ![이미지](<d.png> \"stology:width=309;x=0.000;wrap=0\")\n\n하나\n\n둘\n\n셋\n\n넷\n\n다섯\n\n여섯\n\n끝";
    // Text beside an image: its last line holds room open on every pass.
    let beside = "![이미지](<a.png> \"stology:width=311;x=0.000;wrap=1\")\n\n옆 글\n\n\
        ![이미지](<b.png> \"stology:width=311;x=0.000;wrap=1\")\n\n옆 글\n\n\
        ![이미지](<d.png> \"stology:width=309;x=0.000;wrap=0\")\n\n하나\n\n둘\n\n셋\n\n끝";
    let none = objc2_foundation::NSRange::new(objc2_foundation::NSNotFound as usize, 0);
    for (name, doc, most) in [("blocks", blocks, Some(4)), ("in_sentence", in_sentence, Some(4)), ("beside", beside, None)] {
        for height in [740.0, 600.0, 400.0] {
            for composing in [false, true] {
                let at = format!("{name} {height} composing={composing}");
                let (_w, scroll, text) = make_window_editor(780.0, height);
                text.setString(&NSString::from_str(doc));
                editor::style_with_base(&text, Some(dir));
                spin(0.05);
                let end = objc2_foundation::NSRange::new(text.string().length(), 0);
                text.setSelectedRange(end);
                text.scrollRangeToVisible(end);
                spin(0.05);
                editor::style_if_changed(&text, Some(dir));
                let seen = |text: &NSTextView| (text.frame().size.height.round(), scroll.contentView().bounds().origin.y.round());
                let (frames, place) = (image_frames(&text), seen(&text));
                if frames.is_empty() {
                    return Err(format!("{at}: no image drawn before typing"));
                }
                for n in 1..=3 {
                    if composing {
                        for part in ["ㅎ", "하", "한"] {
                            let _: () = msg_send![&*text, setMarkedText: &*NSString::from_str(part), selectedRange: objc2_foundation::NSRange::new(1, 0), replacementRange: none];
                        }
                    }
                    let _ = editor::take_restyled_lines();
                    let typed = NSString::from_str(if composing { "한" } else { "a" });
                    let _: () = msg_send![&*text, insertText: &*typed, replacementRange: none];
                    let lines = editor::take_restyled_lines();
                    spin(0.05);
                    editor::style_if_changed(&text, Some(dir));
                    let now = (image_frames(&text), seen(&text));
                    if now != (frames.clone(), place) {
                        return Err(format!("{at}: key {n} moved the note: {frames:?} {place:?} -> {now:?}"));
                    }
                    if most.is_some_and(|most| lines > most) {
                        return Err(format!("{at}: key {n} restyled {lines} lines"));
                    }
                }
            }
        }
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
            ("image_directory", check_image_directory(temp_dir.path())),
            ("diagram_refresh", check_diagram_refresh(temp_dir.path())),
            ("selected_image_reuse", check_selected_image_reuse(temp_dir.path())),
            ("many_images", check_many_images(temp_dir.path())),
            ("images_stay_while_typing_at_end", check_images_stay_while_typing_at_end(temp_dir.path())),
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
