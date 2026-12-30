// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 19: the superelevation chain at the engine level. Odd
//! alignments (reverse and same-direction pairs, spirals, station
//! equations, short and edge curves) through `calculate`,
//! `calculate_balanced`, `calculate_file` and `cross_slopes`, checked by
//! invariants (critical stations in order, no NaN, no jump in the cross
//! slope) and by hand values.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::superelevation::*;
use civil_engine::Point;

fn pi(n: f64, e: f64, r: f64) -> Pi {
    Pi::new(Point::new(n, e), (r > 0.0).then_some(r))
}

/// PIs from a start, each leg `gap` long, heading (degrees clockwise from
/// north) turning by `turns` at each PI; radius `r` (clamped to fit the
/// legs) with spirals of `ls` at each PI.
fn zigzag(gap: f64, turns: &[f64], r: f64, ls: f64) -> Option<Alignment> {
    let mut pis = vec![pi(0.0, 0.0, 0.0)];
    let (mut n, mut e, mut h) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (i, t) in turns.iter().enumerate() {
        n += gap * h.to_radians().cos();
        e += gap * h.to_radians().sin();
        h += t;
        let tan = (t.abs().to_radians() / 2.0).tan();
        let fit = gap * 0.95 / (2.0 * tan);
        let mut p = pi(n, e, r.min(fit));
        p.spiral_in = ls;
        p.spiral_out = ls;
        let _ = i;
        pis.push(p);
    }
    n += gap * h.to_radians().cos();
    e += gap * h.to_radians().sin();
    pis.push(pi(n, e, 0.0));
    Some(Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).ok()?, ..Default::default() }).unwrap())
}

