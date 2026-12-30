//! The composer's headless drawing kernel (composer plan, phase 3 part 1).
//!
//! A [`Sketch`] holds the entities drawn in the subassembly window, in the
//! same [`Entity`] type the subassembly file keeps (Q5), so `entities()`
//! feeds `Subassembly::from_geometry` and the polyline conversion directly.
//! It has no window and no OCS: the tools (line, polyline, circle, arc,
//! fillet, offset), the snaps and undo/redo are plain functions on points.
//!
//! Curves (arcs, circles) stay exact while drawing; each carries the number
//! of straight segments the corridor sees (default 8, adjustable per curve
//! with [`Sketch::set_segments`]). [`flatten`] gives those vertices.
//!
//! Conventions: arcs run counter-clockwise from `start_angle` to
//! `end_angle` (degrees). Snaps use priority End, Intersection, Mid,
//! Center, Nearest. Offsets are by a distance towards a picked side point.
//! Offsetting a polyline joins neighbours with mitres and does not trim
//! self-crossings (a large offset of a tight corner can cross itself).

use civil_engine::subassembly::Entity;

/// Straight segments a new curve gets.
pub const DEFAULT_SEGMENTS: u32 = 8;
/// Two numbers closer than this are equal.
const EPS: f64 = 1e-9;

pub type P = [f64; 2];

/// What a snap found, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SnapKind {
    End,
    Intersection,
    Mid,
    Center,
    Nearest,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    pub kind: SnapKind,
    pub point: P,
}

/// The drawing, with undo and redo (whole-drawing snapshots: a subassembly
/// is a few dozen entities).
#[derive(Debug, Clone)]
pub struct Sketch {
    entities: Vec<Entity>,
    /// Segments a newly drawn curve gets.
    default_segments: u32,
    undo: Vec<Vec<Entity>>,
    redo: Vec<Vec<Entity>>,
}

impl Default for Sketch {
    fn default() -> Self {
        Self::new()
    }
}

impl Sketch {
    pub fn new() -> Self {
        Self { entities: Vec::new(), default_segments: DEFAULT_SEGMENTS, undo: Vec::new(), redo: Vec::new() }
    }

    /// Start from geometry read from a subassembly file. Not undoable.
    pub fn from_entities(entities: Vec<Entity>) -> Self {
        Self { entities, ..Self::new() }
    }

    pub fn entities(&self) -> &[Entity] {
        &self.entities
    }

    pub fn default_segments(&self) -> u32 {
        self.default_segments
    }

    /// Segments for curves drawn from now on (at least 1).
    pub fn set_default_segments(&mut self, n: u32) -> Result<(), String> {
        if n == 0 {
            return Err("A curve needs at least 1 segment".into());
        }
        self.default_segments = n;
        Ok(())
    }

