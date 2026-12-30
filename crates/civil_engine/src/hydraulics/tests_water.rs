// SPDX-License-Identifier: GPL-3.0-or-later
//! U2 water network tests: head loss by hand, the gradient method against
//! hand solutions and an independent Hardy-Cross solve, valves, pumps,
//! checks, cover-following layout, bends, lowering, high/low points and
//! fittings quantities. Synthetic data only.

use super::catalog::Catalog;
use super::pipenet::{NetKind, PipeNetwork, StructKind};
use super::water::*;
use super::waternet::*;

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

// ── Head loss by hand ───────────────────────────────────────────────────

#[test]
fn hazen_williams_by_hand() {
    // h = 10.667·L·Q^1.852 / (C^1.852·D^4.871): 1000 m of 300 mm, C 130,
    // 100 l/s. 0.1^1.852 = 0.014060, 130^1.852 = 8222.9, 0.3^4.871 =
    // 0.0028384 → 10667 × 0.014060 / (8222.9 × 0.0028384) = 6.426 m.
    let h = hw_loss(1000.0, 0.3, 130.0, 0.1);
    assert!(close(h, 6.4263, 1e-3), "{h}");
    // Doubling the length doubles it; the flow scales by 2^1.852.
    assert!(close(hw_loss(2000.0, 0.3, 130.0, 0.1), 2.0 * h, 1e-9));
    assert!(close(hw_loss(1000.0, 0.3, 130.0, 0.2), h * 2f64.powf(1.852), 1e-9));
}

#[test]
fn darcy_weisbach_by_hand() {
    // 300 mm, ε 0.1 mm, 100 l/s, 1000 m: V = 1.41471 m/s, Re = 424 413,
    // Swamee-Jain f = 0.25 / log10(9.009e-5 + 5.74/Re^0.9)² = 0.016819,
    // h = f·(L/D)·V²/2g = 5.719 m.
    let re = reynolds(0.3, 0.1);
    assert!(close(re, 424_413.0, 1.0), "{re}");
    let f = friction_factor(0.0001, 0.3, re);
    assert!(close(f, 0.016819, 1e-5), "{f}");
    let h = dw_loss(1000.0, 0.3, 0.0001, 0.1);
    assert!(close(h, 5.7190, 1e-3), "{h}");
    // Laminar: f = 64/Re (Re 127 in 100 mm at 0.01 l/s).
    let h = dw_loss(100.0, 0.1, 0.0001, 1e-5);
    assert!(close(h, 4.1533e-5, 1e-8), "{h}");
    // Minor loss K·V²/2g.
    assert!(close(minor_loss(0.5, 0.3, 0.1), 0.5 * 1.41471f64.powi(2) / 19.62, 1e-6));
}

// ── Solver ──────────────────────────────────────────────────────────────

fn balance(m: &Model, s: &Solution) -> f64 {
    let mut worst: f64 = 0.0;
    for i in 0..m.nodes.len() {
        if m.nodes[i].fixed.is_some() || s.heads[i].is_none() {
            continue;
        }
        let mut b = -m.nodes[i].demand;
        for (k, l) in m.links.iter().enumerate() {
            if l.b == i {
                b += s.flows[k];
            }
            if l.a == i {
                b -= s.flows[k];
            }
        }
        worst = worst.max(b.abs());
    }
    worst
}

#[test]
fn single_pipe_reservoir_to_demand_by_hand() {
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let r = m.node("R", 100.0, 0.0, Some(100.0));
    let j = m.node("J", 50.0, 0.05, None);
    m.links.push(Link::pipe("P", r, j, 500.0, 0.2, 120.0, 0.0001));
    let s = solve(&m).unwrap();
    assert!(s.converged);
    assert!(close(s.flows[0], 0.05, 1e-9), "{}", s.flows[0]);
    let want = 100.0 - hw_loss(500.0, 0.2, 120.0, 0.05);
    assert!(close(s.heads[j].unwrap(), want, 1e-6), "{:?} {want}", s.heads[j]);
    assert!(balance(&m, &s) < 1e-9);
    // Darcy-Weisbach the same way.
    m.method = HeadLoss::DarcyWeisbach;
    let s = solve(&m).unwrap();
    assert!(close(s.heads[j].unwrap(), 100.0 - dw_loss(500.0, 0.2, 0.0001, 0.05), 1e-6));
}

#[test]
fn parallel_pipes_split_by_hand() {
    // Two pipes A → B: r1·Q1^1.852 = r2·Q2^1.852, Q1 + Q2 = Q, so
    // Q1/Q2 = (r2/r1)^(1/1.852).
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let a = m.node("A", 0.0, 0.0, Some(50.0));
    let b = m.node("B", 0.0, 0.1, None);
    m.links.push(Link::pipe("P1", a, b, 400.0, 0.25, 130.0, 0.0));
    m.links.push(Link::pipe("P2", a, b, 900.0, 0.2, 110.0, 0.0));
    let s = solve(&m).unwrap();
    let ratio = (hw_r(900.0, 0.2, 110.0) / hw_r(400.0, 0.25, 130.0)).powf(1.0 / 1.852);
    let q1 = 0.1 * ratio / (1.0 + ratio);
    assert!(close(s.flows[0], q1, 1e-8), "{} {q1}", s.flows[0]);
    assert!(close(s.flows[0] + s.flows[1], 0.1, 1e-9));
}

