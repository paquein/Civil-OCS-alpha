// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 12 (#1867): vertical profiles at the engine level. Elevations
//! and grades on flat and constant-grade cases, vertical curves by length
//! (L), by K, circular by radius and length, unsymmetric; the PVI report's
//! BVC/EVC, high/low point and K; the validation of PVI lists; station
//! equations; profiles with gaps from a surface; the profile JSON through a
//! save and load. Hand values are exact arithmetic, checked to `EPS`.

use std::path::{Path, PathBuf};

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::profile::{pvi_report, Profile, ProfileData, ProfileIssue, Pvi, Source, VCurve};
use civil_engine::profile_edit::{self, EditError};
use civil_engine::surface::{sample_alignment, Tin, TinIndex};
use civil_engine::Point;

/// Hand values here are exact arithmetic; the profile should stay within
/// this of them.
const EPS: f64 = 1e-9;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < EPS, "{a} vs hand {b}");
}

fn para(length: f64) -> Option<VCurve> {
    Some(VCurve::Parabola { length: Some(length), k: None })
}

fn by_k(k: f64) -> Option<VCurve> {
    Some(VCurve::Parabola { length: None, k: Some(k) })
}

/// A north-running straight alignment `len` m long starting at displayed
/// station `sta_start`.
fn north(len: f64, sta_start: f64) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(sta_start), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

/// 100 m of north-running line with a station equation: displayed `back`
/// becomes `ahead` at internal station `at`.
fn with_equation(back: f64, ahead: f64, at: f64) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    let data = AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: back, sta_ahead: ahead, sta_internal: Some(at), desc: None }],
        ..Default::default()
    };
    Alignment::new(&data).unwrap()
}

/// The three-PVI profile used for the curve cases: 0:100, 100:102,
/// 200:100 — grades +2 % in and −2 % out, a 4 % change.
fn crest(curve: Option<VCurve>) -> Vec<Pvi> {
    vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve }, Pvi::new(200.0, 100.0)]
}

// --- Flat and constant-grade cases ---

#[test]
fn flat_profile_is_level_end_to_end() {
    let p = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)]).unwrap();
    for s in [0.0, 1.0, 25.0, 50.0, 99.999, 100.0] {
        close(p.elevation_at(s).unwrap(), 100.0);
        close(p.grade_at(s).unwrap(), 0.0);
    }
    assert_eq!((p.start(), p.end()), (0.0, 100.0));
    // Up to 1 mm past either end the end grade (flat) carries on; further
    // out there is no elevation. (Half and twice the tolerance: exactly
    // 100 + 0.001 is 0.0010000000000047748 in f64, past the check.)
    close(p.elevation_at(-0.0005).unwrap(), 100.0);
    close(p.elevation_at(100.0005).unwrap(), 100.0);
    assert!(p.elevation_at(-0.002).is_none());
    assert!(p.elevation_at(100.002).is_none());
    assert!(p.elevation_at(f64::NAN).is_none());
    // A constant profile's polyline is two points.
    let pl = p.polylines(1.0);
    assert_eq!(pl.len(), 1);
    assert_eq!(pl[0], vec![(0.0, 100.0), (100.0, 100.0)]);
}

#[test]
fn constant_grade_is_linear_from_the_ends() {
    // 2 % rising: z = 100 + 0.02 s.
    let p = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]).unwrap();
    for s in [0.0, 10.0, 25.0, 50.0, 99.0, 100.0] {
        close(p.elevation_at(s).unwrap(), 100.0 + 0.02 * s);
        close(p.grade_at(s).unwrap(), 0.02);
    }
    // The end grade carries 1 mm past both ends.
    close(p.elevation_at(-0.0005).unwrap(), 100.0 + 0.02 * -0.0005);
    close(p.elevation_at(100.0005).unwrap(), 102.0 + 0.02 * 0.0005);
    close(p.grade_at(-0.0005).unwrap(), 0.02);
    assert!(p.elevation_at(-0.002).is_none());

    // 3 % falling: z = 103 - 0.03 s; 7 % rising is 107 at 100.
    let down = Profile::new(&[Pvi::new(0.0, 103.0), Pvi::new(100.0, 100.0)]).unwrap();
    close(down.elevation_at(40.0).unwrap(), 103.0 - 0.03 * 40.0);
    close(down.grade_at(40.0).unwrap(), -0.03);
    let steep = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, 107.0)]).unwrap();
    close(steep.elevation_at(50.0).unwrap(), 103.5);
    close(steep.grade_at(50.0).unwrap(), 0.07);

    // A profile that starts at a non-zero station keeps the formula in
    // internal stations: PVIs are internal, not displayed.
    let a = north(100.0, 500.0);
    assert_eq!(a.internal_start(), 500.0);
    let p = Profile::new(&[Pvi::new(500.0, 100.0), Pvi::new(600.0, 102.0)]).unwrap();
    close(p.elevation_at(550.0).unwrap(), 101.0);
    close(p.elevation_at(500.0).unwrap(), 100.0);
}

#[test]
fn a_grade_break_with_no_curve_meets_at_the_pvi() {
    // 0:100, 100:104, 200:100: +4 % then −4 %.
    let p = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, 104.0), Pvi::new(200.0, 100.0)]).unwrap();
    close(p.elevation_at(100.0).unwrap(), 104.0);
    close(p.elevation_at(99.999).unwrap(), 100.0 + 0.04 * 99.999);
    close(p.elevation_at(100.001).unwrap(), 104.0 - 0.04 * 0.001);
    // At the PVI the first element is found (the incoming tangent).
    close(p.grade_at(100.0).unwrap(), 0.04);
    close(p.grade_at(100.001).unwrap(), -0.04);
    assert_eq!(p.elements.len(), 2);
}

// --- Vertical curves: L, K, circular, unsymmetric ---

