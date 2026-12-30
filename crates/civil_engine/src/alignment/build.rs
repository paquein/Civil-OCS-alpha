// SPDX-License-Identifier: LGPL-2.1-or-later
//! Build alignment geometry from PIs or from a polyline.
//! `from_pis` is ported from Road `Alignment.from_pis` in
//! `freecad/road/geometry/alignment/alignment.py` (© Hakan Seven).
//!
//! Differences from Road, on purpose:
//! - Road's simple-curve tangent length is `R / tan(Δ/2)`; the correct value
//!   is `R · tan(Δ/2)`. They agree only at Δ = 90°. At other deflections
//!   Road's curve starts in the wrong place and misses the outgoing tangent.
//! - Road tests for a straight-through PI with a reversed outgoing direction,
//!   so a collinear PI with a radius divides by zero. We treat it as straight.
//! - A radius whose tangents don't fit between the PIs is refused, unless
//!   it is a curve meeting the curve before it within 1 mm (see `JOIN_TOL`).
//! - Spirals that turn the deflection to within 1e-9 rad are built as a
//!   spiral-only curve, with no circular arc (see `SPIRAL_FIT`); Road refuses
//!   any arc angle below zero, so it would refuse some of these.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use super::data::{AlignmentData, CurveData, ElementData, LineData, Rotation};
use crate::{err, Point, Result};

/// Gaps shorter than this are not filled with a line (Road's 1e-6).
const GAP: f64 = 1e-6;

/// Two neighbouring curves whose tangent lengths (spirals included) add up
/// to the PI spacing within this meet with no line between them: compound
/// when they turn the same way, reverse when opposite. PI coordinates are
/// often given to the millimetre, so the leftover (at most 1 mm) is left
/// between the elements rather than filled with a sliver line. Over by more
/// than this is refused, as before.
const JOIN_TOL: f64 = 1e-3;

/// A point of intersection, with an optional curve radius and spiral
/// lengths before and after the curve (0 for none).
///
/// A PI may carry a second curve that meets the first with no tangent
/// between them: compound when it turns the same way, reverse when the other
/// way. `turn1` then says how far the first curve turns and the second turns
/// the rest, so the two arcs share a tangent at their joint.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Pi {
    pub point: Point,
    pub radius: Option<f64>,
    pub spiral_in: f64,
    pub spiral_out: f64,
    /// Radius of a second curve at the same PI, when two curves meet there
    /// with no tangent between them. Its spirals are `spiral_in2` and
    /// `spiral_out2`; the first curve's are `spiral_in` and `spiral_out`.
    pub radius2: Option<f64>,
    pub spiral_in2: f64,
    pub spiral_out2: f64,
    /// The first curve's signed deflection, in radians, when `radius2` is
    /// set: positive turns clockwise like the PI's own turn. The second
    /// curve turns the rest (the PI's deflection less this). Over the PI's
    /// deflection makes a reverse curve.
    pub turn1: f64,
}

impl Pi {
    pub fn new(point: Point, radius: Option<f64>) -> Self {
        Self { point, radius, ..Self::default() }
    }
}

fn line(start: Point, end: Point) -> ElementData {
    ElementData::Line(LineData { name: None, desc: None, sta_start: None, start, end, length: None, dir: None })
}

fn spiral(start: Point, pi: Point, end: Point, length: f64, r1: f64, r2: f64, rot: Rotation) -> ElementData {
    ElementData::Spiral(super::data::SpiralData {
        name: None,
        desc: None,
        sta_start: None,
        spi_type: None,
        rot,
        start,
        pi,
        end,
        length,
        radius_start: r1,
        radius_end: r2,
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    })
}

/// A clothoid from the straight end, as used beside a curve of radius `r`.
struct SpiralEnd {
    /// End point in the tangent frame: x along it, y towards the curve.
    x: f64,
    y: f64,
    theta: f64,
    /// Shifted centre abscissa (k) and shift of the curve (p).
    k: f64,
    p: f64,
    tan_long: f64,
}

impl SpiralEnd {
    fn new(length: f64, r: f64) -> Self {
        if length <= 0.0 {
            return Self { x: 0.0, y: 0.0, theta: 0.0, k: 0.0, p: 0.0, tan_long: 0.0 };
        }
        let theta = length / (2.0 * r);
        let a = (length * r * PI).sqrt();
        let (fs, fc) = super::fresnel::fresnel(length / a);
        let (x, y) = (a * fc, a * fs);
        Self { x, y, theta, k: x - r * theta.sin(), p: y - r * (1.0 - theta.cos()), tan_long: x - y / theta.tan() }
    }
}

/// How far past the deflection the spirals may turn and still build: a
/// spiral-only curve (the spirals turn the whole deflection) has no circular
/// arc, and the round trip can recover its radius a rounding step too small,
/// putting the two turns over the deflection by ~1e-16 rad. Up to this angle
/// the arc is treated as zero (`from_pis` puts both of its ends on one
/// point); a real overrun is refused.
const SPIRAL_FIT: f64 = 1e-9;

/// Tangent lengths in and out of a curve of `radius` with the spirals `s1`
/// (before it) and `s2` (after it), at the absolute deflection `d`: T1 =
/// k1 + (R + p2)/sin Δ − (R + p1)/tan Δ and T2 the same with 1 and 2
/// swapped, from the curve centre being R + p2 off the outgoing tangent.
/// `None` when the spirals alone turn more than the PI deflects.
fn curve_tangents(d: f64, radius: f64, s1: &SpiralEnd, s2: &SpiralEnd) -> Option<(f64, f64)> {
    if s1.theta + s2.theta > d + SPIRAL_FIT {
        return None;
    }
    let t1 = s1.k + (radius + s2.p) / d.sin() - (radius + s1.p) / d.tan();
    let t2 = s2.k + (radius + s1.p) / d.sin() - (radius + s2.p) / d.tan();
    Some((t1, t2))
}

pub(crate) fn curve(start: Point, center: Point, end: Point, rot: Rotation, pi: Option<Point>) -> ElementData {
    ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot,
        start,
        center,
        end,
        pi,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    })
}

/// Normalise an angle to [-π, π].
pub(crate) fn wrap(mut a: f64) -> f64 {
    while a > PI {
        a -= TAU;
    }
    while a < -PI {
        a += TAU;
    }
    a
}

/// Tangents, curves and spirals through `pis`. The first and last radii are
/// ignored.
///
/// With spirals, the tangent lengths are those of unequal spirals:
/// T1 = k1 + (R + p2) / sin Δ − (R + p1) / tan Δ, and T2 the same with 1 and
/// 2 swapped, from the curve centre being R + p2 off the outgoing tangent.
/// Equal spirals give Road's (R + p)·tan(Δ/2) + k, and no spirals R·tan(Δ/2).
///
/// A PI with [`Pi::radius2`] builds two curves that meet at their joint with
/// no tangent between them: the first turns [`Pi::turn1`], the second the rest
/// of the PI's deflection. The two arcs are laid out tangent to the PI's legs
/// and to each other, which puts the first curve's PI and the second's at
/// their intersections with the joint tangent, not at this PI.
pub fn from_pis(pis: &[Pi]) -> Result<Vec<ElementData>> {
    if pis.len() < 2 {
        return err("At least 2 PI points required");
    }
    // A non-finite PI or parameter would be built into NaN coordinates
    // (a bad script, or a hand-edited file). 0 is the documented "no
    // curve"; a negative or non-finite radius is a slip.
    for (i, pi) in pis.iter().enumerate() {
        if !(pi.point.n.is_finite() && pi.point.e.is_finite()) {
            return err(format!("PI {} coordinates must be finite numbers", i + 1));
        }
        if let Some(r) = pi.radius {
            if !r.is_finite() || r < 0.0 {
                return err(format!("PI {}: the radius {r} must be a finite number of 0 or more", i + 1));
            }
        }
        if let Some(r) = pi.radius2 {
            if !(r.is_finite() && r > 0.0) {
                return err(format!("PI {}: the second curve's radius {r} must be a finite number above 0", i + 1));
            }
        }
        for (what, v) in [("in spiral", pi.spiral_in), ("out spiral", pi.spiral_out), ("second in spiral", pi.spiral_in2), ("second out spiral", pi.spiral_out2)] {
            if !(v.is_finite() && v >= 0.0) {
                return err(format!("PI {}: the {what} length {v} must be a finite number of 0 or more", i + 1));
            }
        }
        if !pi.turn1.is_finite() {
            return err(format!("PI {}: Turn1 {} is not a finite number", i + 1, pi.turn1));
        }
    }
    let mut out = Vec::new();
    let mut prev_end = pis[0].point;
    // Whether the previous PI built a curve: only then can its end meet the
    // next curve directly (a curve, not a line, is what is being joined).
    let mut prev_curved = false;
    for i in 1..pis.len() - 1 {
        let (pp, pc, pn) = (pis[i - 1].point, pis[i].point, pis[i + 1].point);
        let dir_in = pp.angle_to(pc);
        let dir_out = pc.angle_to(pn);
        let delta = wrap(dir_out - dir_in);
        let radius = match pis[i].radius {
            Some(r) if r > 0.0 && delta.abs() >= 1e-6 => r,
            _ => {
                if pis[i].radius2.is_some() {
                    return err(format!("PI {}: a second curve needs the first curve's radius and a PI that deflects", i + 1));
                }
                if prev_end.distance(pc) > GAP {
                    out.push(line(prev_end, pc));
                }
                prev_end = pc;
                prev_curved = false;
                continue;
            }
        };
        let tol = if prev_curved { JOIN_TOL } else { GAP };
        let (ls1, ls2) = (pis[i].spiral_in.max(0.0), pis[i].spiral_out.max(0.0));
        if let Some(radius2) = pis[i].radius2 {
            // Two curves at one PI: the first turns turn1, the second the
            // rest. Their joint tangent lies `turn1` from the incoming leg.
            if !(radius2 > 0.0 && radius2.is_finite()) {
                return err(format!("PI {}: the second curve's radius must be above 0", i + 1));
            }
            let turn1 = pis[i].turn1;
            let turn2 = delta - turn1;
            if turn1.abs() < 1e-9 || turn2.abs() < 1e-9 {
                return err(format!("PI {}: both curves need a turn (Turn1 is {:.4}°, the PI deflects {:.4}°)", i + 1, turn1.to_degrees(), delta.to_degrees()));
            }
            if turn1.abs() >= PI || turn2.abs() >= PI {
                return err(format!("PI {}: each of the two curves must turn less than 180° (Turn1 is {:.4}°)", i + 1, turn1.to_degrees()));
            }
            let (ls3, ls4) = (pis[i].spiral_in2.max(0.0), pis[i].spiral_out2.max(0.0));
            let (e1, e2) = (SpiralEnd::new(ls1, radius), SpiralEnd::new(ls2, radius));
            let (e3, e4) = (SpiralEnd::new(ls3, radius2), SpiralEnd::new(ls4, radius2));
            let Some((_t1a, t2a)) = curve_tangents(turn1.abs(), radius, &e1, &e2) else {
                return err(format!(
                    "Spirals at PI {} are too long: the first curve's turn {:.4}° but its spirals turn {:.4}°",
                    i + 1,
                    turn1.abs().to_degrees(),
                    (e1.theta + e2.theta).to_degrees()
                ));
            };
            let Some((t1b, _t2b)) = curve_tangents(turn2.abs(), radius2, &e3, &e4) else {
                return err(format!(
                    "Spirals at PI {} are too long: the second curve turns {:.4}° but its spirals turn {:.4}°",
                    i + 1,
                    turn2.abs().to_degrees(),
                    (e3.theta + e4.theta).to_degrees()
                ));
            };
            // Put the two PIs on the legs so their joint tangent points meet:
            // V1 = V − u·in, V2 = V + v·out, and V2 − V1 = MN·joint.
            let dir_joint = dir_in + turn1;
            let cross = |a: f64, b: f64| a.sin() * b.cos() - a.cos() * b.sin();
            let denom = cross(dir_in, dir_out);
            if denom.abs() < 1e-12 {
                return err(format!("PI {}: the legs are parallel, so two curves have no PI to turn at", i + 1));
            }
            let mn = t2a + t1b;
            let u = mn * cross(dir_joint, dir_out) / denom;
            let v = mn * cross(dir_joint, dir_in) / -denom;
            let v1 = pc.polar(dir_in + PI, u);
            let v2 = pc.polar(dir_out, v);
            let (first, entry, joint_first) = curve_group_at(v1, dir_in, dir_joint, radius, ls1, ls2, &format!("PI {}", i + 1))?;
            let (second, joint_second, exit) = curve_group_at(v2, dir_joint, dir_out, radius2, ls3, ls4, &format!("PI {} (second curve)", i + 1))?;
            if joint_first.distance(joint_second) > 1e-6 {
                return err(format!("PI {}: the two curves don't meet at their joint ({:.3} m apart)", i + 1, joint_first.distance(joint_second)));
            }
            // The entry must not lie behind the previous PI and the exit not
            // past the next one. A reverse pair can put both on either side
            // of this PI, so compare along the legs, not with PI distances.
            let along = |from: Point, to: Point, dir: f64| (to.n - from.n) * dir.cos() + (to.e - from.e) * dir.sin();
            let entry_at = along(prev_end, entry, dir_in);
            let exit_at = along(pc, exit, dir_out);
            if entry_at < -tol {
                return err(format!("Two curves at PI {} would start {:.3} m before the previous PI", i + 1, -entry_at));
            }
            if exit_at > pc.distance(pn) + GAP {
                return err(format!("Two curves at PI {} would end {:.3} m past the next PI", i + 1, exit_at - pc.distance(pn)));
            }
            if prev_end.distance(entry) > tol {
                out.push(line(prev_end, entry));
            }
            out.extend(first);
            out.extend(second);
            prev_end = exit;
            prev_curved = true;
            continue;
        }
        let (elements, entry, exit) = curve_group_at(pc, dir_in, dir_out, radius, ls1, ls2, &format!("PI {}", i + 1))?;
        // A curve following another may meet it directly, when its in
        // tangent is within JOIN_TOL of the leg left by the previous curve.
        // A shorter tangent gets a line; a longer one is refused below.
        let t1 = pc.distance(entry);
        let t2 = pc.distance(exit);
        if t1 > prev_end.distance(pc) + tol || t2 > pc.distance(pn) + GAP {
            return err(format!(
                "Radius {radius} at PI {} is too large: its tangents ({t1:.3} m, {t2:.3} m) do not fit between the PIs",
                i + 1
            ));
        }
        if prev_end.distance(entry) > tol {
            out.push(line(prev_end, entry));
        }
        out.extend(elements);
        prev_end = exit;
        prev_curved = true;
    }
    let last = pis[pis.len() - 1].point;
    if prev_end.distance(last) > GAP {
        out.push(line(prev_end, last));
    }
    Ok(out)
}