/// The two-loop network of Alperovits & Shamir (1977), with diameters of
/// our own: 8 pipes of 1000 m, C 130, reservoir at 210 m.
fn two_loop() -> (Model, Vec<(usize, f64)>, Vec<(usize, f64)>) {
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let r = m.node("1", 210.0, 0.0, Some(210.0));
    let el = [150.0, 160.0, 155.0, 150.0, 165.0, 160.0];
    let dem = [100.0, 100.0, 120.0, 270.0, 330.0, 200.0];
    let mut n = vec![r];
    for k in 0..6 {
        n.push(m.node(&format!("{}", k + 2), el[k], dem[k] / 3600.0, None));
    }
    let pipes = [(1, 2, 0.457), (2, 3, 0.254), (2, 4, 0.406), (4, 5, 0.102), (4, 6, 0.406), (6, 7, 0.254), (3, 5, 0.254), (7, 5, 0.0254)];
    for (i, (a, b, d)) in pipes.iter().enumerate() {
        m.links.push(Link::pipe(&format!("{}", i + 1), n[a - 1], n[b - 1], 1000.0, *d, 130.0, 0.0));
    }
    // Loop I: 2→3→5←4←2; loop II: 4→5←7←6←4 (pipe index, direction).
    (m, vec![(1, 1.0), (6, 1.0), (3, -1.0), (2, -1.0)], vec![(3, 1.0), (7, -1.0), (5, -1.0), (4, -1.0)])
}

/// Hardy-Cross on the two loops, from flows that satisfy continuity: an
/// independent method (loop flow corrections).
fn hardy_cross(m: &Model, loops: &[Vec<(usize, f64)>]) -> Vec<f64> {
    let d = |k: usize| m.nodes[k].demand;
    // Chords 4 and 8 at 0; the tree carries the rest.
    let q7 = d(4);
    let q2 = d(2) + q7;
    let q6 = d(6);
    let q5 = d(5) + q6;
    let q3 = d(3) + q5;
    let q1 = d(1) + q2 + q3;
    let mut q = vec![q1, q2, q3, 0.0, q5, q6, q7, 0.0];
    let r: Vec<f64> = m.links.iter().map(|l| match l.kind {
        LinkKind::Pipe { length, d, c, .. } => hw_r(length, d, c),
        _ => 0.0,
    }).collect();
    for _ in 0..2000 {
        for lp in loops {
            let num: f64 = lp.iter().map(|&(p, s)| s * r[p] * q[p] * q[p].abs().powf(0.852)).sum();
            let den: f64 = lp.iter().map(|&(p, _)| 1.852 * r[p] * q[p].abs().powf(0.852)).sum();
            let dq = -num / den;
            for &(p, s) in lp {
                q[p] += s * dq;
            }
        }
    }
    q
}

#[test]
fn two_loop_network_mass_and_loop_balance() {
    let (m, l1, l2) = two_loop();
    let s = solve(&m).unwrap();
    assert!(s.converged, "{} iterations, change {}", s.iterations, s.change);
    // Mass balance at every node to 1e-6 (it holds far better).
    assert!(balance(&m, &s) < 1e-9, "{}", balance(&m, &s));
    assert!(s.imbalance < 1e-9);
    // Loop head balance: Σ ±h = 0 round each loop.
    for lp in [&l1, &l2] {
        let sum: f64 = lp.iter().map(|&(p, sg)| sg * link_loss(m.method, &m.links[p], s.flows[p]).0).sum();
        assert!(sum.abs() < 1e-6, "loop residual {sum}");
    }
    // The same flows as Hardy-Cross.
    let hc = hardy_cross(&m, &[l1, l2]);
    for (k, q) in hc.iter().enumerate() {
        assert!(close(s.flows[k], *q, 1e-7), "pipe {}: {} vs Hardy-Cross {q}", k + 1, s.flows[k]);
    }
    // Heads fall from the reservoir along pipe 1 by its loss.
    let h2 = s.heads[1].unwrap();
    assert!(close(210.0 - h2, hw_loss(1000.0, 0.457, 130.0, s.flows[0]), 1e-6));
}

#[test]
fn darcy_two_loop_converges_and_balances() {
    let (mut m, l1, l2) = two_loop();
    m.method = HeadLoss::DarcyWeisbach;
    for l in &mut m.links {
        if let LinkKind::Pipe { eps, .. } = &mut l.kind {
            *eps = 0.0001;
        }
    }
    let s = solve(&m).unwrap();
    assert!(s.converged);
    assert!(balance(&m, &s) < 1e-9);
    for lp in [&l1, &l2] {
        let sum: f64 = lp.iter().map(|&(p, sg)| sg * link_loss(m.method, &m.links[p], s.flows[p]).0).sum();
        assert!(sum.abs() < 1e-5, "loop residual {sum}");
    }
}

