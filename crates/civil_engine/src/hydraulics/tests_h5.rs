// SPDX-License-Identifier: GPL-3.0-or-later
//! H5: culverts (HDS-5 inlet control, full-flow outlet control, road
//! overtopping), weirs (free flow, Villemonte), Hinds transitions, the
//! rational method (IDF, Kirpich, the storm sewer table) and river runs
//! with a culvert and with a weir. Hand values are worked in the comments.

use super::calc::{compute, Calc, CalcKind, ShapeKind, WeirMode};
use super::culvert::*;
use super::pipecalc::{analyse, design_velocity, network_flows};
use super::pipenet::*;
use super::rational::*;
use super::river::*;
use super::tests_river::{model, river_project, trapezoid, TRAP_COLS};
use super::transition::*;
use super::weir::*;
use super::*;

const G: f64 = 9.81;

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

fn pipe_culvert(d: f64, inlet: InletType) -> Culvert {
    Culvert { shape: PipeShape::Circular { d }, barrels: 1, length: 30.0, inv_up: 100.0, inv_dn: 99.7, n: 0.013, ke: inlet.coef().ke, inlet, road: None }
}

// ── Culverts ────────────────────────────────────────────────────────────

#[test]
fn inlet_control_forms_meet_in_the_transition_zone_for_every_inlet() {
    for t in InletType::ALL {
        let c = if t.is_box() {
            Culvert { shape: PipeShape::Box { span: 2.0, rise: 1.5 }, ..pipe_culvert(1.0, t) }
        } else {
            pipe_culvert(1.2, t)
        };
        // HDS-5's zone ends: unsubmerged up to 3.5, submerged from 4.0,
        // linear between, so the headwater is continuous.
        for x in [3.5, 4.0] {
            let (a, _) = c.inlet_ratio(x - 1e-9);
            let (b, _) = c.inlet_ratio(x + 1e-9);
            assert_close!(a, b, 1e-6);
        }
        assert_eq!(c.inlet_ratio(3.75).1, super::culvert::Zone::Transition);
        // The two regressions describe the same chart: in the middle of the
        // zone they agree within 15 %.
        let (u, s) = (c.unsubmerged(3.75), c.submerged(3.75));
        assert!((u - s).abs() / s < 0.15, "{t:?}: unsubmerged {u:.3} vs submerged {s:.3}");
        // Headwater rises with Q.
        let mut last = c.inv_up;
        for k in 1..=40 {
            let (hw, _) = c.inlet_hw(0.2 * k as f64);
            assert!(hw > last, "{t:?} at {k}");
            last = hw;
        }
    }
    // The submerged form by hand: concrete square edge, D 1.2, Q 4 m³/s,
    // S = 0.3/30 = 0.01: x = 1.811·4/(1.131·√1.2) = 5.847,
    // HW/D = 0.0398·x² + 0.67 − 0.5·0.01.
    let c = pipe_culvert(1.2, InletType::ConcreteSquareHeadwall);
    let a = std::f64::consts::PI * 1.44 / 4.0;
    let x = 1.811 * 4.0 / (a * 1.2f64.sqrt());
    let (hw, zone) = c.inlet_hw(4.0);
    assert_eq!(zone, super::culvert::Zone::Submerged);
    assert_close!(hw, 100.0 + 1.2 * (0.0398 * x * x + 0.67 - 0.005), 1e-9);
}

