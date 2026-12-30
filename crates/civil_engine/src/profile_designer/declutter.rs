// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer declutter pass. Not in the Python: it answers the
//! "Micro-PVI clustering" bug and the "no fixed minimum tangent length,
//! but avoid repetitive PVIs close together" rule of
//! `ponding_criteria_resolved.md` ("fewest PVIs" is priority 5, under
//! flow, grades and deviation, so a drop may break none of those).

use super::design::{grade, ground_interp, seg_dev};
use super::input::*;

/// A PVI within this (m) of the line through its neighbours is on it: it
/// changes nothing and goes, whatever its note (catch basins, start and
/// end stay).
const COLLINEAR: f64 = 0.001;

/// One PVI the declutter pass dropped, and why. The checker reports
/// these as issues of a finished profile, with the same test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DeclutterDrop {
    /// Within 1 mm of the line through its neighbours `from` and `to`.
    Collinear { station: f64, from: f64, to: f64 },
    /// `gap` m from its nearest neighbour; the tangent `from`-`to` that
    /// skips it reads `grade` (per unit) with `max_dev` m from ground.
    Crowded { station: f64, gap: f64, from: f64, to: f64, grade: f64, max_dev: f64 },
}

impl DeclutterDrop {
    pub fn station(self) -> f64 {
        match self {
            DeclutterDrop::Collinear { station, .. } | DeclutterDrop::Crowded { station, .. } => station,
        }
    }

    /// The designer's review line for this drop.
    pub fn warning(self) -> String {
        match self {
            DeclutterDrop::Collinear { station, from, to } => format!(
                "Declutter: dropped the PVI at sta {station:.2}, on the line from sta {from:.2} to {to:.2} (the profile is the same without it)."
            ),
            DeclutterDrop::Crowded { station, gap, from, to, grade, max_dev } => format!(
                "Declutter: dropped the PVI at sta {station:.2}, {gap:.1} m from its neighbour -- merged segment {from:.1}-{to:.1} reads {:.2}% grade, max deviation {:.0}mm.",
                grade * 100.0,
                max_dev * 1000.0
            ),
        }
    }
}

/// Drops the PVIs that only add to the count, repeating until none is
/// left:
/// - a PVI on the straight line through its neighbours (within 1 mm): the
///   profile is the same without it;
/// - an unlocked PVI closer than `min_pvi_spacing` to a neighbour, when
///   both legs around it run the same way (no crest or sag is lost) and
///   the merged tangent keeps the grade floor and maximum and deviates no
///   more than the legs it replaces already did (or the 75 mm cap).
///
/// Start, end and catch basins never go; an anchor goes only in the
/// crowded case, where the design does not break at it anyway. Returns
/// the PVIs and one warning per drop.
pub fn declutter(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    let (current, drops) = declutter_drops(ground, pvis, params, cb_map);
    (current, drops.into_iter().map(DeclutterDrop::warning).collect())
}

/// [`declutter`] with each drop as data, in the order they were made.
pub fn declutter_drops(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<DeclutterDrop>) {
    let mut current = pvis.to_vec();
    let mut drops = Vec::new();
    let is_control = |p: &Pvi| matches!(p.note, PviNote::Start | PviNote::End | PviNote::AnchorEnd | PviNote::CatchBasin) || cb_map.contains(p.station);

    // The lossless drops first (a collinear PVI changes nothing), then the
    // crowded ones; a crowded drop can line up its neighbours, so repeat.
    let mut changed = true;
    while changed {
        changed = false;
        let mut k = 1;
        while k + 1 < current.len() {
            let (a, p, b) = (current[k - 1], current[k], current[k + 1]);
            let on_line = a.elevation + grade(&a, &b) * (p.station - a.station);
            if !is_control(&p) && (p.elevation - on_line).abs() <= COLLINEAR {
                drops.push(DeclutterDrop::Collinear { station: p.station, from: a.station, to: b.station });
                current.remove(k);
                changed = true;
                continue;
            }
            k += 1;
        }
        if changed {
            continue;
        }
        let mut k = 1;
        while k + 1 < current.len() {
            let (a, p, b) = (current[k - 1], current[k], current[k + 1]);
            let crowded = p.station - a.station < params.min_pvi_spacing - 1e-9 || b.station - p.station < params.min_pvi_spacing - 1e-9;
            if !is_control(&p) && crowded && merge_keeps_rules(ground, &a, &p, &b, params) {
                drops.push(DeclutterDrop::Crowded {
                    station: p.station,
                    gap: (p.station - a.station).min(b.station - p.station),
                    from: a.station,
                    to: b.station,
                    grade: grade(&a, &b),
                    max_dev: seg_dev(ground, a.station, a.elevation, b.station, b.elevation),
                });
                current.remove(k);
                changed = true;
                continue;
            }
            k += 1;
        }
    }
    (current, drops)
}

