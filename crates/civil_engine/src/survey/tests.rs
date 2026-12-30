// SPDX-License-Identifier: GPL-3.0-or-later
//! Traverse tests on synthetic data: a 100 × 50 m rectangle loop with a
//! 0.10 m distance blunder (hand values for Compass, Transit, Crandall and
//! the precision), a pentagon loop with an injected 10" angle error (the
//! balance), an open traverse between control pairs with a closing
//! azimuth, trigonometric levelling with curvature and refraction,
//! sideshots, least squares, and the CSV imports.

use super::adjust::{adjust, Method};
use super::angles::*;
use super::fieldbook;
use super::reduce::{self, azimuth, curvature_refraction, reduce_obs};
use super::*;

macro_rules! close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

fn sec(s: f64) -> f64 {
    seconds(s)
}

/// A loop through `pts` (name, N, E, Z), start fixed, the start's
/// backsight given as the azimuth to the last station; angle right and
/// slope distances with zenith angles from the true positions (HI 1.5,
/// HT 1.5 so ΔZ is the ground difference).
fn loop_traverse(pts: &[(&str, f64, f64, f64)]) -> Traverse {
    let mut t = Traverse::new("Loop");
    let (s0, n0, e0, z0) = pts[0];
    t.set_control(Control { name: s0.into(), n: n0, e: e0, z: Some(z0), point: None });
    let m = pts.len();
    let last = pts[m - 1];
    t.backsight = Some(Reference::Azimuth { az: azimuth(n0, e0, last.1, last.2), name: last.0.into() });
    for i in 0..m {
        let p = pts[i];
        let b = pts[(i + m - 1) % m];
        let f = pts[(i + 1) % m];
        let az_b = azimuth(p.1, p.2, b.1, b.2);
        let az_f = azimuth(p.1, p.2, f.1, f.2);
        let hd = (f.1 - p.1).hypot(f.2 - p.2);
        let dz = f.3 - p.3;
        let mut o = Observation::new(f.0, norm(az_f - az_b), HorizKind::AngleRight);
        o.vert = Some(std::f64::consts::FRAC_PI_2 - dz.atan2(hd));
        o.dist = Some(hd.hypot(dz));
        o.ht = 1.5;
        t.setups.push(Setup { station: p.0.into(), backsight: b.0.into(), bs_reading: 0.0, hi: 1.5, observations: vec![o] });
    }
    t.close_point = Some(s0.into());
    t
}

fn rectangle() -> Traverse {
    loop_traverse(&[("A", 0.0, 0.0, 100.0), ("B", 100.0, 0.0, 101.0), ("C", 100.0, 50.0, 102.0), ("D", 0.0, 50.0, 100.5)])
}

/// The rectangle with AB measured 0.10 m long (horizontal 100.10).
fn rectangle_blunder() -> Traverse {
    let mut t = rectangle();
    let o = &mut t.setups[0].observations[0];
    o.dist = None;
    o.dist = Some(100.10);
    o.dist_kind = DistKind::Horizontal;
    o.vert = None;
    // Without a vertical angle there: no elevations.
    t
}

#[test]
fn angles_parse_and_format_in_dms_degrees_and_gon() {
    close!(packed_dms(87.3015).unwrap(), 87.0 + 30.0 / 60.0 + 15.0 / 3600.0, 1e-12);
    close!(packed_dms(359.5959).unwrap(), 359.0 + 59.0 / 60.0 + 59.0 / 3600.0, 1e-12);
    assert!(packed_dms(10.6000).is_none());
    let a = (87.0_f64 + 30.0 / 60.0 + 15.0 / 3600.0).to_radians();
    close!(parse_angle("87-30-15", AngleUnit::Gon).unwrap(), a, 1e-12);
    close!(parse_angle("87°30'15\"", AngleUnit::Dms).unwrap(), a, 1e-12);
    close!(parse_angle("87.3015", AngleUnit::Dms).unwrap(), a, 1e-12);
    close!(parse_angle("87.504166666", AngleUnit::Deg).unwrap(), a, 1e-9);
    close!(parse_angle("100", AngleUnit::Gon).unwrap(), std::f64::consts::FRAC_PI_2, 1e-12);
    close!(parse_angle("50g", AngleUnit::Dms).unwrap(), std::f64::consts::FRAC_PI_4, 1e-12);
    close!(parse_angle("-0-00-10", AngleUnit::Dms).unwrap(), -sec(10.0), 1e-15);
    close!(parse_deflection("12-30-00L", AngleUnit::Dms).unwrap(), -(12.5_f64).to_radians(), 1e-12);
    close!(parse_deflection("R12.3000", AngleUnit::Dms).unwrap(), (12.5_f64).to_radians(), 1e-12);
    assert!(parse_angle("abc", AngleUnit::Dms).is_none());
    assert_eq!(format_angle(a, AngleUnit::Dms), "87°30'15.0\"");
    assert_eq!(format_angle(std::f64::consts::FRAC_PI_2, AngleUnit::Gon), "100.00000g");
    assert_eq!(format_small(sec(-12.34), AngleUnit::Dms), "-12.3\"");
    assert_eq!(format_bearing((225.0_f64).to_radians(), AngleUnit::Dms), "S 45°00'00.0\" W");
}

