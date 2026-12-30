// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer inputs: types, design rules, ground / catch basin file
//! parsing, and the catch basin merge.

use crate::{err, Result};

/// An existing-ground sample (also used for the back-of-walk profile).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundPoint {
    pub station: f64,
    pub elevation: f64,
}

/// Why a design PVI exists. `as_str` gives the Python's note text, which
/// the QA report prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PviNote {
    Start,
    End,
    Anchor,
    AnchorEnd,
    CatchBasin,
    LowGrade,
    TolGradeLimit,
    TolWidened,
    RollingMinGrade,
    RollingGroundSnap,
    FlowFix,
    FlowFixCrest,
    GradeFixPulledBack,
    SagTune,
    PondingUnresolved,
    /// A high point of the fitted design (`fit`).
    Crest,
    /// A change of grade with no change of direction (`fit`).
    GradeBreak,
}

impl PviNote {
    pub const ALL: [PviNote; 17] = [
        PviNote::Start,
        PviNote::End,
        PviNote::Anchor,
        PviNote::AnchorEnd,
        PviNote::CatchBasin,
        PviNote::LowGrade,
        PviNote::TolGradeLimit,
        PviNote::TolWidened,
        PviNote::RollingMinGrade,
        PviNote::RollingGroundSnap,
        PviNote::FlowFix,
        PviNote::FlowFixCrest,
        PviNote::GradeFixPulledBack,
        PviNote::SagTune,
        PviNote::PondingUnresolved,
        PviNote::Crest,
        PviNote::GradeBreak,
    ];

    /// The note whose `as_str` is `name`.
    pub fn from_name(name: &str) -> Option<PviNote> {
        PviNote::ALL.into_iter().find(|n| n.as_str() == name)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PviNote::Start => "start",
            PviNote::End => "end",
            PviNote::Anchor => "anchor",
            PviNote::AnchorEnd => "anchor/end",
            PviNote::CatchBasin => "catch-basin",
            PviNote::LowGrade => "low-grade",
            PviNote::TolGradeLimit => "tol/grade-limit",
            PviNote::TolWidened => "tol-widened",
            PviNote::RollingMinGrade => "rolling (min-grade)",
            PviNote::RollingGroundSnap => "rolling (ground-snap)",
            PviNote::FlowFix => "flow-fix",
            PviNote::FlowFixCrest => "flow-fix (crest)",
            PviNote::GradeFixPulledBack => "grade-fix (pulled back)",
            PviNote::SagTune => "sag-tune",
            PviNote::PondingUnresolved => "PONDING (no CB) -- UNRESOLVED",
            PviNote::Crest => "crest",
            PviNote::GradeBreak => "grade break",
        }
    }

    /// The Python's `_LOCKED_NOTES`: PVIs simplify/repair may not drop or move.
    pub fn is_locked(self) -> bool {
        matches!(self, PviNote::Start | PviNote::End | PviNote::Anchor | PviNote::AnchorEnd | PviNote::CatchBasin)
    }
}

/// A design PVI (tangents only, no vertical curves).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pvi {
    pub station: f64,
    pub elevation: f64,
    pub note: PviNote,
}

impl Pvi {
    pub(crate) fn new(station: f64, elevation: f64, note: PviNote) -> Pvi {
        Pvi { station, elevation, note }
    }
}

/// A catch basin: station fixed, rim elevation optional (none = ground).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CatchBasin {
    pub station: f64,
    pub elevation: Option<f64>,
}

