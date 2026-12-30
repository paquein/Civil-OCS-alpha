// SPDX-License-Identifier: GPL-3.0-or-later
//! H4 pipe networks: Manning full and partly full against hand
//! calculations, normal and critical depth, inverts by the cover, slope
//! and drop rules on synthetic ground, flows and the HGL of a 3-pipe
//! network (K losses, surcharge, flooding), design sizing, the files and
//! the reports.

use super::design::circular_diameter;
use super::pipe_out::*;
use super::pipecalc::*;
use super::pipenet::*;
use super::Units;
use crate::project::Project;
use crate::test_support::TempDir;

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

const G: f64 = 9.81;

/// Manning by hand for a circle filled to `y`.
fn circle_q(d: f64, n: f64, s: f64, y: f64) -> f64 {
    let th = 2.0 * (1.0 - 2.0 * y / d).acos();
    let a = d * d * (th - th.sin()) / 8.0;
    let p = d * th / 2.0;
    a * (a / p).powf(2.0 / 3.0) * s.sqrt() / n
}

#[test]
fn single_pipe_full_and_half_full_capacity_match_manning_by_hand() {
    let (d, n, s) = (0.6, 0.013, 0.01);
    let shape = PipeShape::Circular { d };
    // A = π·0.6²/4 = 0.282743 m², R = D/4 = 0.15 m.
    let a = std::f64::consts::PI * 0.36 / 4.0;
    let q = a * 0.15f64.powf(2.0 / 3.0) * 0.1 / 0.013;
    assert_close!(q, 0.61403, 5e-5);
    assert_close!(q_full(&shape, n, s), q, 1e-9);
    // Half full: same R, half the area, half the flow.
    assert_close!(q_at(&shape, n, s, 0.3), q / 2.0, 1e-9);
    // Above the crown the pipe is full.
    assert_close!(q_at(&shape, n, s, 0.9), q, 1e-12);
    // The open-channel peak, ~1.076 Qfull near 0.938 D.
    assert_close!(q_max_open(&shape, n, s) / q, 1.0757, 2e-3);
    // A box: 1.2 x 0.6 full, A 0.72, P 3.6.
    let b = PipeShape::Box { span: 1.2, rise: 0.6 };
    assert_close!(q_full(&b, n, s), 0.72 * 0.2f64.powf(2.0 / 3.0) * 0.1 / n, 1e-9);
    assert_close!(q_at(&b, n, s, 0.3), 0.36 * (0.36f64 / 1.8).powf(2.0 / 3.0) * 0.1 / n, 1e-9);
}

#[test]
fn partly_full_depth_for_a_flow_and_critical_depth() {
    let (d, n, s) = (0.6, 0.013, 0.005);
    let shape = PipeShape::Circular { d };
    for y in [0.05, 0.25, 0.3, 0.45, 0.55] {
        let q = circle_q(d, n, s, y);
        assert_close!(normal_depth(&shape, n, s, q).unwrap(), y, 1e-7);
    }
    // More than the open-channel peak: no normal depth (surcharged).
    assert!(normal_depth(&shape, n, s, 1.1 * q_max_open(&shape, n, s)).is_none());
    assert!(normal_depth(&shape, n, 0.0, 0.1).is_none());
    assert_eq!(normal_depth(&shape, n, s, 0.0), Some(0.0));
    // Critical depth: Q²T = gA³ at the depth found.
    let q = 0.2;
    let yc = critical_depth(&shape, q);
    let th = 2.0 * (1.0 - 2.0 * yc / d).acos();
    let a = d * d * (th - th.sin()) / 8.0;
    let t = d * (th / 2.0).sin();
    assert_close!(q * q * t / (G * a.powi(3)), 1.0, 1e-8);
    // Box: yc = (q²/(g b²))^(1/3).
    let b = PipeShape::Box { span: 1.5, rise: 1.0 };
    assert_close!(critical_depth(&b, 0.9), (0.81 / (G * 2.25)).cbrt(), 1e-9);
    // A box too small for critical depth below its crown.
    assert_close!(critical_depth(&PipeShape::Box { span: 0.3, rise: 0.3 }, 5.0), 0.3, 1e-12);
    // Normal depth of a box, y = 0.4 in a 1.5 x 1.0.
    let q = 0.6 * (0.6f64 / 2.3).powf(2.0 / 3.0) * s.sqrt() / n;
    assert_close!(normal_depth(&b, n, s, q).unwrap(), 0.4, 1e-7);
}

