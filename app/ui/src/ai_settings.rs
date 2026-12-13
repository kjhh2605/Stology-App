use crate::{confirm_action, font, mtm, rect, rpc, text_label, theme, view};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AnyThread, ClassType, DefinedClass, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBezierPath, NSButton, NSColor, NSColorSpace, NSGradient,
    NSImage, NSImageView, NSLineBreakMode, NSPopUpButton, NSScrollView, NSTextField, NSView,
    NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSSize, NSString,
    NSTimer, NSURL,
};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::mpsc::{self, Receiver, TryRecvError};

const TAB_WIDTH: f64 = 120.;
const TAB_COUNT: usize = 3;
const TAB_TITLES: [&str; TAB_COUNT] = ["정리 방식", "도우미 설정", "테마"];
const TAB_ICONS: [&str; TAB_COUNT] = ["folder", "sparkle", "palette"];
const TAB_TAGS: [isize; TAB_COUNT] = [9, 10, 12];
const THEME_TAG_BASE: isize = 200;
const SKILL_HELP_TAG: isize = 13;
const SKILL_HELP_TITLE: &str = "스킬을 바꾸면 어떻게 되나요?";

const SPEECH_CARD_HEIGHT: f64 = 176.;
const STAGE_STEP: f64 = 120.;
const STAGES_BOTTOM: f64 = 20. + SPEECH_CARD_HEIGHT + 16.;
const HELPER_DOCUMENT_HEIGHT: f64 = STAGES_BOTTOM + STAGE_STEP * STAGES.len() as f64 + 152.;

const MODES: [&str; 3] = ["auto", "fast", "thorough"];
const DISTILL: [&str; 3] = ["off", "ask", "auto"];
const BACKGROUND: [&str; 3] = ["low", "normal", "high"];
const PRESETS: [&str; 6] = ["custom", "codex-plus", "codex-pro", "claude-pro", "claude-max", "claude-ultra"];
// Storage key, symbol, display name and role, in display order.
const STAGES: [(&str, &str, &str, &str); 6] = [
    ("extract", "doc", "자료 읽기", "자료에서 핵심 개념과 근거를 찾아요."),
    ("align", "link", "개념 맞추기", "이름이 비슷한 개념을 비교해 합칠 후보를 골라요."),
    ("connect", "network", "개념 잇기", "개념을 단원으로 묶고 서로 어떻게 연결되는지 제안해요."),
    ("review", "review-document", "연결 검수", "꼼꼼하게 정리할 때 연결의 근거를 한 번 더 확인해요."),
    ("distill", "note-plus", "대화 정리", "질문과 답변에서 다시 볼 내용을 노트 초안으로 정리해요."),
    ("translate", "book", "브라우저 번역", "브라우저에서 선택한 영어 본문 아래에 번역을 표시해요."),
];

thread_local! {
    static STATE: RefCell<Option<SettingsWindow>> = const { RefCell::new(None) };
    static EVENTS: RefCell<Vec<(isize, isize)>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct AiSettingsTarget;
    unsafe impl NSObjectProtocol for AiSettingsTarget {}
    impl AiSettingsTarget {
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _window: &NSWindow) -> bool {
            unsafe { NSApplication::sharedApplication(mtm()).stopModal(); }
            false
        }
        #[unsafe(method(settingsTick:))]
        fn settings_tick(&self, _timer: &NSTimer) { unsafe { tick(); } }
        #[unsafe(method(aiSettingsAction:))]
        fn action(&self, sender: &AnyObject) {
            let tag: isize = unsafe { msg_send![sender, tag] };
            let selected = if tag == 8 {
                unsafe { msg_send![sender, selectedSegment] }
            } else if (1..=4).contains(&tag) || (100..100 + STAGES.len() as isize).contains(&tag) {
                unsafe { msg_send![sender, indexOfSelectedItem] }
            } else {
                -1
            };
            EVENTS.with(|events| events.borrow_mut().push((tag, selected)));
        }
    }
);

struct StageRow {
    popup: Retained<NSPopUpButton>,
    note: Retained<NSTextField>,
    models: Vec<(String, String)>,
}

struct Pending {
    provider: &'static str,
    mode: String,
    revision: u64,
    rx: Receiver<Result<Value, String>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[name = "StologyThemePreviewSwatch"]
    #[thread_kind = MainThreadOnly]
    #[ivars = theme::ThemeId]
    struct ThemeSwatch;
    unsafe impl NSObjectProtocol for ThemeSwatch {}
    impl ThemeSwatch {
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) {
            unsafe {
                let p = self.ivars().palette();
                let b = self.bounds();
                let outer = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(b, 12., 12.);
                outer.addClip();
                let colors = NSArray::from_retained_slice(&[
                    theme::rgb(p.canvas_gradient[0]),
                    theme::rgb(p.canvas_gradient[1]),
                    theme::rgb(p.canvas_gradient[2]),
                ]);
                let stops = [0.0f64, 0.5, 1.0];
                if let Some(gradient) = NSGradient::initWithColors_atLocations_colorSpace(
                    NSGradient::alloc(),
                    &colors,
                    stops.as_ptr(),
                    &NSColorSpace::sRGBColorSpace(),
                ) {
                    gradient.drawInRect_angle(b, -45.);
                }
                // Mini frosted glass panel inside swatch
                let glass_rect = rect(8., 8., b.size.width * 0.44, b.size.height - 16.);
                let glass_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(glass_rect, 7., 7.);
                NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.58).setFill();
                glass_path.fill();
                theme::rgba(p.panel_tint).setFill();
                glass_path.fill();
                NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.85).setStroke();
                glass_path.setLineWidth(0.75);
                glass_path.stroke();
                // Mini opaque document card on right
                let doc_rect = rect(glass_rect.origin.x + glass_rect.size.width + 5., 8., b.size.width - glass_rect.size.width - 21., b.size.height - 16.);
                let doc_path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(doc_rect, 7., 7.);
                NSColor::whiteColor().setFill();
                doc_path.fill();
                theme::rgba(p.document_border).setStroke();
                doc_path.setLineWidth(0.75);
                doc_path.stroke();
                // Accent dot on the document card
                let dot = NSBezierPath::bezierPathWithOvalInRect(rect(
                    doc_rect.origin.x + doc_rect.size.width - 14.,
                    doc_rect.origin.y + doc_rect.size.height - 14.,
                    9.,
                    9.,
                ));
                theme::rgb(p.accent).setFill();
                dot.fill();
                // Subtle frame around swatch
                let border = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
                    objc2_foundation::NSInsetRect(b, 0.5, 0.5),
                    11.5,
                    11.5,
                );
                theme::rgba(p.document_border).setStroke();
                border.setLineWidth(0.9);
                border.stroke();
            }
        }
    }
);

