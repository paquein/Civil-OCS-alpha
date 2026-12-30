// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer back-of-walk check and final validation
//! (`_design_elev`, `evaluate_bow`, `n_rings_limit` and `validate_design`
//! in the Python, py 1521–1733).
//!
//! Back of walk is priority 4: the design BOW (design + curb rise + 2 % of
//! the walk width) should sit at or below the existing 1 m back-of-walk
//! profile so property drainage doesn't run into the road. Where it is
//! higher, movable PVIs are lowered within the target band only; grades,
//! catch basin rings and flow (priorities 1–3) are never broken for it.

use super::design::{grade, ground_interp, seg_dev};
use super::flow::is_noncb_sag;
use super::input::*;

/// Design elevation at any station (linear between PVIs, held level past
/// the ends). NaN when there are no PVIs: a design with none has no level.
pub fn design_elev(pvis: &[Pvi], s: f64) -> f64 {
    if pvis.is_empty() {
        return f64::NAN;
    }
    if s <= pvis[0].station {
        return pvis[0].elevation;
    }
    for w in pvis.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if a.station <= s && s <= b.station {
            return a.elevation + grade(a, b) * (s - a.station);
        }
    }
    pvis[pvis.len() - 1].elevation
}

/// Riser rings a catch basin rim may move either way (`cb_tol / cb_step`,
/// rounded half to even like Python's `round`).
pub fn n_rings_limit(params: &DesignParams) -> i32 {
    (params.cb_tol / params.cb_step).round_ties_even() as i32
}

/// Bow samples within the design's station range where the design BOW
/// (design + `offset`) is above the existing BOW: (station, excess). The
/// design BOW offset is `curb_rise + 0.02 * walk_width`, as
/// [`evaluate_bow`] forms it; the checker reads this list without the
/// lowering pass.
pub fn bow_exceedances(pv: &[Pvi], bow_pts: &[GroundPoint], offset: f64) -> Vec<(f64, f64)> {
    exceedances(pv, bow_pts, offset)
}

fn exceedances(pv: &[Pvi], bow_pts: &[GroundPoint], offset: f64) -> Vec<(f64, f64)> {
    if pv.is_empty() {
        return Vec::new();
    }
    let (s0, s1) = (pv[0].station, pv[pv.len() - 1].station);
    let mut out = Vec::new();
    for bp in bow_pts {
        if s0 - 1e-6 <= bp.station && bp.station <= s1 + 1e-6 {
            let d_bow = design_elev(pv, bp.station) + offset;
            if d_bow > bp.elevation + 1e-6 {
                out.push((bp.station, d_bow - bp.elevation));
            }
        }
    }
    out
}

/// Segment `si` keeps its catch basin end the low point: it must fall into
/// a CB at its right end and rise away from a CB at its left end.
fn cb_low_ok(trial: &[Pvi], si: usize, params: &DesignParams, cb_map: &CbMap) -> bool {
    let (sa, sb) = (&trial[si], &trial[si + 1]);
    let gg = grade(sa, sb);
    if cb_map.contains(sb.station) && gg > -params.hard_min_grade + 1e-9 {
        return false;
    }
    if cb_map.contains(sa.station) && gg < params.hard_min_grade - 1e-9 {
        return false;
    }
    true
}

/// Lowered copy of PVI `p` by `lower_by`: a catch basin moves in whole
/// riser rings from its target (at most `n_rings_limit` down), any other
/// PVI no lower than ground − `tol` (BOW may use only the target band).
fn lowered(ground: &[GroundPoint], p: &Pvi, lower_by: f64, params: &DesignParams, cb_map: &CbMap) -> f64 {
    if let Some(target) = cb_map.get(p.station) {
        let want = p.elevation - lower_by;
        let new_rings = (((want - target) / params.cb_step + 1e-9).floor() as i32).max(-n_rings_limit(params));
        target + f64::from(new_rings) * params.cb_step
    } else {
        let low = ground_interp(ground, p.station) - params.tol;
        let e = p.elevation - lower_by;
        if low > e { low } else { e }
    }
}

