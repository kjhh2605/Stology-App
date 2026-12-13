//! Shape alignment and self-contained selections on the macOS pasteboard.
use super::*;
use std::collections::{HashMap, HashSet};

const TYPE: &str = "app.stology.local.diagram-selection-v1";
// Each axis gets at most one guide, stored only for the lifetime of the drag.
#[derive(Clone, Copy)]
pub(super) struct Guide {
    position: f64,
    start: f64,
    end: f64,
}

impl Model {
    pub(super) fn drag_pointer(&mut self, mut p: Point, constrain: bool, tolerance: Option<f64>) {
        if let Some(g) = &mut self.drag {
            g.guides = [None; 2];
            if let Some(radius) = tolerance {
                g.align_pointer(&self.selected, &mut p, radius);
            }
        }
        self.update(p, constrain);
    }
}

impl Gesture {
    fn align_pointer(&mut self, selected: &[usize], p: &mut Point, radius: f64) {
        let Motion::Move { min, max } = self.motion else {
            return;
        };
        // Work from the original bounds so snapping never accumulates across frames.
        let mut lo = [WIDTH, HEIGHT];
        let mut hi = [0_f64; 2];
        for &i in selected {
            let e = &self.before.0[i];
            if !e.kind.shape() {
                continue;
            }
            for k in 0..2 {
                lo[k] = lo[k].min(e.a[k]).min(e.b[k]);
                hi[k] = hi[k].max(e.a[k]).max(e.b[k]);
            }
        }
        if lo[0] > hi[0] {
            return;
        }
        for k in 0..2 {
            p[k] = p[k].clamp(min[k], max[k]);
            lo[k] += p[k] - self.at[k];
            hi[k] += p[k] - self.at[k];
        }
        let mut adjustment = [0.; 2];
        let mut best = [(f64::INFINITY, f64::INFINITY); 2];
        for (i, e) in self.before.0.iter().enumerate() {
            if !e.kind.shape() || selected.binary_search(&i).is_ok() {
                continue;
            }
            for k in 0..2 {
                let other = 1 - k;
                let left = e.a[k].min(e.b[k]);
                let right = e.a[k].max(e.b[k]);
                let distance = (e.center()[other] - (lo[other] + hi[other]) / 2.).abs();
                // Match centers to centers and edges to either edge.
                for (moving, target) in [
                    ((lo[k] + hi[k]) / 2., e.center()[k]),
                    (lo[k], left),
                    (hi[k], right),
                    (lo[k], right),
                    (hi[k], left),
                ] {
                    let delta = target - moving;
                    let score = (delta.abs(), distance);
                    if delta.abs() > radius
                        || score >= best[k]
                        || !(min[k]..=max[k]).contains(&(p[k] + delta))
                    {
                        continue;
                    }
                    best[k] = score;
                    adjustment[k] = delta;
                    self.guides[k] = Some(Guide {
                        position: target,
                        start: e.a[other].min(e.b[other]),
                        end: e.a[other].max(e.b[other]),
                    });
                }
            }
        }
        for k in 0..2 {
            p[k] += adjustment[k];
            if let Some(guide) = &mut self.guides[k] {
                let other = 1 - k;
                guide.start = guide.start.min(lo[other] + adjustment[other]);
                guide.end = guide.end.max(hi[other] + adjustment[other]);
            }
        }
    }

    pub(super) unsafe fn paint_guides(&self, zoom: f64) {
        for (axis, guide) in self.guides.iter().enumerate() {
            let Some(g) = guide else { continue };
            let point = |v| {
                if axis == 0 {
                    NSPoint::new(g.position, v)
                } else {
                    NSPoint::new(v, g.position)
                }
            };
            let path = NSBezierPath::bezierPath();
            path.moveToPoint(point(g.start - 7. / zoom));
            path.lineToPoint(point(g.end + 7. / zoom));
            path.setLineWidth(1. / zoom);
            let dash = [5. / zoom, 3. / zoom];
            path.setLineDash_count_phase(dash.as_ptr(), 2, 0.);
            color("#E43C76").setStroke();
            path.stroke();
        }
    }
}