#[test]
fn symmetric_parabola_by_length_hand_values() {
    // L = 40 on a 4 % change: BVC 80, EVC 120, both 101.600; the curve is
    // e = −0.2 below the PVI at 100 (a crest); K = L / |A| = 10.
    let pvis = crest(para(40.0));
    let p = Profile::new(&pvis).unwrap();
    close(p.elevation_at(80.0).unwrap(), 101.6);
    close(p.elevation_at(120.0).unwrap(), 101.6);
    close(p.elevation_at(100.0).unwrap(), 101.8);
    close(p.grade_at(100.0).unwrap(), 0.0);
    // Inside the curve: x m from the BVC, z = BVC + 0.02x − 0.04x²/80.
    for (s, x) in [(90.0, 10.0), (95.0, 15.0), (105.0, 25.0), (110.0, 30.0)] {
        close(p.elevation_at(s).unwrap(), 101.6 + 0.02 * x - 0.04 * x * x / 80.0);
        close(p.grade_at(s).unwrap(), (100.0 - s) / 20.0 * 0.02);
    }
    // Tangents outside the curve.
    close(p.elevation_at(50.0).unwrap(), 101.0);
    close(p.grade_at(50.0).unwrap(), 0.02);
    close(p.elevation_at(150.0).unwrap(), 101.0);
    close(p.grade_at(150.0).unwrap(), -0.02);

    let rows = pvi_report(&pvis).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!((rows[0].grade_in, rows[0].grade_out, rows[0].curve.clone()), (None, Some(0.02), None));
    let c = rows[1].curve.as_ref().unwrap();
    close(c.length, 40.0);
    close(c.lin, 20.0);
    close(c.lout, 20.0);
    close(c.k, 10.0);
    assert_eq!(c.radius, None);
    assert_eq!(c.kind, "Parabola");
    close(c.bvc.0, 80.0);
    close(c.bvc.1, 101.6);
    close(c.evc.0, 120.0);
    close(c.evc.1, 101.6);
    let hl = c.high_low.unwrap();
    close(hl.0, 100.0);
    close(hl.1, 101.8);
    assert_eq!((rows[2].grade_in, rows[2].grade_out, rows[2].curve.clone()), (Some(-0.02), None, None));
}

#[test]
fn symmetric_parabola_by_k_hand_values() {
    // K = L / |A %|: K 10 on a 4 % change is L 40, the same curve.
    let p = Profile::new(&crest(by_k(10.0))).unwrap();
    close(p.elevation_at(100.0).unwrap(), 101.8);
    close(p.elevation_at(80.0).unwrap(), 101.6);
    // K 25 is L 100: BVC 50, EVC 150, e = −0.5.
    let pvis = crest(by_k(25.0));
    let p = Profile::new(&pvis).unwrap();
    close(p.elevation_at(50.0).unwrap(), 101.0);
    close(p.elevation_at(150.0).unwrap(), 101.0);
    close(p.elevation_at(100.0).unwrap(), 101.5);
    let c = pvi_report(&pvis).unwrap()[1].curve.clone().unwrap();
    close(c.length, 100.0);
    close(c.k, 25.0);
    close(c.bvc.0, 50.0);
    close(c.evc.0, 150.0);

    // No grade change: K gives no length, so the PVI is a plain tangent
    // (the curve is not built; the report shows none).
    let flat = vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 101.0, curve: by_k(50.0) }, Pvi::new(200.0, 102.0)];
    let p = Profile::new(&flat).unwrap();
    close(p.grade_at(150.0).unwrap(), 0.01);
    assert_eq!(pvi_report(&flat).unwrap()[1].curve, None, "no grade change: K makes no curve");
}

#[test]
fn circular_curve_uses_the_parabola_through_its_tangent_points() {
    // R 1000 on ±2 %: L = R·(atan 0.02 − atan(−0.02)) = 39.994668; half
    // is 19.997334 and the tangent points are 0.002666 inside 80/120.
    let half = 1000.0 * 0.02f64.atan();
    let pvis = crest(Some(VCurve::Circular { length: None, radius: Some(1000.0) }));
    let p = Profile::new(&pvis).unwrap();
    close(p.elevation_at(100.0 - half).unwrap(), 102.0 - 0.02 * half);
    close(p.elevation_at(100.0 + half).unwrap(), 102.0 - 0.02 * half);
    // The elevations are the parabola of the same length, so the PVI is
    // e = −half·0.04/4 = −0.199973 below 102.
    close(p.elevation_at(100.0).unwrap(), 102.0 - half * 0.04 / 4.0);
    close(p.grade_at(100.0).unwrap(), 0.0);
    let c = pvi_report(&pvis).unwrap()[1].curve.clone().unwrap();
    assert_eq!(c.kind, "Circular");
    close(c.length, 2.0 * half);
    close(c.radius.unwrap(), 1000.0);
    close(c.k, 2.0 * half / 4.0);

    // A length gives the radius back: L 40 → R = 40 / (2 atan 0.02).
    let pvis = crest(Some(VCurve::Circular { length: Some(40.0), radius: None }));
    Profile::new(&pvis).unwrap();
    let c = pvi_report(&pvis).unwrap()[1].curve.clone().unwrap();
    close(c.length, 40.0);
    close(c.radius.unwrap(), 40.0 / (2.0 * 0.02f64.atan()));
    assert_eq!(c.kind, "Circular");
}