#[test]
fn trigonometric_levelling_with_hi_ht_and_curvature_refraction() {
    let mut o = Observation::new("P", 0.0, HorizKind::AngleRight);
    o.dist = Some(100.0);
    o.vert = Some((88.0_f64).to_radians());
    o.ht = 1.8;
    let mut opts = Options::default();
    let (hd, dz) = reduce_obs(&o, 1.5, &opts);
    // HD = SD sin z, ΔZ = SD cos z + HI − HT.
    close!(hd.unwrap(), 100.0 * (88.0_f64).to_radians().sin(), 1e-12);
    close!(hd.unwrap(), 99.939083, 1e-6);
    close!(dz.unwrap(), 3.489950 + 1.5 - 1.8, 1e-6);
    // (1 − 0.13)·HD²/2R = 0.87 × 9987.82 / 12 742 000 = 0.000682 m.
    close!(curvature_refraction(99.939083, 0.13), 0.000682, 1e-6);
    opts.curvature = true;
    close!(reduce_obs(&o, 1.5, &opts).1.unwrap(), 3.18995 + 0.000682, 1e-5);
    // A vertical angle of +2° is the same sight.
    o.vert = Some((2.0_f64).to_radians());
    o.vert_kind = VertKind::Vertical;
    close!(reduce_obs(&o, 1.5, &Options::default()).1.unwrap(), 3.18995, 1e-5);
    // A horizontal distance with a zenith: ΔV = HD cot z.
    o.vert = Some((88.0_f64).to_radians());
    o.vert_kind = VertKind::Zenith;
    o.dist_kind = DistKind::Horizontal;
    o.dist = Some(99.939083);
    close!(reduce_obs(&o, 1.5, &Options::default()).1.unwrap(), 3.18995, 1e-5);
}

#[test]
fn an_exact_loop_closes_with_every_method() {
    let t = rectangle();
    for m in Method::ALL {
        let a = adjust(&t, m, true).unwrap();
        close!(a.angular.unwrap(), 0.0, 1e-12);
        assert_eq!(a.angles, 4);
        close!(a.linear.unwrap(), 0.0, 1e-9);
        assert_eq!(a.precision_text(), "exact");
        for (name, n, e, z) in [("B", 100.0, 0.0, 101.0), ("C", 100.0, 50.0, 102.0), ("D", 0.0, 50.0, 100.5)] {
            let s = a.station(name).unwrap();
            close!(s.n, n, 1e-7);
            close!(s.e, e, 1e-7);
            close!(s.z.unwrap(), z, 1e-7);
        }
        close!(a.f_z.unwrap(), 0.0, 1e-9);
    }
    // Least squares with no misclosure: no residuals to speak of.
    let a = adjust(&t, Method::Lsq, true).unwrap();
    assert_eq!(a.redundancy, 3);
    assert!(a.residuals.iter().all(|v| v.residual.abs() < 1e-8), "{:?}", a.residuals);
}