fn align(pis: &[Pi]) -> Alignment {
    Alignment::new(&AlignmentData { coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
}

/// Every invariant a row list must keep, whatever the alignment.
#[track_caller]
fn invariants(a: &Alignment, s: &SuperelevationSettings, curves: &[CurveSuper], warnings: &[String], what: &str) {
    for (i, c) in curves.iter().enumerate() {
        let st = c.stations();
        assert!(st.iter().all(|x| x.is_finite()) && c.e_design.is_finite() && c.e_design > 0.0, "{what}: curve {i} not finite {c:?}");
        for k in 0..7 {
            assert!(st[k] <= st[k + 1] + 1e-9, "{what}: curve {i} stations out of order {st:?}");
        }
    }
    for w in curves.windows(2) {
        assert!(w[0].end_normal_crown <= w[1].begin_normal_crown + 1e-9, "{what}: curves overlap {:?} {:?}", w[0].stations(), w[1].stations());
    }
    // A warned overlap squeezes two transitions to one station: a step
    // there is known (and said), not a surprise.
    if warnings.iter().any(|w| w.contains("overlap") || w.contains("too short") || w.contains("run off")) {
        return;
    }
    // No jump in the cross slope: samples 0.25 m apart differ by at most
    // the steepest ramp the rows allow (a clamped short curve may be steep
    // but is continuous).
    let (lo, hi) = (a.internal_start(), a.internal_start() + a.length);
    let mut prev = cross_slopes(curves, s, lo);
    let mut x = lo + 0.25;
    while x <= hi {
        let cur = cross_slopes(curves, s, x);
        for (p, q) in [(prev.0, cur.0), (prev.1, cur.1)] {
            assert!(q.is_finite() && (q - p).abs() <= 3.0, "{what}: cross slope jumps {p} → {q} at {x}");
        }
        prev = cur;
        x += 0.25;
    }
}

fn all_ways(a: &Alignment, s: &SuperelevationSettings, what: &str) -> (Vec<CurveSuper>, Vec<CurveSuper>) {
    let (plain, w) = calculate(a, s);
    invariants(a, s, &plain, &w, &format!("{what} plain"));
    let (bal, w) = civil_engine::balance::calculate_balanced(a, s);
    invariants(a, s, &bal, &w, &format!("{what} balanced"));
    (plain, bal)
}

#[test]
fn reverse_pair_at_every_gap() {
    let s = SuperelevationSettings::default();
    for gap in [400.0, 200.0, 140.0, 100.0, 60.0, 30.0] {
        let a = zigzag(gap, &[30.0, -30.0], 300.0, 0.0).unwrap();
        let (plain, bal) = all_ways(&a, &s, &format!("S gap {gap}"));
        assert_eq!(plain.len(), 2, "gap {gap}");
        assert_eq!(bal.len(), 2, "gap {gap}");
    }
}
#[test]
fn same_direction_pair_at_every_gap() {
    let s = SuperelevationSettings::default();
    for gap in [400.0, 200.0, 140.0, 100.0, 60.0, 30.0] {
        let a = zigzag(gap, &[30.0, 30.0], 300.0, 0.0).unwrap();
        let (plain, bal) = all_ways(&a, &s, &format!("broken-back gap {gap}"));
        assert!(!plain.is_empty() && !bal.is_empty(), "gap {gap}");
    }
}
#[test]
fn spirals_start_and_end_the_rows_at_ts_and_st() {
    let s = SuperelevationSettings::default();
    let mut p = pi(500.0, 0.0, 300.0);
    p.spiral_in = 80.0;
    p.spiral_out = 80.0;
    let a = align(&[pi(0.0, 0.0, 0.0), p, pi(1000.0, 500.0, 0.0)]);
    let (plain, bal) = all_ways(&a, &s, "spiral");
    for c in plain.iter().chain(&bal) {
        // Level crown at TS, full super at SC (hand values for the plain row).
        assert!(c.start <= c.begin_full_super && c.end_full_super <= c.end);
    }
    let c = &plain[0];
    assert!((c.level_crown - c.start).abs() < 1e-9 && (c.begin_full_super - (c.start + 80.0)).abs() < 1e-9, "{c:?}");
    assert!((c.level_crown_out - c.end).abs() < 1e-9 && (c.end_full_super - (c.end - 80.0)).abs() < 1e-9, "{c:?}");
}

#[test]
fn spiral_pairs_reverse_and_same_direction() {
    let s = SuperelevationSettings::default();
    for turns in [[30.0, -30.0], [30.0, 30.0], [-30.0, 30.0]] {
        for gap in [400.0, 250.0, 180.0, 140.0] {
            let Some(a) = zigzag(gap, &turns, 300.0, 50.0) else { continue };
            all_ways(&a, &s, &format!("spiral pair {turns:?} gap {gap}"));
        }
    }
}
#[test]
fn curve_near_the_alignment_ends() {
    let s = SuperelevationSettings::default();
    // The curve starts 10 m from the start: the runoff would run off.
    let a = align(&[pi(0.0, 0.0, 0.0), pi(30.0, 0.0, 60.0), pi(60.0, 40.0, 0.0)]);
    let (plain, w) = calculate(&a, &s);
    invariants(&a, &s, &plain, &w, "near start");
    assert!(w.iter().any(|m| m.contains("run off the alignment") || m.contains("too short")), "{w:?}");
    all_ways(&a, &s, "near ends");
}

#[test]
fn tiny_and_huge_radius() {
    let s = SuperelevationSettings::default();
    // A 45° bend for the small radii, a 3° one for the big (so it fits).
    for (r, east) in [(5.0, 500.0), (20.0, 500.0), (60.0, 500.0), (300.0, 500.0), (2_000.0, 26.0), (20_000.0, 2.6)] {
        let a = align(&[pi(0.0, 0.0, 0.0), pi(500.0, 0.0, r), pi(1000.0, east, 0.0)]);
        all_ways(&a, &s, &format!("radius {r}"));
    }
}

/// A curve too short for its runoffs meets in the middle with a warning,
/// balanced as plain (the balanced rows ran backwards: begin full super after
/// end full super).
#[test]
fn a_short_curve_meets_in_the_middle_balanced_too() {
    let s = SuperelevationSettings::default();
    let a = align(&[pi(0.0, 0.0, 0.0), pi(500.0, 0.0, 5.0), pi(1000.0, 500.0, 0.0)]);
    let (plain, wp) = calculate(&a, &s);
    let (bal, wb) = civil_engine::balance::calculate_balanced(&a, &s);
    for (rows, w) in [(&plain, &wp), (&bal, &wb)] {
        assert!(w.iter().any(|m| m.contains("too short to reach full superelevation")), "{w:?}");
        let c = &rows[0];
        assert!((c.begin_full_super - c.end_full_super).abs() < 1e-9, "{c:?}");
    }
}

#[test]
fn settings_at_their_extremes() {
    let a = align(&[pi(0.0, 0.0, 0.0), pi(500.0, 0.0, 300.0), pi(1000.0, 500.0, 0.0)]);
    for (speed, emax, nc, lane, lanes, tan, roll) in
        [(20.0, 4.0, 0.1, 0.1, 1u32, 0.0, 0.1), (130.0, 12.0, 6.0, 20.0, 8, 1.0, 20.0), (80.0, 6.0, 2.0, 3.6, 1, 0.0, 8.0), (80.0, 6.0, 2.0, 3.6, 1, 1.0, 8.0)]
    {
        let s = SuperelevationSettings { design_speed_kmh: speed, e_max: emax, normal_crown: nc, lane_width: lane, lanes_rotated: lanes, runoff_on_tangent: tan, max_rollover: roll, ..Default::default() };
        all_ways(&a, &s, &format!("{s:?}"));
    }
}

#[test]
fn station_equation_keeps_rows_in_internal_stations() {
    let s = SuperelevationSettings::default();
    let pis = [pi(0.0, 0.0, 0.0), pi(500.0, 0.0, 300.0), pi(1000.0, 500.0, 0.0)];
    let mut d = AlignmentData { sta_start: Some(1000.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    d.sta_equations = vec![StaEquationData { sta_back: 1200.0, sta_ahead: 1100.0, sta_internal: None, desc: None }];
    let a = Alignment::new(&d).unwrap();
    let (plain, bal) = all_ways(&a, &s, "equation");
    // An override made by a displayed station round-trips through the
    // internal one and survives a rebuild.
    let c = &plain[0];
    let o = CurveOverride { curve_start: c.start, e_design: Some(5.0), ..Default::default() };
    let f = SuperFile { settings: s.clone(), overrides: vec![o], ..Default::default() };
    let (rows, warns) = calculate_file(&a, &f);
    assert!(warns.is_empty(), "{warns:?}");
    assert_eq!(rows[0].e_design, 5.0);
    let _ = bal;
}

#[test]
fn overrides_after_the_alignment_moves() {
    let s = SuperelevationSettings::default();
    let a = align(&[pi(0.0, 0.0, 0.0), pi(500.0, 0.0, 300.0), pi(1000.0, 500.0, 0.0)]);
    let (rows, _) = calculate(&a, &s);
    let o = CurveOverride { curve_start: rows[0].start, e_design: Some(5.0), ..Default::default() };
    let f = SuperFile { settings: s.clone(), overrides: vec![o], ..Default::default() };
    // Moved by 0.4 m: still the same curve. By 0.6 m: dropped, with a warning.
    for (shift, kept) in [(0.0, true), (0.4, true), (0.6, false), (50.0, false)] {
        let b = align(&[pi(0.0, 0.0, 0.0), pi(500.0 + shift, 0.0, 300.0), pi(1000.0, 500.0, 0.0)]);
        let (r, w) = calculate_file(&b, &f);
        let c0 = calculate(&b, &s).0;
        assert_eq!(r.len(), 1);
        let moved = (c0[0].start - rows[0].start).abs();
        let applied = r[0].e_design == 5.0;
        // `shift` moves the PC by about the same amount (tangent length varies a little).
        assert_eq!(applied, moved <= OVERRIDE_MATCH, "shift {shift}: moved {moved}, {w:?}");
        assert_eq!(applied, w.is_empty(), "shift {shift}: {w:?}");
        let _ = kept;
    }
}

#[test]
fn hostile_overrides_are_refused_or_clean() {
    let s = SuperelevationSettings::default();
    let a = align(&[pi(0.0, 0.0, 0.0), pi(500.0, 0.0, 300.0), pi(1000.0, 500.0, 0.0)]);
    let (rows, _) = calculate(&a, &s);
    let show = |x: f64| format!("{x:.3}");
    for (k, v) in [(0usize, f64::NAN), (3, f64::NAN), (7, f64::INFINITY), (0, f64::NEG_INFINITY)] {
        let mut c = rows[0].clone();
        let mut o = CurveOverride { curve_start: c.start, ..Default::default() };
        o.stations[k] = Some(v);
        let r = apply_override(&mut c, &o, &show);
        if r.is_ok() {
            assert!(c.stations().iter().all(|x| x.is_finite()), "override station {k}={v} was accepted: {:?}", c.stations());
        }
    }
    for e in [f64::NAN, f64::INFINITY, -1.0, 0.0] {
        let mut c = rows[0].clone();
        let o = CurveOverride { curve_start: c.start, e_design: Some(e), ..Default::default() };
        assert!(apply_override(&mut c, &o, &show).is_err(), "e {e}");
    }
}
