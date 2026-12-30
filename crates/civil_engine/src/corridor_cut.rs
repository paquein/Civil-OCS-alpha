// SPDX-License-Identifier: GPL-3.0-or-later
//! A built corridor cut by a plan line that is not one of its own sections:
//! the Sections window shows the corridors of other alignments (the crossing
//! road at an intersection, a parallel road, a ramp) along its cut line.
//!
//! The corridor's model is what its build places: the sections between its
//! stations, their top as a TIN ([`crate::corridor::surface`], the corridor
//! surface the project builds), and the top feature lines
//! ([`crate::corridor::feature_lines`]). The model is made once; each cut
//! samples the TIN along the line as a surface is sampled
//! ([`SampleLine::section`]) and marks where the line crosses a feature
//! line, with that line's code.
//!
//! The model also sweeps the corridor's whole assembly ([`Sweep`]): between
//! each pair of consecutive sections every link placed in both makes a
//! ruled quad (two triangles), and every material shape a tube of them. A
//! cut intersects those triangles with the vertical plane through the line:
//! the other corridor's cross-section shape along it, every link (pavement
//! layers, kerb, daylight) as its own sections draw it.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::corridor::{feature_lines, surface_loose, CorridorSection, TOP_CODE};
use crate::section::SampleLine;
use crate::surface::{Tin, TinIndex};
use crate::{Point, Result};

/// A built corridor's top (its TIN), its feature lines and its swept
/// assembly.
pub struct CorridorModel {
    pub tin: Tin,
    /// Per point name (the code a section labels it with), its runs of
    /// (plan point, elevation) along the corridor: every point's, those
    /// under the top too.
    pub lines: Vec<(String, Vec<Vec<(Point, f64)>>)>,
    /// Its links and shapes swept between its sections.
    pub sweep: Sweep,
}

impl CorridorModel {
    /// The model of a corridor built into `sections`.
    pub fn new(sections: &[CorridorSection]) -> Result<Self> {
        // An assembly that marks no points on its top (every point but the
        // origin flagged below, no TOP links: some imported ones) gives no
        // top surface. Its top is then what lies highest across each
        // section: the upper envelope of its links.
        let owned;
        let sections = if top_points(sections) < 3 {
            owned = with_envelope_top(sections);
            &owned[..]
        } else {
            sections
        };
        let tin = surface_loose(sections)?;
        Ok(Self { tin, lines: feature_lines(sections), sweep: Sweep::new(sections) })
    }
}

/// How many point names are on the top (not below) at every station.
fn top_points(sections: &[CorridorSection]) -> usize {
    let mut names: Vec<&str> = Vec::new();
    for s in sections {
        for (n, _, _) in &s.placed.points {
            if !names.contains(&n.as_str()) {
                names.push(n);
            }
        }
    }
    names
        .into_iter()
        .filter(|n| sections.iter().all(|s| s.placed.points.iter().zip(&s.placed.below).all(|(p, &b)| p.0 != *n || !b)))
        .count()
}

/// The highest elevation of `placed`'s links at offset `x`, if any link
/// spans it (a vertical link counts with its higher end).
fn envelope_at(placed: &crate::corridor::Placed, x: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for &(i, j) in &placed.links {
        let (Some(&(_, xa, za)), Some(&(_, xb, zb))) = (placed.points.get(i), placed.points.get(j)) else { continue };
        let (lo, hi) = (xa.min(xb), xa.max(xb));
        if x < lo - 1e-6 || x > hi + 1e-6 {
            continue;
        }
        let z = if (xb - xa).abs() < 1e-9 { za.max(zb) } else { za + (zb - za) * (x - xa) / (xb - xa) };
        best = Some(best.map_or(z, |b: f64| b.max(z)));
    }
    best
}

/// `sections` with each point marked on the top exactly where it lies on
/// its section's upper envelope (within a millimetre), the rest below.
fn with_envelope_top(sections: &[CorridorSection]) -> Vec<CorridorSection> {
    sections
        .iter()
        .map(|s| {
            let mut s = s.clone();
            let below = s
                .placed
                .points
                .iter()
                .map(|&(_, x, z)| envelope_at(&s.placed, x).is_some_and(|top| z < top - 1e-3))
                .collect();
            s.placed.below = below;
            s
        })
        .collect()
}

/// The model with its TIN indexed, ready to cut lines.
pub struct CorridorCutter<'a> {
    pub model: &'a CorridorModel,
    index: TinIndex<'a>,
}

