//! Lines up what a drag moves with what stays in place: edges and centers of
//! shapes and labels, equal distances between them, and the ends of arrows.
use super::*;

type Bounds = (Point, Point);

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Guide {
    // The coordinate the line holds fixed: 0 for a vertical line, 1 for a level one.
    axis: usize,
    position: f64,
    start: f64,
    end: f64,
    // One of several equal distances instead of a shared edge.
    gap: bool,
}
impl Guide {
    fn along(axis: usize, from: Point, to: Point) -> Self {
        let other = 1 - axis;
        Self {
            axis,
            position: from[axis],
            start: from[other].min(to[other]),
            end: from[other].max(to[other]),
            gap: false,
        }
    }
}

/// Positions measured once when a drag starts, so snapping never accumulates.
#[derive(Default)]
pub(super) struct Rest {
    boxes: Vec<Bounds>,
    ends: Vec<Point>,
    own: Option<Bounds>,
    own_ends: Vec<Point>,
}

struct Offer {
    delta: f64,
    distance: f64,
    // The shared coordinate, then the still and the moving extent along the line.
    line: Option<(f64, [f64; 2], [f64; 2])>,
}
/// Keeps the nearest match on each axis.
struct Fit {
    radius: f64,
    room: [[f64; 2]; 2],
    best: [Option<Offer>; 2],
}
impl Fit {
    fn new(radius: f64, room: [[f64; 2]; 2]) -> Self {
        Self { radius, room, best: [None, None] }
    }
    fn offer(&mut self, k: usize, offer: Offer) {
        if offer.delta.abs() > self.radius
            || !(self.room[k][0]..=self.room[k][1]).contains(&offer.delta)
        {
            return;
        }
        let score = |o: &Offer| (o.delta.abs(), o.distance);
        if self.best[k].as_ref().is_none_or(|best| score(&offer) < score(best)) {
            self.best[k] = Some(offer);
        }
    }
    fn line(&mut self, k: usize, moving: f64, target: f64, still: [f64; 2], own: [f64; 2]) {
        let distance = ((still[0] + still[1]) - (own[0] + own[1])).abs() / 2.;
        let line = Some((target, still, own));
        self.offer(k, Offer { delta: target - moving, distance, line });
    }
    fn finish(self) -> (Point, Vec<Guide>) {
        let shift = [0, 1].map(|k| self.best[k].as_ref().map_or(0., |o| o.delta));
        let guides = self
            .best
            .iter()
            .enumerate()
            .filter_map(|(axis, offer)| {
                let (position, still, own) = offer.as_ref()?.line?;
                let moved = shift[1 - axis];
                Some(Guide {
                    axis,
                    position,
                    start: still[0].min(own[0] + moved),
                    end: still[1].max(own[1] + moved),
                    gap: false,
                })
            })
            .collect();
        (shift, guides)
    }
}

