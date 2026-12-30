// SPDX-License-Identifier: LGPL-2.1-or-later
//! Rebuild an alignment as tangent geometry: keep the long straight lines as
//! references, intersect them for PIs, and replace the curves between them
//! with clean tangent curves. Civil-OCS code (not ported from Road).
//!
//! This is the engine behind the "Rebuild as Tangent" option offered for an
//! alignment that does not round-trip through its PI table (#1140/#1143).
//! The rules, in the order the user set them:
//!
//! 1. **Long lines are references.** Only lines at least
//!    [`REFERENCE_LINE_MIN`] long are kept; shorter lines are leftover
//!    fragments and are dropped from the rebuilt chain. Consecutive lines form
//!    one reference stretch: the longest line's infinite line fixes the
//!    direction, and the stretch's first and last ends fix its extent. A
//!    stretch splits where two reference lines turn by at least
//!    [`MIN_CORNER_ANGLE`]: those are two tangents with a real corner between
//!    them, not fragments of one tangent. Shorter lines between them are
//!    ignored by the comparison and stay with the stretch before the split.
//! 2. **Intersect the references for PIs.** Each pair of neighbouring
//!    references meets at a PI (or is parallel: a lane shift).
//! 3. **One clean curve per PI**, of the dominant imported curve's radius,
//!    snapped by [`RADIUS_SNAP_STEP`] / [`RADIUS_SNAP_TOL`].
//! 4. **Back-to-back curves** (two or more curves in one corner) are a
//!    per-corner choice: [`BackToBack::TwoCurves`] keeps every curve, with
//!    its radius snapped, made tangent to the neighbours and to each other
//!    (the default); [`BackToBack::OneCurve`] collapses the run to one
//!    curve. A corner with a single curve is always one curve.
//! 5. **Drop leftover short lines.** If the new tangents eat a reference line
//!    down to less than [`MIN_TANGENT_LINE`], the line is dropped and the
//!    corners on either side become one back-to-back corner.
//!
//! A corner whose reference lines are parallel (below
//! [`MIN_CORNER_ANGLE`]) has no PI: one circular curve cannot join two
//! parallel tangents, so [`BackToBack::OneCurve`] cannot build there. It is
//! an S-shaped lane shift, rebuilt by keeping its two curves and solving the
//! deflection that makes them tangent to the references and to each other.
//!
//! The report gives, for every corner, its imported radii, the radii each
//! rule gives, and the largest shift for both choices, so a preview can show
//! the switch per corner. Shifts are the largest distance between the
//! imported corner's elements and the rebuilt one's, sampled both ways.

use std::f64::consts::{FRAC_PI_2, PI};

use super::data::{AlignmentData, CurveData, ElementData, LineData, Rotation};
use super::{Alignment, Element};
use crate::{err, Point, Result};

/// A line at least this long (m) is a reference tangent. Shorter lines are
/// leftover fragments and are dropped.
pub const REFERENCE_LINE_MIN: f64 = 4.0;

/// A tangent line left between two rebuilt corners shorter than this (m) is
/// dropped: the corners become one back-to-back corner.
pub const MIN_TANGENT_LINE: f64 = 0.5;

/// Reference lines meeting at less than this angle are parallel for the
/// rebuild (a lane shift, with no PI). The 11th Avenue lane shifts are under
/// 2.5° and its real corners are near 90°; a 5° turn is still better served by
/// keeping its curves than by collapsing them to one.
pub const MIN_CORNER_ANGLE: f64 = 5.0 * PI / 180.0;

/// Radii snap to a multiple of this step (m) when within [`RADIUS_SNAP_TOL`].
pub const RADIUS_SNAP_STEP: f64 = 1.0;

/// How close (m) to a multiple of [`RADIUS_SNAP_STEP`] a radius must be to
/// snap to it; farther values are kept as they are.
pub const RADIUS_SNAP_TOL: f64 = 0.25;

/// Chord sagitta (m) used to sample the old and new corner geometry for the
/// shift figures.
pub const SHIFT_SAGITTA: f64 = 0.05;