/// A corridor cut by one line, in the line's offset frame (right positive).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CorridorCut {
    /// The corridor's top along the line: (offset, elevation) runs.
    pub runs: Vec<Vec<(f64, f64)>>,
    /// Where the line crosses a feature line: (code, offset, elevation),
    /// by offset.
    pub codes: Vec<(String, f64, f64)>,
    /// The swept links cut by the line ([`Sweep::cut`]).
    pub links: Vec<CutPiece>,
    /// The swept material shapes cut by the line.
    pub regions: Vec<CutRegion>,
}

impl CorridorCut {
    /// Nothing of the corridor between offsets `lo` and `hi`.
    pub fn misses(&self, lo: f64, hi: f64) -> bool {
        let inside = |o: f64| o >= lo - 1e-9 && o <= hi + 1e-9;
        !self.runs.iter().flatten().any(|p| inside(p.0)) && !self.codes.iter().any(|c| inside(c.1))
            // A run may span the whole line with no vertex inside.
            && !self.runs.iter().any(|r| r.first().is_some_and(|a| a.0 < lo) && r.last().is_some_and(|b| b.0 > hi))
            && self.links.iter().all(|p| clip_polyline(&p.pts, lo, hi).is_empty())
    }
}

impl<'a> CorridorCutter<'a> {
    pub fn new(model: &'a CorridorModel) -> Self {
        Self { model, index: TinIndex::new(&model.tin) }
    }

    /// The corridor along `line`.
    pub fn cut(&self, line: &SampleLine) -> CorridorCut {
        let (links, regions) = self.model.sweep.cut(line);
        CorridorCut { runs: line.section(&self.index), codes: crossings(&self.model.lines, line), links, regions }
    }
}

/// Where `line` (left end, centre, right end) crosses each of `lines`:
/// (name, offset, elevation interpolated along the crossed segment), by
/// offset.
pub fn crossings(lines: &[(String, Vec<Vec<(Point, f64)>>)], line: &SampleLine) -> Vec<(String, f64, f64)> {
    let (l, r) = (line.center.distance(line.left), line.center.distance(line.right));
    // Each cut segment with the offsets at its ends.
    let cut = [(line.left, -l, line.center, 0.0), (line.center, 0.0, line.right, r)];
    let (n0, n1) = (line.left.n.min(line.right.n).min(line.center.n), line.left.n.max(line.right.n).max(line.center.n));
    let (e0, e1) = (line.left.e.min(line.right.e).min(line.center.e), line.left.e.max(line.right.e).max(line.center.e));
    let mut out: Vec<(String, f64, f64)> = Vec::new();
    for (name, runs) in lines {
        for run in runs {
            for w in run.windows(2) {
                let ((p, zp), (q, zq)) = (w[0], w[1]);
                if p.n.max(q.n) < n0 - 1e-9 || p.n.min(q.n) > n1 + 1e-9 || p.e.max(q.e) < e0 - 1e-9 || p.e.min(q.e) > e1 + 1e-9 {
                    continue;
                }
                for &(a, oa, b, ob) in &cut {
                    let Some((t, u)) = segment_cross(a, b, p, q) else { continue };
                    let o = oa + t * (ob - oa);
                    // The centre is on both cut segments: count it once.
                    if out.iter().any(|(m, x, _)| m == name && (x - o).abs() < 1e-6) {
                        continue;
                    }
                    out.push((name.clone(), o, zp + u * (zq - zp)));
                }
            }
        }
    }
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

/// Where segments a→b and p→q cross: the fraction along each; `None` when
/// they are parallel or miss.
fn segment_cross(a: Point, b: Point, p: Point, q: Point) -> Option<(f64, f64)> {
    let (dx, dy) = (b.n - a.n, b.e - a.e);
    let (ex, ey) = (q.n - p.n, q.e - p.e);
    let den = dx * ey - dy * ex;
    if den.abs() < 1e-12 {
        return None;
    }
    let (fx, fy) = (p.n - a.n, p.e - a.e);
    let t = (fx * ey - fy * ex) / den;
    let u = (fx * dy - fy * dx) / den;
    let eps = 1e-9;
    ((-eps..=1.0 + eps).contains(&t) && (-eps..=1.0 + eps).contains(&u)).then_some((t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
}

/// A link of the swept assembly: its two point names, its code, and
/// whether it is on the corridor's top (its code is TOP, or neither end is
/// below), as the first section of each pair places it.
#[derive(Debug, Clone, PartialEq)]
pub struct SweptLink {
    pub from: String,
    pub to: String,
    pub code: Option<String>,
    pub top: bool,
}

/// What a swept triangle belongs to: a link or a shape, by index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Owner {
    Link(usize),
    Shape(usize),
}

/// One triangle of a ruled quad: its three world corners.
struct Tri {
    p: [(Point, f64); 3],
    owner: Owner,
}

/// The triangles swept between one pair of consecutive sections, with
/// their plan bounding box: a cut tests the box before the triangles.
struct Strip {
    n: (f64, f64),
    e: (f64, f64),
    tris: Vec<Tri>,
}

/// A corridor's assembly swept along it: the ruled quads its links (and
/// the outline edges of its shapes) make between consecutive sections,
/// each split in two triangles, grouped by section pair.
#[derive(Default)]
pub struct Sweep {
    pub links: Vec<SweptLink>,
    /// (shape name, material).
    pub shapes: Vec<(String, String)>,
    strips: Vec<Strip>,
}

/// A link of the other corridor cut by the line: (offset, elevation) along
/// it, in the line's frame (right positive), clipped to the line's ends.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CutPiece {
    pub pts: Vec<(f64, f64)>,
    pub code: Option<String>,
    pub top: bool,
}

/// A material shape of the other corridor cut by the line: its outline in
/// the line's frame; closed when the line crosses the whole shape.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CutRegion {
    pub name: String,
    pub material: String,
    pub outline: Vec<(f64, f64)>,
    pub closed: bool,
}

