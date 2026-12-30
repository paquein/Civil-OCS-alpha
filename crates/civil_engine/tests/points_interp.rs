// SPDX-License-Identifier: GPL-3.0-or-later
//! Points by interpolation and slope (RD_POINTINTERP, RD_POINTSLOPE).
//! No Road equivalent; expected values by hand.

use civil_engine::points::{interpolate, parse_slope, slope_points, CogoPoint, Spacing};

fn pt(number: u32, n: f64, e: f64, z: Option<f64>) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: String::new(), layer: None }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// 1 at (0, 0) z 10, 2 at (0, 100) (due east) z 20.
fn pair() -> (CogoPoint, CogoPoint) {
    (pt(1, 0.0, 0.0, Some(10.0)), pt(2, 0.0, 100.0, Some(20.0)))
}

#[test]
fn count_evenly_spaced_ends_excluded() {
    let (a, b) = pair();
    let out = interpolate(&a, &b, Spacing::Count(4), 0.0).unwrap();
    let e: Vec<f64> = out.iter().map(|(p, _)| p.e).collect();
    assert_eq!(e.len(), 4);
    for (got, want) in e.iter().zip([20.0, 40.0, 60.0, 80.0]) {
        assert!(near(*got, want), "{e:?}");
    }
    assert!(out.iter().all(|(p, _)| near(p.n, 0.0)));
    assert!(interpolate(&a, &b, Spacing::Count(0), 0.0).is_err());
}

#[test]
fn every_short_last_gap_and_no_point_on_the_end() {
    let (a, b) = pair();
    // 30 m: 30, 60, 90 (last gap 10 m).
    let e: Vec<f64> = interpolate(&a, &b, Spacing::Every(30.0), 0.0).unwrap().iter().map(|(p, _)| p.e).collect();
    assert_eq!(e, vec![30.0, 60.0, 90.0]);
    // 25 m divides exactly: 25, 50, 75, not 100 (that's point 2).
    let e: Vec<f64> = interpolate(&a, &b, Spacing::Every(25.0), 0.0).unwrap().iter().map(|(p, _)| p.e).collect();
    assert_eq!(e, vec![25.0, 50.0, 75.0]);
    // Longer than the line: nothing between.
    assert!(interpolate(&a, &b, Spacing::Every(150.0), 0.0).unwrap().is_empty());
    assert!(interpolate(&a, &b, Spacing::Every(0.0), 0.0).is_err());
}

#[test]
fn linear_z_and_none_when_either_has_none() {
    let (a, b) = pair();
    let out = interpolate(&a, &b, Spacing::Every(25.0), 0.0).unwrap();
    let z: Vec<f64> = out.iter().map(|(_, z)| z.unwrap()).collect();
    for (got, want) in z.iter().zip([12.5, 15.0, 17.5]) {
        assert!(near(*got, want), "{z:?}");
    }
    let b_flat = pt(2, 0.0, 100.0, None);
    assert!(interpolate(&a, &b_flat, Spacing::Count(2), 0.0).unwrap().iter().all(|(_, z)| z.is_none()));
    assert!(interpolate(&b_flat, &a, Spacing::Count(2), 0.0).unwrap().iter().all(|(_, z)| z.is_none()));
}

#[test]
fn offset_right_is_positive() {
    // Heading east, right is south (n −).
    let (a, b) = pair();
    let out = interpolate(&a, &b, Spacing::Count(1), 5.0).unwrap();
    assert!(near(out[0].0.n, -5.0) && near(out[0].0.e, 50.0));
    let out = interpolate(&a, &b, Spacing::Count(1), -5.0).unwrap();
    assert!(near(out[0].0.n, 5.0));
    // Heading north, right is east.
    let c = pt(3, 100.0, 0.0, Some(0.0));
    let out = interpolate(&a, &c, Spacing::Count(1), 2.0).unwrap();
    assert!(near(out[0].0.n, 50.0) && near(out[0].0.e, 2.0));
    // Offset doesn't change z.
    assert!(near(out[0].1.unwrap(), 5.0));
}

#[test]
fn same_spot_refused() {
    let a = pt(1, 5.0, 5.0, Some(1.0));
    let b = pt(2, 5.0, 5.0, Some(2.0));
    assert!(interpolate(&a, &b, Spacing::Count(1), 0.0).is_err());
}

#[test]
fn slope_percent_and_hv() {
    assert!(near(parse_slope("2").unwrap(), 0.02));
    assert!(near(parse_slope("2%").unwrap(), 0.02));
    assert!(near(parse_slope("-2.5%").unwrap(), -0.025));
    assert!(near(parse_slope("3:1").unwrap(), 1.0 / 3.0));
    assert!(near(parse_slope("-4:1").unwrap(), -0.25));
    assert!(near(parse_slope("+1:2").unwrap(), 2.0));
    for bad in ["", "x", "0:1", "3:", "2%%", "--2", "3:-1"] {
        assert!(parse_slope(bad).is_err(), "{bad}");
    }
}

#[test]
fn slope_points_along_azimuth() {
    let s = pt(7, 100.0, 200.0, Some(50.0));
    // Due east (90°), 40 m at −2 %: one point at the end.
    let out = slope_points(&s, 90f64.to_radians(), 40.0, -0.02, None).unwrap();
    assert_eq!(out.len(), 1);
    let (p, z) = out[0];
    assert!(near(p.n, 100.0) && near(p.e, 240.0) && near(z, 49.2), "{out:?}");
    // North-east, every 15 m over 40: 15, 30, 40; 3:1 up.
    let out = slope_points(&s, 45f64.to_radians(), 40.0, 1.0 / 3.0, Some(15.0)).unwrap();
    let d: Vec<f64> = out.iter().map(|(p, _)| (p.n - 100.0).hypot(p.e - 200.0)).collect();
    for (got, want) in d.iter().zip([15.0, 30.0, 40.0]) {
        assert!(near(*got, want), "{d:?}");
    }
    assert!(near(out[0].0.n - 100.0, out[0].0.e - 200.0));
    assert!(near(out[2].1, 50.0 + 40.0 / 3.0));
}

#[test]
fn slope_refusals() {
    let flat = pt(9, 0.0, 0.0, None);
    let err = slope_points(&flat, 0.0, 10.0, 0.02, None).unwrap_err();
    assert!(err.to_string().contains("no elevation"), "{err}");
    let s = pt(1, 0.0, 0.0, Some(1.0));
    assert!(slope_points(&s, 0.0, 0.0, 0.02, None).is_err());
    assert!(slope_points(&s, 0.0, 10.0, 0.02, Some(-1.0)).is_err());
}