    fn checkpoint(&mut self) {
        self.undo.push(self.entities.clone());
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undo the last change; false when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(std::mem::replace(&mut self.entities, prev));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(&mut self.entities, next));
                true
            }
            None => false,
        }
    }

    fn get(&self, i: usize) -> Result<&Entity, String> {
        self.entities.get(i).ok_or_else(|| format!("There is no entity {}", i + 1))
    }

    // ---- drawing tools ----

    /// Draw a line; returns its index.
    pub fn add_line(&mut self, start: P, end: P) -> Result<usize, String> {
        finite(&[start, end])?;
        if same(start, end) {
            return Err("A line needs two different points".into());
        }
        self.checkpoint();
        self.entities.push(Entity::Line { start, end });
        Ok(self.entities.len() - 1)
    }

    /// Draw a polyline through `vertices`; a closed one joins the last
    /// vertex back to the first.
    pub fn add_polyline(&mut self, vertices: &[P], closed: bool) -> Result<usize, String> {
        finite(vertices)?;
        let mut v = vertices.to_vec();
        // A closed polyline may repeat its first vertex; keep one copy.
        if closed && v.len() >= 2 && same(v[0], v[v.len() - 1]) {
            v.pop();
        }
        if v.len() < 2 || (closed && v.len() < 3) {
            return Err(format!("A {}polyline needs at least {} vertices", if closed { "closed " } else { "" }, if closed { 3 } else { 2 }));
        }
        for i in 1..v.len() {
            if same(v[i - 1], v[i]) {
                return Err(format!("The polyline has the same point twice at vertex {}", i + 1));
            }
        }
        if closed && same(v[v.len() - 1], v[0]) {
            return Err("The polyline has the same point twice at its closing vertex".into());
        }
        self.checkpoint();
        self.entities.push(Entity::Polyline { vertices: v, closed });
        Ok(self.entities.len() - 1)
    }

    /// Draw several polylines as one undoable step (a batch of lines
    /// brought in from the OCS drawing). All or nothing: one that is refused
    /// leaves the drawing and its history as they were.
    pub fn add_polylines(&mut self, lines: &[(Vec<P>, bool)]) -> Result<(), String> {
        if lines.is_empty() {
            return Err("There are no lines to add".into());
        }
        let backup = self.clone();
        let first = self.undo.len();
        for (vertices, closed) in lines {
            if let Err(error) = self.add_polyline(vertices, *closed) {
                *self = backup;
                return Err(error);
            }
        }
        // Each line checkpointed; the first holds the drawing as it was.
        self.undo.truncate(first + 1);
        Ok(())
    }

    pub fn add_circle(&mut self, center: P, radius: f64) -> Result<usize, String> {
        finite(&[center])?;
        if !(radius.is_finite() && radius > EPS) {
            return Err("A circle needs a radius above zero".into());
        }
        self.checkpoint();
        self.entities.push(Entity::Circle { center, radius, segments: self.default_segments.max(3) });
        Ok(self.entities.len() - 1)
    }

    /// Draw a counter-clockwise arc from `start_angle` to `end_angle`.
    pub fn add_arc(&mut self, center: P, radius: f64, start_angle: f64, end_angle: f64) -> Result<usize, String> {
        finite(&[center])?;
        if !(radius.is_finite() && radius > EPS) {
            return Err("An arc needs a radius above zero".into());
        }
        if !start_angle.is_finite() || !end_angle.is_finite() {
            return Err("An arc angle is not a finite number".into());
        }
        if (end_angle - start_angle).rem_euclid(360.0) <= EPS {
            return Err("The arc starts and ends at the same angle (draw a circle instead)".into());
        }
        self.checkpoint();
        self.entities.push(Entity::Arc { center, radius, start_angle, end_angle, segments: self.default_segments });
        Ok(self.entities.len() - 1)
    }

    /// An arc through three points (start, a point on it, end), the usual
    /// way to pick one. Collinear points are refused.
    pub fn add_arc_3pt(&mut self, a: P, b: P, c: P) -> Result<usize, String> {
        finite(&[a, b, c])?;
        let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
        if d.abs() <= EPS {
            return Err("The three points are in a line, so there is no arc".into());
        }
        let (a2, b2, c2) = (dot(a, a), dot(b, b), dot(c, c));
        let center = [
            (a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / d,
            (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / d,
        ];
        let radius = dist(center, a);
        let ang = |p: P| (p[1] - center[1]).atan2(p[0] - center[0]).to_degrees();
        let (sa, sb, sc) = (ang(a), ang(b), ang(c));
        // Counter-clockwise from a to c passes b, or else go from c to a.
        let (start, end) =
            if (sb - sa).rem_euclid(360.0) < (sc - sa).rem_euclid(360.0) { (sa, sc) } else { (sc, sa) };
        self.add_arc(center, radius, start, end)
    }

    /// Set the straight segments the corridor sees an arc or circle as.
    pub fn set_segments(&mut self, index: usize, n: u32) -> Result<(), String> {
        let min = match self.get(index)? {
            Entity::Arc { .. } => 1,
            Entity::Circle { .. } => 3,
            _ => return Err(format!("Entity {} is not a curve", index + 1)),
        };
        if n < min {
            return Err(format!("This curve needs at least {min} segments"));
        }
        self.checkpoint();
        match &mut self.entities[index] {
            Entity::Arc { segments, .. } | Entity::Circle { segments, .. } => *segments = n,
            _ => unreachable!(),
        }
        Ok(())
    }

    pub fn delete(&mut self, index: usize) -> Result<(), String> {
        self.get(index)?;
        self.checkpoint();
        self.entities.remove(index);
        Ok(())
    }

    /// Round the corner of two lines with an arc of `radius`. Both lines
    /// are cut back to the tangent points, keeping their ends farther from
    /// the corner; the arc is added last. Returns the arc's index.
    ///
    /// Refused: not two different lines, parallel (or in-line) lines, a
    /// radius of zero or less, or a radius too big for the shorter line.
    pub fn fillet(&mut self, first: usize, second: usize, radius: f64) -> Result<usize, String> {
        if first == second {
            return Err("A fillet needs two different lines".into());
        }
        let (a1, b1) = line_ends(self.get(first)?).ok_or("A fillet needs two lines")?;
        let (a2, b2) = line_ends(self.get(second)?).ok_or("A fillet needs two lines")?;
        if !(radius.is_finite() && radius > EPS) {
            return Err("The fillet radius must be above zero".into());
        }
        let d1 = sub(b1, a1);
        let d2 = sub(b2, a2);
        let den = cross(d1, d2);
        if den.abs() <= EPS * len(d1) * len(d2) {
            return Err("The lines are parallel, so there is no corner to round".into());
        }
        let t = cross(sub(a2, a1), d2) / den;
        let corner = [a1[0] + d1[0] * t, a1[1] + d1[1] * t];
        // The ends kept: farther from the corner.
        let far = |a: P, b: P| if dist(a, corner) >= dist(b, corner) { a } else { b };
        let (k1, k2) = (far(a1, b1), far(a2, b2));
        let (l1, l2) = (dist(k1, corner), dist(k2, corner));
        if l1 <= EPS || l2 <= EPS {
            return Err("A line ends at the corner, so there is nothing to round".into());
        }
        let u1 = [(k1[0] - corner[0]) / l1, (k1[1] - corner[1]) / l1];
        let u2 = [(k2[0] - corner[0]) / l2, (k2[1] - corner[1]) / l2];
        let cos_t = (u1[0] * u2[0] + u1[1] * u2[1]).clamp(-1.0, 1.0);
        let theta = cos_t.acos(); // angle between the lines at the corner
        if theta <= 1e-7 || (std::f64::consts::PI - theta) <= 1e-7 {
            return Err("The lines are in line, so there is no corner to round".into());
        }
        let tangent = radius / (theta / 2.0).tan();
        if tangent > l1 + EPS || tangent > l2 + EPS {
            return Err(format!(
                "The fillet radius {radius} is too big: it needs {tangent:.4} of each line and they have {:.4} and {:.4}",
                l1, l2
            ));
        }
        let t1 = [corner[0] + u1[0] * tangent, corner[1] + u1[1] * tangent];
        let t2 = [corner[0] + u2[0] * tangent, corner[1] + u2[1] * tangent];
        let bis = [u1[0] + u2[0], u1[1] + u2[1]];
        let bl = len(bis);
        let reach = radius / (theta / 2.0).sin();
        let center = [corner[0] + bis[0] / bl * reach, corner[1] + bis[1] / bl * reach];
        let ang = |p: P| {
            let a = (p[1] - center[1]).atan2(p[0] - center[0]).to_degrees().rem_euclid(360.0);
            // rem_euclid of a tiny negative angle rounds up to 360.
            if a >= 360.0 { 0.0 } else { a }
        };
        let (s, e) = (ang(t1), ang(t2));
        // The short way round, counter-clockwise.
        let (start_angle, end_angle) = if (e - s).rem_euclid(360.0) <= 180.0 { (s, e) } else { (e, s) };
        self.checkpoint();
        // Each line keeps its drawing direction (its kept end stays first
        // or last as it was), so a polyline-like chain still reads in order.
        let cut = |a: P, k: P, t: P| if same(k, a) { Entity::Line { start: k, end: t } } else { Entity::Line { start: t, end: k } };
        self.entities[first] = cut(a1, k1, t1);
        self.entities[second] = cut(a2, k2, t2);
        self.entities.push(Entity::Arc {
            center,
            radius,
            start_angle,
            end_angle,
            segments: self.default_segments,
        });
        Ok(self.entities.len() - 1)
    }

    /// Copy an entity `distance` away, on the side of `towards`; returns
    /// the copy's index.
    ///
    /// A line moves parallel; a circle or arc changes radius (an inward
    /// offset needs a radius left above zero); a polyline moves each segment
    /// and joins neighbours with mitres. Refused: a distance of zero or
    /// less, or `towards` on the entity itself.
    pub fn offset(&mut self, index: usize, distance: f64, towards: P) -> Result<usize, String> {
        if !(distance.is_finite() && distance > EPS) {
            return Err("The offset distance must be above zero".into());
        }
        finite(&[towards])?;
        let new = match self.get(index)? {
            Entity::Line { start, end } => {
                let side = side_of(*start, *end, towards)?;
                let n = normal(*start, *end, side * distance);
                Entity::Line { start: add(*start, n), end: add(*end, n) }
            }
            Entity::Polyline { vertices, closed } => offset_polyline(vertices, *closed, distance, towards)?,
            Entity::Circle { center, radius, segments } => {
                let d = dist(*center, towards);
                if (d - radius).abs() <= EPS {
                    return Err("The side point is on the circle".into());
                }
                let r = if d < *radius { radius - distance } else { radius + distance };
                if r <= EPS {
                    return Err("The offset is bigger than the circle's radius".into());
                }
                Entity::Circle { center: *center, radius: r, segments: *segments }
            }
            Entity::Arc { center, radius, start_angle, end_angle, segments } => {
                let d = dist(*center, towards);
                if (d - radius).abs() <= EPS {
                    return Err("The side point is on the arc".into());
                }
                let r = if d < *radius { radius - distance } else { radius + distance };
                if r <= EPS {
                    return Err("The offset is bigger than the arc's radius".into());
                }
                Entity::Arc {
                    center: *center,
                    radius: r,
                    start_angle: *start_angle,
                    end_angle: *end_angle,
                    segments: *segments,
                }
            }
        };
        self.checkpoint();
        self.entities.push(new);
        Ok(self.entities.len() - 1)
    }

    // ---- snaps ----

    /// The best snap within `tolerance` of `cursor`: the highest-priority
    /// kind found, then the closest of that kind.
    pub fn snap(&self, cursor: P, tolerance: f64) -> Option<Snap> {
        let prims: Vec<Prim> = self.entities.iter().flat_map(prims_of).collect();
        let mut best: Option<(SnapKind, f64, P)> = None;
        let mut offer = |kind: SnapKind, p: P| {
            let d = dist(p, cursor);
            if d > tolerance {
                return;
            }
            let better = match best {
                None => true,
                Some((k, bd, _)) => kind < k || (kind == k && d < bd),
            };
            if better {
                best = Some((kind, d, p));
            }
        };
        for e in &self.entities {
            for p in end_points(e) {
                offer(SnapKind::End, p);
            }
        }
        for (i, a) in prims.iter().enumerate() {
            for b in &prims[i + 1..] {
                for p in intersect(a, b) {
                    offer(SnapKind::Intersection, p);
                }
            }
        }
        for a in &prims {
            offer_mid(a, &mut |p| offer(SnapKind::Mid, p));
            if let Some(c) = a.center() {
                offer(SnapKind::Center, c);
            }
            offer(SnapKind::Nearest, a.nearest(cursor));
        }
        best.map(|(kind, _, point)| Snap { kind, point })
    }

    /// Every entity as the vertices the corridor sees (curves as their
    /// straight segments); a closed one ends on its first vertex.
    #[allow(dead_code)] // the kernel's tests use it
    pub fn flattened(&self) -> Vec<Vec<P>> {
        self.entities.iter().map(flatten).collect()
    }
}

/// An entity as straight-segment vertices; a closed entity ends on its
/// first vertex. Arcs and circles use their `segments`.
pub fn flatten(e: &Entity) -> Vec<P> {
    match e {
        Entity::Line { start, end } => vec![*start, *end],
        Entity::Polyline { vertices, closed } => {
            let mut v = vertices.clone();
            if *closed {
                v.push(v[0]);
            }
            v
        }
        Entity::Arc { center, radius, start_angle, end_angle, segments } => {
            let sweep = (end_angle - start_angle).rem_euclid(360.0);
            (0..=*segments)
                .map(|i| polar(*center, *radius, start_angle + sweep * f64::from(i) / f64::from(*segments)))
                .collect()
        }
        Entity::Circle { center, radius, segments } => {
            let mut v: Vec<P> =
                (0..*segments).map(|i| polar(*center, *radius, 360.0 * f64::from(i) / f64::from(*segments))).collect();
            v.push(v[0]);
            v
        }
    }
}

// ---- geometry helpers ----

/// A piece of an entity with an exact shape, for snaps.
#[derive(Debug, Clone, Copy)]
enum Prim {
    Seg(P, P),
    /// `sweep >= 360` is a full circle.
    Arc { c: P, r: f64, a0: f64, sweep: f64 },
}

impl Prim {
    fn center(&self) -> Option<P> {
        match self {
            Prim::Arc { c, .. } => Some(*c),
            Prim::Seg(..) => None,
        }
    }

    fn nearest(&self, p: P) -> P {
        match *self {
            Prim::Seg(a, b) => {
                let d = sub(b, a);
                let t = (dot(sub(p, a), d) / dot(d, d)).clamp(0.0, 1.0);
                [a[0] + d[0] * t, a[1] + d[1] * t]
            }
            Prim::Arc { c, r, a0, sweep } => {
                let v = sub(p, c);
                if len(v) <= EPS {
                    return polar(c, r, a0);
                }
                let ang = v[1].atan2(v[0]).to_degrees();
                if sweep >= 360.0 || (ang - a0).rem_euclid(360.0) <= sweep {
                    return polar(c, r, ang);
                }
                let (s, e) = (polar(c, r, a0), polar(c, r, a0 + sweep));
                if dist(p, s) <= dist(p, e) { s } else { e }
            }
        }
    }
}

fn prims_of(e: &Entity) -> Vec<Prim> {
    match e {
        Entity::Line { start, end } => vec![Prim::Seg(*start, *end)],
        Entity::Polyline { vertices, closed } => {
            let n = vertices.len();
            let count = if *closed { n } else { n - 1 };
            (0..count).map(|i| Prim::Seg(vertices[i], vertices[(i + 1) % n])).collect()
        }
        Entity::Arc { center, radius, start_angle, end_angle, .. } => {
            vec![Prim::Arc { c: *center, r: *radius, a0: *start_angle, sweep: (end_angle - start_angle).rem_euclid(360.0) }]
        }
        Entity::Circle { center, radius, .. } => vec![Prim::Arc { c: *center, r: *radius, a0: 0.0, sweep: 360.0 }],
    }
}

fn end_points(e: &Entity) -> Vec<P> {
    match e {
        Entity::Line { start, end } => vec![*start, *end],
        Entity::Polyline { vertices, .. } => vertices.clone(),
        Entity::Arc { center, radius, start_angle, end_angle, .. } => {
            vec![polar(*center, *radius, *start_angle), polar(*center, *radius, *end_angle)]
        }
        Entity::Circle { .. } => vec![],
    }
}

fn offer_mid(p: &Prim, f: &mut dyn FnMut(P)) {
    match *p {
        Prim::Seg(a, b) => f([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]),
        Prim::Arc { c, r, a0, sweep } if sweep < 360.0 => f(polar(c, r, a0 + sweep / 2.0)),
        Prim::Arc { .. } => {}
    }
}

fn arc_has(a0: f64, sweep: f64, ang: f64) -> bool {
    sweep >= 360.0 || (ang - a0).rem_euclid(360.0) <= sweep + 1e-7
}

fn intersect(a: &Prim, b: &Prim) -> Vec<P> {
    match (*a, *b) {
        (Prim::Seg(p1, p2), Prim::Seg(q1, q2)) => {
            let d1 = sub(p2, p1);
            let d2 = sub(q2, q1);
            let den = cross(d1, d2);
            if den.abs() <= EPS * len(d1) * len(d2) {
                return vec![];
            }
            let t = cross(sub(q1, p1), d2) / den;
            let u = cross(sub(q1, p1), d1) / den;
            let ok = |x: f64| (-1e-9..=1.0 + 1e-9).contains(&x);
            if ok(t) && ok(u) { vec![[p1[0] + d1[0] * t, p1[1] + d1[1] * t]] } else { vec![] }
        }
        (Prim::Seg(p1, p2), Prim::Arc { c, r, a0, sweep }) | (Prim::Arc { c, r, a0, sweep }, Prim::Seg(p1, p2)) => {
            let d = sub(p2, p1);
            let f = sub(p1, c);
            let qa = dot(d, d);
            let qb = 2.0 * dot(f, d);
            let qc = dot(f, f) - r * r;
            let disc = qb * qb - 4.0 * qa * qc;
            if disc < 0.0 {
                return vec![];
            }
            let s = disc.sqrt();
            let mut ts = vec![(-qb - s) / (2.0 * qa), (-qb + s) / (2.0 * qa)];
            if s <= 1e-12 {
                ts.truncate(1); // tangent: one point
            }
            ts.into_iter()
                .filter(|t| (-1e-9..=1.0 + 1e-9).contains(t))
                .map(|t| [p1[0] + d[0] * t, p1[1] + d[1] * t])
                .filter(|p| arc_has(a0, sweep, (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees()))
                .collect()
        }
        (
            Prim::Arc { c: c1, r: r1, a0: s1, sweep: w1 },
            Prim::Arc { c: c2, r: r2, a0: s2, sweep: w2 },
        ) => {
            let d = dist(c1, c2);
            if d <= EPS || d > r1 + r2 + EPS || d < (r1 - r2).abs() - EPS {
                return vec![];
            }
            let x = (d * d + r1 * r1 - r2 * r2) / (2.0 * d);
            let h = (r1 * r1 - x * x).max(0.0).sqrt();
            let ux = [(c2[0] - c1[0]) / d, (c2[1] - c1[1]) / d];
            let m = [c1[0] + ux[0] * x, c1[1] + ux[1] * x];
            let mut pts = vec![[m[0] - ux[1] * h, m[1] + ux[0] * h]];
            if h > 1e-9 {
                pts.push([m[0] + ux[1] * h, m[1] - ux[0] * h]);
            }
            pts.into_iter()
                .filter(|p| {
                    arc_has(s1, w1, (p[1] - c1[1]).atan2(p[0] - c1[0]).to_degrees())
                        && arc_has(s2, w2, (p[1] - c2[1]).atan2(p[0] - c2[0]).to_degrees())
                })
                .collect()
        }
    }
}

fn line_ends(e: &Entity) -> Option<(P, P)> {
    match e {
        Entity::Line { start, end } => Some((*start, *end)),
        _ => None,
    }
}

/// 1.0 when `p` is left of a→b, -1.0 when right; error when on the line.
fn side_of(a: P, b: P, p: P) -> Result<f64, String> {
    let c = cross(sub(b, a), sub(p, a)) / len(sub(b, a));
    if c.abs() <= EPS {
        Err("The side point is on the line".into())
    } else {
        Ok(c.signum())
    }
}

/// The left normal of a→b scaled to `signed` (negative goes right).
fn normal(a: P, b: P, signed: f64) -> P {
    let d = sub(b, a);
    let l = len(d);
    [-d[1] / l * signed, d[0] / l * signed]
}

fn offset_polyline(v: &[P], closed: bool, distance: f64, towards: P) -> Result<Entity, String> {
    let n = v.len();
    let count = if closed { n } else { n - 1 };
    let seg = |i: usize| (v[i], v[(i + 1) % n]);
    // The side comes from the segment nearest the side point.
    let mut best = (f64::MAX, 0usize);
    for i in 0..count {
        let (a, b) = seg(i);
        let d = dist(Prim::Seg(a, b).nearest(towards), towards);
        if d < best.0 {
            best = (d, i);
        }
    }
    let (a, b) = seg(best.1);
    let side = side_of(a, b, towards)?;
    // Each segment moved aside.
    let moved: Vec<(P, P)> = (0..count)
        .map(|i| {
            let (a, b) = seg(i);
            let o = normal(a, b, side * distance);
            (add(a, o), add(b, o))
        })
        .collect();
    let join = |l: (P, P), r: (P, P), corner: P| -> P {
        let d1 = sub(l.1, l.0);
        let d2 = sub(r.1, r.0);
        let den = cross(d1, d2);
        if den.abs() <= EPS * len(d1) * len(d2) {
            return r.0; // in line: the shifted corner
        }
        let t = cross(sub(r.0, l.0), d2) / den;
        let p = [l.0[0] + d1[0] * t, l.0[1] + d1[1] * t];
        let _ = corner;
        p
    };
    let mut out = Vec::with_capacity(n);
    if closed {
        for i in 0..n {
            let prev = (i + count - 1) % count;
            out.push(join(moved[prev], moved[i], v[i]));
        }
    } else {
        out.push(moved[0].0);
        for i in 1..count {
            out.push(join(moved[i - 1], moved[i], v[i]));
        }
        out.push(moved[count - 1].1);
    }
    for i in 1..out.len() {
        if same(out[i - 1], out[i]) {
            return Err("The offset is too big: the polyline collapses on itself".into());
        }
    }
    Ok(Entity::Polyline { vertices: out, closed })
}

fn finite(ps: &[P]) -> Result<(), String> {
    if ps.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        Ok(())
    } else {
        Err("A coordinate is not a finite number".into())
    }
}

fn same(a: P, b: P) -> bool {
    (a[0] - b[0]).abs() <= EPS && (a[1] - b[1]).abs() <= EPS
}

fn polar(c: P, r: f64, deg: f64) -> P {
    let a = deg.to_radians();
    [c[0] + r * a.cos(), c[1] + r * a.sin()]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn len(a: P) -> f64 {
    a[0].hypot(a[1])
}

fn dist(a: P, b: P) -> f64 {
    len(sub(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: P, b: P) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn line_polyline_circle_arc_reject_degenerate_input() {
        let mut s = Sketch::new();
        assert!(s.add_line([1.0, 1.0], [1.0, 1.0]).is_err());
        assert!(s.add_line([f64::NAN, 0.0], [1.0, 1.0]).is_err());
        assert!(s.add_polyline(&[[0.0, 0.0]], false).is_err());
        assert!(s.add_polyline(&[[0.0, 0.0], [1.0, 0.0], [1.0, 0.0]], false).is_err());
        assert!(s.add_polyline(&[[0.0, 0.0], [1.0, 0.0]], true).is_err());
        assert!(s.add_circle([0.0, 0.0], 0.0).is_err());
        assert!(s.add_circle([0.0, 0.0], -2.0).is_err());
        assert!(s.add_arc([0.0, 0.0], 1.0, 30.0, 390.0).is_err()); // full turn
        assert!(s.add_arc([0.0, 0.0], 0.0, 0.0, 90.0).is_err());
        assert!(s.entities().is_empty());
        assert!(!s.can_undo(), "failed tools leave no undo step");
    }

    #[test]
    fn closed_polyline_drops_a_repeated_first_vertex() {
        let mut s = Sketch::new();
        s.add_polyline(&[[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 0.0]], true).unwrap();
        match &s.entities()[0] {
            Entity::Polyline { vertices, closed } => {
                assert_eq!(vertices.len(), 3);
                assert!(*closed);
            }
            _ => panic!(),
        }
        // Closed flattening ends on its first vertex.
        let f = s.flattened();
        assert_eq!(f[0].len(), 4);
        assert_eq!(f[0][3], [0.0, 0.0]);
    }

    #[test]
    fn curves_flatten_to_the_segment_count_and_it_is_adjustable() {
        let mut s = Sketch::new();
        let c = s.add_circle([0.0, 0.0], 2.0).unwrap();
        let a = s.add_arc([0.0, 0.0], 2.0, 0.0, 90.0).unwrap();
        // Default 8: circle 8 sides + closing vertex; arc 8 segments = 9 vertices.
        assert_eq!(flatten(&s.entities()[c]).len(), 9);
        assert_eq!(flatten(&s.entities()[a]).len(), 9);
        // Hand-worked: a 90-degree arc in 2 segments has a vertex at 45 degrees.
        s.set_segments(a, 2).unwrap();
        let v = flatten(&s.entities()[a]);
        assert_eq!(v.len(), 3);
        assert!(close(v[0], [2.0, 0.0]));
        assert!(close(v[1], [2.0_f64.sqrt(), 2.0_f64.sqrt()]));
        assert!(close(v[2], [0.0, 2.0]));
        // Limits: arc >= 1, circle >= 3, lines are not curves.
        assert!(s.set_segments(a, 0).is_err());
        assert!(s.set_segments(c, 2).is_err());
        s.set_segments(c, 4).unwrap();
        assert_eq!(flatten(&s.entities()[c]).len(), 5);
        let l = s.add_line([0.0, 0.0], [1.0, 0.0]).unwrap();
        assert!(s.set_segments(l, 4).is_err());
        assert!(s.set_segments(99, 4).is_err());
        // The default applies to curves drawn afterwards.
        s.set_default_segments(12).unwrap();
        let c2 = s.add_circle([5.0, 5.0], 1.0).unwrap();
        assert_eq!(flatten(&s.entities()[c2]).len(), 13);
        assert!(s.set_default_segments(0).is_err());
    }

    #[test]
    fn arc_through_three_points() {
        let mut s = Sketch::new();
        // (1,0) -> (0,1) -> (-1,0) is the upper half of the unit circle.
        let a = s.add_arc_3pt([1.0, 0.0], [0.0, 1.0], [-1.0, 0.0]).unwrap();
        match &s.entities()[a] {
            Entity::Arc { center, radius, start_angle, end_angle, .. } => {
                assert!(close(*center, [0.0, 0.0]));
                assert!((radius - 1.0).abs() < 1e-9);
                assert!((start_angle - 0.0).abs() < 1e-9);
                assert!((end_angle - 180.0).abs() < 1e-9);
            }
            _ => panic!(),
        }
        // Reversed order: still the same upper half (stored counter-clockwise).
        let b = s.add_arc_3pt([-1.0, 0.0], [0.0, 1.0], [1.0, 0.0]).unwrap();
        match &s.entities()[b] {
            Entity::Arc { start_angle, end_angle, .. } => {
                assert!((start_angle - 0.0).abs() < 1e-9);
                assert!((end_angle - 180.0).abs() < 1e-9);
            }
            _ => panic!(),
        }
        // Collinear points have no arc.
        assert!(s.add_arc_3pt([0.0, 0.0], [1.0, 0.0], [2.0, 0.0]).is_err());
    }

    #[test]
    fn fillet_of_a_right_corner() {
        let mut s = Sketch::new();
        // L-corner at the origin: one line along +x, one along +y.
        let h = s.add_line([10.0, 0.0], [0.0, 0.0]).unwrap();
        let v = s.add_line([0.0, 0.0], [0.0, 10.0]).unwrap();
        let arc = s.fillet(h, v, 2.0).unwrap();
        // Tangent length = r / tan(45 deg) = 2: lines cut back to 2 from the corner.
        match (&s.entities()[h], &s.entities()[v]) {
            (Entity::Line { start: s1, end: e1 }, Entity::Line { start: s2, end: e2 }) => {
                // Each line keeps its drawing direction: h still runs from
                // x = 10 inwards, v from the corner out (now from 2).
                assert_eq!((*s1, *e2), ([10.0, 0.0], [0.0, 10.0]));
                assert!(close(*e1, [2.0, 0.0]) && close(*s2, [0.0, 2.0]));
            }
            _ => panic!(),
        }
        match &s.entities()[arc] {
            Entity::Arc { center, radius, start_angle, end_angle, .. } => {
                assert!(close(*center, [2.0, 2.0]));
                assert!((radius - 2.0).abs() < 1e-9);
                // From (2,0) (270 deg) counter-clockwise to (0,2) (180 deg) is 270 sweep,
                // so the short way is stored from 180 to 270.
                assert!((start_angle - 180.0).abs() < 1e-9);
                assert!((end_angle - 270.0).abs() < 1e-9);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn fillet_of_crossing_lines_keeps_the_far_ends_and_works_at_other_angles() {
        let mut s = Sketch::new();
        // An X crossing at the origin with the horizontal ending past the corner.
        let h = s.add_line([-5.0, 0.0], [5.0, 0.0]).unwrap();
        let d = s.add_line([0.0, 0.0], [6.0, 6.0]).unwrap();
        // Corner at (0,0). Far ends: (-5,0) and (6,6); d is 45 deg from +x so the lines
        // meet at 135 deg between (-5,0) and (6,6).
        let arc = s.fillet(h, d, 1.0).unwrap();
        // theta = 135 deg: tangent = 1 / tan(67.5 deg).
        let t = 1.0 / (67.5_f64.to_radians()).tan();
        match &s.entities()[h] {
            Entity::Line { start, end } => assert!(close(*start, [-5.0, 0.0]) && close(*end, [-t, 0.0])),
            _ => panic!(),
        }
        match &s.entities()[d] {
            Entity::Line { start, end } => {
                // d was drawn from the corner outwards: it still is.
                assert!(close(*end, [6.0, 6.0]));
                let q = t / 2.0_f64.sqrt();
                assert!(close(*start, [q, q]));
            }
            _ => panic!(),
        }
        match &s.entities()[arc] {
            Entity::Arc { center, radius, .. } => {
                assert!((radius - 1.0).abs() < 1e-9);
                // The centre sits 1 from the horizontal line, above it.
                assert!((center[1] - 1.0).abs() < 1e-9);
                assert!(center[0] < 0.0);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn fillet_refuses_degenerate_cases() {
        let mut s = Sketch::new();
        let a = s.add_line([0.0, 0.0], [10.0, 0.0]).unwrap();
        let b = s.add_line([0.0, 1.0], [10.0, 1.0]).unwrap(); // parallel
        let c = s.add_line([20.0, 0.0], [30.0, 0.0]).unwrap(); // in line with a
        let d = s.add_line([0.0, 0.0], [0.0, 3.0]).unwrap();
        let circle = s.add_circle([0.0, 0.0], 1.0).unwrap();
        let n = s.entities().len();
        assert!(s.fillet(a, b, 1.0).unwrap_err().contains("parallel"));
        assert!(s.fillet(a, c, 1.0).is_err());
        assert!(s.fillet(a, a, 1.0).is_err());
        assert!(s.fillet(a, d, 0.0).is_err());
        assert!(s.fillet(a, d, -1.0).is_err());
        assert!(s.fillet(a, circle, 1.0).is_err());
        assert!(s.fillet(a, 99, 1.0).is_err());
        // Too big: the vertical line is 3 long, so the radius is at most 3 (right angle).
        assert!(s.fillet(a, d, 3.5).unwrap_err().contains("too big"));
        assert_eq!(s.entities().len(), n, "a refused fillet changes nothing");
        // Exactly the line length is fine.
        s.fillet(a, d, 3.0).unwrap();
    }

    #[test]
    fn offset_a_line_to_either_side() {
        let mut s = Sketch::new();
        let l = s.add_line([0.0, 0.0], [10.0, 0.0]).unwrap();
        let up = s.offset(l, 2.0, [5.0, 9.0]).unwrap();
        assert_eq!(s.entities()[up], Entity::Line { start: [0.0, 2.0], end: [10.0, 2.0] });
        let down = s.offset(l, 3.0, [5.0, -1.0]).unwrap();
        assert_eq!(s.entities()[down], Entity::Line { start: [0.0, -3.0], end: [10.0, -3.0] });
        // Reverse direction line gives the same result for the same side point.
        let r = s.add_line([10.0, 0.0], [0.0, 0.0]).unwrap();
        let ru = s.offset(r, 2.0, [5.0, 9.0]).unwrap();
        match &s.entities()[ru] {
            Entity::Line { start, end } => {
                assert!(close(*start, [10.0, 2.0]));
                assert!(close(*end, [0.0, 2.0]));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn offset_refuses_zero_distance_and_a_point_on_the_entity() {
        let mut s = Sketch::new();
        let l = s.add_line([0.0, 0.0], [10.0, 0.0]).unwrap();
        let c = s.add_circle([0.0, 0.0], 5.0).unwrap();
        let n = s.entities().len();
        assert!(s.offset(l, 0.0, [0.0, 1.0]).is_err());
        assert!(s.offset(l, -1.0, [0.0, 1.0]).is_err());
        assert!(s.offset(l, f64::NAN, [0.0, 1.0]).is_err());
        assert!(s.offset(l, 1.0, [3.0, 0.0]).is_err());
        assert!(s.offset(c, 1.0, [5.0, 0.0]).is_err());
        assert!(s.offset(99, 1.0, [0.0, 1.0]).is_err());
        assert_eq!(s.entities().len(), n);
        assert!(!s.can_redo());
    }

    #[test]
    fn offset_circle_and_arc_change_radius() {
        let mut s = Sketch::new();
        let c = s.add_circle([1.0, 1.0], 5.0).unwrap();
        let out = s.offset(c, 2.0, [20.0, 1.0]).unwrap();
        let inn = s.offset(c, 2.0, [1.0, 2.0]).unwrap();
        match (&s.entities()[out], &s.entities()[inn]) {
            (Entity::Circle { radius: a, .. }, Entity::Circle { radius: b, .. }) => {
                assert!((a - 7.0).abs() < 1e-9);
                assert!((b - 3.0).abs() < 1e-9);
            }
            _ => panic!(),
        }
        // Inward by the whole radius or more leaves nothing.
        assert!(s.offset(c, 5.0, [1.0, 2.0]).is_err());
        assert!(s.offset(c, 6.0, [1.0, 2.0]).is_err());
        let a = s.add_arc([0.0, 0.0], 4.0, 10.0, 80.0).unwrap();
        let ao = s.offset(a, 1.0, [0.0, 0.0]).unwrap();
        match &s.entities()[ao] {
            Entity::Arc { radius, start_angle, end_angle, .. } => {
                assert!((radius - 3.0).abs() < 1e-9);
                assert_eq!((*start_angle, *end_angle), (10.0, 80.0));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn offset_a_polyline_with_mitred_corners() {
        let mut s = Sketch::new();
        // An L: (0,0) -> (10,0) -> (10,10). Left of travel is inside the corner.
        let p = s.add_polyline(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], false).unwrap();
        let inside = s.offset(p, 1.0, [5.0, 5.0]).unwrap();
        match &s.entities()[inside] {
            Entity::Polyline { vertices, closed } => {
                assert!(!closed);
                assert_eq!(vertices.len(), 3);
                assert!(close(vertices[0], [0.0, 1.0]));
                assert!(close(vertices[1], [9.0, 1.0]));
                assert!(close(vertices[2], [9.0, 10.0]));
            }
            _ => panic!(),
        }
        let outside = s.offset(p, 1.0, [20.0, -5.0]).unwrap();
        match &s.entities()[outside] {
            Entity::Polyline { vertices, .. } => {
                assert!(close(vertices[0], [0.0, -1.0]));
                assert!(close(vertices[1], [11.0, -1.0]));
                assert!(close(vertices[2], [11.0, 10.0]));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn offset_a_closed_polyline_and_a_collapse() {
        let mut s = Sketch::new();
        let sq = s.add_polyline(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]], true).unwrap();
        let inner = s.offset(sq, 1.0, [2.0, 2.0]).unwrap();
        match &s.entities()[inner] {
            Entity::Polyline { vertices, closed } => {
                assert!(*closed);
                let want = [[1.0, 1.0], [3.0, 1.0], [3.0, 3.0], [1.0, 3.0]];
                assert_eq!(vertices.len(), 4);
                for (v, w) in vertices.iter().zip(want) {
                    assert!(close(*v, w), "{v:?} vs {w:?}");
                }
            }
            _ => panic!(),
        }
        // Inward by half the side collapses the square to a point.
        assert!(s.offset(sq, 2.0, [2.0, 2.0]).is_err());
    }

    #[test]
    fn offset_a_collinear_polyline_vertex_just_shifts() {
        let mut s = Sketch::new();
        let p = s.add_polyline(&[[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]], false).unwrap();
        let o = s.offset(p, 1.0, [5.0, 3.0]).unwrap();
        match &s.entities()[o] {
            Entity::Polyline { vertices, .. } => {
                assert_eq!(vertices.len(), 3);
                assert!(close(vertices[1], [5.0, 1.0]));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn snaps_end_mid_center_nearest() {
        let mut s = Sketch::new();
        s.add_line([0.0, 0.0], [10.0, 0.0]).unwrap();
        s.add_circle([20.0, 0.0], 4.0).unwrap();
        s.add_arc([0.0, 10.0], 2.0, 0.0, 90.0).unwrap();
        let near = |p: P| s.snap(p, 0.5);
        assert_eq!(near([9.8, 0.2]), Some(Snap { kind: SnapKind::End, point: [10.0, 0.0] }));
        assert_eq!(near([5.1, 0.2]), Some(Snap { kind: SnapKind::Mid, point: [5.0, 0.0] }));
        assert_eq!(near([20.2, 0.1]), Some(Snap { kind: SnapKind::Center, point: [20.0, 0.0] }));
        // Arc end at angle 90 deg is (0, 12); mid at 45 deg.
        assert_eq!(near([0.1, 11.9]).unwrap().kind, SnapKind::End);
        let m = near([2.0_f64.sqrt() + 0.05, 10.0 + 2.0_f64.sqrt()]).unwrap();
        assert_eq!(m.kind, SnapKind::Mid);
        assert!(close(m.point, [2.0_f64.sqrt(), 10.0 + 2.0_f64.sqrt()]));
        // Nearest on the line away from any other feature.
        let n = near([2.0, 0.3]).unwrap();
        assert_eq!(n.kind, SnapKind::Nearest);
        assert!(close(n.point, [2.0, 0.0]));
        // Nothing near: no snap. A circle's quadrant is not a snap, only nearest.
        assert_eq!(near([50.0, 50.0]), None);
        let c = near([24.1, 0.1]).unwrap();
        assert_eq!(c.kind, SnapKind::Nearest);
    }

    #[test]
    fn intersection_snaps_for_line_line_line_circle_and_circle_circle() {
        let mut s = Sketch::new();
        s.add_line([0.0, 0.0], [10.0, 10.0]).unwrap();
        s.add_line([0.0, 10.0], [10.0, 0.0]).unwrap();
        // The lines cross at (5,5), which is each one's midpoint too: Intersection wins.
        assert_eq!(
            s.snap([5.1, 5.1], 0.5),
            Some(Snap { kind: SnapKind::Intersection, point: [5.0, 5.0] })
        );
        // Line and circle: x-axis through a unit circle at the origin.
        let mut t = Sketch::new();
        t.add_line([-3.0, 0.0], [3.0, 0.0]).unwrap();
        t.add_circle([0.0, 0.0], 2.0).unwrap();
        let i = t.snap([2.1, 0.1], 0.5).unwrap();
        assert_eq!(i.kind, SnapKind::Intersection);
        assert!(close(i.point, [2.0, 0.0]));
        let j = t.snap([-1.9, 0.1], 0.5).unwrap();
        assert!(close(j.point, [-2.0, 0.0]));
        // Two circles of radius 5 with centres 6 apart cross at (3, +-4).
        let mut u = Sketch::new();
        u.add_circle([0.0, 0.0], 5.0).unwrap();
        u.add_circle([6.0, 0.0], 5.0).unwrap();
        let k = u.snap([3.0, 4.1], 0.5).unwrap();
        assert_eq!(k.kind, SnapKind::Intersection);
        assert!(close(k.point, [3.0, 4.0]));
        let l = u.snap([3.0, -3.9], 0.5).unwrap();
        assert!(close(l.point, [3.0, -4.0]));
    }

    #[test]
    fn intersections_respect_segment_ends_and_arc_range() {
        // Lines that would meet only when extended: no intersection snap.
        let mut s = Sketch::new();
        s.add_line([0.0, 0.0], [1.0, 0.0]).unwrap();
        s.add_line([3.0, -1.0], [3.0, 1.0]).unwrap();
        assert!(s.snap([3.0, 0.05], 0.2).map(|x| x.kind) != Some(SnapKind::Intersection));
        // An upper-half arc: the x-axis meets the full circle at (+-2, 0) but only
        // the arc's own ends count, and these are its ends: End wins over Intersection.
        let mut a = Sketch::new();
        a.add_arc([0.0, 0.0], 2.0, 0.0, 180.0).unwrap();
        a.add_line([-3.0, 0.0], [3.0, 0.0]).unwrap();
        assert_eq!(a.snap([2.0, 0.0], 0.2).unwrap().kind, SnapKind::End);
        // A line through the lower half of the circle's range misses the upper arc.
        let mut b = Sketch::new();
        b.add_arc([0.0, 0.0], 2.0, 0.0, 180.0).unwrap();
        b.add_line([-3.0, -1.0], [3.0, -1.0]).unwrap();
        assert!(b.snap([1.7, -1.0], 0.3).map(|x| x.kind) != Some(SnapKind::Intersection));
    }

    #[test]
    fn a_line_tangent_to_a_circle_gives_one_intersection() {
        let mut s = Sketch::new();
        s.add_circle([0.0, 0.0], 2.0).unwrap();
        s.add_line([-5.0, 2.0], [5.0, 2.0]).unwrap();
        let t = s.snap([0.1, 2.1], 0.5).unwrap();
        assert_eq!(t.kind, SnapKind::Intersection);
        assert!(close(t.point, [0.0, 2.0]));
    }

    #[test]
    fn undo_and_redo_step_through_changes() {
        let mut s = Sketch::new();
        assert!(!s.undo());
        assert!(!s.redo());
        s.add_line([0.0, 0.0], [1.0, 0.0]).unwrap();
        s.add_line([0.0, 0.0], [0.0, 1.0]).unwrap();
        assert_eq!(s.entities().len(), 2);
        assert!(s.undo());
        assert_eq!(s.entities().len(), 1);
        assert!(s.can_redo());
        assert!(s.redo());
        assert_eq!(s.entities().len(), 2);
        assert!(!s.redo());
        // A new change after an undo drops the redo branch.
        s.undo();
        s.add_circle([0.0, 0.0], 1.0).unwrap();
        assert!(!s.can_redo());
        // Fillet and delete undo whole.
        let mut f = Sketch::new();
        let a = f.add_line([10.0, 0.0], [0.0, 0.0]).unwrap();
        let b = f.add_line([0.0, 0.0], [0.0, 10.0]).unwrap();
        f.fillet(a, b, 2.0).unwrap();
        assert_eq!(f.entities().len(), 3);
        assert!(f.undo());
        assert_eq!(f.entities().len(), 2);
        assert_eq!(f.entities()[a], Entity::Line { start: [10.0, 0.0], end: [0.0, 0.0] });
        f.delete(a).unwrap();
        assert_eq!(f.entities().len(), 1);
        f.undo();
        assert_eq!(f.entities().len(), 2);
        assert!(f.delete(9).is_err());
        // set_segments is undoable too.
        let c = f.add_circle([0.0, 0.0], 1.0).unwrap();
        f.set_segments(c, 20).unwrap();
        f.undo();
        assert!(matches!(f.entities()[c], Entity::Circle { segments: 8, .. }));
    }

    #[test]
    fn the_drawing_feeds_the_subassembly_file() {
        use civil_engine::corridor::Side;
        use civil_engine::subassembly::Subassembly;
        let mut s = Sketch::new();
        // A lane edge drawn with a polyline: 3.5 across and 0.07 down.
        s.add_polyline(&[[0.0, 0.0], [3.5, 0.0], [3.5, -0.07]], false).unwrap();
        let sub = Subassembly::from_geometry("Lane", Side::Right, [0.0, 0.0], s.entities()).unwrap();
        assert_eq!(sub.geometry, s.entities());
        // The vertex at the origin is the origin itself, not a new point.
        assert_eq!(sub.points.len(), 2);
    }
}
