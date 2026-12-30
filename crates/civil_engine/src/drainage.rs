// SPDX-License-Identifier: GPL-3.0-or-later
//! Drainage reaches, ported from the VB6 superelevation app (`Superelevation
//! Manager/sdskreppi.zip`, form `DREN`, handlers `Command1`-`Command10`).
//! Not from Road. The VB source was written by FP and is ported to
//! GPL-3.0 with permission.
//!
//! The VB reads Land Desktop files: the `.act` cross-section output for the
//! cut sides (`Command3`, DREN:394-424) and two LISP point exports for the
//! low and high points of the profile (`Command5`/`Command7`, DREN:439-498).
//! The port replaces them with the design [`Profile`] itself (its local
//! extrema, where the grade changes sign) and section cut/fill marks from
//! the corridor, taken with [`section_cuts`]. The estimate itself is the
//! VB's only one, `Q = D · Text9 · Text10` per reach with no slope, Manning
//! or capacity (`Command10`, DREN:372-386).
//!
//! Differences from the VB (plan "Defaults": all points kept):
//! - `Command9`'s merge drops a high after the last low and a low after the
//!   last high, and can write two lows in a row; this module keeps every
//!   extremum, so the reaches cover the profile from its first to its last
//!   extremum.
//! - Consecutive points are usually a high and a low in turn, but not
//!   always: a zero-grade run that is skipped (below) can leave two points
//!   of one kind in a row, so a reach may be low→low or high→high.
//! - A grade of exactly zero over a length (a flat divide or sump) has no
//!   single high or low point and is not reported; a zero exactly at a PVI
//!   with opposite grades on either side is.
//! - The two settings keep the form's names (`Text9`, `Text10`): the labels
//!   sit next to neither box in the file order, so what each one means is
//!   open (plan question 1).
//!
//! Oracle: `tools/dren_vb.py`.

use serde::{Deserialize, Serialize};

use crate::profile::{Element, Profile};

/// Grades (rise over run) at or below this magnitude count as zero. Real
/// design grades are percentages; only rounding can leave less.
const GRADE_EPS: f64 = 1e-12;

/// The form's two numbers (`Command10`, DREN:379). Defaults are
/// `Form_Load` (DREN:535-536).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrainageSettings {
    /// `Text9`, 0.0016 (DREN:535). The label "intensidad m/hora"
    /// (DREN:279) sits next to neither box in the file order, so the
    /// meaning and units are open (plan question 1).
    pub text9: f64,
    /// `Text10`, 4.25 (DREN:536), label "Semiancho calzada" (DREN:271),
    /// same open question.
    pub text10: f64,
}

impl Default for DrainageSettings {
    fn default() -> Self {
        DrainageSettings { text9: 0.0016, text10: 4.25 }
    }
}

/// Which extreme a drainage point is: a crest, where the water divides, or
/// a sag, where it collects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PointKind {
    High,
    Low,
}

/// A local extreme of the design profile, at its true station: inside a
/// vertical curve that is where the grade is zero, not the PVI.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrainagePoint {
    pub station: f64,
    pub kind: PointKind,
}

/// The cut or fill state of one cross section, per side, as the corridor
/// gives it in place of the `.act` text. `true` = cut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SectionCut {
    pub station: f64,
    pub left: bool,
    pub right: bool,
}

/// A reach between two consecutive drainage points: the VB's row pair
/// (DREN:373-383) plus the sides in cut somewhere along it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Reach {
    pub start: DrainagePoint,
    pub end: DrainagePoint,
    /// `D` = end station − start station, metres (DREN:378).
    pub d: f64,
    /// `Q = D · Text9 · Text10` (DREN:379), in whatever units the two
    /// settings give.
    pub q: f64,
    /// A side is cut when any given section inside the reach is cut on it.
    pub left_cut: bool,
    pub right_cut: bool,
}

