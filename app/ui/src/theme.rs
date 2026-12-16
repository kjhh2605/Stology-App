//! Native macOS glass chrome; the document itself remains an opaque surface.
//!
//! macOS 26's NSGlassEffectView embeds controls through contentView. Older
//! systems fall back to NSVisualEffectView; no browser or shader runtime is used.
#![allow(dead_code)]
use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
    AnyThread, ClassType, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::*;
use objc2_foundation::{
    NSArray, NSData, NSMutableAttributedString, NSNumber, NSPoint, NSRange, NSRect, NSSize, NSString,
};

#[path = "palette.rs"]
mod palette;
#[allow(unused_imports)]
pub use palette::{
    current, load_saved, palette, rgb, rgb_alpha, rgba, save_current, set_current, Palette, Rgb,
    Rgba, ThemeId, AMBER, BLUE, GRAY, GREEN, LAVENDER, ROSE,
};

fn mtm() -> MainThreadMarker {
    MainThreadMarker::new().expect("theme requires main thread")
}
pub(crate) fn color(r: f64, g: f64, b: f64, a: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
}
pub fn accent() -> Retained<NSColor> { rgb(palette().accent) }
pub fn accent_alpha(a: f64) -> Retained<NSColor> { rgb_alpha(palette().accent, a) }
pub fn accent_deep() -> Retained<NSColor> { rgb(palette().accent_deep) }
pub fn accent_vivid() -> Retained<NSColor> { rgb(palette().accent_vivid) }
pub fn accent_glow(a: f64) -> Retained<NSColor> { rgb_alpha(palette().accent_glow, a) }
pub fn accent_medium(a: f64) -> Retained<NSColor> { rgb_alpha(palette().accent_medium, a) }
pub fn accent_muted() -> Retained<NSColor> { rgb(palette().accent_muted) }
pub fn ink_editor() -> Retained<NSColor> { rgb(palette().ink_editor) }
pub fn ink_primary() -> Retained<NSColor> { rgb(palette().ink_primary) }
pub fn ink_row() -> Retained<NSColor> { rgb(palette().ink_row) }
pub fn ink_secondary() -> Retained<NSColor> { rgb(palette().ink_secondary) }
pub fn ink_secondary_alpha(a: f64) -> Retained<NSColor> { rgb_alpha(palette().ink_secondary, a) }
pub fn ink_muted() -> Retained<NSColor> { rgb(palette().ink_muted) }
pub fn ink_muted_alpha(a: f64) -> Retained<NSColor> { rgb_alpha(palette().ink_muted, a) }
pub fn hairline() -> Retained<NSColor> { rgb(palette().hairline) }
pub fn card_border() -> Retained<NSColor> { rgb(palette().card_border) }
pub fn card_soft_bg() -> Retained<NSColor> { rgb(palette().card_soft_bg) }
pub fn chip_soft_bg() -> Retained<NSColor> { rgb(palette().chip_soft_bg) }
pub fn placeholder_fill() -> Retained<NSColor> { rgb(palette().placeholder_fill) }
pub fn editor_code_bg() -> Retained<NSColor> { rgb(palette().editor_code_bg) }
pub fn editor_quote_bar() -> Retained<NSColor> { rgb(palette().editor_quote_bar) }
pub fn table_cell_bg(header: bool, selected: bool) -> Retained<NSColor> {
    let p = palette();
    rgb(if selected {
        p.table_cell_selected
    } else if header {
        p.table_cell_header
    } else {
        p.table_cell_body
    })
}
pub fn browser_bar_bg() -> Retained<NSColor> { rgb(palette().browser_bar_bg) }
pub fn browser_hover_bg() -> Retained<NSColor> { rgb(palette().browser_hover_bg) }
pub fn document_border_color() -> Retained<NSColor> { rgba(palette().document_border) }
pub fn shadow_ink(a: f64) -> Retained<NSColor> { rgb_alpha(palette().shadow_ink, a) }
pub fn lift_shadow_ink() -> Retained<NSColor> { rgb(palette().lift_shadow_ink) }
pub unsafe fn layer(view: &NSView) -> Retained<AnyObject> {
    view.setWantsLayer(true);
    msg_send![view, layer]
}
/// Blur only the layers behind this surface, preserving its foreground controls.
pub unsafe fn background_blur(surface: &NSView, radius: f64) {
    surface.setWantsLayer(true);
    surface.setLayerUsesCoreImageFilters(true);
    if let Some(class) = AnyClass::get(c"CIFilter") {
        let blur: Option<Retained<AnyObject>> = msg_send![class, filterWithName: &*NSString::from_str("CIGaussianBlur")];
        if let Some(blur) = blur {
            let _: () = msg_send![&blur, setDefaults];
            let _: () = msg_send![&blur, setValue: &*NSNumber::new_f64(radius), forKey: &*NSString::from_str("inputRadius")];
            let _: () = msg_send![surface, setBackgroundFilters: &*NSArray::from_slice(&[&*blur])];
        }
    }
}
/// Replaces the view's tracking areas with one that follows its visible bounds.
pub unsafe fn track_bounds(view: &NSView, options: NSTrackingAreaOptions) {
    for area in view.trackingAreas().iter() { view.removeTrackingArea(&area); }
    let area = NSTrackingArea::initWithRect_options_owner_userInfo(
        NSTrackingArea::alloc(), view.bounds(),
        options | NSTrackingAreaOptions::InVisibleRect, Some(view), None);
    view.addTrackingArea(&area);
}
unsafe fn shadow(view: &NSView, opacity: f32, radius: f64) {
    let l = layer(view);
    let ink = rgb(palette().shadow_ink);
    let _: () = msg_send![&l,setShadowColor:&*ink.CGColor()];
    let _: () = msg_send![&l,setShadowOpacity:opacity];
    let _: () = msg_send![&l,setShadowRadius:radius];
    let _: () = msg_send![&l,setShadowOffset:NSSize::new(0.,-5.)];
    let _: () = msg_send![&l,setMasksToBounds:false];
}

/// Return the native glass shell and the plain content view to populate.
/// Position/resize the shell in its parent. The content view is sized to bounds.
pub unsafe fn panel(frame: NSRect) -> (Retained<NSView>, Retained<NSView>) {
    let inner = NSView::initWithFrame(
        NSView::alloc(mtm()),
        NSRect::new(NSPoint::new(0., 0.), frame.size),
    );
    inner.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let p = palette();
    // 뒤 배경과 무관하게 테마 색조로 고정하기 위한 반투명 바탕(유리·구형 fallback 공통).
    let base = rgba(p.panel_base);
    let _: () = msg_send![&layer(&inner),setBackgroundColor:&*base.CGColor()];
    let outer: Retained<NSView> = if let Some(class) = AnyClass::get(c"NSGlassEffectView") {
        let allocated: Allocated<NSView> = msg_send![class, alloc];
        let shell: Retained<NSView> = msg_send![allocated,initWithFrame:frame];
        let _: () = msg_send![&shell,setContentView:&*inner];
        let _: () = msg_send![&shell,setCornerRadius:22.0f64];
        let _: () = msg_send![&shell,setStyle:0isize];
        let tint = rgba(p.panel_tint);
        let _: () = msg_send![&shell,setTintColor:&*tint];
        shell
    } else {
        let shell = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm()), frame);
        shell.setMaterial(NSVisualEffectMaterial::Sidebar);
        shell.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
        shell.setState(NSVisualEffectState::Active);
        shell.addSubview(&inner);
        shell.into_super()
    };
    glass_panel(&outer);
    (outer, inner)
}

