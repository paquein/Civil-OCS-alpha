// SPDX-License-Identifier: GPL-3.0-or-later
//! Gradually varied flow and standard-step tests.

use super::*;

const US: Units = Units::us();
const SI: Units = Units::si();

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

/// Chow, Open-Channel Hydraulics, Example 10.1: trapezoid b = 20 ft,
/// z = 2, n = 0.025, S0 = 0.0016, α = 1.10, Q = 400 ft³/s; a dam raises
/// the water to 5 ft just behind it; M1 profile upstream by direct step
/// with the arithmetic mean friction slope (Chow's tabular method).
fn chow_10_1() -> PrismaticReach {
    let sec = PrismaticSection::new(Shape::trapezoidal(20.0, 2.0), 0.025).unwrap().with_alpha(1.10);
    let mut r = PrismaticReach::new(Section::Prismatic(sec), 400.0, 0.0016);
    r.units = US;
    r.friction = FrictionAverage::Arithmetic;
    r
}

#[test]
fn chow_10_1_classification() {
    let r = chow_10_1();
    let (slope, kind) = r.classify(5.0).unwrap();
    assert_eq!(slope, SlopeClass::Mild);
    assert_eq!(kind, ProfileType::M1);
    assert_eq!(r.classify(3.0).unwrap().1, ProfileType::M2);
    assert_eq!(r.classify(1.5).unwrap().1, ProfileType::M3);
}

#[test]
fn chow_10_1_m1_backwater_by_direct_step() {
    let r = chow_10_1();
    let pts = r.direct_step(5.0, 3.4, 16, 0.0).unwrap();
    // First row of Chow's Table 10-1: A = 150 ft², R = 3.54 ft,
    // V = 2.667 ft/s, E = 5.121 ft.
    assert_close!(pts[0].energy, 5.1215, 1e-4);
    assert_close!(pts[0].velocity, 2.6667, 1e-4);
    // Distances upstream (negative stations), recomputed with Chow's
    // tabular method in 0.1 ft depth steps by an independent Python script
    // (Chow's printed table uses other depth steps): 402.53 ft at
    // y = 4.5 ft and 2280.53 ft at y = 3.40 ft.
    assert_close!(-pts[5].station, 402.528, 0.01);
    assert_close!(-pts[16].station, 2280.526, 0.01);
    // Water surface rises upstream towards normal depth, never past it.
    assert!(pts.windows(2).all(|w| w[1].station < w[0].station));
    let yn = r.normal_depth().unwrap().unwrap();
    assert_close!(yn, 3.356, 0.001);
    assert!(r.direct_step(5.0, 3.0, 10, 0.0).is_err(), "cannot cross yn");
}

#[test]
fn standard_step_matches_direct_step_on_same_stations() {
    // The direct step's stations as cross sections: the standard step
    // solves the same energy equation, so depths agree to solver precision.
    for fa in [FrictionAverage::AverageConveyance, FrictionAverage::Arithmetic, FrictionAverage::Geometric, FrictionAverage::Harmonic] {
        let mut r = chow_10_1();
        r.friction = fa;
        let pts = r.direct_step(5.0, 3.4, 16, 0.0).unwrap();
        let mut sorted = pts.clone();
        sorted.sort_by(|a, b| a.station.total_cmp(&b.station));
        let nodes: Vec<XsNode> = sorted
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let next = sorted.get(i + 1).map_or(0.0, |n| n.station - p.station);
                let mut n = XsNode::new(p.station, r.section.clone(), p.bed, 400.0, next);
                n.contraction = 0.0;
                n.expansion = 0.0;
                n
            })
            .collect();
        let run = SteadyRun {
            nodes,
            regime: FlowRegime::Subcritical,
            upstream: None,
            downstream: Some(Boundary::KnownWs(r.bed(0.0) + 5.0)),
            friction: fa,
            units: US,
        };
        let res = standard_step(&run).unwrap();
        for (p, n) in sorted.iter().zip(&res.nodes) {
            assert_close!(n.depth, p.depth, 1e-7);
            assert!(!n.defaulted_to_critical && !n.supercritical);
        }
    }
}

