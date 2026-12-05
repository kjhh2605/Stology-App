//! A consent card with its own scroll viewport above the conversation.
use super::*;
use crate::{chat_messages::flipped, flow_label, rounded};
use objc2_app_kit::{
    NSBorderType, NSScrollView, NSScrollerStyle, NSTextAlignment, NSWindowOrderingMode,
};
use objc2_foundation::NSPoint;

pub(super) struct Card {
    pub(super) area: NSRect,
    overlay: Retained<NSView>,
    anchor: Retained<NSView>,
    surface: Retained<NSView>,
    footer: Retained<NSView>,
    viewport: Retained<NSScrollView>,
    view: Retained<NSView>,
    copy: Retained<NSView>,
    pub format: Retained<NSPopUpButton>,
    pub supplement: Retained<NSButton>,
    pub guidance: Retained<NSTextView>,
    editor: Retained<NSScrollView>,
    settings: Retained<NSButton>,
    instructions: Retained<NSButton>,
    details: Retained<NSButton>,
    close: Retained<NSButton>,
    again: Retained<NSButton>,
    action: Retained<NSButton>,
    send: Retained<NSButton>,
    pub expanded: bool,
    pub editing_guidance: bool,
    pub showing_details: bool,
}

fn card_width(area: NSRect) -> f64 {
    (area.size.width - 24.).clamp(1., 450.)
}

// The available region starts just above the composer and any attachment chips.
// Keep the card's bottom fixed and leave visible conversation above its local blur.
fn card_frames(area: NSRect, wanted: f64) -> (NSRect, NSRect) {
    let width = card_width(area);
    let side = (area.size.width - width) / 2.;
    let halo = side.clamp(0., 8.);
    let bottom_halo = 4.;
    let exposed = (area.size.height * 0.25).min(72.);
    let height = wanted.min((area.size.height - exposed - halo).max(1.));
    let overlay = rect(
        area.origin.x + side - halo,
        area.origin.y - bottom_halo,
        width + 2. * halo,
        height + bottom_halo + halo,
    );
    (overlay, rect(halo, bottom_halo, width, height))
}

fn scope(preview: &Value) -> String {
    let turns = preview["turn_count"].as_u64().unwrap_or_default();
    let attachments = preview["attachment_count"].as_u64().unwrap_or_default();
    if attachments == 0 {
        format!("현재 대화 전체 {turns}턴")
    } else {
        format!("현재 대화 전체 {turns}턴 · 첨부 {attachments}개의 텍스트")
    }
}

fn route(preview: &Value) -> String {
    let provider = match preview["provider"].as_str().unwrap_or_default() {
        "codex" => "Codex",
        "claude" => "Claude",
        "antigravity" => "Antigravity",
        other => other,
    };
    format!(
        "{provider} · {} · AI 요청 {}회",
        strv(preview, "model"),
        preview["call_count"]
    )
}

unsafe fn disclosure(target: &LearningNoteTarget, label: &str, tag: isize) -> Retained<NSButton> {
    let b = button(target, label, tag);
    b.setBordered(false);
    b.setAlignment(NSTextAlignment::Left);
    b
}

unsafe fn disclosure_title(button: &NSButton, label: &str, expanded: bool) {
    let arrow = if expanded { "▾" } else { "▸" };
    button.setTitle(&NSString::from_str(&format!("{arrow}  {label}")));
    button.setAccessibilityLabel(Some(&NSString::from_str(label)));
    button.setAccessibilityExpanded(expanded);
}

