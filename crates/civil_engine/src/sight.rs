// SPDX-License-Identifier: GPL-3.0-or-later
//! Sight distance along an alignment: at each station, how far the road
//! ahead or behind stays continuously in view, from an eye of one height
//! above the profile to an object of another height, over the profile and,
//! optionally, over the terrain along the straight plan line.
//!
//! Road has no such command, so there are no golden values; the tests check
//! crest and sag geometry worked out by hand and, for a crest with the
//! sight distance on the curve, AASHTO's stopping-sight formula.
//!
//! The profile check is exact, not sampled: on each tangent the sight line
//! and the profile are both lines, and on a parabola the difference is a
//! parabola whose one turning point is solved for. The terrain check samples
//! the TIN along the sight line every metre: a TIN is linear over each
//! triangle, so a shorter step would only matter for a triangle edge closer
//! than one metre to another (the report states the 1 m grid).
//!
//! The visible distance is found on a one-metre grid by scanning out from
//! the eye and stopping at the first point that does not clear, so it is
//! the continuous length of road in view: a dip hidden behind a crest ends
//! it there, even when a hill beyond the dip shows above the crest. `0`
//! means nothing clears at the first step. A point with no profile
//! elevation (in a gap) or off the alignment is skipped and does not end
//! the scan. When the scan reaches the end of the alignment and profile
//! with nothing blocking, the row is marked as running to the end. The
//! scan also stops at `max` metres: the work per station grows with the
//! square of the distance, so a row that reaches the cap without being
//! blocked is marked as capped rather than as seeing to the end.

use crate::alignment::Alignment;
use crate::profile::{Element, Profile};
use crate::surface::{Tin, TinIndex};
use crate::{err, Point, Result};

/// The distance grid the visible distance is found on (metres).
pub const DISTANCE_STEP: f64 = 1.0;

/// The sight line is clear when the terrain or profile is below it by more
/// than this (metres); a line exactly tangent clears.
const EPS: f64 = 1e-9;

/// Which way the driver looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SightDirection {
    /// Towards increasing stations.
    Ahead,
    /// Towards decreasing stations.
    Back,
}

/// Inputs of [`sight_distances`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightOptions {
    /// Eye height above the profile (metres).
    pub eye: f64,
    /// Object height above the profile (metres).
    pub object: f64,
    /// Spacing of the reported stations (metres).
    pub step: f64,
    /// First and last stations checked, as internal stations; the whole
    /// alignment and profile when `None`.
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub dir: SightDirection,
    /// Farthest distance checked (metres): the scan stops there. Must be
    /// above 0.
    pub max: f64,
}

impl Default for SightOptions {
    fn default() -> Self {
        Self { eye: 1.08, object: 0.60, step: 20.0, from: None, to: None, dir: SightDirection::Ahead, max: 1000.0 }
    }
}

/// One checked station.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightRow {
    /// Internal station of the eye.
    pub station: f64,
    /// Continuous visible distance (metres), `None` when the profile has no
    /// elevation at the station, and `0` when nothing clears at the first
    /// step.
    pub distance: Option<f64>,
    /// Whether the scan reached the end of the alignment and profile
    /// without being blocked, so `distance` is where the data ends, not
    /// where the view does. Always `false` with `distance` `None`.
    pub to_end: bool,
    /// Whether the scan stopped at [`SightOptions::max`] without being
    /// blocked, so `distance` is the cap, not where the view does (the
    /// road may be visible beyond it). `to_end` and `at_max` are never
    /// both true. Always `false` with `distance` `None`.
    pub at_max: bool,
}

/// The most 1 m checks one run may make (stations times scan length).
const MAX_WORK: f64 = 5e7;

