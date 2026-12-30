// SPDX-License-Identifier: LGPL-2.1-or-later
//! Grading from a feature line to a surface (Road's Create Pad, done the
//! Civil 3D way): projection lines leave a closed footprint outward at a cut
//! or fill slope until they meet the ground (the daylight line).
//!
//! The idea comes from Road `freecad/road/guitools/gui_geoline.py`
//! (CreatePad, © Hakan Seven), but Road leaves the geometry to FreeCAD
//! (`makeOffset2D`, `Mesh.section`) at a fixed 1:1 slope, so nothing here is
//! a port of its code. Following Civil 3D's grade-to-surface criteria:
//! - separate cut and fill slopes, as H:V ratios (default 2:1 both);
//! - the footprint may slope: every vertex keeps its own elevation;
//! - projections every `step` along each side, square to it;
//! - a radial fan at each outside corner (rounded, like Road's arc join);
//! - one projection along the bisector at each inside corner, and the side
//!   projections that would cross it are cut where they meet it (where the
//!   two side slopes meet);
//! - each projection picks cut or fill by whether the ground at its start
//!   is above or below the footprint.

use crate::{err, Point, Result};

/// Civil 3D's grade-to-surface defaults (H:V).
pub const DEFAULT_SLOPE: f64 = 2.0;
/// Projection spacing along the sides (m); Road's 5 m resampling.
pub const DEFAULT_STEP: f64 = 5.0;
/// How far a projection looks for the ground (m).
pub const DEFAULT_MAX_DIST: f64 = 100.0;
/// Angle between the rays of an outside-corner fan (degrees).
pub const DEFAULT_FAN_ANGLE: f64 = 15.0;

/// How a footprint is graded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Criteria {
    /// Cut slope, horizontal per 1 vertical.
    pub cut: f64,
    /// Fill slope, horizontal per 1 vertical.
    pub fill: f64,
    /// Largest spacing of projections along a side.
    pub step: f64,
    /// Plan distance after which a projection gives up.
    pub max_dist: f64,
    /// Largest angle between neighbouring rays of a corner fan (degrees).
    pub fan_angle: f64,
}

impl Default for Criteria {
    fn default() -> Self {
        Self { cut: DEFAULT_SLOPE, fill: DEFAULT_SLOPE, step: DEFAULT_STEP, max_dist: DEFAULT_MAX_DIST, fan_angle: DEFAULT_FAN_ANGLE }
    }
}

impl Criteria {
    fn check(&self) -> Result<()> {
        let pos = |x: f64| x.is_finite() && x > 0.0;
        if !pos(self.cut) || !pos(self.fill) {
            return err("cut and fill slopes must be above 0 (H:V)");
        }
        if !pos(self.step) {
            return err("the projection spacing must be above 0");
        }
        if !pos(self.max_dist) {
            return err("the maximum distance must be above 0");
        }
        if !(self.fan_angle.is_finite() && (1.0..=90.0).contains(&self.fan_angle)) {
            return err("the corner fan angle must be 1° to 90°");
        }
        Ok(())
    }
}

/// Whether a projection goes up to the ground or down to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Cut,
    Fill,
}

/// How a projection ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It met the ground (or starts on it).
    Daylight,
    /// It met the slope of a neighbouring side first (inside corners).
    Trimmed,
    /// No ground met within `max_dist`; it ends there.
    NoDaylight,
    /// It ran off the edge of the surface; it ends at the last point on it.
    OffSurface,
    /// Its start is not on the surface; it has no length.
    StartOffSurface,
}

/// Where a projection starts, before it is graded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Point on the footprint: [northing, easting, elevation].
    pub start: [f64; 3],
    /// Unit plan direction [north, east], outward.
    pub dir: [f64; 2],
    /// Rise (or fall) per plan metre along the ray, as a share of the
    /// slope's own rate: 1 square to a side and in a fan; less than 1 along
    /// an inside-corner bisector, where two side slopes meet.
    pub rate: f64,
    /// Index of the footprint vertex it leaves from, if it does (corners).
    pub vertex: Option<usize>,
    /// True for the bisector of an inside corner.
    pub inside_corner: bool,
}

/// A graded projection line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    pub ray: Ray,
    /// `None` when the start is off the surface.
    pub side: Option<Side>,
    /// Where it ends: [northing, easting, elevation].
    pub end: [f64; 3],
    /// Plan length.
    pub length: f64,
    pub outcome: Outcome,
}