/// A section's plan frame from its world points: its centre and its unit
/// left vector, so that offset `x` is at `centre - left·x` (as the section
/// places its points). `None` with fewer than two offsets to tell it by.
fn section_frame(s: &CorridorSection) -> Option<(Point, Point)> {
    let pts = &s.placed.points;
    if pts.is_empty() || s.world.len() != pts.len() {
        return None;
    }
    let lo = (0..pts.len()).min_by(|&a, &b| pts[a].1.total_cmp(&pts[b].1))?;
    let hi = (0..pts.len()).max_by(|&a, &b| pts[a].1.total_cmp(&pts[b].1))?;
    let dx = pts[hi].1 - pts[lo].1;
    if dx.abs() < 1e-9 {
        return None;
    }
    let (wl, wh) = (s.world[lo].0, s.world[hi].0);
    let left = Point::new((wl.n - wh.n) / dx, (wl.e - wh.e) / dx);
    Some((Point::new(wl.n + left.n * pts[lo].1, wl.e + left.e * pts[lo].1), left))
}

impl Sweep {
    /// The sweep of a corridor built into `sections`: each pair of
    /// consecutive sections with no gap between them, every link whose two
    /// point names both sections place, and every shape both place (by
    /// name, with as many vertices).
    pub fn new(sections: &[CorridorSection]) -> Self {
        let mut out = Sweep::default();
        let mut link_ids: HashMap<(String, String, Option<String>, bool), usize> = HashMap::new();
        let mut shape_ids: HashMap<(String, String), usize> = HashMap::new();
        for w in sections.windows(2) {
            let (s0, s1) = (&w[0], &w[1]);
            if s1.gap_before || s0.world.len() != s0.placed.points.len() || s1.world.len() != s1.placed.points.len() {
                continue;
            }
            let mut at1: HashMap<&str, usize> = HashMap::new();
            for (k, (n, _, _)) in s1.placed.points.iter().enumerate() {
                at1.entry(n.as_str()).or_insert(k);
            }
            let mut tris = Vec::new();
            let mut quad = |a: (Point, f64), b: (Point, f64), c: (Point, f64), d: (Point, f64), owner: Owner| {
                tris.push(Tri { p: [a, b, c], owner });
                tris.push(Tri { p: [a, c, d], owner });
            };
            let below = |i: usize| s0.placed.below.get(i).copied().unwrap_or(false);
            for (k, &(i, j)) in s0.placed.links.iter().enumerate() {
                let (Some((ni, _, _)), Some((nj, _, _))) = (s0.placed.points.get(i), s0.placed.points.get(j)) else { continue };
                let (Some(&i1), Some(&j1)) = (at1.get(ni.as_str()), at1.get(nj.as_str())) else { continue };
                let code = s0.placed.link_codes.get(k).cloned().flatten();
                let top = crate::corridor::link_has(&s0.placed, k, TOP_CODE) || (!below(i) && !below(j));
                let key = (ni.clone(), nj.clone(), code.clone(), top);
                let id = *link_ids.entry(key).or_insert_with(|| {
                    out.links.push(SweptLink { from: ni.clone(), to: nj.clone(), code, top });
                    out.links.len() - 1
                });
                quad(s0.world[i], s0.world[j], s1.world[j1], s1.world[i1], Owner::Link(id));
            }
            if let (Some((c0, l0)), Some((c1, l1))) = (section_frame(s0), section_frame(s1)) {
                let world = |c: Point, l: Point, grade: f64, (x, y): (f64, f64)| (Point::new(c.n - l.n * x, c.e - l.e * x), grade + y);
                for (name, material, v0) in &s0.placed.shapes {
                    let Some((_, _, v1)) = s1.placed.shapes.iter().find(|(n, m, v)| n == name && m == material && v.len() == v0.len()) else { continue };
                    if v0.len() < 3 {
                        continue;
                    }
                    let key = (name.clone(), material.clone());
                    let id = *shape_ids.entry(key).or_insert_with(|| {
                        out.shapes.push((name.clone(), material.clone()));
                        out.shapes.len() - 1
                    });
                    for k in 0..v0.len() {
                        let m = (k + 1) % v0.len();
                        let (a, b) = (world(c0, l0, s0.grade, v0[k]), world(c0, l0, s0.grade, v0[m]));
                        let (c, d) = (world(c1, l1, s1.grade, v1[m]), world(c1, l1, s1.grade, v1[k]));
                        quad(a, b, c, d, Owner::Shape(id));
                    }
                }
            }
            if tris.is_empty() {
                continue;
            }
            let (mut n, mut e) = ((f64::INFINITY, f64::NEG_INFINITY), (f64::INFINITY, f64::NEG_INFINITY));
            for t in &tris {
                for (p, _) in t.p {
                    n = (n.0.min(p.n), n.1.max(p.n));
                    e = (e.0.min(p.e), e.1.max(p.e));
                }
            }
            out.strips.push(Strip { n, e, tris });
        }
        out
    }

