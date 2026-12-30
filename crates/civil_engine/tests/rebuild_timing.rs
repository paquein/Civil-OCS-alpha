// SPDX-License-Identifier: GPL-3.0-or-later
//! F1.0 spike: how long a whole corridor rebuild takes, so region edits can
//! rebuild at once (A4) or need partial rebuilds (F1.8). Ignored by default;
//! run with `cargo test --release -p civil_engine --test rebuild_timing --
//! --ignored --nocapture`.
use std::time::Instant;

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::*;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::section::{sections, SampleLine};
use civil_engine::surface::Tin;
use civil_engine::Point;

/// A road `len` m long running east with a bend every 500 m, over rolling
/// ground sampled every 10 m in a 200 m wide strip.
fn case(len: f64) -> (Alignment, ProfileData, Tin) {
    let mut pis = vec![Pi::new(Point::new(0.0, 0.0), None)];
    let legs = (len / 500.0).ceil() as usize;
    for k in 1..legs {
        let n = if k % 2 == 1 { 40.0 } else { 0.0 };
        pis.push(Pi::new(Point::new(n, k as f64 * 500.0), Some(400.0)));
    }
    pis.push(Pi::new(Point::new(if legs % 2 == 0 { 40.0 } else { 0.0 }, len), None));
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let end = a.sta_end();
    let pvis = (0..=(((end - 1.0) / 250.0).floor() as usize)).map(|k| Pvi::new(k as f64 * 250.0, 100.0 + if k % 2 == 0 { 0.0 } else { 3.0 })).chain(std::iter::once(Pvi::new(end, 101.0))).collect::<Vec<_>>();
    let prof = ProfileData { name: "FG".into(), alignment: "A".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None };
    let mut pts = Vec::new();
    let mut e = -50.0;
    while e <= len + 50.0 {
        let mut n = -100.0;
        while n <= 140.0 {
            pts.push((Point::new(n, e), 99.0 + 2.0 * (e / 90.0).sin() + 0.02 * n));
            n += 10.0;
        }
        e += 10.0;
    }
    let tin = Tin::build(&pts, &[], f64::INFINITY, 180.0).unwrap().0;
    (a, prof, tin)
}

#[test]
#[ignore]
fn whole_corridor_rebuild_times() {
    let asm = Assembly::basic("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0);
    for len in [500.0, 2000.0, 5000.0] {
        let (a, prof, tin) = case(len);
        let profile = prof.profile().unwrap();
        for daylight in [false, true] {
            let d = CorridorData { name: "C".into(), alignment: "A".into(), profile: "FG".into(), assembly: "Road".into(), surface: daylight.then(|| "EG".into()), start: None, end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
            let g = |l: &SampleLine| sections(std::slice::from_ref(l), &[("EG", &tin)]).remove(0).remove(0).1;
            let t = Instant::now();
            let secs = build(&a, &profile, std::slice::from_ref(&asm), &d, daylight.then_some(&g as GroundAt), &Targets::default()).unwrap();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            let placed = secs.iter().filter(|s| s.placed.get("DL_R").is_some()).count();
            println!("F1.0 {len:>5} m  daylight={daylight:<5}  {:>4} sections ({placed} daylit)  {ms:>8.1} ms", secs.len());
        }
    }
}
