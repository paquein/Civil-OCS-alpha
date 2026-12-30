// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs.
//! Civil 3D's Add Line (force an edge between two surface points) and
//! Delete Line with a crossing polygon. Road has neither, so these are
//! checked by independent tests (tests/surface_lines.rs).

use std::collections::VecDeque;

use super::*;
use super::tin_edit::{in_circle, orient, seg_dist, ON};

/// How far in plan `SurfaceEdit::AddLine` looks for a surface point at each
/// end (m).
pub const ADD_LINE_SNAP: f64 = 1.0;

fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

fn third(t: [u32; 3], u: u32, v: u32) -> u32 {
    t.into_iter().find(|&i| i != u && i != v).unwrap()
}

/// Whether segments a-b and c-d cross at a point inside both.
fn cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let o = |p: Point, q: Point, r: Point| (q.n - p.n) * (r.e - p.e) - (q.e - p.e) * (r.n - p.n);
    let (o1, o2, o3, o4) = (o(a, b, c), o(a, b, d), o(c, d, a), o(c, d, b));
    o1 * o2 < 0.0 && o3 * o4 < 0.0
}

impl Tin {
    /// Civil 3D's Add Line: make a-b an edge of the TIN. Each end snaps to
    /// the nearest surface point within [`ADD_LINE_SNAP`]; the edges the
    /// line crosses are flipped until it is one (Sloan's edge insertion),
    /// then the other new edges are made Delaunay again. Refused when the
    /// line passes through a surface point, crosses the border or an edge
    /// along `lines` (the breaklines and contours in plan), or leaves the
    /// surface. Elevations don't change. Returns false when a-b already is
    /// an edge (nothing changes).
    ///
    /// The line isn't a breakline: an edit replayed after it that
    /// triangulates again (a natural-neighbour smooth, filling contour
    /// gaps) may swap it away.
    pub fn add_line(&mut self, a: Point, b: Point, lines: &[Vec<Point>]) -> Result<bool> {
        let snap = |p: Point, which: &str| -> Result<u32> {
            let (i, d) = self.nearest_vertex(p).ok_or_else(|| crate::Error("the surface has no points".into()))?;
            if d > ADD_LINE_SNAP {
                return err(format!("no surface point within {ADD_LINE_SNAP} m of the {which} end (nearest is {d:.3} m away)"));
            }
            Ok(i as u32)
        };
        let (va, vb) = (snap(a, "first")?, snap(b, "second")?);
        if va == vb {
            return err("both ends are at the same surface point");
        }
        if self.triangles.iter().any(|t| t.contains(&va) && t.contains(&vb)) {
            return Ok(false);
        }
        let v = |t: &Tin, i: u32| t.vertices[i as usize];
        let pt = |t: &Tin, i: u32| Point::new(t.vertices[i as usize][0], t.vertices[i as usize][1]);
        let (pa, pb) = (pt(self, va), pt(self, vb));
        if let Some(i) = (0..self.vertices.len() as u32).find(|&i| i != va && i != vb && seg_dist(pt(self, i), pa, pb) < ON) {
            let q = pt(self, i);
            return err(format!("the line passes through the surface point at N {:.3} E {:.3}", q.n, q.e));
        }
        let fixed = self.kept_edges(lines);
        // Left (> 0) or right (< 0) of a → b.
        let side = |t: &Tin, i: u32| orient(v(t, va), v(t, vb), v(t, i));

        // Walk from a to b, collecting the edges crossed (left end, right end).
        let start = self.triangles.iter().find_map(|t| {
            let k = t.iter().position(|&i| i == va)?;
            let (p1, p2) = (t[(k + 1) % 3], t[(k + 2) % 3]);
            (side(self, p1) < 0.0 && side(self, p2) > 0.0).then_some((p2, p1))
        });
        let Some((mut l, mut r)) = start else { return err("the line leaves the surface") };
        let mut crossed = Vec::new();
        loop {
            let Some(oi) = self.with_edge(l, r) else { return err("the line leaves the surface") };
            if fixed.contains(&key(l, r)) {
                return err("the line crosses a breakline or contour");
            }
            crossed.push((l, r));
            let x = third(self.triangles[oi], l, r);
            if x == vb {
                break;
            }
            if crossed.len() > self.triangles.len() {
                return err("the line could not be followed across the surface");
            }
            if side(self, x) > 0.0 { l = x } else { r = x }
        }

        // Flip the crossed edges until none crosses a-b (Sloan 1993).
        let mut t = self.clone();
        let mut queue: VecDeque<(u32, u32)> = crossed.into();
        let mut fresh = Vec::new();
        let mut guard = 0usize;
        let limit = 1000 + 50 * queue.len() * queue.len();
        while let Some((u, w)) = queue.pop_front() {
            guard += 1;
            if guard > limit {
                return err("the crossed edges could not be flipped out of the way");
            }
            let (ti, oi) = (t.with_edge(u, w).unwrap(), t.with_edge(w, u).unwrap());
            let (p, x) = (third(t.triangles[ti], u, w), third(t.triangles[oi], u, w));
            if orient(v(&t, u), v(&t, x), v(&t, p)) <= 1e-12 || orient(v(&t, x), v(&t, w), v(&t, p)) <= 1e-12 {
                queue.push_back((u, w));
                continue;
            }
            t.triangles[ti] = [u, x, p];
            t.triangles[oi] = [x, w, p];
            if key(p, x) == key(va, vb) {
                continue;
            }
            if ![p, x].iter().any(|&i| i == va || i == vb) && cross(pt(&t, p), pt(&t, x), pa, pb) {
                queue.push_back((p, x));
            } else {
                fresh.push((p, x));
            }
        }
        if !t.triangles.iter().any(|tr| tr.contains(&va) && tr.contains(&vb)) {
            return err("the line could not be made an edge");
        }

        // Make the other new edges Delaunay again; a-b and kept edges stay.
        for _ in 0..100 {
            let mut flipped = false;
            for e in fresh.iter_mut() {
                let (u, w) = *e;
                if fixed.contains(&key(u, w)) {
                    continue;
                }
                let (Some(ti), Some(oi)) = (t.with_edge(u, w), t.with_edge(w, u)) else { continue };
                let (p, x) = (third(t.triangles[ti], u, w), third(t.triangles[oi], u, w));
                if in_circle(v(&t, u), v(&t, w), v(&t, p), v(&t, x)) > 1e-9 && orient(v(&t, u), v(&t, x), v(&t, p)) > 1e-12 && orient(v(&t, x), v(&t, w), v(&t, p)) > 1e-12 {
                    t.triangles[ti] = [u, x, p];
                    t.triangles[oi] = [x, w, p];
                    *e = (p, x);
                    flipped = true;
                }
            }
            if !flipped {
                break;
            }
        }
        *self = t;
        Ok(true)
    }