struct ThemeCard {
    id: theme::ThemeId,
    container: Retained<NSView>,
    check: Retained<NSImageView>,
    title: Retained<NSTextField>,
    button: Retained<NSButton>,
}

struct SettingsWindow {
    window: Retained<NSWindow>,
    root: Retained<NSView>,
    _target: Retained<AiSettingsTarget>,
    tabs: [Retained<NSButton>; TAB_COUNT],
    tab_selection: Retained<NSView>,
    active_tab: usize,
    scroll: Retained<NSScrollView>,
    document: Retained<NSView>,
    upper: Retained<NSView>,
    skill_card: Retained<NSView>,
    dividers: Vec<Retained<NSView>>,
    helpers: Retained<NSScrollView>,
    theme_scroll: Retained<NSScrollView>,
    theme_doc_height: f64,
    theme_heading: Retained<NSTextField>,
    theme_cards: Vec<ThemeCard>,
    mode: Retained<NSPopUpButton>,
    mode_note: Retained<NSTextField>,
    distill: Retained<NSPopUpButton>,
    distill_note: Retained<NSTextField>,
    background: Retained<NSPopUpButton>,
    usage: Vec<Retained<NSTextField>>,
    skills: Retained<NSTextField>,
    skills_error: Retained<NSTextField>,
    open_skills: Retained<NSButton>,
    reset: Retained<NSButton>,
    close: Retained<NSButton>,
    provider: Retained<NSPopUpButton>,
    load: Retained<NSButton>,
    tiers_status: Retained<NSTextField>,
    stages: Vec<StageRow>,
    headings: Headings,
    status: Retained<NSTextField>,
    status_error: bool,
    settings: Value,
    tiers: Option<Value>,
    pending: Option<Pending>,
    tiers_revision: u64,
}

unsafe fn label(parent: &NSView, title: &str, frame: NSRect, size: f64, bold: bool) -> Retained<NSTextField> {
    let label = text_label(title, frame, size, bold);
    let ink = if bold { theme::soft_selection_ink() } else { NSColor::secondaryLabelColor() };
    label.setTextColor(Some(&ink));
    label.setLineBreakMode(NSLineBreakMode::ByWordWrapping);
    label.setMaximumNumberOfLines(0);
    if let Some(cell) = label.cell() {
        cell.setWraps(true);
        cell.setScrollable(false);
    }
    parent.addSubview(&label);
    label
}

#[derive(Default)]
struct Headings {
    icons: Vec<Retained<NSImageView>>,
    titles: Vec<Retained<NSTextField>>,
}

impl Headings {
    unsafe fn add(&mut self, parent: &NSView, y: f64, symbol: &str, title: &str) {
        if let Some(icon) = theme::icon_view(symbol, rect(16., y, 24., 24.)) {
            parent.addSubview(&icon);
            self.icons.push(icon);
        }
        self.titles.push(label(parent, title, rect(46., y, 180., 22.), 14., true));
    }
}

unsafe fn settings_card(parent: &NSView, frame: NSRect) -> Retained<NSView> {
    let (shell, body) = theme::chat_tab_group(frame);
    parent.addSubview(&shell);
    body
}

unsafe fn popup(parent: &NSView, target: &AiSettingsTarget, tag: isize, title: &str, frame: NSRect, items: &[&str]) -> Retained<NSPopUpButton> {
    let popup = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm()), frame, false);
    popup.setFont(Some(&font::regular(12.)));
    popup.setBezelStyle(objc2_app_kit::NSBezelStyle::Push);
    popup.setContentTintColor(Some(&theme::soft_selection_ink()));
    popup.setTarget(Some(target));
    popup.setAction(Some(sel!(aiSettingsAction:)));
    popup.setTag(tag);
    for item in items {
        popup.addItemWithTitle(&NSString::from_str(item));
    }
    let _: () = msg_send![&popup, setAccessibilityLabel: &*NSString::from_str(title)];
    parent.addSubview(&popup);
    popup
}

unsafe fn button(parent: &NSView, target: &AiSettingsTarget, tag: isize, title: &str, frame: NSRect) -> Retained<NSButton> {
    let button = NSButton::buttonWithTitle_target_action(
        &NSString::from_str(title), Some(target), Some(sel!(aiSettingsAction:)), mtm(),
    );
    button.setTag(tag);
    button.setFrame(frame);
    theme::button(&button, false);
    parent.addSubview(&button);
    button
}

fn select(popup: &NSPopUpButton, values: &[&str], selected: Option<&str>) {
    let index = selected.and_then(|value| values.iter().position(|item| *item == value));
    popup.selectItemAtIndex(index.map_or(-1, |index| index as isize));
}

fn skill_name(name: &str) -> &str {
    match name {
        "extract-material" => "자료 읽기",
        "align-concepts" => "개념 맞추기",
        "connect-concepts" => "개념 잇기",
        "review-links" => "연결 검수",
        "distill-chat" => "대화 정리",
        "browser-translate" => "브라우저 번역",
        "routing" => "기준값",
        _ => name,
    }
}

fn tier_name(tier: &str) -> &str {
    match tier {
        "fast" => "빠름",
        "balanced" => "균형",
        "precise" => "정밀",
        "custom" => "직접 선택",
        _ => tier,
    }
}

