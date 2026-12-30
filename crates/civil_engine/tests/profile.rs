// SPDX-License-Identifier: LGPL-2.1-or-later
//! Profiles against Road's geometry/profile code.

use civil_engine::profile::{Profile, Pvi, VCurve};
use serde_json::Value;

fn pvis(v: &Value) -> Vec<Pvi> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|d| {
            let (s, z) = (d["pvi"]["station"].as_f64().unwrap(), d["pvi"]["elevation"].as_f64().unwrap());
            let curve = match d["type"].as_str() {
                Some("ParaCurve") => Some(VCurve::Parabola { length: d["length"].as_f64(), k: d["kValue"].as_f64() }),
                Some("CircCurve") => Some(VCurve::Circular { length: d["length"].as_f64(), radius: d["radius"].as_f64() }),
                _ => None,
            };
            Pvi { station: s, elevation: z, curve }
        })
        .collect()
}

#[test]
fn matches_road() {
    let path = format!("{}/tests/golden/profile.json", env!("CARGO_MANIFEST_DIR"));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    for (name, case) in g.as_object().unwrap() {
        let p = Profile::new(&pvis(&case["pvis"])).unwrap();
        let ranges: Vec<(f64, f64)> = p.elements.iter().map(|e| e.range()).collect();
        let want: Vec<(f64, f64)> = case["elements"].as_array().unwrap().iter().map(|r| (r[0].as_f64().unwrap(), r[1].as_f64().unwrap())).collect();
        assert_eq!(ranges.len(), want.len(), "{name}");
        for (a, b) in ranges.iter().zip(&want) {
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{name}: {a:?} vs {b:?}");
        }
        for s in case["samples"].as_array().unwrap() {
            let (sta, z, g) = (s[0].as_f64().unwrap(), s[1].as_f64().unwrap(), s[2].as_f64().unwrap());
            let (gz, gg) = (p.elevation_at(sta).unwrap(), p.grade_at(sta).unwrap());
            assert!((gz - z).abs() < 1e-6, "{name} {sta}: z {gz} vs {z}");
            assert!((gg - g).abs() < 1e-9, "{name} {sta}: g {gg} vs {g}");
        }
    }
}

#[test]
fn unsymmetric_parabola_is_continuous() {
    let p = Profile::new(&[
        Pvi::new(0.0, 100.0),
        Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Unsymmetric { length_in: 60.0, length_out: 140.0 }) },
        Pvi::new(500.0, 98.0),
    ])
    .unwrap();
    let (g1, g2) = (0.02, -0.02);
    // Tangent at both ends, continuous and smooth at the PVI.
    let z = |s: f64| p.elevation_at(s).unwrap();
    let g = |s: f64| p.grade_at(s).unwrap();
    assert!((z(140.0) - (100.0 + 140.0 * g1)).abs() < 1e-9 && (g(140.0) - g1).abs() < 1e-9);
    assert!((z(340.0) - (104.0 + 140.0 * g2)).abs() < 1e-9 && (g(340.0) - g2).abs() < 1e-9);
    let (l, r) = (z(200.0 - 1e-7), z(200.0 + 1e-7));
    assert!((l - r).abs() < 1e-6);
    assert!((g(200.0 - 1e-7) - g(200.0 + 1e-7)).abs() < 1e-6);
    // Mid-ordinate e = Lin·Lout·Δg / 2L below the PVI.
    let e = 60.0 * 140.0 * (g2 - g1) / (2.0 * 200.0);
    assert!((z(200.0) - (104.0 + e)).abs() < 1e-9);
}

#[test]
fn errors() {
    assert!(Profile::new(&[Pvi::new(0.0, 1.0)]).is_err());
    assert!(Profile::new(&[Pvi::new(0.0, 1.0), Pvi::new(0.0, 2.0)]).is_err());
    let long = Some(VCurve::Parabola { length: Some(300.0), k: None });
    assert!(Profile::new(&[Pvi::new(0.0, 1.0), Pvi { station: 100.0, elevation: 3.0, curve: long }, Pvi::new(200.0, 1.0)]).is_err());
    let p = Profile::new(&[Pvi::new(10.0, 1.0), Pvi::new(20.0, 2.0)]).unwrap();
    assert!(p.elevation_at(5.0).is_none() && (p.elevation_at(15.0).unwrap() - 1.5).abs() < 1e-12);
}

