// SPDX-License-Identifier: GPL-3.0-or-later
//! U3 interference check tests: capsule, cylinder and crossing distances by
//! hand, the clearance, order and cover rules, the broad phase against brute
//! force, the suggested fixes (a water dry run applied and rechecked, a
//! gravity change that breaks the slope rule) and the reports. Synthetic
//! data only.

use super::catalog::Catalog;
use super::interference::*;
use super::interference_out;
use super::pipenet::{self, NetKind, PipeNetwork};
use super::waternet::{self, Lower};

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// A network of `kind` through `pts`; each pipe level at centre `zc`
/// (water) or from `inv.0` to `inv.1` (gravity); rims 100.
fn net(kind: NetKind, pts: &[[f64; 2]], inv: (f64, f64)) -> PipeNetwork {
    let mut n = PipeNetwork::default();
    n.set_kind(kind, &Catalog::shipped());
    pipenet::layout_points(&mut n, pts).unwrap();
    for s in &mut n.structures {
        s.rim = 100.0;
        s.rim_auto = false;
    }
    for p in &mut n.pipes {
        p.inv_start = inv.0;
        p.inv_end = inv.1;
    }
    n
}

fn check(nets: &[(String, PipeNetwork)], ground: Option<&dyn Fn(f64, f64) -> Option<f64>>) -> (Vec<Conflict>, Vec<Crossing>) {
    let rules = Clearances::generic();
    check_nets(nets, &Inputs { rules: &rules, ground, alignment: None }, true)
}

#[test]
fn capsule_distances_by_hand() {
    // Parallel, 2 m apart centre to centre, radii 0.5 and 0.25: 1.25 m.
    let (d, at) = capsule_clear(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], (0.5, 0.5, true), &[[0.0, 2.0, 0.0], [10.0, 2.0, 0.0]], (0.25, 0.25, true));
    assert!(close(d, 1.25, 1e-12), "{d}");
    assert!(close(at[1], 1.0, 1e-12));
    // Skew crossing 3 m above: 3 − 0.2 − 0.3 = 2.5, at the crossing.
    let (d, at) = capsule_clear(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], (0.2, 0.2, true), &[[5.0, -5.0, 3.0], [5.0, 5.0, 3.0]], (0.3, 0.3, true));
    assert!(close(d, 2.5, 1e-12), "{d}");
    assert!(close(at[0], 5.0, 1e-9) && close(at[1], 0.0, 1e-9) && close(at[2], 1.5, 1e-9), "{at:?}");
    // A skew pair at 30° in plan, 1 m apart vertically: still 1 m between
    // centre lines.
    let (d, _, _, s, t) = seg_seg([0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, -2.0, 1.0], [8.0, 2.0, 1.0]);
    assert!(close(d, 1.0, 1e-12) && close(s, 0.4, 1e-12) && close(t, 0.5, 1e-12), "{d} {s} {t}");
    // Touching: 1 m apart with radii 0.5 + 0.5.
    let (d, _) = capsule_clear(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], (0.5, 0.5, true), &[[0.0, 1.0, 0.0], [10.0, 1.0, 0.0]], (0.5, 0.5, true));
    assert!(d.abs() < 1e-12, "{d}");
    // End to end beyond: the closest points are the ends.
    let (d, ..) = seg_seg([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [4.0, 4.0, 0.0], [5.0, 4.0, 0.0]);
    assert!(close(d, 5.0, 1e-12), "{d}");
    // A box: the support distance across (span) and up (rise).
    let (d, _) = capsule_clear(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], (1.0, 0.4, false), &[[0.0, 3.0, 0.0], [10.0, 3.0, 0.0]], (0.1, 0.1, true));
    assert!(close(d, 1.9, 1e-12), "{d}");
    let (d, _) = capsule_clear(&[[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]], (1.0, 0.4, false), &[[0.0, 0.0, 3.0], [10.0, 0.0, 3.0]], (0.1, 0.1, true));
    assert!(close(d, 2.5, 1e-12), "{d}");
}