#[test]
fn unsymmetric_parabola_hand_values() {
    // 0:100, 200:104 (60 in, 140 out), 500:98. Grades +2 % and −2 %;
    // e = 60·140·(−0.04) / (2·200) = −0.84 at the PVI.
    let pvis = vec![
        Pvi::new(0.0, 100.0),
        Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Unsymmetric { length_in: 60.0, length_out: 140.0 }) },
        Pvi::new(500.0, 98.0),
    ];
    let p = Profile::new(&pvis).unwrap();
    close(p.elevation_at(140.0).unwrap(), 102.8);
    close(p.elevation_at(340.0).unwrap(), 101.2);
    close(p.elevation_at(200.0).unwrap(), 103.16);
    close(p.grade_at(140.0).unwrap(), 0.02);
    close(p.grade_at(340.0).unwrap(), -0.02);
    // Continuous at the PVI (Road's formula gives two elevations there).
    assert!((p.elevation_at(200.0 - 1e-7).unwrap() - p.elevation_at(200.0 + 1e-7).unwrap()).abs() < 1e-6);
    // The high point is on the left half: x = −g1·lin²/(2e) = 42.857142.
    let c = pvi_report(&pvis).unwrap()[1].curve.clone().unwrap();
    assert_eq!(c.kind, "Unsymmetric parabola");
    close(c.length, 200.0);
    close(c.lin, 60.0);
    close(c.lout, 140.0);
    close(c.bvc.0, 140.0);
    close(c.bvc.1, 102.8);
    close(c.evc.0, 340.0);
    close(c.evc.1, 101.2);
    let hl = c.high_low.unwrap();
    close(hl.0, 140.0 + 300.0 / 7.0);
    close(hl.1, 104.0 - 27.0 / 35.0);
}

// --- Validation ---

#[test]
fn pvi_lists_are_checked() {
    let e = |p: &[Pvi]| Profile::build(p).unwrap_err();
    assert_eq!(e(&[]), ProfileIssue::TooFew);
    assert_eq!(e(&[Pvi::new(0.0, 100.0)]), ProfileIssue::TooFew);
    // Duplicate stations, backwards stations, NaN and infinite stations.
    assert_eq!(e(&[Pvi::new(0.0, 1.0), Pvi::new(0.0, 2.0)]), ProfileIssue::NotIncreasing(0.0, 0.0));
    assert_eq!(e(&[Pvi::new(10.0, 1.0), Pvi::new(5.0, 2.0)]), ProfileIssue::NotIncreasing(10.0, 5.0));
    assert!(matches!(e(&[Pvi::new(f64::NAN, 1.0), Pvi::new(5.0, 2.0)]), ProfileIssue::BadStation(s) if s.is_nan()));
    assert_eq!(e(&[Pvi::new(0.0, 1.0), Pvi::new(f64::INFINITY, 2.0)]), ProfileIssue::BadStation(f64::INFINITY));

    // Curves need their length or K / radius or length.
    let pv = |c| vec![Pvi::new(0.0, 1.0), Pvi { station: 100.0, elevation: 2.0, curve: c }, Pvi::new(200.0, 1.0)];
    assert_eq!(e(&pv(Some(VCurve::Parabola { length: None, k: None }))), ProfileIssue::NoLengthOrK(100.0));
    assert_eq!(e(&pv(Some(VCurve::Circular { length: None, radius: None }))), ProfileIssue::NoLengthOrRadius(100.0));
    for bad in [para(-40.0), para(f64::NAN), para(f64::INFINITY), by_k(-1.0), by_k(f64::NAN), by_k(f64::INFINITY)] {
        assert_eq!(e(&pv(bad)), ProfileIssue::BadLength(100.0), "{bad:?}");
    }
    assert_eq!(e(&pv(Some(VCurve::Unsymmetric { length_in: -1.0, length_out: 20.0 }))), ProfileIssue::BadLength(100.0));
    assert_eq!(e(&pv(Some(VCurve::Unsymmetric { length_in: 10.0, length_out: f64::NAN }))), ProfileIssue::BadLength(100.0));
    // A curve longer than the tangent either side overlaps its neighbour.
    assert_eq!(e(&pv(para(300.0))), ProfileIssue::Overlap(100.0));

    // A curve on the first or last PVI is ignored, not an error (the
    // profile tools never put one there; imported files may).
    let ends = vec![Pvi { station: 0.0, elevation: 100.0, curve: para(1000.0) }, Pvi::new(100.0, 100.0)];
    let p = Profile::new(&ends).unwrap();
    assert!(pvi_report(&ends).unwrap()[0].curve.is_none(), "an end curve is ignored");
    close(p.elevation_at(50.0).unwrap(), 100.0);
}

#[test]
fn a_non_finite_pvi_elevation_is_refused() {
    // Every elevation drawn from such a profile would be NaN. There is no
    // useful guess: the PVI list is corrupt, like a LandXML import's.
    let e = |p: &[Pvi]| Profile::build(p).unwrap_err();
    assert_eq!(e(&[Pvi::new(0.0, f64::NAN), Pvi::new(100.0, 100.0)]), ProfileIssue::BadElevation(0.0));
    assert_eq!(e(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, f64::INFINITY)]), ProfileIssue::BadElevation(100.0));
    assert_eq!(e(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, f64::NEG_INFINITY)]), ProfileIssue::BadElevation(100.0));
    // A NaN elevation means a NaN grade as well when it sits between PVIs.
    assert_eq!(e(&[Pvi::new(0.0, 100.0), Pvi::new(50.0, f64::NAN), Pvi::new(100.0, 100.0)]), ProfileIssue::BadElevation(50.0));
}