/// A straight run of structures along x at `xs` (diameter `dia`, the last
/// an outfall), rims from `ground`, pipes of `d` m.
fn run_net(xs: &[f64], dia: f64, d: f64, ground: &dyn Fn(f64, f64) -> Option<f64>) -> PipeNetwork {
    let mut net = PipeNetwork::default();
    net.parts.structure_diameter = dia;
    net.parts.sizes = vec![d];
    let pts: Vec<[f64; 2]> = xs.iter().map(|&x| [x, 0.0]).collect();
    layout_points(&mut net, &pts).unwrap();
    net.rules.min_cover = 1.0;
    assert!(rims_from_ground(&mut net, ground).is_empty());
    net
}

#[test]
fn inverts_follow_the_cover_and_slope_rules_on_a_sloping_surface() {
    // 2% ground: each pipe at the minimum cover at both ends.
    let g2 = |x: f64, _y: f64| Some(100.0 - 0.02 * x);
    let mut net = run_net(&[0.0, 50.0, 100.0, 150.0], 0.0, 0.3, &g2);
    assert_eq!(net.structures.last().unwrap().kind, StructKind::Outfall);
    assert_eq!((net.pipes[0].from.as_str(), net.pipes[0].to.as_str()), ("S1", "S2"));
    assert_eq!(lay_inverts(&mut net, &g2).unwrap(), 3);
    for (i, (up, dn)) in [(98.7, 97.7), (97.7, 96.7), (96.7, 95.7)].into_iter().enumerate() {
        assert_close!(net.pipes[i].inv_start, up, 1e-9);
        assert_close!(net.pipes[i].inv_end, dn, 1e-9);
        assert_close!(net.slope(i), 0.02, 1e-9);
    }
    // Flat ground: the minimum slope (0.5%) from the first pipe's cover.
    let flat = |_: f64, _: f64| Some(100.0);
    let mut net = run_net(&[0.0, 50.0, 100.0], 0.0, 0.3, &flat);
    lay_inverts(&mut net, &flat).unwrap();
    assert_close!(net.pipes[0].inv_start, 98.7, 1e-9);
    assert_close!(net.pipes[0].inv_end, 98.45, 1e-9);
    assert_close!(net.pipes[1].inv_start, 98.45, 1e-9);
    assert_close!(net.pipes[1].inv_end, 98.2, 1e-9);
    // 20% ground: the maximum slope (10%) lowers the upstream invert.
    let steep = |x: f64, _: f64| Some(100.0 - 0.2 * x);
    let mut net = run_net(&[0.0, 50.0], 0.0, 0.3, &steep);
    lay_inverts(&mut net, &steep).unwrap();
    assert_close!(net.pipes[0].inv_end, 88.7, 1e-9);
    assert_close!(net.pipes[0].inv_start, 93.7, 1e-9);
    // A 1 m dip half way lowers both ends together.
    let dip = |x: f64, _: f64| Some(100.0 - 0.02 * x - (1.0 - (x - 25.0).abs() / 12.5).max(0.0));
    let mut net = run_net(&[0.0, 50.0], 0.0, 0.3, &dip);
    lay_inverts(&mut net, &dip).unwrap();
    assert_close!(net.pipes[0].inv_start, 97.7, 1e-9);
    assert_close!(net.pipes[0].inv_end, 96.7, 1e-9);
    // Lengths run between the inside faces (1.2 m manholes: 0.6 each side;
    // the outfall has none).
    let mut net = run_net(&[0.0, 50.0, 100.0], 1.2, 0.3, &g2);
    assert_close!(net.length(0), 48.8, 1e-9);
    assert_close!(net.length(1), 49.4, 1e-9);
    assert_close!(net.centre_length(0), 50.0, 1e-9);
    // A locked pipe keeps its inverts.
    net.pipes[0].locked = true;
    net.pipes[0].inv_start = 90.0;
    net.pipes[0].inv_end = 89.0;
    assert_eq!(lay_inverts(&mut net, &g2).unwrap(), 1);
    assert_eq!((net.pipes[0].inv_start, net.pipes[0].inv_end), (90.0, 89.0));
    // The next one leaves below it (match crowns, same size).
    assert_close!(net.pipes[1].inv_start, 89.0, 1e-9);
}