    /// How many triangles the sweep holds.
    pub fn triangles(&self) -> usize {
        self.strips.iter().map(|s| s.tris.len()).sum()
    }

    /// The sweep cut by the vertical plane through `line` (each half, centre
    /// to end, on its own): its links and its shapes in the line's frame,
    /// clipped to the line's ends, the pieces of one link (or shape) that
    /// meet joined into one polyline.
    pub fn cut(&self, line: &SampleLine) -> (Vec<CutPiece>, Vec<CutRegion>) {
        let c = line.center;
        let halves: Vec<(Point, f64, f64)> = [(line.left, -1.0), (line.right, 1.0)]
            .into_iter()
            .filter_map(|(end, sign)| {
                let len = c.distance(end);
                (len > 1e-9).then(|| (Point::new((end.n - c.n) / len, (end.e - c.e) / len), len, sign))
            })
            .collect();
        let eps = 1e-6;
        let (n0, n1) = (line.left.n.min(line.right.n).min(c.n) - eps, line.left.n.max(line.right.n).max(c.n) + eps);
        let (e0, e1) = (line.left.e.min(line.right.e).min(c.e) - eps, line.left.e.max(line.right.e).max(c.e) + eps);
        let mut segs: BTreeMap<Owner, Vec<[(f64, f64); 2]>> = BTreeMap::new();
        for strip in &self.strips {
            if strip.n.1 < n0 || strip.n.0 > n1 || strip.e.1 < e0 || strip.e.0 > e1 {
                continue;
            }
            for tri in &strip.tris {
                let ns = tri.p.map(|p| p.0.n);
                let es = tri.p.map(|p| p.0.e);
                if ns.iter().all(|&v| v < n0) || ns.iter().all(|&v| v > n1) || es.iter().all(|&v| v < e0) || es.iter().all(|&v| v > e1) {
                    continue;
                }
                for &(u, len, sign) in &halves {
                    let Some((a, b)) = plane_cut(&tri.p, c, u, len) else { continue };
                    let seg = [(sign * a.0, a.1), (sign * b.0, b.1)];
                    let list = segs.entry(tri.owner).or_default();
                    if !list.iter().any(|s| (near(s[0], seg[0]) && near(s[1], seg[1])) || (near(s[0], seg[1]) && near(s[1], seg[0]))) {
                        list.push(seg);
                    }
                }
            }
        }
        let (mut pieces, mut regions) = (Vec::new(), Vec::new());
        for (owner, list) in segs {
            for mut pts in chain(list) {
                match owner {
                    Owner::Link(i) => {
                        let l = &self.links[i];
                        pieces.push(CutPiece { pts, code: l.code.clone(), top: l.top });
                    }
                    Owner::Shape(i) => {
                        let closed = pts.len() >= 4 && near(pts[0], pts[pts.len() - 1]);
                        if closed {
                            pts.pop();
                        }
                        let (name, material) = self.shapes[i].clone();
                        regions.push(CutRegion { name, material, outline: pts, closed });
                    }
                }
            }
        }
        (pieces, regions)
    }
}

