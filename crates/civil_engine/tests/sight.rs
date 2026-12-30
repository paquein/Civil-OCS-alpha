// SPDX-License-Identifier: GPL-3.0-or-later
//! Sight distance (W28/WP11; Road has none): crest curves against AASHTO's
//! stopping-sight formula, and terrain along the straight plan line.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::profile::{Profile, Pvi, VCurve};
use civil_engine::sight::{sight_distances, SightDirection, SightOptions};
use civil_engine::surface::{Tin, DEFAULT_MAX_ANGLE, DEFAULT_MAX_LENGTH};
use civil_engine::Point;

fn al(pis: &[(f64, f64, Option<f64>)]) -> Alignment {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e, r)| Pi::new(Point::new(n, e), r)).collect();
    Alignment::new(&AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

/// A straight alignment due north from the origin, `len` metres long.
fn straight(len: f64) -> Alignment {
    al(&[(0.0, 0.0, None), (len, 0.0, None)])
}

/// A profile of PVIs, each with an optional curve length centred on it.
fn prof(pvis: &[(f64, f64, Option<f64>)]) -> Profile {
    let list: Vec<Pvi> = pvis
        .iter()
        .map(|&(s, z, l)| {
            let mut p = Pvi::new(s, z);
            p.curve = l.map(|l| VCurve::Parabola { length: Some(l), k: None });
            p
        })
        .collect();
    Profile::new(&list).unwrap()
}

/// AASHTO's stopping-sight distance on a crest whose S is on the curve:
/// S = sqrt(100 · L · (√(2h₁) + √(2h₂))² / A).
fn aashto_crest(len: f64, grade_change: f64) -> f64 {
    (100.0 * len * ((2.0f64 * 1.08).sqrt() + (2.0f64 * 0.60).sqrt()).powi(2) / grade_change).sqrt()
}

#[test]
fn crest_curve_matches_the_aashto_stopping_sight_formula() {
    // Grades +4 % and −4 % (A = 8), curve 0 to 200. S = 128.257 m, and it is
    // shorter than the curve, so the formula applies as it is. The 1 m grid
    // gives 128.
    let a = straight(400.0);
    let p = prof(&[(0.0, 0.0, None), (100.0, 4.0, Some(200.0)), (400.0, -8.0, None)]);
    let want = aashto_crest(200.0, 8.0);
    assert!((want - 128.257).abs() < 0.01, "{want}");
    let rows = sight_distances(&a, &p, None, &SightOptions::default()).unwrap();
    let at = |s: f64| rows.iter().find(|r| (r.station - s).abs() < 1e-9).unwrap().distance.unwrap();
    assert_eq!(at(0.0), 128.0);
    // The formula and the grid agree to within one grid step.
    assert!((at(0.0) - want).abs() < 1.0);
    // Looking back from the curve's end is the same crest, eye and object
    // heights swapped, and the formula is symmetric in them: also 128.
    let back = sight_distances(&a, &p, None, &SightOptions { dir: SightDirection::Back, ..Default::default() }).unwrap();
    assert_eq!(back.iter().find(|r| (r.station - 200.0).abs() < 1e-9).unwrap().distance, Some(128.0));
}

#[test]
fn a_second_crest_matches_the_formula() {
    // Grades +2 % and −2 % (A = 4), curve 0 to 200: S = 181.38 m, still
    // shorter than the curve. Grid: 181.
    let a = straight(600.0);
    let p = prof(&[(0.0, 0.0, None), (100.0, 2.0, Some(200.0)), (500.0, -6.0, None)]);
    let want = aashto_crest(200.0, 4.0);
    assert!((want - 181.38).abs() < 0.01, "{want}");
    let rows = sight_distances(&a, &p, None, &SightOptions { dir: SightDirection::Back, ..Default::default() }).unwrap();
    let d = rows.iter().find(|r| (r.station - 200.0).abs() < 1e-9).unwrap().distance.unwrap();
    assert_eq!(d, 181.0);
    assert!((d - want).abs() < 1.0);
}

#[test]
fn from_and_to_limit_the_stations_checked() {
    let a = straight(300.0);
    let p = prof(&[(0.0, 10.0, None), (300.0, 10.0, None)]);
    let rows = sight_distances(&a, &p, None, &SightOptions { step: 25.0, from: Some(50.0), to: Some(200.0), ..Default::default() }).unwrap();
    let stations: Vec<f64> = rows.iter().map(|r| r.station).collect();
    assert_eq!(stations, [50.0, 75.0, 100.0, 125.0, 150.0, 175.0, 200.0]);
    assert_eq!(rows[0].distance, Some(250.0));
    assert_eq!(rows.last().unwrap().distance, Some(100.0));
}

#[test]
fn a_dip_hidden_behind_a_crest_ends_the_visible_distance() {
    // A sharp crest at 100 (10 m), a dip at 200 (−10 m) and a hill at 400
    // (40 m): the line to the hill clears the crest (10.96 m at station
    // 100), so scanning back from the far end would report all 400 m. But
    // the road in the dip is hidden behind the crest, and the distance is
    // the continuous road in view: the object at 102 clears the crest by
    // 0.02 m, and the one at 103 is 0.26 m under it.
    let a = straight(400.0);
    let p = prof(&[(0.0, 0.0, None), (100.0, 10.0, None), (200.0, -10.0, None), (400.0, 40.0, None)]);
    let rows = sight_distances(&a, &p, None, &SightOptions::default()).unwrap();
    let row = rows.iter().find(|r| (r.station - 0.0).abs() < 1e-9).unwrap();
    assert_eq!(row.distance, Some(102.0));
    assert!(!row.to_end);
}

#[test]
fn distances_that_reach_the_end_are_flagged() {
    // A flat road: nothing blocks, so every distance runs to the end of the
    // alignment and profile, including the zero at the last station.
    let a = straight(300.0);
    let p = prof(&[(0.0, 10.0, None), (300.0, 10.0, None)]);
    let rows = sight_distances(&a, &p, None, &SightOptions { step: 100.0, ..Default::default() }).unwrap();
    assert_eq!(
        rows.iter().map(|r| (r.distance, r.to_end)).collect::<Vec<_>>(),
        [(Some(300.0), true), (Some(200.0), true), (Some(100.0), true), (Some(0.0), true)]
    );
    // A profile shorter than the alignment bounds the scan too.
    let p = prof(&[(0.0, 10.0, None), (200.0, 10.0, None)]);
    let rows = sight_distances(&a, &p, None, &SightOptions { step: 100.0, ..Default::default() }).unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.to_end), "{rows:?}");
    assert_eq!(rows[0].distance, Some(200.0));
}

