//! Markup style controls driven through the real toolbar in a hidden window.
//! An optional path keeps the saved PDF for looking at the rendered result.
//! cargo run --manifest-path app/ui/Cargo.toml --example pdf-style-smoke [-- <output.pdf>]
#[path = "../src/font.rs"]
mod font;
#[path = "../src/pdf_annotations.rs"]
#[allow(dead_code)]
mod pdf_annotations;
#[path = "support/controls.rs"]
#[allow(dead_code)]
mod controls;
use controls::{button, choose, mouse};
use objc2::{
    class, msg_send,
    rc::{Allocated, Retained},
    runtime::AnyObject,
    MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSDate, NSPoint, NSRange, NSRect, NSRunLoop, NSSize, NSString, NSURL};
use pdf_annotations::{read_page, style, validate_roundtrip};
use serde_json::{json, Value};
use std::{cell::RefCell, path::Path, rc::Rc};
#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {}

const MARQUEE: isize = 10;
// Tags follow the control order: highlighter, ink, opacity, width, text size.
const SOFT: isize = 100;
const INK: isize = 110;
const OPACITY: isize = 120;
const WIDTH: isize = 130;
const SIZE: isize = 140;

fn fixture(path: &Path) {
    let text = "BT /F1 20 Tf 60 700 Td (First highlighted line) Tj 0 -30 Td (Second highlighted line) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
    ];
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![];
    for (i, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for offset in &offsets {
        bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let size = offsets.len() + 1;
    bytes.extend_from_slice(format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    std::fs::write(path, bytes).unwrap();
}
unsafe fn open(path: &Path) -> Retained<AnyObject> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
    let allocated: Allocated<AnyObject> = msg_send![class!(PDFDocument), alloc];
    msg_send![allocated, initWithURL: &*url]
}
fn of_kind(all: &[Value], kind: &str) -> Vec<Value> {
    all.iter().filter(|v| v["type"] == kind).cloned().collect()
}

fn main() {
    unsafe {
        objc2::rc::autoreleasepool(|_| {
            let mtm = MainThreadMarker::new().unwrap();
            let _app = NSApplication::sharedApplication(mtm);
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("style.pdf");
            fixture(&path);
            let document = open(&path);
            let page: Retained<AnyObject> = msg_send![&*document, pageAtIndex: 0usize];
            let pdf: Retained<NSView> = msg_send![class!(PDFView), new];
            let _: () = msg_send![&*pdf, setDocument: &*document];
            let _: () = msg_send![&*pdf, setAutoScales: false];
            let commands = Rc::new(RefCell::new(Vec::<Value>::new()));
            let recorded = commands.clone();
            let frame = NSRect::new(NSPoint::ZERO, NSSize::new(800., 700.));
            let root = pdf_annotations::create(&pdf, frame, Rc::new(move |c| {
                recorded.borrow_mut().push(c);
                Ok(())
            }));
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm), frame, NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false);
            window.setReleasedWhenClosed(false);
            window.setContentView(Some(&root));
            root.layoutSubtreeIfNeeded();
            let _: () = msg_send![&*pdf, setScaleFactor: 0.7f64];
            let _: () = msg_send![&*pdf, layoutDocumentView];
            let overlay = root.subviews().iter().find(|view| {
                let yes: bool = msg_send![&**view, isKindOfClass: class!(StologyPDFAnnotationOverlay)];
                yes
            }).unwrap();
            let at = |x: f64, y: f64| -> NSPoint {
                let p: NSPoint = msg_send![&*pdf, convertPoint: NSPoint::new(x, y), fromPage: &*page];
                pdf.convertPoint_toView(p, None)
            };
            let drag = |x0: f64, y0: f64, x1: f64, y1: f64| {
                mouse(&overlay, &window, NSEventType::LeftMouseDown, at(x0, y0));
                mouse(&overlay, &window, NSEventType::LeftMouseDragged, at(x1, y1));
                mouse(&overlay, &window, NSEventType::LeftMouseUp, at(x1, y1));
            };
            let all = || read_page(&document, 0);
            let shown = |tag: isize| !button(&root, tag).isHidden();
            let select_text = || {
                let area = NSRect::new(NSPoint::new(50., 660.), NSSize::new(400., 70.));
                let selection: Retained<AnyObject> = msg_send![&*page, selectionForRect: area];
                let _: () = msg_send![&*pdf, setCurrentSelection: &*selection];
            };

            // Each tool offers only the properties it has.
            for (tool, expected) in [
                (0, vec![]), (6, vec![SOFT]), (1, vec![]), (MARQUEE, vec![]), (2, vec![SOFT, OPACITY]),
                (3, vec![INK, WIDTH]), (5, vec![INK, WIDTH]),
            ] {
                choose(&root, tool);
                for group in [SOFT, INK, OPACITY, WIDTH, SIZE] {
                    assert_eq!(shown(group), expected.contains(&group), "tool {tool} group {group}");
                }
            }
            // Two highlighted lines are one item: one command, recolor, undo, delete.
            choose(&root, 6);
            choose(&root, SOFT + 1);
            assert!(commands.borrow().is_empty() && button(&root, 6).state() == 1);
            choose(&root, 0);
            select_text();
            choose(&root, 6);
            let lines = all();
            assert_eq!((lines.len(), commands.borrow().len()), (2, 1));
            let reading = || button(&root, 0).state() == 1 && [SOFT, INK, OPACITY, WIDTH, SIZE].iter().all(|g| !shown(*g));
            assert!(shown(SOFT) && button(&root, 0).state() == 1, "colors stay for the text just highlighted");
            let _: () = msg_send![&*pdf, clearSelection];
            assert!(reading(), "a new text selection ends the highlight");
            assert!(lines.iter().all(|v| v["color"] == "#7DDB7A" && v["group"] == lines[0]["group"]));
            select_text();
            choose(&root, 6);
            assert_eq!(commands.borrow().len(), 1, "the same highlight was stacked");
            choose(&root, SOFT + 3);
            assert!(all().len() == 2 && all().iter().all(|v| v["color"] == "#FF9BC2"));
            // Dragging over text highlights it; the next color leaves it alone.
            choose(&root, 7);
            choose(&root, 7);
            assert!(all().is_empty());
            choose(&root, SOFT);
            assert!(all().len() == 2, "text still selected takes the color");
            choose(&root, 7);
            let _: () = msg_send![&*pdf, clearSelection];
            choose(&root, 6);
            let count = commands.borrow().len();
            mouse(&overlay, &window, NSEventType::LeftMouseDown, at(62., 705.));
            mouse(&overlay, &window, NSEventType::LeftMouseUp, at(62., 705.));
            assert_eq!(commands.borrow().len(), count, "a click is not a highlight");
            choose(&root, SOFT + 3);
            drag(58., 707., 310., 675.);
            let lines = all();
            assert_eq!((lines.len(), commands.borrow().len()), (2, count + 1));
            assert!(reading(), "a finished highlight must return to reading");
            choose(&root, 6);
            choose(&root, SOFT + 4);
            assert_eq!(all(), lines, "the next color repainted the last highlight");
            drag(100., 300., 200., 250.);
            assert_eq!(commands.borrow().len(), count + 1, "empty space was highlighted");
            assert_eq!(button(&root, 6).state(), 1, "nothing was highlighted yet");
            choose(&root, 1);
            let p = bounds_center(&lines[0]);
            mouse(&overlay, &window, NSEventType::LeftMouseDown, at(p.0, p.1));
            mouse(&overlay, &window, NSEventType::LeftMouseUp, at(p.0, p.1));
            assert!(shown(SOFT) && !shown(INK));
            assert_eq!(button(&root, SOFT + 3).state(), 1);
            choose(&root, SOFT + 2);
            assert!(all().iter().all(|v| v["color"] == "#7FBFFF"));
            choose(&root, 9);
            assert!(all().is_empty(), "deleting one line must delete its group");
            choose(&root, 7);
            choose(&root, 7);
            assert!(all().len() == 2 && all().iter().all(|v| v["color"] == "#FF9BC2"));

            // New markups use the tool's last values.
            choose(&root, 5);
            choose(&root, INK + 1);
            choose(&root, WIDTH + 3);
            drag(100., 500., 250., 560.);
            assert_eq!(button(&root, 5).state(), 1, "one stroke must not put the pen down");
            let wait = |s: f64| NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(s));
            wait(1.2);
            mouse(&overlay, &window, NSEventType::LeftMouseDown, at(120., 600.));
            wait(1.2);
            assert_eq!(button(&root, 5).state(), 1, "the pen was put down during a stroke");
            mouse(&overlay, &window, NSEventType::LeftMouseDragged, at(160., 620.));
            mouse(&overlay, &window, NSEventType::LeftMouseUp, at(160., 620.));
            choose(&root, 7);
            wait(2.3);
            assert!(reading(), "a resting pen must return to reading");
            let pen = of_kind(&all(), "ink").remove(0);
            assert_eq!((&pen["color"], &pen["width"]), (&json!("#D6455D"), &json!(5.0)));
            assert_eq!(pen["bounds"][0].as_f64().unwrap().round(), 97., "thick pen needs room");
            choose(&root, 3);
            assert_eq!(button(&root, WIDTH + 1).state(), 1, "each tool keeps its own width");
            choose(&root, WIDTH + 2);
            drag(300., 480., 400., 560.);
            assert!(reading(), "a finished box must return to reading");
            let none = std::ptr::null::<AnyObject>();
            let responder = window.firstResponder().unwrap();
            let _: () = msg_send![&*responder, undo: none];
            assert!(of_kind(&all(), "box").is_empty(), "the undo shortcut must reach the box just drawn");
            let _: () = msg_send![&*responder, redo: none];
            assert_eq!(of_kind(&all(), "box").len(), 1);
            choose(&root, 2);
            choose(&root, SOFT + 4);
            choose(&root, OPACITY + 2);
            drag(430., 480., 560., 560.);
            assert!(reading(), "a finished area must return to reading");
            let area = of_kind(&all(), "area").remove(0);
            assert_eq!((&area["color"], &area["opacity"]), (&json!("#FFAE57"), &json!(0.55)));

            // A memo changes while it is being written, and stays one undo step.
            choose(&root, 4);
            assert!(shown(SIZE) && shown(INK) && !shown(WIDTH));
            mouse(&overlay, &window, NSEventType::LeftMouseDown, at(100., 420.));
            mouse(&overlay, &window, NSEventType::LeftMouseUp, at(100., 420.));
            let responder = window.firstResponder().unwrap();
            let text = &*(&*responder as *const NSResponder as *const NSTextView);
            let _: () = msg_send![text, insertText: &*NSString::from_str("중요한 메모"), replacementRange: NSRange::new(0, 0)];
            let small = text.frame().size;
            choose(&root, SIZE + 3);
            choose(&root, INK + 2);
            assert!(text.frame().size.height > small.height && text.frame().size.width > small.width);
            mouse(&overlay, &window, NSEventType::LeftMouseDown, at(400., 200.));
            mouse(&overlay, &window, NSEventType::LeftMouseUp, at(400., 200.));
            assert!(reading() && of_kind(&all(), "note").len() == 1, "finishing a memo started another");
            let note = of_kind(&all(), "note").remove(0);
            assert_eq!((&note["color"], &note["font_size"]), (&json!("#1F8A5B"), &json!(24.0)));
            assert_eq!(note["text"], "중요한 메모");

            // A mixed selection changes together and returns with one undo.
            let before = all();
            choose(&root, MARQUEE);
            drag(60., 380., 600., 600.);
            for group in [SOFT, INK, OPACITY, WIDTH] {
                assert!(shown(group), "mixed selection hides {group}");
            }
            assert!((0..5).all(|i| button(&root, INK + i).state() == 0), "mixed colors look shared");
            let count = commands.borrow().len();
            choose(&root, INK + 4);
            assert_eq!(commands.borrow().len(), count + 1);
            let changed = all();
            assert!(changed.iter().filter(|v| matches!(v["type"].as_str(), Some("box" | "ink" | "note"))).all(|v| v["color"] == "#1E1E2A"));
            assert_eq!(of_kind(&changed, "area"), of_kind(&before, "area"));
            choose(&root, 7);
            let sorted = |mut v: Vec<Value>| { v.sort_by_key(|v| v["id"].to_string()); v };
            assert_eq!(sorted(all()), sorted(before));

            // Native appearance survives saving, not only the editing model.
            let kept = style::saved();
            assert_eq!(kept["ink"], json!({"color": "#D6455D", "width": 5.0}));
            let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
            let ok: bool = msg_send![&*document, writeToURL: &*url];
            assert!(ok);
            let reopened = open(&path);
            validate_roundtrip(&reopened, &commands.borrow()).unwrap();
            let page: Retained<AnyObject> = msg_send![&*reopened, pageAtIndex: 0usize];
            let native: Retained<NSArray<AnyObject>> = msg_send![&*page, annotations];
            let mut widths = Vec::new();
            for a in native.iter() {
                let kind: Retained<NSString> = msg_send![&*a, type];
                if kind.to_string() == "Ink" {
                    let border: Retained<AnyObject> = msg_send![&*a, border];
                    let width: f64 = msg_send![&*border, lineWidth];
                    let color: Retained<NSColor> = msg_send![&*a, color];
                    let color = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace()).unwrap();
                    assert!((color.redComponent() - 214. / 255.).abs() < 0.02);
                    widths.push(width);
                }
            }
            assert_eq!(widths, [5.0]);
            if let Some(output) = std::env::args().nth(1) {
                std::fs::copy(&path, output).unwrap();
            }
            println!("PASS PDF style: per-tool controls, highlighter tool (drag/click/kept color), back to reading after each markup and a pen pause, grouped two-line highlight (recolor/no stacking/undo/delete), per-tool memory, thick pen bounds, area opacity, live memo color+size, mixed selection in one undo, save/reopen with native color and width");
        });
    }
}
fn bounds_center(v: &Value) -> (f64, f64) {
    let n = |i: usize| v["bounds"][i].as_f64().unwrap();
    (n(0) + n(2) / 2., n(1) + n(3) / 2.)
}
