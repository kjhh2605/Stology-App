//! Slim native scrollers: keep the gutter and drag target while centering the thumb.
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{define_class, msg_send, rc::Retained, ClassType, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSNumber, NSObjectProtocol, NSPoint, NSRect, NSSize};

/// 넘친 목록의 위·아래 가장자리를 투명하게 흐리는 높이.
const EDGE_FADE: f64 = 28.;

const THUMB_WIDTH: f64 = 11. * 0.75;

define_class!(
    #[unsafe(super(NSScroller, NSControl, NSView, NSResponder))]
    #[name = "StologyThinScroller"]
    #[thread_kind = MainThreadOnly]
    struct ThinScroller;

    impl ThinScroller {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool { false }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { self.paint_thumb(); }

        #[unsafe(method(drawKnob))]
        fn draw_knob(&self) { self.paint_thumb(); }

        #[unsafe(method(drawKnobSlotInRect:highlight:))]
        fn draw_slot(&self, _rect: NSRect, _highlight: bool) {}
    }
);

impl ThinScroller {
    fn paint_thumb(&self) {
        paint_thumb(self);
    }
}

fn paint_thumb(scroller: &NSScroller) {
        // AppKit clears this view's transparent backing layer before drawing.
        if !scroller.isEnabled() || scroller.knobProportion() >= 1. { return; }
        let mut knob = scroller.rectForPart(NSScrollerPart::Knob);
        if knob.size.height <= 0. { return; }
        // Center within AppKit's knob rect so both margins match. Staying inside
        // that rect also keeps partial redraws from leaving a trailing edge.
        knob.origin.x += (knob.size.width - THUMB_WIDTH) / 2.;
        knob.size.width = THUMB_WIDTH;
        NSColor::tertiaryLabelColor().setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            knob, THUMB_WIDTH / 2., THUMB_WIDTH / 2.).fill();
}

define_class!(
    #[unsafe(super(NSScroller, NSControl, NSView, NSResponder))]
    #[name = "StologyThinOverlayScroller"]
    #[thread_kind = MainThreadOnly]
    struct ThinOverlayScroller;

    impl ThinOverlayScroller {
        // 그리기를 바꾼 하위 클래스도 겹쳐 뜨는(overlay) 방식을 그대로 쓰게 한다.
        #[unsafe(method(isCompatibleWithOverlayScrollers))]
        fn compatible_with_overlay() -> bool { true }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool { false }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { paint_thumb(self); }

        #[unsafe(method(drawKnob))]
        fn draw_knob(&self) { paint_thumb(self); }

        #[unsafe(method(drawKnobSlotInRect:highlight:))]
        fn draw_slot(&self, _rect: NSRect, _highlight: bool) {}
    }
);

define_class!(
    #[unsafe(super(NSScroller, NSControl, NSView, NSResponder))]
    #[name = "StologyPdfTrackScroller"]
    #[thread_kind = MainThreadOnly]
    struct PdfTrackScroller;

    impl PdfTrackScroller {
        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool { true }

        #[unsafe(method(drawRect:))]
        fn draw(&self, _dirty: NSRect) { self.paint(); }

        #[unsafe(method(drawKnob))]
        fn draw_knob(&self) { self.paint(); }

        #[unsafe(method(drawKnobSlotInRect:highlight:))]
        fn draw_slot(&self, _rect: NSRect, _highlight: bool) { self.paint(); }
    }
);

impl PdfTrackScroller {
    fn paint(&self) {
        let bounds = self.bounds();
        NSColor::whiteColor().setFill();
        NSBezierPath::fillRect(bounds);
        if !self.isEnabled() || self.knobProportion() >= 1. { return; }
        let mut track = bounds;
        track.origin.x += 3.;
        track.origin.y += 5.;
        track.size.width = (track.size.width - 6.).max(0.);
        track.size.height = (track.size.height - 10.).max(0.);
        NSColor::colorWithSRGBRed_green_blue_alpha(0.87, 0.875, 0.89, 1.).setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(
            track, track.size.width / 2., track.size.width / 2.).fill();
        paint_thumb(self);
    }
}

pub unsafe fn style(scroll: &NSScrollView) {
    let mtm = MainThreadMarker::new().expect("scroller requires main thread");
    // A reserved gutter keeps the margins stable while scrolling.
    scroll.setScrollerStyle(NSScrollerStyle::Legacy);
    let scroller: Retained<ThinScroller> =
        msg_send![ThinScroller::alloc(mtm), initWithFrame:scroll.bounds()];
    scroller.setWantsLayer(true);
    scroll.setVerticalScroller(Some(&scroller));
}

/// 겹쳐 뜨는 스크롤 막대를 그대로 두고, 손잡이만 대화 패널과 같은 얇은 모양으로 그린다.
pub unsafe fn style_overlay(scroll: &NSScrollView) {
    let mtm = MainThreadMarker::new().expect("scroller requires main thread");
    scroll.setScrollerStyle(NSScrollerStyle::Overlay);
    let scroller: Retained<ThinOverlayScroller> =
        msg_send![ThinOverlayScroller::alloc(mtm), initWithFrame:scroll.bounds()];
    scroller.setWantsLayer(true);
    scroll.setVerticalScroller(Some(&scroller));
    scroll.setScrollerStyle(NSScrollerStyle::Overlay);
}

/// A scroll view with the slim vertical scroller already in place.
pub unsafe fn vertical(frame: NSRect) -> Retained<NSScrollView> {
    let mtm = MainThreadMarker::new().expect("scroller requires main thread");
    let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame);
    scroll.setHasVerticalScroller(true);
    style(&scroll);
    scroll
}

