// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs.
//! Civil 3D's Minimize Flat Areas (Edits). Road has no such command.
//!
//! A triangle is flat when its three corners share an elevation (within
//! [`FLAT_TOL`]), which contours make wherever a triangle has all its
//! corners on one contour. The passes, in Civil 3D's order: join small gaps
//! in the contour data, swap edges of flat triangles, add points to the
//! edges of flat triangles, add points to flat edges between non-flat
//! triangles. Breakline and contour edges (and the border) are never
//! swapped or split.

use super::*;
use super::natural::TriIndex;
use super::tin_edit::{orient, seg_dist};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Elevation difference (m) under which corners count as level.
pub const FLAT_TOL: f64 = 1e-6;
/// Elevation difference (m) under which two contour ends count as one
/// level when filling gaps.
pub const GAP_Z_TOL: f64 = 0.001;
/// RD_SURFFLAT's default largest gap (m) between contour ends to fill.
pub const DEFAULT_FLAT_GAP: f64 = 5.0;

/// Which passes `Tin::minimize_flat` makes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlatOptions {
    /// Join open-contour ends this far apart (m) or closer.
    pub fill_gaps: Option<f64>,
    pub swap_edges: bool,
    /// Add points to the edges of flat triangles.
    pub flat_tris: bool,
    /// Add points to flat edges between non-flat triangles.
    pub flat_edges: bool,
}

/// What `Tin::minimize_flat` did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlatReport {
    /// Flat triangles before and after.
    pub before: usize,
    pub after: usize,
    /// Contour gaps joined, edges swapped, points added.
    pub joined: usize,
    pub swapped: usize,
    pub added: usize,
}

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

fn third(t: [u32; 3], u: u32, v: u32) -> u32 {
    t.into_iter().find(|&i| i != u && i != v).unwrap()
}

fn plan(v: [f64; 3]) -> Point {
    Point::new(v[0], v[1])
}

/// Directed edge → the triangle that has it.
fn edge_map(tris: &[[u32; 3]]) -> HashMap<(u32, u32), usize> {
    let mut m = HashMap::with_capacity(tris.len() * 3);
    for (k, t) in tris.iter().enumerate() {
        for j in 0..3 {
            m.insert((t[j], t[(j + 1) % 3]), k);
        }
    }
    m
}

fn unmap(m: &mut HashMap<(u32, u32), usize>, t: [u32; 3]) {
    for j in 0..3 {
        m.remove(&(t[j], t[(j + 1) % 3]));
    }
}

fn map_in(m: &mut HashMap<(u32, u32), usize>, t: [u32; 3], k: usize) {
    for j in 0..3 {
        m.insert((t[j], t[(j + 1) % 3]), k);
    }
}

impl Tin {
    /// The elevation of a flat triangle, `None` when it isn't flat.
    fn flat_z(&self, t: [u32; 3]) -> Option<f64> {
        let z = t.map(|i| self.vertices[i as usize][2]);
        let (lo, hi) = (z[0].min(z[1]).min(z[2]), z[0].max(z[1]).max(z[2]));
        (hi - lo <= FLAT_TOL).then_some(z[0])
    }

    /// How many triangles are flat.
    pub fn flat_count(&self) -> usize {
        self.triangles.iter().filter(|t| self.flat_z(**t).is_some()).count()
    }

    /// Civil 3D's Minimize Flat Areas. `lines` are the breaklines and
    /// contours in plan (kept), `contours` the contour data in 3D (for
    /// filling gaps). Never moves an existing vertex; added points lie
    /// between the flat level and the neighbouring data, so the surface's
    /// elevation range doesn't grow.
    pub fn minimize_flat(&mut self, opts: FlatOptions, lines: &[Vec<Point>], contours: &[Vec<[f64; 3]>]) -> Result<FlatReport> {
        if let Some(g) = opts.fill_gaps {
            if !(g.is_finite() && g > 0.0) {
                return err("the largest gap to fill must be above 0");
            }
        }
        if self.triangles.is_empty() {
            return err("the surface has no triangles");
        }
        let mut rep = FlatReport { before: self.flat_count(), ..Default::default() };
        let mut lines = lines.to_vec();
        if let Some(g) = opts.fill_gaps {
            let joins = self.fill_gaps(g, &lines, contours)?;
            rep.joined = joins.len();
            lines.extend(joins);
        }
        if opts.swap_edges {
            rep.swapped += self.swap_flat_z(&self.kept_edges(&lines));
        }
        if opts.flat_tris || opts.flat_edges {
            let pts = self.flat_points(opts.flat_tris, opts.flat_edges, &self.kept_edges(&lines));
            rep.added = pts.len();
            self.split_edges(&pts);
            if opts.swap_edges && rep.added > 0 {
                rep.swapped += self.swap_flat_z(&self.kept_edges(&lines));
            }
        }
        rep.after = self.flat_count();
        Ok(rep)
    }