#[test]
fn no_nan_leaks_from_a_zero_sided_unsymmetric_curve() {
    // LandXML can state lengthIn 0 (or lengthOut 0). The curve is then one
    // tangent: no division by the zero side, no NaN in its polyline.
    for curve in [VCurve::Unsymmetric { length_in: 0.0, length_out: 140.0 }, VCurve::Unsymmetric { length_in: 60.0, length_out: 0.0 }] {
        let pvis = vec![Pvi::new(0.0, 100.0), Pvi { station: 200.0, elevation: 104.0, curve: Some(curve) }, Pvi::new(500.0, 98.0)];
        let p = Profile::new(&pvis).unwrap();
        for s in [0.0, 100.0, 199.999, 200.0, 200.001, 340.0, 341.0, 500.0] {
            let z = p.elevation_at(s).unwrap();
            assert!(z.is_finite(), "{curve:?} at {s}: {z}");
        }
        for run in p.polylines(1.0) {
            assert!(run.iter().all(|&(s, z)| s.is_finite() && z.is_finite()), "{curve:?}: {run:?}");
        }
        let c = pvi_report(&pvis).unwrap()[1].curve.clone().unwrap();
        for v in [c.length, c.lin, c.lout, c.k, c.bvc.0, c.bvc.1, c.evc.0, c.evc.1] {
            assert!(v.is_finite(), "{curve:?}: {c:?}");
        }
    }
}

// --- Station equations ---

#[test]
fn station_equations_map_displayed_stations_to_internal_ones() {
    let a = with_equation(50.0, 150.0, 50.0);
    // Displayed 0+050 is the equation point, displayed 1+150 is the same
    // point; past it displayed = internal + 100.
    close(a.station_to_internal(0.0), 0.0);
    close(a.station_to_internal(50.0), 50.0);
    close(a.station_to_internal(150.0), 50.0);
    close(a.station_to_internal(200.0), 100.0);
    close(a.internal_to_station(50.0), 150.0);
    close(a.internal_to_station(100.0), 200.0);
    assert!(a.in_equation_gap(100.0) && !a.in_equation_gap(50.0) && !a.in_equation_gap(150.0));

    // The profile's PVIs are internal stations: sampling 0..100 gives the
    // same elevations as the 100 m alignment without the equation.
    let tin = flat_tin(-20.0, 120.0, -30.0, 30.0, 10.0);
    let runs = sample_alignment(&a, &tin, 0.0).unwrap();
    let plain = sample_alignment(&north(100.0, 0.0), &tin, 0.0).unwrap();
    assert_eq!(runs, plain, "an equation changes displayed stations, not internal ones");
    let prof = ProfileData::from_runs("EG", "A", Source::Surface { surface: "G".into(), offset: 0.0 }, &runs).unwrap();
    let p = prof.profile().unwrap();
    close(p.elevation_at(25.0).unwrap(), 10.0);
    // The view's FROM/TO are displayed stations; 0+050 to 1+150 is the
    // equation point itself, so a view over it has no length (its caller
    // falls back to the whole alignment).
    let (s0, s1) = (a.station_to_internal(50.0), a.station_to_internal(150.0));
    close(s1 - s0, 0.0);
    // A view from 0+000 to 2+000 is the whole alignment.
    close(a.station_to_internal(200.0) - a.station_to_internal(0.0), 100.0);
}

// --- Surface profiles: sampling, gaps, no coverage ---

/// A flat TIN at `z` over the rectangle `n0..n1 × e0..e1`.
fn flat_tin(n0: f64, n1: f64, e0: f64, e1: f64, z: f64) -> Tin {
    let pts = [(n0, e0), (n0, e1), (n1, e0), (n1, e1)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// A plane z = 0.1·n + 0.2·e over 0..100 × −20..30. The alignment at e = 0
/// runs inside it, not along a hull edge.
fn plane_tin() -> Tin {
    Tin {
        vertices: vec![[0.0, -20.0, -4.0], [100.0, -20.0, 6.0], [100.0, 30.0, 16.0], [0.0, 30.0, 6.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    }
}

fn profile_of(runs: &[Vec<(f64, f64)>], name: &str) -> ProfileData {
    ProfileData::from_runs(name, "A", Source::Surface { surface: "G".into(), offset: 0.0 }, runs).unwrap()
}

#[test]
fn surface_profile_hand_values_flat_and_sloped() {
    let a = north(100.0, 0.0);
    // Flat at 10 m: the profile is level from 0 to 100, no gaps.
    let runs = sample_alignment(&a, &flat_tin(-20.0, 120.0, -30.0, 30.0, 10.0), 0.0).unwrap();
    assert_eq!(runs.len(), 1);
    let data = profile_of(&runs, "G");
    assert!(data.gaps.is_empty());
    assert!(data.pvis.len() >= 2);
    close(data.pvis.first().unwrap().station, 0.0);
    close(data.pvis.last().unwrap().station, 100.0);
    let p = data.profile().unwrap();
    for s in [0.0, 1.0, 33.3, 50.0, 99.9, 100.0] {
        close(p.elevation_at(s).unwrap(), 10.0);
        close(p.grade_at(s).unwrap(), 0.0);
    }

    // The plane z = 0.1 n + 0.2 e along e = 0: z = 0.1 s, a constant 10 %.
    let runs = sample_alignment(&a, &plane_tin(), 0.0).unwrap();
    let data = profile_of(&runs, "G");
    let p = data.profile().unwrap();
    for pvi in &data.pvis {
        close(pvi.elevation, 0.1 * pvi.station);
    }
    close(p.elevation_at(0.0).unwrap(), 0.0);
    close(p.elevation_at(50.0).unwrap(), 5.0);
    close(p.elevation_at(100.0).unwrap(), 10.0);
    close(p.grade_at(50.0).unwrap(), 0.1);

    // OFFSET is to the right: a north-running line's right is east (+e).
    for (offset, dz) in [(5.0, 1.0), (-5.0, -1.0)] {
        let runs = sample_alignment(&a, &plane_tin(), offset).unwrap();
        let data = ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset }, &runs).unwrap();
        let p = data.profile().unwrap();
        close(p.elevation_at(0.0).unwrap(), dz);
        close(p.elevation_at(100.0).unwrap(), 10.0 + dz);
    }
}

#[test]
fn a_surface_the_alignment_misses_is_refused() {
    let a = north(100.0, 0.0);
    // Right of the surface's east edge: no runs at all.
    let runs = sample_alignment(&a, &flat_tin(-20.0, 120.0, -30.0, 30.0, 10.0), 60.0).unwrap();
    assert!(runs.is_empty());
    let e = ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset: 60.0 }, &runs).unwrap_err();
    assert_eq!(e.to_string(), "The alignment does not cross the surface");
}