#[test]
fn outlet_control_is_the_full_flow_energy_equation() {
    // D 1.0, n 0.013, L 30, Ke 0.5, Q 2, tailwater 1.2 m over the outlet
    // invert (above the crown): V = 2/0.7854 = 2.546 m/s, R = 0.25,
    // Kf = 2g·n²·L/R^(4/3) = 0.6317, H = (1 + 0.5 + Kf)·V²/2g = 0.7045,
    // HW = 99.7 + 1.2 + H = 101.6045.
    let c = pipe_culvert(1.0, InletType::ConcreteSquareHeadwall);
    let a = std::f64::consts::PI / 4.0;
    let v = 2.0 / a;
    let kf = 2.0 * G * 0.013f64.powi(2) * 30.0 / 0.25f64.powf(4.0 / 3.0);
    let h = (1.0 + 0.5 + kf) * v * v / (2.0 * G);
    assert_close!(kf, 0.63165, 1e-4);
    assert_close!(c.outlet_hw(2.0, 100.9), 99.7 + 1.2 + h, 1e-9);
    assert_close!(c.outlet_hw(2.0, 100.9), 101.6045, 1e-3);
    // A low tailwater: ho = (dc + D)/2 instead.
    let dc = super::pipecalc::critical_depth(&c.shape, 2.0);
    assert_close!(c.outlet_hw(2.0, 99.0), 99.7 + (dc + 1.0) / 2.0 + h, 1e-9);
    // The controlling headwater is the higher one.
    let b = c.barrels_hw(2.0, 100.9);
    assert_eq!(b.control, if b.inlet >= b.outlet { Control::Inlet } else { Control::Outlet });
    assert_close!(b.hw, b.inlet.max(b.outlet), 1e-12);
    // Two barrels each carry half.
    let two = Culvert { barrels: 2, ..c.clone() };
    assert_close!(two.outlet_hw(4.0, 100.9), c.outlet_hw(2.0, 100.9), 1e-12);
}

#[test]
fn road_overtopping_splits_the_flow_and_conserves_it() {
    let mut c = pipe_culvert(0.9, InletType::ConcreteGrooveHeadwall);
    c.road = Some(Weir::broad(101.5, 25.0, C_ROAD));
    // Small Q: under the crest, all through the barrels.
    let f = c.flow(0.5, 99.9).unwrap();
    assert_eq!((f.q_culvert, f.q_weir), (0.5, 0.0));
    assert!(f.hw < 101.5);
    // Large Q: both carry it, at the same headwater.
    for (q, tw) in [(6.0, 99.9), (10.0, 101.0), (10.0, 101.7)] {
        let f = c.flow(q, tw).unwrap();
        assert!(f.q_weir > 0.0 && f.q_culvert > 0.0, "{f:?}");
        assert_close!(f.q_culvert + f.q_weir, q, 1e-9);
        assert!(f.hw > 101.5);
        let road = c.road.as_ref().unwrap();
        let h2 = tw - road.crest;
        assert_close!(road.q(f.hw - road.crest, h2), f.q_weir, 1e-6);
        assert_close!(c.barrels_hw(f.q_culvert, tw).hw, f.hw, 1e-6);
        // Less through the barrels than if the road were not there.
        assert!(c.barrels_hw(q, tw).hw > f.hw);
    }
}

// ── Weirs ───────────────────────────────────────────────────────────────

#[test]
fn weir_discharge_by_hand_and_villemonte_reduces_it() {
    // Broad-crested, L 10, H 0.5: Q = 1.70·10·0.5^1.5 = 6.0104.
    let w = Weir { kind: WeirKind::Broad, crest: 0.0, length: 10.0, c: None, height: None, contractions: 0 };
    assert_close!(w.q_free(0.5), 6.0104, 1e-4);
    // Villemonte with H2 = 0.3: (1 − 0.6^1.5)^0.385 = 0.78613.
    assert_close!(villemonte(0.5, 0.3), 0.78613, 1e-5);
    assert_close!(w.q(0.5, 0.3), 6.0104 * 0.78613, 1e-3);
    assert!(w.q(0.5, 0.3) < w.q(0.5, 0.0));
    assert_eq!((villemonte(0.5, -1.0), villemonte(0.5, 0.5)), (1.0, 0.0));
    // The head for Q inverts both.
    assert_close!(w.head_for(6.0104, 0.0).unwrap(), 0.5, 1e-4);
    assert_close!(w.head_for(w.q(0.5, 0.3), 0.3).unwrap(), 0.5, 1e-8);
    // Rehbock, P 1, H 0.3: Cd = 0.611 + 0.08·0.3 = 0.635, C = (2/3)√(2g)·Cd = 1.8751.
    let r = Weir { kind: WeirKind::SharpRehbock, height: Some(1.0), ..w.clone() };
    assert_close!(r.coefficient(0.3), 2.0 / 3.0 * (2.0 * G).sqrt() * 0.635, 1e-12);
    assert_close!(r.coefficient(0.3), 1.8751, 1e-4);
    // Francis with two end contractions: L − 0.2·H.
    let f = Weir { kind: WeirKind::SharpFrancis, contractions: 2, ..w.clone() };
    assert_close!(f.q_free(0.4), 1.84 * (10.0 - 0.08) * 0.4f64.powf(1.5), 1e-12);
}

