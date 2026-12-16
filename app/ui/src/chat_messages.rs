//! Selectable message bubbles; streaming only updates the affected bubble.
use super::*;
use objc2::DefinedClass;
use std::collections::HashMap;
define_class!(
 #[unsafe(super(NSView))] #[thread_kind=MainThreadOnly] struct Flipped;
 unsafe impl NSObjectProtocol for Flipped {}
 impl Flipped {#[unsafe(method(isFlipped))] fn flipped(&self)->bool {true}}
);
pub(crate) unsafe fn flipped() -> Retained<NSView> {
    let v: Retained<Flipped> = msg_send![Flipped::alloc(mtm()),initWithFrame:rect(0.,0.,300.,300.)];
    Retained::into_super(v)
}

fn context_click(event: &NSEvent) -> bool {
    event.r#type() == NSEventType::RightMouseDown
        || (event.r#type() == NSEventType::LeftMouseDown
            && event.modifierFlags().contains(NSEventModifierFlags::Control))
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct ConversationView;
    unsafe impl NSObjectProtocol for ConversationView {}
    impl ConversationView {
        #[unsafe(method(isFlipped))]
        fn flipped(&self) -> bool { true }

        // Route only contextual clicks here, including clicks inside rich answers.
        // Ordinary clicks still reach the text so selection and links keep working.
        #[unsafe(method_id(hitTest:))]
        unsafe fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            let hit: Option<Retained<NSView>> = msg_send![super(self), hitTest: point];
            if hit.is_some()
                && NSApplication::sharedApplication(mtm()).currentEvent()
                    .is_some_and(|event| context_click(&event))
            {
                Retained::retain(self as *const Self as *mut Self).map(Retained::into_super)
            } else {
                hit
            }
        }

        #[unsafe(method(rightMouseDown:))]
        unsafe fn right_down(&self, event: &NSEvent) { self.show_context(event); }

        #[unsafe(method(mouseDown:))]
        unsafe fn mouse_down(&self, event: &NSEvent) {
            if context_click(event) {
                self.show_context(event);
            } else {
                let _: () = msg_send![super(self), mouseDown: event];
            }
        }
    }
);
impl ConversationView {
    unsafe fn show_context(&self, event: &NSEvent) {
        if let Some(menu) = self.menu() {
            NSMenu::popUpContextMenu_withEvent_forView(&menu, event, self);
        }
    }
}
// 반투명 말풍선 바탕. 꼬리 쪽 모서리 하나만 작게 깎아 말한 쪽을 가리킨다.
// 내 질문은 오른쪽 아래, 답변은 왼쪽 아래가 꼬리다.
const BUBBLE_RADIUS: f64 = 20.;
const BUBBLE_TAIL: f64 = 6.;
define_class!(
 #[unsafe(super(NSView))] #[thread_kind=MainThreadOnly] #[ivars = Cell<bool>] struct BubbleView;
 unsafe impl NSObjectProtocol for BubbleView {}
 impl BubbleView {#[unsafe(method(drawRect:))] fn draw(&self,_dirty:NSRect){
   let user=self.ivars().get();
   let size=self.bounds().size;
   let (w,h)=(size.width,size.height);
   let corner=|r:f64|r.min(w/2.).min(h/2.);
   let (round,tail)=(corner(BUBBLE_RADIUS),corner(BUBBLE_TAIL));
   let (bottom_left,bottom_right)=if user {(round,tail)} else {(tail,round)};
   let at=|x:f64,y:f64|NSPoint::new(x,y);
   let path=NSBezierPath::bezierPath();
   path.moveToPoint(at(bottom_left,0.));
   path.appendBezierPathWithArcFromPoint_toPoint_radius(at(w,0.),at(w,h),bottom_right);
   path.appendBezierPathWithArcFromPoint_toPoint_radius(at(w,h),at(0.,h),round);
   path.appendBezierPathWithArcFromPoint_toPoint_radius(at(0.,h),at(0.,0.),round);
   path.appendBezierPathWithArcFromPoint_toPoint_radius(at(0.,0.),at(w,0.),bottom_left);
   path.closePath();
   let fill = if user { crate::theme::rgba(crate::theme::palette().chat_user_bubble) } else { NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.46) };
   fill.setFill();
   path.fill();
 }}
);
unsafe fn bubble_view(user: bool) -> Retained<NSView> {
    let allocated = BubbleView::alloc(mtm()).set_ivars(Cell::new(user));
    let v: Retained<BubbleView> = msg_send![super(allocated),initWithFrame:rect(0.,0.,60.,36.)];
    let _: () = msg_send![&v,setAccessibilityElement:false];
    Retained::into_super(v)
}
/// 답 아래 정리 버튼의 태그가 시작하는 값. 복사(1000대)·다시 시도(2000대)·첨부 닫기(3000대)와 겹치지 않는다.
pub const NOTE_TAG: isize = 6000;
/// 질문 위 대화 문맥 이름표의 태그가 시작하는 값. 정리 버튼(6000~8999) 다음이다.
pub const CONTEXT_TAG: isize = 9000;
const CONTEXT_HEIGHT: f64 = 20.;
/// 붙인 노트를 알려 주는 이름표. 누르면 노트의 그 블록으로 간다.
unsafe fn context_title(button: &NSButton, text: &str) {
    let title = NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &NSString::from_str(text));
    let range = NSRange::new(0, title.length());
    let accent = crate::theme::accent_muted();
    title.addAttribute_value_range(NSForegroundColorAttributeName, &accent, range);
    title.addAttribute_value_range(NSFontAttributeName, &font::regular(10.5), range);
    button.setAttributedTitle(&title);
}
/// 말풍선 아래 작은 회색 글자 버튼(복사·다시 시도·정리).
unsafe fn footer_title(button: &NSButton) {
    let title = NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &button.title());
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSForegroundColorAttributeName, &NSColor::secondaryLabelColor(), range);
    title.addAttribute_value_range(NSFontAttributeName, &font::regular(10.), range);
    button.setAttributedTitle(&title);
}
/// 답변이 끝나기 전 상태 문구. 글이 없을 때는 점 옆에, 있으면 말풍선 아래에 적는다.
fn progress(empty: bool, searching: Option<bool>) -> &'static str {
    match (empty, searching) {
        (true, None) => "",
        (true, Some(true)) => "웹에서 찾는 중…",
        (true, Some(false)) => "답변 작성 중…",
        (false, Some(true)) => "웹에서 찾는 중 · 답변 작성 중",
        (false, _) => "답변 작성 중",
    }
}
/// Layer animations keep the waiting dots smooth without another UI timer.
struct WaitingDots {
    view: Retained<NSView>,
    caption: Retained<NSTextField>,
    dots: Vec<Retained<NSView>>,
    animating: Cell<bool>,
}
impl WaitingDots {
    unsafe fn new() -> Self {
        let view = super::view(rect(0., 0., 32., 18.));
        let _: () = msg_send![&view, setAccessibilityElement:true];
        let _: () = msg_send![&view, setAccessibilityRole:&*NSString::from_str("AXStaticText")];
        let _: () = msg_send![&view, setAccessibilityLabel:&*NSString::from_str("답변 대기 중")];
        let mut dots = Vec::new();
        for i in 0..3 {
            let dot = super::view(rect(i as f64 * 10. + 3., 6., 5., 5.));
            dot.setWantsLayer(true);
            if let Some(layer) = dot.layer() {
                let color = NSColor::secondaryLabelColor().CGColor();
                let _: () = msg_send![&layer, setBackgroundColor:&*color];
                let _: () = msg_send![&layer, setCornerRadius:2.5f64];
            }
            view.addSubview(&dot);
            dots.push(dot);
        }
        let caption = text_label("", rect(38., 1., 0., 16.), 12., false);
        caption.setTextColor(Some(&NSColor::secondaryLabelColor()));
        view.addSubview(&caption);
        view.setHidden(true);
        Self { view, caption, dots, animating: Cell::new(false) }
    }
    unsafe fn describe(&self, text: &str) {
        self.caption.setStringValue(&NSString::from_str(text));
        self.caption.setHidden(text.is_empty());
        let size = self.caption.intrinsicContentSize();
        let width = if text.is_empty() { 0. } else { size.width.ceil() };
        self.caption.setFrame(rect(38., ((18. - size.height) / 2.).round(), width, size.height));
        let label = if text.is_empty() { "답변 대기 중" } else { text };
        let _: () = msg_send![&self.view, setAccessibilityLabel:&*NSString::from_str(label)];
    }
    fn width(&self) -> f64 {
        if self.caption.isHidden() { 32. } else { self.caption.frame().max().x }
    }
    unsafe fn update(&self, waiting: bool) {
        self.view.setHidden(!waiting);
        let animate = waiting && !self.view.isHiddenOrHasHiddenAncestor()
            && self.view.window().is_some_and(|w| w.isVisible() && !w.isMiniaturized())
            && NSApplication::sharedApplication(mtm()).isActive()
            && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        if self.animating.replace(animate) == animate { return; }
        for (i, dot) in self.dots.iter().enumerate() {
            let Some(layer) = dot.layer() else { continue };
            let _: () = msg_send![&layer, removeAllAnimations];
            if animate {
                if let Some(class) = objc2::runtime::AnyClass::get(c"CABasicAnimation") {
                    let animation: Retained<AnyObject> = msg_send![class, animationWithKeyPath:&*NSString::from_str("transform.translation.y")];
                    let _: () = msg_send![&animation, setFromValue:&*NSNumber::new_f64(-1.)];
                    let _: () = msg_send![&animation, setToValue:&*NSNumber::new_f64(3.)];
                    let _: () = msg_send![&animation, setDuration:0.4f64];
                    let _: () = msg_send![&animation, setAutoreverses:true];
                    let _: () = msg_send![&animation, setRepeatCount:f32::INFINITY];
                    let _: () = msg_send![&animation, setTimeOffset:i as f64 * 0.16];
                    let _: () = msg_send![&layer, addAnimation:&*animation forKey:&*NSString::from_str("waiting-dot")];
                }
            }
        }
    }
}
pub const SOURCE_TAG:i64=1_000_000;
struct Bubble {
    followup: Value,
    follow_label: Retained<NSTextField>,
    sources: Vec<Retained<NSButton>>,
    shell: Retained<NSView>,
    background: Retained<NSView>,
    label: Retained<NSTextField>,
    text: Retained<NSTextView>,
    waiting: WaitingDots,
    rich: Option<crate::chat_rich_text::RichText>,
    copy: Option<Retained<NSButton>>,
    retry: Option<Retained<NSButton>>,
    /// 나중에 정리 · 노트로 정리 · 그대로 저장.
    notes: Option<[Retained<NSButton>; 3]>,
    /// 질문에 붙인 노트의 이름표.
    context: Option<Retained<NSButton>>,
    user: bool,
    body: String,
    state: String,
    searching: Option<bool>,
    /// 이 답의 정리 표시와 진행 상태.
    marks: String,
    provider: String,
    cached_max_text: f64,
    cached_text_width: f64,
    cached_height: f64,
    dirty_layout: bool,
}
pub struct Messages {
    pub scroll: Retained<NSScrollView>,
    document: Retained<NSView>,
    empty: Retained<NSTextField>,
    hint: Retained<NSTextField>,
    bubbles: HashMap<String, Bubble>,
    order: Vec<String>,
    width: f64,
    diagram_renderer: crate::chat_rich_text::DiagramRenderer,
}
impl Messages {
    pub unsafe fn new(menu: &NSMenu) -> Self {
        let scroll = crate::scrollbar::vertical(rect(0., 0., 340., 400.));
        scroll.setDrawsBackground(false);
        scroll.setBorderType(NSBorderType::NoBorder);
        let document: Retained<ConversationView> = msg_send![
            ConversationView::alloc(mtm()), initWithFrame: rect(0., 0., 340., 400.)
        ];
        document.setMenu(Some(menu));
        let document = Retained::into_super(document);
        scroll.setDocumentView(Some(&document));
        let empty = text_label("무엇이 궁금한가요?", rect(20., 80., 280., 28.), 19., true);
        empty.setAlignment(NSTextAlignment::Center);
        let hint = text_label(
            "어려운 개념부터 작은 질문까지.\n함께 차근차근 풀어봐요.",
            rect(20., 120., 280., 48.),
            12.,
            false,
        );
        hint.setMaximumNumberOfLines(2);
        hint.setAlignment(NSTextAlignment::Center);
        hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        document.addSubview(&empty);
        document.addSubview(&hint);
        Self {
            scroll,
            document,
            empty,
            hint,
            bubbles: HashMap::new(),
            order: Vec::new(),
            width: 300.,
            diagram_renderer: crate::chat_rich_text::DiagramRenderer::new(),
        }
    }
    #[allow(dead_code)]
    pub fn has_diagram_web_view(&self) -> bool {
        self.diagram_renderer.has_web_view()
    }
    #[allow(dead_code)]
    pub fn mermaid_loaded(&self) -> bool {
        self.diagram_renderer.mermaid_loaded()
    }
    pub unsafe fn position(&self) -> NSPoint {
        self.scroll.contentView().bounds().origin
    }
    pub unsafe fn restore(&self, p: NSPoint) {
        self.document.scrollPoint(p);
    }
    /// 맨 아래까지 내려 마지막 말풍선이 다 보이는지.
    pub unsafe fn at_bottom(&self) -> bool {
        let visible = self.scroll.contentView().bounds();
        visible.origin.y + visible.size.height >= self.document.frame().size.height - 2.
    }
    pub unsafe fn bottom(&self) {
        self.document.scrollPoint(NSPoint::new(
            0.,
            (self.document.frame().size.height - self.scroll.contentView().bounds().size.height)
                .max(0.),
        ));
    }
    pub unsafe fn clear(&mut self) {
        for b in self.bubbles.values() {
            b.shell.removeFromSuperview();
        }
        self.bubbles.clear();
        self.order.clear();
        self.layout();
    }
    /// 아래 마스크는 첨부 줄 높이까지 포함한다.
    pub unsafe fn fade_bottom(&self, bottom: f64) {
        self.scroll.setWantsLayer(true);
        let Some(layer) = self.scroll.layer() else { return };
        let Some(class) = objc2::runtime::AnyClass::get(c"CAGradientLayer").filter(|_| bottom > 0.) else {
            let _: () = msg_send![&layer, setMask: std::ptr::null::<AnyObject>()];
            return;
        };
        let size = self.scroll.frame().size;
        let flipped: bool = msg_send![&layer, contentsAreFlipped];
        let mask: Retained<AnyObject> = msg_send![class, layer];
        let _: () = msg_send![&mask, setFrame: rect(0., 0., size.width, size.height)];
        let alpha = |a: f64| NSColor::colorWithSRGBRed_green_blue_alpha(0., 0., 0., a).CGColor();
        let (clear, faint, solid) = (alpha(0.), alpha(0.), alpha(1.));
        let colors: [&AnyObject; 4] = [
            &*(Retained::as_ptr(&clear) as *const AnyObject),
            &*(Retained::as_ptr(&faint) as *const AnyObject),
            &*(Retained::as_ptr(&solid) as *const AnyObject),
            &*(Retained::as_ptr(&solid) as *const AnyObject),
        ];
        let _: () = msg_send![&mask, setColors: &*NSArray::from_slice(&colors)];
        // 썸네일 아래쪽은 거의 비우고 위 가장자리에서 서서히 살아난다.
        let h = size.height.max(1.);
        let stops = [0., (bottom * 0.7 / h).min(1.), ((bottom + 24.) / h).min(1.), 1.];
        let numbers: Vec<Retained<NSNumber>> = stops.iter().map(|v| NSNumber::new_f64(*v)).collect();
        let _: () = msg_send![&mask, setLocations: &*NSArray::from_retained_slice(&numbers)];
        let (from, to) = if flipped { (1., 0.) } else { (0., 1.) };
        let _: () = msg_send![&mask, setStartPoint: NSPoint::new(0.5, from)];
        let _: () = msg_send![&mask, setEndPoint: NSPoint::new(0.5, to)];
        let _: () = msg_send![&layer, setMask: &*mask];
    }
    pub unsafe fn frame(&mut self, f: NSRect) {
        let old = self.position();
        let near = old.y + self.scroll.contentView().bounds().size.height
            >= self.document.frame().size.height - 40.;
        self.scroll.setFrame(f);
        self.width = self.scroll.contentView().bounds().size.width;
        self.layout();
        if near {
            self.bottom();
        } else {
            self.restore(old);
        }
    }
    pub unsafe fn poll_diagrams(&mut self) -> bool {
        let _ = self.diagram_renderer.take_ready();
        let mut changed = false;
        for b in self.bubbles.values_mut() {
            if let Some(rich) = &mut b.rich {
                if rich.poll_diagrams(&mut self.diagram_renderer, Some(&self.document)) {
                    b.dirty_layout = true;
                    changed = true;
                }
            }
        }
        if changed {
            let bounds = self.scroll.contentView().bounds();
            let near = bounds.origin.y + bounds.size.height >= self.document.frame().size.height - 40.;
            self.layout();
            if near {
                self.bottom();
            } else {
                self.restore(bounds.origin);
            }
        }
        changed
    }
    pub unsafe fn update(&mut self, data: &Value, pending: Option<&Value>, provider: &str, target: &AnyObject) -> bool {
        let bounds = self.scroll.contentView().bounds();
        let near = bounds.origin.y + bounds.size.height >= self.document.frame().size.height - 40.;
        let mut any_changed = false;
        let diag_ready = self.diagram_renderer.take_ready();
        let max_text = ((self.width - 14. * 2.) * 0.86 - 13. * 2.).max(60.);
        let mut order = Vec::new();
        {
            let saved = data["turns"].as_array().into_iter().flatten();
            for (i, t) in saved.chain(pending).enumerate() {
                for user in [true, false] {
                    let key = format!("{}/{}", strv(t, "id"), user);
                    order.push(key.clone());
                    let mut body = strv(t, if user { "user" } else { "answer" });
                    let images = if user { t["images"].as_u64().unwrap_or(0) } else { 0 };
                    if images > 0 {
                        let tags: Vec<_> = (1..=images).map(|n| format!("[Image #{n}]")).collect();
                        body = if body.trim().is_empty() { tags.join(" ") } else { format!("{}\n{body}", tags.join(" ")) };
                    }
                    if !user {
                        if let Some(error) = t["error"].as_str().filter(|e| !e.is_empty()) {
                            body.push_str("\n\n");
                            body.extend(error.chars().take(400));
                        }
                    }
                    let state = if user { "".into() } else { strv(t, "state") };
                    let marks = if user { String::new() } else { format!("{}/{}", strv(t, "mark"), strv(t, "distill")) };
                    let is_new = !self.bubbles.contains_key(&key);
                    let mut row_changed = is_new;
                    if is_new {
                        // shell은 한 줄 전체(말풍선 + 아래 동작 줄)를 담는 투명 상자다.
                        let shell = flipped();
                        let background = bubble_view(user);
                        shell.addSubview(&background);
                        // 이름표 대신 좌우 정렬로 말한 쪽을 구분하고, 여기에는 답변 상태만 적는다.
                        let label = text_label("", rect(12., 10., 220., 14.), 10., false);
                        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
                        shell.addSubview(&label);
                        let text = NSTextView::initWithFrame(
                            NSTextView::alloc(mtm()),
                            rect(12., 32., 240., 40.),
                        );
                        text.setRichText(false);
                        text.setEditable(false);
                        text.setSelectable(true);
                        text.setDrawsBackground(false);
                        text.setAutomaticLinkDetectionEnabled(false);
                        text.setAutomaticDataDetectionEnabled(false);
                        theme::disable_writing_tools(&text);
                        text.setFont(Some(&font::regular(13.)));
                        let paragraph = NSMutableParagraphStyle::new();
                        paragraph.setLineSpacing(3.5);
                        text.setDefaultParagraphStyle(Some(&paragraph));
                        text.setTextContainerInset(NSSize::new(0., 0.));
                        text.setHorizontallyResizable(false);
                        text.setVerticallyResizable(false);
                        if let Some(c) = text.textContainer() {
                            c.setLineFragmentPadding(0.);
                            c.setWidthTracksTextView(false);
                        }
                        shell.addSubview(&text);
                        let rich = (!user).then(|| crate::chat_rich_text::RichText::new());
                        if let Some(rich) = &rich { shell.addSubview(&rich.view); }
                        let waiting = WaitingDots::new();
                        shell.addSubview(&waiting.view);
                        let action = |title: &str, tag: isize| {
                            let b = NSButton::buttonWithTitle_target_action(
                                &NSString::from_str(title),
                                Some(target),
                                Some(sel!(chatAction:)),
                                mtm(),
                            );
                            b.setTag(tag);
                            b.setBordered(false);
                            footer_title(&b);
                            shell.addSubview(&b);
                            b
                        };
                        let copy = (!user).then(|| action("복사", 1000 + i as isize));
                        let retry = (!user).then(|| action("다시 시도", 2000 + i as isize));
                        let notes = (!user).then(|| [action("나중에 정리", NOTE_TAG + i as isize), action("노트로 정리", NOTE_TAG + 1000 + i as isize), action("그대로 저장", NOTE_TAG + 2000 + i as isize)]);
                        let context = (user && t["context"].is_object()).then(|| {
                            let c = &t["context"];
                            let b = action("", CONTEXT_TAG + i as isize);
                            context_title(&b, &format!("{} · {}", strv(c, "title"), strv(c, "label")));
                            let icon = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("doc.text"), None);
                            b.setImage(icon.as_deref());
                            b.setImagePosition(NSCellImagePosition::ImageLeading);
                            b.setContentTintColor(Some(&crate::theme::accent_muted()));
                            b.setToolTip(Some(&NSString::from_str("노트에서 이 부분 보기")));
                            b.setAccessibilityLabel(Some(&NSString::from_str(&format!("붙인 노트 {} · {} · 노트에서 보기", strv(c, "title"), strv(c, "label")))));
                            b
                        });
                        let follow_label=NSTextField::wrappingLabelWithString(&NSString::from_str(""),mtm());
                        follow_label.setFont(Some(&font::regular(12.)));
                        follow_label.setHidden(true);
                        shell.addSubview(&follow_label);
                        self.document.addSubview(&shell);
                        self.bubbles.insert(
                            key.clone(),
                            Bubble {
                                followup:Value::Null, follow_label, sources:Vec::new(),
                                shell,
                                background,
                                label,
                                text,
                                waiting,
                                rich,
                                copy,
                                retry,
                                notes,
                                context,
                                user,
                                body: String::new(),
                                state: String::new(),
                                searching: None,
                                marks: String::new(),
                                provider: String::new(),
                                cached_max_text: -1.0,
                                cached_text_width: 0.0,
                                cached_height: 0.0,
                                dirty_layout: true,
                            },
                        );
                    }
                    let b = self.bubbles.get_mut(&key).unwrap();
                    let follow=if !user && state=="completed"{&t["followup"]}else{&Value::Null};
                    if &b.followup!=follow {
                        for button in b.sources.drain(..){button.removeFromSuperview();}
                        b.follow_label.setStringValue(&NSString::from_str(&strv(follow,"message")));
                        b.follow_label.setHidden(!follow.is_object());
                        for (j,source) in follow["sources"].as_array().into_iter().flatten().take(3).enumerate(){
                            let mut title=strv(source,"title");
                            if let Some(page)=source["page"].as_u64(){title.push_str(&format!(" · {page}쪽"));}
                            let button=NSButton::buttonWithTitle_target_action(&NSString::from_str(&title),Some(target),Some(sel!(chatAction:)),mtm());
                            button.setTag(SOURCE_TAG as isize+(3*i+j) as isize);
                            button.setToolTip(Some(&NSString::from_str(&strv(source,"quote"))));
                            button.setEnabled(source["deleted"]!=true);
                            context_title(&button,&title);
                            b.shell.addSubview(&button);
                            b.sources.push(button);
                        }
                        b.followup=follow.clone();
                        row_changed=true;
                    }
                    let searching = if user { None } else { t["searching"].as_bool() };
                    let content_changed = is_new || b.body != body || b.state != state || b.searching != searching || b.marks != marks || b.provider != provider;
                    if content_changed {
                        if b.user {
                            let selection = NSTextInputClient::selectedRange(&*b.text);
                            b.text.setString(&NSString::from_str(&body));
                            if selection.location + selection.length <= b.text.string().length() {
                                b.text.setSelectedRange(selection);
                            }
                        }
                        let role = if user {
                            "나"
                        } else if provider == "codex" {
                            "Codex"
                        } else {
                            "Claude"
                        };
                        let status = match state.as_str() {
                            "running" if !body.is_empty() => progress(false, searching),
                            "interrupted" => "중단됨",
                            "failed" => "실패",
                            _ => "",
                        };
                        b.label.setStringValue(&NSString::from_str(status));
                        b.label.setHidden(status.is_empty());
                        b.waiting.describe(progress(true, searching));
                        let _: () = msg_send![&b.text,setAccessibilityLabel:&*NSString::from_str(&format!("{role} 메시지"))];
                        if let Some(copy) = &b.copy {
                            copy.setEnabled(!body.is_empty());
                            copy.setHidden(body.is_empty() && state == "running");
                        }
                        if let Some(retry) = &b.retry {
                            retry.setHidden(!matches!(state.as_str(), "failed" | "interrupted"));
                        }
                        if let Some(notes) = &b.notes {
                            let done = state == "completed" && !body.is_empty();
                            let (mark, distill) = marks.split_once('/').unwrap_or(("", ""));
                            let titles = [
                                if mark == "later" { "나중에 정리 ✓" } else { "나중에 정리" },
                                match distill { "queued" => "정리 중…", "done" => "정리됨 ✓", _ => "노트로 정리" },
                                if distill == "kept" { "저장됨 ✓" } else { "그대로 저장" },
                            ];
                            for (n, button) in notes.iter().enumerate() {
                                button.setTitle(&NSString::from_str(titles[n]));
                                footer_title(button);
                                button.setHidden(!done);
                            }
                            // 정리하는 중이거나 이미 노트가 된 답은 다시 누를 수 없다.
                            notes[0].setEnabled(!matches!(distill, "queued" | "done" | "kept"));
                            notes[1].setEnabled(!matches!(distill, "queued" | "done" | "kept"));
                            notes[2].setEnabled(!matches!(distill, "queued" | "kept"));
                        }
                        b.body = body;
                        b.state = state;
                        b.searching = searching;
                        b.marks = marks;
                        b.provider = provider.to_owned();
                        row_changed = true;
                    }
                    let waiting = !b.user && b.body.is_empty() && b.state == "running";
                    if let Some(rich) = &mut b.rich {
                        if content_changed || is_new {
                            row_changed |= rich.update_with(
                                &b.body,
                                b.state != "running",
                                Some((&mut self.diagram_renderer, Some(&self.document))),
                                max_text,
                            );
                        } else if diag_ready {
                            row_changed |= rich.poll_diagrams(&mut self.diagram_renderer, Some(&self.document));
                        }
                        rich.view.setHidden(waiting || !rich.ready);
                    }
                    if row_changed {
                        b.dirty_layout = true;
                    }
                    b.text.setHidden(!b.user || waiting);
                    b.waiting.update(waiting);
                    any_changed |= row_changed;
                }
            }
        }
        if self.order != order {
            any_changed = true;
        }
        self.bubbles.retain(|key, b| {
            if !order.contains(key) {
                b.shell.removeFromSuperview();
                false
            } else {
                true
            }
        });
        self.order = order;
        if any_changed {
            self.layout();
            if near {
                self.bottom();
            } else {
                self.restore(bounds.origin);
            }
        }
        any_changed && !near
    }
    unsafe fn layout(&mut self) {
        let w = self.width;
        let mut y = 6.;
        self.empty.setHidden(!self.order.is_empty());
        self.hint.setHidden(!self.order.is_empty());
        self.empty.setFrame(rect(16., 90., w - 32., 28.));
        self.hint.setFrame(rect(16., 130., w - 32., 48.));
        // 말풍선은 글 폭에 맞추되 패널 폭의 86%를 넘지 않는다.
        let side = 14.;
        let (pad_x, pad_y) = (13., 9.);
        let max_text = ((w - side * 2.) * 0.86 - pad_x * 2.).max(60.);
        for key in &self.order {
            let b = self.bubbles.get_mut(key).unwrap();
            let waiting = !b.user && b.body.is_empty() && b.state == "running";
            let width_changed = (b.cached_max_text - max_text).abs() >= 0.5;
            let (text_width, height) = if waiting {
                (b.waiting.width(), 18.)
            } else if !b.dirty_layout && !width_changed && b.cached_height > 0. {
                (b.cached_text_width, b.cached_height)
            } else if let Some(rich) = b.rich.as_mut().filter(|r| r.ready) {
                if width_changed {
                    rich.relayout_for_width(max_text);
                }
                let tw = rich.intrinsic_width().clamp(18., max_text);
                let h = rich.height.ceil().max(18.);
                b.cached_max_text = max_text;
                b.cached_text_width = tw;
                b.cached_height = h;
                b.dirty_layout = false;
                (tw, h)
            } else if let (Some(c), Some(l)) = (b.text.textContainer(), b.text.layoutManager()) {
                c.setContainerSize(NSSize::new(max_text, f64::MAX));
                l.ensureLayoutForTextContainer(&c);
                let used = l.usedRectForTextContainer(&c).size;
                // 배치된 영역은 컨테이너 폭 전체로 잡히므로, 글의 실제 폭은 따로 잰다.
                let ink = b.text.textStorage().map(|storage| storage
                    .boundingRectWithSize_options(NSSize::new(max_text, f64::MAX), NSStringDrawingOptions::UsesLineFragmentOrigin)
                    .size.width).unwrap_or(max_text);
                let tw = ink.ceil().clamp(18., max_text);
                let h = used.height.ceil().max(18.);
                b.cached_max_text = max_text;
                b.cached_text_width = tw;
                b.cached_height = h;
                b.dirty_layout = false;
                (tw, h)
            } else {
                (max_text, 40.)
            };
            let bubble_width = text_width + pad_x * 2.;
            let bubble_height = height + pad_y * 2.;
            // 답변 아래에는 복사·다시 시도와 상태 글자가 놓이는 줄이 있다.
            let footer = if b.user { 0. } else { 22. };
            // 붙인 노트의 이름표는 질문 말풍선 위, 오른쪽 끝에 맞춘다.
            let tag_width = b.context.as_ref().map_or(0., |c| (c.intrinsicContentSize().width.ceil() + 4.).min(w - side * 2.));
            let top = if b.context.is_some() { CONTEXT_HEIGHT } else { 0. };
            let row_width = if b.user { bubble_width.max(tag_width) } else { (w - side * 2.).max(bubble_width) };
            let x = if b.user { w - side - row_width } else { side };
            let mut row_height=top+bubble_height+footer;
            if b.followup.is_object(){
                b.follow_label.setPreferredMaxLayoutWidth(row_width-8.);
                let h=b.follow_label.intrinsicContentSize().height.ceil().max(18.);
                b.follow_label.setFrame(rect(4.,row_height+4.,row_width-8.,h));
                row_height+=h+6.;
                for button in &b.sources {
                    button.setFrame(rect(4.,row_height,(button.intrinsicContentSize().width+10.).min(row_width-8.),23.));
                    row_height+=25.;
                }
            }
            b.shell.setFrame(rect(x, y, row_width, row_height));
            let bubble_x = if b.user { row_width - bubble_width } else { 0. };
            if let Some(c) = &b.context { c.setFrame(rect(row_width - tag_width, 0., tag_width, CONTEXT_HEIGHT - 4.)); }
            let bg_rect = rect(bubble_x, top, bubble_width, bubble_height);
            if b.background.frame() != bg_rect {
                b.background.setFrame(bg_rect);
                b.background.setNeedsDisplay(true);
            }
            b.text.setFrame(rect(bubble_x + pad_x, top + pad_y, text_width + 1., height));
            if let Some(rich) = &b.rich { rich.view.setFrame(rect(pad_x, pad_y, text_width, height)); }
            b.waiting.view.setFrame(rect(pad_x, pad_y, b.waiting.width(), 18.));
            let mut next = 9.;
            if let Some(copy) = &b.copy {
                copy.setFrame(rect(next, bubble_height + 2., 30., 18.));
                next += 34.;
            }
            if let Some(retry) = &b.retry {
                retry.setFrame(rect(next, bubble_height + 2., 52., 18.));
                if !retry.isHidden() { next += 56.; }
            }
            if let Some(notes) = &b.notes {
                for button in notes.iter().filter(|button| !button.isHidden()) {
                    let width = button.intrinsicContentSize().width.ceil() + 4.;
                    button.setFrame(rect(next, bubble_height + 2., width, 18.));
                    next += width + 4.;
                }
            }
            b.label.setFrame(rect(next + 2., bubble_height + 4., (row_width - next - 2.).max(0.), 14.));
            y += row_height + 10.;
        }
        // 말풍선 사이는 10pt, 마지막 말풍선 아래는 그 절반만 남긴다.
        if !self.order.is_empty() { y -= 5.; }
        self.document.setFrame(rect(
            0.,
            0.,
            w,
            y.max(self.scroll.contentView().bounds().size.height),
        ));
    }
    pub unsafe fn refresh_theme(&mut self) {
        let accent = crate::theme::accent_muted();
        self.diagram_renderer.apply_theme();
        for bubble in self.bubbles.values_mut() {
            bubble.background.setNeedsDisplay(true);
            if let Some(rich) = &mut bubble.rich {
                rich.apply_theme(Some((&mut self.diagram_renderer, Some(&self.document))));
                bubble.dirty_layout = true;
            }
            if let Some(button) = &bubble.context {
                button.setContentTintColor(Some(&accent));
                let text = button.title().to_string();
                context_title(button, &text);
            }
        }
        self.layout();
    }
}