#[test]
fn check_valve_stops_reverse_flow() {
    // R1 (100) — J (10 l/s) — CV — R2 (80). The CV lets water go only
    // from R2 towards J: J feeds from R1 alone and nothing drains to R2.
    let build = |forward: bool| {
        let mut m = Model::new(HeadLoss::HazenWilliams);
        let r1 = m.node("R1", 0.0, 0.0, Some(100.0));
        let j = m.node("J", 0.0, 0.01, None);
        let v = m.node("V", 0.0, 0.0, None);
        let r2 = m.node("R2", 0.0, 0.0, Some(80.0));
        m.links.push(Link::pipe("P1", r1, j, 300.0, 0.2, 130.0, 0.0));
        m.links.push(Link::pipe("P2", j, v, 300.0, 0.2, 130.0, 0.0));
        let (a, b) = if forward { (v, r2) } else { (r2, v) };
        m.links.push(Link { id: "CV".into(), a, b, kind: LinkKind::Valve { d: 0.2 }, k: 2.0, closed: false, check: true, prv: None });
        m
    };
    let m = build(false);
    let s = solve(&m).unwrap();
    assert_eq!(s.states[2], LinkState::Closed);
    assert!(s.flows[2].abs() < 1e-6, "{}", s.flows[2]);
    assert!(close(s.flows[0], 0.01, 1e-6));
    assert!(balance(&m, &s) < 1e-9);
    // Turned the other way it passes the flow towards R2.
    let m = build(true);
    let s = solve(&m).unwrap();
    assert_eq!(s.states[2], LinkState::Open);
    assert!(s.flows[2] > 0.01, "{}", s.flows[2]);
    assert!(balance(&m, &s) < 1e-9);
}

#[test]
fn closed_link_and_disconnection() {
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let r = m.node("R", 0.0, 0.0, Some(50.0));
    let j = m.node("J", 0.0, 0.01, None);
    m.links.push(Link { closed: true, ..Link::pipe("V", r, j, 10.0, 0.2, 130.0, 0.0) });
    let e = solve(&m).unwrap_err();
    assert!(e.contains("Disconnected") && e.contains('J') && e.contains("closed: V"), "{e}");
    // No source at all.
    let mut m = Model::new(HeadLoss::HazenWilliams);
    m.node("J", 0.0, 0.01, None);
    assert!(solve(&m).unwrap_err().contains("no reservoir or tank"));
}

#[test]
fn pump_operating_point_by_hand() {
    // R (10 m) → pump (50 l/s at 40 m: h = 53.33 − 5333.3·Q²) → 1000 m
    // of 200 mm C 120 → T (40 m). Operating point: 10 + h_pump(Q) = 40 +
    // r·Q^1.852, solved here by bisection.
    let curve = PumpCurve { points: vec![[0.05, 40.0]] };
    let [a, b, c] = curve.coeffs().unwrap();
    assert!(close(a, 53.3333, 1e-3) && b == 0.0 && close(c, -5333.33, 1e-1));
    let r = hw_r(1000.0, 0.2, 120.0);
    let f = |q: f64| 10.0 + curve.head(q) - 40.0 - r * q.powf(1.852);
    let (mut lo, mut hi) = (0.0, 0.1);
    for _ in 0..200 {
        let mid = (lo + hi) / 2.0;
        if f(mid) > 0.0 { lo = mid } else { hi = mid }
    }
    let q_hand = (lo + hi) / 2.0;
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let rs = m.node("R", 0.0, 0.0, Some(10.0));
    let out = m.node("Pout", 0.0, 0.0, None);
    let t = m.node("T", 0.0, 0.0, Some(40.0));
    m.links.push(Link { id: "PU".into(), a: rs, b: out, kind: LinkKind::Pump { curve: curve.clone(), d: 0.2 }, k: 0.0, closed: false, check: false, prv: None });
    m.links.push(Link::pipe("P", out, t, 1000.0, 0.2, 120.0, 0.0));
    let s = solve(&m).unwrap();
    assert!(s.converged);
    assert!(close(s.flows[0], q_hand, 1e-7), "{} vs {q_hand}", s.flows[0]);
    assert!(close(s.heads[out].unwrap(), 10.0 + curve.head(q_hand), 1e-5));
    // Three-point curve through its points.
    let c3 = PumpCurve { points: vec![[0.0, 60.0], [0.04, 50.0], [0.08, 30.0]] };
    for p in &c3.points {
        assert!(close(c3.head(p[0]), p[1], 1e-9));
    }
    assert!(PumpCurve { points: vec![[0.0, 30.0], [0.04, 50.0], [0.08, 60.0]] }.coeffs().is_err());
    // A tank too high for the pump: the pump is off, not pumping back.
    let mut m2 = m.clone();
    m2.nodes[t].fixed = Some(90.0);
    let s = solve(&m2).unwrap();
    assert_eq!(s.states[0], LinkState::Closed);
    assert!(s.flows[0].abs() < 1e-6);
}

