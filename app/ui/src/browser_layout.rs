//! Note/browser split geometry, address resolution and the saved pane state,
//! independent of AppKit.
use super::sidebar_layout::{self, Layout};
use serde_json::{json, Value};

pub const MIN_NOTE_WIDTH: f64 = 260.;
pub const MIN_BROWSER_WIDTH: f64 = 240.;
pub const DIVIDER_WIDTH: f64 = sidebar_layout::RESIZE_WIDTH;
/// The narrowest document area that still holds the note, the divider and the browser.
pub const MIN_SPLIT: f64 = MIN_NOTE_WIDTH + DIVIDER_WIDTH + MIN_BROWSER_WIDTH;
/// While the browser is open the sidebars narrow toward their own minimums
/// before the document area drops under this: a 340pt note beside a 280pt page.
/// A 1100pt window with both sidebars at their minimums has exactly this much.
pub const COMFORT_SPLIT: f64 = 340. + DIVIDER_WIDTH + 280.;
pub const DEFAULT_RATIO: f64 = 0.5;

/// Which side of the note the browser sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}
impl Side {
    pub fn other(self) -> Self {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split {
    pub note_x: f64,
    pub note_width: f64,
    pub browser_x: f64,
    pub browser_width: f64,
    pub divider_x: f64,
}

/// Divides the document area starting at `x`. `ratio` is the browser's share of
/// the area without the divider; both panes keep their minimum widths.
pub fn split(x: f64, width: f64, side: Side, ratio: f64) -> Split {
    let usable = width - DIVIDER_WIDTH;
    let browser_width = (usable * ratio)
        .clamp(MIN_BROWSER_WIDTH, (usable - MIN_NOTE_WIDTH).max(MIN_BROWSER_WIDTH));
    let note_width = usable - browser_width;
    match side {
        Side::Right => Split {
            note_x: x,
            note_width,
            divider_x: x + note_width,
            browser_x: x + note_width + DIVIDER_WIDTH,
            browser_width,
        },
        Side::Left => Split {
            browser_x: x,
            browser_width,
            divider_x: x + browser_width,
            note_x: x + browser_width + DIVIDER_WIDTH,
            note_width,
        },
    }
}

/// The ratio that puts the divider's center under `pointer`, in the same
/// coordinates as the document area's `x`.
pub fn ratio_for_drag(x: f64, width: f64, side: Side, pointer: f64) -> f64 {
    let usable = width - DIVIDER_WIDTH;
    let browser = match side {
        Side::Right => x + width - pointer,
        Side::Left => pointer - x,
    } - DIVIDER_WIDTH / 2.;
    browser.clamp(MIN_BROWSER_WIDTH, (usable - MIN_NOTE_WIDTH).max(MIN_BROWSER_WIDTH)) / usable
}

/// Where the sidebars, the note and the browser go in a window `window` wide.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub sidebars: Layout,
    pub note_x: f64,
    pub note_width: f64,
    /// Left and right insets that keep the note clear of a collapsed sidebar's edge target.
    pub note_insets: [f64; 2],
    /// The split and the browser's own edge insets, when the browser is open.
    pub browser: Option<(Split, [f64; 2])>,
}

impl Plan {
    /// The same plan on whole points. A frame set between pixels is rounded
    /// again when AppKit lays the window out; the note's text is sized from
    /// its clip view, and with the two a fraction apart its width creeps half
    /// a point a pass, until the window stops the layout with an exception.
    /// A panel that slides keeps one width while it moves; the document area
    /// is rounded by its edges, so what touches still touches.
    pub fn on_whole_points(mut self) -> Plan {
        let span = |x: f64, width: f64| {
            let start = x.round();
            (start, ((x + width).round() - start).max(0.))
        };
        let sidebars = &mut self.sidebars;
        sidebars.left_x = sidebars.left_x.round();
        sidebars.left_width = sidebars.left_width.round();
        sidebars.right_x = sidebars.right_x.round();
        sidebars.right_width = sidebars.right_width.round();
        (sidebars.center_x, sidebars.center_width) = span(sidebars.center_x, sidebars.center_width);
        (self.note_x, self.note_width) = span(self.note_x, self.note_width);
        self.note_insets = self.note_insets.map(f64::round);
        if let Some((split, insets)) = &mut self.browser {
            (split.note_x, split.note_width) = span(split.note_x, split.note_width);
            (split.browser_x, split.browser_width) = span(split.browser_x, split.browser_width);
            split.divider_x = split.divider_x.round();
            *insets = insets.map(f64::round);
        }
        self
    }
}

/// `right_cover` is the width a fixed panel over the right edge takes from the
/// document, 0 when there is none. `browser` is its side and ratio when open.
pub fn plan(
    window: f64,
    openness: [f64; 2],
    left: f64,
    right: f64,
    right_cover: f64,
    browser: Option<(Side, f64)>,
) -> Plan {
    let sidebars = match browser {
        Some(_) => Layout::with_center_min(window, openness, left, right, right_cover, COMFORT_SPLIT),
        None => Layout::with_widths(window, openness, left, right),
    };
    let room = sidebars.center_room(window, right_cover);
    let edge = openness.map(|open| (sidebar_layout::HANDLE_WIDTH - 14.) * (1. - open));
    match browser {
        None => Plan {
            sidebars,
            note_x: sidebars.center_x,
            note_width: room,
            note_insets: edge,
            browser: None,
        },
        Some((side, ratio)) => {
            let split = split(sidebars.center_x, room, side, ratio);
            let (note_insets, browser_insets) = match side {
                Side::Right => ([edge[0], 0.], [0., edge[1]]),
                Side::Left => ([0., edge[1]], [edge[0], 0.]),
            };
            Plan {
                sidebars,
                note_x: split.note_x,
                note_width: split.note_width,
                note_insets,
                browser: Some((split, browser_insets)),
            }
        }
    }
}

/// Turns what was typed in the address bar into a URL: an address as it is, a
/// bare host with a scheme, anything else as a web search. `None` for blank input.
pub fn resolve_address(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower == "about:blank"
        || ["http://", "https://", "file://"].iter().any(|scheme| lower.starts_with(scheme))
    {
        return Some(text.to_owned());
    }
    Some(match bare_host(text) {
        Some(true) => format!("http://{text}"),
        Some(false) => format!("https://{text}"),
        None => format!("https://www.google.com/search?q={}", encode_query(text)),
    })
}

/// `Some(local)` when `text` reads as a host with an optional port and path.
fn bare_host(text: &str) -> Option<bool> {
    if text.chars().any(char::is_whitespace) {
        return None;
    }
    let authority = text.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        Some(_) => return None,
        None => authority,
    };
    if host.eq_ignore_ascii_case("localhost") {
        return Some(true);
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2
        || labels.iter().any(|label| {
            label.is_empty() || !label.chars().all(|c| c.is_alphanumeric() || c == '-')
        })
    {
        return None;
    }
    if labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok()) {
        return Some(true);
    }
    let top = labels[labels.len() - 1];
    (top.chars().count() >= 2 && top.chars().all(char::is_alphabetic)).then_some(false)
}

