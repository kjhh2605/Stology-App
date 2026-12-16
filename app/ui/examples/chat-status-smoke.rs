//! Shows what an unfinished chat answer says before, during and after a web
//! search, in the real message view. It proves the wording and layout of the
//! bubbles; no provider runs, and WebKit rendering of answers is replaced.
#![allow(dead_code, deprecated)]
use objc2::{AnyThread, define_class, msg_send, rc::Retained, runtime::AnyObject, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use serde_json::{json, Value};
use std::cell::Cell;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/font.rs"]
mod font;
#[path = "../src/scrollbar.rs"]
mod scrollbar;
mod chat_rich_text {
    use super::*;
    pub struct RichText {
        pub view: Retained<NSView>,
        pub ready: bool,
        pub height: f64,
    }
    impl RichText {
        pub unsafe fn new() -> Self {
            Self { view: view(NSRect::ZERO), ready: false, height: 0. }
        }
        pub unsafe fn update_with(&mut self, _: &str, _: bool, _: Option<(&mut DiagramRenderer, Option<&NSView>)>, _: f64) -> bool {
            false
        }
        pub unsafe fn poll_diagrams(&mut self, _: &mut DiagramRenderer, _: Option<&NSView>) -> bool {
            false
        }
        pub fn intrinsic_width(&self) -> f64 {
            0.
        }
        pub unsafe fn relayout_for_width(&mut self, _: f64) -> bool {
            false
        }
        pub fn apply_theme(&mut self, _: Option<(&mut DiagramRenderer, Option<&NSView>)>) {}
    }
    pub struct DiagramRenderer;
    impl DiagramRenderer {
        pub fn new() -> Self {
            Self
        }
        pub fn has_web_view(&self) -> bool {
            false
        }
        pub fn mermaid_loaded(&self) -> bool {
            false
        }
        pub fn take_ready(&self) -> bool {
            false
        }
        pub fn apply_theme(&self) {}
    }
}
#[path = "../src/chat_messages.rs"]
mod chat_messages;

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().unwrap()
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}
unsafe fn view(frame: NSRect) -> Retained<NSView> {
    NSView::initWithFrame(NSView::alloc(mtm()), frame)
}
unsafe fn text_label(text: &str, frame: NSRect, size: f64, _: bool) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm());
    label.setFrame(frame);
    label.setFont(Some(&font::regular(size)));
    label
}
fn strv(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}
// Every label a person can see apart from button titles, checked to fit its frame.
unsafe fn visible(root: &NSView, out: &mut Vec<String>) {
    for child in root.subviews().iter() {
        if child.isHidden() || child.downcast_ref::<NSButton>().is_some() {
            continue;
        }
        if let Some(label) = child.downcast_ref::<NSTextField>() {
            let text = label.stringValue().to_string();
            let needed = label.intrinsicContentSize().width;
            assert!(label.frame().size.width + 0.5 >= needed, "{text}: {} < {needed}", label.frame().size.width);
            out.push(text);
        }
        visible(&child, out);
    }
}

fn main() {
    unsafe {
        let app = NSApplication::sharedApplication(mtm());
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm()), rect(0., 0., 320., 300.), NSWindowStyleMask::Titled, NSBackingStoreType::Buffered, false);
        window.setReleasedWhenClosed(false);
        window.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
        window.setBackgroundColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(0.91, 0.91, 0.96, 1.)));
        let mut messages = chat_messages::Messages::new(&NSMenu::new(mtm()));
        window.setContentView(Some(&messages.scroll));
        messages.frame(rect(0., 0., 320., 300.));
        let target = NSObject::new();
        let question = "올해 노벨 물리학상은 누가 받았어?";
        let partial = "최신 정보를 찾아볼게요.";
        for (name, answer, searching, expected) in [
            ("1-waiting", "", Value::Null, None),
            ("2-searching", "", json!(true), Some("웹에서 찾는 중…")),
            ("3-writing", "", json!(false), Some("답변 작성 중…")),
            ("4-searching-after-text", partial, json!(true), Some("웹에서 찾는 중 · 답변 작성 중")),
            ("5-writing-after-text", partial, json!(false), Some("답변 작성 중")),
        ] {
            let turn = json!({"id":"t","user":question,"answer":answer,"state":"running","searching":searching});
            messages.update(&json!({"turns":[turn]}), None, "claude", &target);
            let mut shown = Vec::new();
            visible(&messages.scroll, &mut shown);
            let shown: Vec<_> = shown.iter().filter(|s| !s.is_empty()).map(String::as_str).collect();
            assert_eq!(shown, Vec::from_iter(expected), "{name}");
            if let Ok(dir) = std::env::var("CHAT_SHOTS") {
                let root = window.contentView().unwrap().superview().unwrap();
                root.displayIfNeeded();
                let rep = root.bitmapImageRepForCachingDisplayInRect(root.bounds()).unwrap();
                root.cacheDisplayInRect_toBitmapImageRep(root.bounds(), &rep);
                let png = rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()).unwrap();
                std::fs::write(std::path::Path::new(&dir).join(format!("{name}.png")), png.to_vec()).unwrap();
            }
        }
        let turn = json!({"id":"t","user":question,"answer":partial,"state":"completed","searching":false});
        messages.update(&json!({"turns":[turn]}), None, "claude", &target);
        let mut shown = Vec::new();
        visible(&messages.scroll, &mut shown);
        assert!(shown.iter().all(String::is_empty), "{shown:?}");
        println!("chat-status-smoke passed");
    }
}
