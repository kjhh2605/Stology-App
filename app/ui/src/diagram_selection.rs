//! Self-contained selections on the macOS pasteboard.
use super::*;
use std::collections::{HashMap, HashSet};

const TYPE: &str = "app.stology.local.diagram-selection-v1";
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
}
