// SPDX-License-Identifier: GPL-3.0-or-later
//! Grading from a feature line (Civil 3D's grading criteria): projection
//! lines leave one side of a feature line (open or closed) and end by one of
//! four targets:
//! - **surface**: at a cut or a fill slope (H:V) until they meet the ground
//!   (the daylight line), as `RD_PAD` grades; the ray march is
//!   [`crate::grading::daylight`];
//! - **distance**: a plan distance at a grade;
//! - **elevation**: at a slope until an absolute elevation;
//! - **relative elevation**: at a slope until the start elevation plus DZ.
//!
//! Corners, as Civil 3D grades them (and as [`crate::grading`] does for a
//! pad): at a **convex** corner (the graded side is the outside of the
//! turn) the projections **fan** out radially from the vertex, at most
//! `fan_angle` apart, so the slope is a cone there; at a **concave** corner
//! (the graded side is the inside of the turn) one projection runs along the
//! corner's **bisector** (a mitre), at the slope's rate scaled by the cosine
//! of half the turn so it stays on both side slopes, and the side
//! projections that would cross it are cut where they meet it. An open
//! line's ends project square to their segment.
//!
//! The grading's surface is a TIN through the feature line, the projection
//! ends and the bisectors, with every projection, the feature line and the
//! daylight line as breaklines. It covers the graded strip; a closed line
//! with `infill` also covers the area the grading encloses (Civil 3D's
//! infill), which is the inside of the feature line for a grading inward
//! and the feature line's own area for one outward.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::grading::{daylight, Criteria, Outcome, Projection, Ray, Side};
use crate::surface::{tin_volume, Tin, TinIndex, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH};
use crate::{err, Point, Result};

/// Which side of the feature line, looking along it, is graded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradeSide {
    Left,
    Right,
}

impl GradeSide {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "L" | "LEFT" => Some(Self::Left),
            "R" | "RIGHT" => Some(Self::Right),
            _ => None,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// How a projection ends (Civil 3D's grading criteria targets).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    /// To the ground surface at `cut` or `fill` slope (H:V).
    Surface { cut: f64, fill: f64 },
    /// A plan `distance` at `grade` (rise per metre; negative falls).
    Distance { distance: f64, grade: f64 },
    /// At `slope` (H:V) to the absolute `elevation`.
    Elevation { elevation: f64, slope: f64 },
    /// At `slope` (H:V) to the start elevation plus `dz`.
    Relative { dz: f64, slope: f64 },
}

impl Target {
    pub fn needs_surface(&self) -> bool {
        matches!(self, Target::Surface { .. })
    }

    fn check(&self) -> Result<()> {
        let pos = |x: f64| x.is_finite() && x > 0.0;
        let ok = match *self {
            Target::Surface { cut, fill } => pos(cut) && pos(fill),
            Target::Distance { distance, grade } => pos(distance) && grade.is_finite(),
            Target::Elevation { elevation, slope } => elevation.is_finite() && pos(slope),
            Target::Relative { dz, slope } => dz.is_finite() && pos(slope),
        };
        if !ok {
            return err("the grading criteria need slopes above 0, a distance above 0 and finite elevations");
        }
        Ok(())
    }

    /// `to surface at 2:1 cut, 3:1 fill`, `5 m at -2.00%`, …
    pub fn text(&self) -> String {
        match *self {
            Target::Surface { cut, fill } => format!("to surface at {cut}:1 cut, {fill}:1 fill"),
            Target::Distance { distance, grade } => format!("{distance} m at {:.2}%", grade * 100.0),
            Target::Elevation { elevation, slope } => format!("to elevation {elevation:.3} at {slope}:1"),
            Target::Relative { dz, slope } => format!("to {dz:+.3} m relative at {slope}:1"),
        }
    }
}