/// Whether the tangent from `a` to `b` may replace the legs through `p`:
/// both legs run the same way, the merged grade is within the floor and
/// the maximum, and its deviation is at most what the legs (and `p`
/// itself) already had, or the hard cap.
fn merge_keeps_rules(ground: &[GroundPoint], a: &Pvi, p: &Pvi, b: &Pvi, params: &DesignParams) -> bool {
    let (g1, g2) = (grade(a, p), grade(p, b));
    if g1.signum() != g2.signum() {
        return false;
    }
    let g = grade(a, b);
    if g.abs() < params.hard_min_grade - 1e-9 || g.abs() > params.max_grade + 1e-9 {
        return false;
    }
    let da = seg_dev(ground, a.station, a.elevation, p.station, p.elevation);
    let db = seg_dev(ground, p.station, p.elevation, b.station, b.elevation);
    let dp = (p.elevation - ground_interp(ground, p.station)).abs();
    let limit = params.hard_tol.max(da).max(db).max(dp);
    seg_dev(ground, a.station, a.elevation, b.station, b.elevation) <= limit + 1e-9
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_ground() -> Vec<GroundPoint> {
        (0..=20).map(|i| GroundPoint { station: f64::from(i) * 5.0, elevation: 100.0 + 0.004 * f64::from(i) * 5.0 }).collect()
    }

    fn pvi(s: f64, e: f64, note: PviNote) -> Pvi {
        Pvi::new(s, e, note)
    }

    #[test]
    fn a_collinear_run_collapses_to_its_ends() {
        let ground = flat_ground();
        // Five PVIs on one 0.35 % line, 2 m apart, about 70 mm above
        // ground: the three inside go, the run's ends (8 m apart) stay.
        let mut pvis = vec![pvi(0.0, 100.0, PviNote::Start)];
        for i in 0..5 {
            let s = 40.0 + 2.0 * f64::from(i);
            pvis.push(pvi(s, 100.23 + 0.0035 * (s - 40.0), PviNote::FlowFix));
        }
        pvis.push(pvi(100.0, 100.4, PviNote::End));
        let (out, warnings) = declutter(&ground, &pvis, &DesignParams::default(), &CbMap::default());
        let stations: Vec<f64> = out.iter().map(|p| p.station).collect();
        assert_eq!(stations, [0.0, 40.0, 48.0, 100.0], "{warnings:?}");
        assert_eq!(warnings.len(), 3);
        assert!(warnings[0].contains("on the line"));
    }

    #[test]
    fn a_crowded_pvi_goes_when_the_merged_tangent_keeps_the_rules() {
        let ground = flat_ground();
        // Two PVIs 2 m apart on a rising run, a bend of 10 mm between them.
        let pvis = vec![
            pvi(0.0, 100.0, PviNote::Start),
            pvi(50.0, 100.21, PviNote::TolGradeLimit),
            pvi(52.0, 100.23, PviNote::FlowFix),
            pvi(100.0, 100.40, PviNote::End),
        ];
        let (out, warnings) = declutter(&ground, &pvis, &DesignParams::default(), &CbMap::default());
        assert_eq!(out.len(), 3, "{warnings:?}");
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("2.0 m from its neighbour"), "{}", warnings[0]);
    }

    #[test]
    fn a_crest_a_catch_basin_and_the_ends_stay() {
        let ground = flat_ground();
        let cb_map = CbMap(vec![(60.0, 100.2)]);
        // A crest 2 m before a catch basin: the legs change direction at
        // both, so neither goes, crowded or not.
        let pvis = vec![
            pvi(0.0, 100.0, PviNote::Start),
            pvi(58.0, 100.30, PviNote::FlowFixCrest),
            pvi(60.0, 100.20, PviNote::CatchBasin),
            pvi(100.0, 100.40, PviNote::End),
        ];
        let (out, warnings) = declutter(&ground, &pvis, &DesignParams::default(), &cb_map);
        assert_eq!(out, pvis, "{warnings:?}");
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_crowded_pvi_stays_when_the_merge_would_break_a_grade_or_the_deviation() {
        let ground = flat_ground();
        let params = DesignParams::default();
        // Skipping 52 reads 0.25 % from 50 to 54: below the floor, so it stays.
        let flat = vec![pvi(50.0, 100.200, PviNote::Start), pvi(52.0, 100.204, PviNote::FlowFix), pvi(54.0, 100.210, PviNote::End)];
        let (out, _) = declutter(&ground, &flat, &params, &CbMap::default());
        assert_eq!(out.len(), 3);
        // A PVI on the ground where it bends from 0.4 % to 5 %, 2 m from
        // the start: the line that skips it would be 84 mm over the ground
        // at the bend, past the 75 mm cap, so it stays.
        let mut bent: Vec<GroundPoint> = (8..=10).map(|i| GroundPoint { station: f64::from(i) * 5.0, elevation: 100.0 + 0.004 * f64::from(i) * 5.0 }).collect();
        bent.extend((11..=14).map(|i| GroundPoint { station: f64::from(i) * 5.0, elevation: 100.2 + 0.05 * (f64::from(i) * 5.0 - 50.0) }));
        let corner = vec![
            pvi(48.0, 100.192, PviNote::Start),
            pvi(50.0, 100.2, PviNote::FlowFix),
            pvi(70.0, 101.2, PviNote::End),
        ];
        let (out, _) = declutter(&bent, &corner, &params, &CbMap::default());
        assert_eq!(out.len(), 3);
    }
}