#[test]
fn compass_transit_and_crandall_corrections_by_hand_on_the_rectangle() {
    let t = rectangle_blunder();
    // Exterior angles of a clockwise loop: 270° each, no angular error.
    let r = reduce::reduce(&t, true).unwrap();
    close!(r.angular.unwrap(), 0.0, 1e-12);
    for c in &r.courses {
        close!(c.angle, (270.0_f64).to_radians(), 1e-12);
    }
    let a = adjust(&t, Method::Compass, true).unwrap();
    close!(a.f_n.unwrap(), 0.10, 1e-9);
    close!(a.f_e.unwrap(), 0.0, 1e-9);
    close!(a.length, 300.10, 1e-9);
    // 1 : 300.10 / 0.10 = 1:3001.
    close!(a.precision.unwrap(), 3001.0, 1e-6);
    assert_eq!(a.precision_text(), "1:3001");
    // Compass: c_lat = −0.10 × D / 300.10.
    let want = [-0.033356, -0.016661, -0.033322, -0.016661];
    for (c, w) in a.courses.iter().zip(want) {
        close!(c.c_lat, w, 1e-6);
        close!(c.c_dep, 0.0, 1e-9);
    }
    close!(a.station("B").unwrap().n, 100.10 - 0.033356, 1e-6);
    close!(a.station("C").unwrap().n, 100.10 - 0.033356 - 0.016661, 1e-6);
    close!(a.station("C").unwrap().e, 50.0, 1e-9);
    // Transit: c_lat = −0.10 × |lat| / Σ|lat| (Σ|lat| = 200.10); the
    // east–west courses get none.
    let a = adjust(&t, Method::Transit, true).unwrap();
    let want = [-0.050025, 0.0, -0.049975, 0.0];
    for (c, w) in a.courses.iter().zip(want) {
        close!(c.c_lat, w, 1e-6);
        close!(c.c_dep, 0.0, 1e-9);
    }
    close!(a.station("B").unwrap().n, 100.05, 1e-4);
    // Crandall: a = −f_N / Σlat²/D = −0.10 / 200.10; c_lat = a·lat²/D: the
    // same as Transit here, and every azimuth held.
    let a = adjust(&t, Method::Crandall, true).unwrap();
    for (c, w) in a.courses.iter().zip(want) {
        close!(c.c_lat, w, 1e-6);
        close!(norm_pm(c.adj_az - c.az), 0.0, 1e-12);
    }
    // Elevations: AB has no vertical angle, so none are carried.
    assert!(a.station("B").unwrap().z.is_none());
    assert!(a.notes.iter().any(|n| n.contains("Elevations not carried")), "{:?}", a.notes);
}

#[test]
fn crandall_holds_azimuths_on_a_skewed_loop() {
    let mut t = loop_traverse(&[("A", 1000.0, 1000.0, 50.0), ("B", 1120.0, 1035.0, 51.0), ("C", 1090.0, 1150.0, 52.0), ("D", 980.0, 1110.0, 50.5)]);
    t.setups[1].observations[0].dist = t.setups[1].observations[0].dist.map(|d| d + 0.06);
    let a = adjust(&t, Method::Crandall, true).unwrap();
    for c in &a.courses {
        close!(norm_pm(c.adj_az - c.az), 0.0, 1e-9);
    }
    let (sl, sd): (f64, f64) = (a.courses.iter().map(|c| c.c_lat).sum(), a.courses.iter().map(|c| c.c_dep).sum());
    close!(sl, -a.f_n.unwrap(), 1e-9);
    close!(sd, -a.f_e.unwrap(), 1e-9);
    // Compass and transit close it too.
    for m in [Method::Compass, Method::Transit] {
        let a = adjust(&t, m, true).unwrap();
        let s = a.station("A").unwrap();
        close!(a.stations.last().unwrap().n, s.n, 1e-9);
        let sl: f64 = a.courses.iter().map(|c| c.c_lat).sum();
        close!(sl, -a.f_n.unwrap(), 1e-9);
    }
}

