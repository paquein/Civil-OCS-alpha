// SPDX-License-Identifier: LGPL-2.1-or-later
//! Best-fit alignment geometry (W9, first slice): straight lines through
//! ordered points, and the PIs where neighbouring lines meet (Civil 3D's
//! Best Fit Alignment, lines only for now).
//!
//! Each line is a total-least-squares (orthogonal) regression: the line that
//! minimises the squared perpendicular distances of its run's points, so
//! northing and easting are treated alike (an ordinary y-on-x regression
//! would favour one of them and fail on a line running north).

use super::build::Pi;
use crate::{err, Point, Result};

/// Largest perpendicular distance a point may have from its line, in metres,
/// when `TOL=` is not given.
pub const DEFAULT_TOL: f64 = 0.5;

/// Points nearer than this are duplicates, in metres: a line through them has
/// no direction.
const DUPLICATE_TOL: f64 = 1e-9;

/// Neighbouring lines meeting at less than this angle, in radians, are
/// parallel: their PI would be at infinity.
const PARALLEL_TOL: f64 = 1e-6;

/// One fitted line: a run of consecutive points and the regression line
/// through them.
#[derive(Debug, Clone, PartialEq)]
pub struct FitLine {
    /// Number of points in the run.
    pub points: usize,
    /// A point on the line: the run's centroid.
    pub through: Point,
    /// Unit direction of the line, as (northing, easting) components.
    pub direction: (f64, f64),
    /// The line's ends: the fits of the run's first and last points (their
    /// projections onto the line). The alignment's own ends are these.
    pub start: Point,
    pub end: Point,
    /// Largest perpendicular distance of the run's points from the line.
    pub max_dev: f64,
    /// Root-mean-square perpendicular distance of the run's points.
    pub rms_dev: f64,
}

impl FitLine {
    fn new(points: &[Point]) -> Self {
        let (through, direction) = regression(points);
        let devs: Vec<f64> = points.iter().map(|p| deviation(*p, through, direction)).collect();
        let max_dev = devs.iter().copied().fold(0.0, f64::max);
        let rms_dev = (devs.iter().map(|d| d * d).sum::<f64>() / devs.len() as f64).sqrt();
        let project = |p: Point| project(p, through, direction);
        Self {
            points: points.len(),
            through,
            direction,
            start: project(points[0]),
            end: project(points[points.len() - 1]),
            max_dev,
            rms_dev,
        }
    }
}

/// The regression line of `points` as (a point on it, unit direction).
fn regression(points: &[Point]) -> (Point, (f64, f64)) {
    let n = points.len() as f64;
    let (mn, me) = (points.iter().map(|p| p.n).sum::<f64>() / n, points.iter().map(|p| p.e).sum::<f64>() / n);
    let (mut snn, mut see, mut sne) = (0.0, 0.0, 0.0);
    for p in points {
        let (dn, de) = (p.n - mn, p.e - me);
        snn += dn * dn;
        see += de * de;
        sne += dn * de;
    }
    // The principal axis of the covariance matrix: its eigenvector angle.
    let angle = 0.5 * (2.0 * sne).atan2(snn - see);
    (Point::new(mn, me), (angle.cos(), angle.sin()))
}

/// Perpendicular distance of `p` from the line.
fn deviation(p: Point, through: Point, direction: (f64, f64)) -> f64 {
    ((p.n - through.n) * direction.1 - (p.e - through.e) * direction.0).abs()
}

/// `p` projected onto the line, the point of the line nearest it.
fn project(p: Point, through: Point, direction: (f64, f64)) -> Point {
    let t = (p.n - through.n) * direction.0 + (p.e - through.e) * direction.1;
    Point::new(through.n + t * direction.0, through.e + t * direction.1)
}