/// The footprint without a repeated closing vertex; checked for at least
/// three distinct vertices and an area. Returns the vertices and whether
/// they run counter-clockwise in plan (x = easting, y = northing).
fn footprint(points: &[[f64; 3]]) -> Result<(Vec<[f64; 3]>, bool)> {
    let mut v: Vec<[f64; 3]> = Vec::with_capacity(points.len());
    for p in points {
        if !p.iter().all(|c| c.is_finite()) {
            return err("the footprint has a point without coordinates");
        }
        if v.last().is_none_or(|q| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9) {
            v.push(*p);
        }
    }
    if v.len() > 1 && (v[0][0] - v[v.len() - 1][0]).hypot(v[0][1] - v[v.len() - 1][1]) <= 1e-9 {
        v.pop();
    }
    if v.len() < 3 {
        return err("the footprint needs at least three points");
    }
    // From the first corner: at E 500000, N 5000000 the plain products carry
    // errors far above the 1e-9 test below (Hunt 52).
    let o = v[0];
    let area: f64 = (0..v.len()).map(|i| {
        let (a, b) = (v[i], v[(i + 1) % v.len()]);
        (a[1] - o[1]) * (b[0] - o[0]) - (b[1] - o[1]) * (a[0] - o[0])
    }).sum::<f64>() / 2.0;
    if area.abs() < 1e-9 {
        return err("the footprint has no area");
    }
    Ok((v, area > 0.0))
}

/// Outward unit normal [n, e] of the side a → b.
fn normal(a: [f64; 3], b: [f64; 3], ccw: bool) -> [f64; 2] {
    let (dx, dy) = (b[1] - a[1], b[0] - a[0]);
    let l = dx.hypot(dy);
    // In x/y: (dy, -dx) points right of a → b, outward for counter-clockwise.
    let (nx, ny) = if ccw { (dy / l, -dx / l) } else { (-dy / l, dx / l) };
    [ny, nx]
}

/// The projection rays of a closed footprint, in order round it: at each
/// vertex its fan (outside corner), bisector (inside corner) or normal
/// (straight), then the side's projections, evenly spaced at most `step`
/// apart, with the elevation interpolated along the side.
pub fn rays(points: &[[f64; 3]], c: &Criteria) -> Result<Vec<Ray>> {
    c.check()?;
    let (v, ccw) = footprint(points)?;
    let n = v.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (prev, here, next) = (v[(i + n - 1) % n], v[i], v[(i + 1) % n]);
        let (n_in, n_out) = (normal(prev, here, ccw), normal(here, next, ccw));
        // Turn from the incoming to the outgoing side, signed like the footprint.
        let (ix, iy, ox, oy) = (here[1] - prev[1], here[0] - prev[0], next[1] - here[1], next[0] - here[0]);
        let turn = (ix * oy - iy * ox) / (ix.hypot(iy) * ox.hypot(oy));
        let turn = if ccw { turn } else { -turn };
        let ray = |dir: [f64; 2], rate: f64, inside: bool| Ray { start: here, dir, rate, vertex: Some(i), inside_corner: inside };
        if turn > 1e-9 {
            // Outside corner: rotate n_in to n_out in steps of at most fan_angle.
            let cross = n_in[1] * n_out[0] - n_in[0] * n_out[1]; // x/y cross product
            let dot = n_in[0] * n_out[0] + n_in[1] * n_out[1];
            let phi = cross.atan2(dot);
            let m = (phi.abs() / c.fan_angle.to_radians()).ceil().max(1.0) as usize;
            for j in 0..=m {
                let a = phi * j as f64 / m as f64;
                // Rotate (x, y) = (e, n) by a.
                let (x, y) = (n_in[1] * a.cos() - n_in[0] * a.sin(), n_in[1] * a.sin() + n_in[0] * a.cos());
                out.push(ray([y, x], 1.0, false));
            }
        } else if turn < -1e-9 {
            // Inside corner: the bisector, where the two side slopes meet.
            let (bn, be) = (n_in[0] + n_out[0], n_in[1] + n_out[1]);
            let l = bn.hypot(be);
            if l < 1e-9 {
                return err(format!("the footprint folds back on itself at point {}", i + 1));
            }
            let b = [bn / l, be / l];
            out.push(ray(b, b[0] * n_in[0] + b[1] * n_in[1], true));
        } else {
            out.push(ray(n_out, 1.0, false));
        }
        let len = (next[0] - here[0]).hypot(next[1] - here[1]);
        let parts = (len / c.step - 1e-9).ceil().max(1.0) as usize;
        // A step small enough to make billions of projections would build
        // them until the process dies; refuse it with a clear reason.
        const MAX_PARTS: usize = 100_000;
        if parts > MAX_PARTS {
            return err(format!("STEP={} is too small: it would make more than {MAX_PARTS} projection lines on one side", c.step));
        }
        for k in 1..parts {
            let t = k as f64 / parts as f64;
            let start = [here[0] + t * (next[0] - here[0]), here[1] + t * (next[1] - here[1]), here[2] + t * (next[2] - here[2])];
            out.push(Ray { start, dir: n_out, rate: 1.0, vertex: None, inside_corner: false });
        }
    }
    Ok(out)
}