#[test]
fn prv_holds_its_setting() {
    // R (100) → P1 → PRV set to head 60 → P2 → J (20 l/s, elev 0).
    let mut m = Model::new(HeadLoss::HazenWilliams);
    let r = m.node("R", 0.0, 0.0, Some(100.0));
    let a = m.node("A", 0.0, 0.0, None);
    let b = m.node("B", 0.0, 0.0, None);
    let j = m.node("J", 0.0, 0.02, None);
    m.links.push(Link::pipe("P1", r, a, 500.0, 0.2, 130.0, 0.0));
    m.links.push(Link { id: "PRV".into(), a, b, kind: LinkKind::Valve { d: 0.2 }, k: 0.0, closed: false, check: false, prv: Some(60.0) });
    m.links.push(Link::pipe("P2", b, j, 500.0, 0.2, 130.0, 0.0));
    let s = solve(&m).unwrap();
    assert_eq!(s.states[1], LinkState::Active);
    assert!(close(s.heads[b].unwrap(), 60.0, 1e-9));
    assert!(close(s.flows[1], 0.02, 1e-8));
    assert!(close(s.heads[j].unwrap(), 60.0 - hw_loss(500.0, 0.2, 130.0, 0.02), 1e-6));
    // Upstream under the setting: it stands open.
    m.nodes[r].fixed = Some(55.0);
    let s = solve(&m).unwrap();
    assert_eq!(s.states[1], LinkState::Open);
}

// ── Networks ────────────────────────────────────────────────────────────

/// A water network of nodes at (x, y, rim) joined by `pipes` (index
/// pairs), ductile iron 200 mm.
fn water_net(nodes: &[(f64, f64, f64)], pipes: &[(usize, usize)]) -> PipeNetwork {
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Water, &Catalog::shipped());
    for &(x, y, rim) in nodes {
        let mut s = net.new_structure(StructKind::Fitting, x, y);
        s.rim = rim;
        net.structures.push(s);
    }
    for &(a, b) in pipes {
        let (ia, ib) = (net.structures[a].id.clone(), net.structures[b].id.clone());
        let mut p = net.new_pipe(&ia, &ib);
        net.size_pipe(&mut p, 0.2);
        net.pipes.push(p);
    }
    net
}

fn node_mut(net: &mut PipeNetwork, k: usize) -> &mut WaterNode {
    net.structures[k].water.get_or_insert_with(WaterNode::default)
}

#[test]
fn network_run_single_pipe_and_pressures() {
    let mut net = water_net(&[(0.0, 0.0, 51.0), (500.0, 0.0, 51.0)], &[(0, 1)]);
    let flat = |_: f64, _: f64| Some(51.0);
    lay_water(&mut net, &flat).unwrap();
    node_mut(&mut net, 0).source = Some(Source::Reservoir { head: 100.0 });
    node_mut(&mut net, 1).demand = 0.02;
    let r = run(&net, &RunOptions::default()).unwrap();
    assert!(r.converged);
    let j = r.node("S2").unwrap();
    // Elevation: the pipe centre, rim − 1.0 cover − OD/2.
    let od = net.pipes[0].outside_rise();
    assert!(close(j.elevation, 51.0 - 1.0 - od / 2.0, 1e-9), "{}", j.elevation);
    let d = net.pipes[0].shape.rise();
    let c = net.parts.material("Ductile iron").unwrap().hazen_c.unwrap();
    let want = 100.0 - hw_loss(500.0, d, c, 0.02);
    assert!(close(j.head.unwrap(), want, 1e-5), "{:?} vs {want}", j.head);
    assert!(close(j.kpa().unwrap(), j.pressure.unwrap() * 9.81, 1e-9));
    // Pressure 49 m: inside 14–70, so no flag; a 60 m minimum flags it.
    assert!(j.flags.is_empty(), "{:?}", j.flags);
    net.water.get_or_insert_with(WaterSetup::default).min_pressure = 60.0;
    let r = run(&net, &RunOptions::default()).unwrap();
    assert!(r.node("S2").unwrap().flags.iter().any(|f| f.contains("under the minimum")), "{:?}", r.node("S2").unwrap().flags);
    // Over the maximum.
    let w = net.water.as_mut().unwrap();
    w.min_pressure = 14.0;
    w.max_pressure = 40.0;
    let r = run(&net, &RunOptions::default()).unwrap();
    assert!(r.node("S2").unwrap().flags.iter().any(|f| f.contains("over the maximum")));
    // Velocity: 20 l/s in ~200 mm is ~0.6 m/s (no flag); 1 l/s stagnates.
    let l = r.link("P1").unwrap();
    assert!(close(l.v, 0.02 / area(d), 1e-9) && l.flags.is_empty(), "{:?}", l.flags);
    assert!(close(l.per_km.unwrap(), l.headloss / 0.5, 1e-9));
    node_mut(&mut net, 1).demand = 0.001;
    let r = run(&net, &RunOptions::default()).unwrap();
    assert!(r.link("P1").unwrap().flags.iter().any(|f| f.contains("stagnation")));
}