/// One curve group — entry spiral, circular curve and exit spiral — with its
/// PI at `pi`, turning from `dir_in` to `dir_out`. Returns the elements, the
/// entry and exit tangent points. `at` names the PI in errors.
fn curve_group_at(pi: Point, dir_in: f64, dir_out: f64, radius: f64, ls1: f64, ls2: f64, at: &str) -> Result<(Vec<ElementData>, Point, Point)> {
    let delta = wrap(dir_out - dir_in);
    let d = delta.abs();
    // In the (N, E) frame a positive deflection is a clockwise turn.
    let (rot, sign) = if delta > 0.0 { (Rotation::Cw, 1.0) } else { (Rotation::Ccw, -1.0) };
    let (s1, s2) = (SpiralEnd::new(ls1, radius), SpiralEnd::new(ls2, radius));
    let Some((t1, t2)) = curve_tangents(d, radius, &s1, &s2) else {
        return err(format!(
            "Spirals at {at} are too long: they turn {:.4}° but the PI deflects {:.4}°",
            (s1.theta + s2.theta).to_degrees(),
            d.to_degrees()
        ));
    };
    let ts = pi.polar(dir_in + PI, t1);
    let st = pi.polar(dir_out, t2);
    let sc = ts.polar(dir_in, s1.x).polar(dir_in + sign * FRAC_PI_2, s1.y);
    let mut cs = st.polar(dir_out + PI, s2.x).polar(dir_out + sign * FRAC_PI_2, s2.y);
    // A spiral-only curve has no circular arc; rounding can put its two
    // ends a few picometres on either side of each other. Use one point
    // so the curve is exactly zero length (two points could instead read
    // as a full circle in `Curve::new`).
    if (d - s1.theta - s2.theta).abs() <= SPIRAL_FIT {
        cs = sc;
    }
    let center = sc.polar(dir_in + sign * s1.theta + sign * FRAC_PI_2, radius);
    let mut out = Vec::new();
    if ls1 > 0.0 {
        out.push(spiral(ts, ts.polar(dir_in, s1.tan_long), sc, ls1, f64::INFINITY, radius, rot));
    }
    let curve_pi = (ls1 == 0.0 && ls2 == 0.0).then_some(pi);
    out.push(curve(sc, center, cs, rot, curve_pi));
    if ls2 > 0.0 {
        out.push(spiral(cs, st.polar(dir_out + PI, s2.tan_long), st, ls2, radius, f64::INFINITY, rot));
    }
    Ok((out, ts, st))
}

/// One polyline segment from `start` to `end`. `bulge` is the CAD bulge in the
/// real world: tan(¼ of the arc angle), positive counter-clockwise, 0 straight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub start: Point,
    pub end: Point,
    pub bulge: f64,
}

impl Segment {
    /// The same segment travelled the other way.
    pub fn reversed(self) -> Self {
        Self { start: self.end, end: self.start, bulge: -self.bulge }
    }
}

/// Lines and curves that follow polyline segments exactly.
pub fn from_segments(segments: &[Segment]) -> Result<Vec<ElementData>> {
    for (i, s) in segments.iter().enumerate() {
        if !(s.start.n.is_finite() && s.start.e.is_finite() && s.end.n.is_finite() && s.end.e.is_finite()) {
            return err(format!("Segment {} coordinates must be finite numbers", i + 1));
        }
        if !s.bulge.is_finite() {
            return err(format!("Segment {} bulge {} is not a finite number", i + 1, s.bulge));
        }
    }
    let mut out = Vec::new();
    for s in segments {
        let chord = s.start.distance(s.end);
        if chord <= GAP {
            continue;
        }
        if s.bulge.abs() < 1e-12 {
            out.push(line(s.start, s.end));
            continue;
        }
        // Centre sits off the chord midpoint by c(1 - b²)/(4b), to the
        // real-world left for a positive bulge. Real-world left of a frame
        // direction `a` is `a - 90°` in the mirrored (N, E) frame.
        let mid = Point::new((s.start.n + s.end.n) / 2.0, (s.start.e + s.end.e) / 2.0);
        let d = chord * (1.0 - s.bulge * s.bulge) / (4.0 * s.bulge);
        let center = mid.polar(s.start.angle_to(s.end) - FRAC_PI_2, d);
        let rot = if s.bulge > 0.0 { Rotation::Ccw } else { Rotation::Cw };
        out.push(curve(s.start, center, s.end, rot, None));
    }
    if out.is_empty() {
        return err("The polyline has no length");
    }
    Ok(out)
}

/// The PIs of a tangent/curve chain (the inverse of `from_pis`): the start,
/// each curve's PI with its radius, each line-to-line corner, and the end.
/// Fails on a curve of 180° or more, which has no single PI.
///
/// An alignment whose curves aren't tangent to their neighbours comes back
/// as something `from_pis` would rebuild differently; check with
/// [`same_geometry`] before relying on the round trip.
pub fn to_pis(a: &super::Alignment) -> Result<Vec<Pi>> {
    Ok(to_pis_with_stations(a)?.into_iter().map(|(p, _)| p).collect())
}

/// [`to_pis`] with each PI's displayed station: a curve's PI is at its TC
/// station plus the tangent length, an angle point where the lines meet.
pub fn to_pis_with_stations(a: &super::Alignment) -> Result<Vec<(Pi, f64)>> {
    Ok(walk_pis(a)?.0)
}

/// The elements each PI is built from, in PI order: an interior PI with a
/// curve covers its whole group (spirals included), an angle point covers
/// the two lines that meet there, and the alignment's first and last PIs
/// cover `None`.
pub fn pi_spans(a: &super::Alignment) -> Result<Vec<Option<(usize, usize)>>> {
    Ok(walk_pis(a)?.1)
}

/// The PI table with stations, as [`to_pis_with_stations`] gives it, except
/// that two curves meeting directly with no tangent between them become one
/// PI with [`Pi::radius2`] set: compound when they turn the same way, reverse
/// when opposite. A pair that isn't exactly tangent stays two PIs, so the
/// table round trip never straightens a kinked join. A run of three or more
/// curves merges its first pair and leaves the rest as single PIs.
pub fn to_pi_table_with_stations(a: &super::Alignment) -> Result<Vec<(Pi, f64)>> {
    Ok(curve_pairs(a)?.table)
}

/// Which of [`to_pis`]'s PIs [`to_pi_table_with_stations`] merges into one
/// two-curve PI, by the same index (both walk the alignment the same way).
/// Used to leave a two-curve PI out of single-curve tools: each half is a
/// simple curve in the split table, but the pair is one PI with two curves.
pub fn two_curve_pis(a: &super::Alignment) -> Result<Vec<bool>> {
    Ok(curve_pairs(a)?.merged)
}

/// The merged PI table and a mask of the PIs it merged, in walk order.
struct CurvePairs {
    table: Vec<(Pi, f64)>,
    merged: Vec<bool>,
}

fn curve_pairs(a: &super::Alignment) -> Result<CurvePairs> {
    let (pis, spans) = walk_pis(a)?;
    let mut table = Vec::with_capacity(pis.len());
    let mut merged = vec![false; pis.len()];
    let mut i = 0;
    while i < pis.len() {
        match (i + 1 < pis.len()).then(|| merge_curve_pair(a, &pis, &spans, i)).flatten() {
            Some(one) => {
                table.push(one);
                merged[i] = true;
                merged[i + 1] = true;
                i += 2;
            }
            None => {
                table.push(pis[i]);
                i += 1;
            }
        }
    }
    Ok(CurvePairs { table, merged })
}

/// [`to_pi_table_with_stations`] without the stations.
pub fn to_pi_table(a: &super::Alignment) -> Result<Vec<Pi>> {
    Ok(to_pi_table_with_stations(a)?.into_iter().map(|(p, _)| p).collect())
}

/// PIs `i` and `i + 1` as one PI with two curves, when their groups meet
/// directly and exactly tangent. `None` keeps them apart.
fn merge_curve_pair(a: &super::Alignment, pis: &[(Pi, f64)], spans: &[Option<(usize, usize)>], i: usize) -> Option<(Pi, f64)> {
    if i == 0 || i + 2 >= pis.len() {
        return None; // the merged PI needs a PI on each side to give its directions
    }
    let (start1, end1) = spans[i]?;
    let (start2, end2) = spans[i + 1]?;
    if end1 + 1 != start2 {
        return None; // a line between the curves
    }
    let (radius, radius2) = (pis[i].0.radius?, pis[i + 1].0.radius?);
    let els = &a.elements;
    let dir_joint = direction(&els[end1], els[end1].length());
    if wrap(direction(&els[start2], 0.0) - dir_joint).abs() > 1e-6 {
        return None; // a kink at the joint, not a compound or reverse pair
    }
    let joint = els[end1].point_at(els[end1].length()).ok()?;
    if joint.distance(els[start2].start()) > JOIN_TOL + 1e-9 {
        return None; // more than the join tolerance apart
    }
    let dir_in = direction(&els[start1], 0.0);
    let dir_out = direction(&els[end2], els[end2].length());
    let entry = els[start1].start();
    let exit = els[end2].point_at(els[end2].length()).ok()?;
    let point = intersect(entry, dir_in, exit, dir_out)?; // parallel legs have no PI
    // The rows before and after must lie along the pair's legs from this PI,
    // or the table would read their directions wrong (a reverse pair's outer
    // tangents can meet behind the alignment's start).
    if wrap(pis[i - 1].0.point.angle_to(point) - dir_in).abs() > 1e-6 || wrap(point.angle_to(pis[i + 2].0.point) - dir_out).abs() > 1e-6 {
        return None;
    }
    let turn1 = wrap(dir_joint - dir_in);
    let turn2 = wrap(dir_out - dir_joint);
    if turn1.abs() < 1e-9 || turn2.abs() < 1e-9 {
        return None;
    }
    let station = a.internal_to_station(a.station_to_internal(els[start1].sta_start()) + entry.distance(point));
    Some((
        Pi {
            point,
            radius: Some(radius),
            spiral_in: pis[i].0.spiral_in,
            spiral_out: pis[i].0.spiral_out,
            radius2: Some(radius2),
            spiral_in2: pis[i + 1].0.spiral_in,
            spiral_out2: pis[i + 1].0.spiral_out,
            turn1,
        },
        station,
    ))
}

/// The PI table with stations, and each PI's element span (see [`pi_spans`]).
fn walk_pis(a: &super::Alignment) -> Result<(Vec<(Pi, f64)>, Vec<Option<(usize, usize)>>)> {
    use super::Element;
    let Some(first) = a.elements.first() else {
        return err("Alignment has no elements");
    };
    let at = |e: &Element, dist: f64| a.internal_to_station(a.station_to_internal(e.sta_start()) + dist);
    let mut pis = vec![(Pi::new(first.start(), None), a.sta_start)];
    let mut spans: Vec<Option<(usize, usize)>> = vec![None];
    let els = &a.elements;
    let mut i = 0;
    while i < els.len() {
        let e = &els[i];
        if let Element::Line(l) = e {
            if matches!(els.get(i + 1), Some(Element::Line(_))) {
                pis.push((Pi::new(l.end, None), at(e, l.length)));
                spans.push(Some((i, i + 1)));
            }
            i += 1;
            continue;
        }
        // A curve with an optional entry spiral before it and exit spiral after it.
        let mut j = i;
        let mut pi = Pi::default();
        if let Element::Spiral(sp) = &els[j] {
            if sp.radius_start.is_finite() {
                return err(format!("Element {} is a spiral that doesn't start from a tangent", j + 1));
            }
            pi.spiral_in = sp.length;
            j += 1;
        }
        let Some(Element::Curve(c)) = els.get(j) else {
            return err(format!("Element {} is a spiral without a curve after it", i + 1));
        };
        if pi.spiral_in > 0.0 {
            let Element::Spiral(sp) = &els[i] else { unreachable!() };
            if (sp.radius_end - c.radius).abs() > 1e-6 * c.radius {
                return err(format!("The spiral before curve {} ends at another radius", j + 1));
            }
        }
        let last = match els.get(j + 1) {
            Some(Element::Spiral(sp)) if sp.radius_start.is_finite() => {
                if (sp.radius_start - c.radius).abs() > 1e-6 * c.radius || sp.radius_end.is_finite() {
                    return err(format!("The spiral after curve {} doesn't run from its radius to a tangent", j + 1));
                }
                pi.spiral_out = sp.length;
                j + 1
            }
            _ => j,
        };
        let (start, end) = (&els[i], &els[last]);
        let dir_in = direction(start, 0.0);
        let dir_out = direction(end, end.length());
        if wrap(dir_out - dir_in).abs() >= PI - 1e-9 || (c.delta >= PI && pi.spiral_in == 0.0 && pi.spiral_out == 0.0) {
            return err(format!("Curve {} turns 180° or more and has no single PI", j + 1));
        }
        let end_pt = end.point_at(end.length())?;
        let Some(point) = intersect(start.start(), dir_in, end_pt, dir_out) else {
            return err(format!("Curve {} has no PI", j + 1));
        };
        pi.point = point;
        pi.radius = Some(c.radius);
        pis.push((pi, at(start, start.start().distance(point))));
        spans.push(Some((i, last)));
        i = last + 1;
    }
    let end = a.end();
    if pis.last().is_some_and(|(p, _)| p.point.distance(end) > GAP) {
        pis.push((Pi::new(end, None), a.sta_end()));
        spans.push(None);
    }
    Ok((pis, spans))
}

