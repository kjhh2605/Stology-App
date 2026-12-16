//! How a markup looks: the optional style fields of its editing model, the values
//! last used by each tool, and the row of controls that changes them. A markup
//! without these fields predates them and keeps its original look.
use super::*;
use std::collections::BTreeMap;

pub(crate) const COLORS: [&str; 32] = [
    "#FFFFFF", "#FBE4E8", "#FBE8DB", "#FFF1C2", "#DDF3E4", "#DCF2F1", "#E0EAFF", "#E7E5FF",
    "#C8C7CF", "#EFA5B4", "#F0B185", "#F2D57C", "#9ED4AF", "#8DCDC8", "#A6BFF1", "#BDAAE9",
    "#75747F", "#D6455D", "#CA7138", "#B39429", "#1F8A5B", "#258680", "#4479C4", "#8462BD",
    "#1E1E2A", "#882C47", "#894A2A", "#786023", "#285F45", "#205B5E", "#2D4D80", "#4F46E5",
];
/// The name of one of `COLORS`, such as "연한 초록".
pub(crate) fn color_name(index: usize) -> String {
    const FAMILIES: [&str; 8] = ["무채색", "빨강", "주황", "노랑", "초록", "청록", "파랑", "보라"];
    const TONES: [&str; 4] = ["옅은", "연한", "선명한", "짙은"];
    format!("{} {}", TONES[index / 8], FAMILIES[index % 8])
}
// PDF highlights multiply with the page, so these stay light enough to read through.
const SOFT: [(&str, &str); 5] = [
    ("#FFD126", "노랑"),
    ("#7DDB7A", "초록"),
    ("#7FBFFF", "파랑"),
    ("#FF9BC2", "분홍"),
    ("#FFAE57", "주황"),
];
const INK: [(&str, &str); 5] = [
    ("#2157E0", "파랑"),
    ("#D6455D", "빨강"),
    ("#1F8A5B", "초록"),
    ("#CA7138", "주황"),
    ("#1E1E2A", "검정"),
];
const OPACITIES: [(f64, &str); 3] = [(0.18, "연하게"), (0.32, "보통"), (0.55, "진하게")];
const WIDTHS: [(f64, &str); 4] = [(1.0, "가늘게"), (1.8, "보통"), (3.0, "굵게"), (5.0, "아주 굵게")];
const SIZES: [(f64, &str); 4] = [(11.0, "작게"), (14.0, "보통"), (18.0, "크게"), (24.0, "아주 크게")];
const KINDS: [&str; 5] = ["highlight", "area", "box", "ink", "note"];