/// Re-apply the active theme's glass tint, inner wash, and drop shadow to an existing panel.
pub unsafe fn reapply_panel(shell: &NSView, inner: &NSView) {
    let p = palette();
    let base = rgba(p.panel_base);
    let _: () = msg_send![&layer(inner), setBackgroundColor: &*base.CGColor()];
    let responds: bool = msg_send![shell, respondsToSelector: objc2::sel!(setTintColor:)];
    if responds {
        let tint = rgba(p.panel_tint);
        let _: () = msg_send![shell, setTintColor: &*tint];
    }
    glass_panel(shell);
}

/// Keep a manually laid-out body below the full-size native contentView.
/// NSGlassEffectView resets contentView to its bounds during deferred layout;
/// shortening that view directly makes resize deltas accumulate in its children.
pub unsafe fn panel_with_body(frame: NSRect, header_height: f64)
    -> (Retained<NSView>, Retained<NSView>, Retained<NSView>) {
    let (shell, content) = panel(frame);
    let body = NSView::initWithFrame(NSView::alloc(mtm()), NSRect::new(
        NSPoint::new(0., 0.), NSSize::new(frame.size.width, frame.size.height - header_height)));
    content.addSubview(&body);
    (shell, content, body)
}

/// A quiet backdrop makes the native glass edges and refraction visible.
/// Safe to call again on theme switch: updates the existing gradient layer in place.
pub unsafe fn canvas(view: &NSView) {
    let p = palette();
    let l = layer(view);
    let background = rgb(p.canvas_bg);
    let _: () = msg_send![&l,setBackgroundColor:&*background.CGColor()];
    let first = rgb(p.canvas_gradient[0]);
    let middle = rgb(p.canvas_gradient[1]);
    let last = rgb(p.canvas_gradient[2]);
    let array = cg_array(&[first, middle, last]);
    let name = NSString::from_str("StologyCanvasGradient");
    let sublayers: Option<Retained<NSArray<AnyObject>>> = msg_send![&l, sublayers];
    if let Some(sublayers) = sublayers {
        for sub in sublayers.iter() {
            let sub_name: Option<Retained<NSString>> = msg_send![&sub, name];
            if sub_name.as_deref().is_some_and(|n| *n == *name) {
                let _: () = msg_send![&sub, setColors: &*array];
                return;
            }
        }
    }
    if let Some(class) = AnyClass::get(c"CAGradientLayer") {
        let gradient: Retained<AnyObject> = msg_send![class, layer];
        let _: () = msg_send![&gradient,setColors:&*array];
        let _: () = msg_send![&gradient,setFrame:view.bounds()];
        let _: () = msg_send![&gradient,setAutoresizingMask:18u32];
        let _: () = msg_send![&gradient,setStartPoint:NSPoint::new(0.,1.)];
        let _: () = msg_send![&gradient,setEndPoint:NSPoint::new(1.,0.)];
        let _: () = msg_send![&gradient,setName:&*name];
        let _: () = msg_send![&l,insertSublayer:&*gradient, atIndex:0u32];
    }
}

pub unsafe fn glass_panel(view: &NSView) {
    let l = layer(view);
    let _: () = msg_send![&l,setCornerRadius:22.0f64];
    let _: () = msg_send![&l,setCornerCurve:&*NSString::from_str("continuous")];
    // NSGlassEffectView supplies its own refractive edge. The hairline and soft
    // external shadow also provide a clean fallback on pre-26 AppKit.
    // 흰 가장자리 선은 두지 않는다. 구형 AppKit fallback에서는 그림자만으로 경계를 구분한다.
    let _: () = msg_send![&l,setBorderWidth:0.0f64];
    shadow(view, 0.075, 18.);
}

pub unsafe fn document(view: &NSView) {
    let l = layer(view);
    let paper = NSColor::whiteColor();
    let border = rgba(palette().document_border);
    let _: () = msg_send![&l,setBackgroundColor:&*paper.CGColor()];
    let _: () = msg_send![&l,setCornerRadius:22.0f64];
    let _: () = msg_send![&l,setCornerCurve:&*NSString::from_str("continuous")];
    let _: () = msg_send![&l,setBorderColor:&*border.CGColor()];
    let _: () = msg_send![&l,setBorderWidth:0.65f64];
    shadow(view, 0.065, 20.);
}

/// A stable rounded shadow silhouette must not depend on transient rectangular
/// backing layers while AppKit resizes the glass/document during a sidebar slide.
pub unsafe fn sync_surface_shadow(view: &NSView) {
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(view.bounds(), 22., 22.).CGPath();
    let l = layer(view);
    // The sidebar already drives its own 60Hz geometry; don't animate shadowPath
    // independently or it can lag behind the rounded surface.
    if let Some(transaction) = AnyClass::get(c"CATransaction") {
        let _: () = msg_send![transaction, begin];
        let _: () = msg_send![transaction, setDisableActions:true];
        let _: () = msg_send![&l, setShadowPath:&*path];
        let _: () = msg_send![transaction, commit];
    } else {
        let _: () = msg_send![&l, setShadowPath:&*path];
    }
}

/// Native glass buttons keep platform hover/press/focus and accessibility.
/// Apply before a caller intentionally makes a list-row button borderless.
pub unsafe fn button(button: &NSButton, primary: bool) {
    button.setBezelStyle(if AnyClass::get(c"NSGlassEffectView").is_some() {
        NSBezelStyle::Glass
    } else {
        NSBezelStyle::Push
    });
    button.setControlSize(NSControlSize::Regular);
    button.setFont(Some(&crate::font::weighted(
        12.,
        if primary { 0.4 } else { 0.18 },
    )));
    button.setBordered(true);
    button.setShowsBorderOnlyWhileMouseInside(false);
    if primary {
        let brand = accent();
        button.setBezelColor(Some(&brand));
        button.setContentTintColor(Some(&NSColor::whiteColor()));
        let title = NSMutableAttributedString::initWithString(
            NSMutableAttributedString::alloc(),
            &button.title(),
        );
        let range = NSRange::new(0, title.length());
        title.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::whiteColor(),
            range,
        );
        title.addAttribute_value_range(
            NSFontAttributeName,
            &crate::font::weighted(12., 0.4),
            range,
        );
        button.setAttributedTitle(&title);
    } else {
        button.setBezelColor(None);
        button.setContentTintColor(Some(&rgb(palette().ink_button)));
    }
}