/// How to rebuild a corner whose imported run has more than one curve
/// (back-to-back curves).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackToBack {
    /// Replace the run with one curve, of the dominant (largest-turn) old
    /// curve's snapped radius. Not available where the references are
    /// parallel.
    OneCurve,
    /// Keep every curve in the run, radii snapped, made tangent to the
    /// references and to each other.
    #[default]
    TwoCurves,
}

/// The rule a corner gets when nothing was asked for: back-to-back curves
/// (two or more in the run) are kept, made tangent to each other; a corner
/// with one curve, or none, is rebuilt as before.
fn default_choice(corner: &Corner) -> BackToBack {
    if corner.run.iter().filter(|p| p.turn.is_some()).count() > 1 {
        BackToBack::TwoCurves
    } else {
        BackToBack::OneCurve
    }
}

/// One corner of the rebuilt alignment.
#[derive(Debug, Clone, PartialEq)]
pub struct CornerReport {
    /// 0-based corner index in station order. `choices` is indexed by this,
    /// not by the report's sorted position.
    pub index: usize,
    /// Imported curve radii at this corner, in station order.
    pub old_radii: Vec<f64>,
    /// The radii the one-curve rule gives (one value, or none for an angle
    /// point), when that rule can build here.
    pub one_curve_radii: Option<Vec<f64>>,
    /// The radii the kept-curves rule gives (one per imported curve), when
    /// that rule can build here.
    pub kept_curve_radii: Option<Vec<f64>>,
    /// The rule this rebuild used. It differs from the requested rule where
    /// that one cannot build (a parallel corner cannot be one curve).
    pub choice: BackToBack,
    /// Largest shift (m) between the imported corner and the rebuilt one for
    /// each choice; `None` where that choice cannot build here.
    pub shift_one_curve: Option<f64>,
    pub shift_kept_curves: Option<f64>,
    /// The shift for the rule used.
    pub shift: f64,
    /// Why the requested rule was not used, when it wasn't.
    pub note: Option<String>,
}

/// A rebuilt alignment and its per-corner report.
#[derive(Debug, Clone, PartialEq)]
pub struct TangentRebuild {
    pub data: AlignmentData,
    pub corners: Vec<CornerReport>,
    /// Largest `CornerReport::shift` over the alignment.
    pub largest_shift: f64,
}

