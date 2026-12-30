// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// A triangulated surface. Vertices are (northing, easting, elevation);
/// triangles index them, counter-clockwise in plan.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tin {
    pub vertices: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}

impl Tin {
    /// Check a TIN read from a project file: every vertex has finite
    /// coordinates and every triangle names three vertices that exist. A
    /// damaged file is refused at load, rather than panicking the first
    /// draw, query or volume that indexes `vertices` with a triangle.
    pub fn check(&self) -> std::result::Result<(), String> {
        if let Some((i, _)) = self.vertices.iter().enumerate().find(|(_, v)| !v.iter().all(|c| c.is_finite())) {
            return Err(format!("vertex {} is not a finite point", i + 1));
        }
        let n = self.vertices.len();
        if let Some((i, k)) = self.triangles.iter().enumerate().find_map(|(i, t)| t.iter().find(|&&k| k as usize >= n).map(|&k| (i, k))) {
            return Err(format!("triangle {} names vertex {}, but the surface has {n}", i + 1, k as usize + 1));
        }
        Ok(())
    }

    /// Slope (%) and downhill azimuth (radians, clockwise from north) of
    /// the triangle at `p`; the azimuth is `None` on a flat triangle.
    /// `None` off the surface.
    pub fn slope_at(&self, p: Point) -> Option<(f64, Option<f64>)> {
        let t = self.triangles.iter().find(|t| {
            let [a, b, c] = t.map(|i| self.vertices[i as usize]);
            // A sliver on the point's edge would give a 1e14 % slope; the
            // real triangle beside it answers instead.
            !plan_degenerate(a, b, c) && barycentric(p, a, b, c).is_some()
        })?;
        let [a, b, c] = t.map(|i| self.vertices[i as usize]);
        let (_, slope, az) = triangle_values(a, b, c);
        slope.is_finite().then_some((slope, az.map(f64::to_radians)))
    }

    /// Average grade (%) from `a` to `b`: the surface elevations at the two
    /// ends over their plan distance (rising positive). `None` when either
    /// end is off the surface or they are the same point.
    pub fn grade_between(&self, a: Point, b: Point) -> Option<f64> {
        let d = a.distance(b);
        if d < 1e-9 {
            return None;
        }
        Some((self.elevation_at(b)? - self.elevation_at(a)?) / d * 100.0)
    }
}

/// Surface statistics (Civil 3D's Surface Properties → Statistics).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceStats {
    pub vertices: usize,
    pub triangles: usize,
    pub min_z: f64,
    pub max_z: f64,
    /// Weighted by plan area over the triangles.
    pub mean_z: f64,
    /// Plain mean of the vertices.
    pub mean_vertex_z: f64,
    pub area_2d: f64,
    pub area_3d: f64,
    /// Percent; the mean weighted by plan area.
    pub min_slope: f64,
    pub max_slope: f64,
    pub mean_slope: f64,
    /// Min northing, min easting, max northing, max easting.
    pub extents: [f64; 4],
}

/// What `build` was given and dropped, for the user.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BuildReport {
    /// Points at the same place as an earlier one (the first one is kept).
    pub duplicates: usize,
    /// Triangles removed by the length and angle filters.
    pub filtered: usize,
    /// Triangles flat between three vertices of one contour (Civil 3D's
    /// flat areas): how many edge swaps removed, and how many are left.
    pub flat_swapped: usize,
    pub flat: usize,
}