/// True if `trial` (PVI `idx` changed) keeps both segments at `idx` legal
/// (grade floor and max, CB low points, within `tol` of ground) and makes
/// no sag away from a catch basin at `idx` or its neighbours.
fn trial_ok(ground: &[GroundPoint], trial: &[Pvi], idx: usize, params: &DesignParams, cb_map: &CbMap) -> bool {
    for si in [idx - 1, idx] {
        if si + 1 >= trial.len() {
            continue;
        }
        let (sa, sb) = (&trial[si], &trial[si + 1]);
        let gg = grade(sa, sb).abs();
        if gg < params.hard_min_grade - 1e-9 || gg > params.max_grade + 1e-9 {
            return false;
        }
        if !cb_low_ok(trial, si, params, cb_map) {
            return false;
        }
        if seg_dev(ground, sa.station, sa.elevation, sb.station, sb.elevation) > params.tol + 1e-9 {
            return false;
        }
    }
    !(idx - 1..=idx + 1).any(|jj| is_noncb_sag(trial, jj, cb_map))
}

/// Back of walk check. Design BOW = design + `curb_rise` (0.16 standard
/// curb and gutter, 0.075 rolled) + 2 % × `walk_width`; it should match or
/// sit below the existing BOW profile `bow_pts`. Where it is higher, inner
/// PVIs are lowered by the local excess (or half of it), at most 8 passes,
/// keeping every limit (see `trial_ok`). Returns the PVIs, one summary
/// warning and the exceedances left over (station, excess).
pub fn evaluate_bow(
    ground: &[GroundPoint],
    pvis: &[Pvi],
    bow_pts: &[GroundPoint],
    params: &DesignParams,
    cb_map: &CbMap,
    curb_rise: f64,
    walk_width: f64,
) -> (Vec<Pvi>, Vec<String>, Vec<(f64, f64)>) {
    let offset = curb_rise + 0.02 * walk_width;
    let mut warnings = Vec::new();
    let mut current = pvis.to_vec();

    let exc = exceedances(&current, bow_pts, offset);
    if exc.is_empty() {
        warnings.push(format!(
            "Back of walk OK: design BOW (design +{:.0}mm) is at or below the existing 1m back-of-walk profile everywhere.",
            offset * 1000.0
        ));
        return (current, warnings, exc);
    }

    for _ in 0..8 {
        let exc = exceedances(&current, bow_pts, offset);
        if exc.is_empty() {
            break;
        }
        let mut improved = false;
        for idx in 1..current.len().saturating_sub(1) {
            let p = current[idx];
            let (s_lo, s_hi) = (current[idx - 1].station, current[idx + 1].station);
            let need = exc
                .iter()
                .filter(|(s, _)| s_lo <= *s && *s <= s_hi)
                .map(|&(_, e)| e)
                .reduce(|m, e| if e > m { e } else { m });
            let Some(need) = need else { continue };

            for factor in [1.0, 0.5] {
                let new_e = lowered(ground, &p, need * factor, params, cb_map);
                if new_e >= p.elevation - 1e-9 {
                    continue;
                }
                let cand = Pvi::new(p.station, new_e, p.note);
                let mut trial = current.clone();
                trial[idx] = cand;
                if trial_ok(ground, &trial, idx, params, cb_map) {
                    current[idx] = cand;
                    improved = true;
                    break;
                }
            }
        }
        if !improved {
            break;
        }
    }

    let exc = exceedances(&current, bow_pts, offset);
    if let Some(&(first_s, first_e)) = exc.first() {
        let worst = exc.iter().fold((first_s, first_e), |w, &t| if t.1 > w.1 { t } else { w });
        warnings.push(format!(
            "Back of walk: design BOW still ABOVE the existing 1m back-of-walk profile at {} of {} sample(s); \
             worst +{:.0}mm at sta {:.2}. Could not lower further within grade/tolerance/CB-ring limits -- \
             review: property drainage may run into the road here.",
            exc.len(),
            bow_pts.len(),
            worst.1 * 1000.0,
            worst.0
        ));
    } else {
        warnings.push(
            "Back of walk: design lowered where needed -- BOW now at or below the existing 1m back-of-walk profile everywhere."
                .to_string(),
        );
    }
    (current, warnings, exc)
}

/// One design tangent in the validation report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub from: f64,
    pub to: f64,
    pub length: f64,
    pub grade_pct: f64,
}