/// Rebuild `data` as tangent geometry. `choices` is indexed by corner in
/// station order; corners past its end keep their back-to-back curves and
/// rebuild a single-curve corner as one curve (a parallel corner always
/// keeps its curves). The report is
/// sorted by the used rule's shift, largest first, as the preview shows it;
/// `CornerReport::index` keeps the station order.
///
/// The returned [`AlignmentData`] keeps the name, description, start station
/// and kind, and nothing else: length, station equations and design speeds
/// describe the old geometry.
pub fn rebuild_as_tangent(data: &AlignmentData, choices: &[BackToBack]) -> Result<TangentRebuild> {
    let alignment = Alignment::new(data)?;
    let pieces = describe(&alignment, &data.coord_geom)?;
    let groups = group(&pieces);
    let refs = references(&pieces, &groups);
    if refs.is_empty() {
        return err("The alignment has no long lines to rebuild from");
    }
    if refs.len() < 2 {
        return err("The alignment has no tangent corner to rebuild");
    }
    let leading_end = refs[0].group.range.start;
    let trailing_start = refs.last().expect("checked above").group.range.end;
    let mut corners = corners(&pieces, &refs);
    merge_short_lines(&mut corners)?;

    let mut reports = Vec::with_capacity(corners.len());
    let mut geometry = Vec::new();
    let mut previous_exit: Option<Point> = None;
    // The imported fragments before the first and after the last reference
    // line have no PI; they are kept as they are when the rebuilt chain can
    // reach them.
    let (mut lead_in, mut tail_out) = (false, false);
    for (i, corner) in corners.iter().enumerate() {
        let (one, kept) = (variant(corner, false)?, variant(corner, true)?);
        let requested = choices.get(i).copied().unwrap_or_else(|| default_choice(corner));
        let (used, chosen, note) = match requested {
            BackToBack::OneCurve => match one {
                Some(ref v) => (BackToBack::OneCurve, v, None),
                None => (
                    BackToBack::TwoCurves,
                    kept.as_ref().ok_or_else(|| crate::Error(format!("Corner {} cannot be rebuilt: it has no reference PI and its curves are not an S", i + 1)))?,
                    Some("parallel tangents: one curve cannot join them; kept the curves".to_owned()),
                ),
            },
            BackToBack::TwoCurves => match kept {
                Some(ref v) => (BackToBack::TwoCurves, v, None),
                None => (
                    BackToBack::OneCurve,
                    one.as_ref().ok_or_else(|| crate::Error(format!("Corner {} cannot be rebuilt", i + 1)))?,
                    Some("the kept curves cannot be fitted; rebuilt as one curve".to_owned()),
                ),
            },
        };
        let shift_one = one.as_ref().map(|v| shift(&corner.run, &v.elements, v.entry));
        let shift_kept = kept.as_ref().map(|v| shift(&corner.run, &v.elements, v.entry));
        let shift = if used == BackToBack::OneCurve { shift_one } else { shift_kept }.expect("the used rule has a shift");

        match previous_exit {
            None => {
                if corner.a.along(chosen.entry) >= MIN_TANGENT_LINE {
                    geometry.push(line(corner.a.start, chosen.entry));
                    lead_in = true;
                }
            }
            Some(from) => {
                if from.distance(chosen.entry) > 1e-9 {
                    geometry.push(line(from, chosen.entry));
                }
            }
        }
        geometry.extend(chosen.elements.iter().cloned());
        previous_exit = Some(chosen.exit);
        if i + 1 == corners.len() && corner.b.along(corner.b.end) - corner.b.along(chosen.exit) >= MIN_TANGENT_LINE {
            geometry.push(line(chosen.exit, corner.b.end));
            tail_out = true;
        }
        reports.push(CornerReport {
            index: i,
            old_radii: corner.run.iter().filter_map(|p| p.turn.map(|_| p.radius)).collect(),
            one_curve_radii: one.as_ref().map(|v| v.radii.clone()),
            kept_curve_radii: kept.as_ref().map(|v| v.radii.clone()),
            choice: used,
            shift_one_curve: shift_one,
            shift_kept_curves: shift_kept,
            shift,
            note,
        });
    }

    if lead_in && leading_end > 0 {
        let mut head: Vec<ElementData> = pieces[..leading_end].iter().map(|p| p.data.clone()).collect();
        head.append(&mut geometry);
        geometry = head;
    }
    if tail_out && trailing_start < pieces.len() {
        geometry.extend(pieces[trailing_start..].iter().map(|p| p.data.clone()));
    }
    let largest_shift = reports.iter().map(|r| r.shift).fold(0.0, f64::max);
    reports.sort_by(|x, y| y.shift.total_cmp(&x.shift));
    let out = AlignmentData {
        name: data.name.clone(),
        desc: data.desc.clone(),
        sta_start: data.sta_start,
        kind: data.kind,
        coord_geom: geometry,
        ..Default::default()
    };
    // The rebuilt chain must build; this also checks its stations.
    Alignment::new(&out)?;
    Ok(TangentRebuild { data: out, corners: reports, largest_shift })
}

/// One element of the imported chain, with what the rebuild needs.
#[derive(Debug, Clone)]
struct Piece {
    /// The element as imported (kept verbatim outside the rebuilt corners).
    data: ElementData,
    element: Element,
    dir_start: f64,
    /// Signed turn of a curve in the (N, E) frame (positive is `Cw`);
    /// `None` for a line.
    turn: Option<f64>,
    radius: f64,
}

/// A maximal run of lines or of curves in the imported chain.
#[derive(Debug, Clone)]
struct Group {
    line: bool,
    range: std::ops::Range<usize>,
}

/// A reference tangent: one line stretch's longest line, extended to the
/// stretch's first and last ends.
#[derive(Debug, Clone)]
struct Ref {
    /// Foot of the stretch's first end on the reference line.
    start: Point,
    /// Foot of the stretch's last end on the reference line.
    end: Point,
    /// A point on the infinite line (the longest line's start).
    origin: Point,
    dir: f64,
    /// The whole line stretch, as imported (kept for a dropped line).
    pieces: Vec<Piece>,
}