    /// Civil 3D's Delete Line with a crossing polygon: remove every
    /// triangle with an edge inside `poly` or crossing it (even-odd rule),
    /// as `DeleteLine` does per edge, then drop the points left with no
    /// triangle. Fails when no edge is inside or crosses it, or no triangle
    /// would be left. Returns how many triangles were removed.
    pub fn delete_lines_in_polygon(&mut self, poly: &[Point]) -> Result<usize> {
        if poly.len() < 3 || poly.iter().any(|p| !(p.n.is_finite() && p.e.is_finite())) {
            return err("the polygon needs at least 3 finite vertices");
        }
        let (mut lo, mut hi) = (Point::new(f64::INFINITY, f64::INFINITY), Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY));
        for p in poly {
            (lo.n, lo.e, hi.n, hi.e) = (lo.n.min(p.n), lo.e.min(p.e), hi.n.max(p.n), hi.e.max(p.e));
        }
        let hits = |a: Point, b: Point| {
            if a.n.max(b.n) < lo.n || a.n.min(b.n) > hi.n || a.e.max(b.e) < lo.e || a.e.min(b.e) > hi.e {
                return false;
            }
            let mid = Point::new((a.n + b.n) / 2.0, (a.e + b.e) / 2.0);
            in_polygon(poly, a) || in_polygon(poly, b) || in_polygon(poly, mid) || (0..poly.len()).any(|k| cross(a, b, poly[k], poly[(k + 1) % poly.len()]))
        };
        let pt = |i: u32| Point::new(self.vertices[i as usize][0], self.vertices[i as usize][1]);
        let gone: Vec<bool> = self.triangles.iter().map(|t| (0..3).any(|k| hits(pt(t[k]), pt(t[(k + 1) % 3])))).collect();
        let n = gone.iter().filter(|&&g| g).count();
        if n == 0 {
            return err("no surface line is inside the polygon or crosses it");
        }
        if n == self.triangles.len() {
            return err("that would remove the last triangle");
        }
        let mut k = 0;
        self.triangles.retain(|_| {
            k += 1;
            !gone[k - 1]
        });
        self.compact();
        Ok(n)
    }
}