/// Two cut points that are the same point.
fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

/// Triangle `p` cut by the vertical plane through `c` along unit `u`: the
/// segment in that plane as (distance along `u`, elevation) at each end,
/// clipped to distances 0..`len`. `None` when the plane misses it, only
/// touches a corner, or the triangle lies in the plane.
fn plane_cut(p: &[(Point, f64); 3], c: Point, u: Point, len: f64) -> Option<((f64, f64), (f64, f64))> {
    let eps = 1e-9;
    let rel = p.map(|(q, z)| {
        let (dn, de) = (q.n - c.n, q.e - c.e);
        (u.n * dn + u.e * de, u.n * de - u.e * dn, z)
    });
    let mut pts: Vec<(f64, f64)> = Vec::with_capacity(3);
    let mut add = |q: (f64, f64)| {
        if !pts.iter().any(|&r| (r.0 - q.0).abs() < 1e-9 && (r.1 - q.1).abs() < 1e-9) {
            pts.push(q);
        }
    };
    for &(t, d, z) in &rel {
        if d.abs() <= eps {
            add((t, z));
        }
    }
    for (k, m) in [(0, 1), (1, 2), (2, 0)] {
        let ((ta, da, za), (tb, db, zb)) = (rel[k], rel[m]);
        if (da > eps && db < -eps) || (da < -eps && db > eps) {
            let f = da / (da - db);
            add((ta + f * (tb - ta), za + f * (zb - za)));
        }
    }
    if pts.len() != 2 {
        return None;
    }
    let (a, b) = (pts[0], pts[1]);
    // Clip to the half line's extent, 0..len along it.
    let dt = b.0 - a.0;
    let (s0, s1) = if dt.abs() < 1e-12 {
        if a.0 < -1e-9 || a.0 > len + 1e-9 {
            return None;
        }
        (0.0, 1.0)
    } else {
        let (sa, sb) = (-a.0 / dt, (len - a.0) / dt);
        (sa.min(sb).max(0.0), sa.max(sb).min(1.0))
    };
    if s1 < s0 + 1e-12 && dt.abs() >= 1e-12 {
        return None;
    }
    let at = |s: f64| (a.0 + s * dt, a.1 + s * (b.1 - a.1));
    let (p0, p1) = (at(s0), at(s1));
    ((p0.0 - p1.0).abs() > 1e-9 || (p0.1 - p1.1).abs() > 1e-9).then_some((p0, p1))
}