/// One adjustable property. Highlighter and ink colors are separate because a
/// dark highlight would hide the text under it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Group {
    Soft,
    Ink,
    Opacity,
    Width,
    Size,
}
impl Group {
    const ALL: [Self; 5] = [Self::Soft, Self::Ink, Self::Opacity, Self::Width, Self::Size];
    fn field(self) -> &'static str {
        match self {
            Self::Soft | Self::Ink => "color",
            Self::Opacity => "opacity",
            Self::Width => "width",
            Self::Size => "font_size",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Soft => "강조 색",
            Self::Ink => "색",
            Self::Opacity => "진하기",
            Self::Width => "선 굵기",
            Self::Size => "글자 크기",
        }
    }
    fn supports(self, kind: &str) -> bool {
        match self {
            Self::Soft => matches!(kind, "highlight" | "area"),
            Self::Ink => matches!(kind, "box" | "ink" | "note"),
            Self::Opacity => kind == "area",
            Self::Width => matches!(kind, "box" | "ink"),
            Self::Size => kind == "note",
        }
    }
    fn options(self) -> Vec<(Value, &'static str)> {
        let colors = |list: &[(&str, &'static str)]| list.iter().map(|(v, n)| (json!(v), *n)).collect();
        let numbers = |list: &[(f64, &'static str)]| list.iter().map(|(v, n)| (json!(v), *n)).collect();
        match self {
            Self::Soft => colors(&SOFT),
            Self::Ink => colors(&INK),
            Self::Opacity => numbers(&OPACITIES),
            Self::Width => numbers(&WIDTHS),
            Self::Size => numbers(&SIZES),
        }
    }
    /// The look of markups made before styles existed.
    fn original(self) -> Value {
        match self {
            Self::Soft => json!(SOFT[0].0),
            Self::Ink => json!(INK[0].0),
            Self::Opacity => json!(0.32),
            Self::Width => json!(1.8),
            Self::Size => json!(NOTE_FONT_SIZE),
        }
    }
    /// A PDF from elsewhere can hold any value here.
    fn valid(self, value: &Value) -> bool {
        let within = |low: f64, high: f64| value.as_f64().is_some_and(|n| (low..=high).contains(&n));
        match self {
            Self::Soft | Self::Ink => value.as_str().and_then(channels).is_some(),
            Self::Opacity => within(0.05, 1.0),
            Self::Width => within(0.5, 12.0),
            Self::Size => within(6.0, 72.0),
        }
    }
    fn value(self, v: &Value) -> Value {
        let value = &v[self.field()];
        if self.valid(value) { value.clone() } else { self.original() }
    }
    fn number(self, v: &Value) -> f64 {
        number(&self.value(v))
    }
}
fn channels(hex: &str) -> Option<[f64; 3]> {
    let digits = hex.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    let n = u32::from_str_radix(digits, 16).ok()?;
    Some([n >> 16, n >> 8 & 255, n & 255].map(|c| c as f64 / 255.0))
}
fn paint(hex: &str, alpha: f64) -> Retained<NSColor> {
    let [r, g, b] = channels(hex).unwrap_or_default();
    NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, alpha)
}
fn kind(v: &Value) -> &str {
    v["type"].as_str().unwrap_or("")
}
pub(super) fn color(v: &Value) -> Retained<NSColor> {
    let group = if Group::Soft.supports(kind(v)) { Group::Soft } else { Group::Ink };
    // PDFKit does not persist a Highlight's alpha; a Square's fill keeps it.
    let alpha = if kind(v) == "area" { Group::Opacity.number(v) } else { 1.0 };
    paint(group.value(v).as_str().unwrap_or(""), alpha)
}
pub(super) fn line_width(v: &Value) -> f64 {
    match kind(v) {
        "area" | "note" => 0.0,
        "highlight" => 1.8,
        _ => Group::Width.number(v),
    }
}
pub(super) fn font_size(v: &Value) -> f64 {
    Group::Size.number(v)
}
/// Room between a pen stroke's points and its bounds, so a thick line is not cut.
pub(super) fn ink_padding(v: &Value) -> f64 {
    (Group::Width.number(v) / 2.0 + 1.0).max(2.0)
}

thread_local! { static CURRENT: RefCell<BTreeMap<String, Value>> = RefCell::default(); }
/// The fields a new markup of this kind starts with.
fn current(kind: &str) -> Value {
    let saved = CURRENT.with_borrow(|c| c.get(kind).cloned().unwrap_or_default());
    let mut out = json!({});
    for group in Group::ALL.into_iter().filter(|g| g.supports(kind)) {
        out[group.field()] = group.value(&saved);
    }
    out
}
pub(super) fn dress(mut v: Value) -> Value {
    if let Value::Object(fields) = current(kind(&v)) {
        for (key, value) in fields {
            v[key] = value;
        }
    }
    v
}
pub(super) fn remember(kind: &str, group: Group, value: &Value) {
    if !group.supports(kind) || !group.valid(value) {
        return;
    }
    let mut fields = current(kind);
    fields[group.field()] = value.clone();
    CURRENT.with_borrow_mut(|c| c.insert(kind.to_owned(), fields));
}
/// The last used values, kept with the app's screen state.
#[allow(dead_code)]
pub fn saved() -> Value {
    KINDS.iter().map(|k| (k.to_string(), current(k))).collect::<serde_json::Map<_, _>>().into()
}
#[allow(dead_code)]
pub fn restore(saved: &Value) {
    for kind in KINDS {
        for group in Group::ALL {
            remember(kind, group, &saved[kind][group.field()]);
        }
    }
}
/// The same markup with one property changed. Its position stays; only the room
/// that a thicker line or larger text needs is adjusted.
pub(super) unsafe fn restyle(v: &Value, group: Group, value: &Value) -> Value {
    let mut out = v.clone();
    if !group.supports(kind(v)) || !group.valid(value) || group.value(v) == *value {
        return out;
    }
    out[group.field()] = value.clone();
    if kind(v) == "note" && group == Group::Size {
        let text = v["text"].as_str().unwrap_or("");
        let old = bounds(v);
        let size = if v["sized"] == true {
            let fit = note_size(text, old.size.width, font_size(&out)).height;
            NSSize::new(old.size.width, old.size.height.max(fit))
        } else {
            auto_note_size(text, font_size(&out))
        };
        out["bounds"] = rect_value(note_rect_with_size(old, size));
    }
    if kind(v) == "ink" && group == Group::Width {
        let points = v["points"].as_array().into_iter().flatten();
        let points: Vec<_> = points.map(|p| NSPoint::new(number(&p[0]), number(&p[1]))).collect();
        let edge = |pick: fn(&NSPoint) -> f64, best: fn(f64, f64) -> f64| points.iter().map(pick).reduce(best);
        if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
            edge(|p| p.x, f64::min),
            edge(|p| p.y, f64::min),
            edge(|p| p.x, f64::max),
            edge(|p| p.y, f64::max),
        ) {
            let pad = ink_padding(&out);
            out["bounds"] = json!([x0 - pad, y0 - pad, x1 - x0 + pad * 2.0, y1 - y0 + pad * 2.0]);
        }
    }
    out
}

const ITEM: f64 = 24.0;
const GAP: f64 = 12.0;
const OPTION_TAG: isize = 100;
const MORE_TAG: isize = 190;
const PALETTE_TAG: isize = 200;

fn circle(radius: f64) -> Retained<NSBezierPath> {
    let side = radius * 2.0;
    let origin = NSPoint::new(ITEM / 2.0 - radius, ITEM / 2.0 - radius);
    NSBezierPath::bezierPathWithOvalInRect(NSRect::new(origin, NSSize::new(side, side)))
}
fn ink(alpha: f64) -> Retained<NSColor> {
    NSColor::labelColor().colorWithAlphaComponent(alpha)
}
fn image(draw: impl Fn() + 'static) -> Retained<NSImage> {
    let block = block2::RcBlock::new(move |_: NSRect| {
        draw();
        objc2::runtime::Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(ITEM, ITEM), false, &block)
}
/// The selected color is ringed; a selected step sits on a tinted tile.
fn icon(group: Group, value: &Value, selected: bool) -> Retained<NSImage> {
    let value = value.clone();
    image(move || {
        if let Some(hex) = value.as_str() {
            paint(hex, 1.0).setFill();
            circle(if selected { 6.5 } else { 8.0 }).fill();
            ink(0.2).setStroke();
            circle(if selected { 6.0 } else { 7.5 }).stroke();
            if selected {
                let ring = circle(9.5);
                ring.setLineWidth(2.0);
                ink(0.75).setStroke();
                ring.stroke();
            }
            return;
        }
        let tile = NSRect::new(NSPoint::new(1.0, 1.0), NSSize::new(ITEM - 2.0, ITEM - 2.0));
        if selected {
            ink(0.14).setFill();
            NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(tile, 6.0, 6.0).fill();
        }
        let amount = number(&value);
        match group {
            Group::Opacity => {
                let r = NSRect::new(NSPoint::new(5.0, 6.0), NSSize::new(14.0, 12.0));
                let shape = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(r, 3.0, 3.0);
                ink(amount).setFill();
                shape.fill();
                ink(0.35).setStroke();
                shape.stroke();
            }
            Group::Width => {
                let line = NSBezierPath::bezierPath();
                line.moveToPoint(NSPoint::new(6.0, ITEM / 2.0));
                line.lineToPoint(NSPoint::new(ITEM - 6.0, ITEM / 2.0));
                line.setLineWidth(amount);
                line.setLineCapStyle(NSLineCapStyle::Round);
                ink(0.85).setStroke();
                line.stroke();
            }
            _ => unsafe {
                let font = crate::font::regular(6.0 + amount * 0.42);
                let attributes = NSDictionary::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[&*font as &AnyObject, &*ink(0.85)],
                );
                let letter = NSString::from_str("가");
                let size = letter.sizeWithAttributes(Some(&attributes));
                let origin = NSPoint::new((ITEM - size.width) / 2.0, (ITEM - size.height) / 2.0);
                letter.drawAtPoint_withAttributes(origin, Some(&attributes));
            },
        }
    })
}
unsafe fn item(target: &Overlay, help: &str, name: &str, tag: isize) -> Retained<NSButton> {
    let b = tooltip::button(target, sel!(style:), help);
    b.setButtonType(NSButtonType::PushOnPushOff);
    b.setBordered(false);
    // The image itself shows the state.
    if let Some(cell) = b.cell() {
        let _: () = msg_send![&*cell, setShowsStateBy: 0usize];
        let _: () = msg_send![&*cell, setHighlightsBy: 0usize];
    }
    b.setImagePosition(NSCellImagePosition::ImageOnly);
    b.setTag(tag);
    b.setAccessibilityLabel(Some(&NSString::from_str(name)));
    b
}

/// The button draws its own state, so assistive apps are told in words.
fn mark(b: &NSButton, on: bool) {
    b.setState(on as isize);
    let value = NSString::from_str(if on { "선택됨" } else { "" });
    unsafe { b.setAccessibilityValue(Some(&value)) };
}

/// The controls sit in the status row, so choosing a tool never moves the page.
pub(super) struct Bar {
    root: Weak<NSView>,
    status: Retained<NSTextField>,
    base: f64,
    items: Vec<(Group, Value, Retained<NSButton>)>,
    more: Retained<NSButton>,
    popover: RefCell<Option<Retained<NSPopover>>>,
    shown: RefCell<String>,
}
impl Bar {
    pub(super) unsafe fn new(root: &NSView, overlay: &Overlay, status: &Retained<NSTextField>) -> Self {
        let mut items = Vec::new();
        for (g, group) in Group::ALL.into_iter().enumerate() {
            for (i, (value, name)) in group.options().into_iter().enumerate() {
                let label = format!("{} {name}", group.title());
                let b = item(overlay, &label, &label, OPTION_TAG + (g * 10 + i) as isize);
                items.push((group, value, b));
            }
        }
        let more = item(overlay, "다른 색", "다른 색", MORE_TAG);
        for b in items.iter().map(|(_, _, b)| b).chain([&more]) {
            b.setHidden(true);
            b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinYMargin);
            root.addSubview(b);
        }
        Self {
            root: Weak::new(root),
            base: status.frame().origin.y - root.frame().size.height,
            status: status.clone(),
            items,
            more,
            popover: RefCell::new(None),
            shown: RefCell::default(),
        }
    }
    /// Shows the properties of `targets`, marking a value only if all share it.
    fn refresh(&self, targets: &[Value]) {
        let Some(root) = self.root.load() else {
            return;
        };
        let size = root.frame().size;
        let shared = |group: Group| -> Option<Value> {
            let mut values = targets.iter().filter(|v| group.supports(kind(v))).map(|v| group.value(v));
            let first = values.next()?;
            Some(if values.all(|v| v == first) { first } else { Value::Null })
        };
        let state: Vec<_> = Group::ALL.into_iter().map(|g| (g, shared(g))).collect();
        let key = format!("{size:?} {state:?}");
        if *self.shown.borrow() == key {
            return;
        }
        *self.shown.borrow_mut() = key;
        let y = size.height + self.base - 2.0;
        let mut x = 8.0;
        self.more.setHidden(true);
        for (group, value) in state {
            let buttons: Vec<_> = self.items.iter().filter(|(g, ..)| *g == group).collect();
            let more = (group == Group::Ink) as usize;
            let width = (buttons.len() + more) as f64 * ITEM;
            // Only a mixed selection in a narrow window runs out of room.
            let value = value.filter(|_| x + width <= size.width - 8.0);
            let mut known = false;
            for (i, (_, option, b)) in buttons.iter().enumerate() {
                b.setHidden(value.is_none());
                if let Some(value) = &value {
                    let on = value == option;
                    known |= on;
                    b.setFrame(NSRect::new(NSPoint::new(x + i as f64 * ITEM, y), NSSize::new(ITEM, ITEM)));
                    b.setImage(Some(&icon(group, option, on)));
                    mark(b, on);
                }
            }
            let Some(value) = value else {
                continue;
            };
            if more == 1 {
                let custom = !known && value.is_string();
                let picture = if custom { Some(icon(group, &value, true)) } else {
                    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("paintpalette"), None)
                };
                self.more.setImage(picture.as_deref());
                mark(&self.more, custom);
                let x = x + buttons.len() as f64 * ITEM;
                self.more.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(ITEM, ITEM)));
                self.more.setHidden(false);
            }
            x += width + GAP;
        }
        let mut frame = self.status.frame();
        frame.origin.x = x.max(10.0);
        frame.size.width = (size.width - frame.origin.x - 10.0).max(0.0);
        self.status.setFrame(frame);
    }
    /// The same 32 colors as the diagram canvas.
    unsafe fn open_palette(&self, overlay: &Overlay, current: &Value) {
        let mtm = MainThreadMarker::new().unwrap();
        let size = NSSize::new(ITEM * 8.0 + 20.0, ITEM * 4.0 + 20.0);
        let grid = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, size));
        for (i, hex) in COLORS.iter().enumerate() {
            let name = color_name(i);
            let b = item(overlay, &name, &name, PALETTE_TAG + i as isize);
            let on = current.as_str().is_some_and(|c| c == *hex);
            b.setImage(Some(&icon(Group::Ink, &json!(hex), on)));
            mark(&b, on);
            b.setFrame(NSRect::new(
                NSPoint::new(10.0 + (i % 8) as f64 * ITEM, size.height - 10.0 - (i / 8 + 1) as f64 * ITEM),
                NSSize::new(ITEM, ITEM),
            ));
            grid.addSubview(&b);
        }
        let controller = NSViewController::new(mtm);
        controller.setView(&grid);
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setContentViewController(Some(&controller));
        popover.setContentSize(size);
        popover.showRelativeToRect_ofView_preferredEdge(self.more.bounds(), &self.more, objc2_foundation::NSRectEdge::MaxY);
        *self.popover.borrow_mut() = Some(popover);
    }
    fn close_palette(&self) {
        if let Some(popover) = self.popover.borrow_mut().take() {
            popover.close();
        }
    }
}