#[test]
fn the_drop_rules_set_the_outlet_against_the_lowest_inlet() {
    // S1 (300) and S2 (375) into S3, out by a 450 to the outfall S4.
    let flat = |_: f64, _: f64| Some(100.0);
    let mut base = PipeNetwork::default();
    base.parts.structure_diameter = 0.0;
    for (x, y) in [(0.0, 0.0), (0.0, 40.0), (40.0, 0.0), (80.0, 0.0)] {
        let s = base.new_structure(if x > 70.0 { StructKind::Outfall } else { StructKind::Manhole }, x, y);
        base.structures.push(s);
    }
    for (a, b, d) in [("S1", "S3", 0.3), ("S2", "S3", 0.375), ("S3", "S4", 0.45)] {
        let mut p = base.new_pipe(a, b);
        p.shape = PipeShape::Circular { d };
        base.pipes.push(p);
    }
    base.rules.min_cover = 0.5;
    rims_from_ground(&mut base, &flat);
    base.check().unwrap();
    let laid = |rule: DropRule| {
        let mut n = base.clone();
        n.rules.drop = rule;
        lay_inverts(&mut n, &flat).unwrap();
        n
    };
    // Inlet ends: P1 99.2 − 0.005·40 = 99.0; P2 (375) 99.125 − 0.005·56.57.
    let n = laid(DropRule::MatchInverts);
    let p2_end = 100.0 - 0.5 - 0.375 - 0.005 * 40f64.hypot(40.0);
    assert_close!(n.pipes[0].inv_end, 99.0, 1e-9);
    assert_close!(n.pipes[1].inv_end, p2_end, 1e-9);
    let low = p2_end.min(99.0);
    assert_close!(n.pipes[2].inv_start, low, 1e-9);
    let n = laid(DropRule::MatchCrowns);
    assert_close!(n.pipes[2].inv_start, (99.3f64).min(p2_end + 0.375) - 0.45, 1e-9);
    let n = laid(DropRule::Fixed { drop: 0.03 });
    assert_close!(n.pipes[2].inv_start, low - 0.03, 1e-9);
    assert_eq!(DropRule::parse("crowns"), Some(DropRule::MatchCrowns));
    assert_eq!(DropRule::parse("0.05"), Some(DropRule::Fixed { drop: 0.05 }));
    assert_eq!(DropRule::parse("-1"), None);
}

/// S1 → S2 → S3 → O, 50 m apart on 1% ground, 1.2 m manholes with K 0.5,
/// 450 mm concrete pipes, inflows 0.05, 0.03, 0.02 m³/s.
fn three_pipes() -> PipeNetwork {
    let g1 = |x: f64, _: f64| Some(110.0 - 0.01 * x);
    let mut net = run_net(&[0.0, 50.0, 100.0, 150.0], 1.2, 0.45, &g1);
    for (s, q) in net.structures.iter_mut().zip([0.05, 0.03, 0.02]) {
        s.inflow = q;
    }
    for p in &mut net.pipes {
        p.shape = PipeShape::Circular { d: 0.45 };
    }
    lay_inverts(&mut net, &g1).unwrap();
    net
}

#[test]
fn three_pipe_network_accumulates_flows_and_carries_k_losses_up_the_hgl() {
    let mut net = three_pipes();
    let (qp, qs) = flows(&net, &|_| 0.0).unwrap();
    assert_eq!(qp.len(), 3);
    for (a, b) in qp.iter().zip([0.05, 0.08, 0.10]) {
        assert_close!(*a, b, 1e-12);
    }
    assert_close!(qs[3], 0.10, 1e-12);
    // The hook adds runoff per structure.
    let (qp, _) = flows(&net, &|s| if s.id == "S2" { 0.5 } else { 0.0 }).unwrap();
    assert_close!(qp[2], 0.60, 1e-12);

    // Surcharged: a tailwater at 105 m (every crown is below 109).
    // Pressure flow all the way: HGL_up = HGL_dn + Sf_full·L, and each
    // structure's pool sits at the outlet's EGL plus K·V²/2g (HEC-22).
    net.tailwater = Tailwater::KnownWs { ws: 109.5 };
    let r = analyse("N", &net, "h").unwrap();
    let (af, pf) = PipeShape::Circular { d: 0.45 }.full();
    let rf = af / pf;
    let sf = |q: f64| (q * 0.013 / (af * rf.powf(2.0 / 3.0))).powi(2);
    let hv = |q: f64| (q / af).powi(2) / (2.0 * G);
    let lens = [48.8, 48.8, 49.4];
    let qs = [0.05, 0.08, 0.10];
    let mut h = 109.5;
    let mut expect_struct = Vec::new();
    for i in (0..3).rev() {
        assert_close!(r.pipes[i].hgl_dn, h, 1e-9);
        h += sf(qs[i]) * lens[i];
        assert_close!(r.pipes[i].hgl_up, h, 1e-9);
        assert_close!(r.pipes[i].egl_up, h + hv(qs[i]), 1e-9);
        h += 1.5 * hv(qs[i]);
        expect_struct.push(h);
        assert!(r.pipes[i].surcharged, "{:?}", r.pipes[i]);
        assert!(r.pipes[i].flags.iter().any(|f| f.starts_with("surcharged")));
        assert!(r.pipes[i].hgl_up > r.pipes[i].inv_up + 0.45);
    }
    for (k, s) in ["S3", "S2", "S1"].iter().enumerate() {
        let st = r.structure(s).unwrap();
        assert_close!(st.hgl.unwrap(), expect_struct[k], 1e-9);
        assert_close!(st.loss, 0.5 * hv(qs[2 - k]), 1e-12);
        // Rims 110, 109.5, 109: S2 and S3 flood, S1 keeps its freeboard.
        assert_eq!(st.flags.is_empty(), *s == "S1", "{s}: {:?}", st.flags);
    }
    assert!(r.structure("S2").unwrap().flags[0].starts_with("flooding"));
    assert!(r.violations.iter().any(|v| v.object == "structure" && v.id == "S3"));
    assert_close!(r.structure("O").map_or(0.0, |s| s.q), 0.0, 0.0);

    // Free surface: normal depth at the outfall stays normal depth up a
    // uniform pipe (corrugated metal, n 0.024: subcritical at 1%); no
    // surcharge, no structure flags.
    net.tailwater = Tailwater::Normal;
    for p in &mut net.pipes {
        p.n = 0.024;
    }
    let r = analyse("N", &net, "h").unwrap();
    let p3 = &r.pipes[2];
    let yn = p3.normal_depth.unwrap();
    assert_close!(p3.depth_dn, yn, 1e-9);
    assert_close!(p3.depth_up, yn, 2e-4);
    assert!(!p3.surcharged);
    // About the 1% ground (the faces sit below the rims at the centres).
    assert_close!(p3.slope, 0.01, 2e-4);
    assert_close!(p3.q_full, q_full(&PipeShape::Circular { d: 0.45 }, 0.024, p3.slope), 1e-12);
    assert!(p3.fill.unwrap() < 0.8 && p3.froude.unwrap() > 0.0);
    // The structure's level starts the pipe upstream when it is above
    // critical depth there.
    let s3 = r.structure("S3").unwrap();
    assert_close!(s3.hgl.unwrap(), p3.egl_up + 0.5 * p3.velocity_at_up_sq() / (2.0 * G), 1e-6);
    assert_close!(s3.egl.unwrap(), s3.hgl.unwrap(), 1e-12);
    // A well-behaved network: no structure flags at all.
    assert!(r.structures.iter().all(|s| s.flags.is_empty()), "{:?}", r.structures);
}