/// The boxes beside `own` along axis `k`, and every clear gap in that row.
struct Row {
    before: Option<Bounds>,
    after: Option<Bounds>,
    gaps: Vec<(Bounds, Bounds)>,
}
impl Row {
    fn new(boxes: &[Bounds], own: Bounds, k: usize, slack: f64) -> Self {
        let other = 1 - k;
        let mut row: Vec<_> = boxes
            .iter()
            .copied()
            .filter(|b| b.0[other] < own.1[other] && b.1[other] > own.0[other])
            .collect();
        row.sort_by(|a, b| a.0[k].total_cmp(&b.0[k]));
        let gaps = row
            .iter()
            .filter_map(|b| {
                let next = row.get(row.partition_point(|c| c.0[k] < b.1[k]))?;
                (next.0[k] - b.1[k] >= 1.).then_some((*b, *next))
            })
            .collect();
        Self {
            before: row
                .iter()
                .filter(|b| b.1[k] <= own.0[k] + slack)
                .max_by(|a, b| a.1[k].total_cmp(&b.1[k]))
                .copied(),
            after: row.iter().find(|b| b.0[k] >= own.1[k] - slack).copied(),
            gaps,
        }
    }
    fn offers(&self, own: Bounds, k: usize) -> Vec<f64> {
        let mut deltas = Vec::new();
        if let (Some(before), Some(after)) = (self.before, self.after) {
            if after.0[k] - before.1[k] > own.1[k] - own.0[k] {
                deltas.push((before.1[k] + after.0[k] - own.0[k] - own.1[k]) / 2.);
            }
        }
        for (a, b) in &self.gaps {
            let gap = b.0[k] - a.1[k];
            // The gap that starts at `before` is the one `own` sits in.
            if let Some(before) = self.before.filter(|before| before != a) {
                deltas.push(before.1[k] + gap - own.0[k]);
            }
            if let Some(after) = self.after.filter(|after| after != b) {
                deltas.push(after.0[k] - gap - own.1[k]);
            }
        }
        deltas
    }
    /// A line across each gap that equals one beside `own`.
    fn guides(&self, own: Bounds, k: usize) -> Vec<Guide> {
        let other = 1 - k;
        let size = |a: &Bounds, b: &Bounds| b.0[k] - a.1[k];
        let sides: Vec<_> = [
            self.before.map(|before| (before, own)),
            self.after.map(|after| (own, after)),
        ]
        .into_iter()
        .flatten()
        .filter(|(a, b)| size(a, b) >= 1.)
        .collect();
        let mut equal: Vec<(Bounds, Bounds)> = Vec::new();
        for side in &sides {
            let matches: Vec<_> = sides
                .iter()
                .chain(&self.gaps)
                .filter(|pair| *pair != side)
                .filter(|(a, b)| Some(*a) != self.before || Some(*b) != self.after)
                .filter(|(a, b)| (size(a, b) - size(&side.0, &side.1)).abs() < 0.01)
                .collect();
            if matches.is_empty() {
                continue;
            }
            for pair in matches.into_iter().chain([side]) {
                if !equal.contains(pair) {
                    equal.push(*pair);
                }
            }
        }
        equal
            .iter()
            .map(|(a, b)| Guide {
                axis: other,
                position: (a.0[other].max(b.0[other]) + a.1[other].min(b.1[other])) / 2.,
                start: a.1[k],
                end: b.0[k],
                gap: true,
            })
            .collect()
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Top => Side::Bottom,
        Side::Right => Side::Left,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
    }
}
// The middle of a side is stored as the plain pinned side.
fn along_side(at: f64) -> Option<f64> {
    ((at - 0.5).abs() > 1e-9).then_some(at)
}
/// Puts one end of an arrow at `p`, attached to `target` when there is one.
pub(super) fn place(e: &mut Element, start: bool, p: Point, target: Option<u32>, side: Option<Side>, at: Option<f64>) {
    if start {
        (e.a, e.from, e.from_side, e.from_at) = (p, target, side, at);
    } else {
        (e.b, e.to, e.to_side, e.to_at) = (p, target, side, at);
    }
}