/// Fit `points`, in order, with straight lines: each run of consecutive
/// points grows while its regression line keeps every point of the run within
/// `tol`; the first point that does not fit starts the next run. Runs do not
/// share a point, so neighbouring lines meet somewhere between their runs
/// (their PI). A run needs 2 points, so one point left at the end refuses the
/// fit. Duplicate points are refused: a line through two of them has no
/// direction.
pub fn fit(points: &[Point], tol: f64) -> Result<Vec<FitLine>> {
    if !(tol.is_finite() && tol > 0.0) {
        return err("TOL needs a distance above 0");
    }
    if points.len() < 2 {
        return err("At least 2 points are needed to fit a line");
    }
    for i in 0..points.len() {
        for j in i + 1..points.len() {
            if points[i].distance(points[j]) <= DUPLICATE_TOL {
                return err(format!(
                    "Points {} and {} are at the same place (N {:.3}, E {:.3}); remove one",
                    i + 1,
                    j + 1,
                    points[i].n,
                    points[i].e
                ));
            }
        }
    }
    let mut out = Vec::new();
    let mut start = 0;
    while start + 1 < points.len() {
        let mut end = start + 1;
        let mut line = FitLine::new(&points[start..=end]);
        while end + 1 < points.len() {
            let trial = FitLine::new(&points[start..=end + 1]);
            if trial.max_dev > tol {
                break;
            }
            end += 1;
            line = trial;
        }
        out.push(line);
        start = end + 1;
    }
    // Only the last point can be left without a run of its own.
    if start < points.len() {
        return err(format!(
            "Point {} (the last) can't be fitted: a line needs 2 points. Raise TOL= so it joins the line before it, or remove it.",
            start + 1
        ));
    }
    Ok(out)
}

/// The PIs of a chain of fitted lines: the first line's start, the meeting of
/// each neighbouring pair (where their lines cross) and the last line's end.
/// `radius` curves every interior PI (the ends are always straight); `None`
/// leaves them all as angle points.
///
/// Each line is oriented by its own run, first point to last, and the stretch
/// between its two PIs must run that way. A near-parallel neighbour can put a
/// PI behind a line's start or beyond its end, which would turn the alignment
/// back on itself while the deviations stay tiny; that is refused.
pub fn pis(lines: &[FitLine], radius: Option<f64>) -> Result<Vec<Pi>> {
    let Some(first) = lines.first() else { return err("No fitted lines: nothing to build") };
    let mut out = Vec::with_capacity(lines.len() + 1);
    out.push(Pi::new(first.start, None));
    for (i, pair) in lines.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        let cross = a.direction.0 * b.direction.1 - a.direction.1 * b.direction.0;
        if cross.abs() < PARALLEL_TOL {
            return err(format!(
                "Fitted lines {} and {} are parallel: they have no PI to meet at. Raise TOL= or remove the step in the points.",
                i + 1,
                i + 2
            ));
        }
        let (dn, de) = (b.through.n - a.through.n, b.through.e - a.through.e);
        let t = (dn * b.direction.1 - de * b.direction.0) / cross;
        out.push(Pi::new(Point::new(a.through.n + t * a.direction.0, a.through.e + t * a.direction.1), radius));
    }
    out.push(Pi::new(lines[lines.len() - 1].end, None));
    for (i, line) in lines.iter().enumerate() {
        let fwd = (line.end.n - line.start.n, line.end.e - line.start.e);
        let len2 = fwd.0 * fwd.0 + fwd.1 * fwd.1;
        let along = |p: Point| (p.n - line.start.n) * fwd.0 + (p.e - line.start.e) * fwd.1;
        let (t0, t1) = (along(out[i].point), along(out[i + 1].point));
        if t1 > t0 {
            continue;
        }
        // Name the PI that leaves the line running backwards: the one after
        // it when that lies behind its start, the one before it when that
        // lies beyond its end. A line reversed between two in-range PIs has
        // both neighbours to blame.
        let (a, b) = if t1 <= 0.0 {
            (i + 1, i + 2)
        } else if t0 >= len2 {
            (i, i + 1)
        } else {
            (i, i + 2)
        };
        return err(format!(
            "Fitted lines {} and {} meet at a PI that leaves line {} running backwards. Raise TOL= or remove the step in the points.",
            a,
            b,
            i + 1
        ));
    }
    Ok(out)
}