#[test]
fn gaps_between_surface_islands_split_the_profile() {
    // Two 25 m islands at 5 m and 7 m, the alignment running over both.
    let tin = Tin {
        vertices: vec![
            [5.0, -10.0, 5.0],
            [5.0, 10.0, 5.0],
            [30.0, 10.0, 5.0],
            [30.0, -10.0, 5.0],
            [60.0, -10.0, 7.0],
            [60.0, 10.0, 7.0],
            [95.0, 10.0, 7.0],
            [95.0, -10.0, 7.0],
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]],
    };
    let runs = sample_alignment(&north(100.0, 0.0), &tin, 0.0).unwrap();
    assert_eq!(runs.len(), 2, "{runs:?}");
    close(runs[0].first().unwrap().0, 5.0);
    close(runs[0].last().unwrap().0, 30.0);
    close(runs[1].first().unwrap().0, 60.0);
    close(runs[1].last().unwrap().0, 95.0);
    let data = profile_of(&runs, "G");
    assert_eq!(data.gaps, vec![[30.0, 60.0]]);
    let p = data.profile().unwrap();
    assert_eq!(p.gaps, data.gaps);
    close(p.elevation_at(5.0).unwrap(), 5.0);
    close(p.elevation_at(20.0).unwrap(), 5.0);
    // The gap has no elevation: neither inside it nor past the runs.
    assert_eq!(p.elevation_at(45.0), None);
    assert_eq!(p.elevation_at(30.001), None);
    assert_eq!(p.elevation_at(59.999), None);
    close(p.elevation_at(60.0).unwrap(), 7.0);
    close(p.elevation_at(80.0).unwrap(), 7.0);
    assert_eq!(p.elevation_at(0.0), None);
    assert_eq!(p.elevation_at(100.0), None);
    // Drawn as two runs, never joined across the gap.
    let pl = p.polylines(1.0);
    assert_eq!(pl.len(), 2, "{pl:?}");
    assert!((pl[0].first().unwrap().0 - 5.0).abs() < EPS && (pl[0].last().unwrap().0 - 30.0).abs() < EPS);
    assert!((pl[1].first().unwrap().0 - 60.0).abs() < EPS && (pl[1].last().unwrap().0 - 95.0).abs() < EPS);
    assert!(pl.iter().flatten().all(|&(s, z)| s.is_finite() && z.is_finite()));

    // Through a save and load the gap is still a gap.
    let text = serde_json::to_string_pretty(&data).unwrap();
    let back: ProfileData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, data);
    let p = back.profile().unwrap();
    assert_eq!(p.elevation_at(45.0), None);
    assert_eq!(p.polylines(1.0).len(), 2);
}

#[test]
fn a_surface_profile_through_the_ends_of_its_first_and_last_run() {
    // The TIN ends 2 mm past the alignment's ends; sampled runs reach the
    // alignment's ends exactly (the path's last chord is at 100).
    let a = north(100.0, 0.0);
    let runs = sample_alignment(&a, &flat_tin(-5.0, 105.0, -10.0, 10.0, 3.0), 0.0).unwrap();
    let data = profile_of(&runs, "G");
    let p = data.profile().unwrap();
    close(p.elevation_at(0.0).unwrap(), 3.0);
    close(p.elevation_at(100.0).unwrap(), 3.0);
    // A profile whose first PVI is a millimetre inside the alignment still
    // gives its start; one 2 mm inside does not.
    let short = Profile::new(&[Pvi::new(0.001, 3.0), Pvi::new(100.0, 3.0)]).unwrap();
    close(short.elevation_at(0.0).unwrap(), 3.0);
    assert!(Profile::new(&[Pvi::new(0.002, 3.0), Pvi::new(100.0, 3.0)]).unwrap().elevation_at(0.0).is_none());
}

// --- Save and load of profiles ---

#[test]
fn profile_json_round_trips_every_curve_and_gap() {
    let data = ProfileData {
        name: "FG".into(),
        alignment: "A".into(),
        desc: Some("kerb line".into()),
        source: Source::Layout,
        pvis: vec![
            Pvi::new(0.0, 100.0),
            Pvi { station: 100.0, elevation: 102.0, curve: para(40.0) },
            Pvi { station: 200.0, elevation: 101.0, curve: by_k(20.0) },
            Pvi { station: 300.0, elevation: 103.0, curve: Some(VCurve::Circular { length: None, radius: Some(1500.0) }) },
            Pvi { station: 400.0, elevation: 102.0, curve: Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 }) },
            Pvi::new(500.0, 100.0),
        ],
        gaps: vec![[150.0, 160.0]],
        ..Default::default()
    };
    let text = serde_json::to_string_pretty(&data).unwrap();
    let back: ProfileData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, data);
    assert_eq!(serde_json::to_string_pretty(&back).unwrap(), text, "no field lost or respelled");
    // The loaded copy builds the same profile. Its first curve has a 3 %
    // change (grades +2 % then −1 %), so e = 20·20·(−0.03)/80 = −0.15.
    let p = back.profile().unwrap();
    close(p.elevation_at(100.0).unwrap(), 101.85);

    // An older file without source, gaps or links loads with defaults.
    let old = r#"{"name":"FG","alignment":"A","pvis":[{"station":0.0,"elevation":100.0},{"station":100.0,"elevation":102.0}]}"#;
    let g: ProfileData = serde_json::from_str(old).unwrap();
    assert_eq!(g.source, Source::Layout);
    assert!(g.gaps.is_empty() && g.offset_of.is_none() && g.superimposed_of.is_none() && g.desc.is_none());
    close(g.profile().unwrap().elevation_at(50.0).unwrap(), 101.0);

    // A curve with neither length nor K loads but does not build: the
    // commands refuse to draw it, and say why.
    let bad = r#"{"name":"FG","alignment":"A","pvis":[{"station":0.0,"elevation":100.0},{"station":100.0,"elevation":102.0,"curve":{"type":"ParaCurve"}},{"station":200.0,"elevation":100.0}]}"#;
    let g: ProfileData = serde_json::from_str(bad).unwrap();
    assert_eq!(g.profile().unwrap_err().to_string(), "The curve at station 100.000 has no length or K");
}