#[test]
fn fixed_step_profile_follows_direct_step() {
    let mut r = chow_10_1();
    r.friction = FrictionAverage::AverageConveyance;
    let ds = r.direct_step(5.0, 3.4, 160, 0.0).unwrap();
    let prof = r.profile(0.0, 5.0, 2500.0, 10.0).unwrap();
    assert_eq!(prof.kind, ProfileType::M1);
    assert_eq!(prof.direction, Direction::Upstream);
    assert!(!prof.reached_critical);
    // Compare at the direct-step stations by linear interpolation.
    for p in ds.iter().step_by(20) {
        let i = prof.points.partition_point(|q| q.station < p.station);
        let (a, b) = (&prof.points[i - 1], &prof.points[i.min(prof.points.len() - 1)]);
        let t = if b.station > a.station { (p.station - a.station) / (b.station - a.station) } else { 0.0 };
        let y = a.depth + t * (b.depth - a.depth);
        assert_close!(y, p.depth, 2e-3);
    }
}

#[test]
fn steep_channel_s2_runs_downstream() {
    // Steep rectangle entered at critical depth: S2 drawdown to yn.
    let sec = PrismaticSection::new(Shape::Rectangular { b: 3.0 }, 0.013).unwrap();
    let r = PrismaticReach::new(Section::Prismatic(sec), 6.0, 0.02);
    let yc = r.critical_depth().unwrap();
    let yn = r.normal_depth().unwrap().unwrap();
    assert!(yn < yc);
    let prof = r.profile(0.0, yc, 200.0, 2.0).unwrap();
    assert_eq!(prof.slope, SlopeClass::Steep);
    assert_eq!(prof.direction, Direction::Downstream);
    assert!(prof.points.windows(2).all(|w| w[1].depth <= w[0].depth + 1e-9));
    let last = prof.points.last().unwrap();
    assert!(last.depth > yn && last.depth - yn < 0.01 * yn, "approaches yn: {} vs {yn}", last.depth);
    assert!(last.froude > 1.0);
    // Mid-profile depth is an S2.
    let mid = prof.points[prof.points.len() / 4].depth;
    assert_eq!(classify_profile(0.02, Some(yn), yc, mid), ProfileType::S2);
}

#[test]
fn profile_classes() {
    use ProfileType::*;
    assert_eq!(classify_profile(0.001, Some(2.0), 1.0, 0.5), M3);
    assert_eq!(classify_profile(0.01, Some(0.5), 1.0, 2.0), S1);
    assert_eq!(classify_profile(0.01, Some(0.5), 1.0, 0.3), S3);
    assert_eq!(classify_profile(0.004, Some(1.0), 1.0, 1.5), C1);
    assert_eq!(classify_profile(0.004, Some(1.0), 1.0, 0.5), C3);
    assert_eq!(classify_profile(0.0, None, 1.0, 1.5), H2);
    assert_eq!(classify_profile(0.0, None, 1.0, 0.5), H3);
    assert_eq!(classify_profile(-0.001, None, 1.0, 1.5), A2);
    assert_eq!(classify_profile(-0.001, None, 1.0, 0.5), A3);
    assert_eq!(classify_profile(0.001, Some(2.0), 1.0, 2.0), Uniform);
    assert_eq!(classify_profile(0.001, Some(2.0), 1.0, 1.0), CriticalDepth);
}