/// A ridge across the road: flat at 0, up to 15 m at northing 150 (rising
/// from 140 and back down by 160), over northings −100 to 300 and eastings
/// −100 to 100.
fn ridge() -> Tin {
    let rows = [(-100.0, 0.0), (140.0, 0.0), (150.0, 15.0), (160.0, 0.0), (300.0, 0.0)];
    let mut vertices = Vec::new();
    for (n, z) in rows {
        vertices.push([n, -100.0, z]);
        vertices.push([n, 100.0, z]);
    }
    let mut triangles = Vec::new();
    for r in 0..4u32 {
        let (a, b) = (r * 2, (r + 1) * 2);
        triangles.extend([[a, a + 1, b + 1], [a, b + 1, b]]);
    }
    Tin { vertices, triangles }
}

#[test]
fn a_ridge_above_the_eye_shortens_the_sight_distance() {
    // Eye 1.08 over a flat profile at 10 and the ridge rising from 140:
    // from station 0 the last clear object is at 148 (the sample at 148 is
    // on the 12 m slope, above the 10.60 m line; at 147 it is 10.5 m, just
    // under the 10.60 m line). From station 20 the ridge is 20 m nearer, so
    // 128; from 200 it is behind and the whole 200 m ahead is clear.
    let a = straight(400.0);
    let p = prof(&[(0.0, 10.0, None), (400.0, 10.0, None)]);
    let rows = sight_distances(&a, &p, Some(&ridge()), &SightOptions::default()).unwrap();
    let at = |s: f64| rows.iter().find(|r| (r.station - s).abs() < 1e-9).unwrap().distance.unwrap();
    assert_eq!(at(0.0), 148.0);
    assert_eq!(at(20.0), 128.0);
    assert_eq!(at(200.0), 200.0);
    // The near stations stop at the ridge; 200 sees to the data's end.
    assert!(!rows.iter().find(|r| (r.station - 0.0).abs() < 1e-9).unwrap().to_end);
    assert!(!rows.iter().find(|r| (r.station - 20.0).abs() < 1e-9).unwrap().to_end);
    assert!(rows.iter().find(|r| (r.station - 200.0).abs() < 1e-9).unwrap().to_end);
    // Without the surface every station sees to the end.
    let flat = sight_distances(&a, &p, None, &SightOptions::default()).unwrap();
    assert_eq!(flat.iter().find(|r| (r.station - 0.0).abs() < 1e-9).unwrap().distance, Some(400.0));
}