impl Model {
    fn arrow_ends(&self, skip: &[usize]) -> Vec<Point> {
        self.document
            .0
            .iter()
            .enumerate()
            .filter(|(i, e)| e.kind == Kind::Arrow && !skip.contains(i))
            .flat_map(|(_, e)| <[Point; 2]>::from(e.ends(&self.document.0)))
            .collect()
    }
    /// Everything the selection can line up with. Labels count as boxes, and
    /// arrows line up with each other only when no box moves with them.
    pub(super) fn rest(&self) -> Rest {
        let mut rest = Rest::default();
        for (i, e) in self.document.0.iter().enumerate() {
            if !e.kind.shape() && (e.kind != Kind::Text || e.text.is_empty()) {
                continue;
            }
            let (lo, hi) = self.bounds(i);
            if self.selected.contains(&i) {
                let own = rest.own.get_or_insert((lo, hi));
                for k in 0..2 {
                    own.0[k] = own.0[k].min(lo[k]);
                    own.1[k] = own.1[k].max(hi[k]);
                }
            } else {
                rest.boxes.push((lo, hi));
            }
        }
        if rest.own.is_none() {
            rest.ends = self.arrow_ends(&self.selected);
            for e in self.selected.iter().map(|&i| &self.document.0[i]) {
                if e.kind == Kind::Arrow {
                    // An attached end stays with its shape.
                    rest.own_ends.extend(e.from.is_none().then_some(e.a));
                    rest.own_ends.extend(e.to.is_none().then_some(e.b));
                }
            }
        }
        rest
    }
    /// The arrow whose end follows the pointer, and whether it is its start.
    pub(super) fn moving_end(&self) -> Option<(usize, bool)> {
        let i = self.single_selection()?;
        match self.drag.as_ref()?.motion {
            Motion::Create if self.document.0[i].kind == Kind::Arrow => Some((i, false)),
            Motion::Endpoint(start) => Some((i, start)),
            _ => None,
        }
    }
    /// `tolerance` is how near a match must be to snap; none turns guides off.
    pub(super) fn drag_pointer(&mut self, mut p: Point, constrain: bool, tolerance: Option<f64>) {
        self.guides.clear();
        if let Some(radius) = tolerance {
            self.align_move(&mut p, radius);
        }
        self.update(p, constrain);
        if let (Some(radius), Some((i, start))) = (tolerance, self.moving_end()) {
            match self.snap {
                Some((j, None)) => self.straighten(i, start, j, p, radius),
                None if !constrain => {
                    let ends = &self.drag.as_ref().unwrap().rest.ends;
                    let (p, guides) = aim(p, radius, Some(self.origin(i, start)), ends);
                    self.guides = guides;
                    place(&mut self.document.0[i], start, p, None, None, None);
                }
                _ => (),
            }
        }
    }
    /// Where the arrow tool would start at `p`: attached to a shape or text, or in line
    /// with the end of another arrow.
    pub(super) fn aim_start(&mut self, p: Point, tolerance: Option<f64>) -> Point {
        self.guides.clear();
        self.snap = self.attach(p);
        let Some(radius) = tolerance.filter(|_| self.snap.is_none()) else {
            return p;
        };
        let (p, guides) = aim(p, radius, None, &self.arrow_ends(&[]));
        self.guides = guides;
        p
    }
    fn align_move(&mut self, p: &mut Point, radius: f64) {
        let Some(g) = &self.drag else { return };
        let Motion::Move { min, max } = g.motion else {
            return;
        };
        for k in 0..2 {
            p[k] = p[k].clamp(min[k], max[k]);
        }
        let moved = [p[0] - g.at[0], p[1] - g.at[1]];
        let shifted = |q: Point, by: Point| [q[0] + by[0], q[1] + by[1]];
        let mut fit = Fit::new(radius, [0, 1].map(|k| [min[k] - p[k], max[k] - p[k]]));
        let Some((lo, hi)) = g.rest.own else {
            for own in g.rest.own_ends.iter().map(|&q| shifted(q, moved)) {
                for still in &g.rest.ends {
                    for k in 0..2 {
                        fit.line(k, own[k], still[k], [still[1 - k]; 2], [own[1 - k]; 2]);
                    }
                }
            }
            let (shift, guides) = fit.finish();
            *p = shifted(*p, shift);
            self.guides = guides;
            return;
        };
        let own = (shifted(lo, moved), shifted(hi, moved));
        for k in 0..2 {
            let other = 1 - k;
            for (a, b) in &g.rest.boxes {
                // Match centers to centers and edges to either edge.
                for (moving, target) in [
                    ((own.0[k] + own.1[k]) / 2., (a[k] + b[k]) / 2.),
                    (own.0[k], a[k]),
                    (own.1[k], b[k]),
                    (own.0[k], b[k]),
                    (own.1[k], a[k]),
                ] {
                    fit.line(k, moving, target, [a[other], b[other]], [own.0[other], own.1[other]]);
                }
            }
            for delta in Row::new(&g.rest.boxes, own, k, radius).offers(own, k) {
                // On a tie the shared edge wins; the equal gaps still show below.
                fit.offer(k, Offer { delta, distance: f64::INFINITY, line: None });
            }
        }
        let (shift, mut guides) = fit.finish();
        let own = (shifted(own.0, shift), shifted(own.1, shift));
        for k in 0..2 {
            guides.extend(Row::new(&g.rest.boxes, own, k, 0.01).guides(own, k));
        }
        *p = shifted(*p, shift);
        self.guides = guides;
    }
    /// Levels an arrow end attached to shape `j` with the arrow's other end, or
    /// with the point in the other shape where the drawing began.
    fn straighten(&mut self, i: usize, start: bool, j: usize, p: Point, radius: f64) {
        let press = self.drag.as_ref().and_then(|g| g.floating.then_some(g.at));
        let origin = self.origin(i, start);
        let part = |line: Point, (lo, hi): Bounds, k: usize| {
            Some((line[k] - lo[k]) / (hi[k] - lo[k])).filter(|at| *at > 0. && *at < 1.)
        };
        let (lo, hi) = self.document.0[j].frame();
        let through = |line: Point| {
            (0..2)
                .filter(|&k| (p[k] - line[k]).abs() <= radius)
                .filter_map(|k| {
                    let other = 1 - k;
                    let side = match (k, line[other] < lo[other], line[other] > hi[other]) {
                        (0, true, _) => Side::Top,
                        (0, _, true) => Side::Bottom,
                        (_, true, _) => Side::Left,
                        (_, _, true) => Side::Right,
                        _ => return None,
                    };
                    Some((k, side, part(line, (lo, hi), k)?))
                })
                .min_by(|a, b| (p[a.0] - line[a.0]).abs().total_cmp(&(p[b.0] - line[b.0]).abs()))
        };
        let shape = &self.document.0[j];
        let (id, reach) = (shape.id, |side, at| shape.anchor_at(side, along_side(at)));
        if let Some((k, side, at)) = through(origin) {
            let end = reach(side, at);
            self.guides = vec![Guide::along(k, origin, end)];
            // Centers already in line need no pin: the end keeps following them.
            if along_side(at).is_some() {
                place(&mut self.document.0[i], start, end, Some(id), Some(side), along_side(at));
            }
            return;
        }
        let Some((line, (k, side, at))) = press.and_then(|line| Some((line, through(line)?))) else {
            return;
        };
        let from = self.document.0[i].from;
        let Some(tail) = self.document.0.iter().position(|e| Some(e.id) == from) else {
            return;
        };
        let Some(tail_at) = part(line, self.document.0[tail].frame(), k) else {
            return;
        };
        let end = reach(side, at);
        let tail_end = self.document.0[tail].anchor_at(opposite(side), along_side(tail_at));
        self.guides = vec![Guide::along(k, tail_end, end)];
        let e = &mut self.document.0[i];
        (e.from_side, e.from_at) = (Some(opposite(side)), along_side(tail_at));
        place(e, start, end, Some(id), Some(side), along_side(at));
    }
}

