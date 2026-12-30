// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.
//! Where to put COGO points taken from a surface (Civil 3D's Create
//! Points → Surface): a grid over an area, or the vertices of a polyline
//! plus points every so many metres along it. Not in Road; Civil-OCS's own.

use super::*;
use crate::alignment::build::Segment;

/// The most points one grid may make.
pub const MAX_GRID_POINTS: usize = 200_000;

/// Grid points over `region` (a polygon in plan, at least 3 points), `dx`
/// apart along the grid's x axis and `dy` along its y axis. The x axis
/// points `angle_deg` counter-clockwise from east, as in CAD. Grid lines
/// pass through the region's south-west bounding-box corner.
///
/// With `clip`, only points inside the polygon (even-odd rule) or on its
/// edges are kept;
/// without, the region is just extents and every point inside its
/// bounding box (edges included) is kept. Fails on a bad spacing or when
/// the grid would hold more than [`MAX_GRID_POINTS`].
pub fn grid_points(region: &[Point], dx: f64, dy: f64, angle_deg: f64, clip: bool) -> Result<Vec<Point>> {
    if !(dx.is_finite() && dx > 0.0 && dy.is_finite() && dy > 0.0) {
        return err("The grid spacing must be more than 0");
    }
    if !angle_deg.is_finite() {
        return err("The grid angle is not a number");
    }
    if region.len() < 3 {
        return err("The grid area needs at least 3 points");
    }
    let (mut lo, mut hi) = (Point::new(f64::MAX, f64::MAX), Point::new(f64::MIN, f64::MIN));
    for p in region {
        lo = Point::new(lo.n.min(p.n), lo.e.min(p.e));
        hi = Point::new(hi.n.max(p.n), hi.e.max(p.e));
    }
    // Grid frame (u along x, v along y) in CAD terms: x = easting, y = northing.
    let (s, c) = angle_deg.to_radians().sin_cos();
    let to_grid = |p: Point| {
        let (x, y) = (p.e - lo.e, p.n - lo.n);
        (x * c + y * s, -x * s + y * c)
    };
    let corners = [lo, Point::new(lo.n, hi.e), hi, Point::new(hi.n, lo.e)].map(to_grid);
    let (u0, u1) = (corners.iter().map(|q| q.0).fold(f64::MAX, f64::min), corners.iter().map(|q| q.0).fold(f64::MIN, f64::max));
    let (v0, v1) = (corners.iter().map(|q| q.1).fold(f64::MAX, f64::min), corners.iter().map(|q| q.1).fold(f64::MIN, f64::max));
    let eps = 1e-9 * (1.0 + (hi.n - lo.n).abs().max((hi.e - lo.e).abs()));
    let (i0, i1) = (((u0 - eps) / dx).ceil() as i64, ((u1 + eps) / dx).floor() as i64);
    let (j0, j1) = (((v0 - eps) / dy).ceil() as i64, ((v1 + eps) / dy).floor() as i64);
    let count = (i1 - i0 + 1).max(0) as f64 * (j1 - j0 + 1).max(0) as f64;
    // The rotated box holds at most twice the region's box; check before looping.
    if count > 2.0 * MAX_GRID_POINTS as f64 {
        return err(format!("That grid would make about {count:.0} points; the most is {MAX_GRID_POINTS}. Use a wider spacing."));
    }
    let mut out = Vec::new();
    for j in j0..=j1 {
        for i in i0..=i1 {
            let (u, v) = (i as f64 * dx, j as f64 * dy);
            let p = Point::new(lo.n + u * s + v * c, lo.e + u * c - v * s);
            let keep = if clip {
                boundary::in_polygon(region, p) || on_edge(region, p, eps)
            } else {
                p.n >= lo.n - eps && p.n <= hi.n + eps && p.e >= lo.e - eps && p.e <= hi.e + eps
            };
            if keep {
                out.push(p);
                if out.len() > MAX_GRID_POINTS {
                    return err(format!("That grid would make more than {MAX_GRID_POINTS} points. Use a wider spacing."));
                }
            }
        }
    }
    Ok(out)
}