/// Travel direction (frame angle) at `s` along an element.
/// Heading (radians, azimuth) of element `e` at `s` metres along it.
pub(crate) fn direction(e: &super::Element, s: f64) -> f64 {
    use super::Element;
    match e {
        Element::Line(l) => l.direction,
        Element::Curve(c) => c.dir_start + s / c.radius * if c.rotation == Rotation::Cw { 1.0 } else { -1.0 },
        Element::Spiral(sp) => sp.direction_at(s),
    }
}

/// Where the line through `p1` along `a1` meets the line through `p2` along `a2`.
fn intersect(p1: Point, a1: f64, p2: Point, a2: f64) -> Option<Point> {
    let (c1, s1, c2, s2) = (a1.cos(), a1.sin(), a2.cos(), a2.sin());
    let denom = c1 * s2 - s1 * c2;
    if denom.abs() < 1e-10 {
        return None;
    }
    let k = ((p2.n - p1.n) * s2 - (p2.e - p1.e) * c2) / denom;
    Some(Point::new(p1.n + k * c1, p1.e + k * s1))
}

/// How a local rebuild builds a curve group whose PI moved.
///
/// A radius or spiral edit always keeps the imported tangent directions (the
/// curve's tangent points slide along its existing tangents). Only a move has
/// a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoveRule {
    /// The curve translates with its PI and keeps its imported tangent
    /// directions, so the lines beside it pivot to reach its tangent points
    /// (option C's first rule, measured in A5b).
    #[default]
    Translate,
    /// The curve turns so its tangents follow the new legs from the fixed
    /// neighbouring knots to the moved PI; the radius and spirals stay. The
    /// lines beside it follow those legs where their fixed far ends lie on
    /// them. Refused when the curve's tangent lengths do not fit on those
    /// legs (A5c).
    FollowLegs,
}

/// The element chain a local rebuild produces: the imported elements outside
/// the rebuilt windows, with the rebuilt windows in their place.
#[derive(Debug, Clone, PartialEq)]
pub struct AroundEdit {
    /// The whole alignment's element chain after the edit.
    pub geometry: Vec<ElementData>,
    /// The imported element windows that were rebuilt, inclusive, in order.
    /// Indexes refer to the imported chain.
    pub windows: Vec<(usize, usize)>,
}

/// Rebuild only the part of `data` around the PIs that differ from its own
/// PI table, keeping every other imported element exactly where it is.
///
/// Each changed PI brings its window: a curve's group (spirals included) and
/// the runs of curves that meet it directly (compound or reverse), plus the
/// line on each outer side. An angle point brings the two lines that meet
/// there. Windows that overlap or touch are rebuilt together.
///
/// In a window, a changed curve group is rebuilt from its PI point, the
/// group's own tangent directions and the current radius and spirals; a
/// changed angle point moves its vertex. An unchanged group is kept as
/// imported; in a run of directly meeting curves it is only shifted so the
/// joints stay closed. Lines between the knots are drawn straight from one
/// end to the next, so with no change the window rebuilds to the imported
/// geometry exactly, and the elements outside the windows never move.
///
/// Refused when the PI table no longer matches the alignment's (a PI was
/// added or deleted), when an end PI changed (the alignment's ends stay
/// put), when the rebuild would double back on itself at a joint, or when
/// two PIs coincide.
///
/// This is the "keep imported geometry, rebuild only around the edited PI"
/// option for an alignment that does not round-trip (Civil-OCS #1092); the
/// original elements' curves need not be tangent to their neighbours.
///
/// This uses [`MoveRule::Translate`] for moved PIs; see
/// [`rebuild_around_edited_with`].
pub fn rebuild_around_edited(data: &AlignmentData, pis: &[Pi]) -> Result<AroundEdit> {
    rebuild_around_edited_with(data, pis, MoveRule::Translate)
}

/// [`rebuild_around_edited`], with `rule` deciding how a moved PI's curve
/// group is built. The rule applies to a curve group whose PI moved with its
/// radius and spirals kept; radius and spiral edits, angle points and PIs
/// whose radius or spirals changed build as in [`rebuild_around_edited`].
pub fn rebuild_around_edited_with(data: &AlignmentData, pis: &[Pi], rule: MoveRule) -> Result<AroundEdit> {
    let a = super::Alignment::new(data)?;
    let saved = to_pis(&a)?;
    if pis.len() != saved.len() {
        return err(format!(
            "The PI table has {} PIs but the alignment has {}; a local rebuild keeps the PI count",
            pis.len(),
            saved.len()
        ));
    }
    let changed: Vec<usize> = (0..pis.len()).filter(|&k| pi_changed(&saved[k], &pis[k])).collect();
    if changed.is_empty() {
        return Ok(AroundEdit { geometry: data.coord_geom.clone(), windows: Vec::new() });
    }
    let spans = pi_spans(&a)?;
    let mut windows = Vec::with_capacity(changed.len());
    for &k in &changed {
        let Some(span) = spans.get(k).copied().flatten() else {
            return err(format!("PI {} is an alignment end; a local rebuild keeps the ends where they are", k + 1));
        };
        windows.push(window_of(&a, &spans, k, span));
    }
    // Windows that overlap or touch become one rebuild, so no splice runs
    // through a run of elements that belong together.
    windows.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (first, last) in windows {
        match merged.last_mut() {
            Some((_, prev_last)) if first <= prev_last.saturating_add(1) => *prev_last = (*prev_last).max(last),
            _ => merged.push((first, last)),
        }
    }
    let mut geometry = Vec::with_capacity(data.coord_geom.len());
    let mut rebuilt = Vec::with_capacity(merged.len());
    let mut cursor = 0;
    for &(first, last) in &merged {
        geometry.extend_from_slice(&data.coord_geom[cursor..first]);
        let start = geometry.len();
        geometry.extend(window_chain(data, &a, &spans, &saved, pis, first, last, rule)?);
        rebuilt.push((start, geometry.len().saturating_sub(1)));
        cursor = last + 1;
    }
    geometry.extend_from_slice(&data.coord_geom[cursor..]);
    // The window is tangent inside and joins its anchors; a joint that
    // turns all the way back is a fold, not a local edit.
    for &(start, end) in &rebuilt {
        check_doubling(&geometry, start, end)?;
    }
    Ok(AroundEdit { geometry, windows: merged })
}

/// One radius edit kept local: set PI `index`'s radius (`Some(0)` and `None`
/// make it an angle point) and rebuild only its window. See
/// [`rebuild_around_edited`].
pub fn radius_around(data: &AlignmentData, index: usize, radius: Option<f64>) -> Result<AroundEdit> {
    if let Some(r) = radius {
        if !r.is_finite() || r < 0.0 {
            return err(format!("Radius {r} is not a length"));
        }
    }
    let a = super::Alignment::new(data)?;
    let mut pis = to_pis(&a)?;
    let len = pis.len();
    let Some(pi) = pis.get_mut(index) else {
        return err(format!("PI {} is not in the table (it has {len})", index + 1));
    };
    pi.radius = radius.filter(|r| *r > 0.0);
    rebuild_around_edited(data, &pis)
}

/// One PI move kept local: move PI `index` to `to` and rebuild only its
/// window. See [`rebuild_around_edited`]; this uses [`MoveRule::Translate`].
pub fn move_pi_around(data: &AlignmentData, index: usize, to: Point) -> Result<AroundEdit> {
    move_pi_around_with(data, index, to, MoveRule::Translate)
}

/// [`move_pi_around`] with `rule` deciding how the moved curve is built. See
/// [`rebuild_around_edited_with`].
pub fn move_pi_around_with(data: &AlignmentData, index: usize, to: Point, rule: MoveRule) -> Result<AroundEdit> {
    if !to.n.is_finite() || !to.e.is_finite() {
        return err("The point is not a position");
    }
    let a = super::Alignment::new(data)?;
    let mut pis = to_pis(&a)?;
    let len = pis.len();
    let Some(pi) = pis.get_mut(index) else {
        return err(format!("PI {} is not in the table (it has {len})", index + 1));
    };
    pi.point = to;
    rebuild_around_edited_with(data, &pis, rule)
}

/// Whether two PI table entries differ in anything an edit can change.
fn pi_changed(a: &Pi, b: &Pi) -> bool {
    const TOL: f64 = 1e-9;
    a.point.distance(b.point) > TOL
        || match (a.radius, b.radius) {
            (Some(x), Some(y)) => (x - y).abs() > TOL,
            (x, y) => x.is_some() != y.is_some(),
        }
        || (a.spiral_in - b.spiral_in).abs() > TOL
        || (a.spiral_out - b.spiral_out).abs() > TOL
}

/// Whether `b` is `a` with only the PI point moved: the radius and both
/// spiral lengths are unchanged (the move rule applies to these).
fn moved_with_radius_kept(a: &Pi, b: &Pi) -> bool {
    const TOL: f64 = 1e-9;
    a.point.distance(b.point) > TOL
        && match (a.radius, b.radius) {
            (Some(x), Some(y)) => (x - y).abs() <= TOL,
            (x, y) => x.is_none() && y.is_none(),
        }
        && (a.spiral_in - b.spiral_in).abs() <= TOL
        && (a.spiral_out - b.spiral_out).abs() <= TOL
}

/// Whether the element span at `(first, last)` starts with a curve or spiral
/// (a curve group) rather than a line (an angle point's two lines).
fn is_curve_group(a: &super::Alignment, (first, _): (usize, usize)) -> bool {
    matches!(a.elements.get(first), Some(super::Element::Curve(_) | super::Element::Spiral(_)))
}

/// The imported element window a changed PI brings: its curve group, the
/// runs of curve groups that meet it directly, and the line on each outer
/// side. An angle point brings just its two lines.
fn window_of(a: &super::Alignment, spans: &[Option<(usize, usize)>], k: usize, span: (usize, usize)) -> (usize, usize) {
    if !is_curve_group(a, span) {
        return span;
    }
    let (mut first, mut last) = span;
    // Curves that meet directly share their tangent lengths (compound or
    // reverse), so a run is rebuilt as one chain.
    let mut left = k;
    while left > 0 {
        match spans[left - 1] {
            Some((pf, pl)) if pl + 1 == first && is_curve_group(a, (pf, pl)) => {
                first = pf;
                left -= 1;
            }
            _ => break,
        }
    }
    let mut right = k;
    while right + 1 < spans.len() {
        match spans[right + 1] {
            Some((nf, nl)) if nf == last + 1 && is_curve_group(a, (nf, nl)) => {
                last = nl;
                right += 1;
            }
            _ => break,
        }
    }
    // The line on each side absorbs the tangent-length change; its far end
    // is the window's anchor.
    (first.saturating_sub(1), (last + 1).min(a.elements.len() - 1))
}

/// One knot in a rebuilt window: a curve group (kept as imported, or built
/// from its PI) or an angle point (a single vertex).
struct WindowNode {
    /// The imported element span: the group's elements, or the angle point's
    /// two lines. Used to find runs of curves that meet directly.
    span: (usize, usize),
    /// Whether this knot is a curve group (`true`) or an angle point.
    group: bool,
    /// Whether the PI differs from the imported table's (the knot is built
    /// from the current value).
    changed: bool,
    /// The group's elements; empty at an angle point.
    elements: Vec<ElementData>,
    entry: Point,
    exit: Point,
}

impl WindowNode {
    fn translate(&mut self, delta: Point) {
        for e in &mut self.elements {
            translate_element(e, delta);
        }
        for p in [&mut self.entry, &mut self.exit] {
            p.n += delta.n;
            p.e += delta.e;
        }
    }
}

/// The rebuilt chain for the window `[first..=last]`: the imported chain's
/// first element's start to its last element's end, through the PIs whose
/// spans lie inside the window. The two ends stay where the imported chain
/// has them.
fn window_chain(
    data: &AlignmentData,
    a: &super::Alignment,
    spans: &[Option<(usize, usize)>],
    saved: &[Pi],
    pis: &[Pi],
    first: usize,
    last: usize,
    rule: MoveRule,
) -> Result<Vec<ElementData>> {
    let anchor_start = a.elements[first].start();
    let anchor_end = a.elements[last].end();
    let inside: Vec<(usize, (usize, usize))> = spans
        .iter()
        .enumerate()
        .filter_map(|(k, span)| match *span {
            Some((f, l)) if k > 0 && k + 1 < spans.len() && f >= first && l <= last => Some((k, (f, l))),
            _ => None,
        })
        .collect();
    if inside.is_empty() {
        return err("The window has no PI to rebuild");
    }
    let window_pis: Vec<usize> = inside.iter().map(|&(k, _)| k).collect();
    let mut nodes = Vec::with_capacity(inside.len());
    for &(k, span) in &inside {
        // The neighbouring PI knots either side of this one. A moved PI's
        // curve follows the new legs from them to its new point.
        let legs = match rule {
            MoveRule::FollowLegs => Some((pis[k - 1].point, pis[k + 1].point)),
            MoveRule::Translate => None,
        };
        nodes.push(window_node(data, a, saved, pis, span, k, legs)?);
    }
    // Two PIs on one point have no leg between them to build.
    for (i, &p) in window_pis.iter().enumerate() {
        for &q in &window_pis[i + 1..] {
            if pis[p].point.distance(pis[q].point) <= GAP {
                return err(format!(
                    "Two PIs of the rebuilt window are on one point at (N {:.3}, E {:.3})",
                    pis[p].point.n, pis[p].point.e
                ));
            }
        }
    }
    // A run of curve groups that meet with no line between them shares its
    // joints: build it as one, shifting the unchanged groups to fit.
    let mut i = 0;
    while i < nodes.len() {
        let mut j = i;
        while j + 1 < nodes.len() && nodes[j].group && nodes[j + 1].group && nodes[j].span.1 + 1 == nodes[j + 1].span.0 {
            j += 1;
        }
        if j > i {
            propagate_run(&mut nodes[i..=j]);
        }
        i = j + 1;
    }
    let mut out = Vec::new();
    let mut prev_exit = anchor_start;
    for node in &nodes {
        if prev_exit.distance(node.entry) > GAP {
            out.push(line(prev_exit, node.entry));
        }
        out.extend_from_slice(&node.elements);
        prev_exit = node.exit;
    }
    if prev_exit.distance(anchor_end) > GAP {
        out.push(line(prev_exit, anchor_end));
    }
    Ok(out)
}