impl Model {
    fn selection(&self) -> Diagram {
        let ids: HashSet<_> = self
            .selected
            .iter()
            .map(|&i| self.document.0[i].id)
            .collect();
        let mut group = Diagram::default();
        for original in &self.document.0 {
            if !ids.contains(&original.id) {
                continue;
            }
            let mut e = original.clone();
            // Freeze detached ends at their visible ports, not old drag coordinates.
            if e.kind == Kind::Arrow {
                (e.a, e.b) = e.ends(&self.document.0);
                if !e.from.is_some_and(|id| ids.contains(&id)) {
                    e.from = None;
                    e.from_side = None;
                }
                if !e.to.is_some_and(|id| ids.contains(&id)) {
                    e.to = None;
                    e.to_side = None;
                }
            }
            group.0.push(e);
        }
        group
    }

    fn insert_selection(&mut self, mut group: Diagram, step: usize) -> bool {
        if group.0.is_empty()
            || group.validate().is_err()
            || self.document.0.len() + group.0.len() > 2000
        {
            return false;
        }
        let used: HashSet<_> = self.document.0.iter().map(|e| e.id).collect();
        let free = (1..).filter(|id| !used.contains(id));
        let ids: HashMap<_, _> = group.0.iter().map(|e| e.id).zip(free).collect();
        let mut low = [WIDTH, HEIGHT];
        let mut room = [WIDTH, HEIGHT];
        for e in &group.0 {
            for p in e.points.iter().chain([&e.a, &e.b]) {
                for k in 0..2 {
                    low[k] = low[k].min(p[k]);
                    room[k] = room[k].min([WIDTH, HEIGHT][k] - p[k]);
                }
            }
        }
        let offset = [0, 1].map(|k| {
            let distance = 20. * step as f64;
            if room[k] >= distance || room[k] >= low[k] {
                distance.min(room[k])
            } else {
                -distance.min(low[k])
            }
        });
        for e in &mut group.0 {
            e.id = ids[&e.id];
            e.from = e.from.map(|id| ids[&id]);
            e.to = e.to.map(|id| ids[&id]);
            for p in e.points.iter_mut().chain([&mut e.a, &mut e.b]) {
                p[0] += offset[0];
                p[1] += offset[1];
            }
        }
        let start = self.document.0.len();
        let old = self.document.clone();
        self.document.0.extend(group.0);
        if self.document.svg("").is_err() {
            self.document = old;
            return false;
        }
        self.selected = (start..self.document.0.len()).collect();
        self.tool = 0;
        self.locked = false;
        self.snap = None;
        self.remember(old);
        true
    }
}

impl Surface {
    pub(super) fn clipboard_shortcut(&self, event: &NSEvent) -> bool {
        let flags = event.modifierFlags();
        if !flags.contains(NSEventModifierFlags::Command)
            || flags.intersects(
                NSEventModifierFlags::Control
                    | NSEventModifierFlags::Option
                    | NSEventModifierFlags::Shift,
            )
            || !matches!(event.keyCode(), 8 | 9)
            || self.ivars().field.borrow().is_some()
            || !self
                .window()
                .and_then(|w| w.firstResponder())
                .is_some_and(|r| std::ptr::eq(&*r, (self as *const Self).cast()))
        {
            return false;
        }
        if event.keyCode() == 8 {
            self.copy_selection();
        } else {
            self.paste_selection();
        }
        true
    }