/// Whether `p` is within `eps` of one of the polygon's edges.
fn on_edge(poly: &[Point], p: Point, eps: f64) -> bool {
    (0..poly.len()).any(|k| {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        let (dn, de) = (b.n - a.n, b.e - a.e);
        let l2 = dn * dn + de * de;
        let t = if l2 > 0.0 { (((p.n - a.n) * dn + (p.e - a.e) * de) / l2).clamp(0.0, 1.0) } else { 0.0 };
        p.distance(Point::new(a.n + t * dn, a.e + t * de)) <= eps
    })
}

/// Length of a polyline segment (chord or arc).
fn segment_length(s: &Segment) -> f64 {
    let chord = s.start.distance(s.end);
    if s.bulge.abs() < 1e-12 || chord < 1e-12 {
        return chord;
    }
    let sweep = 4.0 * s.bulge.atan();
    chord / (2.0 * (sweep / 2.0).sin().abs()) * sweep.abs()
}

/// Point `d` along a segment from its start (0 ≤ d ≤ its length).
fn segment_point(s: &Segment, d: f64) -> Point {
    let chord = s.start.distance(s.end);
    if s.bulge.abs() < 1e-12 || chord < 1e-12 {
        let t = if chord < 1e-12 { 0.0 } else { d / chord };
        return Point::new(s.start.n + t * (s.end.n - s.start.n), s.start.e + t * (s.end.e - s.start.e));
    }
    // Drawing frame (x = e, y = n), where a positive bulge turns counter-clockwise.
    let (x0, y0, x1, y1) = (s.start.e, s.start.n, s.end.e, s.end.n);
    let sweep = 4.0 * s.bulge.atan();
    let r = chord / (2.0 * (sweep / 2.0).sin().abs());
    let h = chord * (1.0 - s.bulge * s.bulge) / (4.0 * s.bulge);
    let (cx, cy) = ((x0 + x1) / 2.0 - h * (y1 - y0) / chord, (y0 + y1) / 2.0 + h * (x1 - x0) / chord);
    let a = (y0 - cy).atan2(x0 - cx) + sweep * d / (r * sweep.abs());
    Point::new(cy + r * a.sin(), cx + r * a.cos())
}

/// Points along a polyline path: every vertex, plus, with `every`, a point
/// at each multiple of that distance measured from the start (arcs followed
/// exactly). Points within 1 mm of the one before are dropped, and so is a
/// last point back on the first (a closed polyline). Fails on an empty path
/// or a spacing that isn't more than 0.
pub fn along_segments(segs: &[Segment], every: Option<f64>) -> Result<Vec<Point>> {
    if let Some(e) = every {
        if !(e.is_finite() && e > 0.0) {
            return err("The spacing along the polyline must be more than 0");
        }
    }
    let Some(first) = segs.first() else {
        return err("The polyline has no segments");
    };
    let total: f64 = segs.iter().map(segment_length).sum();
    if let Some(e) = every {
        if total / e > MAX_GRID_POINTS as f64 {
            return err(format!("That would make more than {MAX_GRID_POINTS} points. Use a wider spacing."));
        }
    }
    let mut out = vec![first.start];
    let push = |out: &mut Vec<Point>, p: Point| {
        if out.last().is_none_or(|q| q.distance(p) > 1e-3) {
            out.push(p);
        }
    };
    let mut d0 = 0.0;
    for s in segs {
        let len = segment_length(s);
        if let Some(e) = every {
            let mut k = (d0 / e).floor() as i64 + 1;
            while (k as f64) * e < d0 + len - 1e-9 {
                push(&mut out, segment_point(s, k as f64 * e - d0));
                k += 1;
            }
        }
        push(&mut out, s.end);
        d0 += len;
    }
    if out.len() > 1 && out[out.len() - 1].distance(out[0]) <= 1e-3 {
        out.pop();
    }
    Ok(out)
}

/// The surface elevation at each plan point: the points on the surface
/// as (northing, easting, elevation), and how many were off it.
pub fn drape_points(tin: &Tin, pts: &[Point]) -> (Vec<[f64; 3]>, usize) {
    if tin.triangles.is_empty() {
        return (Vec::new(), pts.len());
    }
    let index = TinIndex::new(tin);
    let mut on = Vec::with_capacity(pts.len());
    for &p in pts {
        if let Some(z) = index.elevation_at(p) {
            on.push([p.n, p.e, z]);
        }
    }
    let off = pts.len() - on.len();
    (on, off)
}