// ── Transitions ─────────────────────────────────────────────────────────

#[test]
fn hinds_transition_loss_by_hand() {
    // Rectangular 3 m to 2 m, Q 3 m³/s, y2 1.0, no bed drop, straight
    // line (Ki 0.3): V2 = 1.5, hv2 = 0.11468. Contraction: y1 solves
    // y1 + hv1 = 1 + hv2 + 0.3·(hv2 − hv1), hv1 = (1/y1)²/2g.
    let u = Units::si();
    let s1 = Section::Prismatic(PrismaticSection::new(Shape::Rectangular { b: 3.0 }, 0.015).unwrap());
    let s2 = Section::Prismatic(PrismaticSection::new(Shape::Rectangular { b: 2.0 }, 0.015).unwrap());
    let t = transition(&s1, &s2, 3.0, 1.0, 0.0, TransitionType::StraightLine, &u).unwrap();
    let hv = |v: f64| v * v / (2.0 * G);
    let hv2 = hv(1.5);
    assert_close!(t.hv2, hv2, 1e-12);
    // The upstream depth by bisection here, independently.
    let f = |y: f64| y + hv(1.0 / y) - 1.0 - hv2 - 0.3 * (hv2 - hv(1.0 / y));
    let (mut lo, mut hi) = (0.8, 1.5);
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > 0.0 { hi = mid } else { lo = mid }
    }
    assert_close!(t.y1, 0.5 * (lo + hi), 1e-9);
    assert!(t.contraction && t.k == 0.3);
    assert_close!(t.loss, 0.3 * (hv2 - hv(1.0 / t.y1)), 1e-12);
    assert_close!(t.ws_drop, t.y1 - 1.0, 1e-12);
    // 12.5° rule: |3 − 2| / (2·tan 12.5°) = 2.2553.
    assert_close!(t.hinds_length, 2.2553, 1e-4);
    // The reverse is an expansion with the outlet K (0.5).
    let e = transition(&s2, &s1, 3.0, 1.0, 0.0, TransitionType::StraightLine, &u).unwrap();
    assert!(!e.contraction && e.k == 0.5);
    assert_close!(e.loss, 0.5 * (e.hv1 - e.hv2), 1e-12);
}

#[test]
fn calculator_pages_compute_transition_culvert_and_weir() {
    let c = Calc { kind: CalcKind::Transition, shape: ShapeKind::Rectangular, b: 3.0, b2: 2.0, z2: 0.0, q: 3.0, y: 1.0, ..Calc::default() };
    let o = compute(&c).unwrap();
    assert_close!(o.value("Lh").unwrap(), 2.2553, 1e-4);
    assert!(o.value("hL").unwrap() > 0.0 && o.chart.is_some() && o.drawing.is_some());
    let c = Calc { kind: CalcKind::Culvert, shape: ShapeKind::Circular, d: 1.0, q: 2.0, tw: 100.9, inv_up: 100.0, inv_dn: 99.7, barrel_length: 30.0, n: 0.013, ..Calc::default() };
    let o = compute(&c).unwrap();
    assert_close!(o.value("HWo").unwrap(), 101.6045, 1e-3);
    assert_close!(o.value("HW").unwrap(), o.value("HWi").unwrap().max(o.value("HWo").unwrap()), 1e-9);
    let c = Calc { kind: CalcKind::Weir, weir_len: 10.0, head: 0.5, ..Calc::default() };
    let o = compute(&c).unwrap();
    assert_close!(o.value("Q").unwrap(), 6.0104, 1e-4);
    let c = Calc { kind: CalcKind::Weir, weir_mode: WeirMode::HForQ, weir_len: 10.0, q: 6.0104, h2: Some(0.2), ..Calc::default() };
    let o = compute(&c).unwrap();
    assert!(o.value("H").unwrap() > 0.5 && o.value("ks").unwrap() < 1.0);
    // A culvert calc saved and read back keeps its H5 fields.
    let c = Calc { kind: CalcKind::Culvert, crest: Some(102.0), ke: Some(0.3), barrels: 3, ..Calc::default() };
    assert_eq!(Calc::from_json(&c.to_json()).unwrap(), c);
}