#[test]
fn mixed_regime_steep_to_mild_has_one_jump() {
    // 300 m at 2 % then 600 m at 0.05 %, rectangle 5 m, n = 0.015,
    // Q = 20 m³/s; enters at critical depth, leaves at normal depth.
    let sec = Section::Prismatic(PrismaticSection::new(Shape::Rectangular { b: 5.0 }, 0.015).unwrap());
    let mut nodes = Vec::new();
    let mut bed = 10.0;
    let dx = 10.0;
    for i in 0..=90 {
        let x = i as f64 * dx;
        let mut n = XsNode::new(x, sec.clone(), bed, 20.0, dx);
        n.contraction = 0.0;
        n.expansion = 0.0;
        nodes.push(n);
        bed -= if x < 300.0 { 0.02 * dx } else { 0.0005 * dx };
    }
    let run = SteadyRun {
        nodes,
        regime: FlowRegime::Mixed,
        upstream: Some(Boundary::Critical),
        downstream: Some(Boundary::NormalDepth { slope: 0.0005 }),
        friction: FrictionAverage::AverageConveyance,
        units: SI,
    };
    let res = standard_step(&run).unwrap();
    assert_eq!(res.jumps.len(), 1, "{:?}", res.jumps);
    let j = res.jumps[0];
    assert!(res.nodes[1..j].iter().all(|n| n.supercritical));
    assert!(res.nodes[j..].iter().all(|n| !n.supercritical));
    // Downstream end at mild normal depth.
    let reach = PrismaticReach::new(sec.clone(), 20.0, 0.0005);
    let yn = reach.normal_depth().unwrap().unwrap();
    assert_close!(res.nodes.last().unwrap().depth, yn, 1e-9);
    // Subcritical-only run of the same reach defaults to critical at the
    // break in slope (no subcritical root on the steep part).
    let sub = standard_step(&SteadyRun { regime: FlowRegime::Subcritical, ..run.clone() }).unwrap();
    assert!(sub.nodes.iter().any(|n| n.defaulted_to_critical));
}

#[test]
fn flow_change_and_weighted_lengths_on_irregular_sections() {
    // Three identical natural sections 100 m apart; overbank lengths
    // differ from the channel's; flow rises at the middle section.
    let pts = vec![(0.0, 13.0), (40.0, 12.0), (48.0, 10.0), (52.0, 10.0), (60.0, 12.0), (100.0, 13.0)];
    let xs = Section::Irregular(IrregularSection::new(pts, 40.0, 60.0, 0.06, 0.03, 0.06).unwrap());
    let mk = |st: f64, drop: f64, q: f64| {
        let mut n = XsNode::new(st, xs.clone(), -drop, q, 100.0);
        n.lengths = ReachLengths { lob: 120.0, channel: 100.0, rob: 80.0 };
        n
    };
    let run = SteadyRun {
        nodes: vec![mk(0.0, 0.0, 40.0), mk(100.0, 0.1, 60.0), mk(200.0, 0.2, 60.0)],
        regime: FlowRegime::Subcritical,
        upstream: None,
        downstream: Some(Boundary::NormalDepth { slope: 0.001 }),
        friction: FrictionAverage::AverageConveyance,
        units: SI,
    };
    let res = standard_step(&run).unwrap();
    for w in res.nodes.windows(2) {
        // Energy balance per reach: EGL up = EGL down + head loss.
        assert_close!(w[0].egl, w[1].egl + w[0].head_loss, 1e-7);
        assert!(w[0].egl > w[1].egl);
    }
    assert!(res.nodes.iter().all(|n| !n.supercritical && n.froude < 1.0));
    assert!(res.nodes.iter().all(|n| n.depth > 2.0), "overbanks flowing: {:?}", res.nodes.iter().map(|n| n.depth).collect::<Vec<_>>());
    assert!(res.nodes[0].alpha > 1.0);
    // Missing boundary: refused.
    assert!(standard_step(&SteadyRun { downstream: None, ..run }).is_err());
}

#[test]
fn friction_averages() {
    let (q, k1, k2) = (10.0, 100.0, 300.0);
    let (s1, s2) = (0.01, 1.0 / 900.0);
    assert_close!(FrictionAverage::AverageConveyance.average(q, k1, q, k2), (20.0f64 / 400.0).powi(2), 1e-15);
    assert_close!(FrictionAverage::Arithmetic.average(q, k1, q, k2), (s1 + s2) / 2.0, 1e-15);
    assert_close!(FrictionAverage::Geometric.average(q, k1, q, k2), (s1 * s2).sqrt(), 1e-15);
    assert_close!(FrictionAverage::Harmonic.average(q, k1, q, k2), 2.0 * s1 * s2 / (s1 + s2), 1e-15);
}
