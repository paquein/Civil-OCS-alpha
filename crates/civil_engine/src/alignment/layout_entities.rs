// SPDX-License-Identifier: GPL-3.0-or-later
//! Layout entities: the geometry behind a Land-Desktop-style "layout" of an
//! alignment from lines and curves. Civil-OCS code (not ported from Road;
//! Road has no formula for this), so the tests are hand values plus
//! tangency/radius checks.
//!
//! Plus [`best_fit_line`] and [`best_fit_arc`]: a line or arc fitted through
//! survey points, with RMS and largest residual.
//!
//! Three entities, engine only (no command, nothing saved):
//!
//! * [`fixed_line`]: a line through two points.
//! * [`free_curve`]: an arc of a given radius tangent to two entities (each
//!   a line or an arc), running from the first to the second.
//! * [`floating_curve`]: an arc tangent to one entity and passing through a
//!   point. With [`FloatRadius::Auto`] it starts at the entity's *end* and the
//!   radius follows from the point; with [`FloatRadius::Fixed`] the radius and
//!   turn are given and the arc touches the entity wherever that works.
//!
//! Lines are treated as infinite and arcs as full circles when solving, so
//! the tangent points may lie beyond an entity's ends (it is then extended)
//! or inside them (it is trimmed). The *trim stations* say where: the
//! distance along the entity from its start (lines) or along its arc from
//! its start in its own turn direction (arcs), negative before the start.
//!
//! Travel is always forward along each entity (a line from `p1` to `p2`, an
//! arc from `start` to `end` in its `turn`), and the new curve leaves the
//! first entity and joins the second travelling the same way. When a problem
//! has two solutions the one with the smaller sweep is returned.
//!
//! Internally x = easting, y = northing; [`Rotation::Ccw`] is a left turn.

use std::f64::consts::{PI, TAU};

use super::data::{AlignmentData, CurveData, ElementData, LineData, Rotation, SpiralData};
use crate::{err, Point, Result};

/// Points closer than this (m) are the same point; values this near zero are
/// zero.
const EPS: f64 = 1e-9;

type V = (f64, f64);

fn v(p: Point) -> V {
    (p.e, p.n)
}
fn pt(a: V) -> Point {
    Point::new(a.1, a.0)
}
fn sub(a: V, b: V) -> V {
    (a.0 - b.0, a.1 - b.1)
}
fn add(a: V, b: V) -> V {
    (a.0 + b.0, a.1 + b.1)
}
fn mul(a: V, k: f64) -> V {
    (a.0 * k, a.1 * k)
}
fn dot(a: V, b: V) -> f64 {
    a.0 * b.0 + a.1 * b.1
}
fn cross(a: V, b: V) -> f64 {
    a.0 * b.1 - a.1 * b.0
}
fn len(a: V) -> f64 {
    a.0.hypot(a.1)
}
fn unit(a: V) -> V {
    mul(a, 1.0 / len(a))
}
/// Normal on the side the curve's centre lies for a turn: left of travel for
/// a left turn, right for a right turn.
fn side_normal(d: V, turn: Rotation) -> V {
    match turn {
        Rotation::Ccw => (-d.1, d.0),
        Rotation::Cw => (d.1, -d.0),
    }
}
fn wrap_pi(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}
fn finite(p: Point) -> bool {
    p.n.is_finite() && p.e.is_finite()
}
/// Angle swept going from `a` to `b` about a centre in `turn` direction,
/// in `[0, 2π)`.
fn sweep_between(c: V, a: V, b: V, turn: Rotation) -> f64 {
    let a0 = (a.1 - c.1).atan2(a.0 - c.0);
    let a1 = (b.1 - c.1).atan2(b.0 - c.0);
    let d = match turn {
        Rotation::Ccw => a1 - a0,
        Rotation::Cw => a0 - a1,
    };
    d.rem_euclid(TAU)
}

/// A line or an arc to build on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entity {
    /// A line, travelled from `p1` to `p2`.
    Line { p1: Point, p2: Point },
    /// An arc, travelled from `start` to `end` in `turn` direction.
    Arc {
        center: Point,
        radius: f64,
        turn: Rotation,
        start: Point,
        end: Point,
    },
}

/// The fixed line through two points.
pub fn fixed_line(p1: Point, p2: Point) -> Result<Entity> {
    if !finite(p1) || !finite(p2) {
        return err("line: a point is not a finite number");
    }
    if v(p1) == v(p2) || len(sub(v(p2), v(p1))) < EPS {
        return err("line: the two points are the same");
    }
    Ok(Entity::Line { p1, p2 })
}

/// An arc entity. `start` and `end` must lie on the circle (within 1 mm).
pub fn arc_entity(
    center: Point,
    radius: f64,
    turn: Rotation,
    start: Point,
    end: Point,
) -> Result<Entity> {
    if !finite(center) || !finite(start) || !finite(end) || !radius.is_finite() {
        return err("arc: a value is not a finite number");
    }
    if radius <= EPS {
        return err("arc: the radius must be positive");
    }
    for (name, p) in [("start", start), ("end", end)] {
        if (len(sub(v(p), v(center))) - radius).abs() > 1e-3 {
            return err(format!("arc: the {name} point is not on the circle"));
        }
    }
    Ok(Entity::Arc { center, radius, turn, start, end })
}

impl Entity {
    /// Refuse an entity built by hand (the fields are public) that the
    /// constructors would have refused.
    fn validate(&self) -> Result<()> {
        match *self {
            Entity::Line { p1, p2 } => fixed_line(p1, p2).map(|_| ()),
            Entity::Arc { center, radius, turn, start, end } => {
                arc_entity(center, radius, turn, start, end).map(|_| ())
            }
        }
    }

    /// Forward unit direction at the point `p` (on the entity or its
    /// extension).
    fn direction_at(&self, p: V) -> V {
        match *self {
            Entity::Line { p1, p2 } => unit(sub(v(p2), v(p1))),
            Entity::Arc { center, turn, .. } => {
                let r = sub(p, v(center));
                unit(match turn {
                    Rotation::Ccw => (-r.1, r.0),
                    Rotation::Cw => (r.1, -r.0),
                })
            }
        }
    }

    /// The end point and the forward direction there.
    fn end_state(&self) -> (V, V) {
        let e = match *self {
            Entity::Line { p2, .. } => v(p2),
            Entity::Arc { end, .. } => v(end),
        };
        (e, self.direction_at(e))
    }

    /// Station of `p` (on the entity's line or circle) along the entity from
    /// its start; negative before the start, beyond the length past the end.
    fn station_of(&self, p: V) -> f64 {
        match *self {
            Entity::Line { p1, p2 } => dot(sub(p, v(p1)), unit(sub(v(p2), v(p1)))),
            Entity::Arc { center, radius, turn, start, end } => {
                let c = v(center);
                let total = sweep_between(c, v(start), v(end), turn);
                let here = sweep_between(c, v(start), p, turn);
                // Put the point within half a turn of the arc's middle so a
                // point just before the start is a small negative station.
                let mut s = here;
                while s > total / 2.0 + PI {
                    s -= TAU;
                }
                while s <= total / 2.0 - PI {
                    s += TAU;
                }
                s * radius
            }
        }
    }

    /// Where a curve of `r` and `turn` with centre `c` touches this entity.
    fn tangent_point(&self, c: V, r: f64, turn: Rotation) -> V {
        match *self {
            Entity::Line { p1, p2 } => {
                let d = unit(sub(v(p2), v(p1)));
                add(v(p1), mul(d, dot(sub(c, v(p1)), d)))
            }
            Entity::Arc { center, radius, turn: t, .. } => {
                let w = unit(sub(c, v(center)));
                let k = if t == turn && radius < r { -1.0 } else { 1.0 };
                add(v(center), mul(w, radius * k))
            }
        }
    }
}

/// The curve built by [`free_curve`] or [`floating_curve`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutCurve {
    pub center: Point,
    pub radius: f64,
    pub turn: Rotation,
    pub start: Point,
    pub end: Point,
    /// Angle swept from `start` to `end`, radians in `(0, 2π)`.
    pub sweep: f64,
    /// Station on the first entity where the curve leaves it.
    pub trim_first: f64,
    /// Station on the second entity where the curve joins it (`None` for a
    /// floating curve, which ends at its point).
    pub trim_second: Option<f64>,
}

impl LayoutCurve {
    /// Arc length.
    pub fn length(&self) -> f64 {
        self.sweep * self.radius
    }
}

/// Where the curve's centre can be, for tangency to one entity.
enum Locus {
    Line { q: V, d: V },
    Circle { c: V, rho: f64 },
}

fn locus(e: &Entity, r: f64, turn: Rotation) -> Result<Locus> {
    match *e {
        Entity::Line { p1, p2 } => {
            let d = unit(sub(v(p2), v(p1)));
            Ok(Locus::Line { q: add(v(p1), mul(side_normal(d, turn), r)), d })
        }
        Entity::Arc { center, radius, turn: t, .. } => {
            let rho = if t == turn { (radius - r).abs() } else { radius + r };
            if rho < EPS {
                return err("the curve radius equals the arc's radius on the same side: \
                            it would lie on the arc itself");
            }
            Ok(Locus::Circle { c: v(center), rho })
        }
    }
}

fn intersect_line_line(q1: V, d1: V, q2: V, d2: V) -> Result<Vec<V>> {
    let den = cross(d1, d2);
    if den.abs() < 1e-12 {
        return err("the two lines are parallel: no curve is tangent to both");
    }
    let t = cross(sub(q2, q1), d2) / den;
    Ok(vec![add(q1, mul(d1, t))])
}

fn intersect_line_circle(q: V, d: V, c: V, rho: f64) -> Vec<V> {
    let t0 = dot(sub(c, q), d);
    let foot = add(q, mul(d, t0));
    let h = len(sub(c, foot));
    let tol = EPS * rho.max(1.0);
    if h > rho + tol {
        return vec![];
    }
    let s2 = rho * rho - h * h;
    if s2 <= 0.0 || (rho - h).abs() <= tol {
        return vec![foot];
    }
    let s = s2.sqrt();
    vec![add(foot, mul(d, s)), add(foot, mul(d, -s))]
}

fn intersect_circle_circle(c1: V, r1: f64, c2: V, r2: f64) -> Result<Vec<V>> {
    let dv = sub(c2, c1);
    let dd = len(dv);
    if dd < EPS {
        return err("the two circles are concentric: no curve is tangent to both");
    }
    let tol = EPS * (r1 + r2).max(1.0);
    if dd > r1 + r2 + tol || dd < (r1 - r2).abs() - tol {
        return Ok(vec![]);
    }
    let a = (dd * dd + r1 * r1 - r2 * r2) / (2.0 * dd);
    let h2 = r1 * r1 - a * a;
    let u = mul(dv, 1.0 / dd);
    let mid = add(c1, mul(u, a));
    if h2 <= 0.0 {
        return Ok(vec![mid]);
    }
    let h = h2.sqrt();
    let n = (-u.1, u.0);
    Ok(vec![add(mid, mul(n, h)), add(mid, mul(n, -h))])
}