#[test]
fn scenarios_and_fire_flow() {
    let mut net = water_net(&[(0.0, 0.0, 51.0), (300.0, 0.0, 51.0), (600.0, 0.0, 51.0)], &[(0, 1), (1, 2)]);
    lay_water(&mut net, &|_, _| Some(51.0)).unwrap();
    node_mut(&mut net, 0).source = Some(Source::Tank { base: 80.0, level: 5.0, min: 1.0, max: 6.0, diameter: 10.0 });
    node_mut(&mut net, 1).demand = 0.004;
    node_mut(&mut net, 2).demand = 0.006;
    let total = |net: &PipeNetwork, o: RunOptions| run(net, &o).unwrap().total_demand;
    assert!(close(total(&net, RunOptions::default()), 0.010, 1e-12));
    assert!(close(total(&net, RunOptions { scenario: Scenario::MaxDay, hour: None }), 0.015, 1e-12));
    assert!(close(total(&net, RunOptions { scenario: Scenario::PeakHour, hour: None }), 0.025, 1e-12));
    // A pattern: hour 3 at ×0.5 for node 3.
    net.water.get_or_insert_with(WaterSetup::default).patterns.push(Pattern { name: "res".into(), factors: vec![1.0, 1.0, 1.0, 0.5] });
    node_mut(&mut net, 2).pattern = "res".into();
    assert!(close(total(&net, RunOptions { scenario: Scenario::Avg, hour: Some(3) }), 0.004 + 0.003, 1e-12));
    // Fire at node 3 (a hydrant), 30 l/s on the maximum day.
    node_mut(&mut net, 2).fitting = Fitting::Hydrant;
    node_mut(&mut net, 2).auto = false;
    let o = RunOptions { scenario: Scenario::Fire { hydrant: "s3".into(), flow: Some(0.030) }, hour: None };
    let r = run(&net, &o).unwrap();
    let f = r.fire.clone().unwrap();
    assert_eq!(f.hydrant, "S3");
    assert!(close(r.total_demand, 0.015 + 0.030, 1e-12));
    assert!(close(f.residual.unwrap(), r.node("S3").unwrap().pressure.unwrap(), 1e-12));
    assert_eq!(f.ok, f.residual.unwrap() >= 14.0);
    // A huge fire flow fails the residual and flags the hydrant.
    let o = RunOptions { scenario: Scenario::Fire { hydrant: "S3".into(), flow: Some(0.150) }, hour: None };
    let r = run(&net, &o).unwrap();
    assert!(!r.fire.as_ref().unwrap().ok, "{:?}", r.fire);
    assert!(r.node("S3").unwrap().flags.iter().any(|f| f.contains("fire flow residual")));
    // No flow given and none on the hydrant: refused.
    let o = RunOptions { scenario: Scenario::Fire { hydrant: "S3".into(), flow: None }, hour: None };
    assert!(run(&net, &o).unwrap_err().contains("fire flow"));
}

#[test]
fn closed_valve_in_a_loop_reroutes_and_isolates() {
    // Reservoir S1, a loop S2-S3-S4-S5, a gate valve at S6 on S3 → S4.
    //   S1 — S2 — S3 — S6(valve) — S4
    //         \_________ S5 ______/
    let mut net = water_net(
        &[(0.0, 0.0, 51.0), (100.0, 0.0, 51.0), (200.0, 0.0, 51.0), (300.0, 50.0, 51.0), (200.0, 100.0, 51.0), (250.0, 25.0, 51.0)],
        &[(0, 1), (1, 2), (2, 5), (5, 3), (1, 4), (4, 3)],
    );
    lay_water(&mut net, &|_, _| Some(51.0)).unwrap();
    node_mut(&mut net, 0).source = Some(Source::Reservoir { head: 90.0 });
    node_mut(&mut net, 3).demand = 0.02;
    let v = node_mut(&mut net, 5);
    v.fitting = Fitting::GateValve;
    v.auto = false;
    v.pipe = "P4".into();
    let open = run(&net, &RunOptions::default()).unwrap();
    assert!(open.link("P3").unwrap().q > 1e-4);
    assert_eq!(open.links.iter().find(|l| l.id == "S6").unwrap().status, "open");
    node_mut(&mut net, 5).open = false;
    let shut = run(&net, &RunOptions::default()).unwrap();
    assert!(shut.link("P3").unwrap().q.abs() < 1e-6 && shut.link("P4").unwrap().q.abs() < 1e-6);
    assert!(close(shut.link("P6").unwrap().q, 0.02, 1e-6));
    assert_eq!(shut.links.iter().find(|l| l.id == "S6").unwrap().status, "closed");
    // The valve's own node keeps S3's side; S4 is fed round the loop.
    assert!(shut.node("S4").unwrap().head.is_some());
    // Shut the other branch too (a valve at S5): S4 is cut off.
    let w = node_mut(&mut net, 4);
    w.fitting = Fitting::ButterflyValve;
    w.auto = false;
    w.open = false;
    w.pipe = "P6".into();
    let e = run(&net, &RunOptions::default()).unwrap_err();
    assert!(e.contains("Disconnected") && e.contains("S4"), "{e}");
}

