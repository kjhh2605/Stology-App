//! Oral interview over materials picked in the tree, shown where the note is.
//!
//! The learner answers aloud with ⌘E dictation: the second ⌘E transcribes and
//! sends the answer at once, with the recording's timing for the speaking
//! review. A typed answer is sent with ⌘↩. The engine asks the provider for one question at a
//! time; material text never comes back to this screen.
use crate::{chat_messages::flipped, font, mtm, rect, rounded, theme};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBorderType, NSButton, NSColor, NSControlSize,
    NSAccessibility, NSEventModifierFlags, NSFontAttributeName, NSForegroundColorAttributeName, NSMenu,
    NSProgressIndicator, NSProgressIndicatorStyle, NSScrollView, NSStandardKeyBindingResponding, NSTextField, NSTextView, NSView,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSRange, NSSize, NSString};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        mpsc, Arc,
    },
    time::Instant,
};

thread_local! { static ACTIONS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; }
const SEND: isize = 1;
const SPEAK: isize = 2;
const FINISH: isize = 3;
const QUIT: isize = 4;
const RETRY: isize = 5;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct InterviewTarget;
    unsafe impl NSObjectProtocol for InterviewTarget {}
    impl InterviewTarget {
        #[unsafe(method(interviewAction:))]
        fn action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            ACTIONS.with(|q| q.borrow_mut().push(tag));
        }
    }
);

/// What the screen is waiting for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// Reading the materials on this Mac and checking the provider.
    Starting,
    /// The provider is choosing the next question.
    Asking,
    /// The learner is answering the current question.
    Answering,
    Sending,
    /// No more questions; the learner can make the result.
    Complete,
    Failed,
}
/// What the main window should do after a tick.
pub enum Outcome {
    Closed,
    /// The screen closed and the result for this interview is made in the background.
    Finishing(String),
}

struct Reply {
    generation: u64,
    op: &'static str,
    result: Result<Value, String>,
}

/// Status line copy for each phase.
pub fn phase_text(phase: Phase) -> &'static str {
    match phase {
        Phase::Starting => "자료를 읽고 면접을 준비하는 중…",
        Phase::Asking => "다음 질문을 고르는 중…",
        Phase::Answering => "⌘E를 눌러 말하고, 다시 ⌘E를 누르면 글로 옮겨 바로 보내요. 직접 쓴 답은 ⌘↩로 보내세요.",
        Phase::Sending => "답변을 보내는 중…",
        Phase::Complete => "질문을 모두 마쳤어요. 결과를 만들어 보세요.",
        Phase::Failed => "",
    }
}
/// What the result will hold, shown once the questions are over.
pub fn complete_text() -> &'static str {
    "‘결과 만들기’를 누르면 답한 내용을 자료와 비교해 정리하고, 말로 답한 질문은 말하기 습관도 함께 점검해 드려요."
}
/// `질문 3 · 꼬리 질문` without the concept the question targets.
pub fn card_head(number: usize, question: &Value) -> String {
    let kind = if question["kind"] == "follow_up" { " · 꼬리 질문" } else { "" };
    format!("질문 {number}{kind}")
}
/// `3:07` style clock.
pub fn clock(seconds: i64) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}
/// The earlier questions and answers, oldest first, with the open question left out.
pub fn history(transcript: &[Value]) -> Vec<(String, String)> {
    transcript
        .iter()
        .filter_map(|t| {
            let answer = t["answer"].as_str()?;
            let head = t["question"].as_str().unwrap_or("").to_owned();
            Some((head, answer.to_owned()))
        })
        .collect()
}