/// Flat at 0 with a 15 m peak at (50, 70).
fn peak() -> Tin {
    let pts = vec![
        (Point::new(-100.0, -100.0), 0.0),
        (Point::new(-100.0, 200.0), 0.0),
        (Point::new(200.0, -100.0), 0.0),
        (Point::new(200.0, 200.0), 0.0),
        (Point::new(50.0, 70.0), 15.0),
    ];
    Tin::build(&pts, &[], DEFAULT_MAX_LENGTH, DEFAULT_MAX_ANGLE).unwrap().0
}

#[test]
fn a_surface_off_the_line_does_not_block_a_straight_alignment() {
    // The peak sits beside a straight road: the sight line is the road, so
    // it never matters.
    let a = straight(160.0);
    let p = prof(&[(0.0, 10.0, None), (160.0, 10.0, None)]);
    let rows = sight_distances(&a, &p, Some(&peak()), &SightOptions::default()).unwrap();
    assert_eq!(rows.iter().find(|r| (r.station - 40.0).abs() < 1e-9).unwrap().distance, Some(120.0));
}

#[test]
fn on_a_horizontal_curve_the_straight_plan_line_is_sampled() {
    // Legs east then north through PI (0, 100) with R 20: the curve runs
    // from (0, 80) to (20, 100), and the alignment ends at (100, 100).
    // Station 40 is (0, 40); the object at the alignment's end is
    // (100, 100), and the straight line between them passes through
    // (50, 70), where a 15 m peak sits above the 10 m road. The profile
    // alone sees the whole 151.4 m; the terrain cuts the sight line.
    let a = al(&[(0.0, 0.0, None), (0.0, 100.0, Some(20.0)), (100.0, 100.0, None)]);
    let p = prof(&[(0.0, 10.0, None), (a.length, 10.0, None)]);
    let rows = sight_distances(&a, &p, None, &SightOptions::default()).unwrap();
    let row = rows.iter().find(|r| (r.station - 40.0).abs() < 1e-9).unwrap();
    let full = row.distance.unwrap();
    assert_eq!(full, 151.0);
    // The alignment ends at 151.416 m from station 40: the 1 m grid stops
    // one step short, and the row is marked as running to the end.
    assert!(row.to_end);
    let rows = sight_distances(&a, &p, Some(&peak()), &SightOptions::default()).unwrap();
    let blocked = rows.iter().find(|r| (r.station - 40.0).abs() < 1e-9).unwrap().distance.unwrap();
    assert!(blocked < full, "{blocked} vs {full}");
}