#[test]
fn pipe_to_manhole_and_manhole_to_manhole_by_hand() {
    // Manhole at the origin, 1.5 m outside, floor 95, rim 100.
    let (c, r, z0, z1) = ([0.0, 0.0], 0.75, 95.0, 100.0);
    // Beside it at mid height: 2 − 0.75 − 0.15.
    let (d, _) = capsule_cylinder(&[[-5.0, 2.0, 97.0], [5.0, 2.0, 97.0]], 0.15, c, r, z0, z1);
    assert!(close(d, 1.1, 1e-9), "{d}");
    // Under its floor: 1 − 0.15.
    let (d, _) = capsule_cylinder(&[[-5.0, 0.0, 94.0], [5.0, 0.0, 94.0]], 0.15, c, r, z0, z1);
    assert!(close(d, 0.85, 1e-9), "{d}");
    // Below and beside: the floor's edge.
    let (d, _) = capsule_cylinder(&[[-5.0, 2.0, 93.0], [5.0, 2.0, 93.0]], 0.15, c, r, z0, z1);
    assert!(close(d, 1.25f64.hypot(2.0) - 0.15, 1e-9), "{d}");
    // Through it: negative.
    let (d, _) = capsule_cylinder(&[[-5.0, 0.0, 97.0], [5.0, 0.0, 97.0]], 0.15, c, r, z0, z1);
    assert!(d < 0.0, "{d}");
    // Two manholes 3 m apart: 3 − 0.75 − 0.6.
    assert!(close(cylinder_cylinder(([0.0, 0.0], 0.75, 95.0, 100.0), ([3.0, 0.0], 0.6, 96.0, 100.0)), 1.65, 1e-12));
    // Through the network check: a water pipe 1.0 m from another
    // network's manhole is closer than 0.3? No: 1.0 − 0.75 − OD/2 > 0.
    let mut san = net(NetKind::Sanitary, &[[0.0, 0.0], [40.0, 0.0]], (96.0, 95.8));
    san.structures[0].diameter = 1.2;
    san.structures[0].wall = 0.15;
    let w = net(NetKind::Water, &[[-10.0, 1.0], [10.0, 1.0]], (98.5, 98.5));
    let (c, _) = check(&[("San".into(), san.clone()), ("W".into(), w)], None);
    let s: Vec<&Conflict> = c.iter().filter(|c| c.what == "structure").collect();
    assert_eq!(s.len(), 1, "{c:#?}");
    // Water pipe beside S1 at y = 1: its plan clear 1 − 0.75 − OD/2 and
    // it runs above the floor, so the distance is the plan one; 3D clear
    // under 0.3? 1 − 0.75 − ~0.06 = 0.19.
    assert_eq!(s[0].kind, ConflictType::Clearance);
    assert!(s[0].measured > 0.1 && s[0].measured < 0.3, "{}", s[0].measured);
}