/// A free arrow end moved level with the arrow's other end or in line with the
/// end of another arrow.
fn aim(p: Point, radius: f64, origin: Option<Point>, ends: &[Point]) -> (Point, Vec<Guide>) {
    let mut fit = Fit::new(radius, [[f64::NEG_INFINITY, f64::INFINITY]; 2]);
    for k in 0..2 {
        let other = 1 - k;
        // An arrow this short has no direction to hold yet.
        let own = origin.filter(|q| (p[other] - q[other]).abs() > radius * 2.);
        for still in ends.iter().chain(&own) {
            fit.line(k, p[k], still[k], [still[other]; 2], [p[other]; 2]);
        }
    }
    let (shift, guides) = fit.finish();
    ([p[0] + shift[0], p[1] + shift[1]], guides)
}

pub(super) unsafe fn paint_guides(guides: &[Guide], zoom: f64) {
    for g in guides {
        let point = |along: f64, off: f64| {
            if g.axis == 0 {
                NSPoint::new(g.position + off, along)
            } else {
                NSPoint::new(along, g.position + off)
            }
        };
        let path = NSBezierPath::bezierPath();
        path.setLineWidth(1. / zoom);
        if g.gap {
            let tick = 4. / zoom;
            path.moveToPoint(point(g.start, 0.));
            path.lineToPoint(point(g.end, 0.));
            for at in [g.start, g.end] {
                path.moveToPoint(point(at, -tick));
                path.lineToPoint(point(at, tick));
            }
        } else {
            path.moveToPoint(point(g.start - 7. / zoom, 0.));
            path.lineToPoint(point(g.end + 7. / zoom, 0.));
            let dash = [5. / zoom, 3. / zoom];
            path.setLineDash_count_phase(dash.as_ptr(), 2, 0.);
        }
        color("#E43C76").setStroke();
        path.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEAR: Option<f64> = Some(5.);

    fn shape(id: u32, a: Point, b: Point) -> Element {
        let mut e = Element::new(id, Kind::Rect, a);
        e.b = b;
        e
    }
    fn model(items: Vec<Element>) -> Model {
        Model {
            document: Diagram(items),
            selected: vec![],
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
    fn pair() -> Model {
        let mut oval = shape(20, [180., 150.], [260., 190.]);
        oval.kind = Kind::Ellipse;
        model(vec![shape(10, [100., 90.], [20., 30.]), oval])
    }
    fn gaps(m: &Model) -> Vec<(f64, f64)> {
        let mut gaps: Vec<_> = m.guides.iter().filter(|g| g.gap).map(|g| (g.start, g.end)).collect();
        gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
        gaps
    }
    fn draw(m: &mut Model, from: Point, to: Point) -> usize {
        m.command(ARROW_TOOL);
        let from = m.aim_start(from, NEAR);
        m.start(from);
        m.drag_pointer(to, false, NEAR);
        m.document.0.len() - 1
    }

    #[test]
    fn guides_match_edges_and_centers_then_disappear_on_release() {
        for (y, target, center) in [(177., 150., 180.), (168., 170., 170.), (158., 190., 160.)] {
            let mut m = pair();
            let before = m.document.clone();
            m.start([60., 60.]);
            m.drag_pointer([63., y], false, NEAR);
            assert_eq!(m.guides.len(), 1);
            assert_eq!((m.guides[0].axis, m.guides[0].position), (1, target));
            assert_eq!(m.document.0[0].center(), [63., center]);
            m.end();
            assert!(m.drag.is_none() && m.guides.is_empty());
            m.command(7);
            assert_eq!(m.document, before);
        }
    }

    #[test]
    fn guides_release_without_drift_and_respect_zoom_and_option() {
        let mut m = pair();
        m.start([60., 60.]);
        for (radius, expected) in [
            (Some(5.), [140., 170.]),
            (Some(2.5), [137., 167.]),
            (Some(5.), [140., 170.]),
            (None, [137., 167.]),
        ] {
            m.drag_pointer([137., 167.], false, radius);
            assert_eq!(m.document.0[0].center(), expected);
            assert_eq!(m.guides.len(), if expected[0] == 140. { 2 } else { 0 });
        }
    }

    #[test]
    fn selection_moves_as_one_and_does_not_snap_to_itself() {
        let mut m = pair();
        m.selected = vec![0, 1];
        m.start([60., 60.]);
        m.drag_pointer([62., 63.], false, NEAR);
        assert_eq!(m.document.0[0].center(), [62., 63.]);
        assert_eq!(m.document.0[1].center(), [222., 173.]);
        assert!(m.guides.is_empty());
    }

    #[test]
    fn labels_line_up_with_shapes_and_shapes_with_labels() {
        let mut label = Element::new(2, Kind::Text, [300., 300.]);
        label.text = "Skills".into();
        let mut m = model(vec![shape(1, [40., 40.], [240., 120.]), label]);
        let center = |m: &Model, i| {
            let (a, b) = m.bounds(i);
            [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.]
        };
        let [x, y] = center(&m, 1);
        m.start([x, y]);
        m.drag_pointer([143., 250.], false, NEAR);
        assert!((center(&m, 1)[0] - 140.).abs() < 1e-6 && m.guides.len() == 1);
        // The left edges line up as well.
        m.drag_pointer([42. + m.bounds(1).1[0] - center(&m, 1)[0], 250.], false, NEAR);
        assert!((m.bounds(1).0[0] - 40.).abs() < 1e-6);
        m.end();

        m.start([140., 80.]);
        m.drag_pointer([143., 600.], false, NEAR);
        assert!((m.document.0[0].a[0] - 40.).abs() < 1e-6 && m.guides.len() == 1);
    }

    #[test]
    fn equal_distances_snap_between_after_and_before_neighbours() {
        let row = |x: f64| {
            let mut m = model(vec![
                shape(1, [100., 100.], [160., 160.]),
                shape(2, [200., 104.], [260., 150.]),
                shape(3, [600., 98.], [660., 170.]),
                shape(4, [x, 400.], [x + 50., 430.]),
            ]);
            m.start([x + 25., 415.]);
            m.drag_pointer([x + 25., 133.], false, NEAR);
            m
        };
        // 40 between the first two, so 40 after the second...
        let m = row(303.);
        assert_eq!(m.document.0[3].a[0], 300.);
        assert_eq!(gaps(&m), [(160., 200.), (260., 300.)]);
        // ...40 before the third...
        let m = row(508.);
        assert_eq!(m.document.0[3].a[0], 510.);
        assert_eq!(gaps(&m), [(160., 200.), (560., 600.)]);
        // ...or midway between the two neighbours.
        let m = row(402.);
        assert_eq!(m.document.0[3].a[0], 405.);
        assert_eq!(gaps(&m), [(260., 405.), (455., 600.)]);
        let m = row(350.);
        assert!(m.document.0[3].a[0] == 350. && gaps(&m).is_empty());
    }

    #[test]
    fn equal_distances_work_in_columns_and_ignore_other_rows() {
        let mut m = model(vec![
            shape(1, [100., 100.], [180., 140.]),
            shape(2, [110., 170.], [190., 210.]),
            shape(3, [500., 100.], [560., 500.]),
            shape(4, [300., 240.], [395., 280.]),
        ]);
        m.start([350., 260.]);
        m.drag_pointer([157., 262.], false, NEAR);
        assert_eq!(m.document.0[3].a[1], 240.);
        let lines: Vec<_> = m.guides.iter().filter(|g| g.gap).collect();
        assert!(lines.len() == 2 && lines.iter().all(|g| g.axis == 0));
        assert_eq!(gaps(&m), [(140., 170.), (210., 240.)]);
    }

    #[test]
    fn arrow_ends_line_up_with_themselves_and_other_arrows() {
        let mut m = model(vec![]);
        let i = draw(&mut m, [100., 100.], [300., 103.]);
        assert_eq!(m.document.0[i].b, [300., 100.]);
        assert_eq!((m.guides.len(), m.guides[0].axis), (1, 1));
        m.end();
        // The second arrow starts below the first one's start and ends below its end.
        let i = draw(&mut m, [103., 200.], [297., 240.]);
        assert_eq!((m.document.0[i].a, m.document.0[i].b), ([100., 200.], [300., 240.]));
        // Option and Shift leave the pointer alone.
        m.drag_pointer([297., 240.], false, None);
        assert!(m.document.0[i].b == [297., 240.] && m.guides.is_empty());
        m.end();
        // A whole arrow lines up too; the ends of attached arrows count as they look.
        m.start([200., 100.]);
        m.drag_pointer([500., 138.], false, NEAR);
        assert_eq!((m.document.0[0].a, m.document.0[0].b), ([400., 138.], [600., 138.]));
        m.drag_pointer([397., 138.], false, NEAR);
        assert_eq!((m.document.0[0].a, m.document.0[0].b), ([297., 138.], [497., 138.]));
    }

    #[test]
    fn a_connected_arrow_levels_away_from_the_middle_of_a_side() {
        let boxes = || vec![shape(1, [40., 40.], [140., 100.]), shape(2, [300., 60.], [400., 200.])];
        // The centers are at 70 and 130: the end meets the second shape at 70.
        let mut m = model(boxes());
        let i = draw(&mut m, [90., 70.], [340., 73.]);
        let arrow = &m.document.0[i];
        assert_eq!((arrow.from_side, arrow.to, arrow.to_side), (None, Some(2), Some(Side::Left)));
        assert_eq!(arrow.ends(&m.document.0), ([140., 70.], [300., 70.]));
        assert_eq!((m.guides.len(), m.guides[0].position), (1, 70.));
        // Moving on releases the pin, and Option never sets it.
        m.drag_pointer([340., 130.], false, NEAR);
        assert!(m.document.0[i].to_side.is_none() && m.guides.is_empty());
        m.drag_pointer([340., 73.], false, None);
        assert!(m.document.0[i].to_side.is_none());
        m.end();

        // Drawn level from anywhere in the first shape, both ends stay level.
        let mut m = model(boxes());
        let i = draw(&mut m, [90., 88.], [340., 90.]);
        assert_eq!(m.document.0[i].ends(&m.document.0), ([140., 88.], [300., 88.]));
        assert_eq!(m.document.validate().ok(), Some(()));
        m.drag_pointer([340., 150.], false, NEAR);
        let arrow = &m.document.0[i];
        assert!(arrow.from_side.is_none() && arrow.from_at.is_none() && arrow.to_at.is_none());
        m.end();

        // A vertical arrow from a free start meets the top edge.
        let mut m = model(boxes());
        let i = draw(&mut m, [320., 10.], [323., 100.]);
        assert_eq!(m.document.0[i].ends(&m.document.0), ([320., 10.], [320., 60.]));
        m.end();
        // The fraction stays with the shape when it moves, also after undo and redo.
        let drawn = m.document.clone();
        m.start([350., 130.]);
        m.update([370., 230.], false);
        m.end();
        assert_eq!(m.document.0[i].ends(&m.document.0).1, [340., 160.]);
        m.command(7);
        assert_eq!(m.document, drawn);
    }

    #[test]
    fn centers_in_line_keep_following_each_other() {
        let mut m = model(vec![shape(1, [40., 40.], [140., 100.]), shape(2, [300., 20.], [400., 120.])]);
        let i = draw(&mut m, [90., 72.], [340., 68.]);
        let arrow = &m.document.0[i];
        assert_eq!((arrow.from_side, arrow.to_side, arrow.to), (None, None, Some(2)));
        assert_eq!(m.guides.len(), 1);
    }
}