/// 사이드바 아이콘 이름 → SF Symbols. 시스템 내장 기호라 별도 에셋이 없고,
/// Apple 플랫폼 앱 안에서 쓰는 용도로 허용된다. 앱 아이콘·로고에는 쓰지 않는다.
fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "archive" => "archivebox",
        "note-plus" => "square.and.pencil",
        "folder" => "folder",
        "map" => "map",
        "folder-open" => "folder.fill",
        "folder-plus" => "folder.badge.plus",
        "file-pdf" => "doc.richtext",
        "file-slides" => "rectangle.on.rectangle",
        "file-image" => "photo",
        "doc" => "doc.text",
        "file" => "doc.richtext",
        "pencil" => "pencil",
        "tag" => "tag",
        "trash" => "trash",
        "network" => "point.3.connected.trianglepath.dotted",
        "import" => "square.and.arrow.down",
        "review-document" => "doc.text.magnifyingglass",
        "markup" => "pencil.tip",
        "convert-document" => "doc.badge.arrow.up",
        "sparkle" => "sparkles",
        "mic" => "mic",
        "phone" => "iphone",
        "fit" => "arrow.up.left.and.arrow.down.right",
        "focus" => "scope",
        "zoom-in" => "plus.magnifyingglass",
        "zoom-out" => "minus.magnifyingglass",
        "rotate" => "arrow.clockwise",
        "deselect" => "xmark.circle",
        "list" => "list.bullet",
        "stop" => "stop.circle",
        "link" => "link",
        "book" => "book.closed",
        "briefcase" => "briefcase",
        "briefcase-fill" => "briefcase.fill",
        "book-fill" => "book.closed.fill",
        "tray" => "tray",
        "tray-fill" => "tray.fill",
        "books-plus" => "plus",
        "key" => "person.crop.circle.badge.checkmark",
        "settings" => "gearshape",
        "palette" => "paintpalette",
        "checkmark" => "checkmark.circle.fill",
        "plus" => "plus.circle",
        "arrow-down" => "arrow.down",
        _ => return None,
    })
}

pub fn indigo() -> Retained<NSColor> {
    accent()
}

/// 사이드바 기호를 만든다. 색은 버튼 contentTint 또는 이미지 뷰 tint로 준다.
pub unsafe fn icon(name: &str, size: f64) -> Option<Retained<NSImage>> {
    let template: Option<&[u8]> = match name {
        "note-plus" => Some(include_bytes!("../../assets/note-plus.svg")),
        "broom" => Some(include_bytes!("../../assets/broom.svg")),
        "orb" => Some(include_bytes!("../../assets/graph-bullet.svg")),
        "quote" => Some(include_bytes!("../../assets/quote-opening.svg")),
        _ => None,
    };
    if let Some(bytes) = template {
        let image = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))?;
        if matches!(name, "quote" | "broom" | "note-plus") {
            image.setSize(NSSize::new(size, size));
        }
        image.setTemplate(true);
        return Some(image);
    }
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol(name)?),
        None,
    )?;
    let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, 0.0);
    image.imageWithSymbolConfiguration(&config)
}

/// 배지 달린 SF Symbol을 두 색으로 칠한다. 팔레트 순서는 [배지, 본체]다.
pub unsafe fn palette_icon(
    symbol: &str,
    size: f64,
    badge: &NSColor,
    body: &NSColor,
) -> Option<Retained<NSImage>> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        None,
    )?;
    let sized = NSImageSymbolConfiguration::configurationWithPointSize_weight(size, 0.0);
    let colors = NSArray::from_slice(&[badge, body]);
    let palette: Retained<NSImageSymbolConfiguration> = msg_send![
        NSImageSymbolConfiguration::class(),
        configurationWithPaletteColors: &*colors
    ];
    let config: Retained<NSImageSymbolConfiguration> =
        msg_send![&sized, configurationByApplyingConfiguration: &*palette];
    image.imageWithSymbolConfiguration(&config)
}

/// 섹션 제목 옆 장식 아이콘(인디고). 접근성 요소에서 제외한다.
pub unsafe fn icon_view(name: &str, frame: NSRect) -> Option<Retained<NSImageView>> {
    let image = icon(name, (frame.size.height * 0.62).round())?;
    let v = NSImageView::imageViewWithImage(&image, mtm());
    v.setFrame(frame);
    v.setContentTintColor(Some(&indigo()));
    let _: () = msg_send![&v, setAccessibilityElement: false];
    Some(v)
}

/// Filetype shape and a readable dark accent are shared by icon and extension badge.
pub fn file_type_symbol(extension: &str) -> &'static str {
    match extension.to_ascii_uppercase().as_str() {
        "MD" => "doc",
        "PDF" => "file-pdf",
        "PPT" | "PPTX" => "file-slides",
        "PNG" | "JPG" | "JPEG" | "HEIC" | "GIF" | "WEBP" | "TIFF" | "BMP" => "file-image",
        _ => "file",
    }
}
pub fn file_type_tint(extension: &str) -> Retained<NSColor> {
    match file_type_symbol(extension) {
        "file-pdf" => color(0.66, 0.20, 0.24, 1.),
        "file-slides" => color(0.62, 0.30, 0.09, 1.),
        "file-image" => color(0.10, 0.42, 0.42, 1.),
        _ => ink_secondary(),
    }
}
pub const FILE_TYPE_BADGE_WIDTH: f64 = 44.;
pub const FILE_TYPE_BADGE_HEIGHT: f64 = 18.;
pub unsafe fn file_type_badge(extension: &str, frame: NSRect) -> Retained<NSTextField> {
    let badge = NSTextField::labelWithString(&NSString::from_str(extension), mtm());
    badge.setFrame(frame);
    let font = crate::font::weighted(10., 0.3);
    let tint = file_type_tint(extension);
    let title = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(extension),
    );
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    title.addAttribute_value_range(NSForegroundColorAttributeName, &tint, range);
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setAlignment(NSTextAlignment::Center);
    title.addAttribute_value_range(NSParagraphStyleAttributeName, &paragraph, range);
    // NSTextField's label baseline sits high inside this 18pt badge.
    title.addAttribute_value_range(NSBaselineOffsetAttributeName, &NSNumber::numberWithDouble(-2.5), range);
    badge.setAttributedStringValue(&title);
    badge.setAlignment(NSTextAlignment::Center);
    badge.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    badge.setSelectable(false);
    let l = layer(&badge);
    let background = file_type_tint(extension).colorWithAlphaComponent(0.10);
    let _: () = msg_send![&l, setBackgroundColor: &*background.CGColor()];
    let _: () = msg_send![&l, setCornerRadius: 5.0f64];
    // Full extension is already part of the cell's accessibility name.
    let _: () = msg_send![&badge, setAccessibilityElement: false];
    badge
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glass {
    /// 투명한 유리 캡슐
    Clear,
    /// 선택된 항목: 인디고가 옅게 비치는 유리
    Selected,
    /// 주요 동작: 인디고로 물든 유리(iOS glassProminent)
    Primary,
}