/// Design rules. Defaults are the Python's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DesignParams {
    /// Target ± deviation from ground (m).
    pub tol: f64,
    /// Target minimum |grade| (0.5 %).
    pub min_grade: f64,
    /// Absolute minimum |grade| floor (0.35 %).
    pub hard_min_grade: f64,
    /// Maximum |grade| (8 % for now; a project setting).
    pub max_grade: f64,
    /// Maximum ± rim adjustment at a catch basin (m).
    pub cb_tol: f64,
    /// Riser ring thickness: CB rims move in these steps (m).
    pub cb_step: f64,
    /// Soft cap on deviation from ground (m).
    pub hard_tol: f64,
    /// Preferred max |grade| into/out of a catch basin.
    pub cb_approach: f64,
    /// Minimum elevation change (m) for a real high/low point.
    pub anchor_min_prominence: f64,
    /// Minimum station spacing (m) between anchors.
    pub anchor_min_spacing: f64,
    /// Moving-average window (m) used only to locate anchors.
    pub anchor_smoothing_window_m: f64,
    /// PVIs closer than this (m) crowd each other: the declutter pass drops
    /// the unlocked one when the merged tangent keeps every rule
    /// (ponding_criteria_resolved.md: "no fixed minimum, but avoid
    /// repetitive PVIs close together ... use 5m as a floor"). Not in the
    /// Python, which has no such pass.
    pub min_pvi_spacing: f64,
    /// What one more PVI must take off the squared distance from ground
    /// summed along the road (m² · m) to be worth having (`fit`). Higher
    /// gives fewer, longer tangents farther from the ground.
    pub pvi_cost: f64,
    /// The shortest tangent (m) that may cross a ground step: a short run
    /// of samples steeper than the maximum grade, which the design
    /// bridges and never ramps up (`fit`). 0 lets any tangent cross.
    pub step_bridge_length: f64,
}

impl Default for DesignParams {
    fn default() -> Self {
        DesignParams {
            tol: 0.055,
            min_grade: 0.005,
            hard_min_grade: 0.0035,
            max_grade: 0.08,
            cb_tol: 0.075,
            cb_step: 0.025,
            hard_tol: 0.075,
            cb_approach: 0.010,
            anchor_min_prominence: 0.04,
            anchor_min_spacing: 4.0,
            anchor_smoothing_window_m: 6.0,
            min_pvi_spacing: 5.0,
            pvi_cost: 0.3,
            step_bridge_length: 20.0,
        }
    }
}

/// Catch basin station → target rim elevation (the Python's `cb_map`
/// dict). Stations are matched exactly, like dict keys.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CbMap(pub Vec<(f64, f64)>);

impl CbMap {
    pub fn get(&self, station: f64) -> Option<f64> {
        self.0.iter().find(|(s, _)| *s == station).map(|&(_, e)| e)
    }

    pub fn contains(&self, station: f64) -> bool {
        self.get(station).is_some()
    }

    fn insert(&mut self, station: f64, elevation: f64) {
        match self.0.iter_mut().find(|(s, _)| *s == station) {
            Some(slot) => slot.1 = elevation,
            None => self.0.push((station, elevation)),
        }
    }

    pub fn stations(&self) -> Vec<f64> {
        self.0.iter().map(|&(s, _)| s).collect()
    }
}

fn parse_float(tok: &str, line: &str) -> Result<f64> {
    tok.parse::<f64>().or_else(|_| err(format!("Not a number '{tok}' in line '{line}'")))
}

/// Reads "station elevation" lines (whitespace or comma separated, `#`
/// comments), sorted by station. Used for ground and back-of-walk files.
pub fn parse_ground(text: &str) -> Result<Vec<GroundPoint>> {
    let mut pts = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let l = line.replace(',', " ");
        let parts: Vec<&str> = l.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        pts.push(GroundPoint { station: parse_float(parts[0], line)?, elevation: parse_float(parts[1], line)? });
    }
    pts.sort_by(|a, b| a.station.total_cmp(&b.station));
    Ok(pts)
}

/// Reads "station [elevation]" catch basin lines, sorted by station.
pub fn parse_catch_basins(text: &str) -> Result<Vec<CatchBasin>> {
    let mut cbs = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let l = line.replace(',', " ");
        let parts: Vec<&str> = l.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let elevation = match parts.get(1) {
            Some(t) => Some(parse_float(t, line)?),
            None => None,
        };
        cbs.push(CatchBasin { station: parse_float(parts[0], line)?, elevation });
    }
    cbs.sort_by(|a, b| a.station.total_cmp(&b.station));
    Ok(cbs)
}