/// Grade one ray to the ground: march out in plan, then bisect where the
/// slope meets the ground. `ground` gives the surface elevation at a plan
/// point, `None` off the surface.
pub fn daylight(ray: &Ray, c: &Criteria, ground: &dyn Fn(Point) -> Option<f64>) -> Projection {
    let at = |d: f64| Point::new(ray.start[0] + d * ray.dir[0], ray.start[1] + d * ray.dir[1]);
    let z0 = ray.start[2];
    let end = |d: f64, z: f64| [ray.start[0] + d * ray.dir[0], ray.start[1] + d * ray.dir[1], z];
    let Some(g0) = ground(at(0.0)) else {
        return Projection { ray: *ray, side: None, end: ray.start, length: 0.0, outcome: Outcome::StartOffSurface };
    };
    if (g0 - z0).abs() < 1e-9 {
        return Projection { ray: *ray, side: Some(if g0 >= z0 { Side::Cut } else { Side::Fill }), end: ray.start, length: 0.0, outcome: Outcome::Daylight };
    }
    let (side, ratio, sign) = if g0 > z0 { (Side::Cut, c.cut, 1.0) } else { (Side::Fill, c.fill, -1.0) };
    let slope_z = |d: f64| z0 + sign * ray.rate * d / ratio;
    // Below zero while the slope hasn't reached the ground yet.
    let f = |g: f64, d: f64| sign * (slope_z(d) - g);
    let h = (c.max_dist / 400.0).min(0.25);
    let (mut lo, mut hi) = (0.0, 0.0);
    let mut found = false;
    while lo < c.max_dist {
        hi = (lo + h).min(c.max_dist);
        match ground(at(hi)) {
            None => {
                // Off the surface: find its edge between lo and hi.
                let (mut a, mut b) = (lo, hi);
                for _ in 0..60 {
                    let m = 0.5 * (a + b);
                    if ground(at(m)).is_some() { a = m } else { b = m }
                }
                return Projection { ray: *ray, side: Some(side), end: end(a, slope_z(a)), length: a, outcome: Outcome::OffSurface };
            }
            Some(g) if f(g, hi) >= 0.0 => {
                found = true;
                break;
            }
            Some(_) => lo = hi,
        }
    }
    if !found {
        let d = c.max_dist;
        return Projection { ray: *ray, side: Some(side), end: end(d, slope_z(d)), length: d, outcome: Outcome::NoDaylight };
    }
    // f(lo) < 0 ≤ f(hi): bisect.
    let (mut a, mut b) = (lo, hi);
    for _ in 0..80 {
        let m = 0.5 * (a + b);
        match ground(at(m)) {
            Some(g) if f(g, m) < 0.0 => a = m,
            _ => b = m,
        }
    }
    Projection { ray: *ray, side: Some(side), end: end(b, slope_z(b)), length: b, outcome: Outcome::Daylight }
}

/// Plan parameters (s along p, t along q) where segments p0→p1 and q0→q1
/// cross, both strictly inside (0, 1].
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

/// Grade a closed footprint: every ray to the ground, then the side
/// projections that cross an inside-corner bisector cut where they meet it.
pub fn grade(points: &[[f64; 3]], c: &Criteria, ground: &dyn Fn(Point) -> Option<f64>) -> Result<Vec<Projection>> {
    let mut out: Vec<Projection> = rays(points, c)?.iter().map(|r| daylight(r, c, ground)).collect();
    let bisectors: Vec<usize> = (0..out.len()).filter(|&i| out[i].ray.inside_corner && out[i].length > 0.0).collect();
    for i in 0..out.len() {
        let p = out[i];
        if p.ray.inside_corner || p.length <= 0.0 {
            continue;
        }
        let Some(side) = p.side else { continue };
        let mut cut: Option<f64> = None;
        for &b in &bisectors {
            let q = out[b];
            // A corner's own vertex: rays from it share its start.
            if p.ray.vertex.is_some() && p.ray.vertex == q.ray.vertex {
                continue;
            }
            if let Some((s, _)) = crossing(p.ray.start, p.end, q.ray.start, q.end) {
                cut = Some(cut.map_or(s, |c: f64| c.min(s)));
            }
        }
        if let Some(s) = cut {
            let d = s * p.length;
            let (ratio, sign) = match side { Side::Cut => (c.cut, 1.0), Side::Fill => (c.fill, -1.0) };
            let z = p.ray.start[2] + sign * p.ray.rate * d / ratio;
            out[i].end = [p.ray.start[0] + d * p.ray.dir[0], p.ray.start[1] + d * p.ray.dir[1], z];
            out[i].length = d;
            out[i].outcome = Outcome::Trimmed;
        }
    }
    Ok(out)
}