/// iOS/macOS 26 Liquid Glass 캡슐. NSGlassEffectView가 없으면 반투명 재질로 대체한다.
/// 돌려준 셸을 parent에 넣고, 두 번째 값(내용 뷰)에 버튼을 넣는다.
pub unsafe fn glass_shell(frame: NSRect, kind: Glass) -> (Retained<NSView>, Retained<NSView>) {
    let bounds = NSRect::new(NSPoint::new(0., 0.), frame.size);
    let inner = NSView::initWithFrame(NSView::alloc(mtm()), bounds);
    inner.setAutoresizingMask(
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    let radius = (frame.size.height / 2.).min(12.);
    let p = palette();
    let tint = match kind {
        // 패널 유리 위에서 회색으로 가라앉지 않도록 흰빛을 조금 섞는다.
        Glass::Clear => Some(color(1., 1., 1., 0.16)),
        Glass::Selected => Some(rgba(p.glass_selected_tint)),
        Glass::Primary => Some(rgba(p.glass_primary_tint)),
    };
    if let Some(class) = AnyClass::get(c"NSGlassEffectView") {
        let allocated: Allocated<NSView> = msg_send![class, alloc];
        let shell: Retained<NSView> = msg_send![allocated, initWithFrame: frame];
        let _: () = msg_send![&shell, setContentView: &*inner];
        let _: () = msg_send![&shell, setCornerRadius: radius];
        // 0 = regular: 뒤 배경이 은은하게 비치는 기본 유리
        let _: () = msg_send![&shell, setStyle: 0isize];
        if let Some(t) = &tint {
            let _: () = msg_send![&shell, setTintColor: &**t];
        }
        return (shell, inner);
    }
    let shell = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm()), frame);
    shell.setMaterial(NSVisualEffectMaterial::Popover);
    shell.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
    shell.setState(NSVisualEffectState::Active);
    let l = layer(&shell);
    let _: () = msg_send![&l, setCornerRadius: radius];
    let _: () = msg_send![&l, setMasksToBounds: true];
    let edge = color(1., 1., 1., 0.7);
    let _: () = msg_send![&l, setBorderColor: &*edge.CGColor()];
    let _: () = msg_send![&l, setBorderWidth: 0.6f64];
    if let Some(t) = &tint {
        let il = layer(&inner);
        let _: () = msg_send![&il, setBackgroundColor: &*t.CGColor()];
    }
    shell.addSubview(&inner);
    (shell.into_super(), inner)
}

/// 유리 위에 올라가는 판 없는 버튼의 글꼴·색·아이콘을 맞춘다.
pub unsafe fn glass_button(button: &NSButton, kind: Glass, icon_name: Option<&str>, size: f64) {
    button.setBordered(false);
    let p = palette();
    let ink = match kind {
        Glass::Primary => NSColor::whiteColor(),
        Glass::Selected => rgb(p.accent_deep),
        Glass::Clear => rgb(p.ink_primary),
    };
    let weight = if kind == Glass::Clear { 0.0 } else { 0.3 };
    let font = crate::font::weighted(12.5, weight);
    button.setFont(Some(&font));
    let title = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &button.title(),
    );
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    button.setAttributedTitle(&title);
    // 아이콘은 Clear일 때만 브랜드 인디고, 나머지는 글자색과 맞춘다.
    let tint = if kind == Glass::Clear { indigo() } else { ink };
    button.setContentTintColor(Some(&tint));
    set_icon(button, icon_name, size);
}

fn cg_array(colors: &[Retained<NSColor>]) -> Retained<AnyObject> {
    let cgs: Vec<_> = colors.iter().map(|c| c.CGColor()).collect();
    let ptrs: Vec<*const AnyObject> = cgs
        .iter()
        .map(|c| Retained::as_ptr(c) as *const AnyObject)
        .collect();
    unsafe {
        msg_send![NSArray::<AnyObject>::class(),arrayWithObjects:ptrs.as_ptr(), count:ptrs.len()]
    }
}

/// 판 없는 행 버튼의 제목 글꼴·색.
pub unsafe fn row_title(button: &NSButton, ink: &NSColor, weight: f64) {
    row_title_sized(button, ink, weight, 13.);
}

/// `row_title`과 같되 글자 크기를 정한다.
pub unsafe fn row_title_sized(button: &NSButton, ink: &NSColor, weight: f64, size: f64) {
    let font = crate::font::weighted(size, weight);
    button.setFont(Some(&font));
    let title = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &button.title(),
    );
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSForegroundColorAttributeName, ink, range);
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    button.setAttributedTitle(&title);
}

/// 양끝이 투명하게 사라지고 가운데가 은은하게 빛나는 1pt 구분선.
pub unsafe fn divider(frame: NSRect) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&v);
    if let Some(class) = AnyClass::get(c"CAGradientLayer") {
        let g: Retained<AnyObject> = msg_send![class, layer];
        let base = palette().divider;
        let edge = rgb_alpha(base, 0.);
        let mid = rgb_alpha(base, 0.42);
        let glow = color(1., 1., 1., 0.95);
        let _: () =
            msg_send![&g, setColors: &*cg_array(&[edge.clone(), mid.clone(), glow, mid, edge])];
        let _: () = msg_send![&g, setStartPoint: NSPoint::new(0., 0.5)];
        let _: () = msg_send![&g, setEndPoint: NSPoint::new(1., 0.5)];
        let _: () = msg_send![&g, setFrame: NSRect::new(NSPoint::new(0., 0.), frame.size)];
        let _: () = msg_send![&l, addSublayer: &*g];
    }
    let _: () = msg_send![&v, setAccessibilityElement: false];
    v
}

/// 사이드바용 차분한 1pt 구분선: 가운데 반짝임 없이 고른 강조선이 양끝 약 17%에서만 사라진다.
/// `strong`은 구역 경계(워크스페이스 추가 아래·하단 묶음 위), 아니면 워크스페이스 사이 선.
pub unsafe fn soft_divider(frame: NSRect, strong: bool) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&v);
    if let Some(class) = AnyClass::get(c"CAGradientLayer") {
        let g: Retained<AnyObject> = msg_send![class, layer];
        let colors = soft_divider_colors(strong);
        let _: () = msg_send![&g, setColors: &*cg_array(&colors)];
        let _: () = msg_send![&g, setStartPoint: NSPoint::new(0., 0.5)];
        let _: () = msg_send![&g, setEndPoint: NSPoint::new(1., 0.5)];
        let _: () = msg_send![&g, setFrame: NSRect::new(NSPoint::new(0., 0.), frame.size)];
        // Follow sidebar width changes, including shrink-to-hide and restore.
        let _: () = msg_send![&g, setAutoresizingMask:18u32];
        let _: () = msg_send![&l, addSublayer: &*g];
    }
    let _: () = msg_send![&v, setAccessibilityElement: false];
    v
}

fn soft_divider_colors(strong: bool) -> [Retained<NSColor>; 7] {
    let alpha = if strong { 0.28 } else { 0.18 };
    let base = palette().soft_divider;
    let edge = rgb_alpha(base, 0.);
    let mid = rgb_alpha(base, alpha);
    // 같은 간격 7개 색: 0→1/6 구간에서 나타나고 5/6→1 구간에서 사라진다.
    [edge.clone(), mid.clone(), mid.clone(), mid.clone(), mid.clone(), mid, edge]
}