impl Card {
    pub unsafe fn new(target: &LearningNoteTarget, anchor: &Retained<NSView>) -> Self {
        let area = rect(0., 0., 340., 400.);
        let overlay = crate::view(NSRect::ZERO);
        overlay.setHidden(true);
        overlay.setClipsToBounds(true);
        theme::background_blur(&overlay, 3.5);
        let viewport = NSScrollView::initWithFrame(NSScrollView::alloc(mtm()), overlay.bounds());
        viewport.setDrawsBackground(false);
        viewport.setBorderType(NSBorderType::NoBorder);
        viewport.setScrollerStyle(NSScrollerStyle::Overlay);
        viewport.setHasVerticalScroller(true);
        viewport.setAutohidesScrollers(true);
        let surface = flipped();
        rounded(&surface, &NSColor::whiteColor(), 13.);
        if let Some(layer) = surface.layer() {
            let border = NSColor::colorWithSRGBRed_green_blue_alpha(0.83, 0.80, 0.89, 1.);
            let _: () = msg_send![&layer, setBorderColor: &*border.CGColor()];
            let _: () = msg_send![&layer, setBorderWidth: 1.0f64];
            let _: () = msg_send![&layer, setMasksToBounds: true];
        }
        let root = flipped();
        root.setAccessibilityLabel(Some(&NSString::from_str("대화 정리 카드")));
        viewport.setDocumentView(Some(&root));
        overlay.addSubview(&surface);
        surface.addSubview(&viewport);
        let footer = flipped();
        surface.addSubview(&footer);
        let copy = flipped();
        root.addSubview(&copy);
        let format = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm()),
            rect(0., 0., 160., 26.),
            false,
        );
        for label in ["내용에 맞게", "이해 중심", "복습 중심"] {
            format.addItemWithTitle(&NSString::from_str(label));
        }
        format.setAccessibilityLabel(Some(&NSString::from_str("노트 구성")));
        format.setTarget(Some(target));
        format.setAction(Some(sel!(learningNoteAction:)));
        format.setTag(OPTIONS_CHANGED);
        root.addSubview(&format);
        let supplement = button(target, "추가 설명·예시 보충", OPTIONS_CHANGED);
        supplement.setButtonType(NSButtonType::Switch);
        let settings = disclosure(target, "정리 설정", SETTINGS);
        let instructions = disclosure(target, "과목 정리 지침", GUIDANCE);
        let details = disclosure(target, "전송 세부 정보", DETAILS);
        let close = button(target, "취소", CLOSE);
        let again = button(target, "범위 다시 확인", PREPARE);
        let action = button(target, "생성 취소", CANCEL);
        let send = button(target, "초안 만들기", SEND);
        for b in [&supplement, &settings, &instructions, &details] {
            root.addSubview(b);
        }
        for b in [&close, &again, &action, &send] {
            footer.addSubview(b);
        }
        let editor = scrollbar::vertical(rect(0., 0., 220., 70.));
        let guidance = NSTextView::initWithFrame(NSTextView::alloc(mtm()), rect(0., 0., 220., 70.));
        guidance.setRichText(false);
        guidance.setImportsGraphics(false);
        guidance.setAllowsUndo(true);
        guidance.setFont(Some(&font::regular(13.)));
        guidance.setVerticallyResizable(true);
        guidance.setHorizontallyResizable(false);
        guidance.setMinSize(NSSize::new(0., 70.));
        guidance.setMaxSize(NSSize::new(f64::MAX, f64::MAX));
        guidance.setTextContainerInset(NSSize::new(5., 5.));
        if let Some(c) = guidance.textContainer() {
            c.setWidthTracksTextView(true);
        }
        guidance.setAccessibilityLabel(Some(&NSString::from_str("이 과목의 정리 지침")));
        editor.setDocumentView(Some(&guidance));
        root.addSubview(&editor);
        Self {
            area,
            overlay,
            anchor: anchor.clone(),
            surface,
            footer,
            viewport,
            view: root,
            copy,
            format,
            supplement,
            guidance,
            editor,
            settings,
            instructions,
            details,
            close,
            again,
            action,
            send,
            expanded: false,
            editing_guidance: false,
            showing_details: false,
        }
    }
    pub unsafe fn hide(&self) {
        // AppKit may continue compositing a hidden view's background filter.
        self.overlay.removeFromSuperview();
        self.overlay.setHidden(true);
    }
    pub fn collapse(&mut self) {
        self.expanded = false;
        self.editing_guidance = false;
        self.showing_details = false;
    }
    pub unsafe fn load_options(&self, preview: &Value) {
        let index = match preview["format"].as_str() {
            Some("deep") => 1,
            Some("practice") => 2,
            _ => 0,
        };
        self.format.selectItemAtIndex(index);
        self.supplement
            .setState(if preview["supplement"] == true { 1 } else { 0 });
        self.guidance
            .setString(&NSString::from_str(&strv(preview, "guidance")));
        let undo: Option<Retained<AnyObject>> = msg_send![&self.guidance, undoManager];
        if let Some(undo) = undo {
            let _: () = msg_send![&undo, removeAllActions];
        }
    }

    pub unsafe fn present(
        &self,
        preview: Option<&Value>,
        batch: &Value,
        status: &str,
        turns: usize,
        can_prepare: bool,
        pending: Option<&str>,
    ) {
        let width = card_width(self.area);
        let position = if self.overlay.isHidden() {
            NSPoint::new(0., 0.)
        } else {
            self.viewport.contentView().bounds().origin
        };
        let consent = preview.is_some() || pending == Some("distill.conversation.preview");
        let arrange = |inner: f64| {
            let (content, buttons) =
                self.layout(inner, preview, batch, status, turns, can_prepare, pending);
            // Consent always opens at its final size. Long warnings and expanded
            // options scroll inside it while the action stays in the same place.
            let wanted = if consent && !self.expanded {
                if width >= 280. {
                    198.
                } else {
                    270.
                }
            } else {
                content + buttons
            };
            let (overlay, surface) = card_frames(self.area, wanted);
            let height = surface.size.height;
            let footer_height = buttons.min(height - 1.).max(0.);
            self.overlay.setFrame(overlay);
            self.surface.setFrame(surface);
            self.viewport
                .setFrame(rect(0., 0., width, height - footer_height));
            self.view.setFrame(rect(0., 0., inner, content));
            self.footer
                .setFrame(rect(0., height - footer_height, width, footer_height));
        };
        arrange(width);
        let measured = self.viewport.contentSize().width;
        if measured > 0. && (width - measured).abs() > 0.5 {
            arrange(measured);
        }
        self.view.scrollPoint(position);
        if self.overlay.superview().is_none() {
            if let Some(parent) = self.anchor.superview() {
                parent.addSubview_positioned_relativeTo(
                    &self.overlay,
                    NSWindowOrderingMode::Below,
                    Some(&self.anchor),
                );
            }
        }
        self.overlay.setHidden(false);
    }
    /// Measure the live labels at the sidebar width and retain the interactive controls,
    /// including the guidance text view and its selection, across size and state changes.
    unsafe fn layout(
        &self,
        width: f64,
        preview: Option<&Value>,
        batch: &Value,
        status: &str,
        turns: usize,
        can_prepare: bool,
        pending: Option<&str>,
    ) -> (f64, f64) {
        let margin = 14.;
        let inner = (width - 2. * margin).max(48.);
        let mut y = 14.;
        for label in self.copy.subviews().iter() {
            label.removeFromSuperview();
        }
        self.copy.setFrame(rect(0., 0., width, 1.));
        let secondary = NSColor::colorWithSRGBRed_green_blue_alpha(0.34, 0.32, 0.39, 1.);
        let line = |y: &mut f64, text: &str, size: f64, bold: bool, gap: f64| {
            let label = flow_label(&self.copy, text, margin, *y, inner, size, bold, 10000);
            if !bold {
                label.setTextColor(Some(&secondary));
            }
            *y += label.frame().size.height + gap;
            label
        };
        line(&mut y, "이 대화를 학습 노트로", 16., true, 2.);
        line(
            &mut y,
            "자료 › 작성 중 › AI에 초안으로 저장됩니다.",
            11.5,
            false,
            11.,
        );
        let preparing = pending == Some("distill.conversation.preview");
        let consent = preview.is_some() || preparing;
        let blocking = pending.is_some_and(|op| op != "distill.conversation.status");
        if consent {
            let scope_text = preview
                .map(scope)
                .unwrap_or_else(|| format!("현재 대화 전체 {turns}턴"));
            line(&mut y, &scope_text, 13., false, 5.);
            if let Some(p) = preview {
                line(&mut y, &route(p), 12.5, true, 2.);
            } else {
                let placeholder = crate::view(rect(margin + 2., y + 4., inner.min(148.), 8.));
                rounded(&placeholder, &theme::color(0.89, 0.88, 0.92, 1.), 4.);
                self.copy.addSubview(&placeholder);
                y += 19.;
            }
            line(
                &mut y,
                "구독 사용량 또는 API 비용이 발생할 수 있어요.",
                11.5,
                false,
                7.,
            );
        }
        if let Some(p) = preview {
            for warning in p["warnings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let label = line(&mut y, warning, 12., false, 5.);
                label.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(
                    0.48, 0.30, 0.04, 1.,
                )));
            }
        }
        if !status.is_empty() {
            line(&mut y, status, 12., false, 6.);
        }
        let has_preview = preview.is_some();
        let options = has_preview && self.expanded;
        let edit = options && self.editing_guidance;
        let enabled = can_prepare && !blocking;
        self.settings.setHidden(!consent);
        self.settings.setEnabled(has_preview && !blocking);
        self.format.setHidden(!options);
        self.supplement.setHidden(!options);
        self.instructions.setHidden(!options);
        self.details.setHidden(!options);
        self.editor.setHidden(!edit);
        if consent {
            let divider = crate::view(rect(margin, y, inner, 1.));
            rounded(&divider, &NSColor::separatorColor(), 0.);
            self.copy.addSubview(&divider);
            y += 5.;
            let selected = self
                .format
                .titleOfSelectedItem()
                .map(|s| s.to_string())
                .unwrap_or_default();
            let extra = if self.supplement.state() == 1 {
                " · 보충 켬"
            } else {
                ""
            };
            disclosure_title(
                &self.settings,
                &if has_preview {
                    format!("정리 설정 · {selected}{extra}")
                } else {
                    "정리 설정".into()
                },
                self.expanded,
            );
            self.settings.setFrame(rect(margin, y, inner, 25.));
            y += 27.;
        }
        if options {
            self.format.setFrame(rect(margin, y, inner.min(190.), 26.));
            self.format.setEnabled(enabled);
            y += 30.;
            self.supplement.setFrame(rect(margin, y, inner, 22.));
            self.supplement.setEnabled(enabled);
            y += 25.;
            if self.supplement.state() == 1 {
                line(
                    &mut y,
                    "보충한 내용은 노트에서 대화 내용과 구분합니다.",
                    11.5,
                    false,
                    4.,
                );
            }
            disclosure_title(&self.instructions, "과목 정리 지침", self.editing_guidance);
            self.instructions.setFrame(rect(margin, y, inner, 23.));
            y += 25.;
            if edit {
                line(
                    &mut y,
                    "이 과목의 다른 정리에도 함께 사용할 지침",
                    11.5,
                    false,
                    4.,
                );
                self.editor.setFrame(rect(margin, y, inner, 70.));
                self.guidance.setFrameSize(NSSize::new(
                    self.editor.contentSize().width,
                    self.guidance.frame().size.height.max(70.),
                ));
                self.guidance.setEditable(enabled);
                y += 76.;
            }
            disclosure_title(&self.details, "전송 세부 정보", self.showing_details);
            self.details.setFrame(rect(margin, y, inner, 23.));
            y += 25.;
            if let Some(p) = preview.filter(|_| self.showing_details) {
                line(&mut y,"현재 대화와 직접 붙인 텍스트만 보냅니다. 다른 노트와 보내지 않은 입력은 제외됩니다.",11.5,false,3.);
                line(
                    &mut y,
                    &format!(
                        "대화 {}구간 · 추론 수준 {}",
                        p["chunk_count"],
                        strv(p, "effort")
                    ),
                    11.5,
                    false,
                    4.,
                );
            }
        }
        self.copy.setFrame(rect(0., 0., width, y));
        let content_height = y;
        let mut y = 4.;
        self.close.setTitle(&NSString::from_str(if consent {
            "취소"
        } else {
            "닫기"
        }));
        let active_job = active(batch);
        let retry = !consent && retryable(batch);
        let prepare = !has_preview && !active_job && !blocking;
        self.action.setHidden(!active_job && !retry);
        self.action.setTag(if retry { RETRY } else { CANCEL });
        self.action.setTitle(&NSString::from_str(if retry {
            "같은 계획으로 재시도"
        } else {
            "생성 취소"
        }));
        self.action.setEnabled(!blocking && (!retry || can_prepare));
        self.again.setHidden(!prepare);
        self.again.setEnabled(enabled);
        self.send.setHidden(!consent);
        self.send.setEnabled(has_preview && enabled && !active_job);
        let buttons: Vec<_> = [&self.close, &self.again, &self.action, &self.send]
            .into_iter()
            .filter(|button| !button.isHidden())
            .map(|button| {
                (
                    button,
                    (button.intrinsicContentSize().width.ceil() + 10.).min(inner),
                )
            })
            .collect();
        let gap = 6.;
        let total = buttons.iter().map(|(_, width)| width).sum::<f64>()
            + gap * buttons.len().saturating_sub(1) as f64;
        if total <= inner {
            let mut x = width - margin - total;
            for (button, w) in buttons {
                button.setFrame(rect(x, y, w, 30.));
                x += w + gap;
            }
            y += 30.;
        } else {
            for (button, _) in buttons {
                button.setFrame(rect(margin, y, inner, 30.));
                y += 30. + gap;
            }
            y -= gap;
        }
        (content_height, y + 10.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn card_and_blur_stay_anchored_above_the_composer() {
        for width in [220., 340., 640.] {
            for available in [120., 400., 780.] {
                let area = rect(0., 144., width, available);
                for wanted in [198., 270., 620.] {
                    let (blur, card) = card_frames(area, wanted);
                    assert_eq!(blur.origin.y + card.origin.y, area.origin.y);
                    assert_eq!(
                        blur.origin.x + card.origin.x,
                        (width - card.size.width) / 2.
                    );
                    assert!(blur.origin.x >= 0. && blur.origin.x + blur.size.width <= width);
                    assert_eq!(blur.size.height - card.size.height, 12.);
                    let clear_height =
                        area.origin.y + available - (blur.origin.y + blur.size.height);
                    assert!(clear_height >= (available / 4.).min(72.));
                }
            }
        }
    }

    #[test]
    fn consent_copy_uses_the_preview_and_omits_empty_attachments() {
        let mut p = json!({"turn_count":8,"attachment_count":0,"provider":"claude","model":"chosen-model","call_count":4});
        assert_eq!(scope(&p), "현재 대화 전체 8턴");
        assert_eq!(route(&p), "Claude · chosen-model · AI 요청 4회");
        p["attachment_count"] = json!(2);
        assert_eq!(scope(&p), "현재 대화 전체 8턴 · 첨부 2개의 텍스트");
    }
}