#[test]
fn network_two_loop_mass_balance_through_the_network_model() {
    // The two-loop layout as a network (nodes 1 km apart), run end to end.
    let pos = [(0.0, 2000.0), (1000.0, 2000.0), (0.0, 1000.0), (1000.0, 1000.0), (0.0, 0.0), (1000.0, 0.0), (0.0, -1.0)];
    let mut net = water_net(&[(pos[0].0, pos[0].1, 160.0), (1000.0, 1000.0, 151.0), (0.0, 1000.0, 161.0), (1000.0, 0.0, 156.0), (0.0, 0.0, 151.0), (1000.0, -1000.0, 166.0), (0.0, -1000.0, 161.0)], &[(0, 1), (1, 2), (1, 3), (3, 4), (3, 5), (5, 6), (2, 4), (6, 4)]);
    let _ = pos;
    lay_water(&mut net, &|_, _| None).unwrap();
    node_mut(&mut net, 0).source = Some(Source::Reservoir { head: 210.0 });
    for (k, d) in [100.0, 100.0, 120.0, 270.0, 330.0, 200.0].iter().enumerate() {
        node_mut(&mut net, k + 1).demand = d / 3600.0;
    }
    let r = run(&net, &RunOptions::default()).unwrap();
    assert!(r.converged && r.imbalance < 1e-6);
    // Balance from the reported link flows at every junction.
    for n in r.nodes.iter().filter(|n| n.source.is_empty()) {
        let inflow: f64 = r.links.iter().filter(|l| l.to == n.id).map(|l| l.q).sum::<f64>() - r.links.iter().filter(|l| l.from == n.id).map(|l| l.q).sum::<f64>();
        assert!((inflow - n.demand).abs() < 1e-6, "{}: {inflow} vs {}", n.id, n.demand);
    }
    // The drawing's results carry the heads as HGL.
    let nr = to_net_results("W", &net, r.clone(), "h");
    let p1 = nr.pipe("P1").unwrap();
    assert!(close(p1.hgl_up, 210.0, 1e-9) && p1.hgl_dn < 210.0);
    assert!(nr.water.is_some());
}

// ── Layout ──────────────────────────────────────────────────────────────

fn max_turn(pts: &[[f64; 2]]) -> Vec<f64> {
    pts.windows(3)
        .map(|w| ((w[2][1] - w[1][1]).atan2(w[2][0] - w[1][0]) - (w[1][1] - w[0][1]).atan2(w[1][0] - w[0][0])).to_degrees())
        .collect()
}

#[test]
fn cover_following_centre_line_and_bends_at_the_limit() {
    // Ground flat at 100 then falling at 1:2 (26.6°) from x = 50.
    let g = |x: f64, _: f64| Some(if x < 50.0 { 100.0 } else { 100.0 - (x - 50.0) * 0.5 });
    let mut net = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 75.0)], &[(0, 1)]);
    lay_water(&mut net, &g).unwrap();
    let od = net.pipes[0].outside_rise();
    let lim = joint_limit(&net, 0);
    assert_eq!(lim, 3.0, "ductile iron joints take 3°");
    let c = centre_profile(&net, 0);
    assert!(c.len() > 3, "{c:?}");
    // Never above the cover line (ground − 1.0 − OD/2), sampled finely.
    for k in 0..=200 {
        let s = k as f64 * 0.5;
        let z = super::pipenet::profile_z(&c, s);
        let cover_line = g(s, 0.0).unwrap() - 1.0 - od / 2.0;
        assert!(z <= cover_line + 1e-6, "at {s}: {z} above {cover_line}");
    }
    // Ends at the nodes' cover.
    assert!(close(c[0][1], 100.0 - 1.0 - od / 2.0, 1e-9) && close(c[c.len() - 1][1], 75.0 - 1.0 - od / 2.0, 1e-9));
    // Each vertex turns within the joints or is a bend.
    let bends = vertical_bends(&net, 0);
    assert!(!bends.is_empty(), "the 26.6° break needs a bend");
    for (j, t) in max_turn(&c).iter().enumerate() {
        let at = c[j + 1][0];
        if t.abs() > lim + 1e-6 {
            let b = bends.iter().find(|b| close(b.s, at, 1e-9)).expect("a bend there");
            assert!(BENDS.contains(&b.standard));
        }
    }
    assert!(bends.iter().all(|b| b.angle < 0.0), "bends down over the break: {bends:?}");
    // A gentle break (1°) needs none.
    let g2 = |x: f64, _: f64| Some(if x < 50.0 { 100.0 } else { 100.0 - (x - 50.0) * 1f64.to_radians().tan() });
    let mut net2 = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0 - 50.0 * 1f64.to_radians().tan())], &[(0, 1)]);
    lay_water(&mut net2, &g2).unwrap();
    assert!(vertical_bends(&net2, 0).is_empty());
    // fit_profile stays within the joints on a smooth line.
    let ideal: Vec<[f64; 2]> = (0..=20).map(|k| [k as f64 * 5.0, (k as f64 * 0.02).sin()]).collect();
    let fit = fit_profile(&ideal, ideal[0][1], ideal[20][1], 3.0, 0.3);
    assert!(max_turn(&fit).iter().all(|t| t.abs() <= 3.0 + 1e-6));
}