/// One window knot: an unchanged group keeps its imported elements, a
/// changed group is rebuilt from its PI, and an angle point — changed or
/// not — is just its vertex. `legs` are the fixed knots beside it (left,
/// right), used by [`MoveRule::FollowLegs`] for a moved curve.
fn window_node(
    data: &AlignmentData,
    a: &super::Alignment,
    saved: &[Pi],
    pis: &[Pi],
    span: (usize, usize),
    k: usize,
    legs: Option<(Point, Point)>,
) -> Result<WindowNode> {
    let changed = pi_changed(&saved[k], &pis[k]);
    let curve_span = is_curve_group(a, span);
    let make_group = if changed { pis[k].radius.is_some_and(|r| r > 0.0) } else { curve_span };
    if make_group {
        let follow = legs.filter(|_| curve_span && changed && moved_with_radius_kept(&saved[k], &pis[k]));
        let elements = if changed {
            let (din, dout) = match follow {
                Some((prev, next)) => (prev.angle_to(pis[k].point), pis[k].point.angle_to(next)),
                None if curve_span => {
                    (direction(&a.elements[span.0], 0.0), direction(&a.elements[span.1], a.elements[span.1].length()))
                }
                None => {
                    (direction(&a.elements[span.0], a.elements[span.0].length()), direction(&a.elements[span.1], 0.0))
                }
            };
            curve_group(&pis[k], din, dout)?
        } else {
            data.coord_geom[span.0..=span.1].to_vec()
        };
        let (Some(entry), Some(exit)) = (elements.first().map(element_start), elements.last().map(element_end)) else {
            return err("The rebuilt curve group has no elements");
        };
        // The curve's tangent points must stay on the legs to its two fixed
        // knots: a longer tangent would put one past its knot, so the line
        // beside it would have to run backwards.
        if let Some((prev, next)) = follow {
            let p = pis[k].point;
            let (t_in, t_out) = (p.distance(entry), p.distance(exit));
            let (leg_in, leg_out) = (prev.distance(p), p.distance(next));
            if t_in > leg_in + GAP || t_out > leg_out + GAP {
                return err(format!(
                    "The moved curve at PI {} does not fit its new legs: its tangents ({t_in:.3} m, {t_out:.3} m) are longer than the legs ({leg_in:.3} m, {leg_out:.3} m)",
                    k + 1
                ));
            }
        }
        return Ok(WindowNode { span, group: true, changed, elements, entry, exit });
    }
    // An angle point: the imported vertex, or the PI's new point.
    let point = if changed { pis[k].point } else { a.elements[span.0].end() };
    Ok(WindowNode { span, group: false, changed, elements: Vec::new(), entry: point, exit: point })
}

/// A curve group (spirals and arc, without its legs) from `pi`, with the
/// entry and exit tangent directions `din` and `dout`. Built on very long
/// helper legs, which are dropped: only the group's own elements are kept.
fn curve_group(pi: &Pi, din: f64, dout: f64) -> Result<Vec<ElementData>> {
    const REACH: f64 = 1e9;
    let p = pi.point;
    let chain = from_pis(&[Pi::new(p.polar(din + PI, REACH), None), *pi, Pi::new(p.polar(dout, REACH), None)])?;
    if chain.len() < 3 {
        return err("The curve group has no elements");
    }
    Ok(chain[1..chain.len() - 1].to_vec())
}

/// Close a run of directly meeting curve groups: when exactly one group in
/// it changed, it stays where its PI puts it and every unchanged group is
/// shifted just enough to keep its joints. With no single changed group,
/// each stays where it is and the joints are left to the lines between them.
fn propagate_run(run: &mut [WindowNode]) {
    let changed: Vec<usize> = (0..run.len()).filter(|&i| run[i].changed).collect();
    if changed.len() != 1 {
        return;
    }
    let c = changed[0];
    for i in (0..c).rev() {
        let delta = Point::new(run[i + 1].entry.n - run[i].exit.n, run[i + 1].entry.e - run[i].exit.e);
        run[i].translate(delta);
    }
    for i in c + 1..run.len() {
        let delta = Point::new(run[i - 1].exit.n - run[i].entry.n, run[i - 1].exit.e - run[i].entry.e);
        run[i].translate(delta);
    }
}

/// `e` moved by `delta` (its cached lengths and directions stay valid).
fn translate_element(e: &mut ElementData, delta: Point) {
    let shift = |p: &mut Point| {
        p.n += delta.n;
        p.e += delta.e;
    };
    match e {
        ElementData::Line(l) => {
            shift(&mut l.start);
            shift(&mut l.end);
        }
        ElementData::Curve(c) => {
            shift(&mut c.start);
            shift(&mut c.center);
            shift(&mut c.end);
            if let Some(p) = &mut c.pi {
                shift(p);
            }
        }
        ElementData::Spiral(s) => {
            shift(&mut s.start);
            shift(&mut s.pi);
            shift(&mut s.end);
        }
    }
}

/// Refuse a rebuilt chain that turns all the way back at a joint: the
/// alignment would retrace itself. Checked over `[start..=end]` and at its
/// two joins with the kept chain.
fn check_doubling(elements: &[ElementData], start: usize, end: usize) -> Result<()> {
    if start > end {
        return Ok(());
    }
    let from = start.saturating_sub(1);
    let to = (end + 1).min(elements.len().saturating_sub(1));
    let built: Vec<super::Element> = elements[from..=to].iter().map(super::Element::new).collect::<Result<Vec<_>>>()?;
    for w in built.windows(2) {
        let turn = wrap(direction(&w[1], 0.0) - direction(&w[0], w[0].length())).abs().to_degrees();
        if turn > 179.5 {
            return err(format!(
                "The local rebuild doubles back on itself at (N {:.3}, E {:.3})",
                w[1].start().n,
                w[1].start().e
            ));
        }
    }
    Ok(())
}

/// True when two alignments have the same length and the same points every
/// few metres, to `tol` metres.
pub fn same_geometry(a: &super::Alignment, b: &super::Alignment, tol: f64) -> bool {
    if (a.length - b.length).abs() > tol {
        return false;
    }
    let n = (a.length / 5.0).ceil().max(1.0).min(super::MAX_STROKE_PIECES) as usize;
    (0..=n).all(|k| {
        let s = (a.length * k as f64 / n as f64).min(a.length);
        let pa = a.point_at_station(a.internal_to_station(a.station_to_internal(a.sta_start) + s));
        // The lengths may differ by rounding: don't step past b's end.
        let pb = b.point_at_station(b.internal_to_station(b.station_to_internal(b.sta_start) + s.min(b.length)));
        matches!((pa, pb), (Ok(x), Ok(y)) if x.distance(y) <= tol)
    })
}

/// Largest gap between an offset spiral and the chords that stand in for it.
const OFFSET_CHORD_TOL: f64 = 0.001;

/// The alignment moved sideways by `offset` (right positive, left negative),
/// element by element, as Road's Alignment Offset does: lines move parallel,
/// curves keep their centre and change radius, and spirals (whose offsets
/// are not clothoids) become chords within 1 mm.
///
/// Unlike Road, the chords reach the end of each spiral (Road stops at the
/// last whole metre and leaves a gap), offset lines at an angle point are
/// joined where they meet (Road leaves them overlapping on one side and
/// apart on the other), and a curve that would collapse is an error rather
/// than a dropped element.
pub fn offset(a: &super::Alignment, offset: f64) -> Result<Vec<ElementData>> {
    if !offset.is_finite() {
        return err(format!("The offset {offset} is not a finite number"));
    }
    let s0 = a.internal_start();
    join(offset_span(a, s0, s0 + a.length, offset)?, offset)
}

/// Longest chord standing in for a widening transition, metres.
pub const TRANSITION_CHORD: f64 = 2.0;

/// An offset alignment's geometry from its parent (Civil 3D's offset
/// alignment with a station range and widenings): `offset` over the range,
/// each widening's offset over its full-width part, both exact (lines and
/// arcs, as `offset`). In a transition the offset varies along the parent,
/// which no line, arc or spiral follows, so it is a chain of lines no
/// longer than `TRANSITION_CHORD` through points on the varying offset.
pub fn offset_of(a: &super::Alignment, o: &super::OffsetOf) -> Result<Vec<ElementData>> {
    for (what, v) in [("offset", Some(o.offset)), ("start station", o.start), ("end station", o.end)] {
        if let Some(v) = v {
            if !v.is_finite() {
                return err(format!("The {what} {v} is not a finite number"));
            }
        }
    }
    let (first, last) = (a.internal_start(), a.internal_start() + a.length);
    let st = |x: f64| a.station_to_internal(x);
    let show = |x: f64| a.internal_to_station(x);
    let s0 = o.start.map(st).unwrap_or(first);
    let s1 = o.end.map(st).unwrap_or(last);
    if s0 < first - GAP || s1 > last + GAP {
        return err(format!(
            "The offset's range {:.3} to {:.3} runs off the parent ({:.3} to {:.3})",
            show(s0),
            show(s1),
            a.sta_start,
            a.sta_end()
        ));
    }
    let (s0, s1) = (s0.max(first), s1.min(last));
    if s1 - s0 < GAP {
        return err(format!("The offset's range {:.3} to {:.3} is empty", show(s0), show(s1)));
    }
    // Spans: (from, to, offset at from, offset at to, transition kind or none).
    let mut ws: Vec<&super::Widening> = o.widenings.iter().collect();
    ws.sort_by(|x, y| st(x.start).total_cmp(&st(y.start)));
    let mut spans: Vec<(f64, f64, f64, f64, Option<super::TransitionKind>)> = Vec::new();
    let mut at = s0;
    for w in ws {
        let (a0, a1) = (st(w.start), st(w.end));
        if !a0.is_finite() || !a1.is_finite() || a1 - a0 <= GAP || !(w.entry.length.is_finite() && w.entry.length >= 0.0) || !(w.exit.length.is_finite() && w.exit.length >= 0.0) || !w.offset.is_finite() {
            return err(format!("The widening {:.3} to {:.3} needs an end after its start and transitions of 0 m or more", w.start, w.end));
        }
        let (t0, t1) = (a0 - w.entry.length, a1 + w.exit.length);
        if t0 < s0 - GAP || t1 > s1 + GAP {
            return err(format!(
                "The widening {:.3} to {:.3} with its transitions ({:.3} to {:.3}) runs off the offset ({:.3} to {:.3})",
                w.start,
                w.end,
                show(t0),
                show(t1),
                show(s0),
                show(s1)
            ));
        }
        if t0 < at - GAP {
            return err(format!("The widening {:.3} to {:.3} overlaps the one before it (ending at {:.3} with its transition)", w.start, w.end, show(at)));
        }
        let t0 = t0.max(at);
        spans.push((at, t0, o.offset, o.offset, None));
        spans.push((t0, a0, o.offset, w.offset, Some(w.entry.kind)));
        spans.push((a0, a1, w.offset, w.offset, None));
        spans.push((a1, t1, w.offset, o.offset, Some(w.exit.kind)));
        at = t1.min(s1);
    }
    spans.push((at, s1, o.offset, o.offset, None));
    let mut out = Vec::new();
    let mut largest = o.offset.abs();
    for (from, to, y0, y1, kind) in spans {
        if to - from < GAP {
            continue;
        }
        largest = largest.max(y1.abs());
        match kind {
            None => out.extend(offset_span(a, from, to, y0)?),
            Some(k) => out.extend(transition(a, from, to, y0, y1, k)?),
        }
    }
    join(out, largest)
}

/// Lines through points on an offset that changes from `y0` to `y1`
/// between internal stations `from` and `to`, no chord longer than
/// `TRANSITION_CHORD`.
fn transition(a: &super::Alignment, from: f64, to: f64, y0: f64, y1: f64, kind: super::TransitionKind) -> Result<Vec<ElementData>> {
    let at = |s: f64| -> Result<Point> {
        let (e, l) = a.locate(s).ok_or_else(|| crate::Error(format!("No element at internal station {s:.3}")))?;
        let (p, right) = e.orthogonal(l, super::Side::Right)?;
        let y = y0 + (y1 - y0) * kind.blend((s - from) / (to - from));
        Ok(Point::new(p.n + y * right.n, p.e + y * right.e))
    };
    let mut n = ((to - from) / TRANSITION_CHORD).ceil().max(1.0).min(super::MAX_STROKE_PIECES) as usize;
    loop {
        let pts: Vec<Point> = (0..=n).map(|k| at(from + (to - from) * k as f64 / n as f64)).collect::<Result<_>>()?;
        if pts.windows(2).all(|w| w[0].distance(w[1]) <= TRANSITION_CHORD) || n > 1 << 16 {
            return Ok(pts.windows(2).map(|w| line(w[0], w[1])).collect());
        }
        n *= 2;
    }
}

