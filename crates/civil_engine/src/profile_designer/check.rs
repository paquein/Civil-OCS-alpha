// SPDX-License-Identifier: GPL-3.0-or-later
//! The Profile Designer backwards: a finished profile checked against the
//! rules the designer designs to (`ponding_criteria_resolved.md`), with
//! the designer's own functions, so a fresh design checks clean and a hand
//! profile is judged by the same numbers.
//!
//! The rules, in the designer's priority order:
//! 1. water flow: a design low point only at a catch basin (`is_noncb_sag`
//!    via `validate_design`); each catch basin has a PVI at its station,
//!    within `cb_tol` of its rim;
//! 2. grades: never flatter than the 0.35 % floor (0.5 % the target,
//!    reported for review) or steeper than the maximum;
//! 3. ground fit: **information, not an issue** (user, 2026-12-01: the
//!    design fills whatever drainage takes). Where the design is more than
//!    the 55 mm the spec names from the ground, the check says how far and
//!    where ([`CheckRun::ground_fit`]);
//! 4. back of walk at or below the existing BOW profile
//!    (`bow_exceedances`);
//! 5. fewest PVIs: a PVI the declutter pass would drop (on the line
//!    through its neighbours, or crowded within `min_pvi_spacing` when the
//!    tangent that skips it keeps every rule) is one too many.

use super::declutter::{declutter_drops, DeclutterDrop};
use super::design::ground_interp;
use super::input::*;
use super::run::BowInput;
use super::validate::{bow_exceedances, design_elev, validate_design};
use crate::{err, Result};

/// What an issue breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueKind {
    /// |grade| below the hard floor (`hard_min_grade`).
    GradeFloor,
    /// |grade| at or above the floor but below the target (`min_grade`): review.
    GradeTarget,
    /// |grade| above `max_grade`.
    GradeMax,
    /// A design sag with no catch basin.
    Ponding,
    /// A catch basin with no PVI at its station.
    CbNoPvi,
    /// The PVI at a catch basin is more than `cb_tol` from its rim.
    CbRim,
    /// Design back of walk above the existing one.
    Bow,
    /// A PVI on the line through its neighbours.
    PviCollinear,
    /// A PVI closer than `min_pvi_spacing` to a neighbour that a legal
    /// tangent replaces.
    PviCrowded,
}

impl IssueKind {
    /// A target rather than a hard rule: the designer lists these for
    /// review, not as failures.
    pub fn is_review(self) -> bool {
        matches!(self, IssueKind::GradeTarget)
    }

    /// The rule's short name, as the readout counts issues by it
    /// ("2 grade, 1 ponding").
    pub fn rule(self) -> &'static str {
        match self {
            IssueKind::GradeFloor | IssueKind::GradeTarget | IssueKind::GradeMax => "grade",
            IssueKind::Ponding => "ponding",
            IssueKind::CbNoPvi | IssueKind::CbRim => "catch basin",
            IssueKind::Bow => "back of walk",
            IssueKind::PviCollinear | IssueKind::PviCrowded => "extra PVI",
        }
    }
}

/// One thing a profile does not meet, at a station or over a range.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub kind: IssueKind,
    /// Where (displayed station, as the ground is given).
    pub station: f64,
    /// The end of the range, for an issue along a tangent or a run of
    /// samples; `None` at a point.
    pub to: Option<f64>,
    /// The measured value, in the kind's unit (grade per unit, metres).
    pub measured: f64,
    /// The limit it is judged against, in the same unit.
    pub limit: f64,
    /// A plain note of what is wrong, with the numbers.
    pub note: String,
}

