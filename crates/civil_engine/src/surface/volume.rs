// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// Civil 3D's grid volume inside a boundary: only cells whose centre is
/// inside `poly`.
pub fn grid_volume_within(base: &Tin, comparison: &Tin, spacing: f64, poly: Option<&[Point]>) -> Result<(f64, f64, f64)> {
    grid_volume_where(base, comparison, spacing, |p| poly.is_none_or(|b| in_polygon(b, p)))
}

/// Civil 3D's grid volume surface: both surfaces sampled at the centre of
/// each `spacing` × `spacing` cell where both exist. Returns (cut, fill,
/// area): cut where `comparison` is below `base`, fill where above.
pub fn grid_volume(base: &Tin, comparison: &Tin, spacing: f64) -> Result<(f64, f64, f64)> {
    grid_volume_where(base, comparison, spacing, |_| true)
}

fn grid_volume_where(base: &Tin, comparison: &Tin, spacing: f64, keep: impl Fn(Point) -> bool) -> Result<(f64, f64, f64)> {
    if !(spacing > 0.0) {
        return err("The grid spacing must be positive");
    }
    let bound = |t: &Tin| {
        t.vertices.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |b, v| [b[0].min(v[0]), b[1].min(v[1]), b[2].max(v[0]), b[3].max(v[1])])
    };
    let (a, b) = (bound(base), bound(comparison));
    let (n0, e0, n1, e1) = (a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3]));
    if n0 >= n1 || e0 >= e1 {
        return Ok((0.0, 0.0, 0.0));
    }
    let cells = ((n1 - n0) / spacing).ceil() * ((e1 - e0) / spacing).ceil();
    if cells > 2.0e7 {
        return err(format!("{cells:.0} grid cells; use a larger spacing"));
    }
    let (ib, ic) = (TinIndex::new(base), TinIndex::new(comparison));
    let cell = spacing * spacing;
    let (mut cut, mut fill, mut area) = (0.0, 0.0, 0.0);
    let mut n = n0 + spacing / 2.0;
    while n < n1 {
        let mut e = e0 + spacing / 2.0;
        while e < e1 {
            let p = Point::new(n, e);
            if !keep(p) {
                e += spacing;
                continue;
            }
            if let (Some(zb), Some(zc)) = (ib.elevation_at(p), ic.elevation_at(p)) {
                let d = zc - zb;
                if d > 0.0 {
                    fill += d * cell;
                } else {
                    cut -= d * cell;
                }
                area += cell;
            }
            e += spacing;
        }
        n += spacing;
    }
    Ok((cut, fill, area))
}

/// Keep the part of a convex polygon where `f` ≥ 0 (`f` linear in n, e).
fn clip_half(poly: &[(f64, f64)], f: impl Fn((f64, f64)) -> f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (fa, fb) = (f(a), f(b));
        if fa >= 0.0 {
            out.push(a);
        }
        if (fa >= 0.0) != (fb >= 0.0) {
            let t = fa / (fa - fb);
            out.push((a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1)));
        }
    }
    out
}

/// Area and centroid of a polygon.
fn area_centroid(poly: &[(f64, f64)]) -> (f64, (f64, f64)) {
    let (mut a, mut cn, mut ce) = (0.0, 0.0, 0.0);
    let o = poly[0];
    for k in 1..poly.len().saturating_sub(1) {
        let (p, q) = ((poly[k].0 - o.0, poly[k].1 - o.1), (poly[k + 1].0 - o.0, poly[k + 1].1 - o.1));
        let w = (p.0 * q.1 - q.0 * p.1) / 2.0;
        a += w;
        cn += w * (p.0 + q.0) / 3.0;
        ce += w * (p.1 + q.1) / 3.0;
    }
    if a.abs() < 1e-15 {
        return (0.0, o);
    }
    (a.abs(), (o.0 + cn / a, o.1 + ce / a))
}

/// The plane through a triangle: z = a·n + b·e + c, and its plan corners
/// counter-clockwise; `None` for a triangle with no plan area.
fn plane(t: &Tin, k: usize) -> Option<((f64, f64, f64), Vec<(f64, f64)>)> {
    let [p, q, r] = t.triangles[k].map(|i| t.vertices[i as usize]);
    let (u, v) = ([q[0] - p[0], q[1] - p[1], q[2] - p[2]], [r[0] - p[0], r[1] - p[1], r[2] - p[2]]);
    let det = u[0] * v[1] - u[1] * v[0];
    if det.abs() < 1e-12 {
        return None;
    }
    let a = (u[2] * v[1] - v[2] * u[1]) / det;
    let b = (u[0] * v[2] - v[0] * u[2]) / det;
    let corners = if det > 0.0 { vec![(p[0], p[1]), (q[0], q[1]), (r[0], r[1])] } else { vec![(p[0], p[1]), (r[0], r[1]), (q[0], q[1])] };
    Some(((a, b, p[2] - a * p[0] - b * p[1]), corners))
}