impl Ref {
    /// Distance along the reference from `start` to the foot of `p`.
    fn along(&self, p: Point) -> f64 {
        (p.n - self.start.n) * self.dir.cos() + (p.e - self.start.e) * self.dir.sin()
    }

    /// Foot of `p` on the infinite reference line.
    fn project(&self, p: Point) -> Point {
        let d = (p.n - self.origin.n) * self.dir.cos() + (p.e - self.origin.e) * self.dir.sin();
        self.origin.polar(self.dir, d)
    }
}

/// A corner: the imported elements between two reference lines.
#[derive(Debug, Clone)]
struct Corner {
    a: Ref,
    b: Ref,
    run: Vec<Piece>,
}

impl Corner {
    /// The reference lines' signed angle, positive in the (N, E) frame.
    fn theta(&self) -> f64 {
        wrap(self.b.dir - self.a.dir)
    }

    fn parallel(&self) -> bool {
        self.theta().abs() < MIN_CORNER_ANGLE
    }
}

/// What building one rule at one corner gives.
#[derive(Debug, Clone)]
struct Variant {
    elements: Vec<ElementData>,
    entry: Point,
    exit: Point,
    radii: Vec<f64>,
}

fn describe(alignment: &Alignment, imported: &[ElementData]) -> Result<Vec<Piece>> {
    let mut out = Vec::with_capacity(alignment.elements.len());
    for (i, e) in alignment.elements.iter().enumerate() {
        match e {
            Element::Line(l) => {
                let dir = l.start.angle_to(l.end);
                out.push(Piece { data: imported[i].clone(), element: e.clone(), dir_start: dir, turn: None, radius: 0.0 });
            }
            Element::Curve(c) => {
                let sign = match c.rotation {
                    Rotation::Cw => 1.0,
                    Rotation::Ccw => -1.0,
                };
                out.push(Piece {
                    data: imported[i].clone(),
                    element: e.clone(),
                    dir_start: c.dir_start,
                    turn: Some(sign * c.delta),
                    radius: c.radius,
                });
            }
            Element::Spiral(_) => {
                return err(format!("Element {} is a spiral: a tangent rebuild does not support spirals yet", i + 1));
            }
        }
    }
    Ok(out)
}

fn group(pieces: &[Piece]) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    // Direction of the last reference-length line in the current line stretch.
    // A turn from it of at least MIN_CORNER_ANGLE starts a new stretch: that
    // is a real corner between two tangents, not two fragments of one. Short
    // lines do not update it, so the fragments between two reference lines
    // don't hide the turn.
    let mut last_reference_dir: Option<f64> = None;
    for (i, p) in pieces.iter().enumerate() {
        let line = p.turn.is_none();
        if !line {
            last_reference_dir = None;
        } else {
            let is_reference = p.element.length() >= REFERENCE_LINE_MIN;
            let turn = last_reference_dir
                .is_some_and(|prev| is_reference && wrap(p.dir_start - prev).abs() >= MIN_CORNER_ANGLE);
            if is_reference {
                last_reference_dir = Some(p.dir_start);
            }
            if turn {
                if let Some(g) = groups.last_mut() {
                    g.range.end = i;
                }
                groups.push(Group { line: true, range: i..i + 1 });
                continue;
            }
        }
        match groups.last_mut() {
            Some(g) if g.line == line => g.range.end = i + 1,
            _ => groups.push(Group { line, range: i..i + 1 }),
        }
    }
    groups
}

/// One line stretch kept as a reference, with the pieces it spans.
struct RefSpan {
    group: Group,
    line: Ref,
}