impl Issue {
    /// The issue in a few words with its numbers, for the label drawn at
    /// it on a profile view ("Grade 9 % > 8 %"); `note` is the full
    /// sentence of the table and the report.
    pub fn short(&self) -> String {
        let m = |v: f64| format!("{:.0}", v * 1000.0);
        match self.kind {
            IssueKind::GradeFloor => format!("Grade {} < {} floor", pct(self.measured), pct(self.limit)),
            IssueKind::GradeTarget => format!("Grade {} < {} target", pct(self.measured), pct(self.limit)),
            IssueKind::GradeMax => format!("Grade {} > {} max", pct(self.measured), pct(self.limit)),
            IssueKind::Ponding => "Low point, no CB: ponds".into(),
            IssueKind::CbNoPvi => "CB with no PVI".into(),
            IssueKind::CbRim => format!("{} mm off CB rim (max {})", m(self.measured), m(self.limit)),
            IssueKind::Bow => format!("Back of walk {} mm too high", m(self.measured)),
            IssueKind::PviCollinear => "PVI not needed (on the line)".into(),
            IssueKind::PviCrowded => format!("PVI {:.1} m from next (min {} m)", self.measured, self.limit),
        }
    }

    /// The station a marker goes at: the middle of a range.
    pub fn marker_station(&self) -> f64 {
        match self.to {
            Some(t) => (self.station + t) / 2.0,
            None => self.station,
        }
    }
}

/// A stretch where the design is farther from the ground than the spec's
/// target (`tol`). Information for the designer, never an issue: the
/// design fills (or cuts) whatever drainage takes.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundFit {
    /// The stretch, in displayed stations (`to` is `None` at one sample).
    pub from: f64,
    pub to: Option<f64>,
    /// Where it is farthest, and how far (metres; positive above ground).
    pub station: f64,
    pub distance: f64,
}

impl GroundFit {
    /// `Design is 240 mm below ground at sta 158.83`, with the stretch it
    /// is the farthest point of when there is one.
    pub fn line(&self) -> String {
        let over = match self.to {
            Some(to) => format!(" (farthest between sta {:.2} and {to:.2})", self.from),
            None => String::new(),
        };
        format!("Design is {} {} ground at sta {:.2}{over}", mm(self.distance.abs()), if self.distance >= 0.0 { "above" } else { "below" }, self.station)
    }
}

/// `check_design`'s result.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckRun {
    /// Every issue, in station order.
    pub issues: Vec<Issue>,
    /// Where the design leaves the ground by more than the spec's target,
    /// in station order: information, not issues.
    pub ground_fit: Vec<GroundFit>,
    /// The design's low points at and away from the catch basins.
    pub low_points: super::validate::LowPoints,
    /// Ground as checked against (spikes dropped, catch basins merged).
    pub ground: Vec<GroundPoint>,
    pub cb_map: CbMap,
    /// Notes from the ground preparation (spikes dropped, large steps).
    pub warnings: Vec<String>,
}

/// mm from m, as the designer's review prints them.
fn mm(m: f64) -> String {
    format!("{:.0} mm", m * 1000.0)
}

/// `pct` from a grade per unit, with the decimals it needs (0.35 %, 8 %).
fn pct(g: f64) -> String {
    let v = g * 100.0;
    let s = format!("{v:.2}");
    let t = s.trim_end_matches('0').trim_end_matches('.');
    format!("{} %", if t.is_empty() { "0" } else { t })
}

/// Consecutive samples (sorted by station) with the worst signed value of
/// each run and the station it is at, as (from, to, worst, at). Samples
/// are consecutive when no other ground sample lies between them.
fn runs(ground: &[GroundPoint], hits: &[(f64, f64)]) -> Vec<(f64, f64, f64, f64)> {
    let index = |s: f64| ground.iter().position(|g| g.station == s).unwrap_or(usize::MAX);
    let mut out: Vec<(f64, f64, f64, f64, usize)> = Vec::new();
    for &(s, v) in hits {
        let i = index(s);
        match out.last_mut() {
            Some(last) if i != usize::MAX && last.4 + 1 == i => {
                last.1 = s;
                last.4 = i;
                if v.abs() > last.2.abs() {
                    last.2 = v;
                    last.3 = s;
                }
            }
            _ => out.push((s, s, v, s, i)),
        }
    }
    out.into_iter().map(|(a, b, v, at, _)| (a, b, v, at)).collect()
}

