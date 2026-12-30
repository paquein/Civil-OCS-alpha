// SPDX-License-Identifier: GPL-3.0-or-later
//! Best-fit profile (WP3): straight lines through a stored profile's points
//! (Civil 3D's Best Fit Profile, lines only for now). Not from Road.
//!
//! Stations only rise, so the fit is a vertical one: each line is the
//! ordinary least-squares regression of elevation on station (the line that
//! minimises the squared vertical distances), and a point's deviation is its
//! vertical distance from the line. Neighbouring lines meet at a PVI; the
//! caller may curve the interior PVIs. The deviation finally reported is
//! measured against the profile built from those PVIs, not against the run's
//! own line: where a neighbouring line crosses a run inside it, the saved
//! profile follows the other line, and the run's points can be further from
//! it (see [`profile_deviations`]).

use crate::profile::{Profile, Pvi, VCurve};
use crate::{err, Result};

/// Largest vertical distance a point may have from its line, in metres,
/// when `TOL=` is not given.
pub const DEFAULT_TOL: f64 = 0.5;

/// Points nearer than this in station are duplicates: a line through them
/// has no grade.
const DUPLICATE_TOL: f64 = 1e-9;

/// Neighbouring lines whose grades differ by less than this (m/m) are
/// parallel: their PVI would be at infinity.
const PARALLEL_TOL: f64 = 1e-12;

/// One fitted line: a run of consecutive points and the regression line
/// through them. `max_dev` and `rms_dev` are measured against this line, the
/// test the greedy split uses; [`profile_deviations`] measures the same
/// points against the saved profile, which is what the report shows.
#[derive(Debug, Clone, PartialEq)]
pub struct FitLine {
    /// Number of points in the run.
    pub points: usize,
    /// Rise per station (m/m) along the line.
    pub grade: f64,
    /// The line at the run's first point: (station, elevation).
    pub start: (f64, f64),
    /// The line at the run's last point: (station, elevation).
    pub end: (f64, f64),
    /// Largest vertical distance of the run's points from the line.
    pub max_dev: f64,
    /// Root-mean-square vertical distance of the run's points.
    pub rms_dev: f64,
}

impl FitLine {
    /// The line's elevation at `station`.
    pub fn elevation_at(&self, station: f64) -> f64 {
        self.start.1 + self.grade * (station - self.start.0)
    }

    fn new(points: &[(f64, f64)]) -> Self {
        let n = points.len() as f64;
        let mean_s = points.iter().map(|p| p.0).sum::<f64>() / n;
        let mean_z = points.iter().map(|p| p.1).sum::<f64>() / n;
        let mut sss = 0.0;
        let mut ssz = 0.0;
        for &(s, z) in points {
            let ds = s - mean_s;
            sss += ds * ds;
            ssz += ds * (z - mean_z);
        }
        let grade = ssz / sss;
        let at = |s: f64| mean_z + grade * (s - mean_s);
        let devs: Vec<f64> = points.iter().map(|&(s, z)| (z - at(s)).abs()).collect();
        let max_dev = devs.iter().copied().fold(0.0, f64::max);
        let rms_dev = (devs.iter().map(|d| d * d).sum::<f64>() / n).sqrt();
        let (first, last) = (points[0].0, points[points.len() - 1].0);
        Self { points: points.len(), grade, start: (first, at(first)), end: (last, at(last)), max_dev, rms_dev }
    }
}