/// The parent between internal stations `from` and `to`, moved sideways
/// by `offset`, element by element (see `offset`).
fn offset_span(a: &super::Alignment, from: f64, to: f64, offset: f64) -> Result<Vec<ElementData>> {
    use super::{Element, Side};
    let moved = |e: &Element, s: f64| -> Result<Point> {
        let (p, right) = e.orthogonal(s, Side::Right)?;
        Ok(Point::new(p.n + offset * right.n, p.e + offset * right.e))
    };
    let mut out: Vec<ElementData> = Vec::new();
    for (i, e) in a.elements.iter().enumerate() {
        let len = e.length();
        let es = a.station_to_internal(e.sta_start());
        // Snapped to the element's ends, so a whole element offsets exactly as before.
        let snap = |l: f64| if l < GAP { 0.0 } else if l > len - GAP { len } else { l };
        let (l0, l1) = (snap((from - es).max(0.0)), snap((to - es).min(len)));
        // Pieces shorter than GAP are left out; a zero-length element only inside the range.
        if if len < GAP { es < from - GAP || es > to + GAP } else { l1 - l0 < GAP } {
            continue;
        }
        match e {
            Element::Line(_) => out.push(line(moved(e, l0)?, moved(e, l1)?)),
            Element::Curve(c) => {
                let (start, end) = (moved(e, l0)?, moved(e, l1)?);
                let (r0, r1) = (c.center.distance(start), c.center.distance(end));
                // Moving towards the centre by the radius or more turns it inside out.
                let (_, right) = e.orthogonal(0.0, Side::Right)?;
                let inward = (c.center.n - c.start.n) * right.n + (c.center.e - c.start.e) * right.e > 0.0;
                let shrinks = inward == (offset > 0.0);
                if shrinks && offset.abs() >= c.radius - 1e-6 {
                    return err(format!(
                        "Curve {} (radius {:.3}) is too tight for an offset of {:.3}",
                        i + 1,
                        c.radius,
                        offset.abs()
                    ));
                }
                debug_assert!((r0 - r1).abs() < 1e-6);
                out.push(curve(start, c.center, end, c.rotation, None));
            }
            Element::Spiral(sp) => {
                let r_min = sp.radius_start.min(sp.radius_end);
                let r_eff = (r_min - offset.abs()).max(1.0);
                let step = (8.0 * OFFSET_CHORD_TOL * r_eff).sqrt().min(5.0);
                let n = ((l1 - l0) / step).ceil().max(2.0).min(super::MAX_STROKE_PIECES) as usize;
                let pts: Vec<Point> = (0..=n).map(|k| moved(e, l0 + (l1 - l0) * k as f64 / n as f64)).collect::<Result<_>>()?;
                out.extend(pts.windows(2).map(|w| line(w[0], w[1])));
            }
        }
    }
    Ok(out)
}

/// Join offset pieces that don't meet: lines at their intersection,
/// anything else with a line. `offset` is for the message.
fn join(out: Vec<ElementData>, offset: f64) -> Result<Vec<ElementData>> {
    let mut joined: Vec<ElementData> = Vec::with_capacity(out.len());
    for el in out {
        let (Some(prev), next_start) = (joined.last_mut(), element_start(&el)) else {
            joined.push(el);
            continue;
        };
        let prev_end = element_end(prev);
        if prev_end.distance(next_start) <= GAP {
            joined.push(el);
            continue;
        }
        match (prev, el) {
            (ElementData::Line(p), ElementData::Line(mut n)) => {
                let meet = intersect(p.start, p.start.angle_to(p.end), n.start, n.start.angle_to(n.end));
                match meet {
                    Some(m) => {
                        // Inside a corner, a big offset can push the meeting
                        // point past a line's other end, which would reverse it.
                        let ahead = |from: Point, to: Point, dir: f64| {
                            let (dn, de) = (to.n - from.n, to.e - from.e);
                            dn * dir.cos() + de * dir.sin() > GAP
                        };
                        if !ahead(p.start, m, p.start.angle_to(p.end)) || !ahead(m, n.end, n.start.angle_to(n.end)) {
                            return err(format!(
                                "An offset of {:.3} is too large at the angle point near ({:.3}, {:.3}): a line would vanish",
                                offset.abs(),
                                m.n,
                                m.e
                            ));
                        }
                        p.end = m;
                        n.start = m;
                    }
                    None => {
                        let gap = line(p.end, n.start);
                        joined.push(gap);
                    }
                }
                joined.push(ElementData::Line(n));
            }
            (_, el) => {
                joined.push(line(prev_end, next_start));
                joined.push(el);
            }
        }
    }
    Ok(joined)
}

fn element_start(e: &ElementData) -> Point {
    match e {
        ElementData::Line(l) => l.start,
        ElementData::Curve(c) => c.start,
        ElementData::Spiral(s) => s.start,
    }
}

fn element_end(e: &ElementData) -> Point {
    match e {
        ElementData::Line(l) => l.end,
        ElementData::Curve(c) => c.end,
        ElementData::Spiral(s) => s.end,
    }
}

/// `d` moved by `delta` in plan (Civil-OCS's `RD_MOVE` of an alignment):
/// every element's points and the start point shift by the same amount, so
/// lengths, directions, radii and stations stay exactly as they were. This
/// is Civil-OCS's own; the Road workbench has no move.
pub fn translate(d: &AlignmentData, delta: Point) -> AlignmentData {
    let mut out = d.clone();
    for e in &mut out.coord_geom {
        translate_element(e, delta);
    }
    if let Some(s) = &mut out.start {
        s.n += delta.n;
        s.e += delta.e;
    }
    out
}

/// `d` running the other way (Civil 3D's Reverse Direction): elements in
/// reverse order, each one reversed, the start station kept at the new
/// start. Station equations are dropped (their stations no longer mean
/// anything); computed attributes are cleared so they're recomputed.
/// Design speeds are mirrored: a speed that ran from a to b along the
/// alignment runs from L − b to L − a. A stretch with no speed before the
/// first entry can't be the end of a table, so it takes the first speed.
pub fn reverse(d: &AlignmentData) -> Result<AlignmentData> {
    let old = super::Alignment::new(d)?;
    let flip = |r: Rotation| if r == Rotation::Cw { Rotation::Ccw } else { Rotation::Cw };
    let coord_geom = d
        .coord_geom
        .iter()
        .rev()
        .map(|e| match e {
            ElementData::Line(l) => line(l.end, l.start),
            ElementData::Curve(c) => curve(c.end, c.center, c.start, flip(c.rot), c.pi),
            ElementData::Spiral(s) => spiral(s.end, s.pi, s.start, s.length, s.radius_end, s.radius_start, flip(s.rot)),
        })
        .collect();
    let along = old.speeds_along();
    let sta0 = d.sta_start.unwrap_or(0.0);
    let mut design_speeds: Vec<super::DesignSpeed> = along
        .iter()
        .enumerate()
        .map(|(i, &(_, v))| {
            let from = along.get(i + 1).map_or(0.0, |n| old.length - n.0);
            super::DesignSpeed { station: sta0 + from, speed_kmh: v }
        })
        .collect();
    design_speeds.reverse();
    let new = AlignmentData {
        length: None,
        start: None,
        sta_equations: Vec::new(),
        coord_geom,
        design_speeds,
        ..d.clone()
    };
    super::Alignment::new(&new)?;
    Ok(new)
}

/// Join the segment lists of several CAD objects (lines, arcs, polylines)
/// end to end into one path, as Civil 3D's Create Alignment from Objects
/// does. Ends within `tol` join, reversing objects as needed. The path
/// starts from the free end nearest `near` (for a closed loop, the joint
/// nearest it). One object comes back exactly as `from_segments` takes it,
/// reversed when `near` is nearer its last point than its first.
/// Errors, with drawing coordinates (x, y): a branch, where three or more
/// ends meet, or objects that don't join up.
pub fn chain(pieces: &[Vec<Segment>], near: Point, tol: f64) -> Result<Vec<Segment>> {
    let pieces: Vec<&Vec<Segment>> = pieces.iter().filter(|p| !p.is_empty()).collect();
    let xy = |p: Point| format!("({:.3}, {:.3})", p.e, p.n);
    match pieces.len() {
        0 => return err("Nothing to make an alignment from"),
        1 => {
            let segs = pieces[0];
            let (first, last) = (segs[0].start, segs[segs.len() - 1].end);
            return Ok(if near.distance(last) < near.distance(first) {
                segs.iter().rev().map(|s| s.reversed()).collect()
            } else {
                segs.clone()
            });
        }
        _ => {}
    }
    // End k of piece i is (i, k): 0 its start, 1 its end.
    let end_pt = |i: usize, k: usize| if k == 0 { pieces[i][0].start } else { pieces[i][pieces[i].len() - 1].end };
    let ends: Vec<(usize, usize)> = (0..pieces.len()).flat_map(|i| [(i, 0), (i, 1)]).collect();
    let mut partner = vec![None; ends.len()];
    for (a, &(i, k)) in ends.iter().enumerate() {
        let p = end_pt(i, k);
        let meet: Vec<usize> = ends.iter().enumerate().filter(|&(_, &(j, m))| j != i && end_pt(j, m).distance(p) <= tol).map(|(b, _)| b).collect();
        if meet.len() > 1 {
            return err(format!("The objects branch at {}: {} ends meet there", xy(p), meet.len() + 1));
        }
        partner[a] = meet.first().copied();
    }
    let free: Vec<usize> = (0..ends.len()).filter(|&a| partner[a].is_none()).collect();
    let dist = |a: usize| end_pt(ends[a].0, ends[a].1).distance(near);
    let start = match free.len() {
        0 => (0..ends.len()).min_by(|&a, &b| dist(a).total_cmp(&dist(b))).unwrap(),
        2 => *free.iter().min_by(|&&a, &&b| dist(a).total_cmp(&dist(b))).unwrap(),
        _ => {
            let loose: Vec<String> = free.iter().map(|&a| xy(end_pt(ends[a].0, ends[a].1))).collect();
            return err(format!("The objects don't join into one path (more than {tol} m apart): loose ends at {}", loose.join(", ")));
        }
    };
    let mut out: Vec<Segment> = Vec::new();
    let mut used = vec![false; pieces.len()];
    let mut at = start;
    loop {
        let (i, k) = ends[at];
        if used[i] {
            break; // round a closed loop
        }
        used[i] = true;
        let mut segs: Vec<Segment> = if k == 0 { pieces[i].clone() } else { pieces[i].iter().rev().map(|s| s.reversed()).collect() };
        // Close the (sub-tolerance) gap exactly so the path is continuous.
        if let Some(prev) = out.last() {
            segs[0].start = prev.end;
        }
        out.extend(segs);
        let other = 2 * i + (1 - k);
        match partner[other] {
            Some(b) => at = b,
            None => break,
        }
    }
    if let Some(i) = used.iter().position(|u| !u) {
        let stop = out[out.len() - 1].end;
        return err(format!(
            "The objects don't join into one path: it stops at {}, and the object from {} isn't reached",
            xy(stop),
            xy(pieces[i][0].start)
        ));
    }
    Ok(out)
}

/// Where consecutive elements of `a` meet at an angle with a curve or
/// spiral on either side (displayed station, deflection in degrees). Two
/// lines meeting at an angle are a PI, not a kink.
pub fn kinks(a: &super::Alignment, tol_deg: f64) -> Vec<(f64, f64)> {
    use super::Element;
    let dirs = |e: &Element| match e {
        Element::Line(l) => (l.direction, l.direction),
        Element::Curve(c) => (c.dir_start, c.dir_end),
        Element::Spiral(s) => (s.direction_at(0.0), s.direction_at(s.length)),
    };
    a.elements
        .windows(2)
        .filter(|w| !matches!((&w[0], &w[1]), (Element::Line(_), Element::Line(_))))
        .filter_map(|w| {
            let turn = ((dirs(&w[1]).0 - dirs(&w[0]).1 + PI).rem_euclid(TAU) - PI).to_degrees();
            (turn.abs() > tol_deg).then(|| (w[1].sta_start(), turn.abs()))
        })
        .collect()
}

#[cfg(test)]
mod translate_tests {
    use super::*;

