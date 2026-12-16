//! Whole-conversation consent and background work, fenced to the visible conversation.
mod card;
use crate::{font, mtm, rect, rpc, scrollbar, strv, theme};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSButtonType, NSColor, NSMenu, NSMenuItem, NSPopUpButton,
    NSTextView, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSRect, NSSize, NSString};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    sync::mpsc,
    time::{Duration, Instant},
};

thread_local! { static ACTIONS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; }
const PREPARE: isize = 1;
const SHOW: isize = 2;
const CANCEL: isize = 3;
const CLOSE: isize = 4;
const SEND: isize = 5;
const RETRY: isize = 6;
const SETTINGS: isize = 7;
const GUIDANCE: isize = 8;
const DETAILS: isize = 9;
const OPTIONS_CHANGED: isize = 10;
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct LearningNoteTarget;
    unsafe impl NSObjectProtocol for LearningNoteTarget {}
    impl LearningNoteTarget {
        #[unsafe(method(learningNoteAction:))]
        fn action(&self, sender: &AnyObject) {
            let tag = unsafe { msg_send![sender, tag] };
            ACTIONS.with(|q| q.borrow_mut().push(tag));
            crate::STATE.with(|state| {
                if let Ok(mut state) = state.try_borrow_mut() {
                    if let Some(state) = state.as_mut() { unsafe { state.chat.tick_learning(); } }
                }
            });
        }
    }
);

#[derive(Clone, Debug, PartialEq, Eq)]
struct Context {
    workspace: String,
    conversation: String,
}
impl Context {
    fn from_ids(workspace: Option<&str>, conversation: Option<&str>) -> Option<Self> {
        Some(Self {
            workspace: workspace.filter(|s| !s.is_empty())?.into(),
            conversation: conversation.filter(|s| !s.is_empty())?.into(),
        })
    }
    fn request(&self, op: &str) -> Value {
        json!({"op":op,"workspace_id":self.workspace,"conversation_id":self.conversation})
    }
}
struct Reply {
    sequence: u64,
    context: Context,
    op: &'static str,
    result: Result<Value, String>,
}
fn accepts(context: Option<&Context>, sequence: u64, reply: &Reply) -> bool {
    context == Some(&reply.context) && sequence == reply.sequence
}
fn active(batch: &Value) -> bool {
    matches!(batch["state"].as_str(), Some("queued" | "running"))
}
fn retryable(batch: &Value) -> bool {
    matches!(batch["state"].as_str(), Some("failed" | "limit"))
}
fn available_draft(batch: &Value) -> bool {
    batch["state"] == "done"
        && batch["suggestion_state"] == "draft"
        && batch["suggestion_id"].is_string()
}
fn newly_completed(previous: &Value, next: &Value) -> bool {
    active(previous) && previous["id"] == next["id"] && available_draft(next)
}

pub struct Controller {
    pub menu: Retained<NSMenu>,
    _target: Retained<LearningNoteTarget>,
    entry: Retained<NSMenuItem>,
    card: card::Card,
    visible: bool,
    dirty: bool,
    keep_options: bool,
    turns: usize,
    context: Option<Context>,
    sequence: u64,
    sender: mpsc::Sender<Reply>,
    receiver: mpsc::Receiver<Reply>,
    pending: Option<&'static str>,
    last_poll: Option<Instant>,
    polled_context: bool,
    preview: Option<Value>,
    batch: Value,
    error: String,
    can_prepare: bool,
    open: Option<String>,
}
unsafe fn button(target: &LearningNoteTarget, title: &str, tag: isize) -> Retained<NSButton> {
    let b = NSButton::buttonWithTitle_target_action(
        &NSString::from_str(title),
        Some(target),
        Some(sel!(learningNoteAction:)),
        mtm(),
    );
    b.setTag(tag);
    theme::button(&b, tag == SEND);
    b
}