/// Everything a grading needs besides the line and the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub side: GradeSide,
    pub target: Target,
    /// Largest spacing of projections along a segment (m).
    pub step: f64,
    /// Plan distance after which a surface projection gives up (m).
    pub max_dist: f64,
    /// Largest angle between neighbouring rays of a corner fan (degrees).
    pub fan_angle: f64,
    /// Cover the area the grading encloses (closed lines).
    pub infill: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            side: GradeSide::Right,
            target: Target::Surface { cut: crate::grading::DEFAULT_SLOPE, fill: crate::grading::DEFAULT_SLOPE },
            step: crate::grading::DEFAULT_STEP,
            max_dist: crate::grading::DEFAULT_MAX_DIST,
            fan_angle: crate::grading::DEFAULT_FAN_ANGLE,
            infill: true,
        }
    }
}

impl Options {
    fn criteria(&self) -> Criteria {
        let (cut, fill) = match self.target {
            Target::Surface { cut, fill } => (cut, fill),
            _ => (1.0, 1.0),
        };
        Criteria { cut, fill, step: self.step, max_dist: self.max_dist, fan_angle: self.fan_angle }
    }
}

/// Plan unit normal `[n, e]` of a → b on `side`.
fn normal(a: [f64; 3], b: [f64; 3], side: GradeSide) -> [f64; 2] {
    let (dn, de) = (b[0] - a[0], b[1] - a[1]);
    let l = dn.hypot(de);
    // Right of (dn, de) is (n = -de, e = dn).
    let (rn, re) = (-de / l, dn / l);
    match side {
        GradeSide::Right => [rn, re],
        GradeSide::Left => [-rn, -re],
    }
}

/// The projection rays of a feature line's 3D points (a closed line not
/// repeating its first), in order along it; see the module notes for the
/// corners.
pub fn rays(points: &[[f64; 3]], closed: bool, o: &Options) -> Result<Vec<Ray>> {
    let c = o.criteria();
    if !(o.step.is_finite() && o.step > 0.0) || !(o.fan_angle.is_finite() && (1.0..=90.0).contains(&o.fan_angle)) {
        return err("the projection spacing must be above 0 and the fan angle 1° to 90°");
    }
    let n = points.len();
    if n < if closed { 3 } else { 2 } {
        return err("the feature line has too few points to grade");
    }
    let mut out = Vec::new();
    for i in 0..n {
        let here = points[i];
        let has_in = closed || i > 0;
        let has_out = closed || i + 1 < n;
        let ray = |dir: [f64; 2], rate: f64, inside: bool| Ray { start: here, dir, rate, vertex: Some(i), inside_corner: inside };
        if has_in && has_out {
            let (prev, next) = (points[(i + n - 1) % n], points[(i + 1) % n]);
            let (n_in, n_out) = (normal(prev, here, o.side), normal(here, next, o.side));
            let (ix, iy, ox, oy) = (here[1] - prev[1], here[0] - prev[0], next[1] - here[1], next[0] - here[0]);
            let turn = (ix * oy - iy * ox) / (ix.hypot(iy) * ox.hypot(oy));
            // A left turn puts the right side on its outside.
            let outside = if o.side == GradeSide::Right { turn } else { -turn };
            if outside > 1e-9 {
                let cross = n_in[1] * n_out[0] - n_in[0] * n_out[1];
                let dot = n_in[0] * n_out[0] + n_in[1] * n_out[1];
                let phi = cross.atan2(dot);
                let m = (phi.abs() / c.fan_angle.to_radians()).ceil().max(1.0) as usize;
                for j in 0..=m {
                    let a = phi * j as f64 / m as f64;
                    let (x, y) = (n_in[1] * a.cos() - n_in[0] * a.sin(), n_in[1] * a.sin() + n_in[0] * a.cos());
                    out.push(ray([y, x], 1.0, false));
                }
            } else if outside < -1e-9 {
                let (bn, be) = (n_in[0] + n_out[0], n_in[1] + n_out[1]);
                let l = bn.hypot(be);
                if l < 1e-9 {
                    return err(format!("the feature line folds back on itself at point {}", i + 1));
                }
                let b = [bn / l, be / l];
                out.push(ray(b, b[0] * n_in[0] + b[1] * n_in[1], true));
            } else {
                out.push(ray(n_out, 1.0, false));
            }
        } else if has_out {
            out.push(ray(normal(here, points[i + 1], o.side), 1.0, false));
        } else {
            out.push(ray(normal(points[i - 1], here, o.side), 1.0, false));
        }
        if has_out {
            let next = points[(i + 1) % n];
            let dir = normal(here, next, o.side);
            let len = (next[0] - here[0]).hypot(next[1] - here[1]);
            let parts = (len / o.step - 1e-9).ceil().max(1.0) as usize;
            const MAX_PARTS: usize = 100_000;
            if parts > MAX_PARTS {
                return err(format!("STEP={} is too small: it would make more than {MAX_PARTS} projection lines on one segment", o.step));
            }
            for k in 1..parts {
                let t = k as f64 / parts as f64;
                let start = [here[0] + t * (next[0] - here[0]), here[1] + t * (next[1] - here[1]), here[2] + t * (next[2] - here[2])];
                out.push(Ray { start, dir, rate: 1.0, vertex: None, inside_corner: false });
            }
        }
    }
    Ok(out)
}