define_class!(
    #[unsafe(super(NSScrollView, NSView, NSResponder))]
    #[name = "StologyEdgeFadeScroll"]
    #[thread_kind = MainThreadOnly]
    struct EdgeFadeScroll;

    impl EdgeFadeScroll {
        #[unsafe(method(reflectScrolledClipView:))]
        fn reflect(&self, clip: &NSClipView) { unsafe {
            let _: () = msg_send![super(self), reflectScrolledClipView: clip];
            edge_fade(self);
        } }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) { unsafe {
            let _: () = msg_send![super(self), setFrameSize: size];
            edge_fade(self);
        } }
    }
);

/// 얇은 세로 스크롤 막대에 더해, 더 볼 내용이 남은 쪽(위·아래) 가장자리를 흐린다.
pub unsafe fn vertical_edge_faded(frame: NSRect) -> Retained<NSScrollView> {
    let mtm = MainThreadMarker::new().expect("scroller requires main thread");
    let scroll: Retained<EdgeFadeScroll> = msg_send![EdgeFadeScroll::alloc(mtm), initWithFrame: frame];
    let scroll: Retained<NSScrollView> = Retained::into_super(scroll);
    scroll.setHasVerticalScroller(true);
    style(&scroll);
    scroll
}

/// 문서 뷰를 바꾼 뒤처럼 스크롤 없이 내용이 달라졌을 때 흐림을 다시 맞춘다.
pub unsafe fn refresh_edge_fade(scroll: &NSScrollView) {
    edge_fade(scroll);
}

/// 맨 위가 아니면 위쪽, 맨 아래가 아니면 아래쪽 가장자리를 투명하게 만든다.
unsafe fn edge_fade(scroll: &NSScrollView) {
    scroll.setWantsLayer(true);
    let Some(layer) = scroll.layer() else { return };
    let size = scroll.frame().size;
    let clip = scroll.contentView().bounds();
    let document = scroll.documentView();
    let overflow = document.as_ref().map(|d| d.frame().size.height).unwrap_or(0.) - clip.size.height;
    let class = AnyClass::get(c"CAGradientLayer");
    let (Some(class), Some(document)) = (class, document) else { return };
    if overflow <= 0.5 || size.height <= EDGE_FADE * 2. {
        let _: () = msg_send![&layer, setMask: std::ptr::null::<AnyObject>()];
        return;
    }
    // 뒤집히지 않은 문서는 원점이 아래라서, 맨 위에 있을 때 y가 overflow와 같다.
    let from_top = if document.isFlipped() { clip.origin.y } else { overflow - clip.origin.y };
    let more_above = from_top > 0.5;
    let more_below = from_top < overflow - 0.5;
    let mask: Retained<AnyObject> = msg_send![class, layer];
    let _: () = msg_send![&mask, setFrame: NSRect::new(NSPoint::new(0., 0.), size)];
    // 아래 가장자리 → 위 가장자리 순서로 부드러운(smoothstep) 경사를 쌓는다.
    let edge = EDGE_FADE / size.height;
    let mut colors = Vec::new();
    let mut stops = Vec::new();
    const STEPS: usize = 12;
    for i in 0..=STEPS {
        let t = i as f64 / STEPS as f64;
        let ramp = t * t * (3. - 2. * t);
        colors.push(if more_below { ramp } else { 1. });
        stops.push(t * edge);
    }
    for i in 0..=STEPS {
        let t = i as f64 / STEPS as f64;
        let ramp = t * t * (3. - 2. * t);
        colors.push(if more_above { 1. - ramp } else { 1. });
        stops.push(1. - edge + t * edge);
    }
    let colors: Vec<_> = colors
        .iter()
        .map(|a| NSColor::colorWithSRGBRed_green_blue_alpha(0., 0., 0., *a).CGColor())
        .collect();
    let refs: Vec<&AnyObject> = colors.iter().map(|c| &*(Retained::as_ptr(c) as *const AnyObject)).collect();
    let stops: Vec<Retained<NSNumber>> = stops.iter().map(|v| NSNumber::new_f64(*v)).collect();
    let _: () = msg_send![&mask, setColors: &*NSArray::from_slice(&refs)];
    let _: () = msg_send![&mask, setLocations: &*NSArray::from_retained_slice(&stops)];
    let flipped: bool = msg_send![&layer, contentsAreFlipped];
    let (bottom, top) = if flipped { (1., 0.) } else { (0., 1.) };
    let _: () = msg_send![&mask, setStartPoint: NSPoint::new(0.5, bottom)];
    let _: () = msg_send![&mask, setEndPoint: NSPoint::new(0.5, top)];
    let _: () = msg_send![&layer, setMask: &*mask];
}

/// PDFKit owns its scroll view, so find it within the PDF view hierarchy.
pub unsafe fn style_descendants(view: &NSView) {
    for child in view.subviews().iter() {
        if child.isKindOfClass(NSScrollView::class()) {
            let scroll = &*((&*child as *const NSView).cast::<NSScrollView>());
            let mtm = MainThreadMarker::new().expect("scroller requires main thread");
            scroll.setScrollerStyle(NSScrollerStyle::Legacy);
            let scroller: Retained<PdfTrackScroller> =
                msg_send![PdfTrackScroller::alloc(mtm), initWithFrame:scroll.bounds()];
            scroller.setWantsLayer(true);
            scroll.setVerticalScroller(Some(&scroller));
        } else {
            style_descendants(&child);
        }
    }
}