#[test]
fn profiles_save_and_load_through_the_project() {
    let root = civil_engine::test_support::TempDir::new("profiles-hunt");
    let p = civil_engine::project::Project::new("P", root.path());
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)];
    let a = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    p.save_alignment(&a).unwrap();
    let data = ProfileData {
        name: "FG".into(),
        alignment: "A".into(),
        pvis: vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: para(40.0) }, Pvi::new(200.0, 100.0)],
        ..Default::default()
    };
    assert!(!p.save_profile(&data).unwrap(), "new");
    // Reading the project again reads it from disk.
    let q = civil_engine::project::Project::new("P", root.path());
    let back = q.profiles("A").into_iter().find(|x| x.name == "FG").unwrap();
    assert_eq!(back, data);
    close(back.profile().unwrap().elevation_at(100.0).unwrap(), 101.8);
    // Saving again replaces it, not a second file.
    assert!(q.save_profile(&data).unwrap());
    assert_eq!(q.profiles("A").len(), 1);

    // A file that is not JSON at all is skipped, not fatal.
    std::fs::write(q.dir.join("profile/A/broken.json"), "{not json").unwrap();
    let names: Vec<String> = q.profiles("A").into_iter().map(|x| x.name).collect();
    assert_eq!(names, ["FG"]);
}

#[test]
fn a_profile_file_with_one_pvi_or_duplicate_stations_loads_but_does_not_build() {
    let dir = civil_engine::test_support::TempDir::new("profiles-hunt-dup");
    let p = civil_engine::project::Project::new("P", dir.path());
    std::fs::create_dir_all(p.dir.join("profile/A")).unwrap();
    std::fs::write(p.dir.join("profile/A/One.json"), r#"{"name":"One","alignment":"A","pvis":[{"station":0.0,"elevation":1.0}]}"#).unwrap();
    std::fs::write(
        p.dir.join("profile/A/Dup.json"),
        r#"{"name":"Dup","alignment":"A","pvis":[{"station":0.0,"elevation":1.0},{"station":50.0,"elevation":2.0},{"station":50.0,"elevation":3.0}]}"#,
    )
    .unwrap();
    let data = p.profiles("A");
    assert_eq!(data.len(), 2);
    let one = data.iter().find(|d| d.name == "One").unwrap();
    assert_eq!(one.profile().unwrap_err().to_string(), "A profile needs at least 2 PVIs");
    let dup = data.iter().find(|d| d.name == "Dup").unwrap();
    assert_eq!(dup.profile().unwrap_err().to_string(), "PVI stations must increase (50.000 then 50.000)");
    // Both stay in the project; a command that replaces the profile by name
    // (RD_PVI) can fix it.
    assert_eq!(p.profiles("A").len(), 2);
}

#[test]
fn a_non_finite_number_in_a_profile_file_is_not_used() {
    // JSON has no NaN literal, but an overflowing exponent parses to
    // infinity: serde_json accepts it, so the project's own read must not
    // let it become a profile.
    let parsed: Result<ProfileData, _> = serde_json::from_str(
        r#"{"name":"Bad","alignment":"A","pvis":[{"station":0.0,"elevation":1e999},{"station":100.0,"elevation":2.0}]}"#,
    );
    match parsed {
        Err(_) => {} // the parser refuses it: nothing more to check
        Ok(d) => {
            // If it parses, building must refuse it rather than draw NaN.
            assert!(d.pvis[0].elevation.is_infinite(), "{}", d.pvis[0].elevation);
            assert!(d.profile().is_err(), "a profile with an infinite elevation must not build");
        }
    }
}

#[test]
fn from_runs_refuses_what_cannot_be_drawn() {
    // A corrupt surface's infinite elevation is not saved as a profile.
    let e = ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset: 0.0 }, &[vec![(0.0, 10.0), (50.0, f64::INFINITY)]]).unwrap_err();
    assert!(e.to_string().contains("has an elevation that is not a finite number"), "{e}");
    // Two runs that touch repeat a station: the profile would not build.
    let e = ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset: 0.0 }, &[vec![(0.0, 10.0), (50.0, 10.0)], vec![(50.0, 11.0), (100.0, 11.0)]]).unwrap_err();
    assert!(e.to_string().contains("PVI stations must increase"), "{e}");
    // Empty runs were already refused.
    assert_eq!(
        ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset: 0.0 }, &[]).unwrap_err().to_string(),
        "The alignment does not cross the surface"
    );
    // A single point is a run of one: no profile either.
    assert!(ProfileData::from_runs("G", "A", Source::Surface { surface: "G".into(), offset: 0.0 }, &[vec![(5.0, 10.0)]]).is_err());
}

// --- PVI edits ---