#[test]
fn surface_profile_along_alignment() {
    use civil_engine::alignment::{Alignment, AlignmentData};
    use civil_engine::profile::{ProfileData, Source};
    use civil_engine::surface::{sample_alignment, Tin};
    use civil_engine::Point;
    // A tilted plane z = 100 + 0.02 N + 0.01 E on a jittered grid, 0..200 m.
    let z = |n: f64, e: f64| 100.0 + 0.02 * n + 0.01 * e;
    let mut pts = Vec::new();
    for i in 0..=20 {
        for j in 0..=20 {
            let (n, e) = (i as f64 * 10.0 + ((i * 7 + j * 3) % 5) as f64 * 0.37, j as f64 * 10.0 + ((i * 3 + j * 5) % 7) as f64 * 0.21);
            pts.push((Point::new(n, e), z(n, e)));
        }
    }
    let (tin, _) = Tin::build(&pts, &[], 500.0, 180.0).unwrap();
    // An alignment with a curve, from inside to outside the surface.
    use civil_engine::alignment::build::{from_pis, Pi};
    let pis = [Pi::new(Point::new(20.0, 20.0), None), Pi::new(Point::new(100.0, 60.0), Some(80.0)), Pi::new(Point::new(300.0, 190.0), None)];
    let data = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let runs = sample_alignment(&a, &tin, 0.0).unwrap();
    assert_eq!(runs.len(), 1, "one run: the alignment leaves the surface once");
    let r = &runs[0];
    assert!(r.len() > 30);
    assert!((r[0].0 - a.internal_start()).abs() < 1e-9);
    // Every sample lies on the plane at the alignment point of its station.
    let chords = a.chords(0.0, 1.0).unwrap();
    let at = |s: f64| {
        let k = chords.windows(2).position(|w| w[0].0 <= s && s <= w[1].0).unwrap();
        let ((s0, p), (s1, q)) = (chords[k], chords[k + 1]);
        let t = (s - s0) / (s1 - s0);
        Point::new(p.n + t * (q.n - p.n), p.e + t * (q.e - p.e))
    };
    for &(s, e) in r {
        let p = at(s);
        assert!((e - z(p.n, p.e)).abs() < 1e-9, "{s}: {e} vs {}", z(p.n, p.e));
    }
    // Ends at the surface edge (N or E ≈ 200).
    let last = at(r[r.len() - 1].0);
    assert!(last.n > 195.0 || last.e > 195.0, "{last:?}");
    // Offset to the right also lands on the plane.
    let right = sample_alignment(&a, &tin, 5.0).unwrap();
    assert!(!right.is_empty() && right[0].len() > 10);
    let d = ProfileData::from_runs("EG", "A", Source::Surface { surface: "EG".into(), offset: 0.0 }, &runs).unwrap();
    let p = d.profile().unwrap();
    assert!(p.elevation_at(r[5].0).is_some());
}

#[test]
fn gaps_split_profiles() {
    use civil_engine::profile::{ProfileData, Source};
    let runs = vec![vec![(0.0, 1.0), (10.0, 2.0)], vec![(20.0, 3.0), (30.0, 3.0)]];
    let d = ProfileData::from_runs("EG", "A", Source::Surface { surface: "S".into(), offset: 0.0 }, &runs).unwrap();
    assert_eq!(d.gaps, vec![[10.0, 20.0]]);
    let p = d.profile().unwrap();
    assert!(p.elevation_at(15.0).is_none());
    assert_eq!(p.elevation_at(10.0), Some(2.0));
    assert_eq!(p.polylines(1.0), vec![vec![(0.0, 1.0), (10.0, 2.0)], vec![(20.0, 3.0), (30.0, 3.0)]]);
}