#[test]
fn angular_misclosure_is_balanced_equally_per_angle() {
    let pts = [("A", 5000.0, 2000.0, 10.0), ("B", 5150.0, 2060.0, 11.0), ("C", 5180.0, 2220.0, 12.5), ("D", 5060.0, 2300.0, 11.0), ("E", 4960.0, 2170.0, 10.5)];
    let mut t = loop_traverse(&pts);
    // +10" on the angle at C.
    t.setups[2].observations[0].horiz += sec(10.0);
    let r = reduce::reduce(&t, true).unwrap();
    close!(r.angular.unwrap(), sec(10.0), 1e-12);
    assert_eq!(r.angles, 5);
    // Each angle −2": course j (from 0) moves −2"·(j + 1).
    for (j, c) in r.courses.iter().enumerate() {
        close!(c.correction, -sec(2.0) * (j + 1) as f64, 1e-12);
    }
    // After balancing every course is 2", 4", -4", -2", 0 off its true
    // azimuth (the error enters at C).
    let truth: Vec<f64> = (0..5).map(|i| azimuth(pts[i].1, pts[i].2, pts[(i + 1) % 5].1, pts[(i + 1) % 5].2)).collect();
    let off: Vec<f64> = r.courses.iter().zip(&truth).map(|(c, t)| norm_pm(c.az - t) / sec(1.0)).collect();
    for (o, w) in off.iter().zip([-2.0, -4.0, 4.0, 2.0, 0.0]) {
        close!(*o, w, 1e-6);
    }
    // Without balancing the misclosure stays in the azimuths.
    let r = reduce::reduce(&t, false).unwrap();
    assert!(!r.balanced && r.courses.iter().all(|c| c.correction == 0.0));
    let a = adjust(&t, Method::Compass, false).unwrap();
    assert!(a.linear.unwrap() > 1e-4);
    assert!(!a.balanced);
}