/// Fit `points` (station, elevation), in order, with straight lines: each
/// run of consecutive points grows while its regression line keeps every
/// point of the run within `tol` vertically; the first point that does not
/// fit starts the next run. Runs do not share a point, so neighbouring lines
/// meet somewhere between their runs (their PVI). A run needs 2 points, so
/// one point left at the end refuses the fit. Stations must rise; two at the
/// same station are refused.
pub fn fit(points: &[(f64, f64)], tol: f64) -> Result<Vec<FitLine>> {
    if !(tol.is_finite() && tol > 0.0) {
        return err("TOL needs a distance above 0");
    }
    if points.len() < 2 {
        return err("At least 2 points are needed to fit a line");
    }
    for &(s, z) in points {
        if !(s.is_finite() && z.is_finite()) {
            return err("A point has a station or elevation that is not a finite number");
        }
    }
    for i in 0..points.len() - 1 {
        if points[i + 1].0 - points[i].0 <= DUPLICATE_TOL {
            return err(format!(
                "Points {} and {} are at the same station ({:.3}); a profile's stations must rise. Remove one",
                i + 1,
                i + 2,
                points[i].0
            ));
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

/// The PVIs of a chain of fitted lines: the first line's start, the meeting
/// of each neighbouring pair (where their lines cross) and the last line's
/// end. `curve`, when given, puts a symmetric parabola of that length on
/// every interior PVI (the ends have none).
///
/// A PVI that does not lie after the one before it would run a line
/// backwards while the deviations stay tiny; that is refused, naming the
/// line.
pub fn pvis(lines: &[FitLine], curve: Option<f64>) -> Result<Vec<Pvi>> {
    let Some(first) = lines.first() else { return err("No fitted lines: nothing to build") };
    let mut out = Vec::with_capacity(lines.len() + 1);
    out.push(Pvi::new(first.start.0, first.start.1));
    for (i, pair) in lines.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        if (a.grade - b.grade).abs() < PARALLEL_TOL {
            return err(format!(
                "Fitted lines {} and {} are parallel: they have no PVI to meet at. Raise TOL= or remove the step in the points.",
                i + 1,
                i + 2
            ));
        }
        let s = a.start.0 + (b.start.1 - a.start.1 + b.grade * (a.start.0 - b.start.0)) / (a.grade - b.grade);
        out.push(Pvi::new(s, a.elevation_at(s)));
    }
    let last = lines[lines.len() - 1].end;
    out.push(Pvi::new(last.0, last.1));
    // Every tangent must run forward in station: a near-parallel neighbour
    // can put a PVI behind its line's start or beyond its end.
    for (i, pair) in out.windows(2).enumerate() {
        if pair[1].station > pair[0].station {
            continue;
        }
        // The tangent between PVI i and i + 1 belongs to line i.
        let which = i + 1;
        return err(format!(
            "Fitted line {which} runs backwards: its PVI at station {:.3} is not after station {:.3}. Raise TOL= or remove the step in the points.",
            pair[1].station, pair[0].station
        ));
    }
    if let Some(l) = curve {
        if !(l.is_finite() && l > 0.0) {
            return err("L needs a curve length above 0");
        }
        let inner = out.len().saturating_sub(2);
        for p in out.iter_mut().skip(1).take(inner) {
            p.curve = Some(VCurve::Parabola { length: Some(l), k: None });
        }
    }
    Ok(out)
}

/// One fitted line's points measured against the profile that was built
/// from [`pvis`].
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileDeviation {
    /// The line's number among the fitted lines, 1-based.
    pub line: usize,
    /// Largest vertical distance of the line's points from the profile.
    pub max_dev: f64,
    /// Root-mean-square vertical distance of the line's points.
    pub rms_dev: f64,
}

/// Measure each fitted line's own points against `profile`, the profile
/// built from [`pvis`] (curves included).
///
/// Inside a run the profile follows the run's line unless a neighbouring
/// line crosses it before the run ends: the PVI is then inside the run, and
/// the profile follows the neighbour across the crossing. The run's points
/// can therefore be further from the saved profile than from their own line
/// (up to twice the fit tolerance). `lines` must be the runs [`fit`] made
/// from `points`, in order.
pub fn profile_deviations(points: &[(f64, f64)], lines: &[FitLine], profile: &Profile) -> Vec<ProfileDeviation> {
    let mut first = 0;
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        let end = (first + line.points).min(points.len());
        let mut max_dev = 0.0f64;
        let mut sum_sq = 0.0;
        let mut n = 0usize;
        for &(s, z) in &points[first.min(end)..end] {
            // Every point lies between the profile's first and last PVI, so
            // the built profile gives each one an elevation.
            let Some(zp) = profile.elevation_at(s) else { continue };
            let d = (z - zp).abs();
            max_dev = max_dev.max(d);
            sum_sq += d * d;
            n += 1;
        }
        let rms_dev = if n > 0 { (sum_sq / n as f64).sqrt() } else { 0.0 };
        out.push(ProfileDeviation { line: i + 1, max_dev, rms_dev });
        first = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(list: &[(f64, f64)]) -> Vec<(f64, f64)> {
        list.to_vec()
    }

    #[test]
    fn greedy_runs_split_where_the_line_stops_fitting() {
        // Three points at 100 then three on a 10 % grade: the fourth point
        // alone makes the first line's worst deviation 0.4 m, over TOL=0.2.
        let lines = fit(&pts(&[(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 101.0), (40.0, 102.0), (50.0, 103.0)]), 0.2).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].points, 3);
        assert!((lines[0].grade - 0.0).abs() < 1e-12);
        assert_eq!(lines[0].start, (0.0, 100.0));
        assert_eq!(lines[0].end, (20.0, 100.0));
        assert_eq!((lines[0].max_dev, lines[0].rms_dev), (0.0, 0.0));
        assert_eq!(lines[1].points, 3);
        assert!((lines[1].grade - 0.1).abs() < 1e-12);
        assert_eq!(lines[1].start, (30.0, 101.0));
        assert_eq!(lines[1].end, (50.0, 103.0));
        assert_eq!((lines[1].max_dev, lines[1].rms_dev), (0.0, 0.0));
    }

    #[test]
    fn tolerance_is_vertical_and_inclusive() {
        // A humble 1 m bump over 20 m: one line at TOL=0.7 (worst 0.667 m),
        // two at TOL=0.5 (0.333 m either side of 10).
        let p = pts(&[(0.0, 0.0), (10.0, 1.0), (20.0, 0.0)]);
        let one = fit(&p, 0.7).unwrap();
        assert_eq!(one.len(), 1);
        assert!((one[0].grade - 0.0).abs() < 1e-12);
        assert!((one[0].max_dev - 2.0 / 3.0).abs() < 1e-9, "{}", one[0].max_dev);
        assert!((one[0].rms_dev - (2.0f64 / 9.0).sqrt()).abs() < 1e-9, "{}", one[0].rms_dev);
        // Four points give the second run its two: the first bump stays
        // apart from the flat pair after it.
        let p4 = pts(&[(0.0, 0.0), (10.0, 1.0), (20.0, 0.0), (30.0, 0.0)]);
        let two = fit(&p4, 0.5).unwrap();
        assert_eq!(two.len(), 2);
        assert_eq!(two[0].points, 2);
        assert!((two[0].grade - 0.1).abs() < 1e-12);
        assert_eq!(two[1].points, 2);
        assert!((two[1].grade - 0.0).abs() < 1e-12);
    }

    #[test]
    fn neighbouring_lines_meet_at_the_pvi() {
        let lines = fit(&pts(&[(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 101.0), (40.0, 102.0), (50.0, 103.0)]), 0.2).unwrap();
        let pvis = pvis(&lines, None).unwrap();
        assert_eq!(pvis.len(), 3);
        assert_eq!((pvis[0].station, pvis[0].elevation), (0.0, 100.0));
        assert!((pvis[1].station - 20.0).abs() < 1e-9);
        assert!((pvis[1].elevation - 100.0).abs() < 1e-9);
        assert_eq!((pvis[2].station, pvis[2].elevation), (50.0, 103.0));
        assert!(pvis.iter().all(|p| p.curve.is_none()));
    }

    #[test]
    fn a_curve_goes_on_the_interior_pvis_only() {
        // Three runs: flat at 100, up at 10 % from 102, flat at 105. The
        // lines meet at station 20 (z 100) and station 70 (z 105).
        let data = [
            (0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 100.0),
            (40.0, 102.0), (50.0, 103.0), (60.0, 104.0), (70.0, 105.0),
            (80.0, 105.0), (90.0, 105.0), (100.0, 105.0),
        ];
        let lines = fit(&pts(&data), 0.2).unwrap();
        assert_eq!(lines.len(), 3);
        let pvis = pvis(&lines, Some(20.0)).unwrap();
        assert_eq!(pvis.len(), 4);
        assert!(pvis[0].curve.is_none());
        assert_eq!(pvis[1].curve, Some(VCurve::Parabola { length: Some(20.0), k: None }));
        assert_eq!(pvis[2].curve, Some(VCurve::Parabola { length: Some(20.0), k: None }));
        assert!(pvis[3].curve.is_none());
        assert!((pvis[1].station - 20.0).abs() < 1e-9, "{}", pvis[1].station);
        assert!((pvis[1].elevation - 100.0).abs() < 1e-9);
        assert!((pvis[2].station - 70.0).abs() < 1e-9, "{}", pvis[2].station);
        assert!((pvis[2].elevation - 105.0).abs() < 1e-9);
        // The curves fit between the PVIs: 20 m to each side, 40 m apart.
        crate::profile::Profile::build(&pvis).unwrap();
    }

    #[test]
    fn deviations_are_measured_against_the_saved_profile() {
        // TOL=0.2 splits the runs: flat at 100 to station 20, then three
        // points on 10 % from (30, 99). The lines cross at station 40,
        // inside the second run, so the saved profile is flat at 100 up to
        // 40: the point at station 30 is 1 m below it, though it is on its
        // own line.
        let data = [(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 99.0), (40.0, 100.0), (50.0, 101.0)];
        let p = pts(&data);
        let lines = fit(&p, 0.2).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[1].max_dev, lines[1].rms_dev), (0.0, 0.0), "on its own line");
        let profile = Profile::build(&pvis(&lines, None).unwrap()).unwrap();
        let devs = profile_deviations(&p, &lines, &profile);
        assert_eq!(devs.len(), 2);
        assert_eq!((devs[0].line, devs[0].max_dev, devs[0].rms_dev), (1, 0.0, 0.0));
        assert_eq!(devs[1].line, 2);
        assert!((devs[1].max_dev - 1.0).abs() < 1e-9, "{}", devs[1].max_dev);
        assert!((devs[1].rms_dev - (1.0f64 / 3.0).sqrt()).abs() < 1e-9, "{}", devs[1].rms_dev);
        // A 20 m curve on the PVI at station 40 lifts the profile at 40 by
        // 0.25 m (L·Δg/8); the report follows the curve.
        let curved = Profile::build(&pvis(&lines, Some(20.0)).unwrap()).unwrap();
        let devs = profile_deviations(&p, &lines, &curved);
        assert!((devs[1].max_dev - 1.0).abs() < 1e-9, "{}", devs[1].max_dev);
        assert!((devs[1].rms_dev - (1.0625f64 / 3.0).sqrt()).abs() < 1e-9, "{}", devs[1].rms_dev);
    }

    #[test]
    fn a_lone_last_point_is_refused() {
        let p = pts(&[(0.0, 0.0), (10.0, 0.0), (20.0, 5.0), (30.0, 5.0), (40.0, 10.0)]);
        let e = fit(&p, 0.001).unwrap_err();
        assert!(e.to_string().contains("Point 5 (the last)"), "{e}");
    }

    #[test]
    fn parallel_lines_have_no_pvi() {
        let lines = fit(&pts(&[(0.0, 100.0), (10.0, 100.0), (20.0, 100.0), (30.0, 200.0), (40.0, 200.0)]), 0.5).unwrap();
        assert_eq!(lines.len(), 2);
        let e = pvis(&lines, None).unwrap_err();
        assert!(e.to_string().contains("parallel"), "{e}");
    }

    #[test]
    fn a_pvi_that_runs_a_line_backwards_is_refused() {
        // Runs of two: up at 100 % then up at 50 % from lower ground. The
        // extended lines cross at station -10, before the first PVI.
        let lines = fit(&pts(&[(0.0, 0.0), (10.0, 10.0), (20.0, 5.0), (30.0, 10.0)]), 0.001).unwrap();
        assert_eq!(lines.len(), 2);
        let e = pvis(&lines, None).unwrap_err();
        assert!(e.to_string().contains("backwards"), "{e}");
        // And the same beyond the last point: a steeper line starting low
        // crosses the first at station 40, past the end at 30.
        let lines = fit(&pts(&[(0.0, 0.0), (10.0, 10.0), (20.0, 0.0), (30.0, 20.0)]), 0.001).unwrap();
        let e = pvis(&lines, None).unwrap_err();
        assert!(e.to_string().contains("backwards"), "{e}");
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(fit(&pts(&[(0.0, 1.0)]), 0.5).is_err(), "one point");
        assert!(fit(&pts(&[(0.0, 1.0), (10.0, 1.0)]), 0.0).is_err(), "TOL 0");
        assert!(fit(&pts(&[(0.0, 1.0), (0.0, 2.0)]), 0.5).is_err(), "duplicate station");
        assert!(fit(&pts(&[(10.0, 1.0), (0.0, 2.0)]), 0.5).is_err(), "falling stations");
        let lines = fit(&pts(&[(0.0, 1.0), (10.0, 2.0)]), 0.5).unwrap();
        assert!(pvis(&lines, Some(0.0)).is_err(), "L 0");
    }
}