fn automatic_title(tiers: &Value, stage: &Value) -> String {
    if stage.is_null() {
        return "방식에 맡김 — 이 방식에서는 하지 않아요".into();
    }
    let mut tier = stage["tier"].as_str().unwrap_or("");
    let mut model = stage["model"].as_str().unwrap_or("");
    // The returned stage includes overrides; the first item must describe clearing one.
    if tier == "custom" {
        let names = ["fast", "balanced", "precise"];
        let requested = stage["requested"].as_str().unwrap_or("balanced");
        let rank = names.iter().position(|name| *name == requested).unwrap_or(1);
        if let Some(name) = names[..=rank].iter().rev()
            .chain(names.iter().rev())
            .find(|name| tiers[**name].is_object())
        {
            tier = name;
            model = tiers[*name]["model"].as_str().unwrap_or("");
        }
    }
    format!("방식에 맡김 — {} · {model}", tier_name(tier))
}

impl SettingsWindow {
    unsafe fn new() -> Self {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm()), rect(0., 0., 560., 700.),
            NSWindowStyleMask::Titled | NSWindowStyleMask::FullSizeContentView,
            NSBackingStoreType::Buffered, false,
        );
        window.setTitle(&NSString::from_str("설정"));
        theme::apply_window(&window);
        window.setReleasedWhenClosed(false);
        let root = view(rect(0., 0., 560., 700.));
        window.setContentView(Some(&root));
        theme::canvas(&root);
        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), rect(20., 64., 520., 578.));
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(false);
        root.addSubview(&scroll);
        crate::scrollbar::style(&scroll);
        let document = view(rect(0., 0., 500., 578.));
        scroll.setDocumentView(Some(&document));
        let upper = view(rect(20., 68., 460., 494.));
        document.addSubview(&upper);
        let target: Retained<AiSettingsTarget> = msg_send![AiSettingsTarget::alloc(mtm()), init];
        let _: () = msg_send![&window, setDelegate: &*target];
        let mut headings = Headings::default();
        let options = settings_card(&upper, rect(0., 244., 460., 250.));
        let mut dividers = Vec::new();
        for y in [84., 166.] {
            let d = theme::soft_divider(rect(18., y, 424., 1.), false);
            options.addSubview(&d);
            dividers.push(d);
        }
        headings.add(&options, 204., "folder", "과목 정리 방식");
        let mode = popup(&options, &target, 1, "과목 정리 방식", rect(230., 202., 214., 28.), &["알아서", "빠르게", "꼼꼼하게"]);
        let mode_note = label(&options, "", rect(46., 176., 398., 22.), 12., false);
        headings.add(&options, 122., "note-plus", "대화 정리");
        let distill = popup(&options, &target, 2, "대화 정리", rect(230., 120., 214., 28.), &["끔", "물어보고", "중요한 것만 알아서"]);
        let distill_note = label(&options, "", rect(46., 94., 398., 22.), 12., false);
        headings.add(&options, 40., "rotate", "백그라운드 사용량");
        let background = popup(&options, &target, 3, "백그라운드 사용량", rect(230., 38., 214., 28.), &[]);
        label(&options, "하루에 백그라운드 정리를 몇 번까지 허용할지 정해요.", rect(46., 12., 398., 22.), 12., false);

        let stats = settings_card(&upper, rect(0., 114., 460., 116.));
        headings.add(&stats, 76., "list", "이번 주 사용량");
        let mut usage = Vec::new();
        for (index, title) in ["과목 정리", "AI 호출", "백그라운드", "오늘 백그라운드"].iter().enumerate() {
            let x = 18. + index as f64 * 106.;
            label(&stats, title, rect(x, 44., 106., 20.), 11.5, false);
            let count = label(&stats, "–", rect(x, 10., 106., 30.), 19., true);
            count.setTextColor(Some(&theme::accent_deep()));
            usage.push(count);
        }

        let skill_card = settings_card(&document, rect(20., 16., 460., 152.));
        headings.add(&skill_card, 110., "sparkle", "정리 스킬");
        for child in skill_card.subviews().iter() {
            child.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewMinYMargin);
        }
        let skills = label(&skill_card, "", rect(18., 54., 424., 48.), 12., false);
        skills.setAutoresizingMask(objc2_app_kit::NSAutoresizingMaskOptions::ViewMinYMargin);
        let skills_error = label(&skill_card, "", rect(18., 54., 424., 0.), 11., false);
        skills_error.setTextColor(Some(&NSColor::systemRedColor()));
        let open_skills = button(&skill_card, &target, 5, "스킬 폴더 열기", rect(16., 14., 166., 30.));
        let help = NSButton::buttonWithTitle_target_action(
            &NSString::from_str(""), Some(&target), Some(sel!(aiSettingsAction:)), mtm(),
        );
        help.setTag(SKILL_HELP_TAG);
        help.setBezelStyle(objc2_app_kit::NSBezelStyle::HelpButton);
        help.setFrame(rect(190., 16., 26., 26.));
        let title = NSString::from_str(SKILL_HELP_TITLE);
        help.setToolTip(Some(&title));
        let _: () = msg_send![&*help, setAccessibilityLabel: &*title];
        skill_card.addSubview(&help);
        let reset = button(&skill_card, &target, 6, "기본값으로 되돌리기", rect(228., 14., 216., 30.));
        reset.setEnabled(false);
        let close = button(&root, &target, 11, "닫기", rect(464., 20., 76., 28.));
        close.setKeyEquivalent(&NSString::from_str("\u{1b}"));
        crate::hand_cursor::install(&close);
        let track_width = TAB_WIDTH * TAB_COUNT as f64 + 8.;
        let (track, track_body) = theme::chat_tab_group(rect(540. - track_width, 650., track_width, 40.));
        root.addSubview(&track);
        let tab_selection = theme::chat_tab_selection(rect(4., 4., TAB_WIDTH, 32.));
        track_body.addSubview(&tab_selection);
        let tabs = [
            button(&track_body, &target, TAB_TAGS[0], TAB_TITLES[0], rect(4., 4., TAB_WIDTH, 32.)),
            button(&track_body, &target, TAB_TAGS[1], TAB_TITLES[1], rect(4. + TAB_WIDTH, 4., TAB_WIDTH, 32.)),
            button(&track_body, &target, TAB_TAGS[2], TAB_TITLES[2], rect(4. + TAB_WIDTH * 2., 4., TAB_WIDTH, 32.)),
        ];
        for index in 0..TAB_COUNT {
            theme::segment_button(&tabs[index], index == 0, Some(TAB_ICONS[index]));
            crate::hand_cursor::install(&tabs[index]);
        }
        tabs[0].setState(1);
        let theme_scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), scroll.frame());
        theme_scroll.setHasVerticalScroller(true);
        theme_scroll.setHasHorizontalScroller(false);
        theme_scroll.setAutohidesScrollers(true);
        theme_scroll.setDrawsBackground(false);
        root.addSubview(&theme_scroll);
        crate::scrollbar::style(&theme_scroll);
        theme_scroll.setHidden(true);
        let card_h = 84.;
        let card_step = 96.;
        let theme_doc_height = (80. + theme::ThemeId::ALL.len() as f64 * card_step + 24.).max(578.);
        let theme_doc = view(rect(0., 0., 500., theme_doc_height));
        theme_scroll.setDocumentView(Some(&theme_doc));
        let theme_heading = label(&theme_doc, "앱 테마", rect(20., theme_doc_height - 42., 460., 24.), 15., true);
        label(
            &theme_doc,
            "리퀴드 글래스 색조와 강조 색을 고르면 앱 전체와 아이콘에 바로 적용돼요.",
            rect(20., theme_doc_height - 70., 460., 22.),
            12.,
            false,
        );
        let mut theme_cards = Vec::with_capacity(theme::ThemeId::ALL.len());
        for (index, id) in theme::ThemeId::ALL.into_iter().enumerate() {
            let y = theme_doc_height - 80. - (index as f64 + 1.) * card_step + 12.;
            let card = view(rect(20., y, 460., card_h));
            let layer = theme::layer(&card);
            let _: () = msg_send![&layer, setCornerRadius: 18.0f64];
            let _: () = msg_send![&layer, setCornerCurve: &*NSString::from_str("continuous")];
            let _: () = msg_send![&layer, setBackgroundColor: &*NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.56).CGColor()];
            theme_doc.addSubview(&card);

            let swatch_alloc = ThemeSwatch::alloc(mtm()).set_ivars(id);
            let swatch: Retained<ThemeSwatch> = msg_send![super(swatch_alloc), initWithFrame: rect(14., 13., 80., 58.)];
            let _: () = msg_send![&swatch, setAccessibilityElement: false];
            card.addSubview(&swatch);

            let title = label(&card, id.title(), rect(108., 44., 296., 22.), 14., true);
            label(&card, id.subtitle(), rect(108., 18., 296., 22.), 12., false);

            let check_image = theme::icon("checkmark", 18.).unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), NSSize::new(18., 18.)));
            let check = NSImageView::imageViewWithImage(&check_image, mtm());
            check.setFrame(rect(420., 31., 22., 22.));
            let _: () = msg_send![&check, setAccessibilityElement: false];
            card.addSubview(&check);

            let hit = NSButton::buttonWithTitle_target_action(
                &NSString::from_str(""),
                Some(&*target),
                Some(sel!(aiSettingsAction:)),
                mtm(),
            );
            hit.setBordered(false);
            hit.setTransparent(true);
            hit.setTag(THEME_TAG_BASE + index as isize);
            hit.setFrame(rect(0., 0., 460., card_h));
            let _: () = msg_send![&hit, setAccessibilityLabel: &*NSString::from_str(&format!("{} 테마", id.title()))];
            crate::hand_cursor::install(&hit);
            card.addSubview(&hit);

            theme_cards.push(ThemeCard { id, container: card, check, title, button: hit });
        }
        let helpers = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), scroll.frame());
        helpers.setHasVerticalScroller(true);
        helpers.setAutohidesScrollers(true);
        helpers.setDrawsBackground(false);
        root.addSubview(&helpers);
        crate::scrollbar::style(&helpers);
        helpers.setHidden(true);
        let advanced = view(rect(0., 0., 500., HELPER_DOCUMENT_HEIGHT));
        helpers.setDocumentView(Some(&advanced));
        let stages_top = STAGES_BOTTOM + STAGE_STEP * STAGES.len() as f64;
        let presets = settings_card(&advanced, rect(20., stages_top + 12., 460., 124.));
        headings.add(&presets, 84., "sparkle", "모델 프리셋");
        let provider = popup(&presets, &target, 4, "추천 프리셋", rect(16., 48., 226., 28.), &["직접 선택", "Codex / Plus", "Codex / Pro", "Claude / Pro", "Claude / Max", "Claude / Ultra"]);
        let load = button(&presets, &target, 7, "모델 목록 불러오기", rect(250., 48., 194., 28.));
        let tiers_status = label(&presets, "모델 목록을 불러오면 직접 고를 수 있어요.", rect(18., 12., 424., 26.), 12., false);

        let models = settings_card(&advanced, rect(20., STAGES_BOTTOM, 460., stages_top - STAGES_BOTTOM));
        let mut stages = Vec::with_capacity(STAGES.len());
        for (index, (_, symbol, title, description)) in STAGES.into_iter().enumerate() {
            let y = (STAGES.len() - index - 1) as f64 * STAGE_STEP;
            if index > 0 {
                let divider = theme::soft_divider(rect(18., y + STAGE_STEP, 424., 1.), false);
                models.addSubview(&divider);
                dividers.push(divider);
            }
            headings.add(&models, y + 84., symbol, title);
            label(&models, description, rect(46., y + 60., 398., 20.), 12., false);
            let popup = popup(&models, &target, 100 + index as isize, title, rect(44., y + 30., 400., 28.), &[]);
            popup.setEnabled(false);
            let note = label(&models, "", rect(46., y + 4., 398., 24.), 11., false);
            stages.push(StageRow { popup, note, models: Vec::new() });
        }
        let speech = settings_card(&advanced, rect(20., 20., 460., SPEECH_CARD_HEIGHT));
        headings.add(&speech, SPEECH_CARD_HEIGHT - 38., "mic", "음성 전사");
        label(&speech, "⌘E로 녹음하고 다시 누르면 OpenAI로 보내 글로 옮겨요.", rect(46., SPEECH_CARD_HEIGHT - 62., 398., 20.), 12., false);
        crate::speech::add_settings(&speech);
        let status = label(&root, "", rect(28., 8., 416., 46.), 11., false);
        let this = Self {
            window, root, _target: target, tabs, tab_selection, active_tab: 0, scroll, helpers,
            theme_scroll, theme_doc_height, theme_heading, theme_cards, document, upper, skill_card, dividers,
            mode, mode_note, distill, distill_note, background, usage, skills, skills_error,
            open_skills, reset, close, provider, load, tiers_status, stages, headings, status,
            status_error: false, settings: Value::Null, tiers: None, pending: None,
            tiers_revision: 0,
        };
        this.render_theme_cards();
        this
    }

    unsafe fn render_theme_cards(&self) {
        let active = theme::current();
        for card in &self.theme_cards {
            let selected = card.id == active;
            let p = card.id.palette();
            let layer = theme::layer(&card.container);
            let fill = if selected {
                NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.84)
            } else {
                NSColor::colorWithSRGBRed_green_blue_alpha(1., 1., 1., 0.50)
            };
            let _: () = msg_send![&layer, setBackgroundColor: &*fill.CGColor()];
            if selected {
                let border = theme::rgb_alpha(p.accent, 0.72);
                let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
                let _: () = msg_send![&layer, setBorderWidth: 1.6f64];
                theme::lift(&card.container, 0.14, 10., 3.);
            } else {
                let border = theme::rgb_alpha(theme::palette().card_border, 0.70);
                let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
                let _: () = msg_send![&layer, setBorderWidth: 0.8f64];
                let _: () = msg_send![&layer, setShadowOpacity: 0.0f32];
            }
            card.check.setHidden(!selected);
            card.check.setContentTintColor(Some(&theme::rgb(p.accent)));
            let title_ink = if selected {
                theme::rgb(p.accent_deep)
            } else {
                theme::soft_selection_ink()
            };
            card.title.setTextColor(Some(&title_ink));
            let _: () = msg_send![
                &card.button,
                setAccessibilityValue: &*NSString::from_str(if selected { "선택됨" } else { "" })
            ];
        }
    }

    unsafe fn apply_theme(&self) {
        theme::apply_window(&self.window);
        theme::canvas(&self.root);
        theme::lift(&self.tab_selection, 0.12, 4., 2.);
        for index in 0..TAB_COUNT {
            theme::segment_button(&self.tabs[index], index == self.active_tab, Some(TAB_ICONS[index]));
        }
        for divider in &self.dividers {
            theme::reapply_soft_divider(divider, false);
        }
        for b in [&self.open_skills, &self.reset, &self.close, &self.load] {
            theme::button(b, false);
        }
        let ink = theme::soft_selection_ink();
        self.theme_heading.setTextColor(Some(&ink));
        for p in [&self.mode, &self.distill, &self.background, &self.provider] {
            p.setContentTintColor(Some(&ink));
        }
        for row in &self.stages {
            row.popup.setContentTintColor(Some(&ink));
        }
        for icon in &self.headings.icons {
            icon.setContentTintColor(Some(&theme::accent()));
        }
        for title in &self.headings.titles {
            title.setTextColor(Some(&ink));
        }
        for count in &self.usage {
            count.setTextColor(Some(&theme::accent_deep()));
        }
        self.render_theme_cards();
        self.root.setNeedsDisplay(true);
    }

    unsafe fn status(&mut self, message: &str, error: bool) {
        self.status_error = error;
        self.status.setStringValue(&NSString::from_str(message));
        let color = if error { NSColor::systemRedColor() } else { NSColor::secondaryLabelColor() };
        self.status.setTextColor(Some(&color));
    }

    unsafe fn fail(&mut self, error: &str) {
        if self.status_error {
            self.status(&format!("{}\n{error}", self.status.stringValue()), true);
        } else {
            self.status(error, true);
        }
    }

    fn provider_id(&self) -> &'static str {
        self.settings["organize_provider"].as_str().and_then(|p| match p { "claude" => Some("claude"), "codex" => Some("codex"), _ => None }).unwrap_or("codex")
    }

    fn mode_id(&self) -> &str {
        self.settings["organize_mode"].as_str().unwrap_or("auto")
    }

    unsafe fn render_settings(&self) {
        let ready = self.settings.is_object();
        select(&self.provider, &PRESETS, Some(self.settings["helper_preset"].as_str().unwrap_or("custom")));
        self.mode.setEnabled(ready);
        self.distill.setEnabled(ready);
        self.background.setEnabled(ready);
        self.load.setEnabled(ready && self.pending.is_none());
        select(&self.mode, &MODES, self.settings["organize_mode"].as_str());
        // Until the first choice the menu names the unset state instead of showing an empty box.
        let unset = ready && self.settings["distill_mode"].is_null();
        let placeholder = self.distill.numberOfItems() as usize > DISTILL.len();
        if unset && !placeholder {
            self.distill.insertItemWithTitle_atIndex(&NSString::from_str("아직 정하지 않음"), 0);
        } else if !unset && placeholder {
            self.distill.removeItemAtIndex(0);
        }
        if unset {
            self.distill.selectItemAtIndex(0);
        } else {
            select(&self.distill, &DISTILL, self.settings["distill_mode"].as_str());
        }
        select(&self.background, &BACKGROUND, self.settings["background"].as_str());
        self.mode_note.setStringValue(&NSString::from_str(if !ready { "" } else {
            match self.mode_id() {
                "fast" => "사용량을 아껴요.",
                "thorough" => "자료를 정밀하게 읽고 개념 간 연결을 한 번 더 확인해요.",
                _ => "자료는 균형 있게 읽고, 개념 비교와 연결은 더 꼼꼼히 해요.",
            }
        }));
        self.distill_note.setStringValue(&NSString::from_str(if !ready { "" } else {
            match self.settings["distill_mode"].as_str() {
                Some("off") => "대화를 자동으로 정리하지 않아요.",
                Some("ask") => "대화를 노트로 정리하기 전에 물어봐요.",
                Some("auto") => "대화에서 중요한 내용만 골라 노트 초안으로 정리해요.",
                _ => "처음 대화를 정리할 때 한 번 물어봐요.",
            }
        }));
    }

    unsafe fn refresh_settings(&mut self) {
        match rpc(json!({"op":"ai.settings.get"})) {
            Ok(result) => {
                self.settings = result["settings"].clone();
                self.background.removeAllItems();
                for (index, title) in ["적게", "보통", "넉넉하게"].iter().enumerate() {
                    let daily = &result["routing"]["background_daily"][BACKGROUND[index]];
                    let title = match daily.as_u64() {
                        Some(n) => format!("{title} (하루 {n}번)"),
                        None => format!("{title}(기준값을 확인해 주세요)"),
                    };
                    self.background.addItemWithTitle(&NSString::from_str(&title));
                }
                let usage = &result["usage"];
                for (field, key) in self.usage.iter().zip(["organize_runs", "organize_calls", "background_calls", "background_today"]) {
                    let count = usage[key].as_u64().unwrap_or(0);
                    field.setStringValue(&NSString::from_str(&format!("{count}회")));
                }
            }
            Err(error) => self.fail(&error),
        }
        self.render_settings();
    }

    unsafe fn layout_skills(&self) {
        let clip = self.scroll.contentView();
        let bounds = clip.bounds();
        let old_height = self.document.frame().size.height;
        let offset = (old_height - bounds.origin.y - bounds.size.height).max(0.);
        let error_height = if self.skills_error.stringValue().is_empty() { 0. } else {
            self.skills_error.cell().map(|cell| cell.cellSizeForBounds(rect(0., 0., 424., 10000.)).height.ceil() + 12.).unwrap_or(40.)
        };
        self.skills_error.setFrame(rect(18., 54., 424., error_height));
        self.skill_card.setFrame(rect(20., 16., 460., 152. + error_height));
        self.upper.setFrame(rect(20., 68. + error_height, 460., 494.));
        let height = 578. + error_height;
        self.document.setFrame(rect(0., 0., 500., height));
        clip.scrollToPoint(NSPoint::new(0., (height - bounds.size.height - offset).max(0.)));
        self.scroll.reflectScrolledClipView(&clip);
    }

    unsafe fn refresh_skills(&mut self) {
        match rpc(json!({"op":"ai.skills.status"})) {
            Ok(result) => {
                let customized: Vec<&str> = result["customized"].as_array().into_iter().flatten()
                    .filter_map(Value::as_str).map(skill_name).collect();
                let summary = if customized.is_empty() {
                    format!("기본 스킬 사용 중 · 버전 {}", result["bundle_version"].as_str().unwrap_or("1"))
                } else {
                    format!("수정한 스킬 · {}", customized.join(", "))
                };
                self.skills.setStringValue(&NSString::from_str(&summary));
                self.reset.setEnabled(result["user_copy"].as_bool() == Some(true));
                let mut errors = Vec::new();
                if let Some(error) = result["routing_error"].as_str().filter(|error| !error.is_empty()) {
                    errors.push(error);
                }
                for skill in result["skills"].as_array().into_iter().flatten() {
                    if let Some(error) = skill["error"].as_str().filter(|error| !error.is_empty()) {
                        errors.push(error);
                    }
                }
                self.skills_error.setStringValue(&NSString::from_str(&errors.join("\n")));
                self.layout_skills();
            }
            Err(error) => self.fail(&error),
        }
    }

    unsafe fn save(&mut self, request: Value) -> bool {
        match rpc(request) {
            Ok(result) => {
                self.settings = result["settings"].clone();
                self.render_settings();
                true
            }
            Err(error) => {
                self.fail(&error);
                self.render_settings();
                self.render_tiers();
                false
            }
        }
    }

    unsafe fn clear_tiers(&mut self) {
        self.tiers_revision = self.tiers_revision.wrapping_add(1);
        self.tiers = None;
        for row in &mut self.stages {
            row.popup.removeAllItems();
            row.popup.setEnabled(false);
            row.note.setStringValue(&NSString::from_str(""));
            row.models.clear();
        }
    }

    unsafe fn load_tiers(&mut self) {
        if self.pending.is_some() || !self.settings.is_object() { return; }
        let provider = self.provider_id();
        let mode = self.mode_id().to_owned();
        let request = json!({"op":"ai.tiers","provider":provider,"mode":mode});
        let custom = self.settings["helper_preset"].as_str().unwrap_or("custom") == "custom";
        let (tx, rx) = mpsc::channel();
        self.pending = Some(Pending { provider, mode, revision: self.tiers_revision, rx });
        self.load.setEnabled(false);
        self.provider.setEnabled(false);
        for row in &self.stages {
            if self.tiers.is_none() {
                row.popup.removeAllItems();
                row.popup.addItemWithTitle(&NSString::from_str("모델 확인 중…"));
            }
            row.popup.setEnabled(false);
        }
        self.tiers_status.setStringValue(&NSString::from_str("불러오는 중…"));
        std::thread::spawn(move || {
            let result = if custom { rpc(json!({"op":"ai.helper_catalog"})) } else { rpc(request) };
            let _ = tx.send(result);
        });
    }

    unsafe fn render_tiers(&mut self) {
        let Some(result) = self.tiers.as_ref() else { return; };
        let provider = self.provider_id();
        let custom = self.settings["helper_preset"].as_str().unwrap_or("custom") == "custom";
        let thorough = self.mode_id() == "thorough";
        for ((stage, ..), row) in STAGES.iter().zip(self.stages.iter_mut()) {
            row.popup.removeAllItems();
            row.models.clear();
            if !custom {
                let info = &result["stages"][*stage];
                row.popup.addItemWithTitle(&NSString::from_str(&automatic_title(&result["tiers"], info)));
                row.popup.selectItemAtIndex(0);
                row.popup.setEnabled(false);
                row.note.setStringValue(&NSString::from_str(info["note"].as_str().unwrap_or("추천 구성 · 직접 선택에서 변경할 수 있어요")));
                continue;
            }
            row.popup.addItemWithTitle(&NSString::from_str("정리 방식에 맡김"));
            row.models.push((provider.into(), String::new()));
            for model in result["models"].as_array().into_iter().flatten() {
                let (Some(id), Some(p)) = (model["id"].as_str(), model["provider"].as_str()) else { continue; };
                if id.is_empty() { continue; }
                let label = model["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(id);
                row.popup.addItemWithTitle(&NSString::from_str(&format!("{p} / {label}")));
                row.models.push((p.to_owned(), id.to_owned()));
            }
            let saved = &self.settings["helper_models"][*stage];
            let legacy = &self.settings["stage_models"][provider][*stage];
            let chosen_provider = saved["provider"].as_str().unwrap_or(provider);
            let chosen_model = if saved.is_object() { saved["model"].as_str() } else { legacy["model"].as_str() }.unwrap_or("");
            let selected = row.models.iter().position(|(p, m)| p == chosen_provider && m == chosen_model);
            let selected = selected.unwrap_or_else(|| {
                row.popup.addItemWithTitle(&NSString::from_str(&format!("{chosen_provider} / {chosen_model} (미확인)")));
                row.models.push((chosen_provider.into(), chosen_model.into()));
                row.models.len() - 1
            });
            row.popup.selectItemAtIndex(selected as isize);
            row.popup.setEnabled(self.pending.is_none());
            row.note.setStringValue(&NSString::from_str(if *stage == "review" && !thorough {
                "꼼꼼하게 정리할 때 사용해요"
            } else { "" }));
        }
    }

    unsafe fn poll(&mut self) {
        let result = match self.pending.as_ref().map(|pending| pending.rx.try_recv()) {
            Some(Ok(result)) => result,
            Some(Err(TryRecvError::Disconnected)) => Err("모델 목록을 불러오는 작업이 끝나지 못했어요".into()),
            _ => return,
        };
        let pending = self.pending.take().unwrap();
        self.load.setEnabled(self.settings.is_object());
        self.provider.setEnabled(true);
        if pending.provider != self.provider_id() || pending.mode != self.mode_id()
            || pending.revision != self.tiers_revision
        {
            self.clear_tiers();
            self.load_tiers();
            return;
        }
        match result {
            Ok(result) => {
                self.tiers = Some(result);
                let message = if self.settings["helper_preset"].as_str().unwrap_or("custom") == "custom" {
                    if self.tiers.as_ref().is_some_and(|v| v["errors"].as_array().is_some_and(|e| !e.is_empty())) {
                        "조회 가능한 공급자만 표시해요 · 구독 계정 연결을 확인해 주세요"
                    } else { "도우미마다 공급자와 모델을 자유롭게 선택하세요" }
                } else { "요금제별 추천 구성이에요 · 실제 계정의 모델 목록을 사용해요" };
                self.tiers_status.setStringValue(&NSString::from_str(message));
                self.render_tiers();
            }
            Err(error) => {
                self.clear_tiers();
                for row in &self.stages {
                    row.popup.addItemWithTitle(&NSString::from_str("모델 확인 불가"));
                }
                self.tiers_status.setStringValue(&NSString::from_str("모델 목록을 불러오지 못했어요 · 아래 오류를 확인해 주세요"));
                self.fail(&error);
            }
        }
    }

    unsafe fn handle(&mut self, tag: isize, selected: isize) {
        if tag == SKILL_HELP_TAG {
            crate::alert(
                SKILL_HELP_TITLE,
                "스킬은 AI가 작업할 때 따르는 지침이에요. 스킬 폴더에서 원하는 작업의 SKILL.md를 수정하고 저장하면 다음에 그 작업을 할 때부터 적용돼요.\n\n\
                 예를 들어 자료 읽기(extract-material) 지침에 ‘개념 이름에 영어 원어도 함께 적어 줘’라고 추가하면 ‘광합성(photosynthesis)’처럼 정리할 수 있어요.\n\n\
                 기존 정리 결과는 자동으로 바뀌지 않아요. 변경한 지침을 적용하려면 자료를 다시 정리해 주세요.\n\n\
                 ‘기본값으로 되돌리기’를 누르면 수정한 스킬은 별도 폴더에 보관하고 모든 스킬을 기본값으로 되돌려요.",
            );
            return;
        }
        self.status("", false);
        match tag {
            1 => {
                if let Some(mode) = MODES.get(selected as usize) {
                    if self.save(json!({"op":"ai.settings.set","organize_mode":mode})) {
                        let had_tiers = self.tiers.is_some();
                        self.clear_tiers();
                        if had_tiers { self.load_tiers(); }
                    }
                }
            }
            2 => {
                let placeholder = (self.distill.numberOfItems() as usize > DISTILL.len()) as usize;
                if let Some(mode) = (selected as usize).checked_sub(placeholder).and_then(|index| DISTILL.get(index)) {
                    self.save(json!({"op":"ai.settings.set","distill_mode":mode}));
                }
            }
            3 => {
                if let Some(background) = BACKGROUND.get(selected as usize) {
                    self.save(json!({"op":"ai.settings.set","background":background}));
                }
            }
            4 => {
                if let Some(preset) = PRESETS.get(selected as usize) {
                    if self.save(json!({"op":"ai.settings.set","helper_preset":preset})) {
                        self.clear_tiers();
                        self.load_tiers();
                    }
                }
            }
            5 => {
                match rpc(json!({"op":"ai.skills.open"})) {
                    Ok(result) => {
                        if let Some(path) = result["path"].as_str().filter(|path| !path.is_empty()) {
                            let url = NSURL::fileURLWithPath(&NSString::from_str(path));
                            if !NSWorkspace::sharedWorkspace().openURL(&url) {
                                self.fail("스킬 폴더를 열지 못했어요");
                            }
                        } else { self.fail("스킬 폴더 경로를 받지 못했어요"); }
                        self.refresh_skills();
                    }
                    Err(error) => self.fail(&error),
                }
            }
            6 => {
                if confirm_action(
                    "모든 스킬을 기본값으로 되돌릴까요?",
                    "다음 작업부터 모든 스킬과 작업 설정(routing.json)에 앱의 기본값을 사용해요. 기존 정리 결과는 그대로 유지돼요.\n\n\
                     수정한 파일은 삭제하지 않고 스킬 폴더와 같은 위치에 ‘skills-이전-날짜-시간’ 폴더로 보관해요.",
                    "기본값으로 되돌리기",
                ) {
                    match rpc(json!({"op":"ai.skills.reset"})) {
                        Ok(result) => {
                            if result["reset"].as_bool() == Some(true) {
                                self.status(&format!("기본값으로 되돌렸어요 · 이전 내용: {}", result["backup"].as_str().unwrap_or("")), false);
                            } else { self.status("이미 기본 방법을 쓰고 있어요", false); }
                            self.refresh_settings();
                            self.refresh_skills();
                            let had_tiers = self.tiers.is_some();
                            self.clear_tiers();
                            if had_tiers { self.load_tiers(); }
                        }
                        Err(error) => self.fail(&error),
                    }
                }
            }
            7 => self.load_tiers(),
            9 | 10 | 12 => {
                let active = TAB_TAGS.iter().position(|&t| t == tag).unwrap_or(0);
                self.active_tab = active;
                theme::position_view(
                    &self.tab_selection,
                    rect(4. + active as f64 * TAB_WIDTH, 4., TAB_WIDTH, 32.),
                    true,
                );
                for index in 0..TAB_COUNT {
                    theme::segment_button(&self.tabs[index], index == active, Some(TAB_ICONS[index]));
                }
                self.scroll.setHidden(active != 0);
                self.helpers.setHidden(active != 1);
                self.theme_scroll.setHidden(active != 2);
                if active == 1 {
                    let clip = self.helpers.contentView();
                    clip.scrollToPoint(NSPoint::new(0., (HELPER_DOCUMENT_HEIGHT - clip.bounds().size.height).max(0.)));
                    self.helpers.reflectScrolledClipView(&clip);
                    if self.tiers.is_none() { self.load_tiers(); }
                } else if active == 2 {
                    let clip = self.theme_scroll.contentView();
                    clip.scrollToPoint(NSPoint::new(0., (self.theme_doc_height - clip.bounds().size.height).max(0.)));
                    self.theme_scroll.reflectScrolledClipView(&clip);
                    self.render_theme_cards();
                }
            }
            11 => {
                NSApplication::sharedApplication(mtm()).stopModal();
            }
            tag if (THEME_TAG_BASE..THEME_TAG_BASE + theme::ThemeId::ALL.len() as isize).contains(&tag) => {
                let index = (tag - THEME_TAG_BASE) as usize;
                if let Some(&id) = theme::ThemeId::ALL.get(index) {
                    if id != theme::current() {
                        theme::save_current(id);
                        self.apply_theme();
                        crate::apply_theme();
                    }
                }
            }
            tag if (100..100 + STAGES.len() as isize).contains(&tag) => {
                let index = (tag - 100) as usize;
                if let Some((provider, model)) = self.stages[index].models.get(selected as usize).cloned() {
                    if self.save(json!({"op":"ai.settings.set","helper_model":{
                        "provider":provider,"stage":STAGES[index].0,"model":model,"effort":"",
                    }})) { self.load_tiers(); }
                }
            }
            _ => (),
        }
    }
}