#[test]
fn the_egl_never_rises_across_a_structure_in_ordinary_networks() {
    // Pressure flow, free surface (normal and free outfall), with flows
    // that grow downstream (outlets faster than inlets): each inlet's EGL
    // at its downstream end is at or above its structure's EGL, no flag.
    let mut net = three_pipes();
    for tw in [Tailwater::KnownWs { ws: 109.5 }, Tailwater::Normal, Tailwater::Free] {
        net.tailwater = tw;
        let r = analyse("N", &net, "h").unwrap();
        for s in &r.structures {
            assert!(s.flags.iter().all(|f| !f.starts_with("EGL")), "{tw:?} {}: {:?}", s.id, s.flags);
        }
        for (i, p) in r.pipes.iter().enumerate() {
            if let Some(st) = r.structure(&p.to).filter(|_| i < 2) {
                assert!(p.egl_dn >= st.egl.unwrap() - 1e-9, "{tw:?} {}: {} < {:?}", p.id, p.egl_dn, st.egl);
                assert!(p.hgl_dn >= st.hgl.unwrap() - 1e-9);
            }
        }
    }
}

/// S1..S4 → O on a 4-structure network: mild 0.5–1% slopes, flows that
/// grow downstream, mixed sizes and K losses (0.15 to 1.0).
#[test]
fn a_typical_four_structure_network_has_no_egl_flag() {
    let g1 = |x: f64, _: f64| Some(120.0 - 0.007 * x);
    let mut net = run_net(&[0.0, 60.0, 120.0, 180.0, 240.0], 1.2, 0.45, &g1);
    for (s, (q, k)) in net.structures.iter_mut().zip([(0.04, 1.0), (0.06, 0.5), (0.05, 0.15), (0.08, 0.5)]) {
        s.inflow = q;
        s.loss = LossMethod::Standard { k };
    }
    for (p, d) in net.pipes.iter_mut().zip([0.375, 0.45, 0.525, 0.6]) {
        p.shape = PipeShape::Circular { d };
    }
    lay_inverts(&mut net, &g1).unwrap();
    for tw in [Tailwater::Free, Tailwater::Normal] {
        net.tailwater = tw;
        let r = analyse("N", &net, "h").unwrap();
        assert!(r.violations.iter().all(|v| !v.text.starts_with("EGL")), "{tw:?}: {:?}", r.violations);
        // The EGL falls monotonically from S1 to the outfall.
        let e: Vec<f64> = ["S1", "S2", "S3", "S4"].iter().map(|s| r.structure(s).unwrap().egl.unwrap()).collect();
        assert!(e.windows(2).all(|w| w[1] < w[0]), "{tw:?}: {e:?}");
    }
}