pub struct Interview {
    overlay: Retained<NSView>,
    _target: Retained<InterviewTarget>,
    title: Retained<NSTextField>,
    meta: Retained<NSTextField>,
    chips: Retained<NSView>,
    warnings: Retained<NSTextField>,
    history: Retained<NSTextView>,
    history_scroll: Retained<NSScrollView>,
    card: Retained<NSView>,
    card_label: Retained<NSTextField>,
    question: Retained<NSTextField>,
    composer: Retained<NSView>,
    answer: Retained<NSTextView>,
    answer_scroll: Retained<NSScrollView>,
    spinner: Retained<NSProgressIndicator>,
    status: Retained<NSTextField>,
    speak: Retained<NSButton>,
    send: Retained<NSButton>,
    finish: Retained<NSButton>,
    quit: Retained<NSButton>,
    retry: Retained<NSButton>,
    phase: Phase,
    /// The step to repeat after a failure.
    failed_op: Option<&'static str>,
    error: String,
    /// A one-off hint shown instead of the phase text until the phase changes.
    notice: String,
    session: Value,
    session_at: Instant,
    rendered_history: usize,
    generation: u64,
    sender: mpsc::Sender<Reply>,
    receiver: mpsc::Receiver<Reply>,
    /// Engine process of the call in flight, so leaving can stop the provider.
    running: Option<(Arc<AtomicI32>, Arc<AtomicBool>)>,
    request: Value,
    outcome: Option<Outcome>,
    finish_primary: Option<bool>,
    laid_out: NSSize,
}

unsafe fn label(text: &str, size: f64, bold: bool) -> Retained<NSTextField> {
    let l = crate::text_label(text, rect(0., 0., 100., size + 8.), size, bold);
    l.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByWordWrapping);
    l
}
unsafe fn secondary(l: &NSTextField) {
    l.setTextColor(Some(&NSColor::secondaryLabelColor()));
}
unsafe fn wrap_height(l: &NSTextField, width: f64) -> f64 {
    l.cell().map(|c| c.cellSizeForBounds(rect(0., 0., width, 10000.)).height.ceil()).unwrap_or(20.)
}
unsafe fn button(target: &InterviewTarget, title: &str, tag: isize, primary: bool) -> Retained<NSButton> {
    let b = NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(sel!(interviewAction:)), mtm());
    b.setTag(tag);
    theme::button(&b, primary);
    b
}
unsafe fn scroll_text(editable: bool) -> (Retained<NSScrollView>, Retained<NSTextView>) {
    let scroll = crate::scrollbar::vertical(rect(0., 0., 300., 100.));
    scroll.setDrawsBackground(false);
    scroll.setBorderType(NSBorderType::NoBorder);
    let text = NSTextView::initWithFrame(NSTextView::alloc(mtm()), rect(0., 0., 300., 100.));
    text.setRichText(false);
    text.setImportsGraphics(false);
    text.setEditable(editable);
    text.setSelectable(true);
    text.setAllowsUndo(editable);
    text.setDrawsBackground(false);
    text.setFont(Some(&font::regular(14.)));
    text.setVerticallyResizable(true);
    text.setHorizontallyResizable(false);
    text.setMinSize(NSSize::new(0., 0.));
    text.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
    text.setTextContainerInset(NSSize::new(8., 8.));
    if let Some(c) = text.textContainer() {
        c.setWidthTracksTextView(true);
    }
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    scroll.setDocumentView(Some(&text));
    (scroll, text)
}
/// The ⌘E dictation command in the app menu.
unsafe fn dictation_item(menu: &NSMenu) -> Option<Retained<objc2_app_kit::NSMenuItem>> {
    for item in menu.itemArray().iter() {
        if item.keyEquivalent().to_string() == "e" && item.keyEquivalentModifierMask() == NSEventModifierFlags::Command && item.action().is_some() {
            return Some(item.clone());
        }
        if let Some(sub) = item.submenu() {
            if let Some(found) = dictation_item(&sub) {
                return Some(found);
            }
        }
    }
    None
}