impl Overlay {
    /// What the controls describe: the memo being written, the selected markups,
    /// or the next markup of the current tool. Reading shows nothing, except
    /// while the text that was just highlighted is still selected.
    fn style_targets(&self) -> Vec<Value> {
        let state = self.ivars();
        if let Some(memo) = state.memo.borrow().as_ref() {
            return vec![memo.ivars().current.borrow().clone()];
        }
        match self.drawn_kind() {
            Some(kind) => vec![dress(json!({"type": kind}))],
            None => state.selected.borrow().clone(),
        }
    }
    fn drawn_kind(&self) -> Option<&'static str> {
        let state = self.ivars();
        drawn_kind(if state.marked.get() { HIGHLIGHT_TOOL } else { state.tool.get() })
    }
    pub(super) fn refresh_style(&self) {
        if let Some(bar) = self.ivars().bar.get() {
            bar.refresh(&self.style_targets());
        }
    }
    pub(super) unsafe fn choose_style(&self, tag: isize) {
        let Some(bar) = self.ivars().bar.get() else {
            return;
        };
        if tag == MORE_TAG {
            let targets = self.style_targets();
            let mut colors = targets.iter().filter(|v| Group::Ink.supports(kind(v))).map(|v| Group::Ink.value(v));
            let first = colors.next().unwrap_or_default();
            let current = if colors.all(|c| c == first) { first } else { Value::Null };
            bar.open_palette(self, &current);
        } else if let Some(hex) = COLORS.get((tag - PALETTE_TAG).max(-1) as usize) {
            bar.close_palette();
            self.apply_style(Group::Ink, &json!(hex));
        } else if let Some((group, value, _)) = bar.items.iter().find(|(_, _, b)| b.tag() == tag) {
            self.apply_style(*group, value);
        }
        // A click toggles the button itself, so redraw even an unchanged choice.
        bar.shown.borrow_mut().clear();
        self.refresh_style();
    }
    unsafe fn apply_style(&self, group: Group, value: &Value) {
        let drawn = self.drawn_kind();
        if let Some(kind) = drawn {
            remember(kind, group, value);
        }
        let memo = self.ivars().memo.borrow().clone();
        if let Some(memo) = memo {
            memo.restyle(group, value);
        } else if drawn == Some("highlight") {
            // Text still selected from reading takes the new color.
            self.highlight(false);
        } else if drawn.is_some() {
            self.ivars().selected.borrow_mut().clear();
            self.setNeedsDisplay(true);
        } else if self.finish_gesture() {
            let before = self.ivars().selected.borrow().clone();
            let after: Vec<_> = before.iter().map(|v| restyle(v, group, value)).collect();
            let commands = before.into_iter().zip(after.iter().cloned()).filter(|(b, a)| b != a);
            let commands: Vec<_> = commands.map(|(b, a)| command(b, a)).collect();
            if let Some(action) = single_action(commands) {
                if self.record(action, true) {
                    *self.ivars().selected.borrow_mut() = after;
                }
            }
        }
    }
}
/// The markup a tool makes next. Reading and selection tools make none.
fn drawn_kind(tool: isize) -> Option<&'static str> {
    Some(match tool {
        HIGHLIGHT_TOOL => "highlight",
        2 => "area",
        3 => "box",
        4 => "note",
        5 => "ink",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unstyled_and_damaged_markups_keep_the_original_look() {
        for v in [
            json!({"type":"ink"}),
            json!({"type":"ink","color":"red","width":-3.0}),
            json!({"type":"ink","color":"#12","width":1e9}),
        ] {
            assert_eq!(Group::Ink.value(&v), "#2157E0");
            assert_eq!(line_width(&v), 1.8);
            assert_eq!(ink_padding(&v), 2.0);
        }
        assert_eq!(font_size(&json!({"type":"note"})), 14.0);
        assert_eq!(line_width(&json!({"type":"area","width":5.0})), 0.0);
    }
    #[test]
    fn each_tool_remembers_only_its_own_valid_properties() {
        remember("ink", Group::Width, &json!(5.0));
        remember("ink", Group::Size, &json!(24.0));
        remember("box", Group::Ink, &json!("#D6455D"));
        remember("box", Group::Ink, &json!("nonsense"));
        let kept = saved();
        assert_eq!(kept["ink"], json!({"color":"#2157E0","width":5.0}));
        assert_eq!(kept["box"], json!({"color":"#D6455D","width":1.8}));
        assert_eq!(dress(json!({"type":"ink","id":"a"}))["width"], 5.0);
        CURRENT.with_borrow_mut(BTreeMap::clear);
        restore(&Value::Null);
        assert_eq!(saved()["ink"]["width"], 1.8);
        restore(&kept);
        assert_eq!(saved(), kept);
        CURRENT.with_borrow_mut(BTreeMap::clear);
    }
    #[test]
    fn restyling_makes_room_without_moving_the_markup() {
        let pen = json!({"type":"ink","bounds":[8.0,18.0,34.0,24.0],"points":[[10.0,20.0],[40.0,40.0]]});
        unsafe {
            let thick = restyle(&pen, Group::Width, &json!(5.0));
            assert_eq!(thick["points"], pen["points"]);
            assert_eq!(thick["bounds"], json!([6.5, 16.5, 37.0, 27.0]));
            assert_eq!(restyle(&pen, Group::Width, &json!(1.8)), pen);
            assert_eq!(restyle(&pen, Group::Soft, &json!("#7DDB7A")), pen);
            let note = json!({"type":"note","text":"메모","sized":true,"bounds":[10.0,100.0,80.0,20.0]});
            let large = bounds(&restyle(&note, Group::Size, &json!(24.0)));
            assert_eq!((large.origin.x, large.size.width), (10.0, 80.0));
            assert!(large.size.height > 20.0);
            assert_eq!(large.origin.y + large.size.height, 120.0);
        }
    }
}