#[test]
fn a_real_egl_rise_is_flagged_and_clamped_to_the_inlet_egl() {
    // A constructed anomaly: a structure EGL 0.12 m above its best inlet.
    assert_eq!(egl_rise(Some(100.32), Some(100.2)).map(|(r, c)| ((r * 1e6).round() / 1e6, c)), Some((0.12, 100.2)));
    assert_eq!(egl_rise(Some(100.2), Some(100.2)), None);
    assert_eq!(egl_rise(Some(100.0), Some(100.2)), None);
    assert_eq!(egl_rise(Some(100.0), None), None);
    assert_eq!(egl_rise(None, Some(1.0)), None);
}

trait UpVelocity {
    fn velocity_at_up_sq(&self) -> f64;
}

impl UpVelocity for PipeResult {
    /// V² at the upstream end, from the EGL and HGL there.
    fn velocity_at_up_sq(&self) -> f64 {
        (self.egl_up - self.hgl_up) * 2.0 * G
    }
}

#[test]
fn a_free_outfall_takes_critical_depth_and_a_steep_pipe_carries_it_up() {
    let shape = PipeShape::Circular { d: 0.45 };
    let yc = critical_depth(&shape, 0.1);
    // Mild 0.2% pipe: critical at the brink, rising towards normal depth.
    let f = pipe_flow(&shape, 0.013, 200.0, 100.4, 100.0, 0.1, None);
    assert_close!(f.h_dn, 100.0 + yc, 1e-9);
    let yn = normal_depth(&shape, 0.013, 0.002, 0.1).unwrap();
    assert!(yn > yc);
    assert!(f.h_up - 100.4 > yc && f.h_up - 100.4 <= yn + 1e-3, "{f:?}");
    assert!(!f.critical_up);
    // Steep 5%: critical at both ends.
    let f = pipe_flow(&shape, 0.013, 40.0, 102.0, 100.0, 0.1, None);
    assert!(f.critical_up);
    assert_close!(f.h_up, 102.0 + yc, 1e-9);
    // No flow: the level is flat.
    let f = pipe_flow(&shape, 0.013, 40.0, 102.0, 100.0, 0.0, Some(101.0));
    assert_eq!((f.h_dn, f.h_up), (101.0, 102.0));
}

#[test]
fn design_picks_the_smallest_standard_size_and_never_shrinks_downstream() {
    // 2% ground, structures without width, match crowns: every pipe lies
    // at 2% whatever its size, so the fill-rule answer is the smallest
    // standard diameter over Chow's diameter for y/D = 0.8. The HGL stage
    // then upsizes the lower two: at 2% they run fast (0.375 m: ~2.2 m/s)
    // and the pool at their upstream structure (outlet EGL + K·V²/2g)
    // stands above the crown of the pipe coming in (crowns match). Larger,
    // they run slower and shallower and nothing surcharges.
    let g2 = |x: f64, _: f64| Some(100.0 - 0.02 * x);
    let mut net = run_net(&[0.0, 60.0, 120.0, 180.0], 0.0, 0.3, &g2);
    net.parts = PartsList { structure_diameter: 0.0, ..PartsList::default() };
    for (s, q) in net.structures.iter_mut().zip([0.05, 0.15, 0.4]) {
        s.inflow = q;
    }
    let notes = design(&mut net, &g2).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let sizes = PartsList::default().sizes;
    for (i, q) in [0.05, 0.2, 0.6].into_iter().enumerate() {
        let need = circular_diameter(q, 0.013, 0.02, 0.8, &Units::si()).unwrap();
        let expect = sizes.iter().copied().find(|d| *d >= need).unwrap();
        assert!(net.pipes[i].shape.rise() >= expect - 1e-12, "{i}: {} < {expect}", net.pipes[i].shape.rise());
        assert_close!(net.slope(i), 0.02, 1e-9);
    }
    let picked: Vec<f64> = net.pipes.iter().map(|p| p.shape.rise()).collect();
    assert_eq!(picked, vec![0.3, 0.525, 0.825]);
    let r = analyse("N", &net, "h").unwrap();
    assert!(r.pipes.iter().all(|p| !p.surcharged), "{:?}", r.pipes);
    // A steep pipe downstream of a flat one, the same flow: Chow's size
    // there is smaller, but it keeps the upstream size.
    let ground = |x: f64, _: f64| Some(if x <= 100.0 { 100.0 - 0.005 * x } else { 99.5 - 0.08 * (x - 100.0) });
    let mut net = run_net(&[0.0, 100.0, 150.0], 0.0, 0.3, &ground);
    net.parts = PartsList { structure_diameter: 0.0, ..PartsList::default() };
    net.structures[0].inflow = 0.3;
    design(&mut net, &ground).unwrap();
    let (d1, d2) = (net.pipes[0].shape.rise(), net.pipes[1].shape.rise());
    let alone = circular_diameter(0.3, 0.013, net.slope(1), 0.8, &Units::si()).unwrap();
    assert!(alone < d1 - 0.075, "{alone} vs {d1}");
    assert_eq!(d2, d1);
    // A fixed size stays.
    net.pipes[1].fixed_size = true;
    net.pipes[1].shape = PipeShape::Circular { d: 1.5 };
    design(&mut net, &ground).unwrap();
    assert_eq!(net.pipes[1].shape.rise(), 1.5);
    // Too much flow for the largest size: a note, the largest size.
    net.structures[0].inflow = 20.0;
    let notes = design(&mut net, &ground).unwrap();
    assert_eq!(net.pipes[0].shape.rise(), 1.5);
    assert!(notes[0].contains("does not carry"), "{notes:?}");
}