impl Interview {
    /// Cover the note area and start reading `materials` (`[{id,title}]`).
    pub unsafe fn open(center: &NSView, workspace: &str, materials: &[Value], provider: &str) -> Self {
        let target: Retained<InterviewTarget> = msg_send![InterviewTarget::alloc(mtm()), init];
        let overlay = flipped();
        overlay.setFrame(center.bounds());
        overlay.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
        rounded(&overlay, &NSColor::whiteColor(), 22.);
        if let Some(layer) = overlay.layer() {
            let _: () = msg_send![&layer, setMasksToBounds: true];
        }
        overlay.setAccessibilityLabel(Some(&NSString::from_str("구술 면접")));
        let title = label("구술 면접", 22., true);
        let meta = label("", 12., false);
        secondary(&meta);
        let chips = flipped();
        let warnings = label("", 11.5, false);
        warnings.setTextColor(Some(&NSColor::systemOrangeColor()));
        let (history_scroll, history) = scroll_text(false);
        history.setAccessibilityLabel(Some(&NSString::from_str("이전 질문과 답변")));
        let card = flipped();
        rounded(&card, &NSColor::colorWithSRGBRed_green_blue_alpha(0.93, 0.92, 0.99, 1.), 16.);
        let card_label = label("", 12., true);
        card_label.setTextColor(Some(&theme::indigo()));
        let question = label("", 18., true);
        question.setSelectable(true);
        card.addSubview(&card_label);
        card.addSubview(&question);
        let composer = flipped();
        rounded(&composer, &NSColor::whiteColor(), 14.);
        if let Some(layer) = composer.layer() {
            let border = NSColor::colorWithSRGBRed_green_blue_alpha(0.83, 0.82, 0.92, 1.);
            let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
            let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
        }
        let (answer_scroll, answer) = scroll_text(true);
        answer.setAccessibilityLabel(Some(&NSString::from_str("답변")));
        composer.addSubview(&answer_scroll);
        let spinner = NSProgressIndicator::initWithFrame(NSProgressIndicator::alloc(mtm()), rect(0., 0., 14., 14.));
        spinner.setStyle(NSProgressIndicatorStyle::Spinning);
        spinner.setControlSize(NSControlSize::Small);
        spinner.setDisplayedWhenStopped(false);
        let status = label("", 12., false);
        secondary(&status);
        let speak = button(&target, "말로 답하기  ⌘E", SPEAK, false);
        let send = button(&target, "답변 보내기  ⌘↩", SEND, true);
        send.setKeyEquivalent(&NSString::from_str("\r"));
        send.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        let finish = button(&target, "면접 끝내기", FINISH, false);
        let quit = button(&target, "그만두기", QUIT, false);
        let retry = button(&target, "다시 시도", RETRY, false);
        for v in [&title as &NSView, &meta, &chips, &warnings, &history_scroll, &card, &composer, &spinner, &status, &speak, &send, &finish, &quit, &retry] {
            overlay.addSubview(v);
        }
        center.addSubview(&overlay);
        let (sender, receiver) = mpsc::channel();
        let mut s = Self {
            overlay,
            _target: target,
            title,
            meta,
            chips,
            warnings,
            history,
            history_scroll,
            card,
            card_label,
            question,
            composer,
            answer,
            answer_scroll,
            spinner,
            status,
            speak,
            send,
            finish,
            quit,
            retry,
            phase: Phase::Starting,
            failed_op: None,
            error: String::new(),
            notice: String::new(),
            session: json!({"materials": materials}),
            session_at: Instant::now(),
            rendered_history: usize::MAX,
            generation: 0,
            sender,
            receiver,
            running: None,
            request: json!({"op":"interview.start","workspace_id":workspace,"provider":provider,
                "material_ids": materials.iter().map(|m| m["id"].clone()).collect::<Vec<_>>()}),
            outcome: None,
            finish_primary: None,
            laid_out: NSSize::new(0., 0.),
        };
        s.launch("interview.start", s.request.clone());
        s.render();
        s
    }

    fn id(&self) -> Value {
        self.session["id"].clone()
    }