/// The daylight line: the projections' ends in order (closed by the caller).
pub fn daylight_line(projections: &[Projection]) -> Vec<[f64; 3]> {
    projections.iter().map(|p| p.end).collect()
}

// ── Grading surface and volumes ─────────────────────────────────────────

use crate::surface::{tin_volume, Tin, TinIndex, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH};

/// A projection that didn't reach the ground, for the plugin's warning
/// markers.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    /// Where to mark it: the projection's end [n, e, z].
    pub at: [f64; 3],
    pub outcome: Outcome,
    pub text: String,
}

/// A graded footprint: its surface (pad top inside the footprint, slopes
/// out to the daylight line), the projections and the daylight polygon.
#[derive(Debug, Clone, PartialEq)]
pub struct Grading {
    pub tin: Tin,
    pub projections: Vec<Projection>,
    /// Closed daylight polygon (first point not repeated): the ends of the
    /// projections that weren't trimmed, in order.
    pub daylight: Vec<[f64; 3]>,
    pub warnings: Vec<Warning>,
}

/// Point in a closed plan polygon (even-odd).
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

fn warning(p: &Projection, c: &Criteria) -> Option<Warning> {
    let [n, e, _] = p.ray.start;
    let text = match p.outcome {
        Outcome::Daylight | Outcome::Trimmed => return None,
        Outcome::NoDaylight => format!("no daylight within {} m from N {n:.3} E {e:.3}", c.max_dist),
        Outcome::OffSurface => format!("runs off the surface {:.3} m from N {n:.3} E {e:.3}", p.length),
        Outcome::StartOffSurface => format!("the footprint at N {n:.3} E {e:.3} is off the surface"),
    };
    Some(Warning { at: p.end, outcome: p.outcome, text })
}

/// Grade a footprint to `ground` and make the grading surface. Every
/// projection line, the footprint, the daylight line and the inside-corner
/// bisectors are breaklines, so the slopes are exact along them; triangles
/// outside the daylight polygon (e.g. across a concave footprint's notch,
/// beyond its slopes) are dropped. Projections that don't reach the ground
/// still bound the surface where they end, and come back as warnings.
/// Fails, with a reason, when the slope lines cross each other (a notch
/// narrower than its slopes are wide).
pub fn build(footprint: &[[f64; 3]], c: &Criteria, ground: &Tin) -> Result<Grading> {
    let idx = TinIndex::new(ground);
    build_with(footprint, c, &|p| idx.elevation_at(p))
}

/// [`build`] with the ground given as a function.
pub fn build_with(footprint: &[[f64; 3]], c: &Criteria, ground: &dyn Fn(Point) -> Option<f64>) -> Result<Grading> {
    let projections = grade(footprint, c, ground)?;
    let mut pts: Vec<(Point, f64)> = Vec::new();
    fn add(pts: &mut Vec<(Point, f64)>, p: [f64; 3]) -> usize {
        pts.push((Point::new(p[0], p[1]), p[2]));
        pts.len() - 1
    }
    // Footprint: the distinct starts in order, closed.
    let mut foot: Vec<usize> = Vec::new();
    let mut starts: Vec<usize> = Vec::with_capacity(projections.len());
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
    foot.push(foot[0]);
    // Ends, and the daylight line through the untrimmed ones.
    let ends: Vec<usize> = projections.iter().map(|p| add(&mut pts, p.end)).collect();
    let mut day: Vec<usize> = (0..projections.len()).filter(|&i| projections[i].outcome != Outcome::Trimmed).map(|i| ends[i]).collect();
    let daylight: Vec<[f64; 3]> = day.iter().map(|&k| [pts[k].0.n, pts[k].0.e, pts[k].1]).collect();
    if daylight.len() < 3 {
        return err("the daylight line has fewer than three points");
    }
    day.push(day[0]);
    let mut lines: Vec<Vec<usize>> = vec![foot, day];
    // Projection lines; an inside-corner bisector runs through the ends of
    // the projections cut on it.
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
            .filter(|(j, q)| q.outcome == Outcome::Trimmed && {
                // On this bisector: no sideways offset from it.
                let (dn, de) = (q.end[0] - p.ray.start[0], q.end[1] - p.ray.start[1]);
                (dn * p.ray.dir[1] - de * p.ray.dir[0]).abs() < 1e-6 && *j != i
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
            crate::Error("the grading's slope lines cross each other (a notch or gap narrower than its slopes are wide); this footprint can't be graded as it is".into())
        } else {
            e
        }
    })?;
    let v = tin.vertices.clone();
    tin.triangles.retain(|t| {
        let [a, b, c] = t.map(|i| v[i as usize]);
        inside(&daylight, (a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0)
    });
    if tin.triangles.is_empty() {
        return err("the grading has no area (the footprint is on the ground everywhere)");
    }
    tin.compact();
    let warnings = projections.iter().filter_map(|p| warning(p, c)).collect();
    Ok(Grading { tin, projections, daylight, warnings })
}