fn intersect(a: &Locus, b: &Locus) -> Result<Vec<V>> {
    match (a, b) {
        (Locus::Line { q: q1, d: d1 }, Locus::Line { q: q2, d: d2 }) => {
            intersect_line_line(*q1, *d1, *q2, *d2)
        }
        (Locus::Line { q, d }, Locus::Circle { c, rho })
        | (Locus::Circle { c, rho }, Locus::Line { q, d }) => {
            Ok(intersect_line_circle(*q, *d, *c, *rho))
        }
        (Locus::Circle { c: c1, rho: r1 }, Locus::Circle { c: c2, rho: r2 }) => {
            intersect_circle_circle(*c1, *r1, *c2, *r2)
        }
    }
}

fn check_curve(c: LayoutCurve) -> Result<LayoutCurve> {
    let ok = finite(c.center)
        && finite(c.start)
        && finite(c.end)
        && c.radius.is_finite()
        && c.sweep.is_finite()
        && c.trim_first.is_finite()
        && c.trim_second.is_none_or(f64::is_finite);
    if ok {
        Ok(c)
    } else {
        err("the curve came out with a value that is not a finite number")
    }
}

fn check_radius(r: f64) -> Result<()> {
    if !r.is_finite() {
        return err("the radius is not a finite number");
    }
    if r <= EPS {
        return err("the radius must be positive");
    }
    Ok(())
}

/// An arc of `radius` tangent to `e1` and `e2`, turning `turn`, running from
/// `e1` to `e2`.
pub fn free_curve(e1: &Entity, e2: &Entity, radius: f64, turn: Rotation) -> Result<LayoutCurve> {
    e1.validate()?;
    e2.validate()?;
    check_radius(radius)?;
    let l1 = locus(e1, radius, turn)?;
    let l2 = locus(e2, radius, turn)?;
    let centres = intersect(&l1, &l2)?;
    let mut best: Option<LayoutCurve> = None;
    for c in centres {
        let t1 = e1.tangent_point(c, radius, turn);
        let t2 = e2.tangent_point(c, radius, turn);
        let sweep = sweep_between(c, t1, t2, turn);
        if sweep < 1e-9 || TAU - sweep < 1e-9 {
            continue;
        }
        if best.is_none_or(|b| sweep < b.sweep) {
            best = Some(LayoutCurve {
                center: pt(c),
                radius,
                turn,
                start: pt(t1),
                end: pt(t2),
                sweep,
                trim_first: e1.station_of(t1),
                trim_second: Some(e2.station_of(t2)),
            });
        }
    }
    match best {
        Some(b) => check_curve(b),
        None => err("no curve of this radius and turn is tangent to both entities \
                     (the radius is too small, or too large for the gap)"),
    }
}

/// How a floating curve gets its radius.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FloatRadius {
    /// Start at the entity's end; the radius and turn follow from the point.
    Auto,
    /// Given radius and turn; the arc touches the entity wherever that fits.
    Fixed { radius: f64, turn: Rotation },
}