    unsafe fn launch(&mut self, op: &'static str, request: Value) {
        self.stop_call();
        self.generation += 1;
        let generation = self.generation;
        let pid = Arc::new(AtomicI32::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        self.running = Some((pid.clone(), cancelled.clone()));
        self.phase = match op {
            "interview.start" => Phase::Starting,
            "interview.ask" => Phase::Asking,
            _ => Phase::Sending,
        };
        self.failed_op = None;
        self.error.clear();
        self.notice.clear();
        let sender = self.sender.clone();
        std::thread::spawn(move || {
            let result = crate::rpc_inner(request, Some((pid, cancelled)));
            let _ = sender.send(Reply { generation, op, result });
        });
    }
    /// Stop the engine process of a call in flight; its late reply is ignored.
    fn stop_call(&mut self) {
        if let Some((pid, cancelled)) = self.running.take() {
            cancelled.store(true, Ordering::SeqCst);
            let p = pid.load(Ordering::SeqCst);
            if p > 0 {
                unsafe {
                    libc::kill(-p, libc::SIGTERM);
                }
            }
        }
        self.generation += 1;
    }

    /// Handle buttons and finished calls. Returns what the window should do next.
    pub unsafe fn tick(&mut self) -> Option<Outcome> {
        for tag in ACTIONS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
            self.act(tag);
        }
        // A spoken answer goes out as soon as its transcript lands in the answer box.
        if let Some(spoken) = crate::speech::take_delivery(&self.answer) {
            if self.phase == Phase::Answering {
                self.send_answer(Some(spoken));
            }
        }
        while let Ok(reply) = self.receiver.try_recv() {
            if reply.generation != self.generation {
                continue;
            }
            self.running = None;
            self.receive(reply.op, reply.result);
        }
        if let Some(outcome) = self.outcome.take() {
            return Some(outcome);
        }
        self.render();
        None
    }

    unsafe fn act(&mut self, tag: isize) {
        match tag {
            SEND if self.phase == Phase::Answering => self.send_answer(None),
            SPEAK if self.phase == Phase::Answering => {
                if let Some(window) = self.overlay.window() {
                    window.makeFirstResponder(Some(&self.answer));
                }
                let app = NSApplication::sharedApplication(mtm());
                if let Some(item) = app.mainMenu().as_deref().and_then(|m| dictation_item(m)) {
                    let target = item.target();
                    let _: bool = msg_send![&app, sendAction: item.action().unwrap(), to: target.as_deref(), from: &*item];
                }
            }
            FINISH => {
                let answered = history(self.session["transcript"].as_array().map(Vec::as_slice).unwrap_or(&[])).len();
                if answered == 0 {
                    self.notice = "한 질문 이상 답해야 결과를 만들 수 있어요. 결과 없이 나가려면 ‘그만두기’를 누르세요.".into();
                    return;
                }
                // The result is made in the background, so the learner can go on working.
                let Some(id) = self.session["id"].as_str().map(str::to_owned) else { return };
                self.stop_call();
                self.overlay.removeFromSuperview();
                self.outcome = Some(Outcome::Finishing(id));
            }
            QUIT => {
                let answered = history(self.session["transcript"].as_array().map(Vec::as_slice).unwrap_or(&[])).len();
                if answered > 0 && !crate::confirm_action("면접을 그만둘까요?", "지금까지의 답변은 결과로 남지 않아요. 결과를 남기려면 ‘면접 끝내기’를 누르세요.", "그만두기") {
                    return;
                }
                self.close();
                self.outcome = Some(Outcome::Closed);
            }
            RETRY => {
                if let Some(op) = self.failed_op {
                    let request = if op == "interview.start" { self.request.clone() } else { json!({"op":op,"id":self.id()}) };
                    self.launch(op, request);
                }
            }
            _ => {}
        }
    }

    /// Send what is in the answer box; `spoken` is the transcript dictation just placed there.
    unsafe fn send_answer(&mut self, spoken: Option<crate::speech::Delivery>) {
        let text = self.answer.string().to_string();
        if text.trim().is_empty() {
            self.notice = "답변이 비어 있어요. ⌘E로 말하거나 직접 입력해 주세요.".into();
            return;
        }
        let mut request = json!({"op":"interview.answer","id":self.id(),"answer":text.trim()});
        if let Some(s) = spoken.filter(|s| !s.text.trim().is_empty()) {
            request["speech"] = json!({"text": s.text.trim(), "seconds": s.seconds, "pauses": s.pauses});
        }
        self.launch("interview.answer", request);
    }