    /// A tangent, a curve with spirals and a tangent, moved 250 east and 40
    /// south: every station names the point 250 east and 40 south of where
    /// it was, and nothing else changes.
    #[test]
    fn a_moved_alignment_keeps_its_shape_and_stations() {
        let mut pi = Pi::new(Point::new(300.0, 0.0), Some(120.0));
        pi.spiral_in = 30.0;
        pi.spiral_out = 30.0;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), pi, Pi::new(Point::new(300.0, 400.0), None)];
        let d = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), start: Some(Point::new(0.0, 0.0)), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        let delta = Point::new(-40.0, 250.0);
        let moved = translate(&d, delta);
        let (a, b) = (crate::alignment::Alignment::new(&d).unwrap(), crate::alignment::Alignment::new(&moved).unwrap());
        assert_eq!(moved.start, Some(Point::new(-40.0, 250.0)));
        assert!((a.length - b.length).abs() < 1e-9);
        assert_eq!(a.elements.len(), b.elements.len());
        for k in 0..=20 {
            let s = a.sta_start + a.length * k as f64 / 20.0;
            let (p, q) = (a.point_at_station(s).unwrap(), b.point_at_station(s).unwrap());
            assert!((q.n - p.n + 40.0).abs() < 1e-6 && (q.e - p.e - 250.0).abs() < 1e-6, "station {s}: {p:?} -> {q:?}");
        }
        // A zero move changes nothing.
        assert_eq!(translate(&d, Point::new(0.0, 0.0)), d);
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;

    fn p(x: f64, y: f64) -> Point {
        Point::new(y, x)
    }
    fn seg(a: Point, b: Point, bulge: f64) -> Vec<Segment> {
        vec![Segment { start: a, end: b, bulge }]
    }

    #[test]
    fn chains_objects() {
        // Line (0,0)-(100,0), quarter arc to (200,100) (R 100, ccw), line up to (200,200).
        let l1 = seg(p(0.0, 0.0), p(100.0, 0.0), 0.0);
        let b = (FRAC_PI_2 / 4.0).tan();
        let arc = seg(p(100.0, 0.0), p(200.0, 100.0), b);
        let l2 = seg(p(200.0, 100.0), p(200.0, 200.0), 0.0);
        let ordered = chain(&[l1.clone(), arc.clone(), l2.clone()], p(-5.0, 0.0), 1e-3).unwrap();
        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered[0].start, p(0.0, 0.0));
        assert_eq!(ordered[2].end, p(200.0, 200.0));
        // Shuffled and reversed pieces, with a 0.5 mm gap: the same path.
        let l2r: Vec<Segment> = l2.iter().map(|s| s.reversed()).collect();
        let mut arc_gap = arc.clone();
        arc_gap[0].start = p(100.0005, 0.0);
        let mixed = chain(&[l2r.clone(), arc_gap.clone(), l1.clone()], p(-5.0, 0.0), 1e-3).unwrap();
        assert_eq!(mixed[0].start, p(0.0, 0.0));
        assert_eq!(mixed[1].start, mixed[0].end);
        assert_eq!(mixed[2].start, p(200.0, 100.0));
        assert_eq!(mixed[2].end, p(200.0, 200.0));
        // The arc keeps its radius and centre.
        let a = super::super::Alignment::new(&AlignmentData { coord_geom: from_segments(&mixed).unwrap(), ..Default::default() }).unwrap();
        let super::super::Element::Curve(c) = &a.elements[1] else { panic!() };
        assert!((c.radius - 100.0).abs() < 1e-9 && c.center.distance(p(100.0, 100.0)) < 1e-9, "{} {:?}", c.radius, c.center);
        assert!(kinks(&a, 0.01).is_empty());
        // Picked near the far end: starts there, everything reversed.
        let far = chain(&[l1.clone(), arc.clone(), l2.clone()], p(201.0, 199.0), 1e-3).unwrap();
        assert_eq!(far[0].start, p(200.0, 200.0));
        assert_eq!(far[2].end, p(0.0, 0.0));
        assert!((far[1].bulge + b).abs() < 1e-12);
        // A gap over the tolerance.
        let e = chain(&[l1.clone(), seg(p(101.0, 0.0), p(150.0, 0.0), 0.0)], p(0.0, 0.0), 1e-3).unwrap_err().to_string();
        assert!(e.contains("don't join") && e.contains("(100.000, 0.000)") && e.contains("(101.000, 0.000)"), "{e}");
        // A branch: three ends at (100, 0).
        let e = chain(&[l1.clone(), arc.clone(), seg(p(100.0, 0.0), p(100.0, -50.0), 0.0)], p(0.0, 0.0), 1e-3).unwrap_err().to_string();
        assert!(e.contains("branch at (100.000, 0.000)"), "{e}");
        // One object is untouched (the RD_ALIGNDEFINE polyline rule).
        assert_eq!(chain(std::slice::from_ref(&l1), p(0.0, 0.0), 1e-3).unwrap(), l1);
        assert_eq!(chain(std::slice::from_ref(&l1), p(99.0, 0.0), 1e-3).unwrap(), [l1[0].reversed()]);
    }

    #[test]
    fn kinks_at_non_tangent_arcs() {
        // Line east, then an arc that starts heading north-east (45° off), then a line.
        let l1 = seg(p(0.0, 0.0), p(100.0, 0.0), 0.0);
        let arc = seg(p(100.0, 0.0), p(200.0, 0.0), -(FRAC_PI_2 / 4.0).tan()); // a 90° cw arc, leaving 45° left of its chord
        let segs: Vec<Segment> = [l1, arc].concat();
        let a = super::super::Alignment::new(&AlignmentData { coord_geom: from_segments(&segs).unwrap(), ..Default::default() }).unwrap();
        let k = kinks(&a, 0.01);
        assert_eq!(k.len(), 1);
        assert!((k[0].0 - 100.0).abs() < 1e-9 && (k[0].1 - 45.0).abs() < 1e-9, "{k:?}");
        // Two lines at an angle are a PI, not a kink.
        let segs = [seg(p(0.0, 0.0), p(100.0, 0.0), 0.0), seg(p(100.0, 0.0), p(100.0, 100.0), 0.0)].concat();
        let a = super::super::Alignment::new(&AlignmentData { coord_geom: from_segments(&segs).unwrap(), ..Default::default() }).unwrap();
        assert!(kinks(&a, 0.01).is_empty());
    }
}

// ── PI editing by position (Civil 3D's Insert/Delete/Move PI) ───────────

/// Plan distance from `p` to the segment a–b, and where along it (0–1).
fn to_segment(p: Point, a: Point, b: Point) -> (f64, f64) {
    let (dn, de) = (b.n - a.n, b.e - a.e);
    let len2 = dn * dn + de * de;
    let t = if len2 > 0.0 { (((p.n - a.n) * dn + (p.e - a.e) * de) / len2).clamp(0.0, 1.0) } else { 0.0 };
    ((p.n - a.n - t * dn).hypot(p.e - a.e - t * de), t)
}

/// Index of the PI nearest `at`, among `range`.
fn nearest_pi(pis: &[Pi], at: Point, range: std::ops::Range<usize>) -> Option<usize> {
    range.min_by(|&i, &j| pis[i].point.distance(at).total_cmp(&pis[j].point.distance(at)))
}

/// Insert a PI at `at`, between the two PIs whose leg (the line between
/// them) is nearest; no curve. Returns the new list and the new PI's index.
pub fn insert_pi(pis: &[Pi], at: Point) -> Result<(Vec<Pi>, usize)> {
    if pis.len() < 2 {
        return err("At least 2 PI points required");
    }
    let leg = (0..pis.len() - 1)
        .min_by(|&i, &j| to_segment(at, pis[i].point, pis[i + 1].point).0.total_cmp(&to_segment(at, pis[j].point, pis[j + 1].point).0))
        .unwrap();
    if pis.iter().any(|p| p.point.distance(at) < 0.001) {
        return err("There is already a PI there");
    }
    let mut out = pis.to_vec();
    out.insert(leg + 1, Pi::new(at, None));
    Ok((out, leg + 1))
}

/// Delete the interior PI nearest `at` (the end PIs stay); its curve goes
/// with it. Returns the new list and the deleted PI's index.
pub fn delete_pi(pis: &[Pi], at: Point) -> Result<(Vec<Pi>, usize)> {
    let i = nearest_pi(pis, at, 1..pis.len().saturating_sub(1))
        .ok_or_else(|| crate::Error("The alignment has only its two end PIs; there is none to delete".into()))?;
    let mut out = pis.to_vec();
    out.remove(i);
    Ok((out, i))
}

/// Move the PI nearest `from` (an end PI too) to `to`, keeping its curve.
/// Returns the new list and the moved PI's index.
pub fn move_pi(pis: &[Pi], from: Point, to: Point) -> Result<(Vec<Pi>, usize)> {
    let i = nearest_pi(pis, from, 0..pis.len()).ok_or_else(|| crate::Error("The alignment has no PIs".into()))?;
    if pis.iter().enumerate().any(|(j, p)| j != i && p.point.distance(to) < 0.001) {
        return err("There is already a PI there");
    }
    let mut out = pis.to_vec();
    out[i].point = to;
    Ok((out, i))
}

/// Set (or with `None` remove) the curve at the interior PI nearest `at`:
/// radius, and spirals in and out (`spiral`: both the same; `None` keeps
/// them when a radius is set, and removing the curve removes them too).
/// Returns the new list and the PI's index.
pub fn set_pi_curve(pis: &[Pi], at: Point, radius: Option<f64>, spiral: Option<f64>) -> Result<(Vec<Pi>, usize)> {
    let i = nearest_pi(pis, at, 1..pis.len().saturating_sub(1)).ok_or_else(|| crate::Error("The alignment has only its two end PIs; a curve needs an interior PI".into()))?;
    if let Some(r) = radius {
        if !(r.is_finite() && r > 0.0) {
            return err("The radius must be above 0");
        }
    }
    if let Some(l) = spiral {
        if !(l.is_finite() && l >= 0.0) {
            return err("The spiral length must be 0 or more");
        }
        if radius.is_none() {
            return err("A spiral needs a curve: give a radius too");
        }
    }
    let mut out = pis.to_vec();
    match radius {
        Some(r) => {
            out[i].radius = Some(r);
            if let Some(l) = spiral {
                (out[i].spiral_in, out[i].spiral_out) = (l, l);
            }
        }
        None => {
            // Removing the curve removes a second curve at the PI with it:
            // a second curve needs the first.
            out[i] = Pi::new(out[i].point, None);
        }
    }
    Ok((out, i))
}

/// The side of a PI an `R=FIT` curve is solved against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveSide {
    /// Meet the previous PI's curve (or the previous PI, when it has none).
    Prev,
    /// Meet the next PI's curve (or the next PI, when it has none).
    Next,
}

/// The tangent lengths in and out of the curve at PI `j`, when that PI
/// builds a curve: an interior PI with a radius that deflects. `None` for an
/// end PI, a PI without a curve, or spirals that don't fit its turn.
pub(crate) fn curve_at(pis: &[Pi], j: usize) -> Option<(f64, f64)> {
    if j == 0 || j + 1 >= pis.len() || pis[j].radius2.is_some() {
        return None;
    }
    let radius = pis[j].radius.filter(|r| r.is_finite() && *r > 0.0)?;
    let d = wrap(pis[j].point.angle_to(pis[j + 1].point) - pis[j - 1].point.angle_to(pis[j].point)).abs();
    if d < 1e-6 {
        return None;
    }
    let (s1, s2) = (SpiralEnd::new(pis[j].spiral_in.max(0.0), radius), SpiralEnd::new(pis[j].spiral_out.max(0.0), radius));
    curve_tangents(d, radius, &s1, &s2)
}

/// Solve the radius at the interior PI nearest `at` so its curve meets the
/// neighbour on `side` with no line between them: the tangent on that side
/// equals the space that neighbour leaves on the leg. The PI keeps its
/// spirals, or takes `spiral` for both when given. `side` defaults to the
/// only neighbour that has a curve; when both or neither have one it must be
/// given. A side without a curve is met at its PI, the curve starting or
/// ending there. Refused when no radius fits, or when the tangent on the
/// other side overflows its leg. Returns the new list and the PI's index.
pub fn fit_pi_curve(pis: &[Pi], at: Point, side: Option<CurveSide>, spiral: Option<f64>) -> Result<(Vec<Pi>, usize)> {
    let i = nearest_pi(pis, at, 1..pis.len().saturating_sub(1))
        .ok_or_else(|| crate::Error("The alignment has only its two end PIs; a curve needs an interior PI".into()))?;
    if let Some(l) = spiral {
        if !(l.is_finite() && l >= 0.0) {
            return err("The spiral length must be 0 or more");
        }
    }
    if pis[i].radius2.is_some() || pis[i - 1].radius2.is_some() || pis[i + 1].radius2.is_some() {
        return err(format!("PI {} or a neighbour has two curves: edit it in the PI table with RD_ALIGNEDIT", i + 1));
    }
    let (pp, pc, pn) = (pis[i - 1].point, pis[i].point, pis[i + 1].point);
    let d = wrap(pc.angle_to(pn) - pp.angle_to(pc)).abs();
    if d < 1e-6 {
        return err(format!("PI {} doesn't deflect: there is no curve to fit", i + 1));
    }
    let (ls1, ls2) = match spiral {
        Some(l) => (l, l),
        None => (pis[i].spiral_in.max(0.0), pis[i].spiral_out.max(0.0)),
    };
    let (prev, next) = (curve_at(pis, i - 1), curve_at(pis, i + 1));
    let side = match side {
        Some(s) => s,
        None => match (prev.is_some(), next.is_some()) {
            (true, false) => CurveSide::Prev,
            (false, true) => CurveSide::Next,
            (true, true) => return err(format!("PI {} sits between two curves: give SIDE=PREV or SIDE=NEXT to say which one it meets", i + 1)),
            (false, false) => return err(format!("Neither PI next to PI {} has a curve: give SIDE=PREV or SIDE=NEXT to say which side its curve reaches", i + 1)),
        },
    };
    let (name_prev, name_next) = (format!("PI {}", i), format!("PI {}", i + 2));
    let side_name = match side {
        CurveSide::Prev => "PREV",
        CurveSide::Next => "NEXT",
    };
    // The leg left free by the neighbour on each side, or the whole leg when
    // it has no curve.
    let avail_prev = pp.distance(pc) - prev.map_or(0.0, |(_, t2)| t2);
    let avail_next = pc.distance(pn) - next.map_or(0.0, |(t1, _)| t1);
    let (target, other, other_curve) = match side {
        CurveSide::Prev => (avail_prev, avail_next, next.is_some()),
        CurveSide::Next => (avail_next, avail_prev, prev.is_some()),
    };
    if !(target.is_finite() && target > 0.0) {
        let (has_curve, nb) = match side {
            CurveSide::Prev => (prev.is_some(), &name_prev),
            CurveSide::Next => (next.is_some(), &name_next),
        };
        return err(if has_curve {
            format!("No radius fits at PI {}: the curve at {nb} already reaches it", i + 1)
        } else {
            format!("No radius fits at PI {}: there is no room for a curve", i + 1)
        });
    }
    // t(R) on the fitted side, from the same formula the build uses.
    let tangent = |r: f64| curve_tangents(d, r, &SpiralEnd::new(ls1, r), &SpiralEnd::new(ls2, r));
    let t_side = |r: f64| tangent(r).map(|(t1, t2)| match side {
        CurveSide::Prev => t1,
        CurveSide::Next => t2,
    });
    // The spirals fix a smallest radius (where they alone turn the whole
    // deflection); below it the build refuses.
    let r_min = (ls1 + ls2) / (2.0 * d);
    let mut lo = if r_min > 0.0 { r_min * (1.0 + 1e-12) } else { 0.0 };
    let Some(t_lo) = t_side(lo) else {
        return err(format!("No radius fits at PI {}", i + 1));
    };
    if t_lo >= target {
        return err(format!(
            "No radius fits at PI {}: with {} / {} m spirals its tangent is at least {t_lo:.3} m, but only {target:.3} m is free",
            i + 1, ls1, ls2
        ));
    }
    // t grows with R, so bracket the root above and bisect it to the last bit.
    let mut hi = (target / (d / 2.0).tan()).max(lo * 2.0).max(1.0);
    let mut tries = 0;
    while t_side(hi).is_none_or(|t| t < target) {
        hi *= 2.0;
        tries += 1;
        if !hi.is_finite() || tries > 200 {
            return err(format!("No radius fits at PI {}", i + 1));
        }
    }
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if mid <= lo || mid >= hi {
            break;
        }
        match t_side(mid) {
            Some(t) if t < target => lo = mid,
            Some(_) => hi = mid,
            None => lo = mid,
        }
    }
    let radius = 0.5 * (lo + hi);
    let Some((t1, t2)) = tangent(radius) else {
        return err(format!("No radius fits at PI {}", i + 1));
    };
    let t_other = match side {
        CurveSide::Prev => t2,
        CurveSide::Next => t1,
    };
    // The build accepts the other tangent up to the join tolerance beside a
    // curve, and to the gap tolerance when it ends at the next PI.
    let tol = if other_curve { JOIN_TOL } else { GAP };
    if t_other > other + tol {
        let nb = match (side, other_curve) {
            (CurveSide::Prev, true) => format!("the curve at {name_next}"),
            (CurveSide::Prev, false) => name_next.clone(),
            (CurveSide::Next, true) => format!("the curve at {name_prev}"),
            (CurveSide::Next, false) => name_prev.clone(),
        };
        return err(format!(
            "R {radius:.3} at PI {} fits SIDE={side_name}, but its other tangent ({t_other:.3} m) overflows the {other:.3} m before {nb}",
            i + 1
        ));
    }
    let mut out = pis.to_vec();
    out[i].radius = Some(radius);
    (out[i].spiral_in, out[i].spiral_out) = (ls1, ls2);
    Ok((out, i))
}