// ── Rational method ─────────────────────────────────────────────────────

#[test]
fn rational_q_kirpich_and_idf_by_hand() {
    // C 0.5, i 100 mm/h, A 2 ha: Q = 0.5·100·2/360 = 0.27778 m³/s.
    assert_close!(rational_q(0.5, 100.0, 2.0), 0.277778, 1e-6);
    // Kirpich, L 300 m, S 2 %: 0.0195·300^0.77·0.02^−0.385 = 7.104 min.
    assert_close!(kirpich(300.0, 0.02), 0.0195 * 300f64.powf(0.77) * 0.02f64.powf(-0.385), 1e-12);
    assert_close!(kirpich(300.0, 0.02), 7.104, 1e-3);
    // i = 1500/(20 + 10)^0.8 = 98.72 mm/h.
    let c = IdfCurve { return_period: 10.0, a: 1500.0, b: 10.0, c: 0.8 };
    assert_close!(c.intensity(20.0), 1500.0 / 30f64.powf(0.8), 1e-12);
    assert_close!(c.intensity(20.0), 98.72, 1e-2);
    // The example is labelled; set replaces by return period.
    let mut t = IdfTable::example();
    assert!(t.is_example() && t.source.contains("EXAMPLE ONLY"));
    t.set(c).unwrap();
    assert_eq!(t.curve(10.0), Some(&c));
    assert_eq!(t.curves.len(), 6);
    assert!(t.set(IdfCurve { return_period: 5.0, a: -1.0, b: 1.0, c: 1.0 }).is_err());
    // Composite C: (0.9·0.4 + 0.3·1.1)/1.5 = 0.46.
    assert_close!(Catchment::composite(&[[0.9, 0.4], [0.3, 1.1]]).unwrap(), 0.46, 1e-12);
    // A 100 m square is 1 ha.
    assert_close!(outline_area(&[[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]), 10_000.0, 1e-9);
    // Files.
    let t2 = crate::test_support::TempDir::new("idf");
    assert!(load_idf(t2.path()).unwrap().is_none());
    save_idf(t2.path(), &IdfTable::example()).unwrap();
    assert_eq!(load_idf(t2.path()).unwrap().unwrap(), IdfTable::example());
}

/// Three structures on a 1 % slope: S1 → S2 → S3 (outfall), 0.6 m pipes.
fn three_structures() -> PipeNetwork {
    let g = |x: f64, _: f64| Some(110.0 - 0.01 * x);
    let mut net = PipeNetwork::default();
    net.parts.sizes = vec![0.6];
    layout_points(&mut net, &[[0.0, 0.0], [60.0, 0.0], [130.0, 0.0]]).unwrap();
    rims_from_ground(&mut net, &g);
    lay_inverts(&mut net, &g).unwrap();
    net
}

#[test]
fn tc_accumulates_down_a_three_structure_network() {
    let mut net = three_structures();
    let curve = IdfCurve { return_period: 10.0, a: 1500.0, b: 10.0, c: 0.8 };
    net.catchments = vec![
        Catchment { name: "A1".into(), structure: "S1".into(), area: 1.0, c: 0.5, tc: Some(10.0), ..Default::default() },
        Catchment { name: "A2".into(), structure: "S2".into(), area: 2.0, c: 0.8, tc: Some(6.0), ..Default::default() },
        // Kirpich + inlet time: 5 + kirpich(200, 0.03).
        Catchment { name: "A3".into(), structure: "S2".into(), area: 0.5, c: 0.6, flow_length: Some(200.0), flow_slope: Some(0.03), ..Default::default() },
    ];
    net.structures[1].inflow = 0.01;
    net.rational = Some(RationalSetup { curve, inlet_time: 5.0, source: String::new() });
    net.check().unwrap();
    let rows = storm_table(&net).unwrap();
    assert_eq!(rows.len(), 2);
    // P1: CA 0.5 at Tc 10 min.
    let p1 = &net.pipes[0];
    let q1 = 0.5 * curve.intensity(10.0) / 360.0;
    assert_close!(rows[0].q, q1, 1e-12);
    assert_close!(rows[0].tc, 10.0, 1e-12);
    let v1 = design_velocity(&p1.shape, p1.n, net.slope(0), q1);
    let t1 = net.length(0) / v1 / 60.0;
    assert_close!(rows[0].travel, t1, 1e-12);
    // S2: ΣCA = 0.5 + 1.6 + 0.3 = 2.4; Tc = max(6, 5 + Kirpich, 10 + t1).
    let tc2 = 6.0f64.max(5.0 + kirpich(200.0, 0.03)).max(10.0 + t1);
    assert_close!(rows[1].sum_ca, 2.4, 1e-12);
    assert_close!(rows[1].sum_area, 3.5, 1e-12);
    assert_close!(rows[1].tc, tc2, 1e-12);
    assert_close!(rows[1].c, (1.6 + 0.3) / 2.5, 1e-12);
    assert_close!(rows[1].q, 2.4 * curve.intensity(tc2) / 360.0 + 0.01, 1e-12);
    // Not the sum of the upstream Q: intensity falls as Tc grows.
    assert!(rows[1].q < q1 + (1.6 + 0.3) * curve.intensity(6.0) / 360.0 + 0.01);
    // The analysis takes these flows and keeps the table.
    let (qp, qs) = network_flows(&net).unwrap();
    assert_close!(qp[1], rows[1].q, 1e-12);
    assert_close!(qs[2], rows[1].q, 1e-12);
    let r = analyse("N", &net, "h").unwrap();
    assert_close!(r.pipes[1].q, rows[1].q, 1e-12);
    assert_eq!(r.storm.len(), 2);
    assert!(r.rational.contains("10 yr"));
    // JSON keeps catchments and the setup.
    assert_eq!(PipeNetwork::from_json(&net.to_json()).unwrap(), net);
    // A catchment on a missing structure is refused.
    net.catchments[0].structure = "S9".into();
    assert!(net.check().is_err());
}

// ── Rivers with structures ──────────────────────────────────────────────

fn bed(s: f64) -> f64 {
    100.0 - 0.002 * s
}

#[test]
fn a_culvert_raises_the_water_upstream_and_passes_the_flow() {
    let (_t, p) = river_project("h5-culv", 200.0, 0.002, &TRAP_COLS, trapezoid);
    let mut m = model(0.035);
    m.profiles = vec![FlowProfile::new("Q10", 10.0), FlowProfile::new("Q40", 40.0)];
    let free = run("R", &m, &river_data(&p, &m).unwrap()).unwrap();
    let mut c = RiverCulvert::new(PipeShape::Circular { d: 1.2 });
    c.barrels = 2;
    c.road = Some(RoadCrest { crest: bed(100.0) + 3.0, length: Some(30.0), c: 1.44 });
    m.structures = vec![RiverStructure { name: "C1".into(), station: 110.0, kind: StructureKind::Culvert(c) }];
    m.check().unwrap();
    let d = river_data(&p, &m).unwrap();
    let r = run("R", &m, &d).unwrap();
    for (k, pf) in r.profiles.iter().enumerate() {
        assert!(pf.error.is_none(), "{:?}", pf.error);
        let s = &pf.structures[0];
        let (iu, idn) = (4, 5);
        assert_eq!((pf.xs[iu].station, pf.xs[idn].station), (100.0, 125.0));
        // The tailwater is the section below; downstream is unchanged.
        assert_close!(s.tw, pf.xs[idn].ws, 1e-12);
        for i in idn..pf.xs.len() {
            assert_close!(pf.xs[i].ws, free.profiles[k].xs[i].ws, 1e-9);
        }
        // Conservation: barrels + road = Q.
        assert_close!(s.q_structure + s.q_road, pf.xs[iu].q, 1e-9);
        // The section upstream carries the headwater as its energy.
        assert_close!(pf.xs[iu].egl, s.hw, 1e-6);
        assert_close!(pf.xs[iu].ws, s.ws_up, 1e-12);
        assert_close!(s.hw, s.hw_inlet.unwrap().max(s.hw_outlet.unwrap()).min(s.hw), 1e-9);
        // A jump in the water surface across the culvert.
        assert!(s.ws_up - s.tw > 0.3, "{s:?}");
        assert!(pf.xs[iu].ws > free.profiles[k].xs[iu].ws + 0.3);
        // No reach runs through the structure; the approach reach takes 0.3/0.5.
        assert_eq!((pf.xs[iu].reach_length, pf.xs[iu].friction_loss), (0.0, 0.0));
        let up = &pf.xs[iu - 1];
        let c = if pf.xs[iu].velocity_head > up.velocity_head { STRUCTURE_CC } else { STRUCTURE_CE };
        assert_close!(up.ce_loss, c * (pf.xs[iu].velocity_head - up.velocity_head).abs(), 1e-9);
    }
    // The large flow overtops the road.
    let big = &r.profiles[1].structures[0];
    assert!(big.q_road > 0.0 && big.control.ends_with("+ road"), "{big:?}");
    assert!(big.hw > bed(100.0) + 3.0);
    // Results keep the structures; the table and the RC source read them.
    let meta = crate::report_sources::Meta::new("P", "2026-11-15");
    let rep = super::river_out::structure_table(&meta, "R", &m, &r, false);
    assert_eq!(rep.len(), 2);
    assert!(rep.to_csv().contains("Headwater"));
    let back: RiverResults = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back, r);
    let rows = crate::report_creator::sources::river_structure_rows(&[(r.clone(), false)]);
    assert_eq!(rows.rows.len(), 2);
    // Placement: outside the sections or two in one interval is refused.
    let (xs, _) = build_sections(&m, &d).unwrap();
    let mut bad = m.clone();
    bad.structures[0].station = 300.0;
    assert!(place_structures(&bad, &xs).unwrap_err().contains("between two cross sections"));
    let mut two = m.clone();
    let mut w = m.structures[0].clone();
    w.name = "C2".into();
    w.station = 120.0;
    two.structures.push(w);
    assert!(place_structures(&two, &xs).unwrap_err().contains("same two cross sections"));
    // A supercritical model refuses structures.
    let mut sup = m.clone();
    sup.regime = RiverRegime::Supercritical;
    assert!(run("R", &sup, &d).unwrap().profiles[0].error.as_deref().unwrap().contains("subcritical or mixed"));
}