#[test]
fn pvi_report_curves() {
    use civil_engine::profile::pvi_report;
    // Crest: +3 % to -2 %, 100 m: K = 20, high point 60 m after the BVC.
    let pvis = [
        Pvi::new(0.0, 100.0),
        Pvi { station: 200.0, elevation: 106.0, curve: Some(VCurve::Parabola { length: Some(100.0), k: None }) },
        Pvi { station: 400.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: None, k: Some(30.0) }) },
        Pvi::new(600.0, 108.0),
    ];
    let r = pvi_report(&pvis).unwrap();
    assert_eq!(r.len(), 4);
    assert!(r[0].grade_in.is_none() && r[3].grade_out.is_none() && r[0].curve.is_none());
    let c = r[1].curve.as_ref().unwrap();
    assert!((c.k - 20.0).abs() < 1e-9 && (c.length - 100.0).abs() < 1e-9);
    assert!((c.bvc.0 - 150.0).abs() < 1e-9 && (c.bvc.1 - 104.5).abs() < 1e-9);
    assert!((c.evc.0 - 250.0).abs() < 1e-9 && (c.evc.1 - 105.0).abs() < 1e-9);
    let (hs, hz) = c.high_low.unwrap();
    assert!((hs - 210.0).abs() < 1e-9 && (hz - (104.5 + 0.03 * 60.0 - 0.05 * 3600.0 / 200.0)).abs() < 1e-9);
    // Sag by K = 30: -2 % to +3 % → 150 m, low point 60 m in.
    let c = r[2].curve.as_ref().unwrap();
    assert!((c.length - 150.0).abs() < 1e-9 && (c.k - 30.0).abs() < 1e-9);
    assert!((c.high_low.unwrap().0 - (325.0 + 60.0)).abs() < 1e-9);
    // Unsymmetric: the zero-grade point has zero grade on the profile.
    let u = [Pvi::new(0.0, 100.0), Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Unsymmetric { length_in: 60.0, length_out: 140.0 }) }, Pvi::new(500.0, 98.0)];
    let (s, _) = pvi_report(&u).unwrap()[1].curve.as_ref().unwrap().high_low.unwrap();
    assert!(Profile::new(&u).unwrap().grade_at(s).unwrap().abs() < 1e-9);
}

#[test]
fn end_grade_extends_one_millimetre() {
    use civil_engine::profile::{Profile, Pvi};
    // 2% up from 0+000 to 0+409.6260, then a curve-free 1% down to 0+800.
    let p = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(409.626, 108.19252), Pvi::new(800.0, 104.28878)]).unwrap();
    let near = |a: Option<f64>, b: f64| assert!(a.is_some_and(|a| (a - b).abs() < 1e-9), "{a:?} != {b}");
    // 0.3 mm past the end: the last grade (−1%) carries on.
    near(p.elevation_at(800.0003), 104.28878 - 0.01 * 0.0003);
    near(p.grade_at(800.0003), -0.01);
    // 0.3 mm before the start: the first grade (+2%) backwards.
    near(p.elevation_at(-0.0003), 100.0 - 0.02 * 0.0003);
    // 2 mm out is still nothing.
    assert!(p.elevation_at(800.002).is_none() && p.elevation_at(-0.002).is_none());
    // Inside, unchanged.
    near(p.elevation_at(800.0), 104.28878);
}

/// A vertical curve a billion kilometres long asked for 1e12 stroke pieces
/// (a Vec of 16 TB). It gets the capped number.
#[test]
fn polylines_of_a_huge_vertical_curve_are_capped() {
    let mut mid = Pvi::new(1e12, 10.0);
    mid.curve = Some(VCurve::Parabola { length: Some(1e12), k: None });
    let p = Profile::new(&[Pvi::new(0.0, 0.0), mid, Pvi::new(2e12, 0.0)]).unwrap();
    let runs = p.polylines(1.0);
    let points: usize = runs.iter().map(Vec::len).sum();
    assert!(points as f64 <= 2.0 * civil_engine::alignment::MAX_STROKE_PIECES + 10.0, "{points}");
    assert!(points > 1000);
}