/// Makes every CB station a ground sample (a sample within 5 mm is
/// reused, else one is interpolated) carrying the CB rim elevation when
/// given, so the design is built through it. Returns the new ground and
/// the CB targets.
pub fn merge_catch_basins(ground: &[GroundPoint], cbs: &[CatchBasin]) -> Result<(Vec<GroundPoint>, CbMap)> {
    let mut ground = ground.to_vec();
    let mut cb_map = CbMap::default();
    for cb in cbs {
        if let Some(hit) = ground.iter_mut().find(|gp| (gp.station - cb.station).abs() <= 0.005) {
            if let Some(e) = cb.elevation {
                hit.elevation = e;
            }
            cb_map.insert(hit.station, hit.elevation);
            continue;
        }
        let elev = match cb.elevation {
            Some(e) => e,
            None => {
                let mut prev = None;
                let mut next = None;
                for gp in &ground {
                    if gp.station <= cb.station {
                        prev = Some(*gp);
                    } else {
                        next = Some(*gp);
                        break;
                    }
                }
                let (Some(p), Some(n)) = (prev, next) else {
                    return err(format!("Catch basin at sta {} is outside the ground extents", cb.station));
                };
                let t = (cb.station - p.station) / (n.station - p.station);
                p.elevation + t * (n.elevation - p.elevation)
            }
        };
        ground.push(GroundPoint { station: cb.station, elevation: elev });
        cb_map.insert(cb.station, elev);
    }
    ground.sort_by(|a, b| a.station.total_cmp(&b.station));
    Ok((ground, cb_map))
}


/// Warns (never fails) when adjacent ground samples jump: more than
/// `max_jump_m` (2 m in the Python), or more than 5 cm at a grade over
/// 100 % (a curb step or a stray PVI in the exported ground profile).
/// The 5 cm gate ignores mm-scale survey jitter at close spacing.
///
/// Returns the warning text, listing every such interval, or `None`.
/// Civil-OCS knowingly differs from Road here (user, board #2226):
/// `RD_PROFILEDESIGN` must never refuse over ground data, so the design
/// runs anyway and the review shows this warning. These intervals may be
/// real features (curbs, a design PVI exported by mistake), which the
/// user checks.
pub fn sanity_check_ground(ground: &[GroundPoint], max_jump_m: f64) -> Option<String> {
    let mut lines = Vec::new();
    for w in ground.windows(2) {
        let (a, b) = (w[0], w[1]);
        let d_elev = b.elevation - a.elevation;
        let ds = b.station - a.station;
        let grade = if ds > 1e-9 { (d_elev / ds).abs() } else { f64::INFINITY };
        if d_elev.abs() > max_jump_m || (d_elev.abs() > 0.05 && grade > 1.0) {
            lines.push(format!(
                "  sta {:.3} (elev {:.4})  ->  sta {:.3} (elev {:.4})  [{:+.4}m over {:.3}m = {:.0}% grade]",
                a.station,
                a.elevation,
                b.station,
                b.elevation,
                b.elevation - a.elevation,
                b.station - a.station,
                grade * 100.0
            ));
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "Existing ground data has large steps between neighbouring samples. These may be real features such as \
         curbs, or a stray/misplaced PVI in the EXISTING ground profile (for example one exported from Civil 3D); \
         check these stations. The design is made anyway:\n{}",
        lines.join("\n")
    ))
}

/// Two samples closer than this (m) are one station.
const SPIKE_SPACING: f64 = 0.01;
/// Samples at one station more than this (m) apart hold a spike.
const SPIKE_RISE: f64 = 0.01;