#[test]
fn raise_lower_hand_values_and_ranges() {
    let pvis = vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(200.0, 101.0), Pvi::new(300.0, 103.0)];
    let (out, n) = profile_edit::raise(&pvis, 0.5, None, None);
    assert_eq!(n, 4);
    let zs: Vec<f64> = out.iter().map(|q| q.elevation).collect();
    assert_eq!(zs, [100.5, 102.5, 101.5, 103.5]);
    // FROM/TO are internal stations, inclusive, with the 1 mm same-station
    // slack: 100 to 200 raises the middle two.
    let (out, n) = profile_edit::raise(&pvis, -1.0, Some(100.0), Some(200.0));
    assert_eq!(n, 2);
    assert_eq!(out.iter().map(|q| q.elevation).collect::<Vec<_>>(), [100.0, 101.0, 100.0, 103.0]);
    // Just outside a PVI's station by less than 1 mm still counts.
    let (_, n) = profile_edit::raise(&pvis, 1.0, Some(100.0005), Some(199.9995));
    assert_eq!(n, 2);
    // A range with no PVI moves none; the list is unchanged.
    let (out, n) = profile_edit::raise(&pvis, 1.0, Some(120.0), Some(180.0));
    assert_eq!(n, 0);
    assert_eq!(out, pvis);
    // Curves keep their lengths.
    let curved = vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: para(40.0) }, Pvi::new(200.0, 100.0)];
    let (out, _) = profile_edit::raise(&curved, 2.0, None, None);
    assert_eq!(out[1].curve, para(40.0));
}

#[test]
fn insert_delete_and_move_refuse_what_they_should() {
    let fg = vec![
        Pvi::new(1000.0, 100.0),
        Pvi { station: 1150.0, elevation: 103.0, curve: para(40.0) },
        Pvi { station: 1300.0, elevation: 100.0, curve: para(40.0) },
        Pvi::new(1400.0, 107.0),
    ];
    // Insert: between the neighbours, not within 1 mm of a PVI, and not so
    // close to a curve that the neighbour has no room.
    let out = profile_edit::insert(&fg, 1220.0, 101.5).unwrap();
    assert_eq!(out.iter().map(|q| q.station).collect::<Vec<_>>(), [1000.0, 1150.0, 1220.0, 1300.0, 1400.0]);
    assert_eq!((out[2].elevation, out[2].curve), (101.5, None));
    // Past either end it extends the profile: a new first or last PVI, no
    // curve; an end PVI within 1 mm is that PVI.
    let out = profile_edit::insert(&fg, 995.0, 100.0).unwrap();
    assert_eq!(out.first().map(|q| (q.station, q.elevation, q.curve)), Some((995.0, 100.0, None)));
    let out = profile_edit::insert(&fg, 1400.5, 100.0).unwrap();
    assert_eq!(out.last().map(|q| (q.station, q.elevation, q.curve)), Some((1400.5, 100.0, None)));
    assert_eq!(profile_edit::insert(&fg, 1000.0, 100.0).unwrap_err(), EditError::Duplicate(1000.0));
    assert_eq!(profile_edit::insert(&fg, 1400.0005, 100.0).unwrap_err(), EditError::Duplicate(1400.0));
    assert_eq!(profile_edit::insert(&fg, 1150.0005, 103.0).unwrap_err(), EditError::Duplicate(1150.0));
    assert!(matches!(profile_edit::insert(&fg, 1160.0, 103.0).unwrap_err(), EditError::NoRoom(ProfileIssue::Overlap(1150.0))));
    assert!(matches!(profile_edit::insert(&fg, f64::NAN, 100.0).unwrap_err(), EditError::Profile(ProfileIssue::BadStation(s)) if s.is_nan()));
    assert!(matches!(profile_edit::insert(&fg, 1200.0, f64::NAN).unwrap_err(), EditError::Profile(ProfileIssue::BadElevation(_))));

    // Delete: an index out of range, the last two protected, and an end's
    // curve dropped when it becomes the end.
    assert_eq!(profile_edit::delete(&fg, 9).unwrap_err(), EditError::NoSuchPvi);
    assert_eq!(profile_edit::delete(&fg, 0).unwrap().len(), 3);
    assert_eq!(profile_edit::delete(&fg, 0).unwrap()[0].curve, None, "new end loses its curve");
    let two = profile_edit::delete(&profile_edit::delete(&fg, 1).unwrap(), 1).unwrap();
    assert_eq!(two.len(), 2);
    assert_eq!(profile_edit::delete(&two, 0).unwrap_err(), EditError::KeepTwo);

    // Move: keeps the curve, refuses passing a neighbour by 1 mm or less,
    // and refuses a move its own curve no longer fits.
    let out = profile_edit::move_to(&fg, 1, 1160.0, 104.0).unwrap();
    assert_eq!((out[1].station, out[1].elevation, out[1].curve), (1160.0, 104.0, para(40.0)));
    assert_eq!(profile_edit::move_to(&fg, 1, 999.0, 104.0).unwrap_err(), EditError::PassesPrevious { station: 999.0, previous: 1000.0 });
    assert_eq!(profile_edit::move_to(&fg, 1, 1300.0, 104.0).unwrap_err(), EditError::PassesNext { station: 1300.0, next: 1300.0 });
    assert!(matches!(profile_edit::move_to(&fg, 2, 1175.0, 100.0).unwrap_err(), EditError::Profile(ProfileIssue::Overlap(_))));

    // Set curve: never at the ends, and the result must build.
    assert_eq!(profile_edit::set_curve(&fg, 0, para(10.0)).unwrap_err(), EditError::EndCurve);
    assert_eq!(profile_edit::set_curve(&fg, 3, para(10.0)).unwrap_err(), EditError::EndCurve);
    assert_eq!(profile_edit::set_curve(&fg, 1, None).unwrap()[1].curve, None);
    assert!(profile_edit::set_curve(&fg, 1, by_k(100.0)).is_err(), "K 100 on 4 % is L 400, an overlap");
    assert!(profile_edit::set_curve(&fg, 2, Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 })).is_ok());
    assert!(profile_edit::set_curve(&fg, 2, Some(VCurve::Circular { length: None, radius: Some(1000.0) })).is_ok());
}