#[test]
fn rule_violations_are_flagged() {
    let flat = |_: f64, _: f64| Some(100.0);
    let mut net = run_net(&[0.0, 150.0], 0.0, 0.3, &flat);
    lay_inverts(&mut net, &flat).unwrap();
    net.structures[0].inflow = 0.001;
    net.pipes[0].inv_end = net.pipes[0].inv_start + 0.1;
    let r = analyse("N", &net, "").unwrap();
    let f = r.pipes[0].flags.join(" | ");
    assert!(f.contains("adverse"), "{f}");
    assert!(f.contains("length 150.0 m over the maximum 120.0 m"), "{f}");
    assert!(f.contains("cover 0.90 m at the downstream end under"), "{f}");
    // Velocity: too slow on the minimum slope with a trickle.
    net.pipes[0].inv_end = net.pipes[0].inv_start - 0.75;
    let r = analyse("N", &net, "").unwrap();
    assert!(r.pipes[0].flags.iter().any(|f| f.starts_with("velocity") && f.contains("under")), "{:?}", r.pipes[0].flags);
    assert!(r.violations.iter().all(|v| v.object == "pipe"));
    // A loop and two outlets are refused.
    let mut bad = net.clone();
    let back = bad.new_pipe("S2", "S1");
    bad.pipes.push(back);
    assert!(bad.check().unwrap_err().contains("loop") || bad.check().unwrap_err().contains("outlet"));
    let mut two = net.clone();
    let s = two.new_structure(StructKind::Manhole, 0.0, 50.0);
    two.structures.push(s);
    let p = two.new_pipe("S1", "S3");
    two.pipes.push(p);
    assert!(two.check().unwrap_err().contains("2 outlet pipes"));
}

