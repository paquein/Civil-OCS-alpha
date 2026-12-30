// SPDX-License-Identifier: GPL-3.0-or-later
// Part of the TIN surface module; see mod.rs.
//! Natural neighbour (Sibson) interpolation and Civil 3D's Smooth Surface
//! (natural neighbour method). Road has no such command.

use super::*;
use super::tin_edit::{plane_z, seg_dist, ON};
use std::collections::{HashMap, HashSet};

/// Where `SurfaceEdit::NaturalSmooth` adds points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SmoothMethod {
    /// Grid nodes `dx` apart in easting and `dy` in northing, from the
    /// south-west corner of the region (or of the surface).
    Grid { dx: f64, dy: f64 },
    /// The centroid of each triangle.
    Centroids,
}

/// How close (m) an added point may come to a surface point, or to the
/// surface's border or a breakline or contour edge.
pub const SMOOTH_CLEARANCE: f64 = 0.001;

/// A bucket grid of a TIN's triangles, to find the one holding a point.
pub(super) struct TriIndex {
    n0: f64,
    e0: f64,
    cell: f64,
    cols: usize,
    rows: usize,
    cells: Vec<Vec<u32>>,
}

impl TriIndex {
    pub(super) fn new(tin: &Tin) -> Self {
        let (mut n0, mut e0, mut n1, mut e1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for v in &tin.vertices {
            (n0, e0, n1, e1) = (n0.min(v[0]), e0.min(v[1]), n1.max(v[0]), e1.max(v[1]));
        }
        let span = (n1 - n0).max(e1 - e0).max(1e-9);
        let cell = (((n1 - n0).max(1e-9) * (e1 - e0).max(1e-9)) / tin.triangles.len().max(1) as f64).sqrt().max(span / 2048.0) * 1.5;
        let (rows, cols) = (((n1 - n0) / cell) as usize + 1, ((e1 - e0) / cell) as usize + 1);
        let mut cells = vec![Vec::new(); rows * cols];
        for (k, t) in tin.triangles.iter().enumerate() {
            let c = t.map(|i| tin.vertices[i as usize]);
            let r = |x: f64, o: f64, m: usize| (((x - o) / cell).floor().max(0.0) as usize).min(m - 1);
            let (ra, rb) = (r(c.iter().map(|v| v[0]).fold(f64::INFINITY, f64::min), n0, rows), r(c.iter().map(|v| v[0]).fold(f64::NEG_INFINITY, f64::max), n0, rows));
            let (ca, cb) = (r(c.iter().map(|v| v[1]).fold(f64::INFINITY, f64::min), e0, cols), r(c.iter().map(|v| v[1]).fold(f64::NEG_INFINITY, f64::max), e0, cols));
            for row in ra..=rb {
                for col in ca..=cb {
                    cells[row * cols + col].push(k as u32);
                }
            }
        }
        Self { n0, e0, cell, cols, rows, cells }
    }

    /// The triangle holding p (on its edge counts), if any.
    pub(super) fn find(&self, tin: &Tin, p: Point) -> Option<usize> {
        let (r, c) = ((p.n - self.n0) / self.cell, (p.e - self.e0) / self.cell);
        if !(r >= 0.0 && c >= 0.0) || r as usize >= self.rows || c as usize >= self.cols {
            return None;
        }
        self.cells[r as usize * self.cols + c as usize].iter().map(|&k| k as usize).find(|&k| {
            let [a, b, c] = tin.triangles[k].map(|i| tin.vertices[i as usize]);
            barycentric(p, a, b, c).is_some()
        })
    }
}

/// Sibson's natural neighbour interpolation of a set of 3D points (in the
/// Delaunay triangulation of their plan positions): the weight of each
/// neighbour is the area its Voronoi cell would lose to the query point's.
/// Reproduces planes exactly, honours the data at the data points, and
/// stays within the neighbours' elevations.
pub struct NaturalNeighbour {
    tin: Tin,
    adj: HashMap<(u32, u32), usize>,
    index: TriIndex,
}

impl NaturalNeighbour {
    /// Interpolate the vertices of `tin` (its triangles are not used).
    pub fn new(tin: &Tin) -> Result<Self> {
        let pts: Vec<(Point, f64)> = tin.vertices.iter().map(|v| (Point::new(v[0], v[1]), v[2])).collect();
        let (tin, _) = Tin::build(&pts, &[], f64::INFINITY, f64::INFINITY)?;
        let mut adj = HashMap::with_capacity(tin.triangles.len() * 3);
        for (k, t) in tin.triangles.iter().enumerate() {
            for j in 0..3 {
                adj.insert((t[j], t[(j + 1) % 3]), k);
            }
        }
        let index = TriIndex::new(&tin);
        Ok(Self { tin, adj, index })
    }

    /// The interpolated elevation at p; `None` outside the points' hull.
    pub fn z(&self, p: Point) -> Option<f64> {
        let k = self.index.find(&self.tin, p)?;
        let corners = self.tin.triangles[k].map(|i| self.tin.vertices[i as usize]);
        if let Some(v) = corners.iter().find(|v| (v[0] - p.n).hypot(v[1] - p.e) < 1e-9) {
            return Some(v[2]);
        }
        Some(self.sibson(k, p).unwrap_or_else(|| plane_z(corners, p)))
    }