// ── Connected alignment (Civil 3D's Create Connected Alignment) ─────────

/// Elements that leave `p1` heading `dir1` and arrive at `p2` heading
/// `dir2` (azimuths in the (N, E) frame), as curve – tangent – curve with
/// radius `radius` at both ends (Civil 3D's connected alignment, without
/// spirals). Of the four ways to turn (right or left at each end) the
/// shortest is used. Refused when the curves would turn more than 180°
/// (the radius is too large for the gap) or the ends coincide.
pub fn connect(p1: Point, dir1: f64, p2: Point, dir2: f64, radius: f64) -> Result<Vec<ElementData>> {
    if !(radius.is_finite() && radius > 0.0) {
        return err("The radius must be above 0");
    }
    if p1.distance(p2) < GAP {
        return err("The two points are the same");
    }
    // s = +1 turns right (clockwise, Cw), −1 left; a circle's centre is at heading + s·90°.
    let mut best: Option<(f64, Vec<ElementData>)> = None;
    let mut refused = Vec::new();
    for s1 in [1.0, -1.0] {
        for s2 in [1.0, -1.0] {
            let c1 = p1.polar(dir1 + s1 * FRAC_PI_2, radius);
            let c2 = p2.polar(dir2 + s2 * FRAC_PI_2, radius);
            let d = c1.distance(c2);
            // Heading of the middle tangent and its length.
            let (phi, len) = if s1 == s2 {
                if d < GAP {
                    // Both on one circle: a single arc, no tangent.
                    (dir1, 0.0)
                } else {
                    (c1.angle_to(c2), d)
                }
            } else {
                if d < 2.0 * radius - GAP {
                    continue; // circles overlap: no crossing tangent
                }
                let l = (d * d - 4.0 * radius * radius).max(0.0).sqrt();
                (c1.angle_to(c2) + s1 * (2.0 * radius).atan2(l), l)
            };
            let t1 = c1.polar(phi - s1 * FRAC_PI_2, radius);
            let t2 = c2.polar(phi - s2 * FRAC_PI_2, radius);
            // Turning angles, each in [0, 2π).
            let turn = |from: f64, to: f64, s: f64| {
                let a = (s * (to - from)).rem_euclid(TAU);
                if a > TAU - 1e-9 { 0.0 } else { a }
            };
            let (a1, a2) = (turn(dir1, phi, s1), turn(phi, dir2, s2));
            // The tangent must run from t1 to t2 along phi.
            if len > GAP && ((t2.n - t1.n) * phi.cos() + (t2.e - t1.e) * phi.sin() - len).abs() > 1e-6 * len.max(1.0) {
                continue;
            }
            if s1 == s2 && d < GAP && (a1 + a2) > 1e-9 {
                // One circle through both ends: only if the headings agree with it.
                let a = turn(dir1, dir2, s1);
                let along = 2.0 * radius * (a / 2.0).sin();
                if (p1.distance(p2) - along).abs() > 1e-6 {
                    continue;
                }
            }
            if a1 > PI + 1e-9 || a2 > PI + 1e-9 {
                refused.push((a1.to_degrees(), a2.to_degrees()));
                continue;
            }
            let rot = |s: f64| if s > 0.0 { Rotation::Cw } else { Rotation::Ccw };
            let mut els = Vec::new();
            if a1 > 1e-9 {
                els.push(curve(p1, c1, if len > GAP || a2 > 1e-9 { t1 } else { p2 }, rot(s1), None));
            }
            if len > GAP {
                els.push(line(t1, t2));
            }
            if a2 > 1e-9 {
                els.push(curve(if len > GAP || a1 > 1e-9 { t2 } else { p1 }, c2, p2, rot(s2), None));
            }
            if els.is_empty() {
                els.push(line(p1, p2));
            }
            let total = radius * (a1 + a2) + len;
            if best.as_ref().is_none_or(|(t, _)| total < *t) {
                best = Some((total, els));
            }
        }
    }
    match best {
        Some((_, els)) => Ok(els),
        None => err(format!(
            "Radius {radius} doesn't fit: every way round, a curve would turn more than 180° ({}). Try a smaller radius",
            refused.iter().map(|(a, b)| format!("{a:.1}° and {b:.1}°")).collect::<Vec<_>>().join(", ")
        )),
    }
}

// ── Curb return (Civil 3D's Create Curb Return Alignment) ───────────────

/// A curb return: the arc tangent to two alignments' offset lines.
#[derive(Debug, Clone, PartialEq)]
pub struct CurbReturn {
    pub center: Point,
    /// Tangent points on A's and B's offset lines, and the displayed
    /// stations on A and B where they are.
    pub ta: Point,
    pub tb: Point,
    pub sta_a: f64,
    pub sta_b: f64,
    /// Turn of the arc (radians, below π).
    pub delta: f64,
    /// The arc, from A's side to B's.
    pub geom: Vec<ElementData>,
}

/// Plan intersections of two polylines.
fn polyline_crossings(p: &[Point], q: &[Point]) -> Vec<Point> {
    let mut out = Vec::new();
    for a in p.windows(2) {
        for b in q.windows(2) {
            let (r, s) = ((a[1].n - a[0].n, a[1].e - a[0].e), (b[1].n - b[0].n, b[1].e - b[0].e));
            let den = r.0 * s.1 - r.1 * s.0;
            if den.abs() < 1e-12 {
                continue;
            }
            let (qn, qe) = (b[0].n - a[0].n, b[0].e - a[0].e);
            let t = (qn * s.1 - qe * s.0) / den;
            let u = (qn * r.1 - qe * r.0) / den;
            if (-1e-9..=1.0 + 1e-9).contains(&t) && (-1e-9..=1.0 + 1e-9).contains(&u) {
                out.push(Point::new(a[0].n + t * r.0, a[0].e + t * r.1));
            }
        }
    }
    out
}

/// The curb return in the corner of alignments `a` and `b` that holds
/// `corner`: an arc of `radius` tangent to `a`'s line `off_a` from it and
/// `b`'s line `off_b` from it, both on the corner's side. Its centre is
/// where the lines `off + radius` out cross (the crossing nearest the
/// corner), refined on the real geometry, so curved alignments work too.
/// Refused when the corner is beyond an alignment's ends or on it, the
/// lines don't meet, or a tangent point falls beyond an alignment's ends
/// (the radius doesn't fit).
pub fn curb_return(a: &super::Alignment, b: &super::Alignment, off_a: f64, off_b: f64, radius: f64, corner: Point) -> Result<CurbReturn> {
    use super::Side;
    if !(radius.is_finite() && radius > 0.0) {
        return err("The radius must be above 0");
    }
    if !(off_a.is_finite() && off_a >= 0.0 && off_b.is_finite() && off_b >= 0.0) {
        return err("The offsets must be 0 or more (the side comes from the corner)");
    }
    let side = |x: &super::Alignment, which: &str| -> Result<f64> {
        match x.station_offset(corner) {
            Some((_, o)) if o.abs() > 1e-9 => Ok(o.signum()),
            Some(_) => err(format!("The corner point is on alignment {which}; pick inside the corner")),
            None => err(format!("The corner point is beyond the ends of alignment {which}")),
        }
    };
    let (sa, sb) = (side(a, "A")?, side(b, "B")?);
    let (da, db) = (sa * (off_a + radius), sb * (off_b + radius));
    let line = |x: &super::Alignment, d: f64| -> Result<Vec<Point>> { Ok(x.chords(d, 0.5)?.into_iter().map(|(_, p)| p).collect()) };
    let crossings = polyline_crossings(&line(a, da)?, &line(b, db)?);
    let Some(mut c) = crossings.into_iter().min_by(|p, q| p.distance(corner).total_cmp(&q.distance(corner))) else {
        return err("The two alignments' offset lines don't meet in that corner (with this radius and these offsets)");
    };
    // Newton on (offset from a − da, offset from b − db) = 0.
    let mut ok = false;
    for _ in 0..30 {
        let (Some((ta, oa)), Some((tb, ob))) = (a.station_offset(c), b.station_offset(c)) else { break };
        let (fa, fb) = (oa - da, ob - db);
        if fa.abs() < 1e-10 && fb.abs() < 1e-10 {
            ok = true;
            break;
        }
        let (_, na) = a.orthogonal_at_station(ta, Side::Right)?;
        let (_, nb) = b.orthogonal_at_station(tb, Side::Right)?;
        let det = na.n * nb.e - na.e * nb.n;
        if det.abs() < 1e-12 {
            return err("The two alignments are parallel there; there is no corner to round");
        }
        let (dn, de) = ((-fa * nb.e + fb * na.e) / det, (-fb * na.n + fa * nb.n) / det);
        c = Point::new(c.n + dn, c.e + de);
    }
    if !ok {
        return err("The curb return's centre could not be placed (the radius doesn't fit between the alignments' ends)");
    }
    let foot = |x: &super::Alignment, s: f64, off: f64, which: &str| -> Result<(Point, f64)> {
        let (sta, _) = x.station_offset(c).ok_or_else(|| crate::Error(format!("The curb return runs off the end of alignment {which}")))?;
        if sta <= x.sta_start + 1e-9 || sta >= x.sta_end() - 1e-9 {
            return err(format!("Radius {radius} doesn't fit: the curb return would run off the end of alignment {which}"));
        }
        let (p, n) = x.orthogonal_at_station(sta, Side::Right)?;
        Ok((Point::new(p.n + n.n * s * off, p.e + n.e * s * off), sta))
    };
    let (ta, sta_a) = foot(a, sa, off_a, "A")?;
    let (tb, sta_b) = foot(b, sb, off_b, "B")?;
    let sweep = (c.angle_to(tb) - c.angle_to(ta)).rem_euclid(TAU);
    let (rot, delta) = if sweep <= PI { (Rotation::Cw, sweep) } else { (Rotation::Ccw, TAU - sweep) };
    if delta < 1e-9 {
        return err("The curb return has no length");
    }
    Ok(CurbReturn { center: c, ta, tb, sta_a, sta_b, delta, geom: vec![curve(ta, c, tb, rot, None)] })
}

// ── Crossings (Civil 3D's crossing alignment marks in profile views) ────

/// Where alignments `a` and `b` cross in plan, ordered along `a`: (displayed
/// station on `a`, displayed station on `b`, point). Found on 0.5 m chords,
/// then refined on the real geometry by intersecting the two tangents at
/// the feet of the current point (Newton), so curves land exactly. Touching
/// without crossing may or may not count; crossings within 1 mm are one.
pub fn alignment_crossings(a: &super::Alignment, b: &super::Alignment) -> Result<Vec<(f64, f64, Point)>> {
    use super::Side;
    let line = |x: &super::Alignment| -> Result<Vec<Point>> { Ok(x.chords(0.0, 0.5)?.into_iter().map(|(_, p)| p).collect()) };
    let mut out: Vec<(f64, f64, Point)> = Vec::new();
    for mut c in polyline_crossings(&line(a)?, &line(b)?) {
        for _ in 0..30 {
            let (Some((ta, _)), Some((tb, _))) = (a.station_offset(c), b.station_offset(c)) else { break };
            let (Ok((pa, na)), Ok((pb, nb))) = (a.orthogonal_at_station(ta, Side::Right), b.orthogonal_at_station(tb, Side::Right)) else { break };
            // na·(x − pa) = 0 and nb·(x − pb) = 0.
            let det = na.n * nb.e - na.e * nb.n;
            if det.abs() < 1e-12 {
                break;
            }
            let (ca, cb) = (na.n * pa.n + na.e * pa.e, nb.n * pb.n + nb.e * pb.e);
            let next = Point::new((ca * nb.e - cb * na.e) / det, (na.n * cb - nb.n * ca) / det);
            let moved = next.distance(c);
            c = next;
            if moved < 1e-11 {
                break;
            }
        }
        let (Some((sa, _)), Some((sb, _))) = (a.station_offset(c), b.station_offset(c)) else { continue };
        if out.iter().all(|q| q.2.distance(c) > 1e-3) {
            out.push((sa, sb, c));
        }
    }
    out.sort_by(|x, y| a.station_to_internal(x.0).total_cmp(&a.station_to_internal(y.0)));
    Ok(out)
}

// ── Split and join (Civil 3D's alignment editing) ───────────────────────