/// The extrema and the reaches between them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Drainage {
    /// Every high and low point, by station.
    pub points: Vec<DrainagePoint>,
    /// One reach per consecutive pair of points; empty with fewer than two.
    pub reaches: Vec<Reach>,
}

/// High and low points of a design profile and the reaches between them,
/// with `Q` from the two settings and the cut sides taken from `sections`.
///
/// Stations are the profile's own (internal) ones, and `sections` must use
/// the same: with a station equation use [`drainage_on`].
pub fn drainage(profile: &Profile, sections: &[SectionCut], settings: DrainageSettings) -> Drainage {
    // No grade is known inside a gap (a surface profile off the surface), so
    // a sign change across one is no high or low point.
    let mut points = extrema(profile);
    points.retain(|p| !profile.gaps.iter().any(|g| g[0] < p.station && p.station < g[1]));
    let reaches = points
        .windows(2)
        .map(|w| {
            let (start, end) = (w[0], w[1]);
            let in_reach = |s: &SectionCut| start.station <= s.station && s.station <= end.station;
            let d = end.station - start.station;
            Reach {
                start,
                end,
                d,
                q: d * settings.text9 * settings.text10,
                left_cut: sections.iter().any(|s| in_reach(s) && s.left),
                right_cut: sections.iter().any(|s| in_reach(s) && s.right),
            }
        })
        .collect();
    Drainage { points, reaches }
}

/// As [`drainage`] for an alignment that may have station equations: the
/// profile is in internal stations and `sections` (from [`section_cuts`])
/// in displayed ones, so the sections are moved to internal stations to find
/// the reaches they fall in, `d` is the true length along the alignment, and
/// the points' stations are then displayed ones (what the user reads).
pub fn drainage_on(
    alignment: &crate::alignment::Alignment,
    profile: &Profile,
    sections: &[SectionCut],
    settings: DrainageSettings,
) -> Drainage {
    let internal: Vec<SectionCut> =
        sections.iter().map(|s| SectionCut { station: alignment.station_to_internal(s.station), ..*s }).collect();
    let mut d = drainage(profile, &internal, settings);
    let show = |p: &mut DrainagePoint| p.station = alignment.internal_to_station(p.station);
    d.points.iter_mut().for_each(show);
    for r in &mut d.reaches {
        show(&mut r.start);
        show(&mut r.end);
    }
    d
}

/// The cut sides of corridor `sections`, one [`SectionCut`] per section, in
/// station order: a side is cut when the corridor's state there is cut. A
/// side whose state is unknown (no ground, or no daylight to judge by) is
/// not cut.
pub fn section_cuts(sections: &[crate::corridor::CorridorSection]) -> Vec<SectionCut> {
    sections
        .iter()
        .map(|s| SectionCut { station: s.station, left: s.placed.sides[0] == Some(false), right: s.placed.sides[1] == Some(false) })
        .collect()
}

/// Grade over one piece of the profile, as a straight line from `g0` at
/// `s0` to `g1` at `s1`. An unsymmetric parabola gives two pieces, meeting
/// with the same grade at the PVI; a no-curve PVI is where consecutive
/// pieces jump.
struct GradePiece {
    s0: f64,
    s1: f64,
    g0: f64,
    g1: f64,
}

/// The profile's grade as pieces in station order. Zero-length tangents
/// (between touching curves) give no piece, so the pieces either side meet
/// at one station and their grade jump is seen.
fn grade_pieces(profile: &Profile) -> Vec<GradePiece> {
    let mut out = Vec::new();
    for e in &profile.elements {
        match *e {
            Element::Tangent { s0, z0, s1, z1 } => {
                if s1 > s0 {
                    let g = (z1 - z0) / (s1 - s0);
                    out.push(GradePiece { s0, s1, g0: g, g1: g });
                }
            }
            Element::Parabola { pvi, g1, g2, lin, lout } => {
                let l = lin + lout;
                if l <= 0.0 {
                    continue;
                }
                let dg = g2 - g1;
                // The grade where the two halves meet at the PVI: on the
                // left g1 + Lin·Δg/L, on the right g2 − Lout·Δg/L, equal.
                let gm = g1 + lout * dg / l;
                if lin > 0.0 {
                    out.push(GradePiece { s0: pvi.0 - lin, s1: pvi.0, g0: g1, g1: gm });
                }
                if lout > 0.0 {
                    out.push(GradePiece { s0: pvi.0, s1: pvi.0 + lout, g0: gm, g1: g2 });
                }
            }
        }
    }
    out
}