/// One ray to its target. `ground` is used by the surface target only.
pub fn project(ray: &Ray, o: &Options, ground: &dyn Fn(Point) -> Option<f64>) -> Projection {
    let z0 = ray.start[2];
    let (plan, z) = match o.target {
        Target::Surface { .. } => return daylight(ray, &o.criteria(), ground),
        Target::Distance { distance, grade } => (distance, z0 + grade * distance),
        Target::Elevation { elevation, slope } => ((elevation - z0).abs() * slope, elevation),
        Target::Relative { dz, slope } => (dz.abs() * slope, z0 + dz),
    };
    // Square to a side the ray reaches the plan offset `plan` at that
    // distance; along a bisector it runs farther, by 1 / rate.
    let d = plan / ray.rate;
    let end = [ray.start[0] + d * ray.dir[0], ray.start[1] + d * ray.dir[1], z];
    Projection { ray: *ray, side: Some(if z >= z0 { Side::Cut } else { Side::Fill }), end, length: d, outcome: Outcome::Daylight }
}

/// Plan parameters where segments p0→p1 and q0→q1 cross, both in (0, 1].
fn crossing(p0: [f64; 3], p1: [f64; 3], q0: [f64; 3], q1: [f64; 3]) -> Option<(f64, f64)> {
    let (rx, ry, sx, sy) = (p1[1] - p0[1], p1[0] - p0[0], q1[1] - q0[1], q1[0] - q0[0]);
    let den = rx * sy - ry * sx;
    if den.abs() < 1e-12 {
        return None;
    }
    let (qx, qy) = (q0[1] - p0[1], q0[0] - p0[0]);
    let s = (qx * sy - qy * sx) / den;
    let t = (qx * ry - qy * rx) / den;
    (s > 1e-9 && s <= 1.0 + 1e-9 && t > 1e-9 && t <= 1.0 + 1e-9).then_some((s, t))
}