/// An arc tangent to `e` and passing through `through`.
pub fn floating_curve(e: &Entity, through: Point, how: FloatRadius) -> Result<LayoutCurve> {
    if !finite(through) {
        return err("the through point is not a finite number");
    }
    e.validate()?;
    let q = v(through);
    match how {
        FloatRadius::Auto => {
            let (end, d) = e.end_state();
            let w = sub(q, end);
            let wl = len(w);
            if wl < EPS {
                return err("the through point is the entity's end: no curve to build");
            }
            let side = cross(d, w);
            if side.abs() <= 1e-12 * wl {
                return err("the through point is on the entity's tangent line: \
                            a curve cannot reach it (it is a straight line)");
            }
            let turn = if side > 0.0 { Rotation::Ccw } else { Rotation::Cw };
            let radius = wl * wl / (2.0 * side.abs());
            let c = add(end, mul(side_normal(d, turn), radius));
            check_curve(LayoutCurve {
                center: pt(c),
                radius,
                turn,
                start: pt(end),
                end: through,
                sweep: sweep_between(c, end, q, turn),
                trim_first: e.station_of(end),
                trim_second: None,
            })
        }
        FloatRadius::Fixed { radius, turn } => {
            check_radius(radius)?;
            if let Entity::Line { p1, p2 } = *e {
                // Signed distance of the point towards the centre side.
                let d = unit(sub(v(p2), v(p1)));
                let h = dot(sub(q, v(p1)), side_normal(d, turn));
                if h.abs() < EPS {
                    return err("the through point is on the line: \
                                no curve tangent to the line can pass through it");
                }
                if h < 0.0 {
                    return err("the through point is on the far side of the line \
                                for this turn: flip the turn");
                }
            }
            let l1 = locus(e, radius, turn)?;
            let l2 = Locus::Circle { c: q, rho: radius };
            let mut best: Option<LayoutCurve> = None;
            for c in intersect(&l1, &l2)? {
                let t = e.tangent_point(c, radius, turn);
                let sweep = sweep_between(c, t, q, turn);
                if sweep < 1e-9 || TAU - sweep < 1e-9 {
                    continue;
                }
                if best.is_none_or(|b| sweep < b.sweep) {
                    best = Some(LayoutCurve {
                        center: pt(c),
                        radius,
                        turn,
                        start: pt(t),
                        end: through,
                        sweep,
                        trim_first: e.station_of(t),
                        trim_second: None,
                    });
                }
            }
            match best {
                Some(b) => check_curve(b),
                None => err("no curve of this radius and turn is tangent to the entity \
                             and passes through the point (the radius is too small \
                             to reach it, or the point cannot be reached from that side)"),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Spiral-curve-spiral
// ---------------------------------------------------------------------------

/// A spiral-curve-spiral built by [`free_scs`].
///
/// Spirals are clothoids (curvature linear in length). Beside a line the
/// entry spiral grows from curvature 0; beside an arc it runs from that arc's
/// own curvature (negative when the arc turns the other way), so tangent and
/// curvature are continuous at all four joins (TS, SC, CS, ST). Because of
/// that, a spiral beside an arc is a compound or reverse clothoid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scs {
    /// The circular part: `start` is SC and `end` is CS. `trim_first` and
    /// `trim_second` are the stations of TS and ST on the two entities.
    pub arc: LayoutCurve,
    /// Where the entry spiral leaves the first entity.
    pub ts: Point,
    /// Where the exit spiral joins the second entity.
    pub st: Point,
    /// Entry spiral length.
    pub ls_in: f64,
    /// Exit spiral length.
    pub ls_out: f64,
    /// Signed curvature of the first entity at TS (left turn positive).
    pub curvature_first: f64,
    /// Signed curvature of the second entity at ST.
    pub curvature_second: f64,
}

impl Scs {
    /// Total length TS → ST.
    pub fn length(&self) -> f64 {
        self.ls_in + self.arc.length() + self.ls_out
    }
}

fn turn_sign(t: Rotation) -> f64 {
    match t {
        Rotation::Ccw => 1.0,
        Rotation::Cw => -1.0,
    }
}

impl Entity {
    /// Signed curvature (left turn positive); 0 for a line.
    fn curvature(&self) -> f64 {
        match *self {
            Entity::Line { .. } => 0.0,
            Entity::Arc { radius, turn, .. } => turn_sign(turn) / radius,
        }
    }

    /// The point `s` along the entity from its start (see `station_of`).
    fn point_at_station(&self, s: f64) -> V {
        match *self {
            Entity::Line { p1, p2 } => add(v(p1), mul(unit(sub(v(p2), v(p1))), s)),
            Entity::Arc { center, radius, turn, start, .. } => {
                let c = v(center);
                let r = sub(v(start), c);
                let a = turn_sign(turn) * s / radius;
                let (sn, cs) = a.sin_cos();
                add(c, (r.0 * cs - r.1 * sn, r.0 * sn + r.1 * cs))
            }
        }
    }
}

/// End point and heading of a clothoid piece from `t` heading `h`, with
/// curvature going `k0` → `k1` over length `l`.
fn clothoid_piece(t: V, h: f64, k0: f64, k1: f64, l: f64) -> (V, f64) {
    let (x, y) = super::spiral::integrate_heading(l, |u| h + k0 * u + (k1 - k0) * u * u / (2.0 * l));
    (add(t, (x, y)), h + (k0 + k1) * l / 2.0)
}

/// Centre of the circle of curvature `k1` that a clothoid piece ends on.
fn piece_centre(t: V, h: f64, k0: f64, k1: f64, l: f64) -> V {
    let (e, hh) = clothoid_piece(t, h, k0, k1, l);
    add(e, mul((-hh.sin(), hh.cos()), 1.0 / k1))
}

/// Longest spiral accepted (m); beyond it the integration is too slow to be sensible.
const MAX_SPIRAL_LENGTH: f64 = 1e5;

/// Most a single spiral may turn the heading (rad): 90 degrees. Beyond it the
/// Newton search can settle on a curve that loops round.
const MAX_SPIRAL_TURN: f64 = std::f64::consts::FRAC_PI_2;

fn heading(d: V) -> f64 {
    d.1.atan2(d.0)
}

/// Centres implied by the entry spiral from station `a` on `e1` and the exit
/// spiral to station `b` on `e2`; they coincide for the right `(a, b)`.
fn scs_centres(e1: &Entity, e2: &Entity, kk: f64, ls1: f64, ls2: f64, a: f64, b: f64) -> (V, V) {
    let t1 = e1.point_at_station(a);
    let h1 = heading(e1.direction_at(t1));
    let c1 = piece_centre(t1, h1, e1.curvature(), kk, ls1);
    let t2 = e2.point_at_station(b);
    let h2 = heading(e2.direction_at(t2)) + PI;
    // Walked backwards from ST the curvature changes sign.
    let c2 = piece_centre(t2, h2, -e2.curvature(), -kk, ls2);
    (c1, c2)
}

/// A spiral-curve-spiral of radius `radius` and turn `turn`, with entry
/// spiral `ls1` and exit spiral `ls2` (they may differ), tangent to `e1` and
/// `e2` and running from the first to the second.
///
/// Beside lines the answer is closed-form in effect (the centre lies on a
/// line offset from each); beside an arc the tangent points are found by
/// Newton iteration from the plain-arc solution of [`free_curve`], and the
/// call is refused if that does not converge. Refused too when the spirals
/// would use up the whole sweep (no circular part left), when an arc entity
/// has the same signed curvature as the curve (no spiral between them), or
/// for any bad value.
pub fn free_scs(e1: &Entity, e2: &Entity, radius: f64, ls1: f64, ls2: f64, turn: Rotation) -> Result<Scs> {
    e1.validate()?;
    e2.validate()?;
    check_radius(radius)?;
    for (name, l) in [("entry", ls1), ("exit", ls2)] {
        if !l.is_finite() || l <= EPS {
            return err(format!("the {name} spiral length must be a finite number above 0"));
        }
        if l > MAX_SPIRAL_LENGTH {
            return err(format!(
                "the {name} spiral length {l} is above the limit of {MAX_SPIRAL_LENGTH} m"
            ));
        }
    }
    let kk = turn_sign(turn) / radius;
    for (name, e) in [("first", e1), ("second", e2)] {
        if (e.curvature() - kk).abs() <= 1e-9 * kk.abs() {
            return err(format!(
                "the {name} entity is an arc of the same radius and turn as the curve: \
                 there is nothing for a spiral to join"
            ));
        }
    }
    for (name, e, l) in [("entry", e1, ls1), ("exit", e2, ls2)] {
        let turned = (e.curvature() + kk).abs() / 2.0 * l;
        if turned > MAX_SPIRAL_TURN {
            return err(format!(
                "the {name} spiral would turn the heading {:.1} degrees, more than the {:.0} \
                 degrees allowed: shorten it or use a larger radius",
                turned.to_degrees(),
                MAX_SPIRAL_TURN.to_degrees()
            ));
        }
    }
    // Start from the plain arc: its tangent stations are close to the answer
    // (shifted back by about half a spiral beside a line).
    let plain = free_curve(e1, e2, radius, turn)?;
    let s0 = plain.sweep;
    let mut x = (plain.trim_first, plain.trim_second.unwrap_or(0.0));
    let resid = |x: (f64, f64)| {
        let (c1, c2) = scs_centres(e1, e2, kk, ls1, ls2, x.0, x.1);
        sub(c1, c2)
    };
    // Allow for the size of the coordinates: at UTM values (1e7) the residual
    // cannot get below a few ulps of the coordinates.
    let mag = [plain.start, plain.end, plain.center]
        .iter()
        .flat_map(|q| [q.n.abs(), q.e.abs()])
        .fold(radius, f64::max);
    let tol = (1e-10 * radius.max(1.0)).max(1e-14 * mag);
    let x0 = x;
    let mut f = resid(x);
    let mut iters = 0;
    while len(f) > tol {
        iters += 1;
        if iters > 60 {
            return err("the spiral-curve-spiral did not converge: \
                        try other lengths or a different radius");
        }
        let h = 1e-5 * radius.max(1.0);
        let fa = mul(sub(resid((x.0 + h, x.1)), resid((x.0 - h, x.1))), 0.5 / h);
        let fb = mul(sub(resid((x.0, x.1 + h)), resid((x.0, x.1 - h))), 0.5 / h);
        let det = fa.0 * fb.1 - fb.0 * fa.1;
        if !det.is_finite() || det.abs() < 1e-12 {
            return err("the spiral-curve-spiral is degenerate here (the entities leave no room to solve)");
        }
        // Solve J · step = f for the two columns fa, fb.
        let mut step = ((f.0 * fb.1 - f.1 * fb.0) / det, (fa.0 * f.1 - fa.1 * f.0) / det);
        let cap = 10.0 * radius.max(ls1 + ls2);
        let sl = len(step);
        if !sl.is_finite() {
            return err("the spiral-curve-spiral did not converge");
        }
        if sl > cap {
            step = mul(step, cap / sl);
        }
        x = (x.0 - step.0, x.1 - step.1);
        f = resid(x);
        if !f.0.is_finite() || !f.1.is_finite() {
            return err("the spiral-curve-spiral did not converge");
        }
    }

    // A tangent point that moved a lap or more round an arc entity is a
    // different (looping) solution, not the one near the plain curve.
    for (name, e, moved) in [("first", e1, x.0 - x0.0), ("second", e2, x.1 - x0.1)] {
        let k = e.curvature().abs();
        if k > 0.0 && moved.abs() * k >= TAU {
            return err(format!(
                "the spiral-curve-spiral moved a full lap round the {name} arc: \
                 the lengths are too long for this radius"
            ));
        }
    }

    let t1 = e1.point_at_station(x.0);
    let t2 = e2.point_at_station(x.1);
    let (sc, _) = clothoid_piece(t1, heading(e1.direction_at(t1)), e1.curvature(), kk, ls1);
    let (cs, _) = clothoid_piece(t2, heading(e2.direction_at(t2)) + PI, -e2.curvature(), -kk, ls2);
    let (c1, c2) = scs_centres(e1, e2, kk, ls1, ls2, x.0, x.1);
    let c = mul(add(c1, c2), 0.5);
    // Sweep worked out unwrapped from the headings, so it cannot wrap round
    // into a loop: the plain arc turns `sign * s0`; moving the tangent points
    // along the entities changes the end headings by their curvature, and the
    // spirals take their share of the turn.
    let sign = turn_sign(turn);
    let (k1, k2) = (e1.curvature(), e2.curvature());
    let total = sign * s0 + k2 * (x.1 - x0.1) - k1 * (x.0 - x0.0);
    let spirals = (k1 + kk) / 2.0 * ls1 + (kk + k2) / 2.0 * ls2;
    let sweep = sign * (total - spirals);
    let wrapped = sweep_between(c, sc, cs, turn);
    if !sweep.is_finite() || wrap_pi(sweep - wrapped).abs() > 1e-6 {
        return err("the spiral-curve-spiral did not converge to a consistent curve");
    }
    if sweep >= TAU || total.abs() >= TAU {
        return err("the spiral-curve-spiral would turn a full circle or more: \
                    the lengths are too long for this radius");
    }
    if sweep < 1e-9 {
        return err("the spirals overlap: they use up the whole sweep, leaving no circular arc \
                    (shorten them or use a larger radius)");
    }
    let out = Scs {
        arc: LayoutCurve {
            center: pt(c),
            radius,
            turn,
            start: pt(sc),
            end: pt(cs),
            sweep,
            trim_first: e1.station_of(t1),
            trim_second: Some(e2.station_of(t2)),
        },
        ts: pt(t1),
        st: pt(t2),
        ls_in: ls1,
        ls_out: ls2,
        curvature_first: e1.curvature(),
        curvature_second: e2.curvature(),
    };
    check_curve(out.arc)?;
    if !finite(out.ts) || !finite(out.st) {
        return err("the curve came out with a value that is not a finite number");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Best fit: a line or an arc through survey points
// ---------------------------------------------------------------------------

/// A fitted entity with how well it fits: the RMS and the largest of the
/// perpendicular distances (m) from the points to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub entity: Entity,
    pub rms: f64,
    pub max_residual: f64,
}

/// Most Gauss-Newton rounds before the arc fit gives up.
const FIT_MAX_ITER: usize = 200;

/// Refuse too few, non-finite or coincident points. Coincident means two
/// points (in any places of the list) closer than [`EPS`].
fn check_fit_points(points: &[Point], min: usize, what: &str) -> Result<()> {
    if points.len() < min {
        return err(format!("{what}: needs at least {min} points, got {}", points.len()));
    }
    if points.iter().any(|&p| !finite(p)) {
        return err(format!("{what}: a point is not a finite number"));
    }
    let mut s: Vec<V> = points.iter().map(|&p| v(p)).collect();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if s.windows(2).any(|w| len(sub(w[1], w[0])) < EPS) {
        return err(format!("{what}: two of the points are the same point"));
    }
    Ok(())
}

/// Mean of the points, and the points relative to it. Working about the
/// mean keeps full precision at large (UTM) coordinates.
fn centred(points: &[Point], what: &str) -> Result<(V, Vec<V>)> {
    let n = points.len() as f64;
    let m = points.iter().fold((0.0, 0.0), |a, &p| add(a, v(p)));
    let m = mul(m, 1.0 / n);
    let d: Vec<V> = points.iter().map(|&p| sub(v(p), m)).collect();
    if !(m.0.is_finite() && m.1.is_finite() && d.iter().all(|q| q.0.is_finite() && q.1.is_finite())) {
        return err(format!("{what}: the coordinates are too large to compute with (overflow)"));
    }
    Ok((m, d))
}

fn fit_stats(res: impl Iterator<Item = f64>) -> (f64, f64) {
    let (mut s, mut mx, mut n) = (0.0, 0.0_f64, 0.0);
    for r in res {
        s += r * r;
        mx = mx.max(r.abs());
        n += 1.0;
    }
    ((s / n).sqrt(), mx)
}

/// The best-fit line through the points (total least squares: it minimises
/// the *perpendicular* distances). It runs in the direction from the first
/// point towards the last; `p1` and `p2` are the first and last point
/// projected onto it.
pub fn best_fit_line(points: &[Point]) -> Result<Fit> {
    check_fit_points(points, 2, "best-fit line")?;
    let (m, d) = centred(points, "best-fit line")?;
    let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
    for q in &d {
        sxx += q.0 * q.0;
        syy += q.1 * q.1;
        sxy += q.0 * q.1;
    }
    if !(sxx.is_finite() && syy.is_finite() && sxy.is_finite()) {
        return err("best-fit line: the coordinates are too large to compute with (overflow)");
    }
    let gap = (2.0 * sxy).hypot(sxx - syy);
    if gap <= 1e-12 * (sxx + syy) {
        return err("best-fit line: the points spread the same way in every direction, so no line fits");
    }
    let th = 0.5 * (2.0 * sxy).atan2(sxx - syy);
    let mut dir = (th.cos(), th.sin());
    if dot(dir, sub(d[d.len() - 1], d[0])) < 0.0 {
        dir = mul(dir, -1.0);
    }
    let on = |q: V| add(m, mul(dir, dot(q, dir)));
    let entity = fixed_line(pt(on(d[0])), pt(on(d[d.len() - 1])))
        .map_err(|_| crate::Error("best-fit line: the first and last points land on the same spot of the line".into()))?;
    let (rms, max_residual) = fit_stats(d.iter().map(|&q| cross(dir, q)));
    Ok(Fit { entity, rms, max_residual })
}

/// Solve the 3x3 system `a x = b` (partial pivoting); `None` if singular.
fn solve3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    let scale = a.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs()));
    for c in 0..3 {
        let piv = (c..3).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        if a[piv][c].abs() <= 1e-14 * scale {
            return None;
        }
        a.swap(c, piv);
        b.swap(c, piv);
        for r in c + 1..3 {
            let f = a[r][c] / a[c][c];
            let pivot_row = a[c];
            for (x, pv) in a[r].iter_mut().zip(pivot_row).skip(c) {
                *x -= f * pv;
            }
            b[r] -= f * b[c];
        }
    }
    let mut x = [0.0; 3];
    for c in (0..3).rev() {
        let s: f64 = (c + 1..3).map(|k| a[c][k] * x[k]).sum();
        x[c] = (b[c] - s) / a[c][c];
    }
    x.iter().all(|t| t.is_finite()).then_some(x)
}

/// The best-fit circular arc through the points, running from the first
/// point to the last in `turn` direction (so `turn` also decides which of
/// the two arcs between them is meant). The circle minimises the *radial*
/// distances (geometric least squares): an algebraic fit seeds it and
/// Gauss-Newton refines it. `start` and `end` are the first and last point
/// moved radially onto the circle.
pub fn best_fit_arc(points: &[Point], turn: Rotation) -> Result<Fit> {
    check_fit_points(points, 3, "best-fit arc")?;
    let (m, d) = centred(points, "best-fit arc")?;
    let extent = d.iter().fold(0.0_f64, |a, &q| a.max(len(q)));
    if extent <= EPS {
        return err("best-fit arc: the points are all the same point");
    }
    // Collinear points have no circle.
    let (f, l) = (d[0], d[d.len() - 1]);
    let chord = sub(l, f);
    if len(chord) > EPS {
        let u = unit(chord);
        if d.iter().all(|&q| cross(u, sub(q, f)).abs() < 1e-9 * extent) {
            return err("best-fit arc: the points are in a straight line, so no arc fits");
        }
    }
    // Seed: algebraic (Kasa) fit, u^2+v^2 + D u + E v + F = 0, in units of extent.
    let mut a = [[0.0; 3]; 3];
    let mut b = [0.0; 3];
    for q in &d {
        let (x, y) = (q.0 / extent, q.1 / extent);
        let row = [x, y, 1.0];
        let t = -(x * x + y * y);
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] += row[i] * row[j];
            }
            b[i] += row[i] * t;
        }
    }
    let Some(s) = solve3(a, b) else {
        return err("best-fit arc: the points are in a straight line, so no arc fits");
    };
    let mut c = (-s[0] / 2.0 * extent, -s[1] / 2.0 * extent);
    let r2 = (s[0] * s[0] + s[1] * s[1]) / 4.0 - s[2];
    if r2 <= 0.0 || !r2.is_finite() {
        return err("best-fit arc: no circle fits these points");
    }
    let mut r = r2.sqrt() * extent;
    // Gauss-Newton on residuals |p - c| - r, with step halving.
    let cost = |c: V, r: f64| -> f64 { d.iter().map(|&q| (len(sub(q, c)) - r).powi(2)).sum() };
    let mut cur = cost(c, r);
    let mut done = false;
    for _ in 0..FIT_MAX_ITER {
        let mut jtj = [[0.0; 3]; 3];
        let mut jtr = [0.0; 3];
        for &q in &d {
            let w = sub(q, c);
            let dist = len(w);
            if dist < EPS {
                return err("best-fit arc: a point lies at the middle of the fitted circle");
            }
            let row = [-w.0 / dist, -w.1 / dist, -1.0];
            let res = dist - r;
            for i in 0..3 {
                for j in 0..3 {
                    jtj[i][j] += row[i] * row[j];
                }
                jtr[i] -= row[i] * res;
            }
        }
        let Some(step) = solve3(jtj, jtr) else {
            return err("best-fit arc: the fit is degenerate (the points are nearly in a straight line)");
        };
        let size = step[0].hypot(step[1]).max(step[2].abs());
        let tol = 1e-12 * extent.max(r);
        let mut k = 1.0;
        let mut moved = false;
        for _ in 0..40 {
            let (c2, r2) = ((c.0 + k * step[0], c.1 + k * step[1]), r + k * step[2]);
            if r2 > 0.0 {
                let n = cost(c2, r2);
                if n <= cur {
                    c = c2;
                    r = r2;
                    cur = n;
                    moved = true;
                    break;
                }
            }
            k *= 0.5;
        }
        if size <= tol || (!moved && size <= 1e-8 * extent.max(r)) {
            done = true;
            break;
        }
        if !moved {
            break;
        }
    }
    if !done {
        return err("best-fit arc: the fit did not converge");
    }
    if !(r.is_finite() && r > EPS && r < 1e9 * extent) {
        return err("best-fit arc: the fitted radius is not usable (the points are nearly in a straight line)");
    }
    // The points must run round the circle in `turn` direction, less than a
    // full turn (sum of the wrapped angle steps about the centre).
    let total: f64 = d.windows(2).map(|w| {
        let (a, b) = (sub(w[0], c), sub(w[1], c));
        cross(a, b).atan2(dot(a, b))
    }).sum();
    let sign = if matches!(turn, Rotation::Ccw) { 1.0 } else { -1.0 };
    if total * sign <= 0.0 {
        let runs = if total > 0.0 { "counter-clockwise" } else { "clockwise" };
        return err(format!("best-fit arc: the points run {runs} round the fitted circle, against the chosen direction"));
    }
    if total.abs() >= std::f64::consts::TAU {
        return err("best-fit arc: the points go a full circle or more round the fitted circle");
    }
    let radial = |q: V| add(c, mul(unit(sub(q, c)), r));
    let entity = arc_entity(
        pt(add(m, c)),
        r,
        turn,
        pt(add(m, radial(d[0]))),
        pt(add(m, radial(d[d.len() - 1]))),
    )?;
    let (rms, max_residual) = fit_stats(d.iter().map(|&q| len(sub(q, c)) - r));
    Ok(Fit { entity, rms, max_residual })
}