/// A line–arc–line fit: the two lines, the PI where they meet and the
/// tangent arc fitted to the points between them.
#[derive(Debug, Clone, PartialEq)]
pub struct ArcFit {
    /// The line before the arc and the line after it.
    pub before: FitLine,
    pub after: FitLine,
    /// The fitted arc's radius and centre.
    pub radius: f64,
    pub center: Point,
    /// Number of points the arc was fitted to.
    pub points: usize,
    /// Largest and RMS distance of the arc points from the built
    /// line-arc-line path (the arc's sector, or the tangent stretches), in
    /// metres. A point on the far side of the circle is far from the path.
    pub max_misfit: f64,
    pub rms_misfit: f64,
    /// Largest distance of any line point from the built path. Points the
    /// tangent swallows are measured to the arc, not to their fitted line.
    pub line_max_dev: f64,
}

fn dist_to_segment(q: Point, a: Point, b: Point) -> f64 {
    let (dn, de) = (b.n - a.n, b.e - a.e);
    let len2 = dn * dn + de * de;
    let t = if len2 == 0.0 { 0.0 } else { (((q.n - a.n) * dn + (q.e - a.e) * de) / len2).clamp(0.0, 1.0) };
    q.distance(Point::new(a.n + t * dn, a.e + t * de))
}

/// Points nearer a straight line than this, relative to their spread, are
/// collinear: no arc passes through them.
const COLLINEAR_TOL: f64 = 1e-9;