/// Every plan piece where `base` and `comparison` overlap: each pair of
/// overlapping triangles intersected in plan (a convex polygon, corners
/// counter-clockwise), with the difference `comparison - base` there, which
/// is linear on the piece since both surfaces are planes on it. `f` gets
/// each piece and its difference function. The exact TIN volume and the
/// TIN volume surface are both built from these pieces.
fn overlay_pieces(base: &Tin, comparison: &Tin, mut f: impl FnMut(&[(f64, f64)], &dyn Fn((f64, f64)) -> f64)) {
    if comparison.triangles.is_empty() {
        return;
    }
    let idx = TinIndex::new(comparison);
    for kb in 0..base.triangles.len() {
        let Some((pb, tri)) = plane(base, kb) else { continue };
        let (n0, n1) = tri.iter().fold((f64::MAX, f64::MIN), |m, p| (m.0.min(p.0), m.1.max(p.0)));
        let (e0, e1) = tri.iter().fold((f64::MAX, f64::MIN), |m, p| (m.0.min(p.1), m.1.max(p.1)));
        for kc in idx.near(Point::new(n0, e0), Point::new(n1, e1)) {
            let Some((pc, other)) = plane(comparison, kc as usize) else { continue };
            // Clip by each edge of the other triangle (counter-clockwise: inside is left).
            let mut poly = tri.clone();
            for k in 0..3 {
                if poly.len() < 3 {
                    break;
                }
                let (a, b) = (other[k], other[(k + 1) % 3]);
                poly = clip_half(&poly, |p| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0));
            }
            if poly.len() < 3 {
                continue;
            }
            let d = |p: (f64, f64)| (pc.0 - pb.0) * p.0 + (pc.1 - pb.1) * p.1 + (pc.2 - pb.2);
            f(&poly, &d);
        }
    }
}

/// Civil 3D's TIN volume surface: the exact volume between two TINs. Each
/// pair of overlapping triangles is intersected in plan; on each piece both
/// surfaces are planes, so the difference is linear and is integrated
/// exactly, split where the surfaces cross. Returns (cut, fill, area): cut
/// where `comparison` is below `base`, fill where above.
pub fn tin_volume(base: &Tin, comparison: &Tin) -> (f64, f64, f64) {
    let (mut cut, mut fill, mut area) = (0.0, 0.0, 0.0);
    overlay_pieces(base, comparison, |poly, d| {
        area += area_centroid(poly).0;
        for (sign, part) in [(1.0, clip_half(poly, d)), (-1.0, clip_half(poly, |p| -d(p)))] {
            if part.len() < 3 {
                continue;
            }
            let (a, c) = area_centroid(&part);
            let v = a * d(c) * sign;
            if sign > 0.0 {
                fill += v.max(0.0);
            } else {
                cut += v.max(0.0);
            }
        }
    });
    (cut, fill, area)
}

/// Civil 3D's TIN volume surface as a surface: the overlay of `base` and
/// `comparison` in plan (the same pieces [`tin_volume`] integrates), each
/// piece fan-triangulated, every vertex's elevation the comparison's minus
/// the base's there (negative in cut, positive in fill). Where either
/// surface has no triangle (outside it, or in a hole) there is nothing.
/// Vertices at one plan position (within 1 µm) are shared, so the TIN is
/// connected like any other. Refuses two surfaces that don't overlap.
pub fn tin_volume_surface(base: &Tin, comparison: &Tin) -> Result<Tin> {
    let mut tin = Tin::default();
    let mut index: std::collections::HashMap<(i64, i64), u32> = std::collections::HashMap::new();
    overlay_pieces(base, comparison, |poly, d| {
        if area_centroid(poly).0 <= 0.0 {
            return;
        }
        let ids: Vec<u32> = poly
            .iter()
            .map(|&(n, e)| {
                let key = ((n * 1e6).round() as i64, (e * 1e6).round() as i64);
                *index.entry(key).or_insert_with(|| {
                    tin.vertices.push([n, e, d((n, e))]);
                    (tin.vertices.len() - 1) as u32
                })
            })
            .collect();
        // A convex, counter-clockwise polygon fans into counter-clockwise
        // triangles; one with no plan area (collinear or shared corners)
        // is left out.
        for k in 1..ids.len() - 1 {
            let (i, j, l) = (ids[0], ids[k], ids[k + 1]);
            if i == j || j == l || i == l {
                continue;
            }
            let [a, b, c] = [i, j, l].map(|i| tin.vertices[i as usize]);
            let twice = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if twice.abs() > 1e-12 {
                tin.triangles.push([i, j, l]);
            }
        }
    });
    if tin.triangles.is_empty() {
        return err("The surfaces don't overlap");
    }
    Ok(tin)
}

/// ∫ z over a planar polygon (northing, easting, z) whose z is linear:
/// each fan triangle's plan area times its mean corner z.
fn linear_integral(poly: &[[f64; 3]]) -> f64 {
    let o = poly[0];
    (1..poly.len().saturating_sub(1))
        .map(|k| {
            let (p, q) = (poly[k], poly[k + 1]);
            let area = ((p[0] - o[0]) * (q[1] - o[1]) - (q[0] - o[0]) * (p[1] - o[1])).abs() / 2.0;
            area * (o[2] + p[2] + q[2]) / 3.0
        })
        .sum()
}

impl Tin {
    /// For a volume surface (a TIN of `comparison - base` elevations, as
    /// [`tin_volume_surface`] makes it): (cut, fill, area). Each triangle
    /// is split where it crosses zero and its linear z integrated exactly,
    /// so on an unedited TIN volume surface this is what [`tin_volume`]
    /// gives for its sources. Cut is the volume below zero, fill above;
    /// the area is the plan area of all its triangles.
    pub fn cut_fill_volume(&self) -> (f64, f64, f64) {
        let (mut cut, mut fill, mut area) = (0.0, 0.0, 0.0);
        for &t in &self.triangles {
            let tri = [self.corner(t, 0), self.corner(t, 1), self.corner(t, 2)];
            area += linear_integral(&tri.map(|p| [p[0], p[1], 1.0]));
            let above = super::analysis::clip_z(&tri, 0.0, true);
            if above.len() >= 3 {
                fill += linear_integral(&above).max(0.0);
            }
            let below = super::analysis::clip_z(&tri, 0.0, false);
            if below.len() >= 3 {
                cut += (-linear_integral(&below)).max(0.0);
            }
        }
        (cut, fill, area)
    }
}