// ---------------------------------------------------------------------------
// A chain of layout entities becomes an alignment
// ---------------------------------------------------------------------------

/// One link of a layout chain, in travel order.
///
/// Lines and arcs that came from [`fixed_line`], [`arc_entity`] or a best
/// fit are *trimmed* to the pieces beside them: a line between two curves
/// starts where the first curve ends and ends where the second begins (its
/// own end points are used only on a side with no curve neighbour). A curve
/// ([`free_curve`], [`floating_curve`]) or spiral-curve-spiral
/// ([`free_scs`]) is never changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChainPiece {
    Entity(Entity),
    Curve(LayoutCurve),
    Scs(Scs),
}

impl From<Entity> for ChainPiece {
    fn from(e: Entity) -> Self {
        Self::Entity(e)
    }
}
impl From<LayoutCurve> for ChainPiece {
    fn from(c: LayoutCurve) -> Self {
        Self::Curve(c)
    }
}
impl From<Scs> for ChainPiece {
    fn from(s: Scs) -> Self {
        Self::Scs(s)
    }
}
impl From<Fit> for ChainPiece {
    fn from(f: Fit) -> Self {
        Self::Entity(f.entity)
    }
}

impl ChainPiece {
    fn label(&self) -> &'static str {
        match self {
            Self::Entity(Entity::Line { .. }) => "line",
            Self::Entity(Entity::Arc { .. }) => "arc",
            Self::Curve(_) => "curve",
            Self::Scs(_) => "spiral-curve-spiral",
        }
    }
}

/// Largest gap (m) between one element's end and the next's start.
pub const CHAIN_GAP_TOL: f64 = 1e-3;
/// Largest tangent break (rad) at a join: 0.002 degrees, about 3.5 mm
/// sideways over 100 m.
pub const CHAIN_ANGLE_TOL: f64 = 3.5e-5;

/// An element ready to store, with its end points and the forward
/// directions there, for the join checks.
struct Link {
    piece: usize,
    data: ElementData,
    start: V,
    end: V,
    dir_start: V,
    dir_end: V,
}

fn curve_link(piece: usize, e: Entity) -> Link {
    let Entity::Arc { center, turn, start, end, .. } = e else { unreachable!("an arc") };
    Link {
        piece,
        data: ElementData::Curve(CurveData {
            name: None,
            desc: None,
            sta_start: None,
            rot: turn,
            start,
            center,
            end,
            pi: None,
            crv_type: None,
            length: None,
            delta: None,
            dir_start: None,
            dir_end: None,
            chord: None,
            tangent: None,
            mid_ord: None,
            external: None,
        }),
        start: v(start),
        end: v(end),
        dir_start: e.direction_at(v(start)),
        dir_end: e.direction_at(v(end)),
    }
}

fn line_link(piece: usize, p1: Point, p2: Point) -> Link {
    let d = unit(sub(v(p2), v(p1)));
    Link {
        piece,
        data: ElementData::Line(LineData { name: None, desc: None, sta_start: None, start: p1, end: p2, length: None, dir: None }),
        start: v(p1),
        end: v(p2),
        dir_start: d,
        dir_end: d,
    }
}

/// A spiral from `from` (heading `h`) to `to`, curvature `k0` → `k1` over
/// `l` (both given as tuples). Both curvatures must turn the same way (or one be 0): a
/// spiral that crosses from one turn to the other is a reverse clothoid,
/// which is not one stored element.
fn spiral_link(piece: usize, (from, h, to): (V, f64, V), (k0, k1, l): (f64, f64, f64), what: &str) -> Result<Link> {
    if k0 * k1 < 0.0 {
        return err(format!(
            "the {what} spiral runs between arcs that turn opposite ways: \
             a reverse spiral is not supported, use a spiral-curve-spiral beside a line or an arc of the same turn"
        ));
    }
    let h1 = h + (k0 + k1) / 2.0 * l;
    // The PI is where the tangents at the two ends meet.
    let (d0, d1) = ((h.cos(), h.sin()), (h1.cos(), h1.sin()));
    let den = cross(d0, d1);
    let pi = if den.abs() > 1e-9 {
        add(from, mul(d0, cross(sub(to, from), d1) / den))
    } else {
        add(from, mul(d0, len(sub(to, from)) / 2.0))
    };
    let k = if k0 != 0.0 { k0 } else { k1 };
    let radius = |k: f64| if k == 0.0 { f64::INFINITY } else { 1.0 / k.abs() };
    let data = ElementData::Spiral(SpiralData {
        name: None,
        desc: None,
        sta_start: None,
        spi_type: None,
        rot: if k > 0.0 { Rotation::Ccw } else { Rotation::Cw },
        start: pt(from),
        pi: pt(pi),
        end: pt(to),
        length: l,
        radius_start: radius(k0),
        radius_end: radius(k1),
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    });
    Ok(Link { piece, data, start: from, end: to, dir_start: d0, dir_end: d1 })
}

/// Fixed links of a piece that is never trimmed: its start point, end point.
fn fixed_ends(p: &ChainPiece) -> Option<(V, V)> {
    match p {
        ChainPiece::Entity(_) => None,
        ChainPiece::Curve(c) => Some((v(c.start), v(c.end))),
        ChainPiece::Scs(s) => Some((v(s.ts), v(s.st))),
    }
}

