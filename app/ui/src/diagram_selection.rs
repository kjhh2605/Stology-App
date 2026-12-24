//! Self-contained selections on the macOS pasteboard.
use super::*;
use std::collections::{HashMap, HashSet};

const TYPE: &str = "app.stology.local.diagram-selection-v1";
impl Model {
    pub(super) fn selection(&self) -> Diagram {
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
                    (e.from_side, e.from_at) = (None, None);
                }
                if !e.to.is_some_and(|id| ids.contains(&id)) {
                    e.to = None;
                    (e.to_side, e.to_at) = (None, None);
                }
            }
            group.0.push(e);
        }
        group
    }

    pub(super) fn insert_selection(&mut self, mut group: Diagram, step: usize) -> bool {
        if group.0.is_empty()
            || group.validate().is_err()
            || self.document.0.len() + group.0.len() > 2000
        {
            return false;
        }
        let used: HashSet<_> = self.document.0.iter().map(|e| e.id).collect();
        let free = (1..).filter(|id| !used.contains(id));
        let ids: HashMap<_, _> = group.0.iter().map(|e| e.id).zip(free).collect();
        let used_groups: HashSet<_> = self.document.0.iter().filter_map(|e| e.group).collect();
        let mut free_groups = (1..).filter(|id| !used_groups.contains(id));
        let mut groups = HashMap::new();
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
            e.group = e.group.map(|id| {
                *groups
                    .entry(id)
                    .or_insert_with(|| free_groups.next().unwrap())
            });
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
        unsafe { editor::diagram_paint::fit_labels(&mut self.document) };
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
    pub(super) fn copy_selection(&self) -> bool {
        let group = self.ivars().model.borrow().selection();
        if group.0.is_empty() {
            return false;
        }
        let Ok(json) = serde_json::to_string(&group) else {
            return false;
        };
        if json.len() > stology_core::diagram_svg::LIMIT {
            return false;
        }
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.setString_forType(&NSString::from_str(&json), &NSString::from_str(TYPE))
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
            guides: vec![],
            undo: vec![],
            redo: vec![],
            direction: Direction::One,
            locked: false,
            snap: None,
        }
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

    #[test]
    fn stacking_keeps_relative_order_selection_and_links() {
        use Action::*;
        let mut m = model();
        for id in [40, 50] {
            m.document.0.push(Element::new(id, Kind::Rect, [20., 30.]));
        }
        m.selected = vec![0, 2];
        let ids = |m: &Model| m.document.0.iter().map(|e| e.id).collect::<Vec<_>>();
        m.arrange(Forward, None);
        assert_eq!(ids(&m), [20, 10, 40, 30, 50]);
        assert_eq!(m.selected, [1, 3]);
        m.arrange(Backward, None);
        assert_eq!(ids(&m), [10, 20, 30, 40, 50]);
        m.arrange(Front, None);
        assert_eq!(ids(&m), [20, 40, 50, 10, 30]);
        assert!(!m.enabled(Front));
        assert_eq!(m.document.0[4].from, Some(10));
        m.arrange(Back, None);
        assert_eq!(ids(&m), [10, 30, 20, 40, 50]);
        assert!(!m.enabled(Backward));
        m.command(7);
        assert_eq!(ids(&m), [20, 40, 50, 10, 30]);
        m.command(8);
        assert_eq!(m.document.0[1].to, Some(20));
    }
    #[test]
    fn group_copy_is_independent_and_locked_frame_roundtrips() {
        use Action::*;
        let mut m = model();
        m.arrange(Group, None);
        m.select_item(1, false);
        assert_eq!(m.selected, [0, 1, 2]);
        m.arrange(Duplicate, None);
        assert_ne!(m.document.0[3].group, m.document.0[0].group);
        m.arrange(Ungroup, None);
        assert!(m.document.0[3..].iter().all(|e| e.group.is_none()));
        m.arrange(Frame, None);
        m.arrange(Lock, None);
        let locked = m.document.clone();
        let svg = locked.svg("그룹").unwrap();
        assert!(svg.contains("stology-diagram version=\"5\""));
        assert_eq!(Diagram::read(&svg).unwrap().0, locked);
        m.nudge([1., 0.]);
        m.command(9);
        assert_eq!(m.document, locked);
        m.arrange(Unlock, None);
        m.nudge([10., 10.]);
        assert_eq!(m.document.0[4].a, [130., 120.]);
        assert!(m.document.0[3].is_frame);
        assert_eq!(m.document.0[0], locked.0[0]);
    }
    #[test]
    fn cut_preserves_unselected_arrows_and_delete_respects_their_lock() {
        for action in [Action::Cut, Action::Delete] {
            let mut m = model();
            m.selected = vec![0];
            m.document.0[2].locked = action == Action::Delete;
            let original = m.document.clone();
            let start = original.0[2].ends(&original.0).0;
            m.arrange(action, None);
            assert_eq!(m.document.0.len(), 2);
            assert_eq!((m.document.0[1].from, m.document.0[1].a), (None, start));
            m.document.validate().unwrap();
            m.command(7);
            assert_eq!(m.document, original);
        }
    }
    #[test]
    fn alignment_distribution_and_matching_ignore_connectors() {
        use Action::*;
        let mut m = model();
        let mut third = Element::new(40, Kind::Rect, [400., 50.]);
        third.b = [440., 70.];
        m.document.0.push(third);
        m.arrange(All, None);
        m.arrange(Top, None);
        m.arrange(Size, None);
        m.arrange(Horizontal, None);
        assert_eq!(m.bounds(1), ([210., 30.], [290., 90.]));
        assert_eq!(m.bounds(3), ([400., 30.], [480., 90.]));
        assert_eq!(m.document.0[2].to, Some(20));
        m.command(7);
        assert_eq!(m.bounds(1).0, [180., 30.]);
    }
    #[test]
    fn resize_preserves_aspect_and_uses_a_single_history_entry() {
        let mut m = model();
        m.selected = vec![0, 1];
        m.start([260., 190.]);
        m.update([500., 210.], false);
        m.end();
        assert_eq!(m.bounds(0), ([20., 30.], [180., 150.]));
        assert_eq!(m.bounds(1).1, [500., 350.]);
        assert_eq!(m.undo.len(), 1);
        m.selected = vec![0];
        m.start([20., 30.]);
        m.update([100., 30.], true);
        m.end();
        assert_eq!(m.bounds(0), ([100., 90.], [180., 150.]));
        assert_eq!(m.handles().len(), 8);
    }
    #[test]
    fn cycling_and_styles_are_independent_of_order() {
        let mut m = model();
        m.selected = vec![0];
        m.document.0[0].fill = "#E7E5FF".into();
        let source = m.document.0[0].clone();
        m.arrange(Action::Duplicate, None);
        assert_eq!(m.next_hit([70., 70.]), Some(0));
        m.select_item(0, false);
        assert_eq!(m.next_hit([70., 70.]), Some(3));
        m.select_item(1, false);
        m.arrange(Action::PasteStyle, Some(&source));
        assert_eq!(m.document.0[1].fill, source.fill);
        assert_ne!(m.document.0[1].kind, source.kind);
    }
}