/// The finished design checked against ground (`validate_design`'s dict).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ValidationReport {
    pub max_deviation_m: f64,
    pub max_deviation_station: Option<f64>,
    pub segments: Vec<Segment>,
    /// Below the 0.5 % target (soft, review).
    pub min_grade_violations: Vec<Segment>,
    /// Below the 0.35 % floor (should be zero except extreme cases).
    pub hard_min_violations: Vec<Segment>,
    /// Steeper than the max grade (hard, should be zero).
    pub max_grade_violations: Vec<Segment>,
    /// Ground samples beyond the target tol: (station, deviation). Allowed
    /// only where water flow forced it.
    pub tolerance_violations: Vec<(f64, f64)>,
    /// Ground samples beyond the soft cap: expected only on segments a
    /// "Flow fix" warning flagged.
    pub hard_tol_violations: Vec<(f64, f64)>,
    /// Catch basins with no PVI or missed by more than cb_tol: (station, message).
    pub cb_violations: Vec<(f64, String)>,
    /// Design sags with no catch basin (should be zero).
    pub ponding_points: Vec<f64>,
}

/// The design's low points (a PVI the grade falls to and rises from, as
/// `is_noncb_sag` reads one) against the catch basins: the user's rule is
/// that every low point has a catch basin.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LowPoints {
    /// Low points at a catch basin's station.
    pub at_catch_basin: usize,
    /// Low points with no catch basin: water ponds there.
    pub elsewhere: usize,
    /// The catch basins given.
    pub catch_basins: usize,
}

/// Counts the low points of `pvis` at and away from the catch basins.
pub fn low_points(pvis: &[Pvi], cb_map: &CbMap) -> LowPoints {
    let mut out = LowPoints { catch_basins: cb_map.0.len(), ..Default::default() };
    for j in 1..pvis.len().saturating_sub(1) {
        let falls_then_rises = super::design::grade(&pvis[j - 1], &pvis[j]) < -1e-9 && super::design::grade(&pvis[j], &pvis[j + 1]) > 1e-9;
        if !falls_then_rises {
            continue;
        }
        if cb_map.contains(pvis[j].station) {
            out.at_catch_basin += 1;
        } else {
            out.elsewhere += 1;
        }
    }
    out
}

impl LowPoints {
    /// One or two sentences: how many low points sit at catch basins, how
    /// many have none, and the catch basins that are not at a low point.
    pub fn summary(&self) -> String {
        let total = self.at_catch_basin + self.elsewhere;
        let mut t = match (total, self.at_catch_basin, self.elsewhere) {
            (0, _, _) => "No low points: the profile drains to its ends.".to_owned(),
            (1, 1, _) => "The 1 low point is at a catch basin.".to_owned(),
            (n, at, 0) => format!("All {n} low points are at catch basins ({at} of {n})."),
            (n, at, 1) => format!("{at} of {n} low point{} at a catch basin; 1 has none (water ponds there).", if n == 1 { " is" } else { "s are" }),
            (n, at, off) => format!("{at} of {n} low points are at a catch basin; {off} have none (water ponds there)."),
        };
        let spare = self.catch_basins.saturating_sub(self.at_catch_basin);
        if spare > 0 {
            t.push_str(&format!(
                " {spare} of {} catch basin{} not at a low point.",
                self.catch_basins,
                match (self.catch_basins, spare) {
                    (1, _) => " is",
                    (_, 1) => "s is",
                    _ => "s are",
                }
            ));
        }
        t
    }
}