#[test]
fn horizontal_bend_and_auto_fittings() {
    // An L (90° turn), a T and a dead end.
    let mut net = water_net(&[(0.0, 0.0, 50.0), (100.0, 0.0, 50.0), (100.0, 100.0, 50.0), (200.0, 0.0, 50.0), (100.0, -50.0, 50.0)], &[(0, 1), (1, 2), (2, 3)]);
    lay_water(&mut net, &|_, _| Some(50.0)).unwrap();
    assert_eq!(net.structures[0].water.as_ref().unwrap().fitting, Fitting::Cap);
    assert_eq!(net.structures[1].water.as_ref().unwrap().fitting, Fitting::Bend { angle: 90.0 });
    // S3: from (100,100) to S2 and S4: deflection 90° too.
    assert!(matches!(net.structures[2].water.as_ref().unwrap().fitting, Fitting::Bend { .. }));
    let b = horizontal_bend(&net, 1).unwrap();
    assert!(close(b.angle, 90.0, 1e-9) && b.standard == 90.0 && !b.flagged);
    // A branch makes S2 a tee.
    let (a, c) = (net.structures[1].id.clone(), net.structures[4].id.clone());
    let p = net.new_pipe(&a, &c);
    net.pipes.push(p);
    auto_fittings(&mut net);
    assert_eq!(net.structures[1].water.as_ref().unwrap().fitting, Fitting::Tee);
    // A reducer between sizes.
    let mut r = water_net(&[(0.0, 0.0, 50.0), (100.0, 0.0, 50.0), (200.0, 0.0, 50.0)], &[(0, 1), (1, 2)]);
    let mut p = r.pipes[1].clone();
    r.size_pipe(&mut p, 0.15);
    r.pipes[1] = p;
    lay_water(&mut r, &|_, _| Some(50.0)).unwrap();
    assert_eq!(r.structures[1].water.as_ref().unwrap().fitting, Fitting::Reducer);
}

#[test]
fn waterlower_makes_four_bends_and_keeps_cover() {
    let g = |_: f64, _: f64| Some(100.0);
    let mut net = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0)], &[(0, 1)]);
    lay_water(&mut net, &g).unwrap();
    let inv0 = net.pipes[0].inv_start;
    let notes = lower_pipe(&mut net, 0, 40.0, 60.0, Lower::By(-1.5), 45.0, &g).unwrap();
    assert!(net.pipes[0].locked);
    let pts = net.profile_points(0);
    let z = |s: f64| super::pipenet::profile_z(&pts, s);
    // Lowered across the range, ramps outside it at 45°: 1.5 m / tan 45°.
    for s in [40.0, 45.0, 50.0, 60.0] {
        assert!(close(z(s), inv0 - 1.5, 1e-6), "{s}: {}", z(s));
    }
    assert!(close(z(38.5), inv0, 1e-4) && close(z(61.5), inv0, 1e-4), "{pts:?}");
    assert!(close(z(10.0), inv0, 1e-9) && close(z(90.0), inv0, 1e-9));
    let bends = vertical_bends(&net, 0);
    assert_eq!(bends.len(), 4, "{bends:?}");
    assert!(bends.iter().all(|b| b.standard == 45.0 && !b.flagged), "{bends:?}");
    assert_eq!(notes.iter().filter(|n| n.contains("45° bend")).count(), 4, "{notes:?}");
    assert!(cover_shortfalls(&net, 0, &g).is_empty());
    assert!(!notes.iter().any(|n| n.contains("cover")));
    // A layout keeps the locked pipe.
    lay_water(&mut net, &g).unwrap();
    assert!(close(super::pipenet::profile_z(&net.profile_points(0), 50.0), inv0 - 1.5, 1e-6));
    // To a level invert, with 22.5° bends: longer ramps.
    let mut n2 = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0)], &[(0, 1)]);
    lay_water(&mut n2, &g).unwrap();
    lower_pipe(&mut n2, 0, 40.0, 60.0, Lower::To(inv0 - 1.0), 22.5, &g).unwrap();
    let pts = n2.profile_points(0);
    let run = 1.0 / 22.5f64.to_radians().tan();
    assert!(close(super::pipenet::profile_z(&pts, 40.0 - run), inv0, 1e-4), "{pts:?}");
    assert_eq!(vertical_bends(&n2, 0).len(), 4);
    // Raising above the cover is reported; no room is refused.
    let mut n3 = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0)], &[(0, 1)]);
    lay_water(&mut n3, &g).unwrap();
    let notes = lower_pipe(&mut n3, 0, 40.0, 60.0, Lower::By(0.5), 45.0, &g).unwrap();
    assert!(notes.iter().any(|n| n.contains("under the minimum")), "{notes:?}");
    let mut n4 = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0)], &[(0, 1)]);
    lay_water(&mut n4, &g).unwrap();
    assert!(lower_pipe(&mut n4, 0, 2.0, 60.0, Lower::By(-5.0), 22.5, &g).unwrap_err().contains("No room"));
    assert!(lower_pipe(&mut n4, 0, 60.0, 40.0, Lower::By(-1.0), 45.0, &g).is_err());
}