/// The continuous visible distance at each station between `from` and
/// `to`, every `step` metres (both ends included). `tin` adds the terrain
/// along the straight line between the eye and the object; without it the
/// profile alone is checked. The scan stops at `max` metres, which keeps
/// the cost bounded on a long, clear road.
pub fn sight_distances(a: &Alignment, p: &Profile, tin: Option<&Tin>, o: &SightOptions) -> Result<Vec<SightRow>> {
    if !(o.eye.is_finite() && o.eye > 0.0) {
        return err("The eye height must be above 0");
    }
    if !(o.object.is_finite() && o.object > 0.0) {
        return err("The object height must be above 0");
    }
    if !(o.step.is_finite() && o.step > 0.0) {
        return err("The station step must be above 0");
    }
    if !(o.max.is_finite() && o.max > 0.0) {
        return err("The maximum distance must be above 0");
    }
    let a0 = a.internal_start();
    let a1 = a.station_to_internal(a.built_sta_end());
    // The eye and the object both need a profile elevation and a point on
    // the alignment, so checking stays inside both.
    let lo = a0.max(p.start());
    let hi = a1.min(p.end());
    if !(hi.is_finite() && lo.is_finite()) || hi <= lo {
        return err("The alignment and the profile do not overlap");
    }
    let from = o.from.unwrap_or(lo).clamp(lo, hi);
    let to = o.to.unwrap_or(hi).clamp(lo, hi);
    if !(from.is_finite() && to.is_finite()) {
        return err("FROM and TO must be finite stations");
    }
    if to <= from {
        return err("No stations to check: FROM must be before TO and inside the alignment and profile");
    }
    if (to - from) / o.step > 1e6 {
        return err("STEP is too small: more than 1 000 000 stations would be checked");
    }
    // Each station scans up to MAX metres on a 1 m grid, so the stations
    // times the scan is the work: refuse what would not finish.
    let scan = o.max.min(hi - lo) / DISTANCE_STEP;
    if ((to - from) / o.step + 1.0) * scan > MAX_WORK {
        return err("STEP and MAX together would take too long: lower MAX or raise STEP");
    }
    let index = tin.map(TinIndex::new);
    let mut stations = Vec::new();
    let mut s = from;
    while s <= to + 1e-9 {
        stations.push(s);
        s += o.step;
    }
    if stations.last().is_none_or(|&l| to - l > 1e-9) {
        stations.push(to);
    }
    let mut rows = Vec::with_capacity(stations.len());
    for s in stations {
        let Some(z) = p.elevation_at(s) else {
            rows.push(SightRow { station: s, distance: None, to_end: false, at_max: false });
            continue;
        };
        let z_eye = z + o.eye;
        let room = match o.dir {
            SightDirection::Ahead => hi - s,
            SightDirection::Back => s - lo,
        };
        // MAX bounds the scan; when the data ends first, the row is an end
        // run. Equal is the data's end too: the road there was checked.
        let (limit, at_max) = if o.max < room { (o.max, true) } else { (room, false) };
        let max_k = (limit / DISTANCE_STEP + 1e-9).floor() as u64;
        let mut best = 0.0;
        let mut blocked = false;
        // Out from the eye, so the distance is the road in continuous view,
        // not a far point that happens to show over a nearer crest.
        for k in 1..=max_k {
            let d = k as f64 * DISTANCE_STEP;
            let t = match o.dir {
                SightDirection::Ahead => s + d,
                SightDirection::Back => s - d,
            };
            // A gap or a point off the alignment has nothing to check and,
            // as before, does not block: skip it and carry on.
            let Some(z_obj) = p.elevation_at(t).filter(|_| a.point_at_internal(t).is_ok()) else { continue };
            let z_obj = z_obj + o.object;
            if !profile_clears(p, s, z_eye, t, z_obj) {
                blocked = true;
                break;
            }
            if let Some(idx) = &index {
                let (Ok(p0), Ok(p1)) = (a.point_at_internal(s), a.point_at_internal(t)) else { continue };
                if !surface_clears(idx, p0, p1, z_eye, z_obj) {
                    blocked = true;
                    break;
                }
            }
            best = d;
        }
        rows.push(SightRow { station: s, distance: Some(best), to_end: !blocked && !at_max, at_max: !blocked && at_max });
    }
    Ok(rows)
}