/// Every ray to its target, then the side projections that cross a
/// concave corner's bisector cut where they meet it.
pub fn grade(points: &[[f64; 3]], closed: bool, o: &Options, ground: &dyn Fn(Point) -> Option<f64>) -> Result<Vec<Projection>> {
    o.target.check()?;
    let mut out: Vec<Projection> = rays(points, closed, o)?.iter().map(|r| project(r, o, ground)).collect();
    let bisectors: Vec<usize> = (0..out.len()).filter(|&i| out[i].ray.inside_corner && out[i].length > 0.0).collect();
    for i in 0..out.len() {
        let p = out[i];
        if p.ray.inside_corner || p.length <= 0.0 {
            continue;
        }
        let mut cut: Option<f64> = None;
        for &b in &bisectors {
            let q = out[b];
            if p.ray.vertex.is_some() && p.ray.vertex == q.ray.vertex {
                continue;
            }
            if let Some((s, _)) = crossing(p.ray.start, p.end, q.ray.start, q.end) {
                cut = Some(cut.map_or(s, |c: f64| c.min(s)));
            }
        }
        if let Some(s) = cut {
            let z = p.ray.start[2] + s * (p.end[2] - p.ray.start[2]);
            let d = s * p.length;
            out[i].end = [p.ray.start[0] + d * p.ray.dir[0], p.ray.start[1] + d * p.ray.dir[1], z];
            out[i].length = d;
            out[i].outcome = Outcome::Trimmed;
        }
    }
    Ok(out)
}

/// A projection that didn't reach its target, for the warning markers.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub at: [f64; 3],
    pub text: String,
}

/// A graded feature line.
#[derive(Debug, Clone, PartialEq)]
pub struct Graded {
    pub tin: Tin,
    pub projections: Vec<Projection>,
    /// The feature line as graded (3D points; a closed one not repeating
    /// its first).
    pub footprint: Vec<[f64; 3]>,
    pub closed: bool,
    /// Daylight (target) line: the ends of the untrimmed projections.
    pub daylight: Vec<[f64; 3]>,
    /// The graded area's outline in plan, for the grading fill: the strip
    /// (feature line out, daylight back), or a closed grading's outer ring.
    pub outline: Vec<[f64; 3]>,
    pub warnings: Vec<Warning>,
}

fn inside(poly: &[[f64; 3]], n: f64, e: f64) -> bool {
    let mut c = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[0] > n) != (b[0] > n) && e < (b[1] - a[1]) * (n - a[0]) / (b[0] - a[0]) + a[1] {
            c = !c;
        }
        j = i;
    }
    c
}

/// Twice the signed plan area (x = e, y = n): positive counter-clockwise.
fn area2(v: &[[f64; 3]]) -> f64 {
    let o = v[0];
    (0..v.len())
        .map(|i| {
            let (a, b) = (v[i], v[(i + 1) % v.len()]);
            (a[1] - o[1]) * (b[0] - o[0]) - (b[1] - o[1]) * (a[0] - o[0])
        })
        .sum()
}

/// Whether a closed line's graded side is its outside.
pub fn outward(points: &[[f64; 3]], side: GradeSide) -> bool {
    (area2(points) > 0.0) == (side == GradeSide::Right)
}

