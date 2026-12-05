//! A finished interview's result, made in the background.
//!
//! When the learner presses `결과 만들기` the interview screen closes and this card
//! sits in the window's lower-right corner while the engine compares the
//! answers with the materials. The learner can keep working; the card offers the
//! draft once it exists, or a retry when making it failed.
use crate::{chat_messages::flipped, mtm, rect, rounded, theme};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSColor, NSControlSize, NSProgressIndicator, NSProgressIndicatorStyle, NSTextField, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use serde_json::{json, Value};
use std::{cell::RefCell, sync::mpsc};

thread_local! { static ACTIONS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; }
/// Tags are `card serial * 8 + action`, so several cards can share one queue.
const PRIMARY: isize = 1;
const CLOSE: isize = 2;
pub const WIDTH: f64 = 300.;
const MARGIN: f64 = 20.;
const GAP: f64 = 10.;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct FinishTarget;
    unsafe impl NSObjectProtocol for FinishTarget {}
    impl FinishTarget {
        #[unsafe(method(finishAction:))]
        fn action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            ACTIONS.with(|q| q.borrow_mut().push(tag));
        }
    }
);

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Working,
    /// The draft suggestion made from the interview.
    Done(String),
    Failed(String),
}
/// What the main window should do after a click.
pub enum Event {
    /// Open the draft `suggestion` of `workspace`.
    Open { suggestion: String, workspace: String },
}

/// Title and detail for each state.
pub fn copy(state: &State) -> (&'static str, String) {
    match state {
        State::Working => ("면접 결과를 정리하는 중", "답변을 자료와 비교하고 있어요. 다른 작업을 계속해도 돼요.".to_owned()),
        State::Done(_) => ("면접 결과를 만들었어요", "‘작성 중 → AI’에도 들어 있어요.".to_owned()),
        State::Failed(e) => ("면접 결과를 만들지 못했어요", e.chars().take(160).collect()),
    }
}

pub struct FinishCard {
    serial: isize,
    pub interview: String,
    pub workspace: String,
    pub state: State,
    view: Retained<NSView>,
    _target: Retained<FinishTarget>,
    spinner: Retained<NSProgressIndicator>,
    title: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    primary: Retained<NSButton>,
    close: Retained<NSButton>,
    receiver: Option<mpsc::Receiver<Result<Value, String>>>,
    shown: Option<State>,
}

unsafe fn label(size: f64, bold: bool) -> Retained<NSTextField> {
    let l = crate::text_label("", rect(0., 0., 100., size + 8.), size, bold);
    l.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByWordWrapping);
    l
}