/// Update an existing `soft_divider` view in place when the active theme changes.
pub unsafe fn reapply_soft_divider(view: &NSView, strong: bool) {
    let l = layer(view);
    let children: Option<Retained<NSArray<AnyObject>>> = msg_send![&l, sublayers];
    let colors = cg_array(&soft_divider_colors(strong));
    if let Some(children) = children {
        for child in children.iter() {
            let responds: bool = msg_send![&child, respondsToSelector: objc2::sel!(setColors:)];
            if responds {
                let _: () = msg_send![&child, setColors: &*colors];
            }
        }
    }
}

/// A feathered halo around the workspace drop line, using the sidebar divider's end fade.
pub unsafe fn workspace_drop_indicator(width: f64) -> Retained<NSView> {
    let halo = NSView::initWithFrame(NSView::alloc(mtm()), NSRect::new(NSPoint::new(0., 0.), NSSize::new(width, 9.)));
    for (height, opacity) in [(9., 0.10), (7., 0.14), (5., 0.23), (3., 0.38), (1., 1.)] {
        let band = soft_divider(NSRect::new(NSPoint::new(0., (9. - height) / 2.), NSSize::new(width, height)), true);
        band.setAlphaValue(opacity);
        halo.addSubview(&band);
    }
    let _: () = msg_send![&halo, setAccessibilityElement: false];
    halo
}

/// Resize the gradient explicitly: AppKit backing-layer resizing does not
/// reliably lay out custom sublayers during interactive sidebar resizing.
pub unsafe fn resize_soft_divider(view: &NSView, frame: NSRect) {
    let transaction = AnyClass::get(c"CATransaction");
    if let Some(t) = transaction {
        let _: () = msg_send![t, begin];
        let _: () = msg_send![t, setDisableActions: true];
    }
    view.setFrame(frame);
    let l = layer(view);
    let _: () = msg_send![&l, setMasksToBounds: true];
    let children: Option<Retained<NSArray<AnyObject>>> = msg_send![&l, sublayers];
    if let Some(children) = children {
        for child in children.iter() {
            let _: () = msg_send![&child, setFrame: view.bounds()];
        }
    }
    if let Some(t) = transaction { let _: () = msg_send![t, commit]; }
}

/// 선택된 행 바탕: 유리 질감. 위는 밝고 아래로 인디고가 비치는 반투명 그라데이션,
/// 윗면 반사광 선, 아랫면 옅은 인디고 반사, 밝은 테두리와 은은한 빛번짐.
pub unsafe fn selection_bg(frame: NSRect) -> Retained<NSView> {
    let p = palette();
    let v = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&v);
    let radius = 12.0f64;
    let border = rgba(p.selection_border);
    let glow = rgb(p.selection_glow);
    let _: () = msg_send![&l, setBorderColor: &*border.CGColor()];
    let _: () = msg_send![&l, setBorderWidth: 1.0f64];
    let _: () = msg_send![&l, setCornerRadius: radius];
    let _: () = msg_send![&l, setCornerCurve: &*NSString::from_str("continuous")];
    let _: () = msg_send![&l, setShadowColor: &*glow.CGColor()];
    let _: () = msg_send![&l, setShadowOpacity: 0.22f32];
    let _: () = msg_send![&l, setShadowRadius: 9.0f64];
    let _: () = msg_send![&l, setShadowOffset: NSSize::new(0., -1.)];
    let _: () = msg_send![&l, setMasksToBounds: false];
    if let Some(class) = AnyClass::get(c"CAGradientLayer") {
        let size = frame.size;
        let body: Retained<AnyObject> = msg_send![class, layer];
        let colors = [
            color(1., 1., 1., 0.62),
            rgba(p.selection_grad_mid),
            rgba(p.selection_grad_bottom),
        ];
        let _: () = msg_send![&body, setColors: &*cg_array(&colors)];
        let _: () = msg_send![&body, setStartPoint: NSPoint::new(0.5, 1.)];
        let _: () = msg_send![&body, setEndPoint: NSPoint::new(0.5, 0.)];
        let _: () = msg_send![&body, setFrame: NSRect::new(NSPoint::new(0., 0.), size)];
        let _: () = msg_send![&body, setCornerRadius: radius];
        let _: () = msg_send![&body, setCornerCurve: &*NSString::from_str("continuous")];
        let _: () = msg_send![&l, addSublayer: &*body];
        // 비스듬한 유리 광택: 왼쪽 위에서 오른쪽 아래로 옅어지는 흰 막
        let sheen: Retained<AnyObject> = msg_send![class, layer];
        let sheen_colors = [color(1., 1., 1., 0.38), color(1., 1., 1., 0.)];
        let _: () = msg_send![&sheen, setColors: &*cg_array(&sheen_colors)];
        let _: () = msg_send![&sheen, setStartPoint: NSPoint::new(0., 1.)];
        let _: () = msg_send![&sheen, setEndPoint: NSPoint::new(0.55, 0.2)];
        let _: () = msg_send![&sheen, setFrame: NSRect::new(NSPoint::new(0., 0.), size)];
        let _: () = msg_send![&sheen, setCornerRadius: radius];
        let _: () = msg_send![&sheen, setCornerCurve: &*NSString::from_str("continuous")];
        let _: () = msg_send![&l, addSublayer: &*sheen];
        // 윗면 반사광 선: 양끝이 사라지는 흰 1pt
        let top: Retained<AnyObject> = msg_send![class, layer];
        let clear = color(1., 1., 1., 0.);
        let shine = color(1., 1., 1., 0.95);
        let _: () = msg_send![&top, setColors: &*cg_array(&[clear.clone(), shine, clear.clone()])];
        let _: () = msg_send![&top, setStartPoint: NSPoint::new(0., 0.5)];
        let _: () = msg_send![&top, setEndPoint: NSPoint::new(1., 0.5)];
        let _: () = msg_send![&top, setFrame: NSRect::new(NSPoint::new(radius, size.height - 1.5), NSSize::new(size.width - radius * 2., 1.))];
        let _: () = msg_send![&l, addSublayer: &*top];
        // 아랫면 옅은 강조색 반사
        let bottom: Retained<AnyObject> = msg_send![class, layer];
        let tint = rgba(p.selection_bottom_sheen);
        let clear2 = color(p.selection_bottom_sheen[0], p.selection_bottom_sheen[1], p.selection_bottom_sheen[2], 0.);
        let _: () = msg_send![&bottom, setColors: &*cg_array(&[clear2.clone(), tint, clear2])];
        let _: () = msg_send![&bottom, setStartPoint: NSPoint::new(0., 0.5)];
        let _: () = msg_send![&bottom, setEndPoint: NSPoint::new(1., 0.5)];
        let _: () = msg_send![&bottom, setFrame: NSRect::new(NSPoint::new(radius, 1.5), NSSize::new(size.width - radius * 2., 1.))];
        let _: () = msg_send![&l, addSublayer: &*bottom];
    }
    let _: () = msg_send![&v, setAccessibilityElement: false];
    v
}

/// 사이드바 워크스페이스 선택 바탕: 채움·테두리 없이 행 바깥의 옅은 보랏빛
/// 그림자만 둔다(CSS `0 3px 10px rgba(110,90,220,.14)`). 행 안쪽은 패널 유리가
/// 그대로 보이도록 그림자를 행 모양 밖에서만 그린다.
pub const WORKSPACE_SELECTION_RADIUS: f64 = 12.;

