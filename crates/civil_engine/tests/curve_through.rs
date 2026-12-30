// SPDX-License-Identifier: GPL-3.0-or-later
//! Free vertical curve through a point. Road has no such tool: the solved
//! length is checked by hand values and by building the curve with
//! `Profile` (whose elevations match Road's, tests/profile.rs) and reading
//! the elevation back at the point.

use civil_engine::profile::{Profile, Pvi, VCurve};
use civil_engine::profile_edit::curve_length_through;

/// 1000:100, PVI 1150:z, 1300:z2; the grades in and out of the PVI.
fn three(z: f64, z2: f64) -> (Vec<Pvi>, f64, f64) {
    let pvis = vec![Pvi::new(1000.0, 100.0), Pvi::new(1150.0, z), Pvi::new(1300.0, z2)];
    (pvis, (z - 100.0) / 150.0, (z2 - z) / 150.0)
}

fn through(pvis: &[Pvi], curve: VCurve, pt: (f64, f64)) -> f64 {
    let mut pv = pvis.to_vec();
    pv[1].curve = Some(curve);
    let p = Profile::new(&pv).unwrap();
    p.elevation_at(pt.0).unwrap()
}

#[test]
fn crest_point_at_the_pvi_station() {
    // +3 % / −2 %: A = −0.05; 0.25 m under the PVI is the external of
    // L = 8E/|A| = 40 m.
    let (pvis, g1, g2) = three(104.5, 101.5);
    let l = curve_length_through(g1, g2, (1150.0, 104.5), (1150.0, 104.25)).unwrap();
    assert!((l - 40.0).abs() < 1e-9, "{l}");
    assert!((through(&pvis, VCurve::Parabola { length: Some(l), k: None }, (1150.0, 104.25)) - 104.25).abs() < 1e-9);
}

#[test]
fn crest_and_sag_either_side() {
    for (z, z2) in [(104.5, 101.5), (97.0, 101.5)] {
        let (pvis, g1, g2) = three(z, z2);
        for d in [-30.0, -5.0, 12.0, 40.0] {
            // A point 0.3 m inside the curve's side of the near tangent.
            let s = 1150.0 + d;
            let tangent = z + if d < 0.0 { g1 } else { g2 } * d;
            let pt = (s, tangent + 0.3 * (g2 - g1).signum());
            let l = curve_length_through(g1, g2, (1150.0, z), pt).unwrap();
            assert!(l / 2.0 >= d.abs(), "inside BVC..EVC: L {l}, d {d}");
            let got = through(&pvis, VCurve::Parabola { length: Some(l), k: None }, pt);
            assert!((got - pt.1).abs() < 1e-9, "z {z} d {d}: {got} vs {}", pt.1);
        }
    }
    // On the tangent: the curve just reaches it (BVC there).
    let (_, g1, g2) = three(104.5, 101.5);
    let l = curve_length_through(g1, g2, (1150.0, 104.5), (1130.0, 104.5 - 20.0 * g1)).unwrap();
    assert!((l - 40.0).abs() < 1e-9);
}

#[test]
fn circular_takes_the_same_length() {
    let (pvis, g1, g2) = three(97.0, 101.5);
    let pt = (1140.0, 97.0 - 10.0 * g1 + 0.2);
    let l = curve_length_through(g1, g2, (1150.0, 97.0), pt).unwrap();
    assert!((through(&pvis, VCurve::Circular { length: Some(l), radius: None }, pt) - pt.1).abs() < 1e-9);
    // And by its radius.
    let r = l / (g2.atan() - g1.atan()).abs();
    assert!((through(&pvis, VCurve::Circular { length: None, radius: Some(r) }, pt) - pt.1).abs() < 1e-9);
}

#[test]
fn unreachable_points_refused() {
    let (_, g1, g2) = three(104.5, 101.5);
    // Above a crest's tangents.
    let e = curve_length_through(g1, g2, (1150.0, 104.5), (1140.0, 104.5 - 10.0 * g1 + 0.1)).unwrap_err();
    assert!(e.0.contains("above"), "{}", e.0);
    // Below a sag's.
    let (_, s1, s2) = three(97.0, 101.5);
    assert!(curve_length_through(s1, s2, (1150.0, 97.0), (1160.0, 96.0)).unwrap_err().0.contains("below"));
    // No grade change, and the PVI itself.
    assert!(curve_length_through(0.02, 0.02, (1150.0, 103.0), (1150.0, 102.9)).is_err());
    assert!(curve_length_through(g1, g2, (1150.0, 104.5), (1150.0, 104.5)).is_err());
}