impl FinishCard {
    /// Put a card in `host` and start making the result of `interview`.
    pub unsafe fn start(host: &NSView, serial: isize, interview: String, workspace: String) -> Self {
        let target: Retained<FinishTarget> = msg_send![FinishTarget::alloc(mtm()), init];
        let view = flipped();
        rounded(&view, &NSColor::whiteColor(), 14.);
        if let Some(layer) = view.layer() {
            let border = NSColor::colorWithSRGBRed_green_blue_alpha(0.83, 0.82, 0.92, 1.);
            let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
            let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
            let _: () = msg_send![&layer, setShadowOpacity: 0.16f32];
            let _: () = msg_send![&layer, setShadowRadius: 12.0f64];
            let _: () = msg_send![&layer, setMasksToBounds: false];
        }
        view.setAccessibilityElement(true);
        view.setAccessibilityLabel(Some(&NSString::from_str("면접 결과 정리")));
        let spinner = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm()), rect(16., 17., 14., 14.));
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setControlSize(NSControlSize::Small);
        spinner.setDisplayedWhenStopped(false);
        let title = label(13., true);
        let detail = label(11.5, false);
        detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let button = |text: &str, action: isize, primary: bool| {
            let b = NSButton::buttonWithTitle_target_action(&NSString::from_str(text), Some(&target), Some(sel!(finishAction:)), mtm());
            b.setTag(serial * 8 + action);
            theme::button(&b, primary);
            b
        };
        let primary = button("열기", PRIMARY, true);
        let close = button("닫기", CLOSE, false);
        for v in [&spinner as &NSView, &title, &detail, &primary, &close] {
            view.addSubview(v);
        }
        host.addSubview(&view);
        let mut card = Self {
            serial,
            interview,
            workspace,
            state: State::Working,
            view,
            _target: target,
            spinner,
            title,
            detail,
            primary,
            close,
            receiver: None,
            shown: None,
        };
        card.run();
        card
    }

    unsafe fn run(&mut self) {
        self.state = State::Working;
        let (sender, receiver) = mpsc::channel();
        let request = json!({"op":"interview.finish","id":self.interview});
        std::thread::spawn(move || {
            let _ = sender.send(crate::rpc(request));
        });
        self.receiver = Some(receiver);
    }

    /// Take finished work and clicks. Returns the event to handle and whether the card is gone.
    pub unsafe fn tick(&mut self) -> (Option<Event>, bool) {
        if let Some(result) = self.receiver.as_ref().and_then(|r| r.try_recv().ok()) {
            self.receiver = None;
            self.state = match result {
                Ok(v) => match v["suggestion_id"].as_str() {
                    Some(id) => State::Done(id.to_owned()),
                    None => State::Failed("결과 노트를 받지 못했어요.".into()),
                },
                Err(e) => State::Failed(e),
            };
        }
        let serial = self.serial;
        let clicks: Vec<isize> = ACTIONS.with(|q| {
            let mut q = q.borrow_mut();
            let (mine, rest) = std::mem::take(&mut *q).into_iter().partition(|t| t / 8 == serial);
            *q = rest;
            mine
        });
        for tag in clicks {
            match (tag % 8, self.state.clone()) {
                (PRIMARY, State::Done(suggestion)) => {
                    self.remove();
                    return (Some(Event::Open { suggestion, workspace: self.workspace.clone() }), true);
                }
                (PRIMARY, State::Failed(_)) => self.run(),
                (CLOSE, State::Failed(_)) => {
                    // Leaving a failed result drops the copied material text.
                    let id = self.interview.clone();
                    std::thread::spawn(move || {
                        let _ = crate::rpc(json!({"op":"interview.cancel","id":id}));
                    });
                    self.remove();
                    return (None, true);
                }
                (CLOSE, State::Done(_)) => {
                    self.remove();
                    return (None, true);
                }
                _ => {}
            }
        }
        self.render();
        (None, false)
    }

    unsafe fn render(&mut self) {
        if self.shown.as_ref() == Some(&self.state) {
            return;
        }
        self.shown = Some(self.state.clone());
        let working = self.state == State::Working;
        let (title, detail) = copy(&self.state);
        self.title.setStringValue(&NSString::from_str(title));
        self.detail.setStringValue(&NSString::from_str(&detail));
        self.view.setAccessibilityLabel(Some(&NSString::from_str(&format!("{title}. {detail}"))));
        if working {
            self.spinner.startAnimation(None);
        } else {
            self.spinner.stopAnimation(None);
        }
        self.primary.setTitle(&NSString::from_str(if matches!(self.state, State::Failed(_)) { "다시 시도" } else { "열기" }));
        theme::button(&self.primary, true);
        self.primary.setHidden(working);
        self.close.setHidden(working);
        let x = if working { 38. } else { 16. };
        let width = WIDTH - x - 16.;
        self.title.setFrame(rect(x, 14., width, 18.));
        let detail_h = self.detail.cell().map(|c| c.cellSizeForBounds(rect(0., 0., width, 1000.)).height.ceil()).unwrap_or(16.);
        self.detail.setFrame(rect(x, 34., width, detail_h));
        let mut height = 34. + detail_h + 14.;
        if !working {
            let y = height - 4.;
            self.primary.setFrame(rect(WIDTH - 16. - 84., y, 84., 28.));
            self.close.setFrame(rect(WIDTH - 16. - 84. - 6. - 64., y, 64., 28.));
            height = y + 28. + 12.;
        }
        let mut frame = self.view.frame();
        frame.size = objc2_foundation::NSSize::new(WIDTH, height);
        self.view.setFrame(frame);
    }

    pub fn height(&self) -> f64 {
        self.view.frame().size.height
    }

    /// Keep the card in `host`'s lower-right corner, `below` points above the bottom edge, on top.
    pub unsafe fn place(&self, host: &NSView, below: f64) {
        let bounds = host.bounds();
        let h = self.height();
        let x = bounds.size.width - MARGIN - WIDTH;
        let y = if host.isFlipped() { bounds.size.height - MARGIN - below - h } else { MARGIN + below };
        let frame = rect(x.max(0.), y, WIDTH, h);
        if self.view.frame() != frame {
            self.view.setFrame(frame);
        }
        // Views added later (a map, a preview) must not cover the card.
        let on_top = host.subviews().lastObject().is_some_and(|v| std::ptr::eq(&*v, &*self.view));
        if !on_top {
            self.view.removeFromSuperview();
            host.addSubview(&self.view);
        }
    }
    /// Space the next card above this one needs.
    pub fn stack(&self) -> f64 {
        self.height() + GAP
    }

    pub unsafe fn remove(&mut self) {
        self.view.removeFromSuperview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_state_says_what_happens_next() {
        assert!(copy(&State::Working).1.contains("다른 작업을 계속해도"));
        assert_eq!(copy(&State::Done("x".into())).0, "면접 결과를 만들었어요");
        let long = "오류".repeat(200);
        assert_eq!(copy(&State::Failed(long)).1.chars().count(), 160);
    }
}