/// Local extrema: stations where the grade changes sign, either inside a
/// piece (a vertical curve) or across a jump at a no-curve PVI. A zero
/// grade run of non-zero length is a flat divide or sump and gives none.
fn extrema(profile: &Profile) -> Vec<DrainagePoint> {
    let zero = |g: f64| g.abs() < GRADE_EPS;
    let mut out: Vec<DrainagePoint> = Vec::new();
    // The last grade not counted as zero, with the station it was at.
    let mut prev: Option<(f64, f64)> = None;
    // The first and last station of the zero grades since then. Two equal
    // stations mean a zero exactly at one point (a PVI); a longer run is
    // flat ground.
    let mut run: Option<(f64, f64)> = None;
    for p in grade_pieces(profile) {
        for (s, g) in [(p.s0, p.g0), (p.s1, p.g1)] {
            if zero(g) {
                run = Some(match run {
                    None => (s, s),
                    Some((a, _)) => (a, s),
                });
                continue;
            }
            if let Some((pg, ps)) = prev {
                if (pg > 0.0) != (g > 0.0) {
                    let station = match run {
                        // Zero over a length: no single high/low point.
                        Some((a, b)) if b - a >= 1e-9 => None,
                        // Zero exactly at this station (a vertical curve's
                        // top or bottom, or a PVI): report it.
                        Some((_, b)) => Some((b, pg)),
                        // No zero between: a jump at a no-curve PVI, or the
                        // two ends of one linear piece.
                        None if (s - ps).abs() < 1e-9 => Some((s, pg)),
                        None => Some((ps + pg / (pg - g) * (s - ps), pg)),
                    };
                    if let Some((station, grade)) = station {
                        out.push(DrainagePoint { station, kind: if grade > 0.0 { PointKind::High } else { PointKind::Low } });
                    }
                }
            }
            prev = Some((g, s));
            run = None;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{Pvi, VCurve};

    fn close(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} vs {b}");
    }

    fn profile(pvis: &[(f64, f64)]) -> Profile {
        let pvis: Vec<Pvi> = pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect();
        Profile::new(&pvis).unwrap()
    }

    fn kinds(d: &Drainage) -> Vec<(f64, PointKind)> {
        d.points.iter().map(|p| (p.station, p.kind)).collect()
    }

    // A flat profile has no high or low point at all, and so no reach.
    #[test]
    fn flat_profile_has_no_points() {
        let d = drainage(&profile(&[(0.0, 10.0), (50.0, 10.0), (100.0, 10.0)]), &[], DrainageSettings::default());
        assert!(d.points.is_empty());
        assert!(d.reaches.is_empty());
    }

    // A profile that only climbs (or only falls) has no extremum either.
    #[test]
    fn monotonic_profile_has_no_points() {
        let d = drainage(&profile(&[(0.0, 10.0), (100.0, 13.0), (200.0, 15.0)]), &[], DrainageSettings::default());
        assert!(d.points.is_empty());
        assert!(d.reaches.is_empty());
    }

    // One crest gives one point and no reach (a reach needs two points).
    #[test]
    fn one_crest_has_no_reach() {
        let d = drainage(&profile(&[(0.0, 10.0), (100.0, 20.0), (200.0, 10.0)]), &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(100.0, PointKind::High)]);
        assert!(d.reaches.is_empty());
    }

    // High and low alternate; D and Q are the VB's Command10 on each pair.
    // The profile's ends are not extrema, so no reach starts or ends there.
    #[test]
    fn alternating_points_and_q() {
        let d = drainage(
            &profile(&[(0.0, 10.0), (100.0, 20.0), (200.0, 10.0), (300.0, 20.0), (400.0, 10.0)]),
            &[],
            DrainageSettings::default(),
        );
        assert_eq!(kinds(&d), vec![(100.0, PointKind::High), (200.0, PointKind::Low), (300.0, PointKind::High)]);
        assert_eq!(d.reaches.len(), 2);
        close(d.reaches[0].d, 100.0);
        close(d.reaches[0].q, 100.0 * 0.0016 * 4.25); // 0.68
        close(d.reaches[1].d, 100.0);
        close(d.reaches[1].q, 0.68);
        assert_eq!(d.reaches[0].start.kind, PointKind::High);
        assert_eq!(d.reaches[0].end.kind, PointKind::Low);
    }

    // Hand value with other settings: D 150, Q = 150 · 0.002 · 5 = 1.5.
    #[test]
    fn settings_scale_q() {
        let d = drainage(
            &profile(&[(0.0, 10.0), (100.0, 20.0), (250.0, 10.0), (400.0, 20.0)]),
            &[],
            DrainageSettings { text9: 0.002, text10: 5.0 },
        );
        assert_eq!(d.reaches.len(), 1);
        close(d.reaches[0].d, 150.0);
        close(d.reaches[0].q, 1.5);
    }

    // A symmetric crest curve: the grade is zero at the PVI (station 100);
    // the point goes there, not at a curve end.
    #[test]
    fn crest_curve_point_is_where_the_grade_is_zero() {
        let pvis = [
            Pvi::new(0.0, 10.0),
            Pvi { station: 100.0, elevation: 20.0, curve: Some(VCurve::Parabola { length: Some(100.0), k: None }) },
            Pvi::new(200.0, 10.0),
        ];
        let d = drainage(&Profile::new(&pvis).unwrap(), &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(100.0, PointKind::High)]);
    }

    // An unsymmetric crest curve (Lin 40, Lout 60): grade g1 = +0.1 falls to
    // g2 = −0.1; at the PVI it is gm = 0.1 + 60·(−0.2)/100 = −0.02, so the
    // zero is on the left half at 60 + 0.1/0.12·40 = 93.333… m, not at 100.
    #[test]
    fn unsymmetric_crest_point_station() {
        let pvis = [
            Pvi::new(0.0, 10.0),
            Pvi { station: 100.0, elevation: 20.0, curve: Some(VCurve::Unsymmetric { length_in: 40.0, length_out: 60.0 }) },
            Pvi::new(200.0, 10.0),
        ];
        let d = drainage(&Profile::new(&pvis).unwrap(), &[], DrainageSettings::default());
        assert_eq!(d.points.len(), 1);
        close(d.points[0].station, 60.0 + 0.1 / 0.12 * 40.0);
        assert_eq!(d.points[0].kind, PointKind::High);
    }

    // A crest curve and a sag curve touching at station 150: the zero grade
    // inside each is the high and the low.
    #[test]
    fn touching_crest_and_sag_curves() {
        let pvis = [
            Pvi::new(0.0, 0.0),
            Pvi { station: 100.0, elevation: 10.0, curve: Some(VCurve::Parabola { length: Some(100.0), k: None }) },
            Pvi { station: 200.0, elevation: 0.0, curve: Some(VCurve::Parabola { length: Some(100.0), k: None }) },
            Pvi::new(300.0, 10.0),
        ];
        let d = drainage(&Profile::new(&pvis).unwrap(), &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(100.0, PointKind::High), (200.0, PointKind::Low)]);
        assert_eq!(d.reaches.len(), 1);
        close(d.reaches[0].d, 100.0);
    }

    // Cut sides come from the sections inside the reach, both ends
    // included; sections outside every reach are ignored.
    #[test]
    fn cut_sides_per_reach() {
        let p = profile(&[(0.0, 10.0), (100.0, 20.0), (200.0, 10.0), (300.0, 20.0), (400.0, 10.0)]);
        let sections = [
            SectionCut { station: 50.0, left: true, right: true },   // before the first point: ignored
            SectionCut { station: 100.0, left: true, right: false }, // at the crest
            SectionCut { station: 150.0, left: false, right: true },
            SectionCut { station: 200.0, left: false, right: false }, // at the low
            SectionCut { station: 250.0, left: false, right: false },
            SectionCut { station: 300.0, left: false, right: true }, // at the last high
            SectionCut { station: 350.0, left: true, right: true },  // past the last point: ignored
        ];
        let d = drainage(&p, &sections, DrainageSettings::default());
        assert!(d.reaches[0].left_cut);
        assert!(d.reaches[0].right_cut);
        assert!(!d.reaches[1].left_cut);
        assert!(d.reaches[1].right_cut);
    }

    // The corridor's per-side state becomes the drainage section cut: cut
    // on a side is true; fill and unknown are not cut.
    #[test]
    fn corridor_sides_become_section_cuts() {
        let sec = |station: f64, sides: [Option<bool>; 2]| crate::corridor::CorridorSection {
            station,
            grade: 0.0,
            placed: crate::corridor::Placed { sides, ..Default::default() },
            world: vec![],
            gap_before: false,
        };
        let cuts = section_cuts(&[sec(10.0, [Some(false), Some(true)]), sec(20.0, [None, Some(false)]), sec(30.0, [Some(true), None])]);
        assert_eq!(
            cuts,
            vec![
                SectionCut { station: 10.0, left: true, right: false },
                SectionCut { station: 20.0, left: false, right: true },
                SectionCut { station: 30.0, left: false, right: false },
            ]
        );
    }

    // A zero-grade tangent between opposite grades is a flat run, not one
    // point (skipped); the later real extremum is still reported.
    #[test]
    fn flat_run_is_not_a_point() {
        let p = profile(&[(0.0, 10.0), (100.0, 20.0), (150.0, 20.0), (200.0, 10.0), (300.0, 20.0)]);
        let d = drainage(&p, &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(200.0, PointKind::Low)]);
    }

    // A skipped flat run can leave two points of one kind in a row: the
    // reaches then run low→low (a flat divide between two climbs) or
    // high→high (a flat sump between two falls), and D/Q are as usual.
    #[test]
    fn skipped_flat_run_can_leave_two_points_of_one_kind() {
        // Grades −10 %, +10 %, 0, −10 %, +10 %: a low at 100, a flat crest
        // at 200–250 (skipped), a low at 300.
        let lows = profile(&[(0.0, 10.0), (100.0, 0.0), (200.0, 10.0), (250.0, 10.0), (300.0, 5.0), (400.0, 15.0)]);
        let d = drainage(&lows, &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(100.0, PointKind::Low), (300.0, PointKind::Low)]);
        assert_eq!(d.reaches.len(), 1);
        close(d.reaches[0].d, 200.0);
        close(d.reaches[0].q, 200.0 * 0.0016 * 4.25);
        assert_eq!(d.reaches[0].start.kind, PointKind::Low);
        assert_eq!(d.reaches[0].end.kind, PointKind::Low);

        // The same with the profile's signs flipped: a high at 100, a flat
        // sump at 200–250 (skipped), a high at 300.
        let highs = profile(&[(0.0, 10.0), (100.0, 20.0), (200.0, 10.0), (250.0, 10.0), (300.0, 15.0), (400.0, 5.0)]);
        let d = drainage(&highs, &[], DrainageSettings::default());
        assert_eq!(kinds(&d), vec![(100.0, PointKind::High), (300.0, PointKind::High)]);
        assert_eq!(d.reaches.len(), 1);
        close(d.reaches[0].d, 200.0);
        assert_eq!(d.reaches[0].start.kind, PointKind::High);
        assert_eq!(d.reaches[0].end.kind, PointKind::High);
    }
}