pub unsafe fn soft_selection(frame: NSRect) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&v);
    let _: () = msg_send![&l, setMasksToBounds: false];
    let radius = WORKSPACE_SELECTION_RADIUS;
    let bounds = NSRect::new(NSPoint::new(0., 0.), frame.size);
    let shape = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bounds, radius, radius);
    let (Some(plain), Some(shape_class)) = (AnyClass::get(c"CALayer"), AnyClass::get(c"CAShapeLayer")) else {
        let _: () = msg_send![&v, setAccessibilityElement: false];
        return v;
    };
    // 그림자를 그리는 레이어. 내용 없이 shadowPath만으로 행 모양 그림자를 만든다.
    let caster: Retained<AnyObject> = msg_send![plain, layer];
    let _: () = msg_send![&caster, setFrame: bounds];
    let glow = rgb(palette().soft_selection_shadow);
    let _: () = msg_send![&caster, setShadowColor: &*glow.CGColor()];
    let _: () = msg_send![&caster, setShadowOpacity: 0.14f32];
    // CSS blur 10px는 Core Animation 반경 약 5에 해당한다.
    let _: () = msg_send![&caster, setShadowRadius: 5.0f64];
    let _: () = msg_send![&caster, setShadowOffset: NSSize::new(0., -3.)];
    let _: () = msg_send![&caster, setShadowPath: &*shape.CGPath()];
    // 행 안쪽에 그림자가 비치지 않도록 바깥만 남기는 컨테이너 마스크.
    let margin = 24.;
    let size = NSSize::new(frame.size.width + margin * 2., frame.size.height + margin * 2.);
    let container: Retained<AnyObject> = msg_send![plain, layer];
    let _: () = msg_send![&container, setFrame: NSRect::new(NSPoint::new(-margin, -margin), size)];
    let _: () = msg_send![&caster, setFrame: NSRect::new(NSPoint::new(margin, margin), frame.size)];
    let mask: Retained<AnyObject> = msg_send![shape_class, layer];
    let _: () = msg_send![&mask, setFrame: NSRect::new(NSPoint::new(0., 0.), size)];
    let path = NSBezierPath::bezierPathWithRect(NSRect::new(NSPoint::new(0., 0.), size));
    path.appendBezierPath(&NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
        NSRect::new(NSPoint::new(margin, margin), frame.size), radius, radius,
    ));
    let _: () = msg_send![&mask, setPath: &*path.CGPath()];
    let _: () = msg_send![&mask, setFillRule: &*NSString::from_str("even-odd")];
    let _: () = msg_send![&mask, setFillColor: &*color(0., 0., 0., 1.).CGColor()];
    let _: () = msg_send![&container, setMask: &*mask];
    let _: () = msg_send![&container, addSublayer: &*caster];
    let _: () = msg_send![&l, addSublayer: &*container];
    let _: () = msg_send![&v, setAccessibilityElement: false];
    v
}

/// A small, one-shot lift on explicit workspace selection. Only presentation
/// layers move: row geometry, hit targets and scroll layout stay stable.
pub unsafe fn float_selection(view: &NSView) {
    if NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
        return;
    }
    let Some(class) = AnyClass::get(c"CAKeyframeAnimation") else { return; };
    let animation: Retained<AnyObject> = msg_send![class,
        animationWithKeyPath: &*NSString::from_str("transform.translation.y")];
    let values = NSArray::from_retained_slice(&[
        NSNumber::new_f64(0.), NSNumber::new_f64(1.5), NSNumber::new_f64(0.),
    ]);
    let times = NSArray::from_retained_slice(&[
        NSNumber::new_f64(0.), NSNumber::new_f64(0.45), NSNumber::new_f64(1.),
    ]);
    let _: () = msg_send![&animation, setValues: &*values];
    let _: () = msg_send![&animation, setKeyTimes: &*times];
    let _: () = msg_send![&animation, setCalculationMode: &*NSString::from_str("cubic")];
    if let Some(timing_class) = AnyClass::get(c"CAMediaTimingFunction") {
        let ease: Retained<AnyObject> = msg_send![timing_class,
            functionWithName: &*NSString::from_str("easeInEaseOut")];
        let timings = NSArray::from_retained_slice(&[ease.clone(), ease]);
        let _: () = msg_send![&animation, setTimingFunctions: &*timings];
    }
    let _: () = msg_send![&animation, setDuration: 0.46f64];
    let l = layer(view);
    let _: () = msg_send![&l, addAnimation: &*animation
        forKey: &*NSString::from_str("workspace-selection-float")];
}

/// 글래스 리프트 선택 행의 글자색(본문 잉크)과 아이콘색(강조색).
pub fn soft_selection_ink() -> Retained<NSColor> {
    rgb(palette().ink_primary)
}
pub fn soft_selection_icon() -> Retained<NSColor> {
    accent()
}

/// 선택된 행 왼쪽의 세로 강조 막대.
pub unsafe fn accent_bar(frame: NSRect) -> Retained<NSView> {
    let v = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&v);
    let ink = rgb(palette().selection_glow);
    let _: () = msg_send![&l, setBackgroundColor: &*ink.CGColor()];
    let _: () = msg_send![&l, setCornerRadius: frame.size.width / 2.];
    let _: () = msg_send![&l, setShadowColor: &*ink.CGColor()];
    let _: () = msg_send![&l, setShadowOpacity: 0.55f32];
    let _: () = msg_send![&l, setShadowRadius: 4.0f64];
    let _: () = msg_send![&l, setShadowOffset: NSSize::new(0., 0.)];
    let _: () = msg_send![&l, setMasksToBounds: false];
    let _: () = msg_send![&v, setAccessibilityElement: false];
    v
}

/// 목록 행처럼 판 없이 쓰는 버튼에 아이콘만 붙인다.
pub unsafe fn set_icon(button: &NSButton, icon_name: Option<&str>, size: f64) {
    if let Some(image) = icon_name.and_then(|n| icon(n, size)) {
        button.setImage(Some(&image));
        button.setImageHugsTitle(true);
        button.setImagePosition(if button.title().length() == 0 {
            NSCellImagePosition::ImageOnly
        } else {
            NSCellImagePosition::ImageLeading
        });
        if button.contentTintColor().is_none() {
            button.setContentTintColor(Some(&indigo()));
        }
    }
}

pub unsafe fn apply_window(window: &NSWindow) {
    window.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameAqua).as_deref());
    window.setTitlebarAppearsTransparent(true);
    window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    window.setMovableByWindowBackground(false);
    window.setBackgroundColor(Some(&rgb(palette().window_bg)));
    window.setHasShadow(true);
}