/// Fit a line, a tangent arc and a line through `points`, in order. The arc
/// run is `points[arc_from..=arc_to]` (0-based, at least 3 points); the
/// points before it (at least 2) are fitted with the first line and those
/// after it (at least 2) with the second. The arc is tangent to both fitted
/// lines: its radius is the one that minimises the squared distances of the
/// arc points from the circle, its centre on the bisector of the lines. The
/// result is refused when the arc points are collinear, when the lines are
/// parallel or run backwards, or when the best radius needs a tangent longer
/// than a fitted line.
pub fn fit_arc(points: &[Point], arc_from: usize, arc_to: usize) -> Result<ArcFit> {
    if arc_to < arc_from || arc_to >= points.len() {
        return err("The arc's point range is outside the points");
    }
    let arc = &points[arc_from..=arc_to];
    if arc.len() < 3 {
        return err("An arc needs at least 3 points");
    }
    if arc_from < 2 {
        return err("The line before the arc needs at least 2 points before it");
    }
    if points.len() - arc_to - 1 < 2 {
        return err("The line after the arc needs at least 2 points after it");
    }
    for i in 0..points.len() {
        for j in i + 1..points.len() {
            if points[i].distance(points[j]) <= DUPLICATE_TOL {
                return err(format!("Points {} and {} are at the same place; remove one", i + 1, j + 1));
            }
        }
    }
    // Collinear arc points: the regression line fits them all.
    let flat = FitLine::new(arc);
    let spread = arc[0].distance(arc[arc.len() - 1]).max(1.0);
    if flat.max_dev <= COLLINEAR_TOL * spread {
        return err("The arc points are collinear: no arc passes through them");
    }
    let before = FitLine::new(&points[..arc_from]);
    let after = FitLine::new(&points[arc_to + 1..]);
    let pi = pis(&[before.clone(), after.clone()], Some(1.0))?;
    let p = pi[1].point;
    // A regression direction has no sign: orient each line first point to last.
    let orient = |l: &FitLine| {
        let d = (l.end.n - l.start.n, l.end.e - l.start.e);
        let len = d.0.hypot(d.1);
        (d.0 / len, d.1 / len)
    };
    let (u1, u2) = (orient(&before), orient(&after));
    let cross = u1.0 * u2.1 - u1.1 * u2.0;
    let dot = u1.0 * u2.0 + u1.1 * u2.1;
    let delta = cross.abs().atan2(dot); // deflection, 0..pi
    let (bn, be) = (u2.0 - u1.0, u2.1 - u1.1);
    let bl = bn.hypot(be);
    let (bn, be) = (bn / bl, be / bl);
    let leg = |a: Point| a.distance(p);
    let r_max = leg(before.start).min(leg(after.end)) / (delta / 2.0).tan();
    let centre_of = |r: f64| {
        let k = r / (delta / 2.0).cos();
        Point::new(p.n + bn * k, p.e + be * k)
    };
    let misfit = |r: f64| {
        let c = centre_of(r);
        arc.iter().map(|q| (q.distance(c) - r).powi(2)).sum::<f64>()
    };
    let r_min = r_max * 1e-6;
    // Coarse scan (the misfit need not be unimodal), then golden section
    // around the best sample.
    const STEPS: usize = 4000;
    let radius_at = |i: usize| r_min + (r_max - r_min) * i as f64 / STEPS as f64;
    let best = (0..=STEPS).min_by(|a, b| misfit(radius_at(*a)).total_cmp(&misfit(radius_at(*b)))).unwrap_or(0);
    let (mut lo, mut hi) = (radius_at(best.saturating_sub(1)), radius_at((best + 1).min(STEPS)));
    let g = 0.618_033_988_749_894_9;
    for _ in 0..200 {
        let (a, b) = (hi - g * (hi - lo), lo + g * (hi - lo));
        if misfit(a) < misfit(b) {
            hi = b;
        } else {
            lo = a;
        }
    }
    let radius = 0.5 * (lo + hi);
    if best == STEPS && (r_max - radius) < r_max * 1e-3 {
        return err("The best arc is longer than the fitted lines allow: its tangents would run past the end of a line. Add points to the lines or fit a smaller run");
    }
    if best == 0 {
        return err("The radius needed is too small to fit the tangents of the two lines");
    }
    let center = centre_of(radius);
    // The built path: first line start -> T1, arc T1 -> T2, T2 -> last line end.
    let tl = radius * (delta / 2.0).tan();
    let t1 = Point::new(p.n - u1.0 * tl, p.e - u1.1 * tl);
    let t2 = Point::new(p.n + u2.0 * tl, p.e + u2.1 * tl);
    let cross2 = |a: (f64, f64), b: (f64, f64)| a.0 * b.1 - a.1 * b.0;
    let (v1, v2) = ((t1.n - center.n, t1.e - center.e), (t2.n - center.n, t2.e - center.e));
    let sign = cross2(v1, v2).signum();
    let path_dist = |q: Point| {
        let vq = (q.n - center.n, q.e - center.e);
        let in_sector = cross2(v1, vq) * sign >= 0.0 && cross2(vq, v2) * sign >= 0.0;
        let arc_d = if in_sector {
            (q.distance(center) - radius).abs()
        } else {
            q.distance(t1).min(q.distance(t2))
        };
        arc_d.min(dist_to_segment(q, before.start, t1)).min(dist_to_segment(q, t2, after.end))
    };
    let devs: Vec<f64> = arc.iter().map(|q| path_dist(*q)).collect();
    let line_max_dev = points[..arc_from].iter().chain(&points[arc_to + 1..]).map(|q| path_dist(*q)).fold(0.0, f64::max);
    let max_misfit = devs.iter().copied().fold(0.0, f64::max);
    let rms_misfit = (devs.iter().map(|d| d * d).sum::<f64>() / devs.len() as f64).sqrt();
    Ok(ArcFit { before, after, radius, center, points: arc.len(), max_misfit, rms_misfit, line_max_dev })
}

