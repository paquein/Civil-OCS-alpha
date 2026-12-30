// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 52 (#2590): LandXML at real-world coordinates. An alignment with
//! spirals, a profile, points and a TIN written at E 500000, N 5000000,
//! Z 1500 and read back must come out digit for digit (1 mm at worst), and
//! the same data written at the origin must read the same shape.

use civil_engine::alignment::build::{from_pis, same_geometry, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use civil_landxml::write::{write_all, Extras, Stamp};

const SHIFT_N: f64 = 5_000_000.0;
const SHIFT_E: f64 = 500_000.0;
const SHIFT_Z: f64 = 1_500.0;

fn stamp() -> Stamp {
    Stamp { date: "2026-11-05".into(), time: "12:00:00".into() }
}

fn alignment(d: (f64, f64)) -> Alignment {
    let p = |n: f64, e: f64, r: Option<f64>, s: f64| {
        let mut pi = Pi::new(Point::new(n + d.0, e + d.1), r);
        pi.spiral_in = s;
        pi.spiral_out = s;
        pi
    };
    let pis = [p(0.0, 0.0, None, 0.0), p(150.0, 40.0, Some(120.0), 40.0), p(260.0, 220.0, Some(180.0), 50.0), p(250.0, 400.0, Some(100.0), 30.0), p(150.0, 470.0, None, 0.0)];
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

fn profile(z: f64) -> ProfileData {
    ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1000.0, 101.37 + z), Pvi::new(1300.0, 108.11 + z), Pvi::new(1700.0, 104.9 + z)], gaps: vec![], offset_of: None, superimposed_of: None }
}

fn surface(d: (f64, f64, f64)) -> SurfaceData {
    SurfaceData {
        name: "EG".into(),
        desc: None,
        definition: Definition::Tin,
        style: Default::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: Tin {
            vertices: vec![[0.123, 0.456, 10.789], [0.321, 10.654, 10.123], [10.987, 0.012, 20.5], [10.5, 10.25, 20.75], [5.55, 5.45, 15.05]].into_iter().map(|v: [f64; 3]| [v[0] + d.0, v[1] + d.1, v[2] + d.2]).collect(),
            triangles: vec![[0, 1, 2], [1, 3, 2], [2, 4, 3]],
        },
    }
}

fn store(d: (f64, f64, f64)) -> PointStore {
    let mut s = PointStore::default();
    let pts: Vec<CogoPoint> = (1..=5u32).map(|k| CogoPoint { number: k, name: None, northing: 100.123 * k as f64 + d.0, easting: 55.987 * k as f64 + d.1, elevation: Some(12.345 * k as f64 + d.2), desc: "EP".into(), layer: None }).collect();
    s.add(pts, Some("Topo"));
    s
}

fn xml_of(d: (f64, f64, f64)) -> String {
    let a = alignment((d.0, d.1));
    let (prof, surf, pts) = ([profile(d.2)], [surface(d)], store(d));
    write_all("Hunt", std::slice::from_ref(&a), &Extras { points: Some(&pts), profiles: &prof, surfaces: &surf, coord_system: None }, &stamp())
}

#[test]
fn landxml_round_trips_at_real_world_coordinates() {
    let far = (SHIFT_N, SHIFT_E, SHIFT_Z);
    let (near_x, far_x) = (civil_landxml::parse(&xml_of((0.0, 0.0, 0.0))).unwrap(), civil_landxml::parse(&xml_of(far)).unwrap());
    assert!(near_x.warnings.is_empty() && far_x.warnings.is_empty(), "{:?} {:?}", near_x.warnings, far_x.warnings);
    // Alignment: the shifted file reads back as the alignment written.
    let (written, read) = (alignment((SHIFT_N, SHIFT_E)), Alignment::new(&far_x.alignments[0]).unwrap());
    assert!(same_geometry(&written, &read, 1e-6), "alignment geometry changed through LandXML");
    assert!((written.length - read.length).abs() < 1e-6);
    // And it is the same alignment as the near one, moved.
    let near = Alignment::new(&near_x.alignments[0]).unwrap();
    assert!((near.length - read.length).abs() < 1e-3, "{} {}", near.length, read.length);
    for k in 0..=40 {
        let s = 1000.0 + near.length * k as f64 / 40.0;
        let (p, q) = (near.point_at_station(s).unwrap(), read.point_at_station(s).unwrap());
        assert!((q.n - SHIFT_N - p.n).abs() < 1e-3 && (q.e - SHIFT_E - p.e).abs() < 1e-3, "station {s}: {p:?} {q:?}");
    }
    // Profile.
    let (pn, pf) = (&near_x.profiles[0], &far_x.profiles[0]);
    for (a, b) in pn.pvis.iter().zip(&pf.pvis) {
        assert!((a.station - b.station).abs() < 1e-6 && (a.elevation - (b.elevation - SHIFT_Z)).abs() < 1e-6, "{a:?} {b:?}");
    }
    // Points.
    assert_eq!(near_x.points.len(), far_x.points.len());
    for (a, b) in near_x.points.iter().zip(&far_x.points) {
        assert!((a.northing - (b.northing - SHIFT_N)).abs() < 1e-6 && (a.easting - (b.easting - SHIFT_E)).abs() < 1e-6 && (a.elevation.unwrap() - (b.elevation.unwrap() - SHIFT_Z)).abs() < 1e-6, "{a:?} {b:?}");
    }
    // Surface: exactly the numbers written.
    let want = surface(far);
    assert_eq!(far_x.surfaces[0].tin.vertices, want.tin.vertices);
    assert_eq!(far_x.surfaces[0].tin.triangles, want.tin.triangles);
}