    pub(super) fn copy_selection(&self) {
        let group = self.ivars().model.borrow().selection();
        if group.0.is_empty() {
            return;
        }
        let Ok(json) = serde_json::to_string(&group) else {
            return;
        };
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(&json), &NSString::from_str(TYPE));
    }

    pub(super) fn paste_selection(&self) {
        let board = NSPasteboard::generalPasteboard();
        let Some(data) = board.stringForType(&NSString::from_str(TYPE)) else {
            return;
        };
        if data.len() > stology_core::diagram_svg::LIMIT {
            return;
        }
        let Ok(group) = serde_json::from_str(&data.to_string()) else {
            return;
        };
        let state = self.ivars();
        let (change, previous) = state.paste_sequence.get();
        let current = board.changeCount();
        let step = if current == change { previous + 1 } else { 1 };
        let mut model = state.model.borrow_mut();
        if model.drag.is_some() || model.marquee.is_some() {
            return;
        }
        if model.insert_selection(group, step) {
            state.paste_sequence.set((current, step));
            drop(model);
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        let mut a = Element::new(10, Kind::Rect, [100., 90.]);
        a.b = [20., 30.];
        let mut b = Element::new(20, Kind::Ellipse, [180., 150.]);
        b.b = [260., 190.];
        let mut arrow = Element::new(30, Kind::Arrow, [0., 0.]);
        arrow.from = Some(10);
        arrow.from_side = Some(Side::Right);
        arrow.to = Some(20);
        Model {
            document: Diagram(vec![a, b, arrow]),
            selected: vec![0, 1, 2],
            marquee: None,
            tool: 0,
            drag: None,
            undo: vec![],
            redo: vec![],
            direction: Direction::One,
            locked: false,
            snap: None,
        }
    }

    #[test]
    fn guides_match_edges_and_centers_then_disappear_on_release() {
        for (y, target) in [(177., 150.), (168., 170.), (158., 190.)] {
            let mut m = model();
            let before = m.document.clone();
            m.selected = vec![0];
            m.start([60., 60.]);
            m.drag_pointer([63., y], false, Some(5.));
            let guides = m.drag.as_ref().unwrap().guides;
            assert!(guides[0].is_none());
            assert_eq!(guides[1].unwrap().position, target);
            assert_eq!(
                m.document.0[0].center(),
                [
                    63.,
                    if y == 177. {
                        180.
                    } else if y == 168. {
                        170.
                    } else {
                        160.
                    }
                ]
            );
            m.end();
            assert!(m.drag.is_none());
            m.command(7);
            assert_eq!(m.document, before);
        }
    }

    #[test]
    fn guides_release_without_drift_and_respect_zoom_and_option() {
        let mut m = model();
        m.selected = vec![0];
        m.start([60., 60.]);
        for (radius, expected) in [
            (Some(5.), [140., 170.]),
            (Some(2.5), [137., 167.]),
            (Some(5.), [140., 170.]),
            (None, [137., 167.]),
        ] {
            m.drag_pointer([137., 167.], false, radius);
            assert_eq!(m.document.0[0].center(), expected);
            assert_eq!(
                m.drag.as_ref().unwrap().guides.iter().flatten().count(),
                if expected[0] == 140. { 2 } else { 0 }
            );
        }
    }

    #[test]
    fn selection_moves_as_one_and_does_not_snap_to_itself() {
        let mut m = model();
        m.start([60., 60.]);
        m.drag_pointer([62., 63.], false, Some(5.));
        assert_eq!(m.document.0[0].center(), [62., 63.]);
        assert_eq!(m.document.0[1].center(), [222., 173.]);
        assert!(m.drag.as_ref().unwrap().guides.iter().all(Option::is_none));
    }

    #[test]
    fn paste_maps_only_internal_connections_and_undo_restores_original() {
        let mut m = model();
        let before = m.document.clone();
        let json = serde_json::to_string(&m.selection()).unwrap();
        assert!(m.insert_selection(serde_json::from_str(&json).unwrap(), 1));
        let items = &m.document.0;
        assert_eq!(m.selected, [3, 4, 5]);
        assert_eq!(items[5].from, Some(items[3].id));
        assert_eq!(items[5].to, Some(items[4].id));
        assert_eq!(items[5].from_side, Some(Side::Right));
        assert_eq!(items[3].a, [120., 110.]);
        m.command(7);
        assert_eq!(m.document, before);
        m.selected = vec![1, 2];
        assert!(m.insert_selection(m.selection(), 1));
        let arrow = &m.document.0[4];
        assert_eq!(
            (arrow.from, arrow.from_side, arrow.a),
            (None, None, [120., 80.])
        );
        assert_eq!(arrow.to, Some(m.document.0[3].id));
    }

    #[test]
    fn pen_preserves_geometry_at_canvas_edge_and_invalid_paste_is_atomic() {
        let mut m = model();
        let mut pen = Element::new(10, Kind::Pen, [WIDTH, HEIGHT]);
        pen.b = [WIDTH - 10., HEIGHT - 10.];
        pen.points = vec![pen.a, pen.b];
        assert!(m.insert_selection(Diagram(vec![pen]), 1));
        let pasted = &m.document.0[3];
        assert_eq!(
            pasted.points,
            [[WIDTH - 20., HEIGHT - 20.], [WIDTH - 30., HEIGHT - 30.]]
        );
        let before = m.document.clone();
        assert!(!m.insert_selection(Diagram(vec![before.0[2].clone()]), 2));
        assert_eq!(m.document, before);
        assert_eq!(m.undo.len(), 1);
    }
}