#[test]
fn air_valves_at_high_points_and_drains_at_low_points() {
    // A hump between 20 and 50 m and a dip between 60 and 90 m.
    let g = |x: f64, _: f64| {
        Some(100.0 + if (20.0..=50.0).contains(&x) { 2.0 * ((x - 20.0) / 30.0 * std::f64::consts::PI).sin() } else if (60.0..=90.0).contains(&x) { -2.0 * ((x - 60.0) / 30.0 * std::f64::consts::PI).sin() } else { 0.0 })
    };
    let mut net = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 100.0)], &[(0, 1)]);
    net.parts.materials.iter_mut().for_each(|m| m.max_deflection = Some(10.0));
    lay_water(&mut net, &g).unwrap();
    let hl = high_low_points(&net);
    let air: Vec<&Appurtenance> = hl.iter().filter(|a| a.fitting == Fitting::AirValve).collect();
    let drain: Vec<&Appurtenance> = hl.iter().filter(|a| a.fitting == Fitting::Drain).collect();
    assert_eq!(air.len(), 1, "{hl:?}");
    assert_eq!(drain.len(), 1, "{hl:?}");
    assert!(air[0].s > 25.0 && air[0].s < 45.0, "{:?}", air[0]);
    assert!(drain[0].s > 65.0 && drain[0].s < 85.0, "{:?}", drain[0]);
    assert_eq!(air[0].pipe, "P1");
    // A node at a crest: both pipes fall away from it.
    let mut n2 = water_net(&[(0.0, 0.0, 99.0), (50.0, 0.0, 101.0), (100.0, 0.0, 99.0)], &[(0, 1), (1, 2)]);
    lay_water(&mut n2, &|x, _| Some(101.0 - (x - 50.0).abs() * 0.04)).unwrap();
    let hl = high_low_points(&n2);
    assert!(hl.iter().any(|a| a.node == "S2" && a.fitting == Fitting::AirValve), "{hl:?}");
    // Dead ends below their pipe are drains.
    assert!(hl.iter().any(|a| a.node == "S1" && a.fitting == Fitting::Drain), "{hl:?}");
}

#[test]
fn fittings_quantities() {
    // A tee at S2 with three caps, a gate valve at S5 and a hydrant at S4.
    let mut net = water_net(&[(0.0, 0.0, 50.0), (100.0, 0.0, 50.0), (200.0, 0.0, 50.0), (100.0, 100.0, 50.0), (150.0, 0.0, 50.0)], &[(0, 1), (1, 4), (4, 2), (1, 3)]);
    lay_water(&mut net, &|_, _| Some(50.0)).unwrap();
    let v = node_mut(&mut net, 4);
    v.fitting = Fitting::GateValve;
    v.auto = false;
    let h = node_mut(&mut net, 3);
    h.fitting = Fitting::Hydrant;
    h.auto = false;
    auto_fittings(&mut net);
    let q = fittings_list(&net);
    let count = |item: &str| q.iter().filter(|r| r.item == item).map(|r| r.count).sum::<usize>();
    assert_eq!(count("tee"), 1, "{q:?}");
    assert_eq!(count("cap"), 2, "{q:?}");
    assert_eq!(count("gate valve"), 1);
    assert_eq!(count("hydrant"), 1);
    assert!(q.iter().all(|r| r.size == "200 mm"), "{q:?}");
    // Vertical bends counted by size.
    lower_pipe(&mut net, 0, 40.0, 60.0, Lower::By(-1.0), 45.0, &|_, _| Some(50.0)).unwrap();
    let q = fittings_list(&net);
    assert_eq!(q.iter().find(|r| r.item == "45° bend (vertical)").map(|r| r.count), Some(4), "{q:?}");
}

#[test]
fn split_pipe_keeps_the_profile() {
    let g = |x: f64, _: f64| Some(100.0 + x * 0.05);
    let mut net = water_net(&[(0.0, 0.0, 100.0), (100.0, 0.0, 105.0)], &[(0, 1)]);
    lay_water(&mut net, &g).unwrap();
    let before = net.invert_at(0, 0.3);
    let id = split_pipe(&mut net, 0, 30.0).unwrap();
    assert_eq!(net.pipes.len(), 2);
    assert_eq!(net.pipes[0].to, id);
    assert_eq!(net.pipes[1].from, id);
    assert!(close(net.pipes[0].inv_end, before, 1e-9) && close(net.pipes[1].inv_start, before, 1e-9));
    assert!(close(net.length(0), 30.0, 1e-9) && close(net.length(1), 70.0, 1e-9));
    assert!(split_pipe(&mut net, 0, 0.0).is_err());
}

#[test]
fn water_setup_round_trips_and_old_files_keep_their_shape() {
    let mut net = water_net(&[(0.0, 0.0, 50.0), (100.0, 0.0, 50.0)], &[(0, 1)]);
    node_mut(&mut net, 0).source = Some(Source::Reservoir { head: 80.0 });
    node_mut(&mut net, 1).fitting = Fitting::Prv { setting: 30.0 };
    net.water = Some(WaterSetup { method: HeadLoss::DarcyWeisbach, ..Default::default() });
    let back = PipeNetwork::from_json(&net.to_json()).unwrap();
    assert_eq!(back, net);
    // A storm network writes none of the water fields.
    let mut storm = PipeNetwork::default();
    storm.set_kind(NetKind::Storm, &Catalog::shipped());
    let s = storm.new_structure(StructKind::Manhole, 0.0, 0.0);
    storm.structures.push(s);
    let t = storm.to_json();
    assert!(!t.contains("\"water\": {") && !t.contains("\"profile\"") && !t.contains("minorK"), "{t}");
}