/// Cut and fill of a grading against the ground, exact over the triangles
/// (Civil 3D's TIN volume): (cut, fill, plan area compared). Cut is where
/// the grading is below the ground.
pub fn volumes(g: &Grading, ground: &Tin) -> (f64, f64, f64) {
    tin_volume(ground, &g.tin)
}

// ── Raise, lower and balance ────────────────────────────────────────────

/// The footprint moved up (or down, negative) by `dz`, keeping its shape.
pub fn offset_footprint(footprint: &[[f64; 3]], dz: f64) -> Vec<[f64; 3]> {
    footprint.iter().map(|p| [p[0], p[1], p[2] + dz]).collect()
}

/// Where a footprint balances: the offset and the volumes there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Balance {
    /// Vertical offset applied to the footprint.
    pub dz: f64,
    pub cut: f64,
    pub fill: f64,
}

/// Find the vertical offset at which cut = fill × `factor` (Civil 3D's
/// grading volume tools, balance): raising a pad adds fill and removes
/// cut, so cut − factor·fill falls as it rises and has one root. The root
/// is bracketed by stepping out from 0 (1 m, doubling) up to ±`max_offset`,
/// then bisected to 0.1 mm. Refused when there is no balance in that range,
/// or when at the balance some slope doesn't reach the ground (its volume
/// would be cut short).
pub fn balance(footprint: &[[f64; 3]], c: &Criteria, ground: &Tin, factor: f64, max_offset: f64) -> Result<Balance> {
    if !(factor.is_finite() && factor > 0.0) {
        return err("the balance factor must be above 0");
    }
    let idx = TinIndex::new(ground);
    let at = |dz: f64| -> Result<(f64, f64, Grading)> {
        let g = build_with(&offset_footprint(footprint, dz), c, &|p| idx.elevation_at(p))?;
        let (cut, fill, _) = volumes(&g, ground);
        Ok((cut, fill, g))
    };
    let f = |cut: f64, fill: f64| cut - factor * fill;
    let (c0, f0, g0) = at(0.0)?;
    let done = |dz: f64, cut: f64, fill: f64, g: &Grading| -> Result<Balance> {
        if let Some(w) = g.warnings.first() {
            return err(format!("at the balance (offset {dz:+.3} m) a slope {}; the volumes would be cut short", w.text));
        }
        Ok(Balance { dz, cut, fill })
    };
    if f(c0, f0).abs() <= 1e-9 * (c0 + f0).max(1.0) {
        return done(0.0, c0, f0, &g0);
    }
    // Rising lowers f: step the way that moves it towards 0.
    let dir = if f(c0, f0) > 0.0 { 1.0 } else { -1.0 };
    let (mut lo, mut step) = (0.0, 1.0f64);
    let hi = loop {
        let dz = dir * step.min(max_offset);
        let (cu, fi, _) = at(dz)?;
        if f(cu, fi) * f(c0, f0) <= 0.0 {
            break dz;
        }
        if step >= max_offset {
            return err(format!("no balance within ±{max_offset} m of the pad's elevation (cut − fill × {factor} keeps its sign)"));
        }
        lo = dz;
        step *= 2.0;
    };
    let (mut a, mut b) = (lo, hi);
    let fa_sign = f(c0, f0).signum();
    for _ in 0..80 {
        if (b - a).abs() < 1e-4 {
            break;
        }
        let m = 0.5 * (a + b);
        let (cu, fi, _) = at(m)?;
        if f(cu, fi).signum() == fa_sign { a = m } else { b = m }
    }
    let dz = 0.5 * (a + b);
    let (cu, fi, g) = at(dz)?;
    done(dz, cu, fi, &g)
}