/// The reference line of each line stretch long enough to keep, in order.
/// Its extent runs from the stretch's first line start to its last line end,
/// the points where the imported fragments before and after it connect.
fn references(pieces: &[Piece], groups: &[Group]) -> Vec<RefSpan> {
    let mut out = Vec::new();
    for g in groups.iter().filter(|g| g.line) {
        let stretch = &pieces[g.range.clone()];
        let Some(longest) = stretch.iter().max_by(|x, y| x.element.length().total_cmp(&y.element.length())) else {
            continue;
        };
        if longest.element.length() < REFERENCE_LINE_MIN {
            continue;
        }
        let dir = longest.dir_start;
        let origin = longest.element.start();
        let r = Ref { start: origin, end: origin, origin, dir, pieces: stretch.to_vec() };
        let first = stretch.first().expect("a line stretch has lines").element.start();
        let last = stretch.last().expect("a line stretch has lines").element.end();
        out.push(RefSpan {
            group: g.clone(),
            line: Ref { start: first, end: last, ..r },
        });
    }
    out
}

fn corners(pieces: &[Piece], refs: &[RefSpan]) -> Vec<Corner> {
    let mut out = Vec::new();
    for pair in refs.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        out.push(Corner {
            a: a.line.clone(),
            b: b.line.clone(),
            run: pieces[a.group.range.end..b.group.range.start].to_vec(),
        });
    }
    out
}

fn line(start: Point, end: Point) -> ElementData {
    ElementData::Line(LineData {
        name: None,
        desc: None,
        sta_start: None,
        start,
        end,
        length: None,
        dir: None,
    })
}

fn curve(start: Point, center: Point, end: Point, rot: Rotation) -> ElementData {
    ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot,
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
    })
}

/// Normalise an angle to [-π, π].
fn wrap(mut a: f64) -> f64 {
    while a > PI {
        a -= 2.0 * PI;
    }
    while a < -PI {
        a += 2.0 * PI;
    }
    a
}

/// A circular arc starting at `start` heading `dir`, turning `turn` radians
/// in the (N, E) frame (positive adds to the frame angle, `Cw`).
fn arc(start: Point, dir: f64, radius: f64, turn: f64) -> ElementData {
    let (rot, sign) = if turn > 0.0 { (Rotation::Cw, 1.0) } else { (Rotation::Ccw, -1.0) };
    let center = start.polar(dir + sign * FRAC_PI_2, radius);
    let (s, c) = turn.sin_cos();
    let v = Point::new(start.n - center.n, start.e - center.e);
    let end = Point::new(center.n + v.n * c - v.e * s, center.e + v.n * s + v.e * c);
    curve(start, center, end, rot)
}

/// Where the line through `p1` along `a1` meets the line through `p2` along
/// `a2`.
fn intersect(p1: Point, a1: f64, p2: Point, a2: f64) -> Option<Point> {
    let (c1, s1, c2, s2) = (a1.cos(), a1.sin(), a2.cos(), a2.sin());
    let denom = c1 * s2 - s1 * c2;
    if denom.abs() < 1e-10 {
        return None;
    }
    let k = ((p2.n - p1.n) * s2 - (p2.e - p1.e) * c2) / denom;
    Some(Point::new(p1.n + k * c1, p1.e + k * s1))
}

/// `cross(u, v)` in the (N, E) plane.
fn cross(u: (f64, f64), v: (f64, f64)) -> f64 {
    u.0 * v.1 - u.1 * v.0
}

fn snap_radius(radius: f64) -> f64 {
    let nearest = (radius / RADIUS_SNAP_STEP).round() * RADIUS_SNAP_STEP;
    if nearest > 0.0 && (radius - nearest).abs() <= RADIUS_SNAP_TOL {
        nearest
    } else {
        radius
    }
}

fn dominant_radius(run: &[Piece]) -> Option<f64> {
    run.iter()
        .filter_map(|p| p.turn.map(|t| (t.abs(), p.radius)))
        .max_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, r)| snap_radius(r))
}