fn settings_origin(parent: NSRect, size: NSSize, visible: Option<NSRect>) -> NSPoint {
    let mut x = parent.origin.x + (parent.size.width - size.width) / 2.;
    let mut y = parent.origin.y + (parent.size.height - size.height) / 2.;
    if let Some(screen) = visible {
        let right = screen.origin.x + screen.size.width;
        let top = screen.origin.y + screen.size.height;
        x = x.min(right - size.width).max(screen.origin.x);
        y = y.max(screen.origin.y).min(top - size.height);
    }
    NSPoint::new(x, y)
}

#[test]
fn settings_follow_parent_on_another_display_and_stay_visible() {
    let screen = Some(rect(-1440., 30., 1440., 840.));
    let size = NSSize::new(560., 700.);
    assert_eq!(
        settings_origin(rect(-1300., 60., 1000., 800.), size, screen),
        NSPoint::new(-1080., 110.)
    );
    assert_eq!(
        settings_origin(rect(-760., 200., 1200., 800.), size, screen),
        NSPoint::new(-560., 170.)
    );
}

pub unsafe fn open(parent: &NSWindow) {
    STATE.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else { return; };
        let created = state.is_none();
        let settings = state.get_or_insert_with(|| SettingsWindow::new());
        settings.status("", false);
        settings.apply_theme();
        settings.refresh_settings();
        settings.refresh_skills();
        if created {
            select(&settings.provider, &PRESETS, Some(settings.settings["helper_preset"].as_str().unwrap_or("custom")));
            let clip = settings.scroll.contentView();
            clip.scrollToPoint(NSPoint::new(0., (settings.document.frame().size.height - clip.bounds().size.height).max(0.)));
            settings.scroll.reflectScrolledClipView(&clip);
        } else if settings.tiers.is_some() {
            settings.clear_tiers();
            settings.load_tiers();
        }

    });
    let window = STATE.with(|state| state.borrow().as_ref().unwrap().window.clone());
    let target = STATE.with(|state| state.borrow().as_ref().unwrap()._target.clone());
    let timer: Retained<NSTimer> = msg_send![NSTimer::class(), timerWithTimeInterval: 0.1f64, target: &*target, selector: sel!(settingsTick:), userInfo: std::ptr::null::<AnyObject>(), repeats: true];
    NSRunLoop::mainRunLoop().addTimer_forMode(&timer, objc2_app_kit::NSModalPanelRunLoopMode);
    let visible = parent.screen().map(|screen| screen.visibleFrame());
    window.setFrameOrigin(settings_origin(parent.frame(), window.frame().size, visible));
    window.makeKeyAndOrderFront(None);
    NSApplication::sharedApplication(mtm()).runModalForWindow(&window);
    timer.invalidate();
    crate::speech::STSpeechCloseSettings();
    window.orderOut(None);
}

pub unsafe fn tick() {
    STATE.with(|state| {
        let Ok(mut state) = state.try_borrow_mut() else { return; };
        let Some(settings) = state.as_mut() else { return; };
        let events = EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()));
        for (tag, selected) in events { settings.handle(tag, selected); }
        settings.poll();
    });
}