#[test]
fn an_inline_weir_holds_the_water_up_and_passes_the_flow() {
    let (_t, p) = river_project("h5-weir", 200.0, 0.002, &TRAP_COLS, trapezoid);
    let mut m = model(0.035);
    m.profiles = vec![FlowProfile::new("Q10", 10.0)];
    let crest = bed(100.0) + 1.0;
    let w = Weir { kind: WeirKind::Broad, crest, length: 4.0, c: None, height: None, contractions: 0 };
    m.structures = vec![RiverStructure { name: "W".into(), station: 110.0, kind: StructureKind::Weir(w.clone()) }];
    for regime in [RiverRegime::Subcritical, RiverRegime::Mixed] {
        m.regime = regime;
        let r = run("R", &m, &river_data(&p, &m).unwrap()).unwrap();
        let pf = &r.profiles[0];
        assert!(pf.error.is_none(), "{:?}", pf.error);
        let s = &pf.structures[0];
        let (h1, h2) = (s.hw - crest, s.tw - crest);
        // Conservation: the weir passes Q at its head, with Villemonte.
        assert_close!(w.q(h1, h2), 10.0, 1e-6);
        assert_close!(s.submergence.unwrap(), villemonte(h1, h2), 1e-12);
        // By hand: C·L·h^1.5·(1 − (h2/h)^1.5)^0.385 = Q, solved by bisection.
        let f = |h: f64| 1.70 * 4.0 * h.powf(1.5) * (1.0 - (h2.max(0.0) / h).powf(1.5)).max(0.0).powf(0.385) - 10.0;
        let (mut lo, mut hi) = (h2.max(0.0) + 1e-9, 5.0);
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if f(mid) > 0.0 { hi = mid } else { lo = mid }
        }
        assert_close!(h1, 0.5 * (lo + hi), 1e-8);
        assert!(s.ws_up > s.tw + 0.3, "{s:?}");
        assert_close!(pf.xs[4].egl, s.hw, 1e-6);
    }
}