impl Tin {
    /// Triangulate `points` (plan position and elevation), then drop
    /// triangles with an edge longer than `max_length` or an angle larger
    /// than `max_angle` degrees. `breaklines` are polylines of indices into
    /// `points` whose segments become triangle edges.
    pub fn build(points: &[(Point, f64)], breaklines: &[Vec<usize>], max_length: f64, max_angle: f64) -> Result<(Self, BuildReport)> {
        if points.len() < 3 {
            return err("A surface needs at least 3 points with elevations");
        }
        let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> = ConstrainedDelaunayTriangulation::new();
        let mut report = BuildReport::default();
        // spade vertex index → our vertex index, and our point → spade vertex.
        let mut ours: Vec<Option<u32>> = Vec::new();
        let mut handle_of: Vec<usize> = Vec::with_capacity(points.len());
        let mut vertices: Vec<[f64; 3]> = Vec::new();
        for (p, z) in points {
            if !(p.n.is_finite() && p.e.is_finite() && z.is_finite()) {
                return err(format!("Point ({}, {}, {z}) is not finite", p.n, p.e));
            }
            let h = cdt.insert(Point2::new(p.e, p.n)).map_err(|e| crate::Error(format!("Triangulation failed: {e:?}")))?.index();
            if h >= ours.len() {
                ours.resize(h + 1, None);
            }
            if ours[h].is_none() {
                ours[h] = Some(vertices.len() as u32);
                vertices.push([p.n, p.e, *z]);
            } else {
                report.duplicates += 1;
            }
            handle_of.push(h);
        }
        for line in breaklines {
            for w in line.windows(2) {
                let (a, b) = (handle_of[w[0]], handle_of[w[1]]);
                if a != b {
                    let (fa, fb) = (spade::handles::FixedVertexHandle::from_index(a), spade::handles::FixedVertexHandle::from_index(b));
                    if cdt.can_add_constraint(fa, fb) {
                        cdt.add_constraint(fa, fb);
                    } else {
                        let (p, q) = (points[w[0]].0, points[w[1]].0);
                        return err(format!("Breakline, contour or edge segment ({:.3}, {:.3})–({:.3}, {:.3}) (N, E) crosses another one", p.n, p.e, q.n, q.e));
                    }
                }
            }
        }
        let mut triangles = Vec::new();
        for f in cdt.inner_faces() {
            let [a, b, c] = f.vertices().map(|v| ours[v.fix().index()].expect("every spade vertex is one of ours"));
            let pts = [a, b, c].map(|i| Point::new(vertices[i as usize][0], vertices[i as usize][1]));
            if max_length_ok(&pts, max_length) && max_angle_ok(&pts, max_angle) {
                triangles.push([a, b, c]);
            } else {
                report.filtered += 1;
            }
        }
        if triangles.is_empty() {
            return err("No triangles left (are the points in a line, or the filters too strict?)");
        }
        Ok((Self { vertices, triangles }, report))
    }

    pub(super) fn corner(&self, t: [u32; 3], k: usize) -> [f64; 3] {
        self.vertices[t[k] as usize]
    }

    /// Elevation at a plan point, from the plane of the triangle holding it;
    /// `None` outside the surface.
    pub fn elevation_at(&self, p: Point) -> Option<f64> {
        self.triangles.iter().find_map(|&t| {
            let [a, b, c] = [0, 1, 2].map(|k| self.corner(t, k));
            barycentric(p, a, b, c).map(|(u, v, w)| u * a[2] + v * b[2] + w * c[2])
        })
    }

    /// Civil 3D's surface statistics, or `None` with no triangles. Means of
    /// z and slope are weighted by each triangle's plan area; slopes of
    /// vertical triangles (no plan area) are left out.
    pub fn statistics(&self) -> Option<SurfaceStats> {
        if self.triangles.is_empty() {
            return None;
        }
        let (min_z, max_z) = self.z_range();
        let mut st = SurfaceStats {
            vertices: self.vertices.len(),
            triangles: self.triangles.len(),
            min_z,
            max_z,
            mean_z: 0.0,
            mean_vertex_z: self.vertices.iter().map(|v| v[2]).sum::<f64>() / self.vertices.len() as f64,
            area_2d: 0.0,
            area_3d: 0.0,
            min_slope: f64::INFINITY,
            max_slope: 0.0,
            mean_slope: 0.0,
            extents: self.vertices.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |e, v| [e[0].min(v[0]), e[1].min(v[1]), e[2].max(v[0]), e[3].max(v[1])]),
        };
        let (mut zw, mut sw) = (0.0, 0.0);
        for t in &self.triangles {
            let [a, b, c] = t.map(|i| self.vertices[i as usize]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
            let plan = n[2].abs() / 2.0;
            st.area_2d += plan;
            st.area_3d += (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() / 2.0;
            zw += plan * (a[2] + b[2] + c[2]) / 3.0;
            // A vertical or sliver triangle (next to no plan area) has no
            // meaningful slope: it is left out (B1).
            let (_, slope, _) = triangle_values(a, b, c);
            if slope.is_finite() {
                st.min_slope = st.min_slope.min(slope);
                st.max_slope = st.max_slope.max(slope);
                sw += plan * slope;
            }
        }
        if st.area_2d > 0.0 {
            st.mean_z = zw / st.area_2d;
            st.mean_slope = sw / st.area_2d;
        } else {
            st.mean_z = st.mean_vertex_z;
            st.min_slope = 0.0;
        }
        if !st.min_slope.is_finite() {
            st.min_slope = 0.0;
        }
        Some(st)
    }

    pub fn z_range(&self) -> (f64, f64) {
        self.vertices.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v[2]), hi.max(v[2])))
    }

    /// Contour polylines at elevation `z`, as (northing, easting) points;
    /// closed ones repeat their first point. Each triangle the level crosses
    /// gives one segment; the segments are then chained.
    pub fn contours_at(&self, z: f64) -> Vec<Vec<Point>> {
        // Vertices exactly on the level are nudged up, so no triangle meets
        // it at a corner only (a standard trick; it moves nothing visibly).
        let level = |v: [f64; 3]| if (v[2] - z).abs() < 1e-9 { z + 1e-9 } else { v[2] };
        let mut segs: Vec<(Point, Point, (u32, u32), (u32, u32))> = Vec::new();
        for &t in &self.triangles {
            let mut cut = Vec::new();
            for k in 0..3 {
                // The lower vertex first, whichever way the triangle runs: the
                // triangle on the other side of the edge then computes the very
                // same point, bit for bit, and a contour that goes round closes
                // exactly (at E 500000 an ulp is 1e-10 and the two ends of a
                // loop came out a hair apart, so it was drawn open).
                let (i, j) = (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]));
                let (a, b) = (self.vertices[i as usize], self.vertices[j as usize]);
                let (za, zb) = (level(a), level(b));
                if (za - z) * (zb - z) < 0.0 {
                    let s = (z - za) / (zb - za);
                    let p = Point::new(a[0] + s * (b[0] - a[0]), a[1] + s * (b[1] - a[1]));
                    cut.push((p, (i.min(j), i.max(j))));
                }
            }
            if let [(p, e1), (q, e2)] = cut[..] {
                segs.push((p, q, e1, e2));
            }
        }
        chain(segs)
    }

    /// The outer (and hole) boundaries: edges used by one triangle only,
    /// chained into closed polylines.
    pub fn boundary(&self) -> Vec<Vec<Point>> {
        let mut count = std::collections::HashMap::new();
        for &t in &self.triangles {
            for k in 0..3 {
                let (i, j) = (t[k], t[(k + 1) % 3]);
                *count.entry((i.min(j), i.max(j))).or_insert(0) += 1;
            }
        }
        let pt = |i: u32| Point::new(self.vertices[i as usize][0], self.vertices[i as usize][1]);
        // A HashMap walks in a different order every run, and where the border
        // pinches (a vertex on two loops) the order decides how it is split:
        // sort the edges so the same surface always gives the same pieces.
        let mut edges: Vec<(u32, u32)> = count.into_iter().filter(|(_, c)| *c == 1).map(|(e, _)| e).collect();
        edges.sort_unstable();
        let segs = edges.into_iter().map(|(i, j)| (pt(i), pt(j), (i, i), (j, j))).collect();
        chain(segs)
    }
}