/// Segments joined end to end into polylines.
fn chain(segs: Vec<[(f64, f64); 2]>) -> Vec<Vec<(f64, f64)>> {
    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();
    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut run: VecDeque<(f64, f64)> = VecDeque::from(segs[start].to_vec());
        loop {
            let mut grew = false;
            for (k, s) in segs.iter().enumerate() {
                if used[k] {
                    continue;
                }
                let (first, last) = (run[0], run[run.len() - 1]);
                if near(s[0], last) {
                    run.push_back(s[1]);
                } else if near(s[1], last) {
                    run.push_back(s[0]);
                } else if near(s[1], first) {
                    run.push_front(s[0]);
                } else if near(s[0], first) {
                    run.push_front(s[1]);
                } else {
                    continue;
                }
                used[k] = true;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        out.push(straightened(run.into_iter().collect()));
    }
    out
}

/// `pts` without the points that lie on the straight line between their
/// neighbours (where a quad's two triangles, or the line's two halves, meet).
fn straightened(pts: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(pts.len());
    for p in pts {
        while out.len() >= 2 {
            let (a, b) = (out[out.len() - 2], out[out.len() - 1]);
            let (ux, uz, vx, vz) = (b.0 - a.0, b.1 - a.1, p.0 - b.0, p.1 - b.1);
            let cross = ux * vz - uz * vx;
            let scale = (ux.hypot(uz) * vx.hypot(vz)).max(1e-12);
            if cross.abs() / scale < 1e-9 && ux * vx + uz * vz > 0.0 {
                out.pop();
            } else {
                break;
            }
        }
        out.push(p);
    }
    out
}

/// The parts of polyline `pts` between offsets `lo` and `hi`.
pub fn clip_polyline(pts: &[(f64, f64)], lo: f64, hi: f64) -> Vec<Vec<(f64, f64)>> {
    let inside = |p: (f64, f64)| p.0 >= lo - 1e-9 && p.0 <= hi + 1e-9;
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let dt = b.0 - a.0;
        let (s0, s1) = if dt.abs() < 1e-12 {
            if inside(a) { (0.0, 1.0) } else { (1.0, 0.0) }
        } else {
            let (sa, sb) = ((lo - a.0) / dt, (hi - a.0) / dt);
            (sa.min(sb).max(0.0), sa.max(sb).min(1.0))
        };
        if s1 < s0 {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let at = |s: f64| (a.0 + s * dt, a.1 + s * (b.1 - a.1));
        let (p0, p1) = (at(s0), at(s1));
        if cur.last().is_none_or(|&q| !near(q, p0)) {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(p0);
        }
        cur.push(p1);
        if s1 < 1.0 {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.retain(|r| r.len() >= 2 && r.iter().any(|&p| !near(p, r[0])));
    out
}

#[cfg(test)]
mod tests {
    /// An assembly with every point but the origin flagged below and no
    /// TOP links (as some imported ones are): its top is the upper envelope
    /// of its links, so the points on it are marked top and the rest below.
    #[test]
    fn an_assembly_with_no_top_takes_its_upper_envelope() {
        use crate::corridor::Placed;
        // A 4 m slab 0.3 m thick right of the origin, with a kerb at 4 m.
        let placed = Placed {
            points: vec![
                ("Origin".into(), 0.0, 0.0),
                ("Bot0".into(), 0.0, -0.3),
                ("Bot4".into(), 4.0, -0.3),
                ("Top4".into(), 4.0, -0.08),
                ("Kerb".into(), 4.0, 0.07),
                ("Back".into(), 4.3, 0.07),
            ],
            links: vec![(0, 1), (1, 2), (2, 3), (3, 0), (3, 4), (4, 5)],
            below: vec![false, true, true, true, true, true],
            ..Default::default()
        };
        assert_eq!(envelope_at(&placed, 2.0), Some(-0.04));
        assert_eq!(envelope_at(&placed, 4.0), Some(0.07), "a vertical link counts with its higher end");
        assert_eq!(envelope_at(&placed, 5.0), None);
        let s = CorridorSection { station: 0.0, grade: 0.0, placed, world: Vec::new(), gap_before: false };
        assert_eq!(top_points(std::slice::from_ref(&s)), 1, "only the origin is on top as flagged");
        let fixed = with_envelope_top(&[s]);
        let top: Vec<&str> = fixed[0].placed.points.iter().zip(&fixed[0].placed.below).filter(|(_, &b)| !b).map(|(p, _)| p.0.as_str()).collect();
        assert_eq!(top, ["Origin", "Kerb", "Back"], "Top4 is under the kerb's face; the slab bottom is below");
    }

    use super::*;

    fn line() -> SampleLine {
        // Along northing at easting 0, from n = -10 (left) to n = 10 (right).
        SampleLine { station: 0.0, left: Point::new(-10.0, 0.0), center: Point::new(0.0, 0.0), right: Point::new(10.0, 0.0) }
    }

    #[test]
    fn a_crossing_feature_line_is_marked_at_its_offset_and_elevation() {
        let lines = vec![
            ("ETW".to_owned(), vec![vec![(Point::new(4.0, -5.0), 100.0), (Point::new(4.0, 5.0), 101.0)]]),
            // Parallel to the cut line: no crossing.
            ("CL".to_owned(), vec![vec![(Point::new(-20.0, 1.0), 100.0), (Point::new(20.0, 1.0), 100.0)]]),
            // Past the line's end.
            ("DL".to_owned(), vec![vec![(Point::new(12.0, -5.0), 99.0), (Point::new(12.0, 5.0), 99.0)]]),
            // Through the centre: counted once.
            ("C".to_owned(), vec![vec![(Point::new(0.0, -1.0), 98.0), (Point::new(0.0, 1.0), 98.0)]]),
        ];
        let c = crossings(&lines, &line());
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!(c[0].0, "C");
        assert!(c[0].1.abs() < 1e-9 && (c[0].2 - 98.0).abs() < 1e-9);
        assert_eq!(c[1].0, "ETW");
        assert!((c[1].1 - 4.0).abs() < 1e-9 && (c[1].2 - 100.5).abs() < 1e-9, "{c:?}");
    }

    #[test]
    fn a_cut_misses_only_with_nothing_between_its_ends() {
        let far = CorridorCut { runs: vec![vec![(30.0, 1.0), (40.0, 1.0)]], ..Default::default() };
        assert!(far.misses(-10.0, 10.0));
        let over = CorridorCut { runs: vec![vec![(-30.0, 1.0), (40.0, 1.0)]], ..Default::default() };
        assert!(!over.misses(-10.0, 10.0));
        assert!(CorridorCut::default().misses(-10.0, 10.0));
        let piece = CorridorCut { links: vec![CutPiece { pts: vec![(-12.0, 1.0), (-11.0, 1.0)], code: None, top: true }], ..Default::default() };
        assert!(piece.misses(-10.0, 10.0));
        let piece = CorridorCut { links: vec![CutPiece { pts: vec![(-12.0, 1.0), (12.0, 1.0)], code: None, top: true }], ..Default::default() };
        assert!(!piece.misses(-10.0, 10.0), "a piece spanning the line is on it");
    }

    /// A box assembly 4 m wide and 1 m deep, its top coded TOP and its
    /// bottom points below, with the box as a material shape, placed at
    /// station `st` of an alignment running north along easting 0 (right is
    /// east), its grade rising 0.2 m per metre from 100.
    fn box_section(st: f64) -> CorridorSection {
        use crate::corridor::Placed;
        let pts = [("A", -2.0, 0.0), ("B", 2.0, 0.0), ("C", 2.0, -1.0), ("D", -2.0, -1.0)];
        let grade = 100.0 + 0.2 * st;
        let placed = Placed {
            points: pts.iter().map(|&(n, x, y)| (n.to_owned(), x, y)).collect(),
            links: vec![(0, 1), (1, 2), (2, 3), (3, 0)],
            link_codes: vec![Some("TOP".into()), None, Some("Datum".into()), None],
            below: vec![false, false, true, true],
            shapes: vec![("Box".into(), "Pave".into(), pts.iter().map(|&(_, x, y)| (x, y)).collect())],
            ..Default::default()
        };
        let world = pts.iter().map(|&(_, x, y)| (Point::new(st, x), grade + y)).collect();
        CorridorSection { station: st, grade, placed, world, gap_before: false }
    }

    /// Every point of the cut's links: (min offset, max offset, min z, max z).
    fn extent(pieces: &[CutPiece]) -> (f64, f64, f64, f64) {
        pieces.iter().flat_map(|p| p.pts.iter()).fold((f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY), |e, &(o, z)| (e.0.min(o), e.1.max(o), e.2.min(z), e.3.max(z)))
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_perpendicular_cut_of_two_sections_gives_the_box_at_the_interpolated_station() {
        let sweep = Sweep::new(&[box_section(0.0), box_section(10.0)]);
        assert_eq!(sweep.triangles(), 2 * 4 + 2 * 4);
        let line = SampleLine { station: 0.0, left: Point::new(4.0, -10.0), center: Point::new(4.0, 0.0), right: Point::new(4.0, 10.0) };
        let (pieces, regions) = sweep.cut(&line);
        assert_eq!(pieces.len(), 4, "one piece per link: {pieces:?}");
        let (o0, o1, z0, z1) = extent(&pieces);
        assert!(close(o0, -2.0) && close(o1, 2.0) && close(z0, 99.8) && close(z1, 100.8), "{pieces:?}");
        let top: Vec<&CutPiece> = pieces.iter().filter(|p| p.top).collect();
        assert_eq!(top.len(), 1, "only the TOP link: each side has an end below: {pieces:?}");
        assert!(pieces.iter().all(|p| p.pts.len() == 2), "straight pieces keep only their ends: {pieces:?}");
        let crown = pieces.iter().find(|p| p.code.as_deref() == Some("TOP")).unwrap();
        assert!(crown.pts.iter().all(|&(_, z)| close(z, 100.8)), "{crown:?}");
        assert!(close(crown.pts[0].0.min(crown.pts[crown.pts.len() - 1].0), -2.0), "joined across the centre: {crown:?}");
        let datum = pieces.iter().find(|p| p.code.as_deref() == Some("Datum")).unwrap();
        assert!(!datum.top && datum.pts.iter().all(|&(_, z)| close(z, 99.8)));
        let left = pieces.iter().find(|p| p.code.is_none() && p.pts.iter().all(|&(o, _)| close(o, -2.0))).expect("the left side");
        assert!(!left.top, "its bottom end is below");
        assert_eq!(regions.len(), 1, "{regions:?}");
        let r = &regions[0];
        assert!(r.closed && r.material == "Pave", "{r:?}");
        let area = r.outline.iter().zip(r.outline.iter().cycle().skip(1)).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f64>().abs() / 2.0;
        assert!((area - 4.0).abs() < 1e-9, "{area}");

        // A line that reaches only 1 m right is clipped there; the shape is
        // then open.
        let short = SampleLine { right: Point::new(4.0, 1.0), ..line };
        let (pieces, regions) = sweep.cut(&short);
        let (o0, o1, _, _) = extent(&pieces);
        assert!(close(o0, -2.0) && close(o1, 1.0), "{pieces:?}");
        assert_eq!(pieces.len(), 3, "the right side is past the line's end");
        assert!(!regions[0].closed);
        // Past the last section: nothing.
        let past = SampleLine { left: Point::new(11.0, -10.0), center: Point::new(11.0, 0.0), right: Point::new(11.0, 10.0), ..line };
        assert_eq!(sweep.cut(&past), (Vec::new(), Vec::new()));
    }

    #[test]
    fn an_oblique_cut_stretches_offsets_by_one_over_the_sine_of_its_angle() {
        let sweep = Sweep::new(&[box_section(0.0), box_section(10.0)]);
        // At 45° to the sections, through (4, 0), rising northward to the right.
        let h = 10.0 / std::f64::consts::SQRT_2;
        let line = SampleLine { station: 0.0, left: Point::new(4.0 - h, -h), center: Point::new(4.0, 0.0), right: Point::new(4.0 + h, h) };
        let (pieces, _) = sweep.cut(&line);
        let edge = 2.0 / std::f64::consts::FRAC_PI_4.sin();
        let (o0, o1, _, _) = extent(&pieces);
        assert!(close(o0, -edge) && close(o1, edge), "{o0} {o1}");
        // The right side is crossed at n = 6, the left at n = 2: grade 101.2
        // and 100.4.
        let crown = pieces.iter().find(|p| p.code.as_deref() == Some("TOP")).unwrap();
        let at = |o: f64| crown.pts.iter().find(|p| close(p.0, o)).map(|p| p.1);
        assert!(at(edge).is_some_and(|z| close(z, 101.2)) && at(-edge).is_some_and(|z| close(z, 100.4)), "{crown:?}");
    }

    #[test]
    fn a_pair_with_a_gap_between_is_not_swept() {
        let mut after = box_section(10.0);
        after.gap_before = true;
        let sweep = Sweep::new(&[box_section(0.0), after, box_section(20.0)]);
        let line = |n: f64| SampleLine { station: 0.0, left: Point::new(n, -10.0), center: Point::new(n, 0.0), right: Point::new(n, 10.0) };
        assert_eq!(sweep.cut(&line(4.0)).0, Vec::new(), "the gap");
        assert_eq!(sweep.cut(&line(14.0)).0.len(), 4, "the pair after it");
    }

    #[test]
    fn a_polyline_is_clipped_to_the_offsets_between_its_ends() {
        let pts = [(-5.0, 0.0), (5.0, 10.0), (5.0, 20.0), (-5.0, 30.0)];
        let got = clip_polyline(&pts, -10.0, 0.0);
        assert_eq!(got, vec![vec![(-5.0, 0.0), (0.0, 5.0)], vec![(0.0, 25.0), (-5.0, 30.0)]]);
        assert_eq!(clip_polyline(&pts, 10.0, 20.0), Vec::<Vec<(f64, f64)>>::new());
    }
}