/// Drops survey spikes: two samples under [`SPIKE_SPACING`] apart whose
/// elevations differ by more than [`SPIKE_RISE`] (a grade of hundreds of
/// per cent) where the ground then comes back: the later one goes when
/// the next sample is nearer the earlier one's elevation, the earlier one
/// when the sample before is nearer the later one's. Both stay when the
/// ground stays at the new level (a step such as a curb, which the user
/// keeps, #2226; the sanity check warns about it). Returns the ground and
/// one warning per dropped sample. Not in the Python, which refuses such
/// ground; `ponding_criteria_resolved.md`: "near-duplicate stations
/// (sub-cm spacing) in the survey export -- not real geometry. Every
/// proper design ignored these clusters entirely." Two samples at one
/// station with one elevation are both kept, as the Python keeps them.
pub fn drop_station_spikes(ground: &[GroundPoint]) -> (Vec<GroundPoint>, Vec<String>) {
    let mut out: Vec<GroundPoint> = Vec::with_capacity(ground.len());
    let mut warnings = Vec::new();
    let mut k = 0;
    while k < ground.len() {
        let b = ground[k];
        let Some(&a) = out.last() else {
            out.push(b);
            k += 1;
            continue;
        };
        if b.station - a.station >= SPIKE_SPACING || (b.elevation - a.elevation).abs() <= SPIKE_RISE {
            out.push(b);
            k += 1;
            continue;
        }
        // The outer neighbours: the sample before `a` and the one after `b`.
        let prev = out.len().checked_sub(2).map(|i| out[i]);
        let next = ground.get(k + 1).copied();
        let nearer = |p: GroundPoint, to: GroundPoint, than: GroundPoint| (p.elevation - to.elevation).abs() < (p.elevation - than.elevation).abs();
        let drop_b = next.is_some_and(|n| nearer(n, a, b));
        let drop_a = !drop_b && prev.is_some_and(|p| nearer(p, b, a));
        if !drop_a && !drop_b {
            out.push(b);
            k += 1;
            continue;
        }
        let (kept, gone) = if drop_a { (b, a) } else { (a, b) };
        warnings.push(format!(
            "Ground spike dropped: sta {:.3} (elev {:.4}) is {:.0}mm off sta {:.3} (elev {:.4}) only {:.0}mm away; the design uses sta {:.3}.",
            gone.station,
            gone.elevation,
            (gone.elevation - kept.elevation).abs() * 1000.0,
            kept.station,
            kept.elevation,
            (b.station - a.station) * 1000.0,
            kept.station
        ));
        if drop_a {
            out.pop();
            out.push(b);
        }
        k += 1;
    }
    (out, warnings)
}

#[cfg(test)]
mod spike_tests {
    use super::*;

    fn g(station: f64, elevation: f64) -> GroundPoint {
        GroundPoint { station, elevation }
    }

    #[test]
    fn the_sample_off_the_trend_goes_and_the_rest_stays() {
        // The spike is the first of the pair here: 10.000 sits 8 cm off
        // the trend, 10.004 on it (the sample before is nearer 10.004).
        let ground = [g(0.0, 100.0), g(5.0, 100.02), g(10.0, 100.12), g(10.004, 100.04), g(15.0, 100.06)];
        let (out, warnings) = drop_station_spikes(&ground);
        assert_eq!(out, [g(0.0, 100.0), g(5.0, 100.02), g(10.004, 100.04), g(15.0, 100.06)]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Ground spike dropped: sta 10.000 (elev 100.1200) is 80mm off sta 10.004"), "{}", warnings[0]);
    }

    #[test]
    fn close_samples_at_one_elevation_and_a_duplicate_station_stay() {
        let ground = [g(0.0, 100.0), g(5.624, 100.02), g(5.624, 100.02), g(5.63, 100.025), g(15.0, 100.06)];
        let (out, warnings) = drop_station_spikes(&ground);
        assert_eq!(out, ground);
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_step_the_ground_keeps_stays() {
        // A curb: 27 cm up over 1 cm, and the ground stays up (#2226).
        let ground = [g(31.2, 100.14), g(36.20, 100.14), g(36.21, 100.41), g(37.8, 100.41), g(42.8, 100.41)];
        let (out, warnings) = drop_station_spikes(&ground);
        assert_eq!(out, ground);
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_spike_at_the_end_stays_with_nothing_to_compare() {
        let ground = [g(0.0, 100.0), g(5.0, 100.02), g(10.0, 100.04), g(10.005, 100.30)];
        let (out, warnings) = drop_station_spikes(&ground);
        assert_eq!(out, ground);
        assert!(warnings.is_empty());
    }
}