#[test]
fn crossing_vertical_clearance_uses_outside_diameters() {
    // Water along x at centre 98.6; sanitary along y crossing above, level
    // invert 99.0.
    let w = net(NetKind::Water, &[[-20.0, 0.0], [20.0, 0.0]], (98.5, 98.5));
    let s = net(NetKind::Sanitary, &[[0.0, -20.0], [0.0, 20.0]], (99.0, 99.0));
    let (wp, sp) = (&w.pipes[0], &s.pipes[0]);
    let w_top = 98.5 + wp.shape.rise() + wp.wall_t();
    let s_bottom = 99.0 - sp.wall_t();
    let expect = s_bottom - w_top;
    assert!(expect > 0.0 && expect < 0.45, "{expect}");
    let nets = [("W".to_owned(), w.clone()), ("San".to_owned(), s.clone())];
    let (c, x) = check(&nets, None);
    // The water pipe is under the sewer: ORDER (water must be above).
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!(c[0].kind, ConflictType::Order);
    assert!(close(c[0].measured, expect, 1e-9), "{} vs {expect}", c[0].measured);
    assert_eq!(c[0].required, 0.45);
    assert!(close(c[0].x, 0.0, 1e-9) && close(c[0].y, 0.0, 1e-9));
    // The crossing list: both inverts and ODs, flagged with the conflict.
    assert_eq!(x.len(), 1);
    assert!(close(x[0].inv_a, 98.5, 1e-9) && close(x[0].inv_b, 99.0, 1e-9), "{:?}", x[0]);
    assert!(close(x[0].a.od, wp.outside_rise(), 1e-12) && close(x[0].angle, 90.0, 1e-9));
    assert!(!x[0].ok && x[0].conflict == c[0].id);
    // Storm instead of sanitary: no order rule; 0.3 m vertical.
    let mut st = s.clone();
    st.set_kind(NetKind::Storm, &Catalog::shipped());
    let (st_b, st_t) = (99.0 - st.pipes[0].wall_t(), 0.0);
    let _ = st_t;
    let (c, x) = check(&[("W".into(), w.clone()), ("St".into(), st.clone())], None);
    let clear = st_b - w_top;
    if clear < 0.3 {
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].kind, ConflictType::Clearance);
        assert!(close(c[0].measured, clear, 1e-9));
        assert_eq!(c[0].direction, "vertical");
    } else {
        assert!(c.is_empty() && x[0].ok);
    }
    // Overlapping: HARD.
    let s2 = net(NetKind::Sanitary, &[[0.0, -20.0], [0.0, 20.0]], (98.55, 98.55));
    let (c, _) = check(&[("W".into(), w), ("San".into(), s2)], None);
    assert_eq!(c[0].kind, ConflictType::Hard);
    assert!(c[0].measured < 0.0);
}

#[test]
fn water_above_sewer_with_room_is_ok_and_below_is_order() {
    let s = net(NetKind::Sanitary, &[[0.0, -20.0], [0.0, 20.0]], (97.0, 97.0));
    // Water 1 m above the sewer's crown: OK.
    let w = net(NetKind::Water, &[[-20.0, 0.0], [20.0, 0.0]], (98.5, 98.5));
    let (c, x) = check(&[("W".into(), w), ("San".into(), s.clone())], None);
    assert!(c.is_empty(), "{c:#?}");
    assert!(x[0].ok && x[0].clear > 0.45);
    // Water 1 m below: ORDER even with room.
    let w = net(NetKind::Water, &[[-20.0, 0.0], [20.0, 0.0]], (95.5, 95.5));
    let (c, _) = check(&[("W".into(), w), ("San".into(), s.clone())], None);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].kind, ConflictType::Order);
    assert!(c[0].measured > 0.45);
    // The rule off: no finding.
    let mut rules = Clearances::generic();
    rules.pair_mut(NetKind::Water, NetKind::Sanitary).water_above = false;
    let w = net(NetKind::Water, &[[-20.0, 0.0], [20.0, 0.0]], (95.5, 95.5));
    let (c, _) = check_nets(&[("W".into(), w), ("San".into(), s)], &Inputs { rules: &rules, ground: None, alignment: None }, true);
    assert!(c.is_empty(), "{c:#?}");
}

#[test]
fn parallel_runs_take_the_horizontal_rule_by_their_length() {
    // Water 2 m beside a sewer for 40 m: under 3 m.
    let s = net(NetKind::Sanitary, &[[0.0, 0.0], [40.0, 0.0]], (97.0, 96.8));
    let w = net(NetKind::Water, &[[0.0, 2.0], [40.0, 2.0]], (98.5, 98.5));
    let (c, _) = check(&[("W".into(), w), ("San".into(), s.clone())], None);
    assert_eq!(c.len(), 1, "{c:#?}");
    assert_eq!((c[0].kind, c[0].direction.as_str()), (ConflictType::Clearance, "horizontal"));
    let hw = |n: &PipeNetwork| n.pipes[0].outside_span() / 2.0;
    let w2 = net(NetKind::Water, &[[0.0, 2.0], [40.0, 2.0]], (98.5, 98.5));
    assert!(close(c[0].measured, 2.0 - hw(&s) - hw(&w2), 1e-9), "{}", c[0].measured);
    assert!(c[0].fix.text.contains("apart in plan"), "{}", c[0].fix.text);
    // A short approach (under 6 m alongside) is not flagged.
    let w = net(NetKind::Water, &[[37.0, 2.0], [60.0, 2.0]], (98.5, 98.5));
    let (c, _) = check(&[("W".into(), w), ("San".into(), s)], None);
    assert!(c.is_empty(), "{c:#?}");
    assert!(close(run_within([0.0, 0.0], [10.0, 0.0], [4.0, 1.0], [20.0, 1.0], 2.0), 6.0 + 3f64.sqrt(), 1e-6));
}

