// SPDX-License-Identifier: GPL-3.0-or-later
//! Superimposed profiles (Civil 3D's Superimpose Profile; Road has none, so
//! these are checked against plain geometry).

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::profile::{Profile, ProfileData, Pvi, Source, VCurve};
use civil_engine::superimpose::{superimpose, STEP};
use civil_engine::Point;

fn al(pis: &[(f64, f64)]) -> Alignment {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e)| Pi::new(Point::new(n, e), None)).collect();
    Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

/// A: due east along n = 0 from e = −100 (stations 0 to 200).
fn src_align() -> Alignment {
    al(&[(0.0, -100.0), (0.0, 100.0)])
}

/// 100 → 104 at station 80 (a 40 m crest curve) → 98 at 200.
fn src_profile() -> Profile {
    let mut pvi = Pvi::new(80.0, 104.0);
    pvi.curve = Some(VCurve::Parabola { length: Some(40.0), k: None });
    Profile::new(&[Pvi::new(0.0, 100.0), pvi, Pvi::new(200.0, 98.0)]).unwrap()
}

fn has(run: &[(f64, f64)], s: f64) -> bool {
    run.iter().any(|p| (p.0 - s).abs() < 1e-6)
}

#[test]
fn parallel_offset_alignment_keeps_the_elevations() {
    let (a, pr) = (src_align(), src_profile());
    let b = al(&[(10.0, -100.0), (10.0, 100.0)]);
    let runs = superimpose(&a, &pr, &b, STEP).unwrap();
    assert_eq!(runs.len(), 1);
    let r = &runs[0];
    for &(s, z) in r {
        assert!((z - pr.elevation_at(s).unwrap()).abs() < 1e-9, "z at {s}");
    }
    // Ends, every 5 m, and the BVC, PVI and EVC mapped across.
    assert!(has(r, 0.0) && has(r, 200.0) && has(r, 5.0) && has(r, 60.0) && has(r, 80.0) && has(r, 100.0));
    // Extra samples on the curve only (60 to 100).
    assert!(r.iter().filter(|p| p.0 < 60.0 || p.0 > 100.0).count() == 32 && r.len() < 80, "{}", r.len());
    // As a profile it matches the source within a millimetre between samples.
    let d = ProfileData::from_runs("S", "B", Source::Layout, &runs).unwrap();
    let back = d.profile().unwrap();
    for k in 0..=200 {
        let s = k as f64;
        assert!((back.elevation_at(s).unwrap() - pr.elevation_at(s).unwrap()).abs() < 1e-3, "at {s}");
    }
}

#[test]
fn skewed_alignment_takes_the_square_point() {
    let (a, pr) = (src_align(), src_profile());
    // B north-east from (−50, −50): its station t lies square to A's 50 + t/√2.
    let b = al(&[(-50.0, -50.0), (50.0, 50.0)]);
    let runs = superimpose(&a, &pr, &b, STEP).unwrap();
    assert_eq!(runs.len(), 1);
    let r2 = 2f64.sqrt();
    for &(t, z) in &runs[0] {
        assert!((z - pr.elevation_at(50.0 + t / r2).unwrap()).abs() < 1e-9, "z at {t}");
    }
    // A's BVC (60), PVI (80) and EVC (100) are square to B's 10√2, 30√2 and 50√2.
    assert!(has(&runs[0], 10.0 * r2) && has(&runs[0], 30.0 * r2) && has(&runs[0], 50.0 * r2));
}

#[test]
fn gaps_past_the_ends_and_in_source_gaps() {
    let a = src_align();
    let mut d = ProfileData::from_runs("EG", "A", Source::Layout, &[vec![(0.0, 100.0), (120.0, 101.2)], vec![(140.0, 101.0), (200.0, 101.6)]]).unwrap();
    d.gaps = vec![[120.0, 140.0]];
    let pr = d.profile().unwrap();
    // B starts 50 m before A and ends 50 m after: B's t is A's t − 50.
    let b = al(&[(10.0, -150.0), (10.0, 150.0)]);
    let runs = superimpose(&a, &pr, &b, STEP).unwrap();
    assert_eq!(runs.len(), 2, "{runs:?}");
    let edge = |x: f64, want: f64| assert!((x - want).abs() <= 1e-3, "{x} vs {want}");
    edge(runs[0][0].0, 50.0);
    edge(runs[0].last().unwrap().0, 170.0);
    edge(runs[1][0].0, 190.0);
    edge(runs[1].last().unwrap().0, 250.0);
    assert!((runs[0][0].1 - 100.0).abs() < 1e-6 && (runs[1].last().unwrap().1 - 101.6).abs() < 1e-6);
    let s = ProfileData::from_runs("S", "B", Source::Layout, &runs).unwrap();
    assert_eq!(s.gaps.len(), 1);
    edge(s.gaps[0][0], 170.0);
    edge(s.gaps[0][1], 190.0);
}

#[test]
fn outside_a_bend_takes_the_joint() {
    // A east to (0, 0), then north: points south-east of the corner project
    // onto neither tangent.
    let a = al(&[(0.0, -100.0), (0.0, 0.0), (100.0, 0.0)]);
    let pr = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(200.0, 102.0)]).unwrap();
    let b = al(&[(-10.0, -50.0), (-10.0, 50.0)]);
    let runs = superimpose(&a, &pr, &b, STEP).unwrap();
    assert_eq!(runs.len(), 1, "no gap at the corner");
    for &(t, z) in &runs[0] {
        let sa = if t <= 50.0 { t + 50.0 } else { 100.0 };
        assert!((z - pr.elevation_at(sa).unwrap()).abs() < 1e-9, "z at {t}");
    }
}

#[test]
fn source_ending_on_a_step_sample_keeps_stations_strictly_increasing() {
    let (a, pr) = (src_align(), src_profile());
    // B runs 50 m past the source's end, so target station 200 is square to
    // A's end (station 200): the last good sample sits exactly on a 5 m
    // sample, and the next one (205) is past the source.
    let b = al(&[(10.0, -100.0), (10.0, 150.0)]);
    let runs = superimpose(&a, &pr, &b, STEP).unwrap();
    assert_eq!(runs.len(), 1);
    let r = &runs[0];
    assert!(r.windows(2).all(|w| w[1].0 - w[0].0 > 1e-6), "{r:?}");
    // The run stops at the source's end, once.
    assert_eq!(&r[r.len() - 3..], &[(190.0, 98.5), (195.0, 98.25), (200.0, 98.0)]);
    assert_eq!(r.iter().filter(|p| p.0 == 200.0).count(), 1, "{r:?}");
}

#[test]
fn nothing_alongside_is_refused() {
    let (a, pr) = (src_align(), src_profile());
    let far = al(&[(10.0, 300.0), (10.0, 400.0)]);
    assert!(superimpose(&a, &pr, &far, STEP).unwrap_err().to_string().contains("doesn't reach"));
}