#[test]
fn curve_through_a_point_hand_value() {
    // g1 0, g2 +4 %, PVI (100, 100), the curve through (150, 102.5): the
    // point is 50 m past the PVI and 0.5 m above the outgoing tangent, so
    // e = 0.5, r = e/A = 12.5, h = 50 + 25 + 2√(12.5·62.5) = 130.901699;
    // the symmetric curve is L = 2h = 261.803399.
    let l = profile_edit::curve_length_through(0.0, 0.04, (100.0, 100.0), (150.0, 102.5)).unwrap();
    close(l, 2.0 * (75.0 + 2.0 * (12.5 * 62.5f64).sqrt()));
    // The first PVI sits far enough back for the curve's 130.9 m lead-in.
    let pvis = vec![
        Pvi::new(-200.0, 100.0),
        Pvi { station: 100.0, elevation: 100.0, curve: para(l) },
        Pvi::new(300.0, 108.0),
    ];
    let p = Profile::new(&pvis).unwrap();
    close(p.elevation_at(150.0).unwrap(), 102.5);
    // The curve is z = 100 + 0.04·x²/(2L) from the BVC at −30.9017: at
    // station 50 (x = 80.9017) that is 100.5.
    close(p.elevation_at(50.0).unwrap(), 100.5);
    // Refusals: the same grades, a point above a crest's tangents, the PVI
    // itself, and a crest point below its tangents.
    assert!(profile_edit::curve_length_through(0.02, 0.02, (0.0, 100.0), (10.0, 100.2)).is_err());
    let e = profile_edit::curve_length_through(0.02, -0.02, (100.0, 100.0), (150.0, 102.0)).unwrap_err();
    assert!(e.to_string().contains("above the tangents of this crest"), "{e}");
    let e = profile_edit::curve_length_through(0.0, 0.04, (100.0, 100.0), (100.0, 100.0)).unwrap_err();
    assert!(e.to_string().contains("the PVI itself"), "{e}");
    let e = profile_edit::curve_length_through(-0.02, 0.02, (100.0, 100.0), (150.0, 98.0)).unwrap_err();
    assert!(e.to_string().contains("below the tangents of this sag"), "{e}");
}

#[test]
fn nearest_hand_values() {
    let pvis = vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 2.0), Pvi::new(250.0, 3.0)];
    assert_eq!(profile_edit::nearest(&pvis, 0.0), Some(0));
    assert_eq!(profile_edit::nearest(&pvis, 49.0), Some(0));
    assert_eq!(profile_edit::nearest(&pvis, 50.0), Some(0), "a tie goes to the first PVI");
    assert_eq!(profile_edit::nearest(&pvis, 51.0), Some(1));
    assert_eq!(profile_edit::nearest(&pvis, 51.0), Some(1));
    assert_eq!(profile_edit::nearest(&pvis, 200.0), Some(2));
    assert_eq!(profile_edit::nearest(&[], 0.0), None);
}

// --- Real data: Cad_Test through a copy ---

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (a, b) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&a, &b);
        } else {
            std::fs::copy(&a, &b).unwrap();
        }
    }
}

/// The plan point a distance `s` along the sampled chords.
fn point_at(chords: &[(f64, Point)], s: f64) -> Point {
    let w = chords.windows(2).find(|w| w[0].0 - 1e-9 <= s && s <= w[1].0 + 1e-9).unwrap_or_else(|| panic!("station {s} outside the chords"));
    let k = if w[1].0 > w[0].0 { (s - w[0].0) / (w[1].0 - w[0].0) } else { 0.0 };
    Point::new(w[0].1.n + (w[1].1.n - w[0].1.n) * k, w[0].1.e + (w[1].1.e - w[0].1.e) * k)
}

#[test]
fn real_alignment_and_surface_give_a_finite_profile() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align/11th Avenue.json").is_file() || !src.join("surface/_Existing Ground.json").is_file() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("profiles-hunt-real");
    let copy = root.path().join("Cad_Test");
    copy_dir(&src, &copy);
    let p = civil_engine::project::Project::new("Cad_Test", &copy);
    let a = Alignment::new(&p.alignment("11th Avenue").unwrap()).unwrap();
    let eg = p.surfaces().into_iter().find(|s| s.name == "_Existing Ground").unwrap();

    let runs = sample_alignment(&a, &eg.tin, 0.0).unwrap();
    let data = ProfileData::from_runs("Hunt EG", "11th Avenue", Source::Surface { surface: eg.name.clone(), offset: 0.0 }, &runs).unwrap();
    assert!(data.pvis.len() > 40, "{} PVIs", data.pvis.len());
    let idx = TinIndex::new(&eg.tin);
    let chords = a.chords(0.0, 1.0).unwrap();
    for w in data.pvis.windows(2) {
        assert!(w[1].station > w[0].station, "stations ascend: {} then {}", w[0].station, w[1].station);
    }
    for q in &data.pvis {
        assert!(q.station.is_finite() && q.elevation.is_finite(), "{q:?}");
        let want = idx.elevation_at(point_at(&chords, q.station)).expect("a sampled point is on the surface");
        assert!((q.elevation - want).abs() < 1e-6, "station {}: {} vs {want}", q.station, q.elevation);
    }
    for g in &data.gaps {
        assert!(g[0].is_finite() && g[1].is_finite() && g[1] > g[0], "gap {g:?}");
    }
    let prof = data.profile().unwrap();
    for s in [prof.start(), (prof.start() + prof.end()) / 2.0, prof.end()] {
        let z = prof.elevation_at(s).expect("an elevation at both ends and the middle");
        assert!(z.is_finite(), "at {s}: {z}");
    }
    for run in prof.polylines(1.0) {
        assert!(run.len() >= 2);
        assert!(run.iter().all(|&(s, z)| s.is_finite() && z.is_finite()), "{run:?}");
    }
    // The original is untouched: the copy is read only.
    assert!(!src.join("profile/11th Avenue/Hunt EG.json").exists());
}
