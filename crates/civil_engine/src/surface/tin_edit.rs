// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

// Plan coordinates as x = easting, y = northing (counter-clockwise frame).
fn xy(v: [f64; 3]) -> (f64, f64) {
    (v[1], v[0])
}

pub(super) fn orient(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let (a, b, c) = (xy(a), xy(b), xy(c));
    (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
}

/// Positive when d is inside the circle through counter-clockwise a b c.
pub(super) fn in_circle(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> f64 {
    let [a, b, c, d] = [a, b, c, d].map(xy);
    let (adx, ady, bdx, bdy, cdx, cdy) = (a.0 - d.0, a.1 - d.1, b.0 - d.0, b.1 - d.1, c.0 - d.0, c.1 - d.1);
    (adx * adx + ady * ady) * (bdx * cdy - cdx * bdy) - (bdx * bdx + bdy * bdy) * (adx * cdy - cdx * ady)
        + (cdx * cdx + cdy * cdy) * (adx * bdy - bdx * ady)
}

impl Tin {
    /// Apply an edit. A paste fails here: use `apply_with`.
    pub fn apply(&mut self, e: &SurfaceEdit) -> Result<()> {
        self.apply_with(e, &no_surfaces)
    }

    /// Apply an edit, with `surfaces` giving the TIN a paste names.
    pub fn apply_with(&mut self, e: &SurfaceEdit, surfaces: SurfaceLookup) -> Result<()> {
        match *e {
            SurfaceEdit::AddPoint { n, e, z } => self.add_point(Point::new(n, e), z),
            SurfaceEdit::DeletePoint { n, e } => self.delete_point(Point::new(n, e)),
            SurfaceEdit::SwapEdge { n, e } => self.swap_edge(Point::new(n, e)),
            SurfaceEdit::DeleteLine { n, e } => self.delete_line(Point::new(n, e)),
            SurfaceEdit::Smooth { iterations, lambda } => self.smooth(iterations, lambda).map(|_| ()),
            SurfaceEdit::Raise { dz } => self.raise(dz),
            SurfaceEdit::SetElev { n, e, z } => self.set_elev(Point::new(n, e), z).map(|_| ()),
            SurfaceEdit::DeleteInPolygon { ref poly } => self.delete_in_polygon(poly).map(|_| ()),
            SurfaceEdit::Paste { ref surface } => {
                let other = surfaces(surface).ok_or_else(|| crate::Error(format!("surface '{surface}' is not in the project")))?;
                self.paste(&other)
            }
            SurfaceEdit::Simplify { max_dz, keep, ref region } => self.simplify(max_dz, keep, region.as_deref(), &[]).map(|_| ()),
            SurfaceEdit::NaturalSmooth { method, ref region } => self.smooth_natural(method, region.as_deref(), &[]).map(|_| ()),
            SurfaceEdit::KrigeSmooth { method, ref region, ref variogram } => self.smooth_krige(method, region.as_deref(), &[], variogram).map(|_| ()),
            SurfaceEdit::MinimizeFlat { fill_gaps, swap_edges, flat_tris, flat_edges } => {
                self.minimize_flat(super::FlatOptions { fill_gaps, swap_edges, flat_tris, flat_edges }, &[], &[]).map(|_| ())
            }
            SurfaceEdit::AddLine { a, b } => self.add_line(Point::new(a[0], a[1]), Point::new(b[0], b[1]), &[]).map(|_| ()),
            SurfaceEdit::DeleteLinesInPolygon { ref poly } => self.delete_lines_in_polygon(poly).map(|_| ()),
        }
    }

    /// Civil 3D's Simplify Surface by point removal. Interior vertices
    /// (inside `region` when given; never on the border or on one of
    /// `lines`, the breaklines and contours in plan) are removed one at a
    /// time, the least change first: each removal fills the hole as
    /// `DeletePoint` does, and is allowed only when the new triangles are
    /// within `max_dz` of the removed vertex and of every point removed
    /// before under them, so no removed point ends up more than `max_dz`
    /// off the result. With `keep` (%), stops when that share of the
    /// candidate area's points (all points, or those in `region`) is left.
    /// Returns how many points were removed (0 when none could be).
    pub fn simplify(&mut self, max_dz: f64, keep: Option<f64>, region: Option<&[Point]>, lines: &[Vec<Point>]) -> Result<usize> {
        if !(max_dz.is_finite() && max_dz >= 0.0) {
            return err("the maximum change in elevation must be 0 or more");
        }
        if let Some(k) = keep {
            if !(k.is_finite() && (0.0..=100.0).contains(&k)) {
                return err("the percentage of points to keep must be from 0 to 100");
            }
        }
        if let Some(r) = region {
            if r.len() < 3 || r.iter().any(|p| !(p.n.is_finite() && p.e.is_finite())) {
                return err("the polygon needs at least 3 finite vertices");
            }
        }
        let nv = self.vertices.len();
        let mut tris: Vec<Option<[u32; 3]>> = self.triangles.iter().copied().map(Some).collect();
        let mut star: Vec<Vec<usize>> = vec![Vec::new(); nv];
        for (k, t) in self.triangles.iter().enumerate() {
            for &i in t {
                star[i as usize].push(k);
            }
        }
        let on_line = |p: Point| lines.iter().any(|l| match l.len() {
            0 => false,
            1 => p.distance(l[0]) < ON,
            _ => l.windows(2).any(|w| seg_dist(p, w[0], w[1]) < ON),
        });
        let pt = |v: [f64; 3]| Point::new(v[0], v[1]);
        let in_area: Vec<bool> = (0..nv).map(|i| !star[i].is_empty() && region.is_none_or(|r| in_polygon(r, pt(self.vertices[i])))).collect();
        let candidate: Vec<bool> = (0..nv).map(|i| in_area[i] && !on_line(pt(self.vertices[i]))).collect();
        let total = in_area.iter().filter(|&&b| b).count();
        let floor = keep.map_or(0, |k| (k / 100.0 * total as f64).ceil() as usize);
        let mut left = total;
        // Points already removed, by the triangle they lie in.
        let mut bucket: Vec<Vec<[f64; 3]>> = vec![Vec::new(); tris.len()];
        let mut generation = vec![0u32; nv];
        let mut heap = std::collections::BinaryHeap::new();
        for v in (0..nv).filter(|&v| candidate[v]) {
            if let Some(tr) = self.removal(&tris, &star[v], &bucket, v as u32) {
                heap.push(std::cmp::Reverse((tr.error.to_bits(), v as u32, 0u32)));
            }
        }
        let mut removed = 0;
        while left > floor {
            let Some(std::cmp::Reverse((bits, v, g))) = heap.pop() else { break };
            if g != generation[v as usize] {
                continue;
            }
            if f64::from_bits(bits) > max_dz {
                break;
            }
            let vi = v as usize;
            let Some(tr) = self.removal(&tris, &star[vi], &bucket, v) else { continue };
            for k in std::mem::take(&mut star[vi]) {
                let t = tris[k].take().unwrap();
                for &i in t.iter().filter(|&&i| i != v) {
                    star[i as usize].retain(|&q| q != k);
                }
                bucket[k].clear();
            }
            for (t, pts) in tr.triangles.into_iter().zip(tr.points) {
                let k = tris.len();
                tris.push(Some(t));
                bucket.push(pts);
                for &i in &t {
                    star[i as usize].push(k);
                }
            }
            removed += 1;
            left -= 1;
            for &i in &tr.ring {
                let i = i as usize;
                generation[i] += 1;
                if candidate[i] {
                    if let Some(t) = self.removal(&tris, &star[i], &bucket, i as u32) {
                        heap.push(std::cmp::Reverse((t.error.to_bits(), i as u32, generation[i])));
                    }
                }
            }
        }
        self.triangles = tris.into_iter().flatten().collect();
        self.compact();
        Ok(removed)
    }

    /// What removing interior vertex `v` (its triangles `star`) would do:
    /// the triangles filling the hole, the removed points (`v` and those
    /// in `bucket`) each lies in, and the largest change in elevation at
    /// them. `None` on the border or when the hole can't be filled.
    fn removal(&self, tris: &[Option<[u32; 3]>], star: &[usize], bucket: &[Vec<[f64; 3]>], v: u32) -> Option<Removal> {
        let mut ring: Vec<(u32, u32)> = Vec::with_capacity(star.len());
        for &k in star {
            let t = tris[k]?;
            let j = t.iter().position(|&i| i == v)?;
            ring.push((t[(j + 1) % 3], t[(j + 2) % 3]));
        }
        if ring.len() < 3 {
            return None;
        }
        let mut poly = vec![ring[0].0, ring[0].1];
        loop {
            let e = ring.iter().find(|e| e.0 == *poly.last().unwrap())?;
            if e.1 == poly[0] {
                break;
            }
            if poly.len() >= ring.len() {
                return None;
            }
            poly.push(e.1);
        }
        if poly.len() != ring.len() {
            return None;
        }
        // Fill the hole in a small TIN: vertex 0 is v, 1.. the ring.
        let mut local = Tin { vertices: std::iter::once(self.vertices[v as usize]).chain(poly.iter().map(|&i| self.vertices[i as usize])).collect(), triangles: Vec::new() };
        local.fill((1..=poly.len() as u32).collect());
        if local.triangles.len() != poly.len() - 2 {
            return None;
        }
        let mut points: Vec<Vec<[f64; 3]>> = vec![Vec::new(); local.triangles.len()];
        let mut error: f64 = 0.0;
        let others = star.iter().flat_map(|&k| bucket[k].iter().copied());
        for p in std::iter::once(self.vertices[v as usize]).chain(others) {
            // The triangle holding p (the least outside one, for rounding).
            let (k, z) = local
                .triangles
                .iter()
                .enumerate()
                .map(|(k, t)| {
                    let c = t.map(|i| local.vertices[i as usize]);
                    (k, inside_by(c, Point::new(p[0], p[1])), plane_z(c, Point::new(p[0], p[1])))
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _, z)| (k, z))?;
            error = error.max((z - p[2]).abs());
            points[k].push(p);
        }
        let triangles = local.triangles.iter().map(|t| t.map(|i| poly[i as usize - 1])).collect();
        Some(Removal { triangles, points, error, ring: poly })
    }

    fn raise(&mut self, dz: f64) -> Result<()> {
        if !dz.is_finite() {
            return err("the change in elevation is not a number");
        }
        for v in &mut self.vertices {
            v[2] += dz;
        }
        Ok(())
    }

    /// The vertex nearest p in plan, with its distance.
    pub fn nearest_vertex(&self, p: Point) -> Option<(usize, f64)> {
        self.vertices.iter().enumerate().map(|(i, v)| (i, (v[0] - p.n).hypot(v[1] - p.e))).min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Set the elevation of the vertex nearest p (within
    /// [`SET_ELEV_REACH`]). Returns its index.
    pub fn set_elev(&mut self, p: Point, z: f64) -> Result<usize> {
        if !z.is_finite() {
            return err("the elevation is not a number");
        }
        let (i, d) = self.nearest_vertex(p).ok_or_else(|| crate::Error("the surface has no points".into()))?;
        if d > SET_ELEV_REACH {
            return err(format!("no surface point within {SET_ELEV_REACH} m (nearest is {d:.3} m away)"));
        }
        self.vertices[i][2] = z;
        Ok(i)
    }

    /// Remove every vertex inside `poly`, one at a time as `DeletePoint`
    /// does (the hole round each is filled, or left open on the boundary).
    /// Fails when none is inside or no triangle would be left. Returns how
    /// many were removed.
    pub fn delete_in_polygon(&mut self, poly: &[Point]) -> Result<usize> {
        if poly.len() < 3 || poly.iter().any(|p| !(p.n.is_finite() && p.e.is_finite())) {
            return err("the polygon needs at least 3 finite vertices");
        }
        let inside = |v: &[f64; 3]| in_polygon(poly, Point::new(v[0], v[1]));
        if !self.vertices.iter().any(inside) {
            return err("no surface point is inside the polygon");
        }
        let mut copy = self.clone();
        // Vertex numbers change after each removal, so look again each time.
        while let Some(vi) = copy.vertices.iter().position(inside) {
            copy.delete_vertex(vi as u32);
            if copy.triangles.is_empty() {
                return err("that would remove the last triangle");
            }
        }
        // Points left with no triangle when an edge hole opened go too.
        let removed = self.vertices.len() - copy.vertices.len();
        *self = copy;
        Ok(removed)
    }

    /// Laplacian ("umbrella") smoothing of the elevations, as Road's Smooth
    /// Terrain does it through FreeCAD's `Mesh.smooth()` (MeshCore
    /// `LaplaceSmoothing::Umbrella`, src/Mod/Mesh/App/Core/Smoothing.cpp;
    /// defaults 1 iteration, lambda [`SMOOTH_LAMBDA`]). Each pass visits the
    /// vertices in order and moves each one by
    /// `lambda × (mean of its neighbours − itself)`, in place, so later
    /// vertices see the already moved ones. Border vertices (fewer
    /// triangles than neighbours) and vertices with fewer than 3 neighbours
    /// stay put.
    ///
    /// Difference from Road: FreeCAD moves X and Y too, which shifts
    /// surveyed points in plan, pulls them off their breaklines and shrinks
    /// the surface; here only Z changes. FreeCAD also rounds to 32-bit
    /// floats; we keep 64. Returns how many vertices were smoothed per pass.
    pub fn smooth(&mut self, iterations: u32, lambda: f64) -> Result<usize> {
        if !(lambda.is_finite() && lambda > 0.0) {
            return err("the smoothing factor (lambda) must be above 0");
        }
        if !(1..=MAX_SMOOTH_ITERATIONS).contains(&iterations) {
            return err(format!("iterations must be 1 to {MAX_SMOOTH_ITERATIONS}"));
        }
        let n = self.vertices.len();
        let mut neighbours = vec![std::collections::BTreeSet::<u32>::new(); n];
        let mut facets = vec![0usize; n];
        for t in &self.triangles {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                neighbours[a as usize].insert(b);
                neighbours[b as usize].insert(a);
                facets[t[k] as usize] += 1;
            }
        }
        let inner: Vec<usize> = (0..n).filter(|&i| neighbours[i].len() >= 3 && neighbours[i].len() == facets[i]).collect();
        for _ in 0..iterations {
            for &i in &inner {
                let w = 1.0 / neighbours[i].len() as f64;
                let z = self.vertices[i][2];
                let del: f64 = neighbours[i].iter().map(|&j| w * (self.vertices[j as usize][2] - z)).sum();
                self.vertices[i][2] = z + lambda * del;
            }
        }
        Ok(inner.len())
    }

    pub(super) fn triangle_at(&self, p: Point) -> Result<usize> {
        self.triangles
            .iter()
            .position(|&t| barycentric(p, self.corner(t, 0), self.corner(t, 1), self.corner(t, 2)).is_some())
            .ok_or_else(|| crate::Error("the point is outside the surface".into()))
    }

    /// Index of the triangle with directed edge u → v.
    /// Civil 3D's "minimize flat areas", its edge-swapping part: a triangle
    /// whose three corners lie on one contour (`contour_of` each vertex) is
    /// swapped with a neighbour across an edge that isn't `fixed` (a
    /// contour or breakline segment), when the two make a convex
    /// quadrilateral and the neighbour's far corner is off that contour.
    /// Returns (swaps made, flat triangles left).
    pub fn swap_flat(&mut self, contour_of: &[Option<usize>], fixed: &std::collections::HashSet<(u32, u32)>) -> (usize, usize) {
        let flat = |t: &[u32; 3]| {
            let c = contour_of[t[0] as usize];
            c.is_some() && t.iter().all(|&i| contour_of[i as usize] == c)
        };
        let mut swaps = 0;
        // Each swap removes a flat triangle and makes none, so this ends.
        'again: loop {
            for ti in 0..self.triangles.len() {
                let t = self.triangles[ti];
                if !flat(&t) {
                    continue;
                }
                for k in 0..3 {
                    let (u, v, pp) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                    if fixed.contains(&(u.min(v), u.max(v))) {
                        continue;
                    }
                    let Some(oi) = self.with_edge(v, u) else { continue };
                    let x = self.triangles[oi].into_iter().find(|&i| i != u && i != v).unwrap();
                    if contour_of[x as usize].is_some() && contour_of[x as usize] == contour_of[u as usize] {
                        continue;
                    }
                    let vx = |i: u32| self.vertices[i as usize];
                    if orient(vx(u), vx(x), vx(pp)) <= 1e-12 || orient(vx(x), vx(v), vx(pp)) <= 1e-12 {
                        continue;
                    }
                    self.triangles[ti] = [u, x, pp];
                    self.triangles[oi] = [x, v, pp];
                    swaps += 1;
                    continue 'again;
                }
            }
            break;
        }
        (swaps, self.triangles.iter().filter(|t| flat(t)).count())
    }

    pub(super) fn with_edge(&self, u: u32, v: u32) -> Option<usize> {
        self.triangles.iter().position(|t| (0..3).any(|k| t[k] == u && t[(k + 1) % 3] == v))
    }

    /// The edge (directed as in triangle `ti`) nearest p.
    fn nearest_edge(&self, ti: usize, p: Point) -> (u32, u32) {
        let t = self.triangles[ti];
        let pt = |i: u32| Point::new(self.vertices[i as usize][0], self.vertices[i as usize][1]);
        (0..3)
            .map(|k| (t[k], t[(k + 1) % 3]))
            .min_by(|&(a, b), &(c, d)| seg_dist(p, pt(a), pt(b)).total_cmp(&seg_dist(p, pt(c), pt(d))))
            .unwrap()
    }

    fn add_point(&mut self, p: Point, z: f64) -> Result<()> {
        if !z.is_finite() {
            return err("the elevation is not a number");
        }
        let ti = self.triangle_at(p)?;
        let [a, b, c] = self.triangles[ti];
        let q = [p.n, p.e, z];
        if [a, b, c].iter().any(|&i| { let v = self.vertices[i as usize]; (v[0] - p.n).hypot(v[1] - p.e) < 1e-6 }) {
            return err("a surface point is already there");
        }
        let pi = self.vertices.len() as u32;
        self.vertices.push(q);
        self.triangles.swap_remove(ti);
        // On an edge, a corner of the split would have no area: split the
        // triangles on both sides of that edge instead.
        let (pa, pb, pc) = (self.vertices[a as usize], self.vertices[b as usize], self.vertices[c as usize]);
        let on = [(a, b, orient(pa, pb, q)), (b, c, orient(pb, pc, q)), (c, a, orient(pc, pa, q))];
        let mut todo = Vec::new();
        if let Some(&(u, v, _)) = on.iter().find(|x| x.2.abs() < 1e-9) {
            let w = [a, b, c].into_iter().find(|&i| i != u && i != v).unwrap();
            self.triangles.push([v, w, pi]);
            self.triangles.push([w, u, pi]);
            todo.extend([(v, w), (w, u)]);
            if let Some(oi) = self.with_edge(v, u) {
                let o = self.triangles.swap_remove(oi);
                let x = o.into_iter().find(|&i| i != u && i != v).unwrap();
                self.triangles.push([u, x, pi]);
                self.triangles.push([x, v, pi]);
                todo.extend([(u, x), (x, v)]);
            }
        } else {
            self.triangles.extend([[a, b, pi], [b, c, pi], [c, a, pi]]);
            todo.extend([(a, b), (b, c), (c, a)]);
        }
        // Lawson flips: each edge facing p is checked against the triangle
        // across it.
        while let Some((u, v)) = todo.pop() {
            let Some(oi) = self.with_edge(v, u) else { continue };
            let o = self.triangles[oi];
            let x = o.into_iter().find(|&i| i != u && i != v).unwrap();
            let (vu, vv, vx) = (self.vertices[u as usize], self.vertices[v as usize], self.vertices[x as usize]);
            if in_circle(vu, vv, q, vx) > 1e-12 {
                let ti = self.with_edge(u, v).unwrap();
                self.triangles[ti] = [u, x, pi];
                self.triangles[oi] = [x, v, pi];
                todo.extend([(u, x), (x, v)]);
            }
        }
        Ok(())
    }

    fn delete_point(&mut self, p: Point) -> Result<()> {
        let ti = self.triangle_at(p)?;
        let t = self.triangles[ti];
        let d = |i: u32| { let v = self.vertices[i as usize]; (v[0] - p.n).hypot(v[1] - p.e) };
        let vi = *t.iter().min_by(|&&a, &&b| d(a).total_cmp(&d(b))).unwrap();
        self.delete_vertex(vi);
        Ok(())
    }

    /// Remove vertex `vi` and the triangles round it, fill the hole when it
    /// is closed, and renumber.
    fn delete_vertex(&mut self, vi: u32) {
        // The ring of neighbours, as directed edges a → b of the triangles
        // (vi, a, b) round the vertex.
        let mut ring: Vec<(u32, u32)> = Vec::new();
        if !self.triangles.iter().any(|t| t.contains(&vi)) {
            self.compact();
            return;
        }
        self.triangles.retain(|t| {
            if let Some(k) = t.iter().position(|&i| i == vi) {
                ring.push((t[(k + 1) % 3], t[(k + 2) % 3]));
                false
            } else {
                true
            }
        });
        // Chain the ring; closed when the vertex was inside the surface.
        let mut poly = vec![ring[0].0, ring[0].1];
        let mut closed = false;
        while poly.len() <= ring.len() {
            match ring.iter().find(|e| e.0 == *poly.last().unwrap()) {
                Some(e) if e.1 == poly[0] => {
                    closed = true;
                    break;
                }
                Some(e) => poly.push(e.1),
                None => break,
            }
        }
        if closed && poly.len() == ring.len() {
            self.fill(poly);
        }
        self.compact();
    }

    /// Fill a counter-clockwise polygon by ear clipping, then flip the new
    /// edges until the triangles are Delaunay.
    fn fill(&mut self, mut poly: Vec<u32>) {
        let first = self.triangles.len();
        let v = |i: u32| self.vertices[i as usize];
        let mut guard = 0;
        while poly.len() > 3 && guard < 10_000 {
            guard += 1;
            let n = poly.len();
            let ear = (0..n).find(|&k| {
                let (a, b, c) = (poly[(k + n - 1) % n], poly[k], poly[(k + 1) % n]);
                orient(v(a), v(b), v(c)) > 1e-12
                    && poly.iter().all(|&o| o == a || o == b || o == c || !(orient(v(a), v(b), v(o)) >= 0.0 && orient(v(b), v(c), v(o)) >= 0.0 && orient(v(c), v(a), v(o)) >= 0.0))
            });
            let Some(k) = ear else { break };
            let (a, b, c) = (poly[(k + n - 1) % n], poly[k], poly[(k + 1) % n]);
            self.triangles.push([a, b, c]);
            poly.remove(k);
        }
        if poly.len() == 3 && orient(v(poly[0]), v(poly[1]), v(poly[2])) > 1e-12 {
            self.triangles.push([poly[0], poly[1], poly[2]]);
        }
        // Flip non-Delaunay edges between the new triangles.
        for _ in 0..100 {
            let mut flipped = false;
            for ti in first..self.triangles.len() {
                for k in 0..3 {
                    let t = self.triangles[ti];
                    let (u, w) = (t[k], t[(k + 1) % 3]);
                    let p = t[(k + 2) % 3];
                    let Some(oi) = self.with_edge(w, u).filter(|&oi| oi >= first) else { continue };
                    let x = self.triangles[oi].into_iter().find(|&i| i != u && i != w).unwrap();
                    if in_circle(v(u), v(w), v(p), v(x)) > 1e-9 && orient(v(u), v(x), v(p)) > 1e-12 && orient(v(x), v(w), v(p)) > 1e-12 {
                        self.triangles[ti] = [u, x, p];
                        self.triangles[oi] = [x, w, p];
                        flipped = true;
                    }
                }
            }
            if !flipped {
                break;
            }
        }
    }

    fn swap_edge(&mut self, p: Point) -> Result<()> {
        let ti = self.triangle_at(p)?;
        let (u, v) = self.nearest_edge(ti, p);
        let oi = self.with_edge(v, u).ok_or_else(|| crate::Error("that edge is on the boundary".into()))?;
        let pp = self.triangles[ti].into_iter().find(|&i| i != u && i != v).unwrap();
        let x = self.triangles[oi].into_iter().find(|&i| i != u && i != v).unwrap();
        let vx = |i: u32| self.vertices[i as usize];
        if orient(vx(u), vx(x), vx(pp)) <= 1e-12 || orient(vx(x), vx(v), vx(pp)) <= 1e-12 {
            return err("the two triangles do not form a convex quadrilateral");
        }
        self.triangles[ti] = [u, x, pp];
        self.triangles[oi] = [x, v, pp];
        Ok(())
    }

    fn delete_line(&mut self, p: Point) -> Result<()> {
        let ti = self.triangle_at(p)?;
        let (u, v) = self.nearest_edge(ti, p);
        let other = self.with_edge(v, u);
        let mut gone = vec![ti];
        gone.extend(other);
        gone.sort_unstable();
        for i in gone.into_iter().rev() {
            self.triangles.swap_remove(i);
        }
        if self.triangles.is_empty() {
            return err("that would remove the last triangle");
        }
        self.compact();
        Ok(())
    }

    /// Drop vertices no triangle uses, renumbering the rest.
    /// Keep only the triangles whose centroid is inside `boundary` (a closed
    /// polygon in plan), as a Civil 3D outer boundary does.
    pub fn clip(&mut self, boundary: &[Point]) {
        self.clip_many(std::slice::from_ref(&boundary.to_vec()));
    }

    /// As `clip`, keeping the triangles inside any of the boundaries.
    pub fn clip_many(&mut self, boundaries: &[Vec<Point>]) {
        let inside = |p: Point| boundaries.iter().any(|b| in_polygon(b, p));
        let v = &self.vertices;
        self.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| v[i as usize]);
            inside(Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0))
        });
        self.compact();
    }

    /// Remove triangles with next to no plan area ([`plan_degenerate`]) and
    /// the vertices only they used; returns how many went. A straight line
    /// of points on the hull (a corridor's first or last section) comes out
    /// of the triangulator as zero-width slivers when float rounding puts
    /// the points a hair off the line, and a sliver is a vertical face.
    pub fn drop_slivers(&mut self) -> usize {
        let before = self.triangles.len();
        let v = &self.vertices;
        self.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| v[i as usize]);
            !plan_degenerate(a, b, c)
        });
        let gone = before - self.triangles.len();
        if gone > 0 {
            self.compact();
        }
        gone
    }

    pub(crate) fn compact(&mut self) {
        let mut used = vec![false; self.vertices.len()];
        for t in &self.triangles {
            for &i in t {
                used[i as usize] = true;
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut map = vec![0u32; used.len()];
        let mut kept = Vec::new();
        for (i, v) in self.vertices.iter().enumerate() {
            if used[i] {
                map[i] = kept.len() as u32;
                kept.push(*v);
            }
        }
        self.vertices = kept;
        for t in &mut self.triangles {
            *t = t.map(|i| map[i as usize]);
        }
    }
}

/// Distance below which plan positions are the same point, and a point is
/// on a line (m).
pub(super) const ON: f64 = 1e-6;

impl Tin {
    /// Apply surface boundaries in list order (Civil 3D's order of
    /// operations): first each non-destructive one is cut into the
    /// triangles, then every triangle is kept or dropped by its centroid.
    /// A triangle is kept when it is inside the outer boundary (or there is
    /// none) and the last hide or show boundary containing it, if any, is a
    /// show. Visibility is worked out in one pass against the triangles as
    /// they are before any hide, so a show inside a hide puts triangles
    /// back. With several outer boundaries only the last counts, as in
    /// Civil 3D, and a warning says so.
    pub fn apply_boundaries(&mut self, boundaries: &[Boundary]) -> Result<Vec<String>> {
        let mut warnings = Vec::new();
        if boundaries.is_empty() {
            return Ok(warnings);
        }
        let last_outer = boundaries.iter().rposition(|b| b.kind == BoundaryKind::Outer);
        let outers = boundaries.iter().filter(|b| b.kind == BoundaryKind::Outer).count();
        if outers > 1 {
            let name = &boundaries[last_outer.unwrap()].name;
            warnings.push(format!("{outers} outer boundaries: only the last one ('{name}') is used, as in Civil 3D"));
        }
        let active: Vec<&Boundary> = boundaries.iter().enumerate().filter(|&(i, b)| b.kind != BoundaryKind::Outer || Some(i) == last_outer).map(|(_, b)| b).collect();
        for b in active.iter().filter(|b| b.non_destructive) {
            self.cut_along(&b.points);
        }
        let outer = active.iter().find(|b| b.kind == BoundaryKind::Outer);
        let visible = |c: Point| {
            outer.is_none_or(|o| o.contains(c))
                && active.iter().rev().filter(|b| b.kind != BoundaryKind::Outer).find(|b| b.contains(c)).is_none_or(|b| b.kind == BoundaryKind::Show)
        };
        let v = &self.vertices;
        let kept: Vec<[u32; 3]> = self
            .triangles
            .iter()
            .copied()
            .filter(|t| {
                let [a, b, c] = t.map(|i| v[i as usize]);
                visible(Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0))
            })
            .collect();
        if kept.is_empty() {
            return err("No triangles are left inside the boundaries");
        }
        self.triangles = kept;
        self.compact();
        Ok(warnings)
    }

    /// Cut the triangles along the closed polygon `poly` so that every
    /// polygon edge runs along triangle edges, without moving or flipping
    /// anything else: its vertices that lie on the surface become vertices
    /// (z from the surface), then each triangle a polygon edge crosses is
    /// split where the edge crosses it (z on the triangle's plane). Where
    /// the polygon leaves the surface, the crossings with the outer edges
    /// are the new vertices.
    /// As `cut_along`, for an open line (no closing segment).
    pub fn cut_along_open(&mut self, line: &[Point]) {
        for &p in line {
            self.insert_on_surface(p);
        }
        for w in line.windows(2) {
            self.split_by_segment(w[0], w[1]);
        }
    }

    pub fn cut_along(&mut self, poly: &[Point]) {
        for &p in poly {
            self.insert_on_surface(p);
        }
        for k in 0..poly.len() {
            self.split_by_segment(poly[k], poly[(k + 1) % poly.len()]);
        }
    }

    /// Insert `p` as a vertex where it lies on the surface: inside a
    /// triangle (split in 3) or on an edge (both triangles split in 2).
    /// Nothing when it is outside, or at an existing vertex.
    fn insert_on_surface(&mut self, p: Point) {
        let pt = |v: [f64; 3]| Point::new(v[0], v[1]);
        let Some(k) = self.triangles.iter().position(|&t| {
            let [a, b, c] = t.map(|i| self.vertices[i as usize]);
            barycentric(p, a, b, c).is_some() || (0..3).any(|j| seg_dist(p, pt([a, b, c][j]), pt([a, b, c][(j + 1) % 3])) < ON)
        }) else {
            return;
        };
        let t = self.triangles[k];
        let corners = t.map(|i| self.vertices[i as usize]);
        if corners.iter().any(|&v| pt(v).distance(p) < ON) {
            return;
        }
        let z = plane_z(corners, p);
        let new = self.vertices.len() as u32;
        self.vertices.push([p.n, p.e, z]);
        match (0..3).find(|&j| seg_dist(p, pt(corners[j]), pt(corners[(j + 1) % 3])) < ON) {
            Some(j) => {
                // On edge t[j]–t[j+1]: split this triangle and its neighbour across that edge.
                let (a, b) = (t[j], t[(j + 1) % 3]);
                self.split_edge_triangle(k, a, b, new);
                if let Some(m) = self.triangles.iter().position(|u| (0..3).any(|i| u[i] == b && u[(i + 1) % 3] == a)) {
                    self.split_edge_triangle(m, b, a, new);
                }
            }
            None => {
                let [a, b, c] = t;
                self.triangles[k] = [a, b, new];
                self.triangles.push([b, c, new]);
                self.triangles.push([c, a, new]);
            }
        }
    }

    /// Split triangle `k`, whose counter-clockwise edge `a`→`b` holds the
    /// new vertex `m`, into two.
    fn split_edge_triangle(&mut self, k: usize, a: u32, b: u32, m: u32) {
        let t = self.triangles[k];
        let c = t.into_iter().find(|&i| i != a && i != b).expect("a triangle has a third corner");
        self.triangles[k] = [a, m, c];
        self.triangles.push([m, b, c]);
    }

    /// Split every triangle whose inside the segment a–b crosses, along it.
    fn split_by_segment(&mut self, a: Point, b: Point) {
        let len = a.distance(b);
        if len < ON {
            return;
        }
        let (dn, de) = ((b.n - a.n) / len, (b.e - a.e) / len);
        // Signed distance left of a→b (in the x = e, y = n frame), and the position along it.
        let side = |v: [f64; 3]| de * (v[0] - a.n) - dn * (v[1] - a.e);
        let along = |n: f64, e: f64| (n - a.n) * dn + (e - a.e) * de;
        let sign = |d: f64| if d > ON { 1 } else if d < -ON { -1 } else { 0 };
        let mut on_edge: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
        let mut out = Vec::with_capacity(self.triangles.len());
        for t in std::mem::take(&mut self.triangles) {
            let corners = t.map(|i| self.vertices[i as usize]);
            let d = corners.map(side);
            let sg = d.map(sign);
            if !(sg.contains(&1) && sg.contains(&-1)) {
                out.push(t);
                continue;
            }
            // Where the line runs through the triangle, and whether the segment covers any of it.
            let mut ts: Vec<f64> = Vec::new();
            for j in 0..3 {
                let k = (j + 1) % 3;
                if sg[j] == 0 {
                    ts.push(along(corners[j][0], corners[j][1]));
                }
                if sg[j] * sg[k] < 0 {
                    let s = d[j] / (d[j] - d[k]);
                    ts.push(along(corners[j][0] + s * (corners[k][0] - corners[j][0]), corners[j][1] + s * (corners[k][1] - corners[j][1])));
                }
            }
            let (t0, t1) = ts.iter().fold((f64::MAX, f64::MIN), |m, &x| (m.0.min(x), m.1.max(x)));
            if t1.min(len) - t0.max(0.0) <= ON {
                out.push(t);
                continue;
            }
            // The triangle's outline with the two points on the line; each side becomes triangles.
            let mut ring: Vec<(u32, bool)> = Vec::with_capacity(5);
            for j in 0..3 {
                let k = (j + 1) % 3;
                ring.push((t[j], sg[j] == 0));
                if sg[j] * sg[k] < 0 {
                    let (lo, hi) = if t[j] < t[k] { (j, k) } else { (k, j) };
                    let key = (t[lo], t[hi]);
                    let m = *on_edge.entry(key).or_insert_with(|| {
                        let s = d[lo] / (d[lo] - d[hi]);
                        let (p, q) = (corners[lo], corners[hi]);
                        self.vertices.push([p[0] + s * (q[0] - p[0]), p[1] + s * (q[1] - p[1]), p[2] + s * (q[2] - p[2])]);
                        (self.vertices.len() - 1) as u32
                    });
                    ring.push((m, true));
                }
            }
            let cuts: Vec<usize> = (0..ring.len()).filter(|&i| ring[i].1).collect();
            let (i0, i1) = (cuts[0], cuts[1]);
            let n = ring.len();
            for (from, to) in [(i0, i1), (i1, i0)] {
                let mut piece = vec![ring[from].0];
                let mut i = from;
                while i != to {
                    i = (i + 1) % n;
                    piece.push(ring[i].0);
                }
                for w in 1..piece.len() - 1 {
                    out.push([piece[0], piece[w], piece[w + 1]]);
                }
            }
        }
        self.triangles = out;
    }

    /// The closed outlines of the TIN, as vertex loops along its border
    /// edges (each directed as in its triangle): outer borders run
    /// counter-clockwise, holes clockwise.
    pub fn border_loops(&self) -> Vec<Vec<u32>> {
        let edges: std::collections::BTreeSet<(u32, u32)> = self.triangles.iter().flat_map(|t| (0..3).map(move |k| (t[k], t[(k + 1) % 3]))).collect();
        let mut next: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
        for &(u, v) in &edges {
            if !edges.contains(&(v, u)) {
                next.entry(u).or_default().push(v);
            }
        }
        let mut loops = Vec::new();
        while let Some((&start, _)) = next.iter().find(|(_, v)| !v.is_empty()) {
            let mut lp = vec![start];
            let mut at = start;
            while let Some(v) = next.get_mut(&at).and_then(|v| v.pop()) {
                if v == start {
                    break;
                }
                lp.push(v);
                at = v;
            }
            if lp.len() >= 3 {
                loops.push(lp);
            }
        }
        loops
    }

    /// Civil 3D's Paste Surface: inside each outer border of `other`, this
    /// TIN's triangles are replaced by `other`'s; outside, they stay. This
    /// TIN is first cut along the border (`cut_along`), so the seam is
    /// stitched: every vertex on it is shared by both sides, and takes
    /// `other`'s elevation there (`other`'s border edges are split at this
    /// TIN's crossings). Parts of `other` off this TIN extend it. Holes in
    /// `other` are left open.
    pub fn paste(&mut self, other: &Tin) -> Result<()> {
        if other.triangles.is_empty() {
            return err("the pasted surface has no triangles");
        }
        let pt = |v: [f64; 3]| Point::new(v[0], v[1]);
        let area = |lp: &[u32]| (0..lp.len()).map(|k| { let (o, a, b) = (other.vertices[lp[0] as usize], other.vertices[lp[k] as usize], other.vertices[lp[(k + 1) % lp.len()] as usize]); (a[1] - o[1]) * (b[0] - o[0]) - (b[1] - o[1]) * (a[0] - o[0]) }).sum::<f64>();
        let outers: Vec<Vec<u32>> = other.border_loops().into_iter().filter(|lp| area(lp) > 0.0).collect();
        let polys: Vec<Vec<Point>> = outers.iter().map(|lp| lp.iter().map(|&i| pt(other.vertices[i as usize])).collect()).collect();
        let mut out = self.clone();
        for poly in &polys {
            out.cut_along(poly);
        }
        let v = &out.vertices;
        out.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| v[i as usize]);
            let mid = Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0);
            !polys.iter().any(|p| in_polygon(p, mid))
        });
        out.compact();
        // Add `other`, sharing this TIN's vertices at its border vertices.
        let base_n = out.vertices.len();
        let on_border = |p: Point| polys.iter().any(|poly| (0..poly.len()).any(|k| seg_dist(p, poly[k], poly[(k + 1) % poly.len()]) < ON));
        let seam: Vec<usize> = (0..base_n).filter(|&i| on_border(pt(out.vertices[i]))).collect();
        let border: std::collections::HashSet<u32> = outers.iter().flatten().copied().collect();
        let mut map = Vec::with_capacity(other.vertices.len());
        for (i, &w) in other.vertices.iter().enumerate() {
            let same = border.contains(&(i as u32)).then(|| seam.iter().copied().find(|&j| pt(out.vertices[j]).distance(pt(w)) < ON)).flatten();
            match same {
                Some(j) => {
                    out.vertices[j][2] = w[2];
                    map.push(j as u32);
                }
                None => {
                    map.push(out.vertices.len() as u32);
                    out.vertices.push(w);
                }
            }
        }
        let first = out.triangles.len();
        out.triangles.extend(other.triangles.iter().map(|t| t.map(|i| map[i as usize])));
        // This TIN's other seam vertices split `other`'s border edges.
        let used: std::collections::HashSet<u32> = map.iter().copied().collect();
        for j in seam.into_iter().map(|j| j as u32).filter(|j| !used.contains(j)) {
            let p = pt(out.vertices[j as usize]);
            let hit = (first..out.triangles.len()).find_map(|k| {
                let t = out.triangles[k];
                (0..3).map(|q| (t[q], t[(q + 1) % 3])).find(|&(a, b)| a != j && b != j && seg_dist(p, pt(out.vertices[a as usize]), pt(out.vertices[b as usize])) < ON).map(|e| (k, e))
            });
            if let Some((k, (a, b))) = hit {
                let (va, vb) = (out.vertices[a as usize], out.vertices[b as usize]);
                let len = pt(va).distance(pt(vb));
                let s = if len > 0.0 { pt(va).distance(p) / len } else { 0.0 };
                out.vertices[j as usize][2] = va[2] + s * (vb[2] - va[2]);
                out.split_edge_triangle(k, a, b, j);
            }
        }
        out.compact();
        *self = out;
        Ok(())
    }

    /// Plan area of the triangles.
    pub fn area(&self) -> f64 {
        self.triangles
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| self.vertices[i as usize]);
                orient(a, b, c).abs() / 2.0
            })
            .sum()
    }
}