fn encode_query(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// The name on a tab: the page title, else the host or file name, else `새 탭`.
pub fn tab_label(title: &str, url: &str) -> String {
    let title = title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    let rest = url.split_once("://").map_or("", |(_, rest)| rest);
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let host = path.split('/').next().unwrap_or("");
    let name = if host.is_empty() {
        path.rsplit('/').find(|part| !part.is_empty()).unwrap_or("")
    } else {
        host
    };
    if name.is_empty() {
        "새 탭".to_owned()
    } else {
        name.to_owned()
    }
}

/// The page zoom levels a browser steps through; 1 is the page's own size.
pub const ZOOM_LEVELS: [f64; 13] = [0.5, 0.67, 0.75, 0.8, 0.9, 1., 1.1, 1.25, 1.5, 1.75, 2., 2.5, 3.];

/// The level above or below `zoom`. The smallest and the largest stay.
pub fn zoom_step(zoom: f64, larger: bool) -> f64 {
    let next = if larger {
        ZOOM_LEVELS.iter().copied().find(|level| *level > zoom + 0.001)
    } else {
        ZOOM_LEVELS.iter().rev().copied().find(|level| *level < zoom - 0.001)
    };
    next.unwrap_or_else(|| clamp_zoom(zoom))
}

/// A zoom the pane can show: a saved value outside the levels' range is the page's own size.
pub fn clamp_zoom(zoom: f64) -> f64 {
    let (smallest, largest) = (ZOOM_LEVELS[0], ZOOM_LEVELS[ZOOM_LEVELS.len() - 1]);
    if zoom.is_finite() && zoom >= smallest - 0.001 && zoom <= largest + 0.001 { zoom } else { 1. }
}

/// `125%` for 1.25.
pub fn zoom_label(zoom: f64) -> String {
    format!("{}%", (zoom * 100.).round() as i64)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    /// The page zoom of this tab; 1 is the page's own size.
    pub zoom: f64,
}
impl Default for SavedTab {
    fn default() -> Self {
        Self { url: String::new(), title: String::new(), zoom: 1. }
    }
}

/// The pane state kept across launches.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub open: bool,
    pub side: Side,
    pub ratio: f64,
    pub tabs: Vec<SavedTab>,
    pub active: usize,
}
impl Default for Saved {
    fn default() -> Self {
        Self {
            open: false,
            side: Side::Right,
            ratio: DEFAULT_RATIO,
            tabs: vec![SavedTab::default()],
            active: 0,
        }
    }
}
impl Saved {
    pub fn to_json(&self) -> String {
        json!({
            "open": self.open,
            "side": match self.side { Side::Left => "left", Side::Right => "right" },
            "ratio": self.ratio,
            "active": self.active,
            "tabs": self.tabs.iter().map(|tab| json!({"url": tab.url, "title": tab.title, "zoom": tab.zoom})).collect::<Vec<_>>(),
        })
        .to_string()
    }
    /// Missing or damaged fields fall back to their defaults; there is always one tab.
    pub fn from_json(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
        let field = |tab: &Value, key: &str| tab[key].as_str().unwrap_or("").to_owned();
        let mut tabs: Vec<SavedTab> = value["tabs"]
            .as_array()
            .map(|tabs| {
                tabs.iter()
                    .map(|tab| SavedTab {
                        url: field(tab, "url"),
                        title: field(tab, "title"),
                        zoom: clamp_zoom(tab["zoom"].as_f64().unwrap_or(1.)),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if tabs.is_empty() {
            tabs.push(SavedTab::default());
        }
        Self {
            open: value["open"].as_bool().unwrap_or(false),
            side: if value["side"] == "left" { Side::Left } else { Side::Right },
            ratio: value["ratio"]
                .as_f64()
                .filter(|ratio| *ratio > 0. && *ratio < 1.)
                .unwrap_or(DEFAULT_RATIO),
            active: (value["active"].as_u64().unwrap_or(0) as usize).min(tabs.len() - 1),
            tabs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_both_minimums_and_fills_the_area() {
        for width in [MIN_SPLIT, 640., 900., 1500.] {
            for ratio in [0.01, 0.3, 0.5, 0.8, 0.99] {
                for side in [Side::Left, Side::Right] {
                    let s = split(222., width, side, ratio);
                    assert!(s.note_width >= MIN_NOTE_WIDTH - 0.001, "{width} {ratio}");
                    assert!(s.browser_width >= MIN_BROWSER_WIDTH - 0.001, "{width} {ratio}");
                    assert!((s.note_width + DIVIDER_WIDTH + s.browser_width - width).abs() < 0.001);
                    let (first, first_width, second) = match side {
                        Side::Right => (s.note_x, s.note_width, s.browser_x),
                        Side::Left => (s.browser_x, s.browser_width, s.note_x),
                    };
                    assert_eq!(first, 222.);
                    assert_eq!(s.divider_x, first + first_width);
                    assert_eq!(second, s.divider_x + DIVIDER_WIDTH);
                }
            }
        }
    }

    #[test]
    fn drag_ratio_follows_the_pointer_and_stops_at_the_minimums() {
        for side in [Side::Left, Side::Right] {
            let (x, width) = (222., 900.);
            for pointer in [300., 520., 672., 900., 1100.] {
                let s = split(x, width, side, ratio_for_drag(x, width, side, pointer));
                let center = s.divider_x + DIVIDER_WIDTH / 2.;
                let low = x + DIVIDER_WIDTH / 2.
                    + if side == Side::Left { MIN_BROWSER_WIDTH } else { MIN_NOTE_WIDTH };
                let high = x + width - DIVIDER_WIDTH / 2.
                    - if side == Side::Left { MIN_NOTE_WIDTH } else { MIN_BROWSER_WIDTH };
                assert!((center - pointer.clamp(low, high)).abs() < 0.001, "{side:?} {pointer}");
            }
        }
    }

    #[test]
    fn panes_shrink_smoothly_as_sidebars_slide_in_and_never_below_minimum() {
        for window in [1100., 1280., 1920.] {
            for (left, right) in [(196., 340.), (420., 600.), (2000., 2000.)] {
                for cover in [0., 352.] {
                    for side in [Side::Left, Side::Right] {
                        let mut previous = (f64::MAX, f64::MAX);
                        for step in 0..=24 {
                            let open = step as f64 / 24.;
                            let p = plan(window, [open, open], left, right, cover, Some((side, 0.5)));
                            let (s, _) = p.browser.unwrap();
                            assert!(s.note_width >= MIN_NOTE_WIDTH - 0.001, "{window} {left} {right} {cover} {open}");
                            assert!(s.browser_width >= MIN_BROWSER_WIDTH - 0.001, "{window} {left} {right} {cover} {open}");
                            assert!(s.note_width <= previous.0 + 0.001 && s.browser_width <= previous.1 + 0.001);
                            previous = (s.note_width, s.browser_width);
                            let end = s.note_x.max(s.browser_x)
                                + if side == Side::Right { s.browser_width } else { s.note_width };
                            assert!(end <= window - 14. - cover + 0.001);
                            if open == 1. && cover == 0. {
                                assert!(end + DIVIDER_WIDTH <= p.sidebars.right_x + 0.001);
                            }
                            assert!(s.note_x.min(s.browser_x) >= p.sidebars.center_x - 0.001);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_plan_on_whole_points_stays_within_a_point_of_the_plan() {
        let whole = |value: f64| value.fract() == 0.;
        for window in [1100., 1328., 1512.5] {
            for step in 0..=20 {
                let open = step as f64 / 20.;
                for openness in [[open, 1.], [1., open], [open, open * 0.37]] {
                    for browser in [None, Some((Side::Left, 0.5806451612903226)), Some((Side::Right, 0.31))] {
                        let exact = plan(window, openness, 196., 450.796875, 0., browser);
                        let p = exact.on_whole_points();
                        assert!(p.note_width >= 0. && p.sidebars.center_width >= 0.);
                        let mut pairs = vec![
                            (p.sidebars.left_x, exact.sidebars.left_x), (p.sidebars.left_width, exact.sidebars.left_width),
                            (p.sidebars.right_x, exact.sidebars.right_x), (p.sidebars.right_width, exact.sidebars.right_width),
                            (p.sidebars.center_x, exact.sidebars.center_x), (p.sidebars.center_width, exact.sidebars.center_width),
                            (p.note_x, exact.note_x), (p.note_width, exact.note_width),
                            (p.note_insets[0], exact.note_insets[0]), (p.note_insets[1], exact.note_insets[1]),
                        ];
                        if let (Some((s, insets)), Some((e, exact_insets))) = (p.browser, exact.browser) {
                            pairs.extend([(s.note_x, e.note_x), (s.note_width, e.note_width), (s.browser_x, e.browser_x),
                                (s.browser_width, e.browser_width), (s.divider_x, e.divider_x),
                                (insets[0], exact_insets[0]), (insets[1], exact_insets[1])]);
                            // The panes still meet the divider.
                            let (first, second) = if s.note_x < s.browser_x {
                                ((s.note_x, s.note_width), s.browser_x)
                            } else {
                                ((s.browser_x, s.browser_width), s.note_x)
                            };
                            assert_eq!(first.0 + first.1, s.divider_x, "{window} {openness:?} {browser:?}");
                            assert_eq!(s.divider_x + DIVIDER_WIDTH, second, "{window} {openness:?} {browser:?}");
                        }
                        for (rounded, was) in pairs {
                            assert!(whole(rounded) && (rounded - was).abs() <= 1., "{rounded} from {was}: {window} {openness:?} {browser:?}");
                        }
                    }
                }
            }
        }
        // A sliding sidebar keeps its width from frame to frame.
        let widths: Vec<f64> = (0..=20).map(|step| plan(1328., [step as f64 / 20., 1.], 196.4, 450.796875, 0., None).on_whole_points().sidebars.left_width).collect();
        assert!(widths.iter().all(|width| *width == 196.), "{widths:?}");
    }

    #[test]
    fn closed_browser_leaves_the_existing_layout_untouched() {
        for cover in [0., 352.] {
            let p = plan(1280., [1., 0.4], 300., 500., cover, None);
            let l = Layout::with_widths(1280., [1., 0.4], 300., 500.);
            assert_eq!((p.sidebars.left_width, p.sidebars.right_width), (l.left_width, l.right_width));
            assert_eq!(p.note_x, l.center_x);
            assert_eq!(p.note_width, l.center_width.min(1280. - 14. - cover - l.center_x));
            assert_eq!(p.note_insets, [0., 26. * 0.6]);
        }
    }

    #[test]
    fn edge_insets_go_to_the_pane_that_touches_the_collapsed_side() {
        let right = plan(1280., [0., 0.], 196., 340., 0., Some((Side::Right, 0.5)));
        assert_eq!((right.note_insets, right.browser.unwrap().1), ([26., 0.], [0., 26.]));
        let left = plan(1280., [0., 0.], 196., 340., 0., Some((Side::Left, 0.5)));
        assert_eq!((left.note_insets, left.browser.unwrap().1), ([0., 26.], [26., 0.]));
    }

    #[test]
    fn addresses_hosts_and_searches() {
        for (input, expected) in [
            ("https://example.com/a?b=1", "https://example.com/a?b=1"),
            ("  HTTP://Example.com  ", "HTTP://Example.com"),
            ("file:///tmp/a.html", "file:///tmp/a.html"),
            ("about:blank", "about:blank"),
            ("example.com", "https://example.com"),
            ("ko.wikipedia.org/wiki/세포", "https://ko.wikipedia.org/wiki/세포"),
            ("example.com:8080/path", "https://example.com:8080/path"),
            ("한글.kr", "https://한글.kr"),
            ("localhost:5173", "http://localhost:5173"),
            ("127.0.0.1:8000/x", "http://127.0.0.1:8000/x"),
            ("세포 호흡", "https://www.google.com/search?q=%EC%84%B8%ED%8F%AC+%ED%98%B8%ED%9D%A1"),
            ("3.14", "https://www.google.com/search?q=3.14"),
            ("user@example.com", "https://www.google.com/search?q=user%40example.com"),
            ("a&b=c", "https://www.google.com/search?q=a%26b%3Dc"),
            ("rust?", "https://www.google.com/search?q=rust%3F"),
        ] {
            assert_eq!(resolve_address(input).as_deref(), Some(expected), "{input}");
        }
        assert_eq!(resolve_address("   "), None);
    }

    #[test]
    fn tab_labels() {
        assert_eq!(tab_label(" 세포 - 위키백과 ", "https://ko.wikipedia.org/wiki/x"), "세포 - 위키백과");
        assert_eq!(tab_label("", "https://ko.wikipedia.org/wiki/x?y#z"), "ko.wikipedia.org");
        assert_eq!(tab_label("", "file:///tmp/page.html"), "page.html");
        assert_eq!(tab_label("", ""), "새 탭");
    }

    #[test]
    fn saved_state_round_trips_and_repairs_damage() {
        let saved = Saved {
            open: true,
            side: Side::Left,
            ratio: 0.3712345678901234,
            tabs: vec![
                SavedTab { url: "https://example.com/?q=\"a\"".into(), title: "예시 \\ 제목".into(), zoom: 1.25 },
                SavedTab::default(),
            ],
            active: 1,
        };
        assert_eq!(Saved::from_json(&saved.to_json()), saved);
        assert_eq!(Saved::from_json("not json"), Saved::default());
        let repaired = Saved::from_json(r#"{"open":true,"ratio":7,"active":9,"tabs":[{"url":"https://a.example"}]}"#);
        assert_eq!(repaired.ratio, DEFAULT_RATIO);
        assert_eq!((repaired.active, repaired.tabs.len(), repaired.open), (0, 1, true));
        assert_eq!(Saved::from_json(r#"{"tabs":[]}"#).tabs, vec![SavedTab::default()]);
        // A tab saved before zoom existed, or with a zoom no level reaches, is at the page's own size.
        assert_eq!(repaired.tabs[0].zoom, 1.);
        assert_eq!(Saved::from_json(r#"{"tabs":[{"url":"https://a.example","zoom":40}]}"#).tabs[0].zoom, 1.);
        assert_eq!(Saved::from_json(r#"{"tabs":[{"url":"https://a.example","zoom":1.5}]}"#).tabs[0].zoom, 1.5);
    }

    #[test]
    fn zoom_steps_through_the_levels_and_stops_at_the_ends() {
        assert_eq!(zoom_step(1., true), 1.1);
        assert_eq!(zoom_step(1., false), 0.9);
        assert_eq!(zoom_step(1.1, false), 1.);
        // From a value between two levels the step goes to the nearest one on that side.
        assert_eq!((zoom_step(1.2, true), zoom_step(1.2, false)), (1.25, 1.1));
        assert_eq!((zoom_step(3., true), zoom_step(0.5, false)), (3., 0.5));
        let mut zoom = 0.5;
        for level in ZOOM_LEVELS.iter().skip(1) {
            zoom = zoom_step(zoom, true);
            assert_eq!(zoom, *level);
        }
        for level in ZOOM_LEVELS.iter().rev().skip(1) {
            zoom = zoom_step(zoom, false);
            assert_eq!(zoom, *level);
        }
        assert_eq!((zoom_label(1.), zoom_label(0.67), zoom_label(1.25)), ("100%".to_owned(), "67%".to_owned(), "125%".to_owned()));
        assert_eq!((clamp_zoom(f64::NAN), clamp_zoom(0.2), clamp_zoom(2.5)), (1., 1., 2.5));
    }
}