#[test]
fn network_json_round_trips_and_files_mark_results_out_of_date() {
    let mut net = three_pipes();
    net.surface = "EG".into();
    net.alignment = "Main".into();
    net.tailwater = Tailwater::KnownWs { ws: 101.25 };
    net.rules.drop = DropRule::Fixed { drop: 0.03 };
    net.structures[1].kind = StructKind::InletCurb;
    net.structures[1].loss = LossMethod::None;
    net.structures[1].rim_auto = false;
    net.pipes[1].shape = PipeShape::Box { span: 0.9, rise: 0.6 };
    net.pipes[1].locked = true;
    net.pipes[2].fixed_size = true;
    let back = PipeNetwork::from_json(&net.to_json()).unwrap();
    assert_eq!(back, net);
    // Defaults fill a sparse file.
    let sparse = PipeNetwork::from_json(r#"{"structures":[{"id":"A","x":1,"y":2}],"pipes":[]}"#).unwrap();
    assert_eq!(sparse.rules, Rules::default());
    assert!(sparse.structures[0].rim_auto);
    assert_eq!(sparse.structures[0].loss, LossMethod::Standard { k: 0.5 });

    let t = TempDir::new("pipenet-files");
    let p = Project::new("P", t.path());
    net.surface.clear();
    let path = save_network(&p.dir, "Storm 1", &net).unwrap();
    assert!(path.ends_with("hydraulics/pipes/Storm 1.json"));
    assert_eq!(network_names(&p.dir), vec!["Storm 1".to_owned()]);
    assert_eq!(find_network(&p.dir, "storm_1").as_deref(), Some("Storm 1"));
    let (real, loaded) = load_network(&p.dir, "STORM 1").unwrap();
    assert_eq!((real.as_str(), &loaded), ("Storm 1", &net));
    assert!(check_network_name("a/b").is_ok() && check_network_name("x.results").is_err());
    assert_eq!(out_of_date(&p, "Storm 1"), None);
    let r = analyse(&real, &loaded, &inputs_hash(&p, &loaded)).unwrap();
    save_results(&p.dir, &real, &r).unwrap();
    assert_eq!(network_names(&p.dir).len(), 1, "results are not a network");
    assert_eq!(load_results(&p.dir, &real).unwrap(), r);
    assert_eq!(out_of_date(&p, "Storm 1"), Some(false));
    let mut changed = loaded.clone();
    changed.structures[0].inflow = 0.07;
    save_network(&p.dir, &real, &changed).unwrap();
    assert_eq!(out_of_date(&p, "Storm 1"), Some(true));
    // A bad network is not saved.
    let mut bad = changed.clone();
    bad.pipes[0].to = "nowhere".into();
    assert!(save_network(&p.dir, &real, &bad).is_err());
    let moved = delete_network(&p.dir, &real).unwrap();
    assert!(moved.is_file() && network_names(&p.dir).is_empty());
    assert!(pipes_dir(&p.dir).join("deleted").join("Storm 1.results.json").is_file());
}

#[test]
fn reports_list_pipes_structures_and_violations() {
    let mut net = three_pipes();
    net.tailwater = Tailwater::KnownWs { ws: 109.5 };
    let r = analyse("Storm", &net, "").unwrap();
    let m = crate::report_sources::Meta::new("P", "2026-11-15");
    let pipes = pipe_table(&m, &r, true);
    assert_eq!(pipes.title, "Pipe Network Pipes");
    assert_eq!(pipes.columns.len(), 25);
    assert_eq!(pipes.len(), 3);
    assert!(pipes.header.iter().any(|(k, v)| k == "Status" && v.contains("OUT OF DATE")));
    let st = structure_table(&m, &r, false);
    assert_eq!(st.len(), 4);
    let v = violations_table(&m, &r, false);
    assert_eq!(v.len(), r.violations.len());
    assert!(r.violations.len() >= 4);
}

#[test]
fn layout_along_an_alignment_spaces_structures_and_offsets_them() {
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::{Alignment, AlignmentData};
    use crate::Point;
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 200.0), None)];
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let stations = spaced_stations(0.0, 200.0, 75.0).unwrap();
    assert_eq!(stations, vec![0.0, 75.0, 150.0, 200.0]);
    assert_eq!(spaced_stations(200.0, 0.0, 100.0).unwrap(), vec![200.0, 100.0, 0.0]);
    assert!(spaced_stations(0.0, 10.0, 0.0).is_err());
    // 3 m right of an alignment running east: y = −3.
    let pts = alignment_points(&a, &stations, 3.0).unwrap();
    for (p, s) in pts.iter().zip(&stations) {
        assert_close!(p[0], *s, 1e-9);
        assert_close!(p[1], -3.0, 1e-9);
    }
    let mut net = PipeNetwork::default();
    layout_points(&mut net, &pts).unwrap();
    assert_eq!(net.structures.len(), 4);
    assert_eq!(net.pipes.len(), 3);
    assert_eq!(net.pipes[2].to, "S4");
    assert_eq!(net.structures[3].diameter, 0.0);
    assert_eq!(net.structures[0].diameter, 1.2);
    assert_eq!(net.pipes[0].shape, PipeShape::Circular { d: 0.3 });
    assert!(layout_points(&mut net, &pts[..1]).is_err());
}

/// Night follow-up (2026-11-15): "DESIGN jumps 450 -> 675 mm". No size is
/// skipped and none is grown two steps at once: the jump is the HGL stage.
/// The same 0.3 m³/s down a 2% run needs 406 mm by the fill rule (450 mm
/// standard) in every pipe, but with crowns matched the pool in each
/// structure (the outlet's EGL plus K·V²/2g, ~0.4 m of velocity head at
/// 2.8 m/s) stands above the crown of the 450 mm pipe coming in. Every
/// size below the one DESIGN picks still leaves it surcharged; that one
/// does not.
#[test]
fn design_jumps_past_450_mm_because_the_structure_pool_surcharges_the_inlet() {
    let sizes = PartsList::default().sizes;
    assert!([0.45, 0.525, 0.6, 0.675].iter().all(|d| sizes.contains(d)), "{sizes:?}");
    let g2 = |x: f64, _: f64| Some(100.0 - 0.02 * x);
    let build = || {
        let mut net = run_net(&[0.0, 60.0, 120.0, 180.0], 0.0, 0.3, &g2);
        net.parts = PartsList { structure_diameter: 0.0, ..PartsList::default() };
        net.structures[0].inflow = 0.3;
        net
    };
    let need = circular_diameter(0.3, 0.013, 0.02, 0.8, &Units::si()).unwrap();
    assert!(need > 0.375 && need < 0.45, "{need}");
    let mut net = build();
    assert!(design(&mut net, &g2).unwrap().is_empty());
    let picked: Vec<f64> = net.pipes.iter().map(|p| p.shape.rise()).collect();
    assert_eq!(picked[0], 0.45, "the first pipe keeps the fill-rule size");
    let lower = picked[1];
    assert!(lower > 0.45 && picked[2] == lower, "{picked:?}");
    assert!(analyse("N", &net, "h").unwrap().pipes.iter().all(|p| !p.surcharged));
    // Each smaller standard size for the lower pipes leaves P1 surcharged
    // by the pool at S2: DESIGN grew them one size a round, no further.
    let smaller: Vec<f64> = sizes.iter().copied().filter(|d| *d >= 0.45 && *d < lower).collect();
    assert!(!smaller.is_empty());
    for d in smaller {
        let mut net = build();
        for p in &mut net.pipes {
            p.shape = PipeShape::Circular { d: if p.id == "P1" { 0.45 } else { d } };
            p.fixed_size = true;
        }
        for i in net.order().unwrap() {
            lay_pipe(&mut net, i, &g2);
        }
        let r = analyse("N", &net, "h").unwrap();
        let p1 = r.pipe("P1").unwrap();
        let s2 = r.structure("S2").unwrap();
        assert!(p1.surcharged && p1.hgl_dn > p1.inv_dn + 0.45, "{d}: {p1:?}");
        assert!(s2.hgl.is_some_and(|h| h > p1.inv_dn + 0.45), "{d}: pool {:?}", s2.hgl);
    }
}

