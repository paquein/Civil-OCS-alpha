// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// A grid over a TIN's triangles, for fast point and segment queries.
pub struct TinIndex<'a> {
    tin: &'a Tin,
    origin: (f64, f64),
    cell: f64,
    size: (usize, usize),
    cells: Vec<Vec<u32>>,
}

impl<'a> TinIndex<'a> {
    pub fn new(tin: &'a Tin) -> Self {
        let (mut lo, mut hi) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
        for v in &tin.vertices {
            lo = (lo.0.min(v[0]), lo.1.min(v[1]));
            hi = (hi.0.max(v[0]), hi.1.max(v[1]));
        }
        let area = ((hi.0 - lo.0) * (hi.1 - lo.1)).max(1e-9);
        // Never finer than 1/2048 of the longer side: a long thin or
        // collinear surface would otherwise want billions of cells.
        let span = (hi.0 - lo.0).max(hi.1 - lo.1).max(0.0);
        let cell = ((area / tin.triangles.len().max(1) as f64).sqrt().max(1e-6) * 2.0).max(span / 2048.0);
        let size = (((hi.0 - lo.0) / cell) as usize + 1, ((hi.1 - lo.1) / cell) as usize + 1);
        let mut cells = vec![Vec::new(); size.0 * size.1];
        for (k, t) in tin.triangles.iter().enumerate() {
            let vs = t.map(|i| tin.vertices[i as usize]);
            let (n0, n1) = (vs.iter().map(|v| v[0]).fold(f64::MAX, f64::min), vs.iter().map(|v| v[0]).fold(f64::MIN, f64::max));
            let (e0, e1) = (vs.iter().map(|v| v[1]).fold(f64::MAX, f64::min), vs.iter().map(|v| v[1]).fold(f64::MIN, f64::max));
            let (i0, i1) = (((n0 - lo.0) / cell) as usize, (((n1 - lo.0) / cell) as usize).min(size.0 - 1));
            let (j0, j1) = (((e0 - lo.1) / cell) as usize, (((e1 - lo.1) / cell) as usize).min(size.1 - 1));
            for i in i0..=i1 {
                for j in j0..=j1 {
                    cells[i * size.1 + j].push(k as u32);
                }
            }
        }
        Self { tin, origin: lo, cell, size, cells }
    }

    fn cell_of(&self, p: Point) -> Option<usize> {
        let (i, j) = ((p.n - self.origin.0) / self.cell, (p.e - self.origin.1) / self.cell);
        (i >= 0.0 && j >= 0.0 && (i as usize) < self.size.0 && (j as usize) < self.size.1).then(|| i as usize * self.size.1 + j as usize)
    }

    pub fn elevation_at(&self, p: Point) -> Option<f64> {
        let tin = self.tin;
        self.cells[self.cell_of(p)?].iter().find_map(|&k| {
            let t = tin.triangles[k as usize];
            let [a, b, c] = [0, 1, 2].map(|i| tin.corner(t, i));
            barycentric(p, a, b, c).map(|(u, v, w)| u * a[2] + v * b[2] + w * c[2])
        })
    }

    /// The triangle at `p`, if the surface covers it.
    pub fn triangle_at(&self, p: Point) -> Option<usize> {
        let tin = self.tin;
        self.cells[self.cell_of(p)?].iter().find_map(|&k| {
            let t = tin.triangles[k as usize];
            let [a, b, c] = [0, 1, 2].map(|i| tin.corner(t, i));
            barycentric(p, a, b, c).is_some().then_some(k as usize)
        })
    }