/// 패널 유리 위에 얹는 반투명 흰 조각. 탭 트랙·선택 알약·입력창·알약 버튼이 함께 쓴다.
unsafe fn frosted(view: &NSView, alpha: f64, radius: f64) {
    let l = layer(view);
    let fill = color(1., 1., 1., alpha);
    let _: () = msg_send![&l, setBackgroundColor: &*fill.CGColor()];
    let _: () = msg_send![&l, setCornerRadius: radius];
    let _: () = msg_send![&l, setBorderWidth: 0.0f64];
    let _: () = msg_send![&l, setShadowOpacity: 0.0f32];
}
/// 조각 아래로 떨어지는 옅은 그림자.
pub(crate) unsafe fn lift(view: &NSView, opacity: f32, radius: f64, drop: f64) {
    let l = layer(view);
    let ink = rgb(palette().lift_shadow_ink);
    let _: () = msg_send![&l, setShadowColor: &*ink.CGColor()];
    let _: () = msg_send![&l, setShadowOpacity: opacity];
    let _: () = msg_send![&l, setShadowRadius: radius];
    let _: () = msg_send![&l, setShadowOffset: NSSize::new(0., -drop)];
    let _: () = msg_send![&l, setMasksToBounds: false];
}

/// 두 탭을 묶는 반투명 알약 트랙.
pub unsafe fn chat_tab_group(frame: NSRect) -> (Retained<NSView>,Retained<NSView>) {
    let group=NSView::initWithFrame(NSView::alloc(mtm()),frame);
    frosted(&group, 0.30, (frame.size.height / 2.).min(20.));
    (group.clone(),group)
}
/// 선택된 탭 아래의 흰 유리 알약.
pub unsafe fn chat_tab_selection(frame:NSRect)->Retained<NSView>{
    let selection=NSView::initWithFrame(NSView::alloc(mtm()),frame);
    frosted(&selection, 0.74, frame.size.height / 2.);
    lift(&selection, 0.12, 4., 2.);
    let _:()=msg_send![&selection,setAccessibilityElement:false];
    selection
}
pub unsafe fn position_view(view: &NSView, frame: NSRect, animate: bool) {
    if animate && !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion() {
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(0.20);
        let animator: Retained<NSView> = msg_send![view, animator];
        animator.setFrame(frame);
        NSAnimationContext::endGrouping();
    } else {
        view.setFrame(frame);
    }
}

const AI_TAB_ICON: &str = "sparkle";
const TAB_ICON_SIZE: f64 = 14.;

pub unsafe fn ai_menu_icon() -> Option<Retained<NSImage>> {
    let ink = indigo();
    let image = palette_icon(symbol(AI_TAB_ICON)?, TAB_ICON_SIZE, &ink, &ink)?;
    image.setTemplate(false);
    Some(image)
}

/// 오른쪽 패널 자료/AI 탭 글자 크기. 왼쪽 워크스페이스 추가 버튼도 이 크기를 쓴다.
pub const TAB_TITLE_SIZE: f64 = 12.5;

pub unsafe fn chat_tab(button: &NSButton, selected: bool, index: usize, map_open: bool) {
    let _: () = msg_send![button, setAccessibilityLabel:&*button.title()];
    segment_button(button, selected, Some(if index == 1 { AI_TAB_ICON } else if map_open { "map" } else { "folder" }));
}

pub unsafe fn segment_button(button: &NSButton, selected: bool, icon: Option<&str>) {
    let p = palette();
    glass_button(button, if selected { Glass::Selected } else { Glass::Clear }, icon, TAB_ICON_SIZE);
    let ink = if selected { rgb(p.ink_tab_selected) } else { rgb_alpha(p.ink_tab_unselected, 0.64) };
    let font = crate::font::weighted(TAB_TITLE_SIZE, if selected {0.3} else {0.18});
    let title = NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &button.title());
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    button.setAttributedTitle(&title);
    // 선택된 탭은 아이콘만 브랜드 강조색으로 강조한다.
    let tint = if selected { accent() } else { ink };
    button.setContentTintColor(Some(&tint));
    button.setState(if selected {NSControlStateValueOn}else{NSControlStateValueOff});
    let _:()=msg_send![button,setAccessibilityValue:&*NSString::from_str(if selected {"선택됨"}else{""})];
}

/// 유리 캡슐 입력창: 테두리 없는 반투명 흰 바탕, 아래로 옅은 그림자.
pub unsafe fn chat_composer(frame:NSRect)->Retained<NSView>{
    let shell = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    frosted(&shell, 0.50, 24.);
    let l = layer(&shell);
    let _: () = msg_send![&l, setCornerCurve: &*NSString::from_str("continuous")];
    lift(&shell, 0.22, 7., 6.);
    let _: () = msg_send![&shell, setAccessibilityElement: false];
    shell
}

/// Transparent selector host: a 28pt hit area with a compact 22pt hover fill.
#[derive(Default)]
pub struct ChatChipState { hover: std::cell::Cell<bool> }
objc2::define_class!(
    #[unsafe(super(NSView, NSResponder))]
    #[name = "StologyChatSelectorHost"]
    #[thread_kind = MainThreadOnly]
    #[ivars = ChatChipState]
    pub struct ChatChip;
    impl ChatChip {
        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) { unsafe {
            let _: () = msg_send![super(self), updateTrackingAreas];
            track_bounds(self, NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveAlways);
        } }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) { self.ivars().hover.set(true); self.setNeedsDisplay(true); }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) { self.ivars().hover.set(false); self.setNeedsDisplay(true); }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) { self.ivars().hover.set(false); self.setNeedsDisplay(true); }
        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { unsafe {
            if self.ivars().hover.get() && self.subviews().iter().any(|view| {
                let popup: bool = msg_send![&*view, isKindOfClass: NSPopUpButton::class()];
                popup && { let enabled: bool = msg_send![&*view, isEnabled]; enabled }
            }) {
                rgb_alpha(palette().chat_chip_tint, 0.07).setFill();
                let b = self.bounds();
                let fill = NSRect::new(NSPoint::new(0., (b.size.height - CHAT_CONTROL_FACE_SIZE) / 2.), NSSize::new(b.size.width, CHAT_CONTROL_FACE_SIZE));
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(fill, 6., 6.).fill();
            }
        } }
        #[unsafe(method(mouseDown:))]
        fn down(&self, _event: &NSEvent) { unsafe {
            // The status dot and padding are part of the same clickable region.
            for view in self.subviews().iter() {
                let popup: bool = msg_send![&*view, isKindOfClass: NSPopUpButton::class()];
                if popup { let _: () = msg_send![&*view, performClick: self]; break; }
            }
        } }
    }
);
use objc2::DefinedClass;
pub unsafe fn chat_chip(frame: NSRect) -> Retained<NSView> {
    let allocated = ChatChip::alloc(mtm()).set_ivars(ChatChipState::default());
    let chip: Retained<ChatChip> = msg_send![super(allocated), initWithFrame: frame];
    let _: () = msg_send![&chip, setAccessibilityElement: false];
    chip.into_super()
}

pub const CHAT_CONTROL_FACE_SIZE: f64 = 22.;
pub const CHAT_CONTROL_ICON_SIZE: f64 = 8.;

/// 칩 오른쪽의 아래 화살표. 팝업 뒤에 깔려 눌림은 팝업이 받는다.
pub unsafe fn chat_chevron() -> Retained<NSView> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("chevron.down"), None)
        .and_then(|image| {
            let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(CHAT_CONTROL_ICON_SIZE, 0.3);
            image.imageWithSymbolConfiguration(&config)
        });
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm()), NSRect::new(NSPoint::new(0., 0.), NSSize::new(10., 10.)));
    view.setImage(image.as_deref());
    view.setContentTintColor(Some(&rgb_alpha(palette().ink_tab_unselected, 0.6)));
    let _: () = msg_send![&view, setAccessibilityElement: false];
    view.into_super().into_super()
}