/// The PIs of a line–arc–line fit.
pub fn arc_pis(fit: &ArcFit) -> Result<Vec<Pi>> {
    pis(&[fit.before.clone(), fit.after.clone()], Some(fit.radius))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(list: &[(f64, f64)]) -> Vec<Point> {
        list.iter().map(|(n, e)| Point::new(*n, *e)).collect()
    }

    fn close(a: Point, b: Point) -> bool {
        (a.n - b.n).abs() < 1e-9 && (a.e - b.e).abs() < 1e-9
    }

    /// Four points either side of a straight line, symmetric so the
    /// regression line is exactly that line: every point is 0.5 m off it.
    fn scattered_line() -> Vec<Point> {
        pts(&[(0.0, -0.5), (10.0, 0.5), (20.0, 0.5), (30.0, -0.5)])
    }

    #[test]
    fn a_straight_run_fits_one_line_with_its_deviations() {
        let lines = fit(&scattered_line(), 0.5).unwrap();
        assert_eq!(lines.len(), 1);
        let l = &lines[0];
        assert_eq!(l.points, 4);
        assert!(close(l.through, Point::new(15.0, 0.0)), "{:?}", l.through);
        assert!((l.direction.0 - 1.0).abs() < 1e-9 && l.direction.1.abs() < 1e-9, "{:?}", l.direction);
        assert!(close(l.start, Point::new(0.0, 0.0)) && close(l.end, Point::new(30.0, 0.0)), "{}..{}", l.start.n, l.end.n);
        assert!((l.max_dev - 0.5).abs() < 1e-12, "{}", l.max_dev);
        assert!((l.rms_dev - 0.5).abs() < 1e-12, "{}", l.rms_dev);
    }

    #[test]
    fn a_bend_splits_into_two_runs_and_their_lines_meet_at_the_pi() {
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (20.0, 20.0), (20.0, 30.0)]);
        let lines = fit(&points, 0.5).unwrap();
        assert_eq!(lines.len(), 2, "one line per straight run");
        assert_eq!(lines[0].points, 3);
        assert_eq!(lines[1].points, 3);
        let pis = pis(&lines, None).unwrap();
        assert_eq!(pis.len(), 3, "two lines meet at one PI");
        assert!(close(pis[0].point, Point::new(0.0, 0.0)));
        assert!(close(pis[1].point, Point::new(20.0, 0.0)), "{:?}", pis[1].point);
        assert!(close(pis[2].point, Point::new(20.0, 30.0)));
        assert!(pis.iter().all(|p| p.radius.is_none()));
    }

    #[test]
    fn a_tighter_tolerance_splits_a_scattered_run() {
        // The same four points: within 0.5 m of one line, but not 0.1 m.
        assert_eq!(fit(&scattered_line(), 0.5).unwrap().len(), 1);
        let lines = fit(&scattered_line(), 0.1).unwrap();
        assert!(lines.len() > 1, "each small run gets its own line");
    }

    #[test]
    fn the_radius_curves_the_interior_pis_only() {
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (20.0, 20.0), (20.0, 30.0)]);
        let pis = pis(&fit(&points, 0.5).unwrap(), Some(50.0)).unwrap();
        assert_eq!(pis.iter().map(|p| p.radius).collect::<Vec<_>>(), [None, Some(50.0), None]);
    }

    #[test]
    fn parallel_neighbouring_lines_are_refused() {
        // A step sideways: two lines running the same way, offset by 10 m.
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (30.0, 10.0), (40.0, 10.0)]);
        let lines = fit(&points, 0.5).unwrap();
        assert_eq!(lines.len(), 2);
        let e = pis(&lines, None).unwrap_err().to_string();
        assert!(e.contains("parallel") && e.contains("lines 1 and 2"), "{e}");
    }

    #[test]
    fn a_pi_behind_the_runs_is_refused() {
        // The second line drifts away from the first, so their PI lands about
        // 980 m behind the first run: the alignment would run back, then
        // forward again, while both lines still report tiny deviations.
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (30.0, 10.1), (40.0, 10.2)]);
        let lines = fit(&points, 0.5).unwrap();
        assert_eq!(lines.len(), 2);
        let e = pis(&lines, None).unwrap_err().to_string();
        assert!(e.contains("lines 1 and 2") && e.contains("backwards") && e.contains("Raise TOL="), "{e}");
    }

    #[test]
    fn a_pi_beyond_the_runs_is_refused() {
        // The mirror case: the second line drifts toward the first, so their
        // PI lands about 1 km beyond the first run's end.
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (30.0, 9.9), (40.0, 9.8)]);
        let lines = fit(&points, 0.5).unwrap();
        assert_eq!(lines.len(), 2);
        let e = pis(&lines, None).unwrap_err().to_string();
        assert!(e.contains("lines 1 and 2") && e.contains("backwards") && e.contains("Raise TOL="), "{e}");
    }

    #[test]
    fn a_slightly_short_corner_still_passes() {
        // The second line leans 0.5 m toward the first over its run, so the
        // PI lands at N 19.5: just short of the first line's end, but still
        // forward along both lines.
        let points = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (20.5, 20.0), (21.0, 30.0)]);
        let lines = fit(&points, 0.5).unwrap();
        assert_eq!(lines.len(), 2);
        let pis = pis(&lines, None).unwrap();
        assert!(close(pis[1].point, Point::new(19.5, 0.0)), "{:?}", pis[1].point);
    }

    #[test]
    fn duplicates_under_2_points_and_a_leftover_point_are_refused() {
        let e = fit(&pts(&[(0.0, 0.0)]), 0.5).unwrap_err().to_string();
        assert!(e.contains("At least 2 points"), "{e}");
        let e = fit(&pts(&[(0.0, 0.0), (5.0, 5.0), (5.0, 5.0)]), 0.5).unwrap_err().to_string();
        assert!(e.contains("Points 2 and 3") && e.contains("same place"), "{e}");
        // The last point is 10 m off the line: it has no run of its own.
        let e = fit(&pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 10.0)]), 0.5).unwrap_err().to_string();
        assert!(e.contains("Point 3") && e.contains("Raise TOL="), "{e}");
        let e = fit(&scattered_line(), 0.0).unwrap_err().to_string();
        assert!(e.contains("TOL needs a distance above 0"), "{e}");
    }

    #[test]
    fn a_vertical_line_is_not_preferred_to_a_horizontal_one() {
        // Orthogonal regression: a line running north fits as well as one
        // running east, so a vertical run stays one line.
        let points = pts(&[(-0.5, 0.0), (0.5, 10.0), (0.5, 20.0), (-0.5, 30.0)]);
        let lines = fit(&points, 0.6).unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].direction.1.abs() > 0.999_999, "{:?}", lines[0].direction);
        assert!((lines[0].max_dev - 0.5).abs() < 1e-12, "{}", lines[0].max_dev);
    }

    fn on_circle(r: f64, deg: f64) -> Point {
        let t = deg.to_radians();
        Point::new(r * t.cos(), r * t.sin())
    }

    /// A circle of radius 100 about the origin, arc from 0 to 60 degrees,
    /// tangent lines before and after it, points exactly on all three.
    fn exact_line_arc_line() -> Vec<Point> {
        let mut v = pts(&[(100.0, -200.0), (100.0, -100.0)]);
        for d in [5.0, 15.0, 30.0, 45.0, 55.0] {
            v.push(on_circle(100.0, d));
        }
        let (t, dir) = (on_circle(100.0, 60.0), (-(60f64.to_radians().sin()), 60f64.to_radians().cos()));
        v.push(Point::new(t.n + 100.0 * dir.0, t.e + 100.0 * dir.1));
        v.push(Point::new(t.n + 200.0 * dir.0, t.e + 200.0 * dir.1));
        v
    }

    #[test]
    fn an_exact_circle_is_recovered() {
        let f = fit_arc(&exact_line_arc_line(), 2, 6).unwrap();
        assert!((f.radius - 100.0).abs() < 1e-6, "{}", f.radius);
        assert!(f.center.n.abs() < 1e-6 && f.center.e.abs() < 1e-6, "{:?}", f.center);
        assert!(f.max_misfit < 1e-6, "{}", f.max_misfit);
        let p = arc_pis(&f).unwrap();
        assert_eq!(p.len(), 3);
        assert!((p[1].radius.unwrap() - 100.0).abs() < 1e-6);
    }

    #[test]
    fn noisy_arc_points_stay_within_the_noise() {
        let mut v = exact_line_arc_line();
        // +-0.2 m radial noise on the arc points.
        for (k, i) in (2..=6).enumerate() {
            let r = 100.0 + if k % 2 == 0 { 0.2 } else { -0.2 };
            let d = [5.0, 15.0, 30.0, 45.0, 55.0][k];
            v[i] = on_circle(r, d);
        }
        let f = fit_arc(&v, 2, 6).unwrap();
        assert!((f.radius - 100.0).abs() < 1.0, "{}", f.radius);
        assert!(f.max_misfit <= 0.45, "{}", f.max_misfit);
        assert!(f.rms_misfit <= f.max_misfit);
    }

    #[test]
    fn arc_fits_the_other_way_round_too() {
        // Mirror in easting: a turn the other way.
        let v: Vec<Point> = exact_line_arc_line().iter().map(|p| Point::new(p.n, -p.e)).collect();
        // Mirroring reverses the order's handedness, not the validity.
        let f = fit_arc(&v, 2, 6).unwrap();
        assert!((f.radius - 100.0).abs() < 1e-6, "{}", f.radius);
    }

    #[test]
    fn an_arc_point_on_the_far_side_of_the_circle_is_far_from_the_path() {
        let mut v = exact_line_arc_line();
        // Opposite the arc's middle (30 degrees): 210 degrees, on the circle but ~2R away.
        v[4] = on_circle(100.0, 210.0);
        // It drags the fit; either way the reported misfit must be large.
        if let Ok(f) = fit_arc(&v, 2, 6) {
            assert!(f.max_misfit > 50.0, "{}", f.max_misfit);
        }
    }

    #[test]
    fn line_points_inside_the_tangent_are_measured_to_the_arc() {
        let mut v = exact_line_arc_line();
        // On the first line but beyond the tangent point (100, 0): swallowed by the arc.
        v[1] = Point::new(100.0, 20.0);
        // keep ordering irrelevant: only the deviation matters
        let f = fit_arc(&v, 2, 6).unwrap();
        assert!(f.line_max_dev > 0.5, "{}", f.line_max_dev);
        let ok = fit_arc(&exact_line_arc_line(), 2, 6).unwrap();
        assert!(ok.line_max_dev < 1e-6, "{}", ok.line_max_dev);
    }

    #[test]
    fn arc_refusals() {
        let v = exact_line_arc_line();
        assert!(fit_arc(&v, 2, 3).unwrap_err().to_string().contains("at least 3"));
        assert!(fit_arc(&v, 1, 5).unwrap_err().to_string().contains("before the arc"));
        assert!(fit_arc(&v, 2, 7).unwrap_err().to_string().contains("after the arc"));
        assert!(fit_arc(&v, 2, 20).unwrap_err().to_string().contains("outside"));
        // Collinear arc points.
        let c = pts(&[(0.0, 0.0), (0.0, 10.0), (0.0, 20.0), (0.0, 30.0), (0.0, 40.0), (10.0, 50.0), (20.0, 60.0)]);
        let e = fit_arc(&c, 2, 4).unwrap_err().to_string();
        assert!(e.contains("collinear"), "{e}");
        // Lines too short for the tangents of the radius the points want.
        let mut short = pts(&[(100.0, 30.0), (100.0, 40.0)]);
        for d in [5.0, 15.0, 30.0, 45.0, 55.0] {
            short.push(on_circle(100.0, d));
        }
        let t = on_circle(100.0, 60.0);
        short.push(Point::new(t.n - 0.866 * 100.0, t.e + 0.5 * 100.0));
        short.push(Point::new(t.n - 0.866 * 200.0, t.e + 0.5 * 200.0));
        let e = fit_arc(&short, 2, 6).unwrap_err().to_string();
        assert!(e.contains("tangent") || e.contains("radius"), "{e}");
    }
}