    /// Triangles whose cells the segment p → q's bounding box touches.
    pub(super) fn near(&self, p: Point, q: Point) -> Vec<u32> {
        let clamp = |x: f64, n: usize| (x.max(0.0) as usize).min(n - 1);
        let (i0, i1) = (clamp((p.n.min(q.n) - self.origin.0) / self.cell, self.size.0), clamp((p.n.max(q.n) - self.origin.0) / self.cell, self.size.0));
        let (j0, j1) = (clamp((p.e.min(q.e) - self.origin.1) / self.cell, self.size.1), clamp((p.e.max(q.e) - self.origin.1) / self.cell, self.size.1));
        let mut out = Vec::new();
        for i in i0..=i1 {
            for j in j0..=j1 {
                out.extend_from_slice(&self.cells[i * self.size.1 + j]);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Where segment p → q crosses triangle edges: (fraction along p → q,
    /// elevation on the edge).
    pub fn crossings(&self, p: Point, q: Point) -> Vec<(f64, f64)> {
        let tin = self.tin;
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for k in self.near(p, q) {
            let t = tin.triangles[k as usize];
            for m in 0..3 {
                let (i, j) = (t[m], t[(m + 1) % 3]);
                if !seen.insert((i.min(j), i.max(j))) {
                    continue;
                }
                let (a, b) = (tin.vertices[i as usize], tin.vertices[j as usize]);
                // p + s (q - p) = a + u (b - a)
                let (dx, dy, ex, ey) = (q.n - p.n, q.e - p.e, b[0] - a[0], b[1] - a[1]);
                let den = dx * ey - dy * ex;
                if den.abs() < 1e-15 {
                    continue;
                }
                let (fx, fy) = (a[0] - p.n, a[1] - p.e);
                let s = (fx * ey - fy * ex) / den;
                let u = (fx * dy - fy * dx) / den;
                if (0.0..=1.0).contains(&s) && (-1e-12..=1.0 + 1e-12).contains(&u) {
                    out.push((s, a[2] + u.clamp(0.0, 1.0) * (b[2] - a[2])));
                }
            }
        }
        out
    }
}

/// A surface profile along an alignment (Civil 3D's Create Profile from
/// Surface): a point wherever the alignment (at `offset`, right positive)
/// crosses a triangle edge, at the alignment's ends and, on curves, at
/// least every metre. Returns the runs of (internal station, elevation)
/// inside the surface; a new run starts after each stretch off it.
pub fn sample_alignment(a: &crate::alignment::Alignment, tin: &Tin, offset: f64) -> Result<Vec<Vec<(f64, f64)>>> {
    Ok(sample_chords(&TinIndex::new(tin), &a.chords(offset, 1.0)?))
}

/// The plan path of a line or polyline as (distance along it, point): the
/// first distance is 0 and the last is the path's length. Arcs are followed
/// in chords no longer than `step` metres (Civil 3D's Quick Profile, WS13).
pub fn path_chords(segs: &[crate::alignment::build::Segment], step: f64) -> Result<Vec<(f64, Point)>> {
    let geom = crate::alignment::build::from_segments(segs)?;
    let a = crate::alignment::Alignment::new(&crate::alignment::AlignmentData { coord_geom: geom, ..Default::default() })?;
    // An arc of a huge radius, or a path of thousands of kilometres, would
    // make a vector of billions of chords before anything could refuse it.
    if !(step > 0.0) || a.length / step > 2.0e6 {
        return err(format!("The path is {:.0} m long: more than 2 million samples at {step} m; pick a shorter path", a.length));
    }
    a.chords(0.0, step)
}

/// Runs of (distance, elevation) along a polyline given as (distance, point)
/// vertices: a point at each vertex inside the surface and wherever the
/// polyline crosses a triangle edge.
pub fn sample_chords(idx: &TinIndex, chords: &[(f64, Point)]) -> Vec<Vec<(f64, f64)>> {
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut open = false;
    let push = |runs: &mut Vec<Vec<(f64, f64)>>, open: &mut bool, s: f64, z: f64| {
        if !*open {
            runs.push(Vec::new());
            *open = true;
        }
        let r = runs.last_mut().unwrap();
        if r.last().is_none_or(|l| s - l.0 > 1e-6) {
            r.push((s, z));
        }
    };
    if let Some(z) = idx.elevation_at(chords[0].1) {
        push(&mut runs, &mut open, chords[0].0, z);
    }
    for w in chords.windows(2) {
        let ((s0, p), (s1, q)) = (w[0], w[1]);
        let mut cuts = idx.crossings(p, q);
        cuts.sort_by(|x, y| x.0.total_cmp(&y.0));
        // Pieces between cuts are inside one triangle or off the surface.
        let mut prev = 0.0;
        for (t, z) in cuts.into_iter().chain(std::iter::once((1.0, f64::NAN))) {
            if t - prev > 1e-9 {
                let m = (prev + t) / 2.0;
                let mid = Point::new(p.n + m * (q.n - p.n), p.e + m * (q.e - p.e));
                if idx.elevation_at(mid).is_none() {
                    open = false;
                }
            }
            let z = if z.is_nan() { idx.elevation_at(q) } else { Some(z) };
            if let Some(z) = z {
                push(&mut runs, &mut open, s0 + t * (s1 - s0), z);
            }
            prev = t;
        }
    }
    runs.retain(|r| r.len() >= 2);
    runs
}

/// The part of `tin` inside the closed polygon `poly` (plan), cut exactly
/// along it as a non-destructive boundary does: triangles split on the
/// polygon's edges, then only those inside kept. Used for bounded volumes.
pub fn bounded(tin: &Tin, poly: &[Point]) -> Tin {
    let mut t = tin.clone();
    t.cut_along(poly);
    t.clip(poly);
    t
}

#[cfg(test)]
mod cast_hunt_tests {
    use super::*;

    /// A triangle whose corners lie on one long line has no area; the index
    /// cell used to shrink to micrometres and want billions of cells.
    #[test]
    fn a_long_collinear_triangle_keeps_the_index_small() {
        let tin = Tin { vertices: vec![[0.0, 0.0, 0.0], [5e4, 0.0, 0.0], [1e5, 0.0, 0.0]], triangles: vec![[0, 1, 2]] };
        let idx = TinIndex::new(&tin);
        assert!(idx.elevation_at(Point::new(10.0, 10.0)).is_none());
    }
}