/// 모델 칩 앞의 상태 점. 초록은 연결과 모델 목록이 확인된 상태, 회색은 미확인.
pub unsafe fn chat_status_dot(frame: NSRect) -> Retained<NSView> {
    let dot = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let l = layer(&dot);
    let _: () = msg_send![&l, setCornerRadius: frame.size.width / 2.];
    let _: () = msg_send![&dot, setAccessibilityElement: false];
    chat_status_dot_state(&dot, false);
    dot
}
pub unsafe fn chat_status_dot_state(dot: &NSView, available: bool) {
    let l = layer(dot);
    let fill = if available { color(0.204, 0.78, 0.349, 1.) } else { color(0.64, 0.65, 0.72, 1.) };
    let _: () = msg_send![&l, setBackgroundColor: &*fill.CGColor()];
}

/// 전송·정지 원형 버튼. 보낼 수 없을 때는 회색으로 꺼진다.
pub unsafe fn chat_send(button: &NSButton, enabled: bool) {
    let p = palette();
    button.setBordered(false);
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    button.setContentTintColor(Some(&NSColor::whiteColor()));
    let l = layer(button);
    let fill = if enabled { rgb(p.accent_vivid) } else { rgba(p.ink_disabled_send) };
    let glow = rgb(p.accent_glow);
    let _: () = msg_send![&l, setBackgroundColor: &*fill.CGColor()];
    let _: () = msg_send![&l, setCornerRadius: CHAT_CONTROL_FACE_SIZE / 2.];
    let _: () = msg_send![&l, setShadowColor: &*glow.CGColor()];
    let _: () = msg_send![&l, setShadowOpacity: if enabled { 0.45f32 } else { 0.0f32 }];
    let _: () = msg_send![&l, setShadowRadius: 5.0f64];
    let _: () = msg_send![&l, setShadowOffset: NSSize::new(0., -3.)];
    let _: () = msg_send![&l, setMasksToBounds: false];
}

/// 조작 줄 맨 왼쪽의 이미지 첨부(+) 버튼. 전송 버튼과 같은 22pt 원.
pub unsafe fn chat_attach_button(button: &NSButton) {
    let p = palette();
    button.setBordered(false);
    button.setImagePosition(NSCellImagePosition::ImageOnly);
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("plus"), None) {
        let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(CHAT_CONTROL_ICON_SIZE + 3., 0.3);
        button.setImage(image.imageWithSymbolConfiguration(&config).as_deref());
    }
    button.setContentTintColor(Some(&rgb_alpha(p.ink_tab_unselected, 0.75)));
    let l = layer(button);
    let _: () = msg_send![&l, setBackgroundColor: &*rgb_alpha(p.chat_chip_tint, 0.09).CGColor()];
    let _: () = msg_send![&l, setCornerRadius: CHAT_CONTROL_FACE_SIZE / 2.];
    let _: () = msg_send![button, setAccessibilityLabel: &*NSString::from_str("이미지 첨부")];
}

/// 아이콘이 붙은 반투명 알약 버튼(새 대화).
pub unsafe fn chat_pill_button(button: &NSButton, icon_name: &str) {
    button.setBordered(false);
    frosted(button, 0.42, 14.);
    lift(button, 0.08, 2., 1.);
    let ink = rgb(palette().ink_pill);
    let font = crate::font::regular(11.5);
    button.setFont(Some(&font));
    let title = NSMutableAttributedString::initWithString(NSMutableAttributedString::alloc(), &button.title());
    let range = NSRange::new(0, title.length());
    title.addAttribute_value_range(NSForegroundColorAttributeName, &ink, range);
    title.addAttribute_value_range(NSFontAttributeName, &font, range);
    button.setAttributedTitle(&title);
    button.setContentTintColor(Some(&accent()));
    set_icon(button, Some(icon_name), 12.);
}

/// 새 답변으로 이동하는 유리 알약 버튼. '새 대화' 버튼과 같은 반투명 흰 유리에 강조색 화살표를 단다.
pub unsafe fn chat_new_answer_button(button: &NSButton) {
    chat_pill_button(button, "arrow-down");
    let l = layer(button);
    let _: () = msg_send![&l, setCornerRadius: 13.0f64];
    let _: () = msg_send![&l, setBackgroundColor: &*color(1., 1., 1., 0.62).CGColor()];
    let _: () = msg_send![&l, setBorderColor: &*color(1., 1., 1., 0.9).CGColor()];
    let _: () = msg_send![&l, setBorderWidth: 0.75f64];
    lift(button, 0.12, 5., 2.);
}

/// Current document wash shared by saved documents and drafts.
pub fn document_selection_color() -> Retained<NSColor> {
    rgba(palette().document_selection_wash)
}
pub unsafe fn selection_background(frame: NSRect) -> Retained<NSView> {
    let view = NSView::initWithFrame(NSView::alloc(mtm()), frame);
    let layer = layer(&view);
    let _: () = msg_send![&layer, setBackgroundColor: &*document_selection_color().CGColor()];
    let _: () = msg_send![&layer, setCornerRadius: 10.0f64];
    let _: () = msg_send![&view, setAccessibilityElement: false];
    view
}


// Glass bezels ignore showsBorderOnlyWhileMouseInside on macOS 26.
// Explicitly toggle the native bezel so its shadow only exists during hover.
objc2::define_class!(
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder))]
    #[name = "StologyHoverGlassButton"]
    #[thread_kind = MainThreadOnly]
    pub struct HoverGlassButton;
    impl HoverGlassButton {
        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking(&self) { unsafe {
            let _: () = msg_send![super(self), updateTrackingAreas];
            track_bounds(self, NSTrackingAreaOptions::MouseEnteredAndExited | NSTrackingAreaOptions::ActiveInKeyWindow);
        } }
        #[unsafe(method(mouseEntered:))]
        fn entered(&self, _event: &NSEvent) { unsafe {
            self.setBordered(self.isEnabled());
        } }
        #[unsafe(method(mouseExited:))]
        fn exited(&self, _event: &NSEvent) { unsafe { self.setBordered(false); } }
        #[unsafe(method(viewDidHide))]
        fn hidden(&self) { unsafe { self.setBordered(false); } }
    }
);
pub unsafe fn hover_glass_button(frame: NSRect) -> Retained<NSButton> {
    let button: Retained<HoverGlassButton> = msg_send![HoverGlassButton::alloc(mtm()), initWithFrame: frame];
    button.setButtonType(NSButtonType::MomentaryPushIn);
    Retained::into_super(button)
}

/// Disables Apple Intelligence Writing Tools affordances on views and WebKit configs (macOS 15+).
pub unsafe fn disable_writing_tools(target: &AnyObject) {
    let ok: bool = msg_send![target, respondsToSelector: objc2::sel!(setWritingToolsBehavior:)];
    if ok {
        let _: () = msg_send![target, setWritingToolsBehavior: -1isize];
    }
}