/// Re-checks the finished design against ground: max deviation, grade
/// violations segment by segment, catch basin misses and ponding.
pub fn validate_design(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> ValidationReport {
    let mut report = ValidationReport::default();

    for j in 1..pvis.len().saturating_sub(1) {
        if is_noncb_sag(pvis, j, cb_map) {
            report.ponding_points.push(pvis[j].station);
        }
    }

    for &(cb_sta, cb_elev) in &cb_map.0 {
        // dict {station: PVI}: the last PVI at a station wins
        match pvis.iter().rev().find(|p| p.station == cb_sta) {
            None => report.cb_violations.push((cb_sta, "no PVI at catch basin station".to_string())),
            Some(p) if (p.elevation - cb_elev).abs() > params.cb_tol + 1e-6 => report.cb_violations.push((
                cb_sta,
                format!(
                    "design {:.4} is {:.0}mm from CB target {:.4} (limit {:.0}mm)",
                    p.elevation,
                    (p.elevation - cb_elev).abs() * 1000.0,
                    cb_elev,
                    params.cb_tol * 1000.0
                ),
            )),
            Some(_) => {}
        }
    }

    let mut g_idx = 0;
    for w in pvis.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let length = b.station - a.station;
        let grade = if length != 0.0 { (b.elevation - a.elevation) / length } else { 0.0 };
        let seg = Segment { from: a.station, to: b.station, length, grade_pct: grade * 100.0 };
        report.segments.push(seg);

        if grade.abs() < params.min_grade - 1e-6 {
            report.min_grade_violations.push(seg);
        }
        if grade.abs() < params.hard_min_grade - 1e-6 {
            report.hard_min_violations.push(seg);
        }
        if grade.abs() > params.max_grade + 1e-6 {
            report.max_grade_violations.push(seg);
        }

        // every ground sample up to this segment's end (each counted once)
        while g_idx < ground.len() && ground[g_idx].station <= b.station + 1e-9 {
            let gp = ground[g_idx];
            if a.station - 1e-9 <= gp.station && gp.station <= b.station + 1e-9 {
                let dev = (gp.elevation - (a.elevation + grade * (gp.station - a.station))).abs();
                if dev > report.max_deviation_m {
                    report.max_deviation_m = dev;
                    report.max_deviation_station = Some(gp.station);
                }
                if dev > params.tol + 1e-6 {
                    report.tolerance_violations.push((gp.station, dev));
                }
                if dev > params.hard_tol + 1e-6 {
                    report.hard_tol_violations.push((gp.station, dev));
                }
            }
            g_idx += 1;
        }
    }
    report
}

#[cfg(test)]
mod low_point_tests {
    use super::*;

    fn pvis(pts: &[(f64, f64)]) -> Vec<Pvi> {
        pts.iter().map(|&(s, e)| Pvi::new(s, e, PviNote::Anchor)).collect()
    }

    /// Low points are counted at and away from the catch basins, and the
    /// summary says how many sit at one.
    #[test]
    fn low_points_are_counted_against_the_catch_basins() {
        // Sags at 50 and 150, a crest at 100.
        let design = pvis(&[(0.0, 101.0), (50.0, 100.0), (100.0, 101.0), (150.0, 100.0), (200.0, 101.0)]);
        let none = low_points(&design, &CbMap::default());
        assert_eq!(none, LowPoints { at_catch_basin: 0, elsewhere: 2, catch_basins: 0 });
        assert_eq!(none.summary(), "0 of 2 low points are at a catch basin; 2 have none (water ponds there).");
        let one = low_points(&design, &CbMap(vec![(50.0, 100.0)]));
        assert_eq!(one.summary(), "1 of 2 low points are at a catch basin; 1 has none (water ponds there).");
        let both = low_points(&design, &CbMap(vec![(50.0, 100.0), (150.0, 100.0)]));
        assert_eq!(both, LowPoints { at_catch_basin: 2, elsewhere: 0, catch_basins: 2 });
        assert_eq!(both.summary(), "All 2 low points are at catch basins (2 of 2).");
        // A catch basin on a tangent that only falls is not a low point.
        let spare = low_points(&design, &CbMap(vec![(50.0, 100.0), (150.0, 100.0), (25.0, 100.5)]));
        assert_eq!(spare.summary(), "All 2 low points are at catch basins (2 of 2). 1 of 3 catch basins is not at a low point.");
        // One low point, and none.
        let single = pvis(&[(0.0, 101.0), (50.0, 100.0), (100.0, 101.0)]);
        assert_eq!(low_points(&single, &CbMap(vec![(50.0, 100.0)])).summary(), "The 1 low point is at a catch basin.");
        assert_eq!(low_points(&single, &CbMap::default()).summary(), "0 of 1 low point is at a catch basin; 1 has none (water ponds there).");
        let ramp = pvis(&[(0.0, 100.0), (100.0, 101.0)]);
        assert_eq!(low_points(&ramp, &CbMap::default()).summary(), "No low points: the profile drains to its ends.");
        assert_eq!(low_points(&ramp, &CbMap(vec![(50.0, 100.5)])).summary(), "No low points: the profile drains to its ends. 1 of 1 catch basin is not at a low point.");
    }
}
