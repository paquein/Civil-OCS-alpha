// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 20: the drainage engine. Station equations (profile stations are
//! internal, corridor sections displayed), profile gaps, and the extrema
//! checked against a brute-force scan of the profile's own grade.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::drainage::*;
use civil_engine::profile::{Profile, Pvi, VCurve};
use civil_engine::Point;

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} vs {b}");
}

fn straight_with_equation() -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
    let mut d = AlignmentData { sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    // Internal 250 is displayed 1250 (back 250, ahead 1250).
    d.sta_equations = vec![StaEquationData { sta_back: 250.0, sta_ahead: 1250.0, sta_internal: None, desc: None }];
    Alignment::new(&d).unwrap()
}

fn zigzag() -> Profile {
    let p: Vec<Pvi> = [(0.0, 10.0), (100.0, 20.0), (200.0, 10.0), (300.0, 20.0), (400.0, 10.0)].iter().map(|&(s, z)| Pvi::new(s, z)).collect();
    Profile::new(&p).unwrap()
}

// A station equation: sections are displayed stations, the profile internal.
// The reach 200..300 (internal) contains the section shown as 1250 (internal
// 250); the old plain call missed it. D stays the true length, 100 m, and
// the points are shown as displayed stations.
#[test]
fn a_station_equation_keeps_the_cut_sides_in_their_reach() {
    let a = straight_with_equation();
    let cuts = [
        SectionCut { station: 150.0, left: true, right: false },
        SectionCut { station: 1250.0, left: false, right: true },
    ];
    let d = drainage_on(&a, &zigzag(), &cuts, DrainageSettings::default());
    let st: Vec<f64> = d.points.iter().map(|p| p.station).collect();
    assert_eq!(st, vec![100.0, 200.0, 1300.0]);
    assert_eq!((d.reaches[0].left_cut, d.reaches[0].right_cut), (true, false));
    assert_eq!((d.reaches[1].left_cut, d.reaches[1].right_cut), (false, true));
    close(d.reaches[1].d, 100.0);
    close(d.reaches[1].q, 100.0 * 0.0016 * 4.25);
    // Without an equation both calls agree.
    let plain = straight_with_equation();
    let mut none = plain;
    none.station_equations.clear();
    let c2 = [SectionCut { station: 250.0, left: true, right: true }];
    assert_eq!(drainage_on(&none, &zigzag(), &c2, DrainageSettings::default()), drainage(&zigzag(), &c2, DrainageSettings::default()));
}

// A surface profile stores runs joined by gaps; a sign change across a gap
// is not a crest.
#[test]
fn no_point_inside_a_profile_gap() {
    let pvis: Vec<Pvi> = [(0.0, 10.0), (100.0, 20.0), (200.0, 10.0), (300.0, 20.0), (400.0, 10.0)].iter().map(|&(s, z)| Pvi::new(s, z)).collect();
    let mut p = Profile::new(&pvis).unwrap();
    // Runs 0..100 | 200..400: the crest at 100 is the run's end, the low at
    // 200 lies where the profile restarts; between them nothing is known.
    p.gaps = vec![[100.0, 200.0]];
    let d = drainage(&p, &[], DrainageSettings::default());
    for pt in &d.points {
        assert!(!(100.0 < pt.station && pt.station < 200.0), "{pt:?}");
    }
    // A point inside the gap is dropped even when the sign change is
    // interpolated there.
    let pvis: Vec<Pvi> = [(0.0, 0.0), (100.0, 10.0), (200.0, 0.0), (300.0, 10.0)].iter().map(|&(s, z)| Pvi::new(s, z)).collect();
    let mut p = Profile::new(&pvis).unwrap();
    p.gaps = vec![[90.0, 110.0]];
    assert!(drainage(&p, &[], DrainageSettings::default()).points.is_empty() || drainage(&p, &[], DrainageSettings::default()).points.iter().all(|x| !(90.0 < x.station && x.station < 110.0)));
}

// Random profiles with every curve kind: the extrema found are exactly the
// stations where the profile's grade changes sign when scanned finely.
#[test]
fn extrema_match_a_scan_of_the_grade() {
    let mut seed = 12345u64;
    let mut rnd = move || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((seed >> 33) as f64) / (1u64 << 31) as f64
    };
    for case in 0..300 {
        let n = 3 + (rnd() * 4.0) as usize;
        let mut s = 0.0;
        let mut z = 50.0;
        let mut pvis = Vec::new();
        for i in 0..n {
            let curve = if i == 0 || i == n - 1 {
                None
            } else {
                match (rnd() * 4.0) as u32 {
                    0 => None,
                    1 => Some(VCurve::Parabola { length: Some(10.0 + rnd() * 60.0), k: None }),
                    2 => Some(VCurve::Unsymmetric { length_in: 5.0 + rnd() * 40.0, length_out: 5.0 + rnd() * 40.0 }),
                    _ => Some(VCurve::Circular { length: Some(10.0 + rnd() * 60.0), radius: None }),
                }
            };
            pvis.push(Pvi { station: s, elevation: z, curve });
            s += 150.0 + rnd() * 100.0;
            z += (rnd() - 0.5) * 20.0;
        }
        let Ok(p) = Profile::new(&pvis) else { continue };
        let d = drainage(&p, &[], DrainageSettings::default());
        // Scan.
        let (a, b) = (p.start(), p.end());
        let step = 0.01;
        let mut found = Vec::new();
        let mut prev = p.grade_at(a + 1e-6).unwrap();
        let mut x = a + step;
        while x < b - 1e-6 {
            let g = p.grade_at(x).unwrap();
            if g.abs() > 1e-9 && prev.abs() > 1e-9 && (g > 0.0) != (prev > 0.0) {
                found.push(x);
            }
            if g.abs() > 1e-9 {
                prev = g;
            }
            x += step;
        }
        assert_eq!(d.points.len(), found.len(), "case {case}: {:?} vs {found:?}", d.points);
        for (pt, f) in d.points.iter().zip(&found) {
            assert!((pt.station - f).abs() < 0.05, "case {case}: {} vs {f}", pt.station);
        }
    }
}