/// Trim a line or arc entity so it runs from `from` to `to` (each given
/// only where a curve neighbour fixes it). `i` is the 1-based piece number.
fn trim_entity(i: usize, e: Entity, from: Option<V>, to: Option<V>) -> Result<Entity> {
    let off = |p: V| match e {
        Entity::Line { p1, p2 } => cross(unit(sub(v(p2), v(p1))), sub(p, v(p1))).abs(),
        Entity::Arc { center, radius, .. } => (len(sub(p, v(center))) - radius).abs(),
    };
    for (what, q) in [("start", from), ("end", to)] {
        if let Some(q) = q {
            if off(q) > CHAIN_GAP_TOL {
                return err(format!(
                    "piece {i} ({}): the neighbouring curve's {what} point is {:.4} m off it, more than {CHAIN_GAP_TOL} m",
                    ChainPiece::Entity(e).label(),
                    off(q)
                ));
            }
        }
    }
    let (s0, s1) = (from.map(|q| e.station_of(q)), to.map(|q| e.station_of(q)));
    let (a, b) = (s0.unwrap_or(0.0), s1.unwrap_or_else(|| match e {
        Entity::Line { p1, p2 } => p1.distance(p2),
        Entity::Arc { start, end, center, turn, radius } => sweep_between(v(center), v(start), v(end), turn) * radius,
    }));
    if b - a <= EPS {
        return err(format!(
            "piece {i} ({}): the curves beside it leave it no length (it would run from {a:.3} to {b:.3} m along itself)",
            ChainPiece::Entity(e).label()
        ));
    }
    let new = match e {
        Entity::Line { p1, p2 } => Entity::Line { p1: from.map_or(p1, pt), p2: to.map_or(p2, pt) },
        Entity::Arc { center, radius, turn, start, end } => {
            Entity::Arc { center, radius, turn, start: from.map_or(start, pt), end: to.map_or(end, pt) }
        }
    };
    new.validate()?;
    Ok(new)
}