#[test]
fn a_course_table_loop_checks_its_angles() {
    // Hunt (FP_CEPA copy): a course table round a loop, every angle given
    // and the start's backsight as an azimuth, said "no closing azimuth"
    // and left the angular error in the linear misclosure.
    let pts = [("A", 5000.0, 2000.0, 10.0), ("B", 5150.0, 2060.0, 11.0), ("C", 5180.0, 2220.0, 12.5), ("D", 5060.0, 2300.0, 11.0), ("E", 4960.0, 2170.0, 10.5)];
    let base = loop_traverse(&pts);
    let rows: Vec<String> = base
        .setups
        .iter()
        .map(|s| {
            let o = &s.observations[0];
            let a = o.horiz.to_degrees() + if s.station == "C" { 10.0 / 3600.0 } else { 0.0 };
            format!("{},{a},{}", s.station, (o.dist.unwrap().powi(2) - (pts.iter().find(|p| p.0 == o.target).unwrap().3 - pts.iter().find(|p| p.0 == s.station).unwrap().3).powi(2)).sqrt())
        })
        .collect();
    let im = fieldbook::parse_courses(&format!("{};A", rows.join(";")), AngleUnit::Deg, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!(im.setups[0].backsight, "E");
    let mut t = base.clone();
    t.setups = im.setups;
    t.close_point = im.end.clone();
    assert!(t.is_loop());
    let r = reduce::reduce(&t, true).unwrap();
    close!(r.angular.unwrap(), sec(10.0), 1e-9);
    assert_eq!(r.angles, 5);
    // An open course table keeps no backsight name on its first row.
    let im = fieldbook::parse_courses("A,90,10;B,90,10;C", AngleUnit::Deg, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!(im.setups[0].backsight, "");
}

#[test]
fn open_traverse_between_controls_with_a_closing_azimuth() {
    // R1 —A — P1 — P2 — B — R2, A and B with backsight and closing sight.
    let p = [("R1", 900.0, 1000.0), ("A", 1000.0, 1000.0), ("P1", 1080.0, 1090.0), ("P2", 1100.0, 1200.0), ("B", 1050.0, 1300.0), ("R2", 1050.0, 1400.0)];
    let mut t = Traverse::new("Open");
    for (n, nn, ee) in [p[0], p[1], p[4], p[5]] {
        t.set_control(Control { name: n.into(), n: nn, e: ee, z: None, point: None });
    }
    t.backsight = Some(Reference::Point { name: "R1".into() });
    t.close_point = Some("B".into());
    t.close_reference = Some(Reference::Point { name: "R2".into() });
    for i in 1..5 {
        let (s, b, f) = (p[i], p[i - 1], p[i + 1]);
        let ang = norm(azimuth(s.1, s.2, f.1, f.2) - azimuth(s.1, s.2, b.1, b.2));
        let mut o = Observation::new(f.0, ang, HorizKind::AngleRight);
        o.dist = Some((f.1 - s.1).hypot(f.2 - s.2));
        o.dist_kind = DistKind::Horizontal;
        t.setups.push(Setup { station: s.0.into(), backsight: b.0.into(), bs_reading: 0.0, hi: 0.0, observations: vec![o] });
    }
    let a = adjust(&t, Method::Compass, true).unwrap();
    assert_eq!(a.angles, 4);
    close!(a.angular.unwrap(), 0.0, 1e-12);
    close!(a.linear.unwrap(), 0.0, 1e-9);
    close!(a.station("P2").unwrap().e, 1200.0, 1e-8);
    // The closing sight is not a course or a sideshot.
    assert_eq!(a.courses.len(), 3);
    assert!(a.sideshots.is_empty());
    // −6" at P1: the closing azimuth sees it.
    t.setups[1].observations[0].horiz -= sec(6.0);
    let r = reduce::reduce(&t, true).unwrap();
    close!(r.angular.unwrap(), -sec(6.0), 1e-12);
    close!(r.courses[2].correction, sec(1.5) * 3.0, 1e-12);
    // Least squares on it: the angle residuals share the 6".
    let a = adjust(&t, Method::Lsq, true).unwrap();
    assert_eq!(a.redundancy, 3);
    let angle_v: f64 = a.residuals.iter().filter(|v| v.kind == "angle").map(|v| v.residual).sum();
    close!(angle_v / sec(1.0), 6.0, 0.5);
    close!(a.station("P2").unwrap().e, 1200.0, 0.01);
}

#[test]
fn least_squares_matches_compass_without_error_and_gives_sensible_residuals_with_some() {
    let t = rectangle_blunder();
    let c = adjust(&t, Method::Compass, true).unwrap();
    let l = adjust(&t, Method::Lsq, true).unwrap();
    assert_eq!(l.redundancy, 3);
    assert!(l.sigma0.is_some_and(|s| s.is_finite() && s > 0.0));
    // The 0.10 m blunder goes mostly to AB's distance.
    let ab = l.residuals.iter().find(|v| v.kind == "distance" && v.text == "A→B").unwrap();
    assert!(ab.residual < -0.04 && ab.residual > -0.10, "{ab:?}");
    for s in ["B", "C", "D"] {
        let (a, b) = (c.station(s).unwrap(), l.station(s).unwrap());
        assert!((a.n - b.n).hypot(a.e - b.e) < 0.03, "{s}: {a:?} {b:?}");
        assert!(b.sn.is_some() && b.se.is_some());
    }
    // The adjusted figure closes: residual angles small.
    assert!(l.residuals.iter().filter(|v| v.kind == "angle").all(|v| v.residual.abs() < sec(60.0)));
    // A loop of exact data with least squares gives the true points.
    let l = adjust(&rectangle(), Method::Lsq, true).unwrap();
    close!(l.station("C").unwrap().n, 100.0, 1e-7);
    assert!(l.sigma0.unwrap() < 1e-3);
}

#[test]
fn sideshots_come_from_the_adjusted_setups() {
    let mut t = rectangle();
    // At B (backsight A, due south): 45° right, 10 m level, HI 1.5, HT 2.
    let mut o = Observation::new("101", (45.0_f64).to_radians(), HorizKind::AngleRight);
    o.dist = Some(10.0);
    o.vert = Some(std::f64::consts::FRAC_PI_2);
    o.ht = 2.0;
    o.desc = "TREE".into();
    t.setups[1].observations.push(o);
    assert_eq!(t.counts(), (5, 1));
    let a = adjust(&t, Method::Compass, true).unwrap();
    assert_eq!(a.sideshots.len(), 1);
    let s = &a.sideshots[0];
    close!(s.az, (225.0_f64).to_radians(), 1e-9);
    close!(s.n, 100.0 - 10.0 / 2f64.sqrt(), 1e-7);
    close!(s.e, -10.0 / 2f64.sqrt(), 1e-7);
    // z(B) 101 + 0 + 1.5 − 2.
    close!(s.z.unwrap(), 100.5, 1e-7);
    assert_eq!(s.desc, "TREE");
    // With a backsight reading of 10°, the same pointing reads 55°.
    let mut t2 = t.clone();
    t2.setups[1].bs_reading = (10.0_f64).to_radians();
    t2.setups[1].observations[0].horiz += (10.0_f64).to_radians();
    t2.setups[1].observations[1].horiz += (10.0_f64).to_radians();
    let b = adjust(&t2, Method::Compass, true).unwrap();
    close!(b.sideshots[0].n, s.n, 1e-9);
    close!(b.station("C").unwrap().e, 50.0, 1e-8);
}

#[test]
fn deflection_and_azimuth_readings() {
    // The rectangle by deflections: 90° right at each corner after the start.
    let mut t = rectangle();
    for s in &mut t.setups {
        let o = &mut s.observations[0];
        o.horiz = std::f64::consts::FRAC_PI_2;
        o.horiz_kind = HorizKind::Deflection;
    }
    let a = adjust(&t, Method::Compass, true).unwrap();
    close!(a.linear.unwrap(), 0.0, 1e-9);
    close!(a.station("C").unwrap().e, 50.0, 1e-9);
    // An azimuth reading starts the chain again: only later angles count.
    let mut t = rectangle();
    let o = &mut t.setups[2].observations[0];
    o.horiz = std::f64::consts::PI;
    o.horiz_kind = HorizKind::Azimuth;
    let r = reduce::reduce(&t, true).unwrap();
    assert_eq!(r.angles, 1);
    close!(r.angular.unwrap(), 0.0, 1e-12);
}

#[test]
fn refusals_say_what_is_missing() {
    let mut t = rectangle();
    t.backsight = None;
    assert!(reduce::reduce(&t, true).unwrap_err().contains("needs a backsight"));
    let mut t = rectangle();
    t.controls.clear();
    assert!(reduce::reduce(&t, true).unwrap_err().contains("must be a control"));
    let mut t = rectangle();
    t.setups[1].observations[0].target = "X".into();
    assert!(reduce::reduce(&t, true).unwrap_err().contains("no observation to the next station 'C'"));
    let mut t = rectangle();
    t.setups[1].observations[0].dist = None;
    assert!(reduce::reduce(&t, true).unwrap_err().contains("no distance"));
}

#[test]
fn csv_imports_the_field_book_and_the_course_table() {
    // The rectangle as a field book: backsight readings of 0 and 10°, a
    // sideshot at B, zenith 90 and HI = HT.
    let fb = "Setup,BS,FS,HA,ZA,SD,HI,HT,Desc\n\
              A,D,D,0.0000,,,1.5,,\n\
              A,D,B,270.0000,90.0000,100.10,1.5,1.5,\n\
              B,A,A,10.0000,,,1.5,,\n\
              B,A,C,280.0000,90.0000,50,1.5,1.5,\n\
              B,A,101,55.0000,90.0000,10,1.5,2.0,TREE\n\
              C,B,D,270.0000,90.0000,100,1.5,1.5,\n\
              D,C,A,270.0000,90.0000,50,1.5,1.5,\n\
              # a comment\n\
              D,C,,,,,,,\n";
    let im = fieldbook::parse_csv(fb, AngleUnit::Dms, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!(im.format, "field book");
    // The same file from Windows: a byte order mark and CRLF line ends.
    let windows = format!("\u{feff}{}", fb.replace('\n', "\r\n"));
    assert_eq!(fieldbook::parse_csv(&windows, AngleUnit::Dms, HorizKind::AngleRight, "CLOSE").unwrap(), im);
    // Excel in a decimal-comma locale: semicolons and decimal commas (the
    // description keeps its comma).
    let semi = windows.replace(',', ";").replace('.', ",");
    let semi_im = fieldbook::parse_csv(&semi, AngleUnit::Dms, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!(semi_im, im);
    let with_desc = semi.replace("TREE", "\"TREE, OAK\"");
    let d = fieldbook::parse_csv(&with_desc, AngleUnit::Dms, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!(d.setups, im.setups.iter().cloned().map(|mut s| {
        for o in &mut s.observations {
            if o.desc == "TREE" {
                o.desc = "TREE, OAK".into();
            }
        }
        s
    }).collect::<Vec<_>>());
    assert_eq!(im.setups.len(), 4);
    assert_eq!(im.warnings.len(), 1);
    assert_eq!(im.setups[1].observations.len(), 2);
    close!(im.setups[1].bs_reading, (10.0_f64).to_radians(), 1e-12);
    let mut t = Traverse::new("FB");
    t.setups = im.setups;
    t.set_control(Control { name: "A".into(), n: 0.0, e: 0.0, z: Some(100.0), point: None });
    t.backsight = Some(Reference::Azimuth { az: std::f64::consts::FRAC_PI_2, name: "D".into() });
    t.close_point = Some("A".into());
    let a = adjust(&t, Method::Compass, true).unwrap();
    close!(a.precision.unwrap(), 3001.0, 1e-6);
    assert_eq!(a.sideshots.len(), 1);
    close!(a.station("D").unwrap().z.unwrap(), 100.0, 1e-9);
    // The course table: the same rectangle, horizontal distances.
    let ct = "station,angle,distance\nA,270-00-00,100.10\nB,270,50\nC,270.0000,100\nD,270,50\nA,,\n";
    let im = fieldbook::parse_csv(ct, AngleUnit::Dms, HorizKind::AngleRight, "CLOSE").unwrap();
    assert_eq!((im.format, im.end.as_deref()), ("course table", Some("A")));
    assert_eq!(im.setups.len(), 4);
    assert_eq!(im.setups[2].backsight, "B");
    let mut t2 = t.clone();
    t2.setups = im.setups;
    let b = adjust(&t2, Method::Compass, true).unwrap();
    close!(b.station("C").unwrap().n, a.station("C").unwrap().n, 1e-9);
    // Typed courses, in gon.
    let im = fieldbook::parse_courses("A,300,100.10;B,300,50;C,300,100;D,300,50;A", AngleUnit::Gon, HorizKind::AngleRight, "CLOSE").unwrap();
    t2.setups = im.setups;
    let c = adjust(&t2, Method::Transit, true).unwrap();
    close!(c.station("B").unwrap().n, 100.05, 1e-4);
    // A closing angle on the last row.
    let im = fieldbook::parse_courses("A,90,10;B,45", AngleUnit::Deg, HorizKind::AngleRight, "R2").unwrap();
    assert_eq!(im.setups.len(), 2);
    assert_eq!(im.setups[1].observations[0].target, "R2");
    // Bad rows say where.
    assert!(fieldbook::parse_csv("station,angle,distance\nA,x,10\nB,,\n", AngleUnit::Dms, HorizKind::AngleRight, "C").unwrap_err().contains("row 1 (A)"));
    assert!(fieldbook::parse_csv("a,b\n1,2\n", AngleUnit::Dms, HorizKind::AngleRight, "C").unwrap_err().contains("header"));
}

#[test]
fn files_round_trip_and_reports_have_their_rows() {
    let tmp = crate::test_support::TempDir::new("survey-files");
    let dir = tmp.path().to_path_buf();
    let mut t = rectangle_blunder();
    t.result = Some(adjust(&t, Method::Lsq, true).unwrap());
    save(&dir, &t).unwrap();
    assert_eq!(names(&dir), ["Loop"]);
    let back = find(&dir, "loop").unwrap();
    assert_eq!(back, t);
    let a = back.result.as_ref().unwrap();
    let r = super::survey_out::adjustment("P", &back, a);
    assert_eq!(r.len(), 5);
    assert!(r.to_csv().contains("1:3001") || r.to_html().contains("1:"));
    assert_eq!(super::survey_out::observations("P", &back).len(), 4);
    assert_eq!(super::survey_out::residuals("P", &back, a).len(), 9);
    assert_eq!(super::survey_out::stations("P", &back, a).len(), 5);
    delete(&dir, "Loop").unwrap();
    assert!(names(&dir).is_empty());
    assert!(find(&dir, "Loop").unwrap_err().contains("has none"));
}

#[test]
fn report_creator_sources_list_observations_and_adjusted_stations() {
    use crate::report_creator::sources::{fields_of, survey, SourceKind};
    let mut t = rectangle();
    let mut o = Observation::new("101", 0.5, HorizKind::AngleRight);
    o.dist = Some(5.0);
    o.desc = "CP".into();
    t.setups[2].observations.push(o);
    let r = survey::observation_rows(std::slice::from_ref(&t));
    assert_eq!(r.rows.len(), 5);
    let role = r.fields.iter().position(|f| f.name == "Role").unwrap();
    assert_eq!(r.rows.iter().filter(|x| x[role] == crate::report::Cell::Text("sideshot".into())).count(), 1);
    // Not adjusted yet: no stations.
    assert!(survey::station_rows(std::slice::from_ref(&t)).rows.is_empty());
    t.result = Some(adjust(&t, Method::Compass, true).unwrap());
    let s = survey::station_rows(std::slice::from_ref(&t));
    assert_eq!(s.rows.len(), 5 + 1);
    for k in [SourceKind::SurveyObservations, SourceKind::SurveyStations] {
        assert!(!fields_of(k).is_empty());
    }
}