/// The result of [`Tin::removal`].
struct Removal {
    triangles: Vec<[u32; 3]>,
    points: Vec<Vec<[f64; 3]>>,
    error: f64,
    ring: Vec<u32>,
}

/// The smallest barycentric coordinate of `p` in the triangle: ≥ 0 inside.
fn inside_by(c: [[f64; 3]; 3], p: Point) -> f64 {
    let det = (c[1][0] - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (c[1][1] - c[0][1]);
    let v = ((p.n - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (p.e - c[0][1])) / det;
    let w = ((c[1][0] - c[0][0]) * (p.e - c[0][1]) - (p.n - c[0][0]) * (c[1][1] - c[0][1])) / det;
    (1.0 - v - w).min(v).min(w)
}

/// Elevation at `p` on the plane through three corners.
pub(super) fn plane_z(c: [[f64; 3]; 3], p: Point) -> f64 {
    let det = (c[1][0] - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (c[1][1] - c[0][1]);
    let v = ((p.n - c[0][0]) * (c[2][1] - c[0][1]) - (c[2][0] - c[0][0]) * (p.e - c[0][1])) / det;
    let w = ((c[1][0] - c[0][0]) * (p.e - c[0][1]) - (p.n - c[0][0]) * (c[1][1] - c[0][1])) / det;
    (1.0 - v - w) * c[0][2] + v * c[1][2] + w * c[2][2]
}

pub(super) fn seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (b.n - a.n, b.e - a.e);
    let l2 = dx * dx + dy * dy;
    let s = if l2 == 0.0 { 0.0 } else { (((p.n - a.n) * dx + (p.e - a.e) * dy) / l2).clamp(0.0, 1.0) };
    (p.n - a.n - s * dx).hypot(p.e - a.e - s * dy)
}