/// Whether the straight line from the eye to the object stays above the
/// profile between them. Exact for tangents and parabolas.
fn profile_clears(p: &Profile, s_eye: f64, z_eye: f64, s_obj: f64, z_obj: f64) -> bool {
    let (lo, hi) = if s_eye < s_obj { (s_eye, s_obj) } else { (s_obj, s_eye) };
    let slope = (z_obj - z_eye) / (s_obj - s_eye);
    let line = |s: f64| z_eye + slope * (s - s_eye);
    for e in &p.elements {
        let (e0, e1) = e.range();
        let (a, b) = (e0.max(lo), e1.min(hi));
        if b - a <= 1e-12 {
            continue;
        }
        // An unsymmetric parabola has a grade kink at its PVI; either side
        // of it the grade is a line in the station.
        let mut pieces = vec![(a, b)];
        if let Element::Parabola { pvi, lin, lout, .. } = e {
            if (lin - lout).abs() > 1e-12 && pvi.0 > a && pvi.0 < b {
                pieces = vec![(a, pvi.0), (pvi.0, b)];
            }
        }
        for (u, v) in pieces {
            let du = e.at(u).0 - line(u);
            let dv = e.at(v).0 - line(v);
            if du > EPS || dv > EPS {
                return false;
            }
            // The difference is a parabola on the piece; its one turning
            // point is where the profile's grade meets the sight line's.
            let (gu, gv) = (e.at(u).1, e.at(v).1);
            if (gv - gu).abs() > 1e-15 {
                let st = u + (slope - gu) * (v - u) / (gv - gu);
                if st > u && st < v && e.at(st).0 - line(st) > EPS {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether the straight 3D line from the eye to the object stays above the
/// terrain, sampled along the straight plan line every metre (the ends are
/// the eye and the object themselves and are not sampled). Stretches off
/// the surface have no height and do not block.
fn surface_clears(idx: &TinIndex, p0: Point, p1: Point, z_eye: f64, z_obj: f64) -> bool {
    let (dn, de) = (p1.n - p0.n, p1.e - p0.e);
    let len = dn.hypot(de);
    // A chord of exactly one step (a straight road, a metre apart) is one
    // step by a hair either way, depending on the last bit of the
    // coordinates: at E 500000 the same road gave 1.0000000001 and was
    // sampled at its middle, which at the origin it was not (Hunt 52). A
    // millionth of a metre is the same length.
    if len <= DISTANCE_STEP + 1e-6 {
        return true;
    }
    let n = (len / DISTANCE_STEP - 1e-6).ceil().min(crate::alignment::MAX_STROKE_PIECES) as usize;
    for k in 1..n {
        let f = k as f64 / n as f64;
        let q = Point::new(p0.n + dn * f, p0.e + de * f);
        if let Some(z) = idx.elevation_at(q) {
            if z - (z_eye + (z_obj - z_eye) * f) > EPS {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::profile::{Pvi, VCurve};

    fn straight(len: f64) -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
        Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn flat(len: f64, z: f64) -> Profile {
        Profile::new(&[Pvi::new(0.0, z), Pvi::new(len, z)]).unwrap()
    }

    /// A plan line of 1e15 m was walked a metre at a time. It is cut into a
    /// capped number of samples; the surface is below the line, so it clears.
    #[test]
    fn a_huge_sight_line_is_sampled_a_capped_number_of_times() {
        use crate::surface::Tin;
        let tin = Tin { vertices: vec![[-1e6, -1e6, 0.0], [1e6, -1e6, 0.0], [0.0, 1e6, 0.0]], triangles: vec![[0, 1, 2]] };
        let idx = TinIndex::new(&tin);
        assert!(surface_clears(&idx, Point::new(0.0, 0.0), Point::new(0.0, 1e15), 10.0, 10.0));
    }

    #[test]
    fn a_straight_profile_never_blocks() {
        let a = straight(200.0);
        let p = Profile::new(&[Pvi::new(0.0, 10.0), Pvi::new(200.0, 14.0)]).unwrap();
        let rows = sight_distances(&a, &p, None, &SightOptions { step: 50.0, ..Default::default() }).unwrap();
        assert_eq!(rows.iter().map(|r| r.station).collect::<Vec<_>>(), [0.0, 50.0, 100.0, 150.0, 200.0]);
        assert_eq!(rows.iter().map(|r| r.distance).collect::<Vec<_>>(), [Some(200.0), Some(150.0), Some(100.0), Some(50.0), Some(0.0)]);
        let back = sight_distances(&a, &p, None, &SightOptions { step: 50.0, dir: SightDirection::Back, ..Default::default() }).unwrap();
        assert_eq!(back.iter().map(|r| r.distance).collect::<Vec<_>>(), [Some(0.0), Some(50.0), Some(100.0), Some(150.0), Some(200.0)]);
    }

    #[test]
    fn a_sag_curve_never_blocks() {
        let a = straight(400.0);
        let mut pvi = Pvi::new(200.0, 10.0);
        pvi.curve = Some(VCurve::Parabola { length: Some(100.0), k: None });
        let p = Profile::new(&[Pvi::new(0.0, 14.0), pvi, Pvi::new(400.0, 14.0)]).unwrap();
        let rows = sight_distances(&a, &p, None, &SightOptions { step: 100.0, ..Default::default() }).unwrap();
        assert_eq!(rows.iter().map(|r| r.distance).collect::<Vec<_>>(), [Some(400.0), Some(300.0), Some(200.0), Some(100.0), Some(0.0)]);
    }

    #[test]
    fn a_station_in_a_profile_gap_has_no_distance() {
        let a = straight(300.0);
        let mut p = Profile::new(&[Pvi::new(0.0, 10.0), Pvi::new(300.0, 10.0)]).unwrap();
        p.gaps = vec![[80.0, 120.0]];
        let rows = sight_distances(&a, &p, None, &SightOptions { step: 50.0, ..Default::default() }).unwrap();
        let got: Vec<_> = rows.iter().map(|r| (r.station, r.distance)).collect();
        assert_eq!(got[2], (100.0, None)); // inside the gap
        // The gap has nothing to check and does not end the scan: from
        // station 0 the road is in view to the profile's end at 300.
        assert_eq!(got[0].1, Some(300.0));
        assert!(rows[0].to_end);
        assert_eq!(got[4].1, Some(100.0));
    }

    #[test]
    fn stations_times_scan_beyond_the_work_cap_is_refused() {
        let a = straight(100_000.0);
        let p = flat(100_000.0, 10.0);
        let o = SightOptions { step: 0.5, max: 100_000.0, ..Default::default() };
        let e = sight_distances(&a, &p, None, &o).unwrap_err();
        assert!(e.to_string().contains("too long"), "{e}");
        // The defaults on the same road are fine.
        assert!(sight_distances(&a, &p, None, &SightOptions { step: 100.0, ..Default::default() }).is_ok());
    }

    #[test]
    fn a_long_clear_road_is_capped_at_max() {
        // 5 km of flat road: with nothing blocking, every station away from
        // the end stops at MAX instead of scanning the rest of the road. A
        // station nearer the end than MAX runs to the end, as before.
        let a = straight(5000.0);
        let p = flat(5000.0, 10.0);
        let rows = sight_distances(&a, &p, None, &SightOptions { step: 1000.0, max: 250.0, ..Default::default() }).unwrap();
        assert_eq!(
            rows.iter().map(|r| (r.distance, r.to_end, r.at_max)).collect::<Vec<_>>(),
            [
                (Some(250.0), false, true),
                (Some(250.0), false, true),
                (Some(250.0), false, true),
                (Some(250.0), false, true),
                (Some(250.0), false, true),
                (Some(0.0), true, false),
            ]
        );
        // MAX above the road's length changes nothing: it all runs to the
        // end.
        let rows = sight_distances(&a, &p, None, &SightOptions { step: 1000.0, max: 6000.0, ..Default::default() }).unwrap();
        assert!(rows.iter().all(|r| r.to_end && !r.at_max), "{rows:?}");
    }

    #[test]
    fn bad_options_are_refused() {
        let a = straight(100.0);
        let p = flat(100.0, 0.0);
        for o in [
            SightOptions { eye: 0.0, ..Default::default() },
            SightOptions { object: -1.0, ..Default::default() },
            SightOptions { step: 0.0, ..Default::default() },
            SightOptions { max: 0.0, ..Default::default() },
            SightOptions { max: -5.0, ..Default::default() },
            SightOptions { max: f64::NAN, ..Default::default() },
        ] {
            assert!(sight_distances(&a, &p, None, &o).is_err());
        }
        assert!(sight_distances(&a, &p, None, &SightOptions { from: Some(50.0), to: Some(50.0), ..Default::default() }).is_err());
    }
}