/// Night follow-up: network names take any character, saved under the
/// shared escaped file stem with the name kept in the file; only a real
/// collision (another network in the same file) is refused. Structure and
/// pipe ids keep : * / spaces; only a comma or = is refused.
#[test]
fn network_names_escape_like_other_objects_and_only_file_collisions_are_refused() {
    let t = TempDir::new("pipe-names");
    let p = Project::new("P", t.path());
    let mut net = PipeNetwork::default();
    layout_points(&mut net, &[[0.0, 0.0], [10.0, 0.0]]).unwrap();
    for n in ["A:B", "Storm/West", "CON", "x?"] {
        assert_eq!(check_network_name(n).unwrap(), n);
        save_network(&p.dir, n, &net).unwrap();
    }
    assert_eq!(network_names(&p.dir), vec!["A:B", "CON", "Storm/West", "x?"]);
    assert!(network_path(&p.dir, "CON").ends_with("CON_.json"));
    assert_eq!(load_network(&p.dir, "storm/west").unwrap().0, "Storm/West");
    // The same name again is the same network; A*B shares
    // A:B's file and is refused, naming it.
    save_network(&p.dir, "A:B", &net).unwrap();
    let e = save_network(&p.dir, "A*B", &net).unwrap_err();
    assert!(e.contains("'A:B'") && e.contains("A_B.json"), "{e}");
    assert_eq!(load_network(&p.dir, "a:b").unwrap().0, "A:B");
    assert!(check_network_name("x.results").is_err() && check_network_name("x?.results").is_err() && check_network_name(" ").is_err());
    // Ids.
    net.structures[0].id = "MH 1/A".into();
    net.pipes[0].from = "MH 1/A".into();
    net.pipes[0].id = "P:1*".into();
    net.check().unwrap();
    assert_eq!(net.struct_index("mh_1/a"), Some(0));
    assert_eq!(net.pipe_index("p:1*"), Some(0));
    for bad in ["S,1", "S=1", ""] {
        let mut n = net.clone();
        n.pipes[0].id = bad.into();
        assert!(n.check().is_err(), "{bad}");
    }
}

/// Night follow-up: a new network's default surface is existing ground
/// (by name or description), else the first that is not a grading or a
/// volume surface.
#[test]
fn the_default_surface_skips_gradings_and_volume_surfaces() {
    use crate::surface::{Definition, SurfaceData, Tin};
    let s = |name: &str, definition: Definition, desc: Option<&str>| SurfaceData {
        name: name.into(),
        desc: desc.map(str::to_owned),
        definition,
        style: Default::default(),
        edits: vec![],
        boundaries: vec![],
        base: None,
        tin: Tin::default(),
    };
    let pad = s("Pad 1", Definition::Grading { grading: "Pad 1".into() }, None);
    let vol = s("Cut Fill", Definition::TinVolume { base: "A".into(), comparison: "B".into() }, None);
    let design = s("Design", Definition::Tin, None);
    let eg = s("EG", Definition::Tin, None);
    let survey = s("Survey 2024", Definition::Tin, Some("Existing ground survey"));
    assert_eq!(default_surface(&[pad.clone(), vol.clone(), design.clone()]).as_deref(), Some("Design"));
    assert_eq!(default_surface(&[pad.clone(), design.clone(), eg]).as_deref(), Some("EG"));
    assert_eq!(default_surface(&[design, survey]).as_deref(), Some("Survey 2024"));
    assert_eq!(default_surface(&[pad, vol]), None);
    assert_eq!(default_surface(&[]), None);
}