#[test]
fn cover_on_a_sloped_surface() {
    // Ground falls 5% eastwards from 101 at x = 0; a level storm pipe,
    // invert 98: cover = 101 − 0.05x − (98 + rise + wall).
    let g = |x: f64, _y: f64| Some(101.0 - 0.05 * x);
    let mut st = net(NetKind::Storm, &[[0.0, 0.0], [80.0, 0.0]], (98.0, 98.0));
    // Make the start a headwall too so the pipe runs 0 → 80.
    st.structures[0].kind = pipenet::StructKind::Headwall;
    st.structures[0].diameter = 0.0;
    let p = &st.pipes[0];
    let top = 98.0 + p.shape.rise() + p.wall_t();
    let (c, _) = check(&[("St".into(), st.clone())], Some(&g));
    let cover: Vec<&Conflict> = c.iter().filter(|c| c.kind == ConflictType::Cover).collect();
    // Shallow where 101 − 0.05x − top < 0.9: x > (101 − top − 0.9)/0.05;
    // the worst at x = 80.
    assert_eq!(cover.len(), 1, "{c:#?}");
    let k = &cover[0];
    assert_eq!(k.what, "shallow");
    assert!(close(k.x, 80.0, 1e-9) && close(k.measured, 101.0 - 4.0 - top, 1e-9), "{k:?}");
    assert_eq!(k.required, 0.9);
    // The fix: the invert at the nearest end (the outfall) down.
    match &k.fix.action {
        FixAction::Gravity { at_end, invert_after, invert_before, .. } => {
            assert!(*at_end && invert_after < invert_before, "{:?}", k.fix);
        }
        a => panic!("{a:?}"),
    }
    // Deep: the same pipe under a ground 8 m higher.
    let g2 = |x: f64, _y: f64| Some(108.0 - 0.0 * x);
    let (c, _) = check(&[("St".into(), st)], Some(&g2));
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].what, "deep");
    assert!(close(c[0].measured, 108.0 - top, 1e-9) && c[0].required == 6.0);
}

/// A small deterministic random generator.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[test]
fn the_broad_phase_finds_what_brute_force_finds() {
    let mut r = Lcg(42);
    let kinds = [NetKind::Storm, NetKind::Sanitary, NetKind::Water];
    let mut nets = Vec::new();
    for k in 0..30 {
        let kind = kinds[k % 3];
        let n = 2 + (r.next() * 3.0) as usize;
        let mut pts = vec![[r.next() * 150.0, r.next() * 150.0]];
        for _ in 1..n {
            let l = pts[pts.len() - 1];
            pts.push([l[0] + (r.next() - 0.5) * 80.0, l[1] + (r.next() - 0.5) * 80.0]);
        }
        let z = 95.0 + r.next() * 4.0;
        let mut m = net(kind, &pts, (z, z - 0.3));
        for p in &mut m.pipes {
            p.inv_start = 95.0 + r.next() * 4.0;
            p.inv_end = p.inv_start - 0.2;
        }
        nets.push((format!("N{k}"), m));
    }
    let g = |x: f64, y: f64| Some(100.0 + 0.002 * x - 0.003 * y);
    let rules = Clearances::generic();
    let inp = Inputs { rules: &rules, ground: Some(&g), alignment: None };
    let (fast, _) = check_nets(&nets, &inp, true);
    let (slow, _) = check_nets(&nets, &inp, false);
    assert!(fast.iter().filter(|c| c.kind != ConflictType::Cover).count() > 5, "a test set with clashes: {}", fast.len());
    assert_eq!(finding_keys(&fast), finding_keys(&slow));
    // The candidate pairs too, and every true near pair is a candidate.
    let parts: Vec<Part> = nets.iter().enumerate().flat_map(|(k, (_, n))| parts_of(k, n)).collect();
    let (a, b) = (candidate_pairs(&parts, rules.reach(), true), candidate_pairs(&parts, rules.reach(), false));
    assert_eq!(a, b);
}