impl Controller {
    pub unsafe fn new(anchor: &Retained<NSView>) -> Self {
        let target: Retained<LearningNoteTarget> =
            msg_send![LearningNoteTarget::alloc(mtm()), init];
        let menu = NSMenu::new(mtm());
        menu.setAutoenablesItems(false);
        let title = NSString::from_str("대화 전체 정리");
        let entry = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm()),
            &title,
            Some(sel!(learningNoteAction:)),
            &NSString::from_str(""),
        );
        entry.setTarget(Some(&*target));
        entry.setTag(SHOW);
        entry.setAccessibilityLabel(Some(&title));
        entry.setImage(theme::ai_menu_icon().as_deref());
        entry.setEnabled(false);
        menu.addItem(&entry);
        crate::menu_icons::inline(&menu);
        let card = card::Card::new(&target, anchor);
        let (sender, receiver) = mpsc::channel();
        Self {
            menu,
            _target: target,
            entry,
            card,
            visible: false,
            dirty: true,
            keep_options: false,
            turns: 0,
            context: None,
            sequence: 0,
            sender,
            receiver,
            pending: None,
            last_poll: None,
            polled_context: false,
            preview: None,
            batch: Value::Null,
            error: String::new(),
            can_prepare: false,
            open: None,
        }
    }
    pub unsafe fn set_frame(&mut self, frame: NSRect) {
        if self.card.area != frame {
            self.card.area = frame;
            if self.visible {
                self.render();
            }
        }
    }
    pub unsafe fn context(&mut self, workspace: Option<&str>, conversation: Option<&str>) {
        let next = Context::from_ids(workspace, conversation);
        if next == self.context {
            return;
        }
        self.sequence += 1;
        self.context = next;
        self.pending = None;
        self.last_poll = None;
        self.polled_context = false;
        self.preview = None;
        self.batch = Value::Null;
        self.error.clear();
        self.open = None;
        self.can_prepare = false;
        self.entry.setEnabled(false);
        self.visible = false;
        self.dirty = true;
        self.card.hide();
        self.keep_options = false;
        ACTIONS.with(|q| q.borrow_mut().clear());
    }
    fn launch(&mut self, op: &'static str, mut request: Value) {
        let Some(context) = self.context.clone() else {
            return;
        };
        request["op"] = json!(op);
        request["workspace_id"] = json!(context.workspace);
        request["conversation_id"] = json!(context.conversation);
        self.sequence += 1;
        let sequence = self.sequence;
        self.pending = Some(op);
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = rpc(request);
            let _ = sender.send(Reply {
                sequence,
                context,
                op,
                result,
            });
        });
    }
    unsafe fn prepare(&mut self) {
        if !self.can_prepare
            || active(&self.batch)
            || self
                .pending
                .is_some_and(|p| p != "distill.conversation.status")
        {
            return;
        }
        self.error.clear();
        self.preview = None;
        self.visible = true;
        self.launch("distill.conversation.preview", json!({}));
    }
    unsafe fn show_preview(&mut self, preview: Value) {
        if !self.keep_options {
            self.card.load_options(&preview);
        }
        self.keep_options = true;
        self.preview = Some(preview);
    }
    pub fn take_open(&mut self) -> Option<String> {
        self.open.take()
    }
    pub unsafe fn tick(&mut self, can_prepare: bool, turns: usize) {
        self.turns = turns;
        let ready = can_prepare && self.context.is_some();
        self.dirty |= self.can_prepare != ready;
        self.can_prepare = ready;
        if self
            .preview
            .as_ref()
            .is_some_and(|p| p["turn_count"].as_u64() != Some(turns as u64))
        {
            self.preview = None;
            self.error = "대화가 바뀌었어요. 보낼 범위를 다시 확인해 주세요.".into();
            self.dirty = true;
        }
        for event in ACTIONS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
            self.dirty = true;
            match event {
                PREPARE => self.prepare(),
                SHOW => {
                    if self.visible {
                        continue;
                    }
                    self.visible = true;
                    self.card.collapse();
                    self.keep_options = false;
                    if active(&self.batch) || retryable(&self.batch) {
                        self.preview = None;
                    } else {
                        self.prepare();
                    }
                }
                SETTINGS => self.card.expanded = !self.card.expanded,
                GUIDANCE => self.card.editing_guidance = !self.card.editing_guidance,
                DETAILS => self.card.showing_details = !self.card.showing_details,
                OPTIONS_CHANGED => {}
                CLOSE => {
                    self.visible = false;
                    self.preview = None;
                    if self.pending == Some("distill.conversation.preview") {
                        self.sequence += 1;
                        self.pending = None;
                        self.preview = None;
                    }
                }
                SEND if self.can_prepare && self.pending.is_none() && self.visible => {
                    if let Some(mut request) = self.preview.clone() {
                        request["format"] = json!(match self.card.format.indexOfSelectedItem() {
                            1 => "deep",
                            2 => "practice",
                            _ => "auto",
                        });
                        request["supplement"] = json!(self.card.supplement.state() == 1);
                        request["guidance"] = json!(self.card.guidance.string().to_string());
                        self.error.clear();
                        self.launch("distill.conversation.start", request);
                    }
                }
                CANCEL
                    if active(&self.batch)
                        && self
                            .pending
                            .is_none_or(|p| p == "distill.conversation.status") =>
                {
                    self.launch(
                        "distill.conversation.cancel",
                        json!({"batch_id":self.batch["id"]}),
                    );
                }
                RETRY
                    if retryable(&self.batch)
                        && self.can_prepare
                        && self
                            .pending
                            .is_none_or(|p| p == "distill.conversation.status") =>
                {
                    self.error.clear();
                    self.launch(
                        "distill.conversation.retry",
                        json!({"batch_id":self.batch["id"]}),
                    );
                }
                _ => {}
            }
        }
        while let Ok(reply) = self.receiver.try_recv() {
            if !accepts(self.context.as_ref(), self.sequence, &reply) {
                continue;
            }
            self.dirty |= reply.op != "distill.conversation.status"
                || match &reply.result {
                    Ok(v) => !self.error.is_empty() || self.batch != v["batch"],
                    Err(e) => e != &self.error,
                };
            self.pending = None;
            self.last_poll = Some(Instant::now());
            match reply.result {
                Err(error) => {
                    self.error = error;
                    if reply.op == "distill.conversation.start" {
                        self.preview = None;
                        self.error
                            .push_str(" · 다시 준비하여 전송 범위를 확인하세요.");
                    }
                }
                Ok(value) => {
                    self.error.clear();
                    match reply.op {
                        "distill.conversation.preview" => self.show_preview(value),
                        "distill.conversation.status" => {
                            if newly_completed(&self.batch, &value["batch"]) {
                                self.open =
                                    value["batch"]["suggestion_id"].as_str().map(str::to_owned);
                                self.visible = false;
                            }
                            self.batch = value["batch"].clone();
                        }
                        "distill.conversation.start" | "distill.conversation.retry" => {
                            self.preview = None;
                            self.batch = json!({"id":value["batch_id"],"state":"queued","progress":"학습 노트를 준비하고 있어요"});
                            self.last_poll = None;
                        }
                        "distill.conversation.cancel" => {
                            self.batch["state"] = json!("cancelled");
                            self.last_poll = None;
                        }
                        _ => {}
                    }
                }
            }
        }
        let needs_initial = !self.polled_context;
        if self.context.is_some()
            && self.pending.is_none()
            && (needs_initial || (active(&self.batch) && (!self.visible || self.preview.is_none())))
            && self
                .last_poll
                .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.polled_context = true;
            let request = self
                .context
                .as_ref()
                .unwrap()
                .request("distill.conversation.status");
            self.launch("distill.conversation.status", request);
        }
        if self.dirty {
            self.dirty = false;
            self.render();
        }
    }
    unsafe fn render(&mut self) {
        let blocking = self
            .pending
            .is_some_and(|p| p != "distill.conversation.status");
        let enabled = self.context.is_some()
            && (self.can_prepare || active(&self.batch) || retryable(&self.batch) || blocking);
        if self.entry.isEnabled() != enabled {
            self.entry.setEnabled(enabled);
        }
        if self.visible {
            let status = if !self.error.is_empty() {
                self.error.clone()
            } else if self.pending == Some("distill.conversation.preview") {
                String::new()
            } else if self.pending == Some("distill.conversation.start") {
                "초안을 생성하고 있어요…".into()
            } else if self.preview.is_some() {
                if self.can_prepare {
                    String::new()
                } else {
                    "답변이 끝나면 전송할 수 있어요.".into()
                }
            } else {
                match self.batch["state"].as_str() {
                    Some("queued" | "running") => strv(&self.batch, "progress"),
                    Some("failed" | "limit") => format!(
                        "생성 실패 · {}. 재시도하면 이전에 확인한 범위와 모델을 사용합니다.",
                        strv(&self.batch, "error")
                    ),
                    Some("cancelled") => "생성을 취소했어요.".into(),
                    _ => String::new(),
                }
            };
            self.card.present(
                self.preview.as_ref(),
                &self.batch,
                &status,
                self.turns,
                self.can_prepare,
                self.pending,
            );
        } else {
            self.card.hide();
        }
    }
}