/// Build one corner with one rule. `Ok(None)` means the rule cannot build
/// this corner (parallel references for one curve, or no S solution).
fn variant(corner: &Corner, keep_curves: bool) -> Result<Option<Variant>> {
    let curves: Vec<(f64, f64)> = corner.run.iter().filter_map(|p| p.turn.map(|t| (p.radius, t))).collect();
    if !keep_curves {
        if corner.parallel() {
            return Ok(None);
        }
        let pi = intersect(corner.a.origin, corner.a.dir, corner.b.origin, corner.b.dir)
            .ok_or_else(|| crate::Error("The reference lines do not meet".into()))?;
        let theta = corner.theta();
        if theta.abs() >= PI - 1e-9 {
            return err("A corner that folds back 180° has no single curve");
        }
        return Ok(Some(match dominant_radius(&corner.run) {
            None => Variant { elements: Vec::new(), entry: pi, exit: pi, radii: Vec::new() },
            Some(radius) => {
                let t = radius * (theta.abs() / 2.0).tan();
                let entry = pi.polar(corner.a.dir + PI, t);
                let elements = vec![arc(entry, corner.a.dir, radius, theta)];
                let exit = curve_end(&elements[0]);
                Variant { elements, entry, exit, radii: vec![radius] }
            }
        }));
    }
    if curves.is_empty() {
        return variant(corner, false);
    }
    let radii: Vec<f64> = curves.iter().map(|&(r, _)| snap_radius(r)).collect();
    if corner.parallel() {
        return Ok(two_curve_shift(corner, &curves, &radii));
    }
    let theta = corner.theta();
    let sum: f64 = curves.iter().map(|&(_, t)| t).sum();
    if sum.abs() < MIN_CORNER_ANGLE {
        return Ok(None);
    }
    let k = theta / sum;
    let turns: Vec<f64> = curves.iter().map(|&(_, t)| t * k).collect();
    if turns.iter().any(|t| t.abs() >= PI - 1e-9) {
        return Ok(None);
    }
    let start = corner.a.project(corner.run.first().expect("a corner has imported geometry").element.start());
    Ok(Some(chain_slid(corner, start, &radii, &turns)))
}

/// End point of a built curve element.
fn curve_end(e: &ElementData) -> Point {
    match e {
        ElementData::Curve(c) => c.end,
        ElementData::Line(l) => l.end,
        ElementData::Spiral(s) => s.end,
    }
}

/// Keep the run's curves at their snapped radii, turning them so they end
/// tangent to the second reference; the whole chain then slides along the
/// first reference until its exit lies on the second.
fn chain_slid(corner: &Corner, start: Point, radii: &[f64], turns: &[f64]) -> Variant {
    let mut elements = Vec::with_capacity(radii.len());
    let mut pos = start;
    let mut dir = corner.a.dir;
    for (&r, &t) in radii.iter().zip(turns) {
        let e = arc(pos, dir, r, t);
        pos = curve_end(&e);
        dir += t;
        elements.push(e);
    }
    // Slide along the first reference so the exit point lies on the second.
    let (dn, de) = (corner.b.dir.cos(), corner.b.dir.sin());
    let delta = cross((dn, de), (pos.n - corner.b.origin.n, pos.e - corner.b.origin.e));
    let denom = cross((dn, de), (corner.a.dir.cos(), corner.a.dir.sin()));
    let slide = if denom.abs() < 1e-12 { 0.0 } else { -delta / denom };
    let delta = Point::new(slide * corner.a.dir.cos(), slide * corner.a.dir.sin());
    let entry = translate_point(start, delta);
    translate(&mut elements, delta);
    let exit = translate_point(pos, delta);
    Variant { elements, entry, exit, radii: radii.to_vec() }
}

fn translate_point(p: Point, d: Point) -> Point {
    Point::new(p.n + d.n, p.e + d.e)
}

fn translate(elements: &mut [ElementData], d: Point) {
    for e in elements {
        match e {
            ElementData::Line(l) => {
                l.start = translate_point(l.start, d);
                l.end = translate_point(l.end, d);
            }
            ElementData::Curve(c) => {
                c.start = translate_point(c.start, d);
                c.center = translate_point(c.center, d);
                c.end = translate_point(c.end, d);
            }
            ElementData::Spiral(s) => {
                s.start = translate_point(s.start, d);
                s.pi = translate_point(s.pi, d);
                s.end = translate_point(s.end, d);
            }
        }
    }
}