/// Split an alignment at a displayed station into two: the first keeps the
/// start station, the second starts at the split's station value. Station
/// equations and design speeds go with the part they are on (the speed in
/// force at the split starts the second part). Splits inside spirals are
/// refused.
pub fn split_alignment(d: &AlignmentData, station: f64) -> Result<(AlignmentData, AlignmentData)> {
    let a = super::Alignment::new(d)?;
    if station <= a.sta_start + 1e-6 || station >= a.sta_end() - 1e-6 {
        return err(format!("Station {} is not inside the alignment ({} to {})", super::fmt_station(station), super::fmt_station(a.sta_start), super::fmt_station(a.sta_end())));
    }
    // A station in an equation's gap does not exist on the alignment; the
    // mapping to the equation point would put the split somewhere else
    // than the station typed and leave inconsistent parts' stationing.
    if let Some(e) = a.equation_gap(station) {
        return err(format!(
            "Station {} is in the gap of a station equation ({} to {}); split on a station that exists",
            super::fmt_station(station),
            super::fmt_station(e.sta_back),
            super::fmt_station(e.sta_ahead)
        ));
    }
    let at = a.station_to_internal(station);
    let mut first = Vec::new();
    let mut second = Vec::new();
    for (e, ed) in a.elements.iter().zip(&d.coord_geom) {
        let s0 = a.station_to_internal(e.sta_start());
        let s1 = s0 + e.length();
        if s1 <= at + 1e-9 {
            first.push(ed.clone());
        } else if s0 >= at - 1e-9 {
            second.push(ed.clone());
        } else {
            let p = e.point_at(at - s0)?;
            match ed {
                ElementData::Line(l) => {
                    first.push(line(l.start, p));
                    second.push(line(p, l.end));
                }
                ElementData::Curve(c) => {
                    first.push(curve(c.start, c.center, p, c.rot, None));
                    second.push(curve(p, c.center, c.end, c.rot, None));
                }
                ElementData::Spiral(_) => {
                    return err(format!(
                        "Station {} is inside a spiral ({} to {}); split on a tangent or a curve",
                        super::fmt_station(station),
                        super::fmt_station(e.sta_start()),
                        super::fmt_station(a.internal_to_station(s1))
                    ))
                }
            }
        }
    }
    let (mut eq1, mut eq2) = (Vec::new(), Vec::new());
    for (eq, src) in a.station_equations.iter().zip(sorted_equations(d)) {
        if eq.sta_internal < at {
            eq1.push(src);
        } else {
            eq2.push(super::data::StaEquationData { sta_internal: Some(station + (eq.sta_internal - at)), ..src });
        }
    }
    let mut sp1: Vec<super::DesignSpeed> = d.design_speeds.iter().filter(|s| s.station < station).cloned().collect();
    let mut sp2: Vec<super::DesignSpeed> = d.design_speeds.iter().filter(|s| s.station >= station).cloned().collect();
    if sp2.first().is_none_or(|s| s.station > station) {
        if let Some(v) = a.speed_at(at) {
            sp2.insert(0, super::DesignSpeed { station, speed_kmh: v });
        }
    }
    sp1.sort_by(|x, y| x.station.total_cmp(&y.station));
    let name = d.name.clone().unwrap_or_default();
    let part = |n: usize, geom: Vec<ElementData>, sta: f64, eqs, speeds| AlignmentData {
        name: Some(format!("{name} {n}")),
        length: None,
        start: None,
        sta_start: Some(sta),
        sta_equations: eqs,
        coord_geom: geom,
        design_speeds: speeds,
        kind: Some(d.kind()),
        ..d.clone()
    };
    let one = part(1, first, a.sta_start, eq1, sp1);
    let two = part(2, second, station, eq2, sp2);
    super::Alignment::new(&one)?;
    super::Alignment::new(&two)?;
    Ok((one, two))
}

/// The equation data in the order the alignment sorts them.
fn sorted_equations(d: &AlignmentData) -> Vec<super::data::StaEquationData> {
    let mut v = d.sta_equations.clone();
    v.sort_by(|x, y| x.sta_internal.unwrap_or(x.sta_back).total_cmp(&y.sta_internal.unwrap_or(y.sta_back)));
    v
}

/// Join `b` onto the end of `a`. `b` must start within 1 mm of `a`'s end
/// and run on in the same direction (within 0.1°). The result keeps `a`'s
/// name, start station and equations; `b`'s stations continue from `a`'s
/// end, so its design speeds move with it and its station equations are
/// dropped (they belonged to its old stationing). Returns the joined data
/// and how many of `b`'s equations were dropped. When `a` ends and `b`
/// starts on a line, the two lines are merged into one.
pub fn join_alignments(a: &AlignmentData, b: &AlignmentData) -> Result<(AlignmentData, usize)> {
    let (x, y) = (super::Alignment::new(a)?, super::Alignment::new(b)?);
    let (end, dir_a) = x.direction_at_station(x.built_sta_end())?;
    let (start, dir_b) = y.direction_at_station(y.sta_start)?;
    let gap = end.distance(start);
    if gap > 0.001 {
        return err(format!("They don't meet: the second starts {gap:.4} m from the end of the first (at most 1 mm)"));
    }
    let turn = ((dir_b - dir_a + PI).rem_euclid(TAU) - PI).to_degrees();
    if turn.abs() > 0.1 {
        return err(format!("They aren't tangent where they meet: the direction changes by {turn:.3}° (at most 0.1°)"));
    }
    let shift = x.sta_end() - y.sta_start;
    let mut speeds = a.design_speeds.clone();
    speeds.extend(b.design_speeds.iter().map(|s| super::DesignSpeed { station: s.station + shift, speed_kmh: s.speed_kmh }));
    // Two lines meeting in a straight run (a split on a tangent) become one
    // again, so a split then a join leaves no 0° vertex. The turn and gap
    // checks above allow a 0.1° kink, which on long lines moves the joint
    // well off the merged line, so merge only when both joint ends lie
    // within 1 mm of the line la.start -> lb.end.
    let mut geom: Vec<ElementData> = a.coord_geom.clone();
    let mut rest = b.coord_geom.iter();
    if let (Some(ElementData::Line(la)), Some(ElementData::Line(lb))) = (geom.last(), b.coord_geom.first()) {
        if joint_on_line(la.start, lb.end, la.end) && joint_on_line(la.start, lb.end, lb.start) {
            let merged = ElementData::Line(LineData { start: la.start, end: lb.end, length: None, dir: None, ..la.clone() });
            *geom.last_mut().unwrap() = merged;
            rest.next();
        }
    }
    geom.extend(rest.cloned());
    let joined = AlignmentData {
        length: None,
        start: None,
        coord_geom: geom,
        design_speeds: speeds,
        ..a.clone()
    };
    super::Alignment::new(&joined)?;
    Ok((joined, b.sta_equations.len()))
}

/// True when `p` lies within 1 mm of the line through `s` and `e`.
fn joint_on_line(s: Point, e: Point, p: Point) -> bool {
    let (dn, de) = (e.n - s.n, e.e - s.e);
    let len = dn.hypot(de);
    len > 0.0 && ((p.n - s.n) * de - (p.e - s.e) * dn).abs() / len <= 1e-3
}

// ── Adding a drawn line or arc (W14, Civil 3D's Convert line and arc) ────

/// A drawn line or arc added to an alignment's start or end, as
/// [`add_segment`] reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct AddedSegment {
    /// The alignment with the element added.
    pub data: AlignmentData,
    /// True when the element was added before the alignment's start.
    pub at_start: bool,
    /// Displayed station of the joint between the old geometry and the new
    /// element.
    pub joint_station: f64,
    /// The direction change at the joint, in degrees (0 when tangent).
    pub turn: f64,
}

/// The two ends of `d`'s built geometry: (start, end).
fn ends(d: &AlignmentData) -> Result<(Point, Point)> {
    let a = super::Alignment::new(d)?;
    match (a.elements.first(), a.elements.last()) {
        (Some(first), Some(last)) => Ok((first.start(), last.end())),
        _ => err("Alignment has no elements"),
    }
}

/// Which end of `d` the drawn element touches within `tol`: `Some(true)`
/// for the start, `Some(false)` for the end, `None` for neither. The
/// element's own direction doesn't matter, so a line drawn back towards the
/// alignment counts as touching. Touching both ends is refused.
pub fn touched_end(d: &AlignmentData, drawn: &Segment, tol: f64) -> Result<Option<bool>> {
    let (start, end) = ends(d)?;
    let touches_start = drawn.end.distance(start) <= tol || drawn.start.distance(start) <= tol;
    let touches_end = drawn.start.distance(end) <= tol || drawn.end.distance(end) <= tol;
    match (touches_start, touches_end) {
        (false, false) => Ok(None),
        (true, false) => Ok(Some(true)),
        (false, true) => Ok(Some(false)),
        (true, true) => err("The object touches both the alignment's start and its end; it can't be added"),
    }
}

/// The smallest gap between the drawn element's ends and the alignment's
/// ends, and the alignment end it is at (`true`: start).
pub fn nearest_gap(d: &AlignmentData, drawn: &Segment) -> Result<(f64, bool)> {
    let (start, end) = ends(d)?;
    let mut best = (f64::INFINITY, true);
    for (p, q, at_start) in [(drawn.start, start, true), (drawn.end, start, true), (drawn.start, end, false), (drawn.end, end, false)] {
        let gap = p.distance(q);
        if gap < best.0 {
            best = (gap, at_start);
        }
    }
    Ok(best)
}

/// Add a drawn line or arc (one [`Segment`], from a LINE or ARC object) to
/// the end of `d` it touches within `tol`, as Civil 3D's Add Fixed Line/Arc
/// does. Added at the end it is appended; at the start it is prepended and
/// every station moves along with the old geometry (design speeds included).
/// An element drawn towards the alignment is turned round so it runs on from
/// the joint. The drawn geometry is kept exactly: the line or arc is not
/// fitted or given tangents, so a non-tangent joint is reported in
/// [`AddedSegment::turn`] and the element is still added. Station equations
/// refuse the add, since prepending would move them.
pub fn add_segment(d: &AlignmentData, drawn: Segment, tol: f64) -> Result<AddedSegment> {
    if !d.sta_equations.is_empty() {
        return err(format!(
            "The alignment has {}; adding an element would move {}. Remove {} first",
            crate::format::plural(d.sta_equations.len(), "station equation"),
            crate::format::one_or(d.sta_equations.len(), "it", "them"),
            crate::format::one_or(d.sta_equations.len(), "it", "them")
        ));
    }
    // The element as built, and its true length (an arc's is not its chord).
    let built = match from_segments(std::slice::from_ref(&drawn)) {
        Ok(v) => v,
        // `from_segments` only refuses a segment with no length.
        Err(_) => return err(format!("The object is too short to add (at most {} mm)", tol * 1000.0)),
    };
    let Some(first) = built.first() else { return err("The object has no length to add") };
    let length = super::Element::new(first)?.length();
    if length <= tol {
        return err(format!("The object is too short to add (at most {} mm)", tol * 1000.0));
    }
    let Some(at_start) = touched_end(d, &drawn, tol)? else {
        let (gap, at_start) = nearest_gap(d, &drawn)?;
        return err(format!(
            "The object doesn't touch the alignment: its nearest end is {gap:.4} m from the alignment's {} (at most {} mm)",
            if at_start { "start" } else { "end" },
            tol * 1000.0
        ));
    };
    let (start, end) = ends(d)?;
    let reverse = if at_start { drawn.start.distance(start) <= tol } else { drawn.end.distance(end) <= tol };
    let drawn = if reverse { drawn.reversed() } else { drawn };
    let element = match from_segments(std::slice::from_ref(&drawn))?.into_iter().next() {
        Some(e) => e,
        None => return err("The object has no length to add"),
    };

    let mut coord_geom = d.coord_geom.clone();
    if at_start {
        coord_geom.insert(0, element);
    } else {
        coord_geom.push(element);
    }
    // Prepending moves every ground point along by the new element's length,
    // so the design speeds move with it; appending leaves them alone.
    let design_speeds: Vec<super::DesignSpeed> = if at_start {
        d.design_speeds.iter().map(|s| super::DesignSpeed { station: s.station + length, speed_kmh: s.speed_kmh }).collect()
    } else {
        d.design_speeds.clone()
    };
    let new = AlignmentData { length: None, start: None, coord_geom, design_speeds, ..d.clone() };
    let (turn, joint_station) = {
        let a = super::Alignment::new(&new)?;
        let n = a.elements.len();
        let (before, after) = if at_start { (0, 1) } else { (n - 2, n - 1) };
        let dir_before = direction(&a.elements[before], a.elements[before].length());
        let dir_after = direction(&a.elements[after], 0.0);
        let turn = ((dir_after - dir_before + PI).rem_euclid(TAU) - PI).to_degrees().abs();
        (turn, a.elements[after].sta_start())
    };
    Ok(AddedSegment { data: new, at_start, joint_station, turn })
}

#[cfg(test)]
mod count_cap_tests {
    use super::*;
    use crate::alignment::{Alignment, AlignmentData, TransitionKind};

    fn straight(len: f64) -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
        Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn same_geometry_of_a_huge_alignment_samples_a_capped_number_of_points() {
        // 2e11 samples before the cap: it never finished.
        let a = straight(1e12);
        assert!(same_geometry(&a, &a, 1e-6));
    }

    #[test]
    fn a_transition_over_a_huge_length_is_cut_into_a_capped_number_of_lines() {
        // 5e11 points before the cap: out of memory.
        let a = straight(1e12);
        let lines = transition(&a, 0.0, 1e12, 0.0, 5.0, TransitionKind::Linear).unwrap();
        assert!(lines.len() as f64 <= crate::alignment::MAX_STROKE_PIECES);
        assert!(lines.len() > 1000);
    }

    #[test]
    fn an_offset_spiral_a_billion_metres_long_is_cut_into_a_capped_number_of_lines() {
        let mut pi = Pi::new(Point::new(0.0, 2e9), Some(1e9));
        pi.spiral_in = 1e9;
        pi.spiral_out = 1e9;
        let pis = [Pi::new(Point::new(0.0, 0.0), None), pi, Pi::new(Point::new(2e9, 2e9), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert!(a.elements.iter().any(|e| e.type_name() == "Spiral"), "the test needs a spiral");
        // A step of metres over 1e9 m is 1e8 pieces before the cap.
        let out = offset(&a, 1.0).unwrap();
        assert!(out.len() as f64 <= 4.0 * crate::alignment::MAX_STROKE_PIECES);
    }
}
