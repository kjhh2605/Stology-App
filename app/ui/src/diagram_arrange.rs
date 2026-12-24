//! Object operations. Selection indices always follow paint order.
use super::*;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Action {
    Front,
    Forward,
    Backward,
    Back,
    Group,
    Ungroup,
    Frame,
    Lock,
    Unlock,
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
    Horizontal,
    Vertical,
    Width,
    Height,
    Size,
    CopyStyle,
    PasteStyle,
    Duplicate,
    All,
    Cut,
    Copy,
    Paste,
    Delete,
    Edit,
    Fit,
    FitSelection,
}
use Action::*;

type Bounds = (Point, Point);
const HANDLES: [[i8; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [1, 0],
    [1, 1],
    [0, 1],
    [-1, 1],
    [-1, 0],
];

impl Model {
    pub(super) fn has_locked(&self) -> bool {
        self.selected.iter().any(|&i| self.document.0[i].locked)
    }
    pub(super) fn select_item(&mut self, i: usize, toggle: bool) {
        let id = self.document.0[i].group;
        let remove = toggle && self.selected.contains(&i);
        if !toggle {
            self.selected.clear();
        }
        let member = |j: usize| j == i || (id.is_some() && self.document.0[j].group == id);
        if remove {
            self.selected.retain(|&j| !member(j));
        } else {
            self.selected
                .extend((0..self.document.0.len()).filter(|&j| member(j)));
            self.selected.sort_unstable();
            self.selected.dedup();
        }
    }
    pub(super) fn complete_groups(&mut self) {
        let groups: HashSet<_> = self
            .selected
            .iter()
            .filter_map(|&i| self.document.0[i].group)
            .collect();
        self.selected.extend(
            self.document
                .0
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.group.filter(|g| groups.contains(g)).map(|_| i)),
        );
        self.selected.sort_unstable();
        self.selected.dedup();
    }
    pub(super) fn extent(&self, ids: &[usize]) -> Bounds {
        let mut lo = [WIDTH, HEIGHT];
        let mut hi = [0f64; 2];
        for &i in ids {
            let (a, b) = self.bounds(i);
            for k in 0..2 {
                lo[k] = lo[k].min(a[k]);
                hi[k] = hi[k].max(b[k]);
            }
        }
        (lo, hi)
    }
    pub(super) fn handles(&self) -> Vec<Point> {
        if self.selected.is_empty() || self.has_locked() || self.tool != 0 {
            return vec![];
        }
        if let Some(i) = self.single_selection() {
            let e = &self.document.0[i];
            if e.kind == Kind::Arrow {
                let (a, b) = e.ends(&self.document.0);
                return vec![a, b];
            }
        }
        let (a, b) = self.extent(&self.selected);
        HANDLES
            .map(|h| {
                [0, 1].map(|k| match h[k] {
                    -1 => a[k],
                    1 => b[k],
                    _ => (a[k] + b[k]) / 2.,
                })
            })
            .to_vec()
    }
    pub(super) fn handle_at(&self, p: Point) -> Option<Motion> {
        let points = self.handles();
        let n = points
            .iter()
            .enumerate()
            .filter(|&(_, &q)| near(p, q))
            .min_by(|(_, a), (_, b)| {
                let gap = |q: &Point| (p[0] - q[0]).hypot(p[1] - q[1]);
                gap(a).total_cmp(&gap(b))
            })?
            .0;
        if points.len() == 2 {
            Some(Motion::Endpoint(n == 0))
        } else {
            Some(Motion::Resize(HANDLES[n], self.extent(&self.selected)))
        }
    }
    pub(super) fn resize(&mut self, p: Point, h: [i8; 2], (a, b): Bounds, shift: bool) {
        let g = self.drag.as_ref().unwrap();
        let pivot = [0, 1].map(|k| match h[k] {
            -1 => b[k],
            1 => a[k],
            _ => (a[k] + b[k]) / 2.,
        });
        let mut scale = [1.; 2];
        for k in 0..2 {
            if h[k] != 0 {
                let len = (b[k] - a[k]).max(1.);
                scale[k] = (len + (p[k] - g.at[k]) * h[k] as f64).max(1.) / len;
            }
        }
        if shift
            || self.selected.len() > 1
            || self
                .selected
                .iter()
                .all(|&i| self.document.0[i].kind == Kind::Text)
        {
            let s = if (scale[0] - 1.).abs() > (scale[1] - 1.).abs() {
                scale[0]
            } else {
                scale[1]
            };
            let mut max = s;
            for k in 0..2 {
                if pivot[k] > a[k] {
                    max = max.min(pivot[k] / (pivot[k] - a[k]));
                }
                if pivot[k] < b[k] {
                    max = max.min(([WIDTH, HEIGHT][k] - pivot[k]) / (b[k] - pivot[k]));
                }
            }
            scale = [max.max(0.001); 2];
        }
        for &i in &self.selected {
            transform(
                &mut self.document.0[i],
                &g.before.0[i],
                pivot,
                scale,
                [0.; 2],
                self.selected.len() > 1,
            );
        }
        unsafe { fit_labels(&mut self.document) };
    }
    fn units(&self) -> Vec<Vec<usize>> {
        let mut units: Vec<Vec<usize>> = vec![];
        let mut groups = HashMap::new();
        for &i in &self.selected {
            let e = &self.document.0[i];
            let n = e
                .group
                .map_or(units.len(), |id| *groups.entry(id).or_insert(units.len()));
            if n == units.len() {
                units.push(vec![]);
            }
            units[n].push(i);
        }
        units
    }
    fn layout_units(&self) -> Vec<Vec<usize>> {
        self.units()
            .into_iter()
            .filter(|unit| unit.len() > 1 || self.document.0[unit[0]].kind != Kind::Arrow)
            .collect()
    }
    pub(super) fn enabled(&self, action: Action) -> bool {
        let count = self.selected.len();
        let items = &self.document.0;
        match action {
            All | Fit => !items.is_empty(),
            Paste => true,
            FitSelection | Copy => count > 0,
            Unlock => self.has_locked(),
            _ if count == 0 || self.has_locked() => false,
            Front | Forward => self
                .selected
                .iter()
                .rev()
                .copied()
                .ne((items.len() - count..items.len()).rev()),
            Back | Backward => self.selected.iter().copied().ne(0..count),
            Group => self.units().len() > 1,
            Frame => items.len() < 2000,
            Ungroup => self.selected.iter().any(|&i| items[i].group.is_some()),
            Edit => {
                self.selected.iter().any(|&i| items[i].is_frame)
                    || self
                        .single_selection()
                        .is_some_and(|i| items[i].kind != Kind::Pen)
            }
            CopyStyle => count == 1,
            Left | Center | Right | Top | Middle | Bottom | Horizontal | Vertical | Width
            | Height | Size => {
                let units = self.layout_units();
                units.len()
                    >= if matches!(action, Horizontal | Vertical) {
                        3
                    } else {
                        2
                    }
                    && units.iter().all(|u| {
                        u.len() > 1
                            || match items[u[0]].kind {
                                Kind::Arrow => false,
                                Kind::Text => !matches!(action, Width | Height | Size),
                                _ => true,
                            }
                    })
            }
            _ => true,
        }
    }
    fn reorder(&mut self, action: Action) {
        let ids: HashSet<_> = self
            .selected
            .iter()
            .map(|&i| self.document.0[i].id)
            .collect();
        let items = &mut self.document.0;
        let chosen = |e: &Element| ids.contains(&e.id);
        match action {
            Front | Back => items.sort_by_key(|e| chosen(e) == (action == Front)),
            Forward => {
                for i in (1..items.len()).rev() {
                    if chosen(&items[i - 1]) && !chosen(&items[i]) {
                        items.swap(i - 1, i);
                    }
                }
            }
            Backward => {
                for i in 1..items.len() {
                    if chosen(&items[i]) && !chosen(&items[i - 1]) {
                        items.swap(i - 1, i);
                    }
                }
            }
            _ => unreachable!(),
        }
        self.selected = items
            .iter()
            .enumerate()
            .filter_map(|(i, e)| chosen(e).then_some(i))
            .collect();
    }
    fn group(&mut self, frame: bool) {
        let used: HashSet<_> = self.document.0.iter().filter_map(|e| e.group).collect();
        let id = (1..).find(|i| !used.contains(i)).unwrap();
        for &i in &self.selected {
            self.document.0[i].group = Some(id);
        }
        if frame {
            let (a, b) = self.extent(&self.selected);
            let used: HashSet<_> = self.document.0.iter().map(|e| e.id).collect();
            let mut e = Element::new(
                (1..).find(|i| !used.contains(i)).unwrap(),
                Kind::Rect,
                [(a[0] - 16.).max(0.), (a[1] - 38.).max(0.)],
            );
            e.b = [(b[0] + 16.).min(WIDTH), (b[1] + 16.).min(HEIGHT)];
            e.is_frame = true;
            e.group = Some(id);
            e.ink = "#7673B8".into();
            e.text = "영역".into();
            let first = self.selected[0];
            self.document.0.insert(first, e);
            for i in &mut self.selected {
                *i += 1;
            }
            self.selected.insert(0, first);
        }
    }
    pub(super) fn nudge(&mut self, mut delta: Point) {
        if self.selected.is_empty() || self.has_locked() || self.drag.is_some() {
            return;
        }
        let (a, b) = self.extent(&self.selected);
        for k in 0..2 {
            delta[k] = delta[k].clamp((-a[k]).min(0.), ([WIDTH, HEIGHT][k] - b[k]).max(0.));
        }
        let old = self.document.clone();
        for &i in &self.selected {
            transform(
                &mut self.document.0[i],
                &old.0[i],
                [0.; 2],
                [1.; 2],
                delta,
                false,
            );
        }
        unsafe { fit_labels(&mut self.document) };
        self.remember(old);
    }
    fn layout_items(&mut self, action: Action, old: &Diagram) {
        let mut units: Vec<_> = self
            .layout_units()
            .into_iter()
            .map(|u| (self.extent(&u), u))
            .collect();
        let ids: Vec<_> = units.iter().flat_map(|(_, u)| u.iter().copied()).collect();
        let (lo, hi) = self.extent(&ids);
        let k = usize::from(matches!(action, Top | Middle | Bottom | Vertical));
        let mut next = lo[k];
        let mut gap = 0.;
        if matches!(action, Horizontal | Vertical) {
            units.sort_by(|((a, _), _), ((b, _), _)| a[k].total_cmp(&b[k]));
            let total: f64 = units.iter().map(|((a, b), _)| b[k] - a[k]).sum();
            gap = (hi[k] - lo[k] - total) / (units.len() - 1) as f64;
        }
        let (first, last) = units[0].0;
        for ((a, b), unit) in units {
            let mut delta = [0.; 2];
            let mut scale = [1.; 2];
            match action {
                Left | Top => delta[k] = lo[k] - a[k],
                Right | Bottom => delta[k] = hi[k] - b[k],
                Center | Middle => delta[k] = (lo[k] + hi[k] - a[k] - b[k]) / 2.,
                Horizontal | Vertical => {
                    delta[k] = next - a[k];
                    next += b[k] - a[k] + gap;
                }
                Width | Height | Size => {
                    for axis in 0..2 {
                        if action == Size || axis == usize::from(action == Height) {
                            let len = (last[axis] - first[axis]).max(1.);
                            scale[axis] = len / (b[axis] - a[axis]).max(1.);
                            delta[axis] = ([WIDTH, HEIGHT][axis] - a[axis] - len).min(0.);
                        }
                    }
                }
                _ => unreachable!(),
            }
            for &i in &unit {
                transform(
                    &mut self.document.0[i],
                    &old.0[i],
                    a,
                    scale,
                    delta,
                    unit.len() > 1,
                );
            }
        }
    }
    pub(super) fn arrange(&mut self, action: Action, style: Option<&Element>) {
        if !self.enabled(action) {
            return;
        }
        // Hover guides may refer to indices invalidated by cut or reordering.
        self.snap = None;
        self.guides.clear();
        match action {
            All => {
                self.selected = (0..self.document.0.len())
                    .filter(|&i| !self.document.0[i].locked)
                    .collect();
                self.tool = 0;
                self.locked = false;
                return;
            }
            Duplicate => {
                self.insert_selection(self.selection(), 1);
                return;
            }
            Delete => {
                self.command(9);
                return;
            }
            _ => (),
        }
        let old = self.document.clone();
        match action {
            Cut => {
                let ids = self
                    .selected
                    .iter()
                    .map(|&i| self.document.0[i].id)
                    .collect();
                self.detach_links(&ids, true);
                self.document.0.retain(|e| !ids.contains(&e.id));
                self.selected.clear();
            }
            Front | Forward | Backward | Back => self.reorder(action),
            Group | Frame => self.group(action == Frame),
            Ungroup => {
                for &i in &self.selected {
                    self.document.0[i].group = None;
                }
            }
            Lock | Unlock => {
                for &i in &self.selected {
                    self.document.0[i].locked = action == Lock;
                }
            }
            PasteStyle => {
                if let Some(src) = style {
                    for &i in &self.selected {
                        let e = &mut self.document.0[i];
                        if src.kind != Kind::Text && e.kind != Kind::Text {
                            e.ink.clone_from(&src.ink);
                        }
                        if src.kind.shape() && e.kind.shape() {
                            e.fill.clone_from(&src.fill);
                        }
                        if src.kind != Kind::Pen && e.kind != Kind::Pen {
                            e.font_size = src.font_size;
                            e.text_color = Some(src.label_color().to_owned());
                        }
                        if src.kind == Kind::Arrow && e.kind == Kind::Arrow {
                            (e.dashed, e.elbow, e.start_head, e.end_head) =
                                (src.dashed, src.elbow, src.start_head, src.end_head);
                        }
                    }
                }
            }
            Left | Center | Right | Top | Middle | Bottom | Horizontal | Vertical | Width
            | Height | Size => self.layout_items(action, &old),
            _ => return,
        }
        unsafe { fit_labels(&mut self.document) };
        self.remember(old);
    }
}

fn transform(
    e: &mut Element,
    old: &Element,
    pivot: Point,
    scale: Point,
    delta: Point,
    multi: bool,
) {
    let map = |p: Point| {
        [0, 1].map(|k| {
            (pivot[k] + (p[k] - pivot[k]) * scale[k] + delta[k]).clamp(0., [WIDTH, HEIGHT][k])
        })
    };
    if old.from.is_none() {
        e.a = map(old.a);
    }
    if old.to.is_none() {
        e.b = map(old.b);
    }
    for (p, q) in e.points.iter_mut().zip(&old.points) {
        *p = map(*q);
    }
    if multi || e.kind == Kind::Text {
        e.font_size = (old.font_size * scale[0].min(scale[1])).clamp(8., 72.);
    }
}