/// The two-curve S at a parallel corner: keep both radii, solve the equal and
/// opposite deflection that shifts the chain by the references' offset.
fn two_curve_shift(corner: &Corner, curves: &[(f64, f64)], radii: &[f64]) -> Option<Variant> {
    if curves.len() != 2 || radii.len() != 2 {
        return None;
    }
    let (r1, r2) = (radii[0], radii[1]);
    let offset = cross(
        (corner.a.dir.cos(), corner.a.dir.sin()),
        (corner.b.start.n - corner.a.start.n, corner.b.start.e - corner.a.start.e),
    );
    let ratio = offset.abs() / (r1 + r2);
    if !(0.0..=2.0).contains(&ratio) {
        return None;
    }
    let d = (1.0 - ratio).acos();
    let sign = if offset >= 0.0 { 1.0 } else { -1.0 };
    let turns = [sign * d, -sign * d];
    let start = corner.a.project(corner.run.first()?.element.start());
    let mut elements = Vec::with_capacity(2);
    let mut pos = start;
    let mut dir = corner.a.dir;
    for (&r, &t) in radii.iter().zip(&turns) {
        let e = arc(pos, dir, r, t);
        pos = curve_end(&e);
        dir += t;
        elements.push(e);
    }
    Some(Variant { elements, entry: start, exit: pos, radii: radii.to_vec() })
}

/// Merge corners until every reference line left between two of them is at
/// least [`MIN_TANGENT_LINE`] long, using the longer of the two rules'
/// tangents so either choice fits.
fn merge_short_lines(corners: &mut Vec<Corner>) -> Result<()> {
    loop {
        let built: Vec<(Option<Variant>, Option<Variant>)> =
            corners.iter().map(|c| Ok((variant(c, false)?, variant(c, true)?))).collect::<Result<_>>()?;
        let mut merge_at = None;
        for i in 0..corners.len().saturating_sub(1) {
            let exit = worst_exit(&built[i], &corners[i].b)?;
            let entry = worst_entry(&built[i + 1], &corners[i].b)?;
            if entry - exit < MIN_TANGENT_LINE {
                merge_at = Some(i);
                break;
            }
        }
        let Some(i) = merge_at else { return Ok(()) };
        let merged = Corner {
            a: corners[i].a.clone(),
            b: corners[i + 1].b.clone(),
            run: [corners[i].run.clone(), corners[i].b.pieces.clone(), corners[i + 1].run.clone()].concat(),
        };
        corners.splice(i..=i + 1, [merged]);
        if corners.len() == 1 {
            return Ok(());
        }
    }
}

/// The latest exit on `r` over the rules that build.
fn worst_exit(built: &(Option<Variant>, Option<Variant>), r: &Ref) -> Result<f64> {
    built
        .0
        .as_ref()
        .into_iter()
        .chain(built.1.as_ref())
        .map(|v| r.along(v.exit))
        .reduce(f64::max)
        .ok_or_else(|| crate::Error("A corner cannot be rebuilt with either rule".into()))
}

/// The earliest entry on `r` over the rules that build.
fn worst_entry(built: &(Option<Variant>, Option<Variant>), r: &Ref) -> Result<f64> {
    built
        .0
        .as_ref()
        .into_iter()
        .chain(built.1.as_ref())
        .map(|v| r.along(v.entry))
        .reduce(f64::min)
        .ok_or_else(|| crate::Error("A corner cannot be rebuilt with either rule".into()))
}

/// The largest distance between the imported run and the rebuilt elements,
/// sampled both ways. An angle point has no rebuilt elements: the vertex is
/// the rebuilt geometry.
fn shift(run: &[Piece], built: &[ElementData], vertex: Point) -> f64 {
    let old: Vec<Point> = run.iter().flat_map(|p| p.element.stroke(SHIFT_SAGITTA)).collect();
    let mut new: Vec<Point> =
        built.iter().filter_map(|e| Element::new(e).ok()).flat_map(|e| e.stroke(SHIFT_SAGITTA)).collect();
    if new.is_empty() {
        new.push(vertex);
    }
    if old.is_empty() {
        return 0.0;
    }
    let one_way = |from: &[Point], to: &[Point]| {
        from.iter().map(|p| to.iter().map(|q| p.distance(*q)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max)
    };
    one_way(&old, &new).max(one_way(&new, &old))
}