#[test]
fn a_water_fix_dry_run_applied_clears_the_crossing() {
    // A water pipe 0.25 m under a storm pipe (needs 0.3): lower it.
    let mut st = net(NetKind::Storm, &[[0.0, -30.0], [0.0, 30.0]], (98.8, 98.6));
    st.structures[0].kind = pipenet::StructKind::Headwall;
    st.structures[0].diameter = 0.0;
    let mut w = net(NetKind::Water, &[[-50.0, 0.0], [50.0, 0.0]], (98.0, 98.0));
    let st_bottom = 98.7 - st.pipes[0].wall_t();
    let wi = st_bottom - 0.25 - (w.pipes[0].shape.rise() + w.pipes[0].wall_t());
    w.pipes[0].inv_start = wi;
    w.pipes[0].inv_end = wi;
    let (c, _) = check(&[("W".into(), w.clone()), ("St".into(), st.clone())], None);
    let k = c.iter().find(|c| c.what == "crossing").unwrap_or_else(|| panic!("{c:#?}"));
    let FixAction::Water { pipe, from, to, dz, bends, bend_count, invert_before, invert_after, .. } = k.fix.action.clone() else { panic!("{:?}", k.fix) };
    assert_eq!(pipe, "P1");
    assert!(dz < 0.0 && dz.abs() >= k.required - k.measured, "{dz}");
    assert!(close(invert_after - invert_before, dz, 1e-9));
    assert_eq!((bends, bend_count), (45.0, 4));
    assert!(from < 50.0 && to > 50.0, "{from} {to}");
    // Hunt 3: both networks have a P1, so the fix says whose it lowers.
    assert!(k.fix.text.starts_with("lower water pipe P1 of 'W' by "), "{}", k.fix.text);
    // With no other P1 in the check the pipe's name is enough.
    let mut other = st.clone();
    other.pipes[0].id = "S9".into();
    let (alone, _) = check(&[("W".into(), w.clone()), ("St".into(), other)], None);
    let alone = alone.iter().find(|c| c.what == "crossing").unwrap();
    assert!(alone.fix.text.starts_with("lower water pipe P1 by "), "{}", alone.fix.text);
    // Apply it as RD_WATERLOWER would, then check again: cleared.
    let mut w2 = w.clone();
    waternet::lower_pipe(&mut w2, 0, from, to, Lower::By(dz), bends, &|_, _| None).unwrap();
    let (c, x) = check(&[("W".into(), w2), ("St".into(), st)], None);
    assert!(c.is_empty(), "{c:#?}");
    assert!(x[0].ok && x[0].clear >= 0.3, "{:?}", x[0]);
}