pub fn markdown_filename(title: &str) -> String {
    let name: String = title
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| {
            if matches!(c, '/' | ':' | '\\') {
                '-'
            } else {
                c
            }
        })
        .take(80)
        .collect();
    let name = name.trim().trim_matches('.');
    format!(
        "{}.md",
        if name.is_empty() {
            "학습 노트"
        } else {
            name
        }
    )
}

pub fn markdown_document(title: &str, body: &str) -> String {
    let title = title.lines().collect::<Vec<_>>().join(" ");
    format!("# {}\n\n{}\n", title.trim(), body.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replies_cannot_cross_subject_history_or_preparation() {
        let a = Context::from_ids(Some("subject-a"), Some("chat-a")).unwrap();
        let reply = Reply {
            sequence: 3,
            context: a.clone(),
            op: "distill.conversation.preview",
            result: Ok(json!({})),
        };
        assert!(accepts(Some(&a), 3, &reply));
        assert!(!accepts(
            Context::from_ids(Some("subject-b"), Some("chat-a")).as_ref(),
            3,
            &reply
        ));
        assert!(!accepts(
            Context::from_ids(Some("subject-a"), Some("chat-b")).as_ref(),
            3,
            &reply
        ));
        assert!(!accepts(Some(&a), 4, &reply));
        assert!(!accepts(None, 3, &reply));
        assert!(Context::from_ids(Some("a"), Some("")).is_none());
    }
    #[test]
    fn completion_opens_once_but_recovered_drafts_stay_in_list() {
        let running = json!({"id":"one","state":"running"});
        let done =
            json!({"id":"one","state":"done","suggestion_id":"draft","suggestion_state":"draft"});
        assert!(newly_completed(&running, &done));
        assert!(!newly_completed(&done, &done));
        assert!(!newly_completed(&Value::Null, &done));
        assert!(!newly_completed(
            &json!({"id":"other","state":"running"}),
            &done
        ));
        assert!(!newly_completed(
            &json!({"id":"one","state":"cancelled"}),
            &done
        ));
        assert!(available_draft(&done));
        let mut registered = done.clone();
        registered["suggestion_state"] = json!("registered");
        assert!(!available_draft(&registered));
        assert!(!newly_completed(&running, &registered));
        let mut deleted = done.clone();
        deleted["suggestion_state"] = Value::Null;
        assert!(!available_draft(&deleted));
        assert!(!newly_completed(&running, &deleted));
        assert!(retryable(&json!({"state":"limit"})));
        assert!(retryable(&json!({"state":"failed"})));
        assert!(!retryable(&json!({"state":"cancelled"})));
    }
    #[test]
    fn exported_markdown_preserves_edited_text_and_uses_safe_filename() {
        assert_eq!(
            markdown_filename("../수학:비율\\예시\n"),
            "-수학-비율-예시.md"
        );
        assert_eq!(markdown_filename("..."), "학습 노트.md");
        assert_eq!(
            markdown_document("수정한 제목", "직접 고친 **본문**\n\n- 복습"),
            "# 수정한 제목\n\n직접 고친 **본문**\n\n- 복습\n"
        );
        assert_eq!(markdown_document("제목\n줄", ""), "# 제목 줄\n\n\n");
    }
}