    unsafe fn receive(&mut self, op: &'static str, result: Result<Value, String>) {
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                if op == "interview.answer" {
                    // The answer is still in the box; the learner can send it again.
                    self.phase = Phase::Answering;
                    self.notice = e;
                } else {
                    self.phase = Phase::Failed;
                    self.failed_op = Some(op);
                    self.error = e;
                }
                return;
            }
        };
        self.session = value;
        self.session_at = Instant::now();
        let waiting = self.session["waiting_answer"] == true;
        if op == "interview.answer" {
            self.answer.setString(&NSString::from_str(""));
        }
        if self.session["complete"] == true && !waiting {
            self.phase = Phase::Complete;
        } else if waiting {
            self.phase = Phase::Answering;
            if let Some(window) = self.overlay.window() {
                window.makeFirstResponder(Some(&self.answer));
            }
        } else {
            let request = json!({"op":"interview.ask","id":self.id()});
            self.launch("interview.ask", request);
        }
    }

    /// Leave without a result: stop the provider and drop the copied material text.
    pub unsafe fn close(&mut self) {
        self.stop_call();
        if let Some(id) = self.session["id"].as_str().map(str::to_owned) {
            if self.session["state"] == "active" {
                std::thread::spawn(move || {
                    let _ = crate::rpc(json!({"op":"interview.cancel","id":id}));
                });
            }
        }
        self.overlay.removeFromSuperview();
    }

    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Asking | Phase::Sending)
    }

    unsafe fn render(&mut self) {
        let transcript = self.session["transcript"].as_array().cloned().unwrap_or_default();
        let materials = self.session["materials"].as_array().cloned().unwrap_or_default();
        let asked = transcript.len();
        let elapsed = self.session["elapsed_sec"].as_i64().unwrap_or(0)
            + if self.session["state"] == "active" { self.session_at.elapsed().as_secs() as i64 } else { 0 };
        let model = self.session["model"].as_str().unwrap_or("");
        let mut meta = format!("자료 {}개", materials.len());
        if !self.session["id"].is_null() {
            meta = format!(
                "질문 {} / {} · {} / {} · {}",
                asked,
                self.session["max_questions"].as_u64().unwrap_or(8),
                clock(elapsed),
                clock(self.session["limit_sec"].as_i64().unwrap_or(600)),
                [self.session["provider"].as_str().unwrap_or(""), model].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ")
            );
        }
        self.meta.setStringValue(&NSString::from_str(&meta));
        // History only changes when a question is answered.
        let past = history(&transcript);
        if past.len() != self.rendered_history {
            self.rendered_history = past.len();
            self.fill_history(&past);
            self.chips_for(&materials);
        }
        let warnings: Vec<&str> = self.session["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        self.warnings.setStringValue(&NSString::from_str(&warnings.join("\n")));
        self.warnings.setHidden(warnings.is_empty());
        let current = transcript.last().filter(|t| t["answer"].is_null());
        let (head, body) = match (self.phase, current) {
            (Phase::Complete, _) => ("모든 질문을 마쳤어요".to_owned(), complete_text().to_owned()),
            // The concept's name stays off the card: it can give away the answer.
            (_, Some(q)) => (card_head(asked, q), q["question"].as_str().unwrap_or("").to_owned()),
            (Phase::Failed, _) => ("준비하지 못했어요".to_owned(), "아래 안내를 확인한 뒤 ‘다시 시도’를 눌러 주세요.".to_owned()),
            (Phase::Starting, _) => ("준비 중".to_owned(), "자료를 보지 않고 내 말로 설명하는 시간이에요. 첫 질문을 준비하고 있어요.".to_owned()),
            _ => (if asked == 0 { "첫 질문".to_owned() } else { format!("질문 {}", asked + 1) }, "질문을 고르고 있어요…".to_owned()),
        };
        self.card_label.setStringValue(&NSString::from_str(&head));
        self.question.setStringValue(&NSString::from_str(&body));
        let status = if self.phase == Phase::Failed { self.error.clone() } else if !self.notice.is_empty() { self.notice.clone() } else { phase_text(self.phase).to_owned() };
        self.status.setStringValue(&NSString::from_str(&status));
        if self.phase == Phase::Failed || !self.notice.is_empty() {
            self.status.setTextColor(Some(&NSColor::systemRedColor()));
        } else {
            secondary(&self.status);
        }
        if self.busy() {
            self.spinner.startAnimation(None);
        } else {
            self.spinner.stopAnimation(None);
        }
        let answering = self.phase == Phase::Answering;
        self.answer.setEditable(answering);
        self.speak.setEnabled(answering);
        self.send.setEnabled(answering);
        self.composer.setHidden(self.phase == Phase::Complete);
        self.speak.setHidden(self.composer.isHidden());
        self.send.setHidden(self.composer.isHidden());
        self.retry.setHidden(!(self.phase == Phase::Failed && self.failed_op.is_some()));
        self.finish.setEnabled(self.phase != Phase::Starting);
        // Only one primary action at a time: sending while answering, the result at the end.
        let primary = self.phase == Phase::Complete;
        if self.finish_primary != Some(primary) {
            self.finish_primary = Some(primary);
            self.finish.setTitle(&NSString::from_str(if primary { "결과 만들기" } else { "면접 끝내기" }));
            theme::button(&self.finish, primary);
        }
        self.layout();
    }

    unsafe fn fill_history(&mut self, past: &[(String, String)]) {
        let mut text = String::new();
        let mut bold = Vec::new();
        for (i, (q, a)) in past.iter().enumerate() {
            let head = format!("질문 {}. {q}\n", i + 1);
            let start = text.encode_utf16().count();
            text.push_str(&head);
            bold.push((start, head.encode_utf16().count()));
            text.push_str(a);
            text.push_str("\n\n");
        }
        self.history.setString(&NSString::from_str(text.trim_end()));
        if let Some(storage) = self.history.textStorage() {
            let len = storage.length();
            let all = NSRange::new(0, len);
            storage.addAttribute_value_range(NSFontAttributeName, &font::regular(13.5), all);
            storage.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::secondaryLabelColor(), all);
            for (start, count) in bold {
                let range = NSRange::new(start, count.min(len.saturating_sub(start)));
                storage.addAttribute_value_range(NSFontAttributeName, &font::bold(13.5), range);
                storage.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::labelColor(), range);
            }
        }
        self.history.scrollToEndOfDocument(None);
        self.history_scroll.setHidden(past.is_empty());
    }

    unsafe fn chips_for(&mut self, materials: &[Value]) {
        for v in self.chips.subviews().iter() {
            v.removeFromSuperview();
        }
        let width = (self.overlay.bounds().size.width - 56.).max(200.);
        let (mut x, mut y) = (0., 0.);
        let lead = label("첨부 자료", 12., true);
        secondary(&lead);
        lead.sizeToFit();
        lead.setFrameOrigin(objc2_foundation::NSPoint::new(0., 4.));
        self.chips.addSubview(&lead);
        x += lead.frame().size.width + 10.;
        for m in materials {
            let name = m["title"].as_str().unwrap_or("자료");
            let text = if m["truncated"] == true { format!("{name} · 일부") } else { name.to_owned() };
            let chip_label = label(&text, 12., false);
            chip_label.sizeToFit();
            let w = (chip_label.frame().size.width + 20.).min(width);
            if x + w > width && x > 0. {
                x = 0.;
                y += 28.;
            }
            let chip = crate::view(rect(x, y, w, 24.));
            rounded(&chip, &NSColor::colorWithSRGBRed_green_blue_alpha(0.95, 0.95, 0.98, 1.), 12.);
            chip_label.setFrame(rect(10., 3., w - 20., 18.));
            chip.addSubview(&chip_label);
            self.chips.addSubview(&chip);
            x += w + 6.;
        }
        self.chips.setFrameSize(NSSize::new(width, y + 24.));
        self.laid_out = NSSize::new(0., 0.);
    }

    unsafe fn layout(&mut self) {
        let size = self.overlay.bounds().size;
        let (w, h) = (size.width, size.height);
        let pad = 28.;
        let inner = (w - pad * 2.).max(200.);
        self.title.setFrame(rect(pad, 24., inner - 220., 30.));
        let quit_w = 84.;
        let finish_w = 104.;
        self.finish.setFrame(rect(w - pad - finish_w, 24., finish_w, 30.));
        self.quit.setFrame(rect(w - pad - finish_w - 8. - quit_w, 24., quit_w, 30.));
        self.meta.setFrame(rect(pad, 58., inner, 18.));
        let mut y = 86.;
        if size.width != self.laid_out.width {
            self.laid_out = size;
            let materials = self.session["materials"].as_array().cloned().unwrap_or_default();
            if (self.chips.frame().size.width - inner).abs() > 1. {
                self.chips_for(&materials);
                self.laid_out = size;
            }
        }
        let chips_h = self.chips.frame().size.height;
        self.chips.setFrameOrigin(objc2_foundation::NSPoint::new(pad, y));
        y += chips_h + 8.;
        if !self.warnings.isHidden() {
            let wh = wrap_height(&self.warnings, inner);
            self.warnings.setFrame(rect(pad, y, inner, wh));
            y += wh + 8.;
        }
        // Bottom up: buttons, composer, status, question card; history takes what is left.
        let buttons_y = h - 24. - 30.;
        self.send.setFrame(rect(w - pad - 140., buttons_y, 140., 30.));
        self.speak.setFrame(rect(w - pad - 140. - 8. - 132., buttons_y, 132., 30.));
        let composer_h = 112.;
        let composer_y = buttons_y - 10. - composer_h;
        self.composer.setFrame(rect(pad, composer_y, inner, composer_h));
        self.answer_scroll.setFrame(rect(4., 4., inner - 8., composer_h - 8.));
        let composer_top = if self.composer.isHidden() { buttons_y + 30. } else { composer_y };
        let status_h = wrap_height(&self.status, inner - 22. - 100.).max(18.);
        let status_y = composer_top - 10. - status_h;
        self.spinner.setFrame(rect(pad, status_y + 2., 14., 14.));
        let status_x = if self.busy() { pad + 22. } else { pad };
        self.status.setFrame(rect(status_x, status_y, inner - (status_x - pad) - 100., status_h));
        self.retry.setFrame(rect(w - pad - 92., status_y - 6., 92., 28.));
        let q_width = inner - 40.;
        let q_h = wrap_height(&self.question, q_width).max(24.);
        let card_h = 20. + 18. + 8. + q_h + 22.;
        // With no earlier answers the question sits right under the materials.
        let card_y = if self.rendered_history == 0 { y + 12. } else { status_y - 14. - card_h };
        self.card.setFrame(rect(pad, card_y, inner, card_h));
        self.card_label.setFrame(rect(20., 20., q_width, 18.));
        self.question.setFrame(rect(20., 46., q_width, q_h));
        let history_h = card_y - 14. - y;
        self.history_scroll.setFrame(rect(pad - 8., y, inner + 16., history_h.max(0.)));
        if history_h < 40. {
            self.history_scroll.setHidden(true);
        } else if self.rendered_history > 0 {
            self.history_scroll.setHidden(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_clock_reads_minutes_and_seconds() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(187), "3:07");
        assert_eq!(clock(-5), "0:00");
        assert_eq!(clock(600), "10:00");
    }
    #[test]
    fn history_leaves_out_the_open_question() {
        let t = vec![
            json!({"question":"광합성이란?","concept":"광합성","answer":"빛으로 양분을 만들어요"}),
            json!({"question":"조건은?","concept":"","answer":null}),
        ];
        let h = history(&t);
        assert_eq!(h, vec![("광합성이란?".to_owned(), "빛으로 양분을 만들어요".to_owned())]);
    }
    #[test]
    fn the_question_card_does_not_name_the_concept() {
        let q = json!({"question":"효소가 특정 물질에만 작용하는 이유는?","concept":"기질 특이성","kind":"follow_up","answer":null});
        assert_eq!(card_head(3, &q), "질문 3 · 꼬리 질문");
        assert_eq!(card_head(1, &json!({"concept":"광합성","kind":"new"})), "질문 1");
        assert!(complete_text().contains("결과 만들기"));
    }
    #[test]
    fn every_waiting_phase_says_what_is_happening() {
        for p in [Phase::Starting, Phase::Asking, Phase::Answering, Phase::Sending, Phase::Complete] {
            assert!(!phase_text(p).is_empty());
        }
    }
}