/// Grade a feature line's 3D points and build the grading surface.
pub fn build(points: &[[f64; 3]], closed: bool, o: &Options, ground: &dyn Fn(Point) -> Option<f64>) -> Result<Graded> {
    let mut pts_in: Vec<[f64; 3]> = Vec::with_capacity(points.len());
    for p in points {
        if pts_in.last().is_none_or(|q: &[f64; 3]| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9) {
            pts_in.push(*p);
        }
    }
    if closed && pts_in.len() > 2 {
        let (a, b) = (pts_in[0], pts_in[pts_in.len() - 1]);
        if (a[0] - b[0]).hypot(a[1] - b[1]) <= 1e-9 {
            pts_in.pop();
        }
    }
    let projections = grade(&pts_in, closed, o, ground)?;
    let mut pts: Vec<(Point, f64)> = Vec::new();
    fn add(pts: &mut Vec<(Point, f64)>, p: [f64; 3]) -> usize {
        pts.push((Point::new(p[0], p[1]), p[2]));
        pts.len() - 1
    }
    let mut foot: Vec<usize> = Vec::new();
    let mut starts = Vec::with_capacity(projections.len());
    for p in &projections {
        let same = foot.last().is_some_and(|&k| {
            let (q, _) = pts[k];
            (q.n - p.ray.start[0]).hypot(q.e - p.ray.start[1]) < 1e-9
        });
        if !same {
            foot.push(add(&mut pts, p.ray.start));
        }
        starts.push(*foot.last().unwrap());
    }
    let foot_pts: Vec<[f64; 3]> = foot.iter().map(|&k| [pts[k].0.n, pts[k].0.e, pts[k].1]).collect();
    if closed {
        foot.push(foot[0]);
    }
    let ends: Vec<usize> = projections.iter().map(|p| add(&mut pts, p.end)).collect();
    let mut day: Vec<usize> = (0..projections.len()).filter(|&i| projections[i].outcome != Outcome::Trimmed).map(|i| ends[i]).collect();
    let daylight: Vec<[f64; 3]> = day.iter().map(|&k| [pts[k].0.n, pts[k].0.e, pts[k].1]).collect();
    if daylight.len() < 2 || (closed && daylight.len() < 3) {
        return err("the daylight line has too few points");
    }
    if closed {
        day.push(day[0]);
    }
    let mut lines: Vec<Vec<usize>> = vec![foot, day];
    for (i, p) in projections.iter().enumerate() {
        if p.length <= 0.0 {
            continue;
        }
        if !p.ray.inside_corner {
            lines.push(vec![starts[i], ends[i]]);
            continue;
        }
        let along = |q: &Projection| (q.end[0] - p.ray.start[0]) * p.ray.dir[0] + (q.end[1] - p.ray.start[1]) * p.ray.dir[1];
        let mut on: Vec<(f64, usize)> = projections
            .iter()
            .enumerate()
            .filter(|(j, q)| {
                q.outcome == Outcome::Trimmed && {
                    let (dn, de) = (q.end[0] - p.ray.start[0], q.end[1] - p.ray.start[1]);
                    (dn * p.ray.dir[1] - de * p.ray.dir[0]).abs() < 1e-6 && *j != i
                }
            })
            .map(|(j, q)| (along(q), ends[j]))
            .filter(|(d, _)| *d > 1e-9 && *d < p.length - 1e-9)
            .collect();
        on.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut line = vec![starts[i]];
        line.extend(on.into_iter().map(|(_, k)| k));
        line.push(ends[i]);
        lines.push(line);
    }
    let (mut tin, _) = Tin::build(&pts, &lines, DEFAULT_MAX_LENGTH * 1e6, DEFAULT_MAX_ANGLE).map_err(|e| {
        if e.0.contains("crosses") {
            crate::Error("the grading's projection lines cross each other (a corner or gap tighter than the grading is wide); this feature line can't be graded with these criteria".into())
        } else {
            e
        }
    })?;
    // Which triangles are the grading's: see the module notes.
    let outline: Vec<[f64; 3]> = if closed {
        if outward(&foot_pts, o.side) { daylight.clone() } else { foot_pts.clone() }
    } else {
        foot_pts.iter().copied().chain(daylight.iter().rev().copied()).collect()
    };
    let keep = |n: f64, e: f64| -> bool {
        if !closed {
            return inside(&outline, n, e);
        }
        let (in_foot, in_day) = (inside(&foot_pts, n, e), inside(&daylight, n, e));
        match (outward(&foot_pts, o.side), o.infill) {
            (true, true) => in_day,
            (true, false) => in_day && !in_foot,
            (false, true) => in_foot,
            (false, false) => in_foot && !in_day,
        }
    };
    let v = tin.vertices.clone();
    tin.triangles.retain(|t| {
        let [a, b, c] = t.map(|i| v[i as usize]);
        keep((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0)
    });
    if tin.triangles.is_empty() {
        return err("the grading has no area");
    }
    tin.compact();
    let warnings = projections
        .iter()
        .filter_map(|p| {
            let [n, e, _] = p.ray.start;
            let text = match p.outcome {
                Outcome::Daylight | Outcome::Trimmed => return None,
                Outcome::NoDaylight => format!("no daylight within {} m from N {n:.3} E {e:.3}", o.max_dist),
                Outcome::OffSurface => format!("runs off the surface {:.3} m from N {n:.3} E {e:.3}", p.length),
                Outcome::StartOffSurface => format!("the feature line at N {n:.3} E {e:.3} is off the surface"),
            };
            Some(Warning { at: p.end, text })
        })
        .collect();
    Ok(Graded { tin, projections, footprint: foot_pts, closed, daylight, outline, warnings })
}

/// [`build`] against a ground TIN (`None` for the targets that need none).
pub fn build_on(points: &[[f64; 3]], closed: bool, o: &Options, ground: Option<&Tin>) -> Result<Graded> {
    match ground {
        Some(t) => {
            let idx = TinIndex::new(t);
            build(points, closed, o, &|p| idx.elevation_at(p))
        }
        None if o.target.needs_surface() => err("grading to a surface needs the ground surface"),
        None => build(points, closed, o, &|_| None),
    }
}

/// Volumes against the ground (Civil 3D's TIN volume): cut, fill, area.
pub fn volumes(g: &Graded, ground: &Tin) -> (f64, f64, f64) {
    tin_volume(ground, &g.tin)
}

/// Civil 3D's cut and fill factors applied: (adjusted cut, adjusted fill,
/// net = adjusted fill − adjusted cut, fill positive).
pub fn adjusted(cut: f64, fill: f64, cut_factor: f64, fill_factor: f64) -> (f64, f64, f64) {
    let (c, f) = (cut * cut_factor, fill * fill_factor);
    (c, f, f - c)
}

/// The vertical move `dz` of the feature line at which the adjusted cut
/// equals the adjusted fill (Civil 3D's grading volume tools, balance).
/// `at(dz)` grades the line moved by `dz` and gives (cut, fill). Raising
/// adds fill and removes cut, so cut·cf − fill·ff falls as dz rises: the
/// root is bracketed from 0 (1 m, doubling, to ±`max_offset`) and found by
/// regula falsi to 0.1 mm. Returns (dz, cut, fill).
pub fn balance(at: &dyn Fn(f64) -> Result<(f64, f64)>, cut_factor: f64, fill_factor: f64, max_offset: f64) -> Result<(f64, f64, f64)> {
    if !(cut_factor.is_finite() && cut_factor > 0.0 && fill_factor.is_finite() && fill_factor > 0.0) {
        return err("the cut and fill factors must be above 0");
    }
    let f = |c: f64, fi: f64| c * cut_factor - fi * fill_factor;
    let (c0, f0) = at(0.0)?;
    if f(c0, f0).abs() <= 1e-9 * (c0 + f0).max(1.0) {
        return Ok((0.0, c0, f0));
    }
    let dir = if f(c0, f0) > 0.0 { 1.0 } else { -1.0 };
    let (mut lo, mut flo, mut step) = (0.0, f(c0, f0), 1.0f64);
    let (hi, fhi) = loop {
        let dz = dir * step.min(max_offset);
        let (c, fi) = at(dz)?;
        if f(c, fi) * f(c0, f0) <= 0.0 {
            break (dz, f(c, fi));
        }
        if step >= max_offset {
            return err(format!("no balance within ±{max_offset} m (adjusted cut − adjusted fill keeps its sign)"));
        }
        (lo, flo) = (dz, f(c, fi));
        step *= 2.0;
    };
    // Regula falsi, Illinois variant (the volumes are nearly linear in dz,
    // so a few gradings do; plain bisection took ~17, over 10 s on a 200k
    // point LAS surface), bisecting whenever the step leaves the bracket.
    let (mut a, mut fa, mut b, mut fb) = (lo, flo, hi, fhi);
    let mut kept = 0i8;
    let mut last = None;
    for _ in 0..80 {
        if (b - a).abs() < 1e-4 {
            break;
        }
        let mut m = (a * fb - b * fa) / (fb - fa);
        if !m.is_finite() || m <= a.min(b) || m >= a.max(b) {
            m = 0.5 * (a + b);
        }
        let (c, fi) = at(m)?;
        let fm = f(c, fi);
        last = Some((m, c, fi));
        if fm.abs() <= 1e-7 * (c + fi).max(1.0) {
            break;
        }
        if fm.signum() == fa.signum() {
            (a, fa) = (m, fm);
            if kept == -1 {
                fb /= 2.0;
            }
            kept = -1;
        } else {
            (b, fb) = (m, fm);
            if kept == 1 {
                fa /= 2.0;
            }
            kept = 1;
        }
    }
    match last {
        Some(r) => Ok(r),
        None => {
            let dz = 0.5 * (a + b);
            let (c, fi) = at(dz)?;
            Ok((dz, c, fi))
        }
    }
}

// ── The saved grading ───────────────────────────────────────────────────

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

/// A feature-line grading as the project keeps it
/// (`featgradings/<name>.json`). Its surface has its name
/// (`Definition::Grading`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatGrading {
    pub name: String,
    #[serde(rename = "featureLine")]
    pub feature_line: String,
    pub side: GradeSide,
    pub target: Target,
    /// The ground: the target of a surface grading, and what volumes are
    /// measured against (optional for the other targets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    pub step: f64,
    #[serde(rename = "maxDist")]
    pub max_dist: f64,
    #[serde(default = "yes")]
    pub infill: bool,
    #[serde(default = "one")]
    pub cut_factor: f64,
    #[serde(default = "one")]
    pub fill_factor: f64,
}