#[test]
fn a_gravity_fix_that_breaks_the_minimum_slope_says_so() {
    // Sanitary 200 mm at 0.51% and a storm pipe crossing 0.1 m above it,
    // 5 m from the sanitary's upstream manhole.
    let mut san = net(NetKind::Sanitary, &[[0.0, 0.0], [40.0, 0.0]], (98.0, 97.8));
    san.rules.min_slope = 0.005;
    san.rules.min_slope_by_d.clear();
    let len = san.length(0);
    let s0 = san.slope(0);
    assert!(s0 > 0.005, "{s0} over {len}");
    let sp = &san.pipes[0];
    let x = 5.0;
    let u = (x - 0.6 - 0.0) / len;
    let z_top = 98.0 - (0.2 / len) * (x - san.structures[0].diameter / 2.0) + sp.shape.rise() + sp.wall_t();
    let _ = u;
    let mut st = net(NetKind::Storm, &[[x, -30.0], [x, 30.0]], (0.0, 0.0));
    st.structures[0].kind = pipenet::StructKind::Headwall;
    st.structures[0].diameter = 0.0;
    st.rules.min_slope = 0.005;
    let w = st.pipes[0].wall_t();
    let inv = z_top + 0.1 + w;
    st.pipes[0].inv_start = inv + 0.0001;
    st.pipes[0].inv_end = inv - 0.0001;
    let (c, _) = check(&[("San".into(), san), ("St".into(), st)], None);
    let k = c.iter().find(|c| c.what == "crossing").unwrap_or_else(|| panic!("{c:#?}"));
    assert_eq!(k.kind, ConflictType::Clearance);
    assert!(close(k.measured, 0.1, 1e-6), "{}", k.measured);
    let FixAction::Gravity { breaks, slope_after, .. } = &k.fix.action else { panic!("{:?}", k.fix) };
    let b = breaks.as_ref().expect("both choices break the slope");
    assert!(b.contains("under the minimum"), "{b}");
    assert!(*slope_after < 0.005);
    assert!(k.fix.text.contains("BREAKS the slope rules"), "{}", k.fix.text);
    // Both networks have a P1 here too: the gravity fix names its network.
    let FixAction::Gravity { network, .. } = &k.fix.action else { unreachable!() };
    assert!(k.fix.text.contains(&format!(" the invert of pipe P1 of '{network}' at ")), "{}", k.fix.text);
    assert_eq!(fix_text(&k.fix.action).split(" at ").next().map(|t| t.ends_with("pipe P1's invert")), Some(true), "{}", fix_text(&k.fix.action));
}

#[test]
fn rules_table_round_trips_and_is_labelled_generic() {
    let g = Clearances::generic();
    assert!(g.note.contains("Typical") && g.note.contains("RD_CONFLICTS RULES"));
    let ws = g.pair(NetKind::Sanitary, NetKind::Water);
    assert_eq!((ws.horizontal, ws.vertical, ws.water_above), (3.0, 0.45, true));
    assert_eq!(g.pair(NetKind::Storm, NetKind::Sanitary).vertical, 0.3);
    let back: Clearances = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
    assert_eq!(back, g);
    let mut bad = g.clone();
    bad.cover_mut(NetKind::Water).min = 5.0;
    assert!(bad.check().is_err());
}

#[test]
fn reports_list_the_conflicts_and_every_crossing() {
    let w = net(NetKind::Water, &[[-20.0, 0.0], [20.0, 0.0]], (95.5, 95.5));
    let s = net(NetKind::Sanitary, &[[0.0, -20.0], [0.0, 20.0]], (97.0, 97.0));
    let st = net(NetKind::Storm, &[[10.0, -20.0], [10.0, 20.0]], (98.0, 98.0));
    let (conflicts, crossings) = check(&[("W".into(), w), ("San".into(), s), ("St".into(), st)], None);
    let set = ConflictSet { networks: vec!["W".into(), "San".into(), "St".into()], conflicts, crossings, rules_note: GENERIC_NOTE.into(), ..Default::default() };
    let m = crate::report_sources::Meta::new("P", "2026-11-15");
    let csv = interference_out::conflicts_table(&m, &set, false).to_csv();
    assert!(csv.contains("ORDER") && csv.contains("W pipe P1") && csv.contains("San pipe P1"), "{csv}");
    assert!(interference_out::conflicts_table(&m, &set, false).to_html().contains("Typical default clearances"));
    let x = interference_out::crossings_table(&m, &set, true).to_csv();
    // Two crossings: water–sanitary (conflict) and water–storm (OK).
    assert!(x.contains("OK") && x.contains("conflict C1"), "{x}");
    assert!(interference_out::crossings_table(&m, &set, true).to_html().contains("OUT OF DATE"));
    assert_eq!(set.crossings.len(), 2);
}