fn max_length_ok(p: &[Point; 3], lmax: f64) -> bool {
    (0..3).all(|k| p[k].distance(p[(k + 1) % 3]) <= lmax)
}

fn max_angle_ok(p: &[Point; 3], amax: f64) -> bool {
    (0..3).all(|k| {
        let (j, c, l) = (p[k], p[(k + 1) % 3], p[(k + 2) % 3]);
        let (u, v) = ((j.n - c.n, j.e - c.e), (l.n - c.n, l.e - c.e));
        let cos = (u.0 * v.0 + u.1 * v.1) / (u.0.hypot(u.1) * v.0.hypot(v.1));
        cos.clamp(-1.0, 1.0).acos().to_degrees() <= amax
    })
}

/// Barycentric weights of `p` in the plan triangle a b c, if inside.
pub(super) fn barycentric(p: Point, a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<(f64, f64, f64)> {
    let det = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
    if det.abs() < 1e-12 {
        return None;
    }
    let v = ((p.n - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (p.e - a[1])) / det;
    let w = ((b[0] - a[0]) * (p.e - a[1]) - (p.n - a[0]) * (b[1] - a[1])) / det;
    let u = 1.0 - v - w;
    const EPS: f64 = -1e-9;
    (u >= EPS && v >= EPS && w >= EPS).then_some((u, v, w))
}

/// Chain segments that share keys (an edge id at each end) into polylines.
fn chain(segs: Vec<(Point, Point, (u32, u32), (u32, u32))>) -> Vec<Vec<Point>> {
    use std::collections::HashMap;
    let mut at: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
    for (k, s) in segs.iter().enumerate() {
        at.entry(s.2).or_default().push(k);
        at.entry(s.3).or_default().push(k);
    }
    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();
    for start in 0..segs.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let (p, q, ka, kb) = segs[start];
        let mut line = std::collections::VecDeque::from([p, q]);
        // Grow forwards from kb, then backwards from ka.
        for (mut key, forward) in [(kb, true), (ka, false)] {
            while let Some(&k) = at.get(&key).and_then(|v| v.iter().find(|&&k| !used[k])) {
                used[k] = true;
                let s = segs[k];
                let (next_pt, next_key) = if s.2 == key { (s.1, s.3) } else { (s.0, s.2) };
                if forward {
                    line.push_back(next_pt);
                } else {
                    line.push_front(next_pt);
                }
                key = next_key;
            }
        }
        out.push(line.into_iter().collect());
    }
    out
}