/// Checks the finished profile `design` (station, elevation pairs in
/// displayed stations, tangents only) against raw ground `ground`, the
/// catch basins `cbs` and the optional back-of-walk profile, with the
/// designer's own rules and `params`. The ground is prepared as the
/// designer prepares it (`drop_station_spikes`, `merge_catch_basins`); a
/// design PVI within 5 mm of a catch basin station counts as its PVI.
pub fn check_design(ground: &[GroundPoint], design: &[GroundPoint], cbs: Option<&[CatchBasin]>, bow: Option<BowInput>, params: &DesignParams) -> Result<CheckRun> {
    if design.len() < 2 {
        return err("The profile to check needs at least 2 PVIs");
    }
    if design.windows(2).any(|w| w[1].station <= w[0].station) {
        return err("The profile to check needs increasing stations");
    }
    let (ground, mut warnings) = drop_station_spikes(ground);
    warnings.extend(sanity_check_ground(&ground, 2.0));
    let (ground, mut cb_map) = match cbs {
        Some(cbs) => merge_catch_basins(&ground, cbs)?,
        None => (ground, CbMap::default()),
    };
    // A PVI within 5 mm of a catch basin is the catch basin's PVI: the
    // designer's exact-station match then finds it.
    for slot in &mut cb_map.0 {
        if let Some(p) = design.iter().find(|p| (p.station - slot.0).abs() <= 0.005) {
            slot.0 = p.station;
        }
    }
    // A catch basin given with no rim elevation has no rim to miss: the
    // designer sets it (`run_design`), so the design's own level is it.
    for cb in cbs.unwrap_or(&[]).iter().filter(|cb| cb.elevation.is_none()) {
        for slot in &mut cb_map.0 {
            if (slot.0 - cb.station).abs() <= 0.005 {
                if let Some(p) = design.iter().find(|p| p.station == slot.0) {
                    slot.1 = p.elevation;
                }
            }
        }
    }
    let n = design.len();
    let pvis: Vec<Pvi> = design
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let note = if cb_map.contains(p.station) {
                PviNote::CatchBasin
            } else if i == 0 {
                PviNote::Start
            } else if i + 1 == n {
                PviNote::End
            } else {
                PviNote::Anchor
            };
            Pvi::new(p.station, p.elevation, note)
        })
        .collect();

    let mut issues = Vec::new();
    let report = validate_design(&ground, &pvis, params, &cb_map);

    // 1. water flow
    for &s in &report.ponding_points {
        issues.push(Issue {
            kind: IssueKind::Ponding,
            station: s,
            to: None,
            measured: 0.0,
            limit: 0.0,
            note: "Low point with no catch basin: water ponds".into(),
        });
    }
    for (s, _) in &report.cb_violations {
        let rim = cb_map.get(*s).unwrap_or(f64::NAN);
        match pvis.iter().rev().find(|p| p.station == *s) {
            None => issues.push(Issue {
                kind: IssueKind::CbNoPvi,
                station: *s,
                to: None,
                measured: 0.0,
                limit: 0.0,
                note: format!("Catch basin (rim {rim:.3}) with no PVI at its station"),
            }),
            Some(p) => issues.push(Issue {
                kind: IssueKind::CbRim,
                station: *s,
                to: None,
                measured: (p.elevation - rim).abs(),
                limit: params.cb_tol,
                note: format!(
                    "Design {:.3} is {} from the catch basin rim {rim:.3} (limit {})",
                    p.elevation,
                    mm((p.elevation - rim).abs()),
                    mm(params.cb_tol)
                ),
            }),
        }
    }

    // 2. grades, one issue per tangent
    for seg in &report.segments {
        let g = seg.grade_pct / 100.0;
        let (kind, limit, note) = if report.hard_min_violations.contains(seg) {
            (IssueKind::GradeFloor, params.hard_min_grade, format!("Grade {} below the {} floor", pct(g.abs()), pct(params.hard_min_grade)))
        } else if report.max_grade_violations.contains(seg) {
            (IssueKind::GradeMax, params.max_grade, format!("Grade {} above the {} maximum", pct(g.abs()), pct(params.max_grade)))
        } else if report.min_grade_violations.contains(seg) {
            (IssueKind::GradeTarget, params.min_grade, format!("Grade {} below the {} target (review)", pct(g.abs()), pct(params.min_grade)))
        } else {
            continue;
        };
        issues.push(Issue { kind, station: seg.from, to: Some(seg.to), measured: g.abs(), limit, note });
    }

    // 3. ground fit, for information: each run of samples farther from the
    // ground than the spec's target, with where it is farthest. Not an
    // issue: the design fills whatever drainage takes.
    let signed = |s: f64| design_elev(&pvis, s) - ground_interp(&ground, s);
    let off: Vec<(f64, f64)> = report.tolerance_violations.iter().map(|&(s, _)| (s, signed(s))).collect();
    let ground_fit: Vec<GroundFit> = runs(&ground, &off).into_iter().map(|(from, to, worst, at)| GroundFit { from, to: (to != from).then_some(to), station: at, distance: worst }).collect();

    // 4. back of walk
    if let Some(b) = bow {
        let offset = b.curb_rise + 0.02 * b.walk_width;
        let exc = bow_exceedances(&pvis, b.pts, offset);
        for (from, to, worst, _) in runs(b.pts, &exc) {
            issues.push(Issue {
                kind: IssueKind::Bow,
                station: from,
                to: (to != from).then_some(to),
                measured: worst,
                limit: 0.0,
                note: format!("Back of walk (design + {}) {} above the existing back of walk", mm(offset), mm(worst)),
            });
        }
    }

    // 5. fewest PVIs
    let (_, drops) = declutter_drops(&ground, &pvis, params, &cb_map);
    for d in drops {
        issues.push(match d {
            DeclutterDrop::Collinear { station, from, to } => Issue {
                kind: IssueKind::PviCollinear,
                station,
                to: None,
                measured: 0.0,
                limit: 0.0,
                note: format!("PVI on the line from {from:.2} to {to:.2}: the profile is the same without it"),
            },
            DeclutterDrop::Crowded { station, gap, from, to, grade, max_dev } => Issue {
                kind: IssueKind::PviCrowded,
                station,
                to: None,
                measured: gap,
                limit: params.min_pvi_spacing,
                note: format!(
                    "PVI {gap:.1} m from its neighbour (min {} m); the tangent from {from:.2} to {to:.2} at {} and {} from ground keeps every rule",
                    params.min_pvi_spacing,
                    pct(grade),
                    mm(max_dev)
                ),
            },
        });
    }

    issues.sort_by(|a, b| a.station.total_cmp(&b.station).then(a.to.unwrap_or(a.station).total_cmp(&b.to.unwrap_or(b.station))));
    let low_points = super::validate::low_points(&pvis, &cb_map);
    Ok(CheckRun { issues, ground_fit, low_points, ground, cb_map, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile_designer::run_design;

    fn g(s: f64, e: f64) -> GroundPoint {
        GroundPoint { station: s, elevation: e }
    }

    /// Gently rolling ground every 2 m over 200 m.
    fn rolling() -> Vec<GroundPoint> {
        (0..=100).map(|i| g(2.0 * f64::from(i), 100.0 + 0.02 * 2.0 * f64::from(i) + 0.3 * (2.0 * f64::from(i) / 25.0).sin())).collect()
    }

    fn kinds(run: &CheckRun) -> Vec<IssueKind> {
        run.issues.iter().map(|i| i.kind).collect()
    }

    fn design_of(run: &crate::profile_designer::DesignRun) -> Vec<GroundPoint> {
        run.pvis.iter().map(|p| g(p.station, p.elevation)).collect()
    }

    /// A fresh designer output has no hard issue: its distance from the
    /// ground is information (the designer fills whatever drainage takes),
    /// covering exactly the samples the designer's own report counts, and
    /// its review items are the designer's own report entries (same rules,
    /// same numbers). Its low points are all at catch basins. A catch
    /// basin given with no rim is never off its rim.
    #[test]
    fn a_designer_output_checks_as_its_own_report() {
        let ground = rolling();
        let params = DesignParams::default();
        let cbs = [CatchBasin { station: 61.0, elevation: None }, CatchBasin { station: 150.0, elevation: Some(102.98) }];
        let run = run_design(&ground, Some(&cbs), None, &params).unwrap();
        let check = check_design(&ground, &design_of(&run), Some(&cbs), None, &params).unwrap();
        let hard: Vec<_> = check.issues.iter().filter(|i| !i.kind.is_review()).collect();
        assert!(hard.is_empty(), "{hard:?}");
        assert!(check.issues.iter().all(|i| i.kind.rule() != "ground fit" && !i.note.contains("ground,")), "{:?}", check.issues);
        let r = &run.report;
        assert_eq!(check.issues.iter().filter(|i| i.kind == IssueKind::GradeTarget).count(), r.min_grade_violations.len() - r.hard_min_violations.len());
        let in_runs: usize = check.ground_fit.iter().map(|f| check.ground.iter().filter(|q| q.station >= f.from && q.station <= f.to.unwrap_or(f.from)).count()).sum();
        assert_eq!(in_runs, r.tolerance_violations.len());
        assert!(check.ground_fit.iter().all(|f| f.distance.abs() > params.tol && f.station >= f.from && f.station <= f.to.unwrap_or(f.from)), "{:?}", check.ground_fit);
        // Both catch basins are low points, and nothing else is.
        assert_eq!(check.low_points, crate::profile_designer::LowPoints { at_catch_basin: 2, elsewhere: 0, catch_basins: 2 });
        assert_eq!(check.low_points.summary(), "All 2 low points are at catch basins (2 of 2).");
        assert_eq!(check.ground, run.ground);
        assert_eq!(check.cb_map, run.cb_map);
    }

    /// A straight design on straight ground: nothing at all.
    #[test]
    fn a_clean_profile_has_no_issues() {
        let ground: Vec<_> = (0..=20).map(|i| g(5.0 * f64::from(i), 100.0 + 0.01 * 5.0 * f64::from(i))).collect();
        let design = [g(0.0, 100.0), g(100.0, 101.0)];
        let check = check_design(&ground, &design, None, None, &DesignParams::default()).unwrap();
        assert!(check.issues.is_empty(), "{:?}", check.issues);
    }

    #[test]
    fn each_rule_is_found_at_its_station() {
        let params = DesignParams::default();
        let ground: Vec<_> = (0..=40).map(|i| g(5.0 * f64::from(i), 100.0 + 0.01 * 5.0 * f64::from(i))).collect();
        // Grade floor: 0.2 % from 0 to 50; then 1 % to 100 (fine).
        let design = [g(0.0, 100.0), g(50.0, 100.1), g(100.0, 101.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let floor = c.issues.iter().find(|i| i.kind == IssueKind::GradeFloor).expect("floor");
        assert_eq!((floor.station, floor.to), (0.0, Some(50.0)));
        assert_eq!(floor.note, "Grade 0.2 % below the 0.35 % floor");
        assert_eq!((floor.short().as_str(), floor.kind.rule()), ("Grade 0.2 % < 0.35 % floor", "grade"));
        assert!((floor.measured - 0.002).abs() < 1e-12 && floor.limit == 0.0035);

        // Grade target: 0.4 % is over the floor, under the target.
        let design = [g(0.0, 100.0), g(50.0, 100.2), g(100.0, 101.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let t = c.issues.iter().find(|i| i.kind == IssueKind::GradeTarget).expect("target");
        assert_eq!(t.note, "Grade 0.4 % below the 0.5 % target (review)");
        assert_eq!(t.short(), "Grade 0.4 % < 0.5 % target");
        assert!(t.kind.is_review());

        // Max grade: 9 % over 8 %.
        let design = [g(0.0, 100.0), g(10.0, 100.9), g(100.0, 101.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let m = c.issues.iter().find(|i| i.kind == IssueKind::GradeMax).expect("max");
        assert_eq!((m.station, m.to), (0.0, Some(10.0)));
        assert_eq!(m.note, "Grade 9 % above the 8 % maximum");
        assert_eq!(m.short(), "Grade 9 % > 8 % max");

        // Ponding: a sag at 50 with no catch basin.
        let design = [g(0.0, 100.5), g(50.0, 100.0), g(100.0, 101.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let p = c.issues.iter().find(|i| i.kind == IssueKind::Ponding).expect("ponding");
        assert_eq!((p.station, p.to), (50.0, None));
        assert_eq!(p.note, "Low point with no catch basin: water ponds");
        assert_eq!((p.short().as_str(), p.kind.rule()), ("Low point, no CB: ponds", "ponding"));
        // The same sag at a catch basin is no issue.
        let cbs = [CatchBasin { station: 50.0, elevation: Some(100.0) }];
        let c = check_design(&ground, &design, Some(&cbs), None, &params).unwrap();
        assert!(!c.issues.iter().any(|i| i.kind == IssueKind::Ponding), "{:?}", c.issues);

        // A catch basin with no PVI, and one whose rim is missed.
        let cbs = [CatchBasin { station: 30.0, elevation: Some(100.3) }];
        let design = [g(0.0, 100.0), g(100.0, 101.0)];
        let c = check_design(&ground, &design, Some(&cbs), None, &params).unwrap();
        let n = c.issues.iter().find(|i| i.kind == IssueKind::CbNoPvi).expect("no pvi");
        assert_eq!(n.station, 30.0);
        assert_eq!(n.note, "Catch basin (rim 100.300) with no PVI at its station");
        assert_eq!((n.short().as_str(), n.kind.rule()), ("CB with no PVI", "catch basin"));
        let design = [g(0.0, 100.5), g(30.004, 100.4), g(100.0, 101.0)];
        let c = check_design(&ground, &design, Some(&cbs), None, &params).unwrap();
        let r = c.issues.iter().find(|i| i.kind == IssueKind::CbRim).expect("rim");
        assert_eq!(r.station, 30.004, "the PVI within 5 mm is the catch basin's");
        assert_eq!(r.note, "Design 100.400 is 100 mm from the catch basin rim 100.300 (limit 75 mm)");
        assert_eq!(r.short(), "100 mm off CB rim (max 75)");
        assert!(!c.issues.iter().any(|i| i.kind == IssueKind::CbNoPvi));

        // Ground fit: 60 mm above ground over 50-60 and 90 mm at 100-110.
        // Information, not issues: nothing to fix, review or mark.
        let mut design = vec![g(0.0, 100.0)];
        design.extend([g(45.0, 100.45), g(50.0, 100.56), g(60.0, 100.66), g(65.0, 100.65)]);
        design.extend([g(95.0, 100.95), g(100.0, 101.09), g(110.0, 101.19), g(115.0, 101.15), g(200.0, 102.0)]);
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        assert!(c.issues.iter().all(|i| !matches!(i.kind.rule(), "ground fit") && !i.note.contains("ground")), "{:?}", c.issues);
        assert_eq!(c.ground_fit.len(), 2, "{:?}", c.ground_fit);
        let (d, e) = (&c.ground_fit[0], &c.ground_fit[1]);
        assert_eq!((d.from, d.to), (50.0, Some(60.0)));
        assert!((d.distance - 0.06).abs() < 1e-9 && (50.0..=60.0).contains(&d.station), "{d:?}");
        assert!(d.line().starts_with("Design is 60 mm above ground at sta ") && d.line().ends_with(" (farthest between sta 50.00 and 60.00)"), "{}", d.line());
        assert_eq!((e.from, e.to), (100.0, Some(110.0)));
        assert!((e.distance - 0.09).abs() < 1e-9, "{e:?}");
        // Below the ground, and at one sample.
        assert_eq!(GroundFit { from: 158.83, to: None, station: 158.83, distance: -0.24 }.line(), "Design is 240 mm below ground at sta 158.83");
        // The design's one low point (65 down to 95? no: it only rises and
        // falls once) is counted against the catch basins: none here.
        assert_eq!(c.low_points.at_catch_basin, 0);

        // Back of walk: existing BOW at ground + 0.10; design + 0.19 is above it by 90 mm.
        let bow: Vec<_> = ground.iter().map(|q| g(q.station, q.elevation + 0.10)).collect();
        let design = [g(0.0, 100.0), g(200.0, 102.0)];
        let c = check_design(&ground, &design, None, Some(BowInput { pts: &bow, curb_rise: 0.16, walk_width: 1.5 }), &params).unwrap();
        let b = c.issues.iter().find(|i| i.kind == IssueKind::Bow).expect("bow");
        assert_eq!((b.station, b.to), (0.0, Some(200.0)));
        assert_eq!(b.note, "Back of walk (design + 190 mm) 90 mm above the existing back of walk");
        assert_eq!((b.short().as_str(), b.kind.rule()), ("Back of walk 90 mm too high", "back of walk"));
        // A BOW high enough: nothing.
        let bow: Vec<_> = ground.iter().map(|q| g(q.station, q.elevation + 0.25)).collect();
        let c = check_design(&ground, &design, None, Some(BowInput { pts: &bow, curb_rise: 0.16, walk_width: 1.5 }), &params).unwrap();
        assert!(c.issues.is_empty(), "{:?}", c.issues);

        // Fewest PVIs: one on the line at 50, and 100 and 102 two metres
        // apart (the pass drops the first of the pair, as the designer does).
        let design = [g(0.0, 100.0), g(50.0, 100.5), g(100.0, 101.0), g(102.0, 101.03), g(200.0, 102.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let col = c.issues.iter().find(|i| i.kind == IssueKind::PviCollinear).expect("collinear");
        assert_eq!(col.station, 50.0);
        assert_eq!(col.note, "PVI on the line from 0.00 to 100.00: the profile is the same without it");
        assert_eq!((col.short().as_str(), col.kind.rule()), ("PVI not needed (on the line)", "extra PVI"));
        let crowd = c.issues.iter().find(|i| i.kind == IssueKind::PviCrowded).expect("crowded");
        assert_eq!(crowd.station, 100.0);
        assert!(crowd.note.starts_with("PVI 2.0 m from its neighbour (min 5 m); the tangent from 0.00 to 102.00 at 1.01 % and "), "{}", crowd.note);
        assert_eq!(crowd.short(), "PVI 2.0 m from next (min 5 m)");
        assert_eq!(kinds(&c), [IssueKind::PviCollinear, IssueKind::PviCrowded], "{:?}", c.issues);
        // SPACING=0 turns the crowded check off; the collinear one stays.
        let c = check_design(&ground, &design, None, None, &DesignParams { min_pvi_spacing: 0.0, ..params }).unwrap();
        assert_eq!(kinds(&c), [IssueKind::PviCollinear]);
    }

    /// Issues come in station order, ranges by their start.
    #[test]
    fn issues_are_in_station_order() {
        let params = DesignParams::default();
        let ground: Vec<_> = (0..=40).map(|i| g(5.0 * f64::from(i), 100.0 + 0.01 * 5.0 * f64::from(i))).collect();
        // A 9 % tangent at 150-160 and a sag at 50.
        let design = [g(0.0, 100.5), g(50.0, 100.0), g(150.0, 101.0), g(160.0, 101.9), g(200.0, 102.0)];
        let c = check_design(&ground, &design, None, None, &params).unwrap();
        let stations: Vec<f64> = c.issues.iter().map(|i| i.station).collect();
        assert!(stations.windows(2).all(|w| w[0] <= w[1]), "{stations:?}");
        assert!(c.issues.iter().any(|i| i.kind == IssueKind::Ponding && i.station == 50.0), "{:?}", c.issues);
        assert!(c.issues.iter().any(|i| i.kind == IssueKind::GradeMax && i.station == 150.0));
        // Every issue carries a note with its numbers.
        assert!(c.issues.iter().all(|i| !i.note.is_empty()));
    }

    #[test]
    fn a_bad_design_is_refused() {
        let ground = rolling();
        assert!(check_design(&ground, &[g(0.0, 100.0)], None, None, &DesignParams::default()).is_err());
        assert!(check_design(&ground, &[g(10.0, 100.0), g(10.0, 100.5)], None, None, &DesignParams::default()).is_err());
    }
}