impl FeatGrading {
    pub fn options(&self) -> Options {
        Options { side: self.side, target: self.target, step: self.step, max_dist: self.max_dist, fan_angle: crate::grading::DEFAULT_FAN_ANGLE, infill: self.infill }
    }
}

pub fn root(dir: &Path) -> PathBuf {
    dir.join("featgradings")
}

pub fn path(dir: &Path, name: &str) -> PathBuf {
    root(dir).join(format!("{}.json", crate::names::file_stem(name)))
}

/// Every feature-line grading, by name.
pub fn all(dir: &Path) -> Vec<FeatGrading> {
    crate::names::sorted_paths(&root(dir))
        .into_iter()
        .filter(|f| f.extension().is_some_and(|e| e == "json"))
        .filter_map(|f| std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()))
        .collect()
}

pub fn find(dir: &Path, name: &str) -> std::result::Result<FeatGrading, String> {
    let mut list = all(dir);
    let names: Vec<&str> = list.iter().map(|g| g.name.as_str()).collect();
    match crate::names::find_named(&names, name.trim()) {
        Some(i) => Ok(list.swap_remove(i)),
        None if list.is_empty() => Err(format!("No feature-line grading named '{}' (make one with RD_FEATGRADE)", name.trim())),
        None => Err(format!("No feature-line grading named '{}' (gradings: {})", name.trim(), names.join(", "))),
    }
}

pub fn save(dir: &Path, g: &FeatGrading) -> std::result::Result<(), String> {
    g.target.check().map_err(|e| e.to_string())?;
    crate::names::check_file_free(&path(dir, &g.name), &g.name, "grading")?;
    crate::project::write_json(&path(dir, &g.name), g)
}

/// Delete a grading record (its surface is the caller's).
pub fn delete(dir: &Path, name: &str) -> std::result::Result<(), String> {
    let from = path(dir, name);
    let bin = root(dir).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    crate::history::rename(&from, bin.join(format!("{}.json", crate::names::file_stem(name)))).map_err(|e| format!("Cannot move {}: {e}", from.display()))
}

#[cfg(test)]
#[path = "featgrade_tests.rs"]
mod tests;