/// Turn a chain of layout entities into an alignment, in order, starting at
/// station `sta_start`.
///
/// Lines and arcs are trimmed to the curves beside them (see
/// [`ChainPiece`]); a spiral-curve-spiral becomes an entry spiral, an arc
/// and an exit spiral. At each join the end of one element must meet the
/// start of the next within [`CHAIN_GAP_TOL`] and their tangents within
/// [`CHAIN_ANGLE_TOL`], or the build is refused naming the join and its
/// size. The result is checked by building it as an [`Alignment`].
pub fn alignment_from_chain(name: &str, sta_start: f64, pieces: &[ChainPiece]) -> Result<AlignmentData> {
    if pieces.is_empty() {
        return err("the chain is empty");
    }
    if !sta_start.is_finite() {
        return err("the start station is not a finite number");
    }
    let mut links: Vec<Link> = Vec::new();
    for (k, piece) in pieces.iter().enumerate() {
        let i = k + 1;
        match piece {
            ChainPiece::Entity(e) => {
                e.validate().map_err(|x| crate::Error(format!("piece {i}: {}", x.0)))?;
                let prev = k.checked_sub(1).and_then(|j| fixed_ends(&pieces[j])).map(|f| f.1);
                let next = pieces.get(k + 1).and_then(fixed_ends).map(|f| f.0);
                let e = trim_entity(i, *e, prev, next)?;
                links.push(match e {
                    Entity::Line { p1, p2 } => line_link(i, p1, p2),
                    arc => curve_link(i, arc),
                });
            }
            ChainPiece::Curve(c) => {
                check_curve(*c).map_err(|x| crate::Error(format!("piece {i}: {}", x.0)))?;
                let e = Entity::Arc { center: c.center, radius: c.radius, turn: c.turn, start: c.start, end: c.end };
                links.push(curve_link(i, e));
            }
            ChainPiece::Scs(s) => {
                check_curve(s.arc).map_err(|x| crate::Error(format!("piece {i}: {}", x.0)))?;
                let kk = turn_sign(s.arc.turn) / s.arc.radius;
                let arc = Entity::Arc {
                    center: s.arc.center,
                    radius: s.arc.radius,
                    turn: s.arc.turn,
                    start: s.arc.start,
                    end: s.arc.end,
                };
                // Headings at the spiral ends come from the arc, so the
                // spirals meet it exactly.
                let h_sc = heading(arc.direction_at(v(s.arc.start)));
                let h_cs = heading(arc.direction_at(v(s.arc.end)));
                let h_ts = h_sc - (s.curvature_first + kk) / 2.0 * s.ls_in;
                let entry = spiral_link(i, (v(s.ts), h_ts, v(s.arc.start)), (s.curvature_first, kk, s.ls_in), "entry")
                    .map_err(|x| crate::Error(format!("piece {i}: {}", x.0)))?;
                let exit = spiral_link(i, (v(s.arc.end), h_cs, v(s.st)), (kk, s.curvature_second, s.ls_out), "exit")
                    .map_err(|x| crate::Error(format!("piece {i}: {}", x.0)))?;
                links.push(entry);
                links.push(curve_link(i, arc));
                links.push(exit);
            }
        }
    }
    for w in links.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let gap = len(sub(b.start, a.end));
        let kind = |l: &Link| pieces[l.piece - 1].label();
        let join = if a.piece == b.piece {
            format!("inside piece {} ({})", a.piece, kind(a))
        } else {
            format!("between piece {} ({}) and piece {} ({})", a.piece, kind(a), b.piece, kind(b))
        };
        if gap > CHAIN_GAP_TOL {
            return err(format!("gap {join}: the end and the next start are {gap:.4} m apart, more than {CHAIN_GAP_TOL} m"));
        }
        let brk = wrap_pi(heading(b.dir_start) - heading(a.dir_end)).abs();
        if brk > CHAIN_ANGLE_TOL {
            return err(format!(
                "tangent break {join}: the directions differ by {:.4} degrees, more than {:.4} degrees",
                brk.to_degrees(),
                CHAIN_ANGLE_TOL.to_degrees()
            ));
        }
    }
    let data = AlignmentData {
        name: Some(name.to_owned()),
        sta_start: Some(sta_start),
        start: Some(pt(links[0].start)),
        coord_geom: links.into_iter().map(|l| l.data).collect(),
        ..Default::default()
    };
    // Build it, so what is returned is known to load.
    super::Alignment::new(&data)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    /// Point from (easting x, northing y).
    fn p(x: f64, y: f64) -> Point {
        Point::new(y, x)
    }
    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }
    fn at(pt: Point, x: f64, y: f64) {
        close(pt.e, x);
        close(pt.n, y);
    }

    #[test]
    fn fixed_line_validates() {
        assert!(fixed_line(p(0.0, 0.0), p(1.0, 0.0)).is_ok());
        assert!(fixed_line(p(1.0, 1.0), p(1.0, 1.0)).is_err());
        assert!(fixed_line(p(f64::NAN, 0.0), p(1.0, 0.0)).is_err());
        assert!(fixed_line(p(0.0, 0.0), p(f64::INFINITY, 0.0)).is_err());
    }

    #[test]
    fn arc_entity_validates() {
        let c = p(0.0, 0.0);
        assert!(arc_entity(c, 100.0, Rotation::Ccw, p(100.0, 0.0), p(0.0, 100.0)).is_ok());
        assert!(arc_entity(c, 100.0, Rotation::Ccw, p(90.0, 0.0), p(0.0, 100.0)).is_err());
        assert!(arc_entity(c, 0.0, Rotation::Ccw, c, c).is_err());
        assert!(arc_entity(c, f64::NAN, Rotation::Ccw, c, c).is_err());
    }

    #[test]
    fn free_left_between_lines() {
        let e1 = fixed_line(p(0.0, 0.0), p(100.0, 0.0)).unwrap();
        let e2 = fixed_line(p(200.0, 100.0), p(200.0, 300.0)).unwrap();
        let c = free_curve(&e1, &e2, 100.0, Rotation::Ccw).unwrap();
        at(c.center, 100.0, 100.0);
        at(c.start, 100.0, 0.0);
        at(c.end, 200.0, 100.0);
        close(c.sweep, FRAC_PI_2);
        close(c.trim_first, 100.0);
        close(c.trim_second.unwrap(), 0.0);
        close(c.length(), 100.0 * FRAC_PI_2);
    }

    #[test]
    fn free_right_between_lines() {
        let e1 = fixed_line(p(0.0, 0.0), p(100.0, 0.0)).unwrap();
        let e2 = fixed_line(p(200.0, 100.0), p(200.0, -100.0)).unwrap();
        let c = free_curve(&e1, &e2, 50.0, Rotation::Cw).unwrap();
        at(c.center, 150.0, -50.0);
        at(c.start, 150.0, 0.0);
        at(c.end, 200.0, -50.0);
        close(c.sweep, FRAC_PI_2);
        close(c.trim_first, 150.0);
        close(c.trim_second.unwrap(), 150.0);
    }

    #[test]
    fn free_refuses() {
        let e1 = fixed_line(p(0.0, 0.0), p(100.0, 0.0)).unwrap();
        let par = fixed_line(p(0.0, 10.0), p(100.0, 10.0)).unwrap();
        let msg = free_curve(&e1, &par, 20.0, Rotation::Ccw).unwrap_err().0;
        assert!(msg.contains("parallel"), "{msg}");
        let e2 = fixed_line(p(200.0, 100.0), p(200.0, 300.0)).unwrap();
        assert!(free_curve(&e1, &e2, 0.0, Rotation::Ccw).is_err());
        assert!(free_curve(&e1, &e2, -5.0, Rotation::Ccw).is_err());
        assert!(free_curve(&e1, &e2, f64::NAN, Rotation::Ccw).is_err());
        assert!(free_curve(&e1, &e2, f64::INFINITY, Rotation::Ccw).is_err());
        // An arc and a line too far apart for a small radius.
        let arc = arc_entity(p(0.0, 500.0), 100.0, Rotation::Ccw, p(100.0, 500.0), p(0.0, 600.0))
            .unwrap();
        let msg = free_curve(&e1, &arc, 10.0, Rotation::Ccw).unwrap_err().0;
        assert!(msg.contains("no curve"), "{msg}");
        // Same side, same radius: lies on the arc itself.
        let msg = free_curve(&e1, &arc, 100.0, Rotation::Ccw).unwrap_err().0;
        assert!(msg.contains("arc"), "{msg}");
        // Concentric arcs.
        let a1 = arc_entity(p(0.0, 0.0), 100.0, Rotation::Ccw, p(100.0, 0.0), p(0.0, 100.0)).unwrap();
        let a2 = arc_entity(p(0.0, 0.0), 200.0, Rotation::Ccw, p(200.0, 0.0), p(0.0, 200.0)).unwrap();
        let msg = free_curve(&a1, &a2, 30.0, Rotation::Ccw).unwrap_err().0;
        assert!(msg.contains("concentric"), "{msg}");
    }

    /// Tangency and radius of a free curve against its two entities.
    fn check_tangent(e: &Entity, c: &LayoutCurve, at_start: bool) {
        let cc = v(c.center);
        let t = if at_start { v(c.start) } else { v(c.end) };
        close(len(sub(t, cc)), c.radius);
        let dir_curve = {
            let r = sub(t, cc);
            unit(match c.turn {
                Rotation::Ccw => (-r.1, r.0),
                Rotation::Cw => (r.1, -r.0),
            })
        };
        let dir_e = e.direction_at(t);
        // Same forward direction: tangent to 1e-9.
        close(dir_curve.0, dir_e.0);
        close(dir_curve.1, dir_e.1);
        // And the point is on the entity.
        match *e {
            Entity::Line { p1, p2 } => {
                let d = unit(sub(v(p2), v(p1)));
                close(cross(sub(t, v(p1)), d), 0.0);
            }
            Entity::Arc { center, radius, .. } => close(len(sub(t, v(center))), radius),
        }
    }

    #[test]
    fn free_all_turn_and_entity_cases_are_tangent() {
        let line = fixed_line(p(0.0, 0.0), p(100.0, 0.0)).unwrap();
        let line2 = fixed_line(p(300.0, 50.0), p(350.0, 400.0)).unwrap();
        let arcl = arc_entity(p(0.0, 300.0), 80.0, Rotation::Ccw, p(80.0, 300.0), p(0.0, 380.0))
            .unwrap();
        let arcr = arc_entity(p(400.0, 100.0), 120.0, Rotation::Cw, p(400.0, 220.0), p(520.0, 100.0))
            .unwrap();
        let ents = [line, line2, arcl, arcr];
        let mut built = 0;
        for a in &ents {
            for b in &ents {
                for &r in &[10.0, 35.0, 80.0, 150.0] {
                    for turn in [Rotation::Ccw, Rotation::Cw] {
                        if let Ok(c) = free_curve(a, b, r, turn) {
                            built += 1;
                            close(c.radius, r);
                            assert!(c.sweep > 0.0 && c.sweep < TAU);
                            check_tangent(a, &c, true);
                            check_tangent(b, &c, false);
                        }
                    }
                }
            }
        }
        assert!(built > 30, "only {built} cases built");
    }

    #[test]
    fn free_line_to_arc_hand() {
        // Line y = 0 heading +x, arc centre (0,300) r 100 turning right
        // (from (100,300) round to (0,200)). A left curve of R 100 has its
        // centre on y = 100 and 200 (= r + R) from (0,300): (0,100).
        let line = fixed_line(p(-100.0, 0.0), p(0.0, 0.0)).unwrap();
        let arc = arc_entity(p(0.0, 300.0), 100.0, Rotation::Cw, p(100.0, 300.0), p(0.0, 200.0))
            .unwrap();
        let c = free_curve(&line, &arc, 100.0, Rotation::Ccw).unwrap();
        at(c.center, 0.0, 100.0);
        at(c.start, 0.0, 0.0);
        at(c.end, 0.0, 200.0);
        close(c.sweep, PI);
        close(c.trim_first, 100.0);
        close(c.trim_second.unwrap(), 100.0 * FRAC_PI_2);
        check_tangent(&line, &c, true);
        check_tangent(&arc, &c, false);
    }

    #[test]
    fn floating_auto() {
        let e = fixed_line(p(-50.0, 0.0), p(0.0, 0.0)).unwrap();
        let c = floating_curve(&e, p(100.0, 100.0), FloatRadius::Auto).unwrap();
        assert_eq!(c.turn, Rotation::Ccw);
        close(c.radius, 100.0);
        at(c.center, 0.0, 100.0);
        at(c.start, 0.0, 0.0);
        at(c.end, 100.0, 100.0);
        close(c.sweep, FRAC_PI_2);
        close(c.trim_first, 50.0);
        assert!(c.trim_second.is_none());
        check_tangent(&e, &c, true);
        // A point on the right gives a right turn.
        let c = floating_curve(&e, p(100.0, -100.0), FloatRadius::Auto).unwrap();
        assert_eq!(c.turn, Rotation::Cw);
        at(c.center, 0.0, -100.0);
        // Straight ahead, or at the end: refused.
        assert!(floating_curve(&e, p(100.0, 0.0), FloatRadius::Auto).is_err());
        assert!(floating_curve(&e, p(0.0, 0.0), FloatRadius::Auto).is_err());
        assert!(floating_curve(&e, p(f64::NAN, 1.0), FloatRadius::Auto).is_err());
    }

    #[test]
    fn floating_auto_from_arc_end() {
        // Left arc ending at (0,100) heading -x; a point beyond.
        let arc = arc_entity(p(0.0, 0.0), 100.0, Rotation::Ccw, p(100.0, 0.0), p(0.0, 100.0))
            .unwrap();
        let q = p(-100.0, 200.0);
        let c = floating_curve(&arc, q, FloatRadius::Auto).unwrap();
        assert_eq!(c.turn, Rotation::Cw);
        close(len(sub(v(c.end), v(c.center))), c.radius);
        check_tangent(&arc, &c, true);
        close(c.trim_first, 100.0 * FRAC_PI_2);
    }

    #[test]
    fn floating_fixed_picks_smaller_sweep() {
        let e = fixed_line(p(-50.0, 0.0), p(0.0, 0.0)).unwrap();
        let c = floating_curve(
            &e,
            p(100.0, 100.0),
            FloatRadius::Fixed { radius: 100.0, turn: Rotation::Ccw },
        )
        .unwrap();
        at(c.center, 0.0, 100.0);
        at(c.start, 0.0, 0.0);
        close(c.sweep, FRAC_PI_2);
        close(c.trim_first, 50.0);
        check_tangent(&e, &c, true);
        close(len(sub(v(c.end), v(c.center))), 100.0);
        // Too small a radius for the point.
        let msg = floating_curve(
            &e,
            p(100.0, 100.0),
            FloatRadius::Fixed { radius: 10.0, turn: Rotation::Ccw },
        )
        .unwrap_err()
        .0;
        assert!(msg.contains("too small"), "{msg}");
        assert!(floating_curve(
            &e,
            p(100.0, 100.0),
            FloatRadius::Fixed { radius: f64::NAN, turn: Rotation::Cw }
        )
        .is_err());
    }

    #[test]
    fn floating_fixed_on_an_arc() {
        let arc = arc_entity(p(0.0, 0.0), 100.0, Rotation::Ccw, p(100.0, 0.0), p(0.0, 100.0))
            .unwrap();
        for (turn, q) in [(Rotation::Ccw, p(-60.0, 60.0)), (Rotation::Cw, p(-150.0, 100.0))] {
            let c = floating_curve(
                &arc,
                q,
                FloatRadius::Fixed { radius: 60.0, turn },
            )
            .unwrap();
            close(len(sub(v(c.end), v(c.center))), 60.0);
            check_tangent(&arc, &c, true);
        }
    }

    #[test]
    fn hand_built_bad_entities_are_refused() {
        let good = fixed_line(p(0.0, 0.0), p(10.0, 0.0)).unwrap();
        let bads = [
            Entity::Line { p1: p(f64::NAN, 0.0), p2: p(1.0, 0.0) },
            Entity::Line { p1: p(1.0, 1.0), p2: p(1.0, 1.0) },
            Entity::Arc {
                center: p(0.0, 0.0),
                radius: f64::NAN,
                turn: Rotation::Ccw,
                start: p(1.0, 0.0),
                end: p(0.0, 1.0),
            },
            Entity::Arc {
                center: p(0.0, 0.0),
                radius: -5.0,
                turn: Rotation::Ccw,
                start: p(5.0, 0.0),
                end: p(0.0, 5.0),
            },
        ];
        for b in bads {
            assert!(free_curve(&b, &good, 10.0, Rotation::Ccw).is_err());
            assert!(free_curve(&good, &b, 10.0, Rotation::Ccw).is_err());
            assert!(floating_curve(&b, p(5.0, 5.0), FloatRadius::Auto).is_err());
            assert!(floating_curve(
                &b,
                p(5.0, 5.0),
                FloatRadius::Fixed { radius: 10.0, turn: Rotation::Ccw }
            )
            .is_err());
        }
    }

    #[test]
    fn floating_fixed_names_the_real_cause() {
        let e = fixed_line(p(-50.0, 0.0), p(0.0, 0.0)).unwrap();
        let fx = FloatRadius::Fixed { radius: 100.0, turn: Rotation::Ccw };
        let on = floating_curve(&e, p(30.0, 0.0), fx).unwrap_err().0;
        assert!(on.contains("on the line") && !on.contains("too small"), "{on}");
        let far = floating_curve(&e, p(30.0, -20.0), fx).unwrap_err().0;
        assert!(far.contains("far side") && !far.contains("too small"), "{far}");
    }

    // ---- free_scs ----

    /// Tangent and curvature continuity at TS, SC, CS and ST, and that the
    /// reported points lie where the spirals say.
    fn check_scs(e1: &Entity, e2: &Entity, s: &Scs, tol: f64) {
        let kk = turn_sign(s.arc.turn) / s.arc.radius;
        let c = v(s.arc.center);
        let (sc, cs, ts, st) = (v(s.arc.start), v(s.arc.end), v(s.ts), v(s.st));
        // TS is on the first entity at the reported station.
        assert!(len(sub(e1.point_at_station(s.arc.trim_first), ts)) < tol);
        assert!(len(sub(e2.point_at_station(s.arc.trim_second.unwrap()), st)) < tol);
        // Entry spiral: starts along the entity, ends at SC on the arc,
        // tangent to it.
        let h1 = heading(e1.direction_at(ts));
        let (e, hh) = clothoid_piece(ts, h1, e1.curvature(), kk, s.ls_in);
        assert!(len(sub(e, sc)) < tol, "SC {:?} vs {:?}", e, sc);
        let arc_dir = |p: V| {
            let r = sub(p, c);
            heading(match s.arc.turn {
                Rotation::Ccw => (-r.1, r.0),
                Rotation::Cw => (r.1, -r.0),
            })
        };
        assert!(wrap_pi(hh - arc_dir(sc)).abs() < tol, "SC tangent");
        assert!((len(sub(sc, c)) - s.arc.radius).abs() < tol);
        assert!((len(sub(cs, c)) - s.arc.radius).abs() < tol);
        // Exit spiral: leaves CS along the arc, ends at ST along the entity.
        let h2 = heading(e2.direction_at(st));
        let (e, hh) = clothoid_piece(cs, arc_dir(cs), kk, e2.curvature(), s.ls_out);
        assert!(len(sub(e, st)) < tol, "ST {:?} vs {:?}", e, st);
        assert!(wrap_pi(hh - h2).abs() < tol, "ST tangent");
        // The sweep agrees with the points.
        let sw = sweep_between(c, sc, cs, s.arc.turn);
        assert!(wrap_pi(sw - s.arc.sweep).abs() < tol);
        assert!(s.arc.sweep > 0.0);
        close(s.length(), s.ls_in + s.arc.length() + s.ls_out);
    }

    #[test]
    fn scs_line_line_matches_set_pi_curve() {
        use crate::alignment::build::{curve_at, Pi};
        let (a, pi, b) = (p(0.0, 0.0), p(300.0, 0.0), p(500.0, 250.0));
        for (rot, r, l1, l2) in [(Rotation::Ccw, 250.0, 80.0, 80.0), (Rotation::Ccw, 400.0, 60.0, 60.0)] {
            let e1 = fixed_line(a, pi).unwrap();
            let e2 = fixed_line(pi, b).unwrap();
            let s = free_scs(&e1, &e2, r, l1, l2, rot).unwrap();
            check_scs(&e1, &e2, &s, 1e-7);
            let mut pis = vec![Pi::new(a, None), Pi::new(pi, Some(r)), Pi::new(b, None)];
            pis[1].spiral_in = l1;
            pis[1].spiral_out = l2;
            let (t1, t2) = curve_at(&pis, 1).unwrap();
            let d1 = unit(sub(v(pi), v(a)));
            let d2 = unit(sub(v(b), v(pi)));
            assert!(len(sub(v(s.ts), sub(v(pi), mul(d1, t1)))) < 1e-6);
            assert!(len(sub(v(s.st), add(v(pi), mul(d2, t2)))) < 1e-6);
        }
    }

    #[test]
    fn scs_line_line_unequal_and_right() {
        let e1 = fixed_line(p(0.0, 0.0), p(300.0, 0.0)).unwrap();
        let e2 = fixed_line(p(300.0, 0.0), p(500.0, -250.0)).unwrap();
        let s = free_scs(&e1, &e2, 250.0, 50.0, 120.0, Rotation::Cw).unwrap();
        check_scs(&e1, &e2, &s, 1e-7);
        assert_eq!(s.curvature_first, 0.0);
        let s = free_scs(&e1, &e2, 250.0, 120.0, 50.0, Rotation::Cw).unwrap();
        check_scs(&e1, &e2, &s, 1e-7);
        close(s.ls_in, 120.0);
        close(s.ls_out, 50.0);
    }

    #[test]
    fn scs_unequal_cw_matches_curve_at() {
        use crate::alignment::build::{curve_at, Pi};
        let (a, pi, b) = (p(0.0, 0.0), p(300.0, 0.0), p(500.0, -250.0));
        for (r, l1, l2) in [(250.0, 50.0, 120.0), (250.0, 120.0, 50.0), (180.0, 30.0, 90.0)] {
            let e1 = fixed_line(a, pi).unwrap();
            let e2 = fixed_line(pi, b).unwrap();
            let s = free_scs(&e1, &e2, r, l1, l2, Rotation::Cw).unwrap();
            let mut pis = vec![Pi::new(a, None), Pi::new(pi, Some(r)), Pi::new(b, None)];
            pis[1].spiral_in = l1;
            pis[1].spiral_out = l2;
            let (t1, t2) = curve_at(&pis, 1).unwrap();
            let d1 = unit(sub(v(pi), v(a)));
            let d2 = unit(sub(v(b), v(pi)));
            assert!(len(sub(v(s.ts), sub(v(pi), mul(d1, t1)))) < 1e-6);
            assert!(len(sub(v(s.st), add(v(pi), mul(d2, t2)))) < 1e-6);
        }
    }

    #[test]
    fn scs_sweep_never_wraps_into_a_loop() {
        // 10 degree deflection, R50: the spirals use up the sweep from about
        // Ls 120 up; longer ones used to wrap round and return a loop.
        let d = 10f64.to_radians();
        let e1 = fixed_line(p(0.0, 0.0), p(300.0, 0.0)).unwrap();
        let e2 = fixed_line(p(300.0, 0.0), p(300.0 + 200.0 * d.cos(), 200.0 * d.sin())).unwrap();
        for ls in [120.0, 170.0, 200.0, 400.0, 1000.0] {
            let r = free_scs(&e1, &e2, 50.0, ls, ls, Rotation::Ccw);
            assert!(r.is_err(), "Ls {ls} gave {:?}", r.map(|s| s.arc.sweep));
        }
        let ok = free_scs(&e1, &e2, 50.0, 5.0, 5.0, Rotation::Ccw).unwrap();
        assert!(ok.arc.sweep > 0.0 && ok.arc.sweep < d);
    }

    #[test]
    fn scs_works_at_utm_coordinates() {
        let (e0, n0) = (500_000.0, 9_000_000.0);
        let e1 = fixed_line(Point::new(n0, e0), Point::new(n0, e0 + 300.0)).unwrap();
        let e2 = fixed_line(Point::new(n0, e0 + 300.0), Point::new(n0 + 200.0, e0 + 450.0)).unwrap();
        for r in [5.0, 20.0, 100.0] {
            for ls in [2.0, 10.0] {
                let s = free_scs(&e1, &e2, r, ls, ls, Rotation::Ccw);
                if let Err(e) = &s {
                    assert!(e.to_string().contains("overlap"), "R{r} Ls{ls}: {e}");
                }
            }
        }
        let s = free_scs(&e1, &e2, 5.0, 2.0, 2.0, Rotation::Ccw).unwrap();
        check_scs(&e1, &e2, &s, 1e-6);
    }

    #[test]
    fn scs_refuses_huge_spiral_length_quickly() {
        let e1 = fixed_line(p(0.0, 0.0), p(300.0, 0.0)).unwrap();
        let e2 = fixed_line(p(300.0, 0.0), p(500.0, 250.0)).unwrap();
        let t = std::time::Instant::now();
        for ls in [2e5, 1e7, 1e12, 1e300] {
            let e = free_scs(&e1, &e2, 250.0, ls, 50.0, Rotation::Ccw).unwrap_err();
            assert!(e.to_string().contains("limit"), "{e}");
        }
        assert!(t.elapsed().as_secs() < 2);
    }

    #[test]
    fn scs_with_arcs_all_combinations() {
        // Deterministic sweep over lines and arcs; every accepted result must
        // be continuous at all four joins.
        let mut seed = 12345u64;
        let mut rnd = move |lo: f64, hi: f64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((seed >> 11) as f64 / (1u64 << 53) as f64)
        };
        let mut ok = [0usize; 4];
        for _ in 0..3000 {
            let kind = (rnd(0.0, 4.0) as usize).min(3);
            let mk = |rnd: &mut dyn FnMut(f64, f64) -> f64, x: f64, y: f64, arc: bool| -> Entity {
                let ang = rnd(0.0, TAU);
                if arc {
                    let r = rnd(150.0, 600.0);
                    let turn = if rnd(0.0, 1.0) < 0.5 { Rotation::Ccw } else { Rotation::Cw };
                    let c = (x + rnd(-300.0, 300.0), y + rnd(-300.0, 300.0));
                    let a0 = rnd(0.0, TAU);
                    let sw = rnd(0.2, 1.0);
                    let sgn = turn_sign(turn);
                    let st = (c.0 + r * a0.cos(), c.1 + r * a0.sin());
                    let en = (c.0 + r * (a0 + sgn * sw).cos(), c.1 + r * (a0 + sgn * sw).sin());
                    arc_entity(pt(c), r, turn, pt(st), pt(en)).unwrap()
                } else {
                    let l = rnd(100.0, 400.0);
                    fixed_line(p(x, y), p(x + l * ang.cos(), y + l * ang.sin())).unwrap()
                }
            };
            let e1 = mk(&mut rnd, 0.0, 0.0, kind & 1 == 1);
            let (x2, y2) = (rnd(-800.0, 800.0), rnd(-800.0, 800.0));
            let e2 = mk(&mut rnd, x2, y2, kind & 2 == 2);
            let turn = if rnd(0.0, 1.0) < 0.5 { Rotation::Ccw } else { Rotation::Cw };
            let r = rnd(80.0, 500.0);
            let (l1, l2) = (rnd(20.0, 120.0), rnd(20.0, 120.0));
            if let Ok(s) = free_scs(&e1, &e2, r, l1, l2, turn) {
                check_scs(&e1, &e2, &s, 1e-6);
                ok[kind] += 1;
            }
        }
        // Every combination (line/line, arc/line, line/arc, arc/arc) solved
        // some of the time.
        for (k, n) in ok.iter().enumerate() {
            assert!(*n > 20, "kind {k}: only {n} solved {ok:?}");
        }
    }

    #[test]
    fn scs_growing_ls_beside_arc_never_comes_back() {
        let l = Entity::Line { p1: p(0.0, 0.0), p2: p(300.0, 0.0) };
        let a = arc_entity(p(600.0, 250.0), 250.0, Rotation::Ccw, p(600.0, 0.0), p(850.0, 250.0)).unwrap();
        for r in [300.0, 100.0] {
            let mut refused = false;
            let mut ls = 50.0;
            while ls <= 1500.0 {
                match free_scs(&l, &a, r, ls, ls, Rotation::Cw) {
                    Ok(s) => {
                        assert!(!refused, "R{r} Ls{ls} accepted after a refusal");
                        assert!(s.arc.sweep < TAU);
                    }
                    Err(_) => refused = true,
                }
                ls += 25.0;
            }
        }
    }

    #[test]
    fn scs_refuses_overlap_and_bad_values() {
        let e1 = fixed_line(p(0.0, 0.0), p(300.0, 0.0)).unwrap();
        // 5 degrees of deflection cannot hold two 100 m spirals at R=250.
        let e2 = fixed_line(p(300.0, 0.0), p(500.0, 17.4977)).unwrap();
        let r = free_scs(&e1, &e2, 250.0, 100.0, 100.0, Rotation::Ccw);
        assert!(r.unwrap_err().0.contains("overlap"));
        let e2 = fixed_line(p(300.0, 0.0), p(500.0, 200.0)).unwrap();
        assert!(free_scs(&e1, &e2, 250.0, 0.0, 50.0, Rotation::Ccw).is_err());
        assert!(free_scs(&e1, &e2, 250.0, 50.0, -5.0, Rotation::Ccw).is_err());
        assert!(free_scs(&e1, &e2, 250.0, f64::NAN, 50.0, Rotation::Ccw).is_err());
        assert!(free_scs(&e1, &e2, 250.0, 50.0, f64::INFINITY, Rotation::Ccw).is_err());
        assert!(free_scs(&e1, &e2, 0.0, 50.0, 50.0, Rotation::Ccw).is_err());
        assert!(free_scs(&e1, &e2, f64::NAN, 50.0, 50.0, Rotation::Ccw).is_err());
        // Parallel lines: no curve is tangent to both.
        let par = fixed_line(p(0.0, 100.0), p(300.0, 100.0)).unwrap();
        assert!(free_scs(&e1, &par, 250.0, 50.0, 50.0, Rotation::Ccw).is_err());
        // Hand-built bad entities.
        let bad_line = Entity::Line { p1: p(1.0, 1.0), p2: p(1.0, 1.0) };
        let bad_nan = Entity::Line { p1: p(f64::NAN, 0.0), p2: p(1.0, 0.0) };
        let bad_arc = Entity::Arc {
            center: p(0.0, 0.0),
            radius: -5.0,
            turn: Rotation::Ccw,
            start: p(5.0, 0.0),
            end: p(0.0, 5.0),
        };
        for bad in [bad_line, bad_nan, bad_arc] {
            assert!(free_scs(&bad, &e2, 250.0, 50.0, 50.0, Rotation::Ccw).is_err());
            assert!(free_scs(&e1, &bad, 250.0, 50.0, 50.0, Rotation::Ccw).is_err());
        }
    }

    #[test]
    fn scs_refuses_arc_with_the_curves_own_curvature() {
        let e1 = fixed_line(p(0.0, 0.0), p(300.0, 0.0)).unwrap();
        let arc = arc_entity(p(600.0, 250.0), 250.0, Rotation::Ccw, p(600.0, 0.0), p(850.0, 250.0)).unwrap();
        let r = free_scs(&e1, &arc, 250.0, 50.0, 50.0, Rotation::Ccw);
        assert!(r.is_err());
    }

    // ---- best fit (W5 part 3) ----

    const LINE_PTS: &[(f64, f64)] = &[(500000.003500, 8999999.993938), (500008.599754, 9000005.104789), (500017.236508, 9000010.145492), (500025.913762, 9000015.116047), (500034.631516, 9000020.016454), (500043.389770, 9000024.846714), (500051.938524, 9000030.039837), (500060.527778, 9000035.162813), (500069.157532, 9000040.215640)];
    const ARC_PTS: &[(f64, f64)] = &[(500212.655990, 9000091.003427), (500204.944219, 9000108.171531), (500194.581779, 9000123.895384), (500181.838985, 9000137.761567), (500167.051032, 9000149.407242), (500150.777584, 9000158.892881), (500133.056747, 9000165.282577), (500114.629440, 9000169.147225), (500095.808892, 9000170.017644), (500077.088648, 9000167.868688), (500058.959635, 9000162.757476)];

    fn pts(l: &[(f64, f64)]) -> Vec<Point> {
        l.iter().map(|&(x, y)| p(x, y)).collect()
    }
    fn near(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() < tol, "{a} vs {b}");
    }

    #[test]
    fn best_fit_line_exact_points() {
        for (ox, oy) in [(0.0, 0.0), (500000.0, 9000000.0)] {
            let l: Vec<(f64, f64)> = (0..7).map(|i| (ox + 3.0 * i as f64, oy + 4.0 * i as f64)).collect();
            let f = best_fit_line(&pts(&l)).unwrap();
            let Entity::Line { p1, p2 } = f.entity else { panic!() };
            at_tol(p1, ox, oy);
            at_tol(p2, ox + 18.0, oy + 24.0);
            assert!(f.rms < 1e-6 && f.max_residual < 1e-6);
            // Reversed list runs the other way.
            let mut r = pts(&l);
            r.reverse();
            let Entity::Line { p1, p2 } = best_fit_line(&r).unwrap().entity else { panic!() };
            at_tol(p1, ox + 18.0, oy + 24.0);
            at_tol(p2, ox, oy);
        }
    }
    fn at_tol(q: Point, x: f64, y: f64) {
        near(q.e, x, 1e-6);
        near(q.n, y, 1e-6);
    }

    #[test]
    fn best_fit_line_matches_numpy() {
        // tools/best_fit_ref.py (SVD)
        let f = best_fit_line(&pts(LINE_PTS)).unwrap();
        let Entity::Line { p1, p2 } = f.entity else { panic!() };
        let d = unit(sub(v(p2), v(p1)));
        near(d.0, 0.8654665184165896, 1e-9);
        near(d.1, 0.5009667708539828, 1e-9);
        near(f.rms, 0.11715604945589637, 1e-9);
        near(f.max_residual, 0.27049955290482686, 1e-9);
        // The mean lies on the line, and the ends are the projected first and last points.
        let m = (500034.59984933335, 9000020.071302667);
        near(cross(d, sub(m, v(p1))), 0.0, 1e-9);
        let first = LINE_PTS[0];
        near(dot(d, sub(first, v(p1))), 0.0, 1e-9);
        near(cross(d, sub(first, v(p1))).abs(), cross(d, sub(first, m)).abs(), 1e-9);
    }

    #[test]
    fn best_fit_line_refuses() {
        assert!(best_fit_line(&[p(0.0, 0.0)]).is_err());
        assert!(best_fit_line(&[]).is_err());
        assert!(best_fit_line(&[p(0.0, 0.0), p(0.0, 0.0)]).is_err());
        assert!(best_fit_line(&[p(0.0, 0.0), p(1.0, 1.0), p(0.0, 0.0)]).is_err());
        assert!(best_fit_line(&[p(0.0, 0.0), p(f64::NAN, 1.0)]).is_err());
        assert!(best_fit_line(&[p(0.0, 0.0), p(f64::INFINITY, 1.0)]).is_err());
        // Square corners: no preferred direction.
        assert!(best_fit_line(&[p(0.0, 0.0), p(1.0, 0.0), p(1.0, 1.0), p(0.0, 1.0)]).is_err());
        assert!(best_fit_line(&[p(0.0, 0.0), p(5.0, 0.0)]).is_ok());
    }

    #[test]
    fn best_fit_arc_exact_points() {
        for (ox, oy) in [(0.0, 0.0), (500000.0, 9000000.0)] {
            for turn in [Rotation::Ccw, Rotation::Cw] {
                let (c, r) = ((ox + 30.0, oy - 20.0), 75.0);
                let a: Vec<(f64, f64)> = (0..9)
                    .map(|i| {
                        let t = (-20.0 + 15.0 * i as f64).to_radians();
                        // Mirrored in y for Cw, so the points run in `turn` direction.
                        let sg = if turn == Rotation::Ccw { 1.0 } else { -1.0 };
                        (c.0 + r * t.cos(), c.1 + sg * r * t.sin())
                    })
                    .collect();
                let f = best_fit_arc(&pts(&a), turn).unwrap();
                let Entity::Arc { center, radius, turn: tn, start, end } = f.entity else { panic!() };
                at_tol(center, c.0, c.1);
                near(radius, r, 1e-6);
                assert_eq!(tn, turn);
                at_tol(start, a[0].0, a[0].1);
                at_tol(end, a[8].0, a[8].1);
                assert!(f.rms < 1e-6 && f.max_residual < 1e-6);
            }
        }
    }

    #[test]
    fn best_fit_arc_checks_direction() {
        // Quarter circle running counter-clockwise.
        let q: Vec<Point> = (0..=6).map(|i| { let a = FRAC_PI_2 * i as f64 / 6.0; p(10.0 * a.cos(), 10.0 * a.sin()) }).collect();
        assert!(best_fit_arc(&q, Rotation::Ccw).is_ok());
        let e = best_fit_arc(&q, Rotation::Cw).unwrap_err().0;
        assert!(e.contains("counter-clockwise"), "{e}");
        let rev: Vec<Point> = q.iter().rev().copied().collect();
        assert!(best_fit_arc(&rev, Rotation::Cw).is_ok());
        let e = best_fit_arc(&rev, Rotation::Ccw).unwrap_err().0;
        assert!(e.contains("clockwise") && !e.contains("counter"), "{e}");
        // Noisy points with small back-steps are still accepted.
        let mut n = q.clone();
        n.swap(2, 3);
        assert!(best_fit_arc(&n, Rotation::Ccw).is_ok());
        // A full circle or more is refused.
        let full: Vec<Point> = (0..=12).map(|i| { let a = std::f64::consts::TAU * i as f64 / 11.0; p(10.0 * a.cos(), 10.0 * a.sin()) }).collect();
        assert!(best_fit_arc(&full, Rotation::Ccw).is_err());
    }

    #[test]
    fn best_fit_refuses_overflow() {
        let big = [p(1e308, 0.0), p(1e308, 1.0), p(1e308, 2.0)];
        let e = best_fit_arc(&big, Rotation::Ccw).unwrap_err().0;
        assert!(e.contains("overflow"), "{e}");
        let e = best_fit_line(&big).unwrap_err().0;
        assert!(e.contains("overflow"), "{e}");
        let wide = [p(0.0, 0.0), p(1e200, 1e200), p(2e200, 0.0)];
        assert!(best_fit_line(&wide).is_err());
        let _ = best_fit_arc(&wide, Rotation::Ccw); // must not panic
    }

    #[test]
    fn best_fit_arc_matches_numpy() {
        // tools/best_fit_ref.py (Levenberg-Marquardt, numerical Jacobian)
        let f = best_fit_arc(&pts(ARC_PTS), Rotation::Ccw).unwrap();
        let Entity::Arc { center, radius, start, end, .. } = f.entity else { panic!() };
        near(center.e, 500100.00689574756, 1e-6);
        near(center.n, 9000050.189591985, 1e-6);
        near(radius, 119.85390283756577, 1e-6);
        near(f.rms, 0.06651470122766544, 1e-8);
        near(f.max_residual, 0.1213772345788442, 1e-8);
        // Ends are the first and last point moved radially onto the circle.
        let (a, b) = (ARC_PTS[0], ARC_PTS[ARC_PTS.len() - 1]);
        let c = v(center);
        let da = unit(sub(a, c));
        let db = unit(sub(b, c));
        at_tol(start, c.0 + radius * da.0, c.1 + radius * da.1);
        at_tol(end, c.0 + radius * db.0, c.1 + radius * db.1);
    }

    #[test]
    fn best_fit_arc_refuses() {
        let ccw = Rotation::Ccw;
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, 1.0)], ccw).is_err());
        assert!(best_fit_arc(&[], ccw).is_err());
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, 1.0), p(0.0, 0.0)], ccw).is_err());
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, f64::NAN), p(2.0, 0.0)], ccw).is_err());
        // Straight line, also far from the origin.
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, 1.0), p(2.0, 2.0), p(5.0, 5.0)], ccw).is_err());
        assert!(best_fit_arc(&[p(500000.0, 9000000.0), p(500010.0, 9000000.0), p(500030.0, 9000000.0)], ccw).is_err());
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, 0.0), p(2.0, 0.0)], ccw).is_err());
        // Three points off a line are enough.
        assert!(best_fit_arc(&[p(0.0, 0.0), p(1.0, 1.0), p(2.0, 0.0)], Rotation::Cw).is_ok());
    }
}