    /// Join the ends of open contours (equal z within [`GAP_Z_TOL`], at most
    /// `gap` apart, nearest pair first, each end once) with a constrained
    /// edge: the TIN is rebuilt keeping the border and `lines`, and clipped
    /// to its old outline. Returns the joins made, in plan.
    fn fill_gaps(&mut self, gap: f64, lines: &[Vec<Point>], contours: &[Vec<[f64; 3]>]) -> Result<Vec<Vec<Point>>> {
        // (end, contour, contour has only 2 vertices)
        let mut ends: Vec<([f64; 3], usize, bool)> = Vec::new();
        for (ci, c) in contours.iter().enumerate() {
            let (Some(&a), Some(&b)) = (c.first(), c.last()) else { continue };
            if c.len() >= 2 && plan(a).distance(plan(b)) > 1e-9 {
                ends.push((a, ci, c.len() == 2));
                ends.push((b, ci, c.len() == 2));
            }
        }
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for i in 0..ends.len() {
            for j in i + 1..ends.len() {
                let ((a, ca, two), (b, cb, _)) = (ends[i], ends[j]);
                let d = plan(a).distance(plan(b));
                if d > 1e-9 && d <= gap && (a[2] - b[2]).abs() <= GAP_Z_TOL && !(ca == cb && two) {
                    pairs.push((d, i, j));
                }
            }
        }
        if pairs.is_empty() {
            return Ok(Vec::new());
        }
        pairs.sort_by(|x, y| x.0.total_cmp(&y.0));
        let bits = |v: [f64; 3]| (v[0].to_bits(), v[1].to_bits());
        let vertex: HashMap<(u64, u64), usize> = self.vertices.iter().enumerate().map(|(i, &v)| (bits(v), i)).collect();
        let mut used = vec![false; ends.len()];
        let mut joins: Vec<(usize, usize)> = Vec::new();
        for (_, i, j) in pairs {
            if used[i] || used[j] {
                continue;
            }
            let (Some(&a), Some(&b)) = (vertex.get(&bits(ends[i].0)), vertex.get(&bits(ends[j].0))) else { continue };
            used[i] = true;
            used[j] = true;
            joins.push((a, b));
        }
        if joins.is_empty() {
            return Ok(Vec::new());
        }
        let pts: Vec<(Point, f64)> = self.vertices.iter().map(|&v| (plan(v), v[2])).collect();
        let mut edges: Vec<Vec<usize>> = self.kept_edges(lines).iter().map(|&(a, b)| vec![a as usize, b as usize]).collect();
        edges.extend(joins.iter().map(|&(a, b)| vec![a, b]));
        let (mut out, _) = Tin::build(&pts, &edges, f64::INFINITY, f64::INFINITY)?;
        let index = TriIndex::new(self);
        out.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| out.vertices[i as usize]);
            index.find(self, Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0)).is_some()
        });
        // A join that crossed a kept edge or fell outside isn't there.
        let have: HashSet<(u32, u32)> = out.triangles.iter().flat_map(|t| (0..3).map(move |j| key(t[j], t[(j + 1) % 3]))).collect();
        let made: Vec<Vec<Point>> = joins
            .iter()
            .filter(|&&(a, b)| have.contains(&key(a as u32, b as u32)))
            .map(|&(a, b)| vec![plan(out.vertices[a]), plan(out.vertices[b])])
            .collect();
        out.compact();
        *self = out;
        Ok(made)
    }

    /// Swap an edge of each flat triangle, not in `fixed`, where the
    /// neighbour's far corner is off the flat level and the quadrilateral
    /// is convex. Each swap removes a flat triangle and makes none, so this
    /// ends. Returns the swaps made.
    fn swap_flat_z(&mut self, fixed: &BTreeSet<(u32, u32)>) -> usize {
        let mut map = edge_map(&self.triangles);
        let mut swaps = 0;
        loop {
            let mut changed = false;
            for ti in 0..self.triangles.len() {
                let t = self.triangles[ti];
                let Some(z0) = self.flat_z(t) else { continue };
                for k in 0..3 {
                    let (u, v, p) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                    if fixed.contains(&key(u, v)) {
                        continue;
                    }
                    let Some(&oi) = map.get(&(v, u)) else { continue };
                    let o = self.triangles[oi];
                    let x = third(o, u, v);
                    let vx = |i: u32| self.vertices[i as usize];
                    if (vx(x)[2] - z0).abs() <= FLAT_TOL || orient(vx(u), vx(x), vx(p)) <= 1e-12 || orient(vx(x), vx(v), vx(p)) <= 1e-12 {
                        continue;
                    }
                    unmap(&mut map, t);
                    unmap(&mut map, o);
                    self.triangles[ti] = [u, x, p];
                    self.triangles[oi] = [x, v, p];
                    map_in(&mut map, self.triangles[ti], ti);
                    map_in(&mut map, self.triangles[oi], oi);
                    swaps += 1;
                    changed = true;
                    break;
                }
            }
            if !changed {
                return swaps;
            }
        }
    }

    /// The points to add, as (edge, point): with `tris`, at the midpoint of
    /// each edge of a flat area (flat triangles joined across edges not in
    /// `fixed`) that isn't fixed; with `edges`, at the midpoint of each flat
    /// edge, not fixed, between two non-flat triangles whose far corners
    /// are both above or both below it. The elevation goes linearly from
    /// the flat level at the area's level edges (fixed or border edges; the
    /// edge's ends when there are none) to the nearest data across its open
    /// edges. Areas with no open edge (a hilltop inside one contour), or
    /// with no level edge and all their data on one side (a plateau top or
    /// pit), are left as they are.
    fn flat_points(&self, tris: bool, edges: bool, fixed: &BTreeSet<(u32, u32)>) -> Vec<(u32, u32, [f64; 3])> {
        let map = edge_map(&self.triangles);
        let nt = self.triangles.len();
        let flat: Vec<Option<f64>> = self.triangles.iter().map(|&t| self.flat_z(t)).collect();
        let vp = |i: u32| plan(self.vertices[i as usize]);
        let mid = |u: u32, v: u32| {
            let (a, b) = (vp(u), vp(v));
            Point::new((a.n + b.n) / 2.0, (a.e + b.e) / 2.0)
        };
        // Linear from z0 at distance d0 back to data `x` at distance dx.
        let lerp = |z0: f64, d0: f64, x: [f64; 3], dx: f64| z0 + (x[2] - z0) * d0 / (d0 + dx);
        let mut out = Vec::new();
        let mut done: HashSet<(u32, u32)> = HashSet::new();
        if tris {
            let mut comp = vec![usize::MAX; nt];
            for s in 0..nt {
                let Some(z0) = flat[s] else { continue };
                if comp[s] != usize::MAX {
                    continue;
                }
                let mut members = vec![s];
                comp[s] = s;
                let mut k = 0;
                while k < members.len() {
                    let t = self.triangles[members[k]];
                    k += 1;
                    for j in 0..3 {
                        let (u, v) = (t[j], t[(j + 1) % 3]);
                        if fixed.contains(&key(u, v)) {
                            continue;
                        }
                        if let Some(&oi) = map.get(&(v, u)) {
                            if flat[oi].is_some() && comp[oi] == usize::MAX {
                                comp[oi] = s;
                                members.push(oi);
                            }
                        }
                    }
                }
                let mut level: Vec<(Point, Point)> = Vec::new();
                let mut open: Vec<[f64; 3]> = Vec::new();
                let mut cand: Vec<(u32, u32)> = Vec::new();
                for &ti in &members {
                    let t = self.triangles[ti];
                    for j in 0..3 {
                        let (u, v) = (t[j], t[(j + 1) % 3]);
                        let is_fixed = fixed.contains(&key(u, v));
                        match map.get(&(v, u)) {
                            None => level.push((vp(u), vp(v))),
                            Some(_) if is_fixed => level.push((vp(u), vp(v))),
                            Some(&oi) => {
                                if comp[oi] != s {
                                    open.push(self.vertices[third(self.triangles[oi], u, v) as usize]);
                                }
                                if u < v || comp[oi] != s {
                                    cand.push(key(u, v));
                                }
                            }
                        }
                    }
                }
                // No data across (a top inside one contour), or, with no
                // contour or border round it, data all on one side (a plateau
                // summit or pit on a points surface): nothing to slope towards.
                let one_side = open.iter().all(|x| x[2] > z0) || open.iter().all(|x| x[2] < z0);
                if open.is_empty() || (level.is_empty() && one_side) {
                    continue;
                }
                let corners: Vec<Point> = members.iter().flat_map(|&ti| self.triangles[ti].map(vp)).collect();
                for (u, v) in cand {
                    if !done.insert((u, v)) {
                        continue;
                    }
                    let m = mid(u, v);
                    let d0 = if level.is_empty() {
                        corners.iter().map(|c| c.distance(m)).fold(f64::INFINITY, f64::min)
                    } else {
                        level.iter().map(|&(a, b)| seg_dist(m, a, b)).fold(f64::INFINITY, f64::min)
                    };
                    let (x, dx) = open.iter().map(|&x| (x, plan(x).distance(m))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                    let z = lerp(z0, d0, x, dx);
                    if (z - z0).abs() > FLAT_TOL {
                        out.push((u, v, [m.n, m.e, z]));
                    }
                }
            }
        }
        if edges {
            for (&(u, v), &ti) in &map {
                if u > v || flat[ti].is_some() || fixed.contains(&(u, v)) || done.contains(&(u, v)) {
                    continue;
                }
                let z0 = self.vertices[u as usize][2];
                if (self.vertices[v as usize][2] - z0).abs() > FLAT_TOL {
                    continue;
                }
                let Some(&oi) = map.get(&(v, u)) else { continue };
                if flat[oi].is_some() {
                    continue;
                }
                let a = self.vertices[third(self.triangles[ti], u, v) as usize];
                let b = self.vertices[third(self.triangles[oi], u, v) as usize];
                if (a[2] > z0) != (b[2] > z0) {
                    continue; // a contour-following edge on a slope
                }
                let m = mid(u, v);
                let d0 = vp(u).distance(vp(v)) / 2.0;
                let (x, dx) = [a, b].into_iter().map(|x| (x, plan(x).distance(m))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
                let z = lerp(z0, d0, x, dx);
                if (z - z0).abs() > FLAT_TOL {
                    done.insert((u, v));
                    out.push((u, v, [m.n, m.e, z]));
                }
            }
            // The map's order is random: keep the result repeatable.
            out.sort_by_key(|a| (a.0, a.1));
        }
        out
    }

    /// Add each point on its edge, splitting the triangles on both sides.
    fn split_edges(&mut self, pts: &[(u32, u32, [f64; 3])]) {
        let mut map = edge_map(&self.triangles);
        for &(u, v, q) in pts {
            let m = self.vertices.len() as u32;
            self.vertices.push(q);
            for (a, b) in [(u, v), (v, u)] {
                let Some(&ti) = map.get(&(a, b)) else { continue };
                let t = self.triangles[ti];
                let c = third(t, a, b);
                unmap(&mut map, t);
                self.triangles[ti] = [a, m, c];
                let nj = self.triangles.len();
                self.triangles.push([m, b, c]);
                map_in(&mut map, self.triangles[ti], ti);
                map_in(&mut map, [m, b, c], nj);
            }
        }
    }
}