    /// Sibson's weights by Watson's method, in plan coordinates relative to
    /// p (x = easting, y = northing). `None` when degenerate (p on the hull,
    /// where the interpolation is linear along the edge anyway).
    fn sibson(&self, start: usize, p: Point) -> Option<f64> {
        let rel = |i: u32| { let v = self.tin.vertices[i as usize]; (v[1] - p.e, v[0] - p.n) };
        // The cavity: triangles whose circumcircle holds p.
        let mut cavity = vec![start];
        let mut seen: HashSet<usize> = HashSet::from([start]);
        let mut at = 0;
        while at < cavity.len() {
            let t = self.tin.triangles[cavity[at]];
            at += 1;
            for j in 0..3 {
                let Some(&o) = self.adj.get(&(t[(j + 1) % 3], t[j])) else { continue };
                if seen.insert(o) && circle_holds_origin(self.tin.triangles[o].map(rel)) {
                    cavity.push(o);
                }
            }
        }
        let mut weights: std::collections::BTreeMap<u32, f64> = std::collections::BTreeMap::new();
        for &k in &cavity {
            let t = self.tin.triangles[k];
            let c = t.map(rel);
            let cc = circumcentre(c[0], c[1], c[2])?;
            for j in 0..3 {
                let (v, n, pv) = (c[j], c[(j + 1) % 3], c[(j + 2) % 3]);
                let g1 = circumcentre((0.0, 0.0), v, n)?;
                let g2 = circumcentre((0.0, 0.0), v, pv)?;
                let o = (v.0 / 2.0, v.1 / 2.0);
                let s = |a: (f64, f64)| (a.0 - o.0, a.1 - o.1);
                let w = (cross(s(g1), s(cc)) + cross(s(cc), s(g2))) / 2.0;
                *weights.entry(t[j]).or_default() += w;
            }
        }
        let total: f64 = weights.values().sum();
        if !(total.is_finite() && total.abs() > 1e-18) {
            return None;
        }
        let z = weights.iter().map(|(&i, &w)| w * self.tin.vertices[i as usize][2]).sum::<f64>() / total;
        z.is_finite().then_some(z)
    }
}

fn cross(a: (f64, f64), b: (f64, f64)) -> f64 {
    a.0 * b.1 - a.1 * b.0
}

/// The circumcentre of a b c; `None` when they are in a line.
fn circumcentre(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> Option<(f64, f64)> {
    let (bx, by, cx, cy) = (b.0 - a.0, b.1 - a.1, c.0 - a.0, c.1 - a.1);
    let d = 2.0 * (bx * cy - by * cx);
    let scale = (bx * bx + by * by).max(cx * cx + cy * cy);
    if d.abs() <= 1e-12 * scale {
        return None;
    }
    let (b2, c2) = (bx * bx + by * by, cx * cx + cy * cy);
    Some((a.0 + (cy * b2 - by * c2) / d, a.1 + (bx * c2 - cx * b2) / d))
}

/// Whether the origin is strictly inside the circle through the
/// counter-clockwise triangle `c`.
fn circle_holds_origin(c: [(f64, f64); 3]) -> bool {
    let [(ax, ay), (bx, by), (cx, cy)] = c;
    let det = (ax * ax + ay * ay) * (bx * cy - cx * by) - (bx * bx + by * by) * (ax * cy - cx * ay) + (cx * cx + cy * cy) * (ax * by - bx * ay);
    det > 0.0
}

impl Tin {
    /// The edges a rebuild or swap must keep, as (low, high) vertex pairs:
    /// the border, and the edges along `lines` (breaklines and contours in
    /// plan).
    pub(super) fn kept_edges(&self, lines: &[Vec<Point>]) -> std::collections::BTreeSet<(u32, u32)> {
        let pt = |v: [f64; 3]| Point::new(v[0], v[1]);
        let on_line = |p: Point| lines.iter().any(|l| l.windows(2).any(|w| seg_dist(p, w[0], w[1]) < ON));
        let mut keep = std::collections::BTreeSet::new();
        for lp in self.border_loops() {
            for k in 0..lp.len() {
                let (a, b) = (lp[k], lp[(k + 1) % lp.len()]);
                keep.insert((a.min(b), a.max(b)));
            }
        }
        if !lines.is_empty() {
            for t in &self.triangles {
                for j in 0..3 {
                    let (a, b) = (t[j], t[(j + 1) % 3]);
                    let (pa, pb) = (pt(self.vertices[a as usize]), pt(self.vertices[b as usize]));
                    let mid = Point::new((pa.n + pb.n) / 2.0, (pa.e + pb.e) / 2.0);
                    if on_line(pa) && on_line(pb) && on_line(mid) {
                        keep.insert((a.min(b), a.max(b)));
                    }
                }
            }
        }
        keep
    }

    /// Civil 3D's Smooth Surface by natural neighbour interpolation: new
    /// points at grid nodes or triangle centroids (inside `region` when
    /// given, and on the surface), with elevations interpolated from this
    /// TIN's points ([`NaturalNeighbour`]), then the TIN is triangulated
    /// again with them. Its border and the edges along `lines` (the
    /// breaklines and contours in plan) stay; other edges are made
    /// Delaunay. Spots within [`SMOOTH_CLEARANCE`] of a point, the border
    /// or such an edge are skipped. Returns how many points were added;
    /// refuses more than [`MAX_GRID_POINTS`].
    pub fn smooth_natural(&mut self, method: SmoothMethod, region: Option<&[Point]>, lines: &[Vec<Point>]) -> Result<usize> {
        self.smooth_adding(method, region, lines, |tin| {
            let nn = NaturalNeighbour::new(tin)?;
            Ok(move |p| nn.z(p))
        })
    }

    /// The shared part of [`Tin::smooth_natural`] and
    /// [`Tin::smooth_krige`]: `make` builds the interpolator of this TIN's
    /// points (after the arguments are checked), which gives each new
    /// spot its elevation, or `None` to skip it.
    pub(super) fn smooth_adding<F: Fn(Point) -> Option<f64>>(&mut self, method: SmoothMethod, region: Option<&[Point]>, lines: &[Vec<Point>], make: impl FnOnce(&Tin) -> Result<F>) -> Result<usize> {
        if let SmoothMethod::Grid { dx, dy } = method {
            if !(dx.is_finite() && dy.is_finite() && dx > 0.0 && dy > 0.0) {
                return err("the grid spacing must be above 0");
            }
        }
        if let Some(r) = region {
            if r.len() < 3 || r.iter().any(|p| !(p.n.is_finite() && p.e.is_finite())) {
                return err("the polygon needs at least 3 finite vertices");
            }
        }
        if self.triangles.is_empty() {
            return err("the surface has no triangles");
        }
        let pt = |v: [f64; 3]| Point::new(v[0], v[1]);
        // Candidate spots.
        let spots: Vec<Point> = match method {
            SmoothMethod::Grid { dx, dy } => {
                let src: Vec<Point> = match region {
                    Some(r) => r.to_vec(),
                    None => self.vertices.iter().map(|&v| pt(v)).collect(),
                };
                let (mut n0, mut e0, mut n1, mut e1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
                for p in &src {
                    (n0, e0, n1, e1) = (n0.min(p.n), e0.min(p.e), n1.max(p.n), e1.max(p.e));
                }
                let (rows, cols) = (((n1 - n0) / dy).floor() + 1.0, ((e1 - e0) / dx).floor() + 1.0);
                if rows * cols > MAX_GRID_POINTS as f64 {
                    return err(format!("that grid would have about {:.0} nodes; the most is {MAX_GRID_POINTS}. Use a wider spacing", rows * cols));
                }
                (0..rows as usize).flat_map(|i| (0..cols as usize).map(move |j| Point::new(n0 + i as f64 * dy, e0 + j as f64 * dx))).collect()
            }
            SmoothMethod::Centroids => {
                if self.triangles.len() > MAX_GRID_POINTS {
                    return err(format!("the surface has {} triangles; the most is {MAX_GRID_POINTS}", self.triangles.len()));
                }
                self.triangles.iter().map(|t| {
                    let [a, b, c] = t.map(|i| self.vertices[i as usize]);
                    Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0)
                }).collect()
            }
        };
        let keep = self.kept_edges(lines);
        let index = TriIndex::new(self);
        let interp = make(self)?;
        let mut added: Vec<(Point, f64)> = Vec::new();
        for p in spots {
            if region.is_some_and(|r| !in_polygon(r, p)) {
                continue;
            }
            let Some(k) = index.find(self, p) else { continue };
            let t = self.triangles[k];
            let c = t.map(|i| pt(self.vertices[i as usize]));
            if c.iter().any(|v| v.distance(p) < SMOOTH_CLEARANCE) {
                continue;
            }
            if (0..3).any(|j| keep.contains(&(t[j].min(t[(j + 1) % 3]), t[j].max(t[(j + 1) % 3]))) && seg_dist(p, c[j], c[(j + 1) % 3]) < SMOOTH_CLEARANCE) {
                continue;
            }
            if let Some(z) = interp(p) {
                added.push((p, z));
            }
        }
        if added.is_empty() {
            return Ok(0);
        }
        let n_old = self.vertices.len();
        let mut pts: Vec<(Point, f64)> = self.vertices.iter().map(|&v| (pt(v), v[2])).collect();
        pts.extend(added.iter().copied());
        let edges: Vec<Vec<usize>> = keep.iter().map(|&(a, b)| vec![a as usize, b as usize]).collect();
        let (mut out, _) = Tin::build(&pts, &edges, f64::INFINITY, f64::INFINITY)?;
        // Keep only what lies on the old surface.
        out.triangles.retain(|t| {
            let [a, b, c] = t.map(|i| out.vertices[i as usize]);
            index.find(self, Point::new((a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0)).is_some()
        });
        out.compact();
        let count = out.vertices.len().saturating_sub(n_old);
        *self = out;
        Ok(count)
    }
}
