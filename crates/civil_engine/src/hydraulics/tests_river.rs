// SPDX-License-Identifier: GPL-3.0-or-later
//! H3: river models on synthetic project data, the compound-section
//! hand calculations, ineffective areas and levees, the mixed regime,
//! boundaries, the floodplain and the files.

use super::river::*;
use super::river_out::*;
use super::*;
use crate::project::Project;
use crate::test_support::TempDir;
use crate::Point;

const SI: Units = Units::si();

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

/// A straight alignment "River" running east, `len` m, stations growing
/// downstream; surface "EG" with z = 100 − s0·s + f(offset), on a grid of
/// columns at `cols` offsets and rows every 25 m (planar inside each cell,
/// so the TIN reproduces it exactly); sample line group "XS" every 25 m,
/// 20 m each side.
pub(super) fn river_project(tag: &str, len: f64, s0: f64, cols: &[f64], f: impl Fn(f64) -> f64) -> (TempDir, Project) {
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    let t = TempDir::new(tag);
    let p = Project::new("P", t.path());
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
    p.save_alignment(&AlignmentData { name: Some("River".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    save_surface(&p, len, s0, cols, &f);
    let mut g = crate::section::SampleLines::new("XS", "River");
    g.inc_tangent = 25.0;
    p.save_sample_group(&g).unwrap();
    (t, p)
}

fn save_surface(p: &Project, len: f64, s0: f64, cols: &[f64], f: &dyn Fn(f64) -> f64) {
    use crate::surface::{Definition, SurfaceData, Tin};
    let mut pts = Vec::new();
    let mut s = -25.0;
    while s <= len + 25.0 + 1e-9 {
        for &o in cols {
            // North is the alignment's left: offset −o.
            pts.push((Point::new(-o, s), 100.0 - s0 * s + f(o)));
        }
        s += 25.0;
    }
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let surf = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
    crate::project::write_json(&p.surface_path("EG"), &surf).unwrap();
}

pub(super) fn trapezoid(o: f64) -> f64 {
    (o.abs() - 2.0).max(0.0)
}

pub(super) const TRAP_COLS: [f64; 6] = [-25.0, -20.0, -2.0, 2.0, 20.0, 25.0];

pub(super) fn model(n: f64) -> RiverModel {
    RiverModel {
        alignment: "River".into(),
        group: "XS".into(),
        surface: "EG".into(),
        n: [n; 3],
        contraction: 0.0,
        expansion: 0.0,
        ..Default::default()
    }
}

/// HEC-RAS's compound section of the hand calculation: 20 m overbanks at
/// 2 m, a 10 m channel 2 m deep, end walls up to 5 m.
fn compound() -> IrregularSection {
    let pts = vec![(0.0, 5.0), (0.0, 2.0), (20.0, 2.0), (20.0, 0.0), (30.0, 0.0), (30.0, 2.0), (50.0, 2.0), (50.0, 5.0)];
    IrregularSection::new(pts, 20.0, 30.0, 0.05, 0.03, 0.05).unwrap()
}

#[test]
fn compound_channel_flow_split_and_alpha_match_a_hand_calculation() {
    // WS 3 m: LOB A = 20, P = 20 + 1 (end wall); channel A = 30,
    // P = 10 + 2 + 2; ROB as LOB. K = A·R^(2/3)/n:
    // K_lob = 387.199, K_ch = 1662.119, K_rob = 387.199, ΣK = 2436.516.
    // Q = 100: Q_lob = 15.891, Q_ch = 68.217, Q_rob = 15.891;
    // α = (ΣK³/A²)·A²/K³ = 1.82668.
    let sec = Section::Irregular(compound());
    let run = SteadyRun {
        nodes: vec![XsNode::new(0.0, sec, 0.0, 100.0, 0.0)],
        regime: FlowRegime::Subcritical,
        upstream: None,
        downstream: Some(Boundary::KnownWs(3.0)),
        friction: FrictionAverage::AverageConveyance,
        units: SI,
    };
    let n = standard_step(&run).unwrap().nodes[0];
    assert_close!(n.ws, 3.0, 1e-12);
    assert_close!(n.conveyance, 2436.516, 1e-3);
    for (got, want) in n.q_split.iter().zip([15.8915, 68.2170, 15.8915]) {
        assert_close!(*got, want, 1e-3);
    }
    assert_close!(n.alpha, 1.82668, 1e-5);
    assert_eq!(n.area_split, [20.0, 30.0, 20.0]);
    assert_eq!(n.top_width_split, [20.0, 10.0, 20.0]);
    for k in 0..3 {
        assert_close!(n.velocity_split[k], n.q_split[k] / n.area_split[k], 1e-12);
    }
    // Velocity head uses α and the mean velocity.
    assert_close!(n.velocity_head, n.alpha * (100.0f64 / 70.0).powi(2) / (2.0 * 9.81), 1e-12);
}

#[test]
fn ineffective_areas_and_levees_change_the_area() {
    let base = compound();
    let full = base.props_at_ws(3.0, &SI);
    assert_close!(full.area, 70.0, 1e-12);
    let lim = |s: f64, z: f64| Some(Limit { station: s, elevation: z });
    // Left ineffective area to the bank, up to 3.5 m: the LOB holds no
    // active area at 3 m, all of it again at 4 m.
    let ine = base.clone().with_limits([lim(20.0, 3.5), None], [None, None]).unwrap();
    let p = ine.props_at_ws(3.0, &SI);
    assert_close!(p.area, 50.0, 1e-12);
    assert_close!(p.lob.area, 0.0, 1e-12);
    assert_close!(p.lob.conveyance, 0.0, 1e-12);
    assert_close!(p.top_width, 30.0, 1e-12);
    assert_close!(ine.props_at_ws(4.0, &SI).area, base.props_at_ws(4.0, &SI).area, 1e-12);
    assert_close!(base.props_at_ws(4.0, &SI).area, 120.0, 1e-12);
    // Both sides.
    let both = base.clone().with_limits([lim(20.0, 3.5), lim(30.0, 3.5)], [None, None]).unwrap();
    assert_close!(both.props_at_ws(3.0, &SI).area, 30.0, 1e-12);
    // A left levee at 10 m, 3.5 m high on ground at 2 m: no water left of
    // it at 3 m (LOB A = 10, P = 10 + the levee face 1 m), all again at 4 m.
    let lev = base.clone().with_limits([None, None], [lim(10.0, 3.5), None]).unwrap();
    let p = lev.props_at_ws(3.0, &SI);
    assert_close!(p.lob.area, 10.0, 1e-12);
    assert_close!(p.lob.perimeter, 11.0, 1e-12);
    assert_close!(p.area, 60.0, 1e-12);
    assert!(!p.extended);
    let p4 = lev.props_at_ws(4.0, &SI);
    assert_close!(p4.area, 120.0, 1e-12);
    assert_close!(p4.lob.perimeter, 20.0 + 2.0, 1e-12);
    // Bad limits are refused.
    assert!(base.clone().with_limits([lim(-1.0, 3.0), None], [None, None]).is_err());
    assert!(base.clone().with_limits([lim(30.0, 3.0), lim(20.0, 3.0)], [None, None]).is_err());
    // The ground reads the higher end of a wall.
    assert_close!(base.ground_at(20.0), 2.0, 0.0);
    assert_close!(base.ground_at(25.0), 0.0, 0.0);
}

#[test]
fn multiple_critical_depths_pick_the_lowest_energy() {
    // Deep narrow channel, very wide overbanks: two minima.
    let pts = vec![(0.0, 6.0), (0.0, 3.0), (200.0, 3.0), (200.0, 0.0), (203.0, 0.0), (203.0, 3.0), (400.0, 3.0), (400.0, 6.0)];
    let s = IrregularSection::new(pts, 200.0, 203.0, 0.04, 0.03, 0.04).unwrap();
    let c = critical_depths(&s, 30.0, &SI).unwrap();
    let e = |y: f64| specific_energy(&s, 30.0, y, &SI);
    if c.depths.len() > 1 {
        assert!(c.depths.iter().all(|&y| e(y) >= e(c.primary) - 1e-12));
    }
    assert!(c.depths.contains(&c.primary));
}

#[test]
fn banks_are_guessed_where_the_ground_flattens() {
    let g = vec![(-30.0, 4.0), (-10.0, 3.5), (-4.0, 3.0), (-2.0, 0.0), (2.0, 0.0), (4.0, 3.0), (10.0, 3.2), (30.0, 3.4)];
    assert_eq!(guess_banks(&g), (-4.0, 4.0));
    // A plain V has no break: the ends.
    let v = vec![(-20.0, 2.0), (0.0, 0.0), (20.0, 2.0)];
    assert_eq!(guess_banks(&v), (-20.0, 20.0));
    // Wet edges walk out from the lowest point.
    assert_eq!(wet_edges(&v, 1.0), Some([-10.0, 10.0]));
    assert_eq!(wet_edges(&v, 3.0), Some([-20.0, 20.0]));
    assert_eq!(wet_edges(&v, -1.0), Some([0.0, 0.0]));
}

#[test]
fn steady_solver_on_a_prismatic_channel_matches_the_direct_step() {
    // Trapezoid b = 4 m, 1:1 sides, n = 0.03, S0 = 0.001, Q = 20 m³/s,
    // 3 m deep at the downstream end: an M1 backwater, sections every
    // 25 m from the project's surface and sample lines.
    let (_t, p) = river_project("riv-prism", 500.0, 0.001, &TRAP_COLS, trapezoid);
    let mut m = model(0.03);
    m.profiles = vec![FlowProfile::new("Q20", 20.0)];
    let bed = |s: f64| 100.0 - 0.001 * s;
    m.downstream = Bc::KnownWs { ws: bed(500.0) + 3.0 };
    let d = river_data(&p, &m).unwrap();
    let (xs, warn) = build_sections(&m, &d).unwrap();
    assert!(warn.is_empty(), "{warn:?}");
    assert_eq!(xs.len(), 21);
    for x in &xs {
        assert!(x.banks_guessed && x.banks == [-20.0, 20.0], "{} {:?} {:?}", x.station, x.banks, x.ground);
    }
    let r = run("Trap", &m, &d).unwrap();
    let pf = &r.profiles[0];
    assert!(pf.error.is_none(), "{:?}", pf.error);
    // H1's direct step on the same prismatic section, in fine steps.
    let sec = Section::Prismatic(PrismaticSection::new(Shape::trapezoidal(4.0, 1.0), 0.03).unwrap());
    let reach = PrismaticReach::new(sec, 20.0, 0.001);
    let yn = reach.normal_depth().unwrap().unwrap();
    let pts = reach.direct_step(3.0, yn + 0.05, 4000, 0.0).unwrap();
    let depth_at = |dist: f64| {
        for w in pts.windows(2) {
            let (a, b) = (-w[0].station, -w[1].station);
            if dist >= a - 1e-9 && dist <= b + 1e-9 {
                return w[0].depth + (w[1].depth - w[0].depth) * (dist - a) / (b - a);
            }
        }
        panic!("{dist} beyond the direct step");
    };
    for x in &pf.xs {
        assert_close!(x.min_el, bed(x.station), 1e-9);
        assert_close!(x.ws - x.min_el, depth_at(500.0 - x.station), 2e-3);
        assert_close!(x.alpha, 1.0, 1e-12);
        assert!(!x.supercritical && x.froude < 1.0);
    }
    // Every reach balances its energy.
    for w in pf.xs.windows(2) {
        assert_close!(w[0].egl, w[1].egl + w[0].friction_loss + w[0].ce_loss, 1e-6);
        assert_close!(w[0].reach_length, 25.0, 1e-9);
    }
}

#[test]
fn mixed_regime_places_the_jump_at_the_specific_force_match() {
    // Mild (0.05 %) 300 m, steep (2 %) 300 m, mild 600 m; rectangle 5 m,
    // n = 0.015, Q = 20 m³/s, normal depth at both ends.
    let sec = Section::Prismatic(PrismaticSection::new(Shape::Rectangular { b: 5.0 }, 0.015).unwrap());
    let slope = |x: f64| if (300.0..600.0).contains(&x) { 0.02 } else { 0.0005 };
    let mut nodes = Vec::new();
    let mut bed = 20.0;
    let dx = 10.0;
    for i in 0..=120 {
        let x = i as f64 * dx;
        let mut n = XsNode::new(x, sec.clone(), bed, 20.0, dx);
        n.contraction = 0.0;
        n.expansion = 0.0;
        nodes.push(n);
        bed -= slope(x) * dx;
    }
    let run = SteadyRun {
        nodes,
        regime: FlowRegime::Mixed,
        upstream: Some(Boundary::NormalDepth { slope: 0.0005 }),
        downstream: Some(Boundary::NormalDepth { slope: 0.0005 }),
        friction: FrictionAverage::AverageConveyance,
        units: SI,
    };
    let res = standard_step(&run).unwrap();
    assert_eq!(res.jump_at.len(), 1, "{:?}", res.jump_at);
    let j = res.jump_at[0];
    assert_eq!(res.jumps, vec![j.downstream]);
    assert_eq!(j.downstream, j.upstream + 1);
    assert!(j.station >= res.nodes[j.upstream].station && j.station <= res.nodes[j.downstream].station);
    // The upper mild reach is subcritical, the steep one supercritical
    // down to the jump, everything after it subcritical.
    assert!(res.nodes.iter().filter(|n| n.station < 290.0).all(|n| !n.supercritical));
    let first_super = res.nodes.iter().position(|n| n.supercritical).unwrap();
    assert!((290.0..=320.0).contains(&res.nodes[first_super].station), "{}", res.nodes[first_super].station);
    assert!(res.nodes[first_super..=j.upstream].iter().all(|n| n.supercritical));
    assert!(res.nodes[j.downstream..].iter().all(|n| !n.supercritical));
    // The jump sits where M(supercritical) − M(subcritical) changes sign:
    // the subcritical-only run gives one profile, a supercritical run
    // from critical depth at the first supercritical section the other.
    let m_of = |node: &XsNode, ws: f64| specific_force(&node.section, 20.0, ws - node.min_elevation(), &SI);
    let sub = standard_step(&SteadyRun { regime: FlowRegime::Subcritical, ..run.clone() }).unwrap();
    let start = first_super - 1;
    let sup = standard_step(&SteadyRun { nodes: run.nodes[start..].to_vec(), regime: FlowRegime::Supercritical, upstream: Some(Boundary::Critical), downstream: None, ..run.clone() }).unwrap();
    let gap = |i: usize| m_of(&run.nodes[i], sup.nodes[i - start].ws) - m_of(&run.nodes[i], sub.nodes[i].ws);
    let (d0, d1) = (gap(j.upstream), gap(j.downstream));
    assert!(d0 > 0.0 && d1 <= 0.0, "{d0} {d1}");
    let (s0, s1) = (run.nodes[j.upstream].station, run.nodes[j.downstream].station);
    assert_close!(j.station, s0 + d0 / (d0 - d1) * (s1 - s0), 1e-6);
    assert_close!(j.ws_before, sup.nodes[j.upstream - start].ws, 1e-9);
    assert_close!(j.ws_after, sub.nodes[j.downstream].ws, 1e-9);
    // Upstream of the jump the supercritical profile has the greater force.
    for i in first_super..j.upstream {
        assert!(gap(i) > 0.0, "{i}");
    }
    // The downstream end is at mild normal depth.
    let yn = PrismaticReach::new(sec.clone(), 20.0, 0.0005).normal_depth().unwrap().unwrap();
    assert_close!(res.nodes.last().unwrap().depth, yn, 1e-9);
}

#[test]
fn every_boundary_kind_sets_its_end() {
    let (_t, p) = river_project("riv-bc", 200.0, 0.001, &TRAP_COLS, trapezoid);
    let q = 20.0;
    let trap = PrismaticSection::new(Shape::trapezoidal(4.0, 1.0), 0.03).unwrap();
    let yn = |s: f64| normal_depth(&trap, q, s, &SI).unwrap().depth();
    let yc = critical_depth(&trap, q, &SI).unwrap();
    let go = |regime: RiverRegime, up: Bc, dn: Bc| {
        let mut m = model(0.03);
        m.profiles = vec![FlowProfile::new("Q", q)];
        m.regime = regime;
        m.upstream = up;
        m.downstream = dn;
        let d = river_data(&p, &m).unwrap();
        let r = run("B", &m, &d).unwrap();
        assert!(r.profiles[0].error.is_none(), "{:?}", r.profiles[0].error);
        r.profiles[0].xs.clone()
    };
    let bed = |s: f64| 100.0 - 0.001 * s;
    let sub = |dn: Bc| go(RiverRegime::Subcritical, Bc::Critical, dn);
    let xs = sub(Bc::KnownWs { ws: bed(200.0) + 2.5 });
    assert_close!(xs.last().unwrap().ws, bed(200.0) + 2.5, 1e-12);
    let xs = sub(Bc::Normal { slope: Some(0.002) });
    assert_close!(xs.last().unwrap().ws - bed(200.0), yn(0.002), 1e-6);
    // No slope: the bed slope between the last two sections (0.001).
    let xs = sub(Bc::Normal { slope: None });
    assert_close!(xs.last().unwrap().ws - bed(200.0), yn(0.001), 1e-6);
    let xs = sub(Bc::Critical);
    assert_close!(xs.last().unwrap().ws - bed(200.0), yc, 1e-6);
    assert_close!(xs.last().unwrap().crit_ws - bed(200.0), yc, 1e-6);
    // Supercritical runs start upstream.
    let sup = |up: Bc| go(RiverRegime::Supercritical, up, Bc::Critical);
    let xs = sup(Bc::Critical);
    assert_close!(xs[0].ws - bed(0.0), yc, 1e-6);
    let xs = sup(Bc::KnownWs { ws: bed(0.0) + 0.5 });
    assert_close!(xs[0].ws, bed(0.0) + 0.5, 1e-12);
    assert!(xs[0].supercritical);
    let xs = sup(Bc::Normal { slope: Some(0.05) });
    assert_close!(xs[0].ws - bed(0.0), yn(0.05), 1e-6);
    // A profile's own boundary wins over the model's.
    let mut m = model(0.03);
    let mut pf = FlowProfile::new("Own", q);
    pf.downstream = Some(Bc::KnownWs { ws: bed(200.0) + 2.0 });
    m.profiles = vec![pf, FlowProfile::new("Model", q)];
    m.downstream = Bc::KnownWs { ws: bed(200.0) + 3.0 };
    let d = river_data(&p, &m).unwrap();
    let r = run("B", &m, &d).unwrap();
    assert_close!(r.profiles[0].xs.last().unwrap().ws, bed(200.0) + 2.0, 1e-12);
    assert_close!(r.profiles[1].xs.last().unwrap().ws, bed(200.0) + 3.0, 1e-12);
    // Typed forms.
    assert_eq!(Bc::parse("ws:101.5").unwrap(), Bc::KnownWs { ws: 101.5 });
    assert_eq!(Bc::parse("101.5").unwrap(), Bc::KnownWs { ws: 101.5 });
    assert_eq!(Bc::parse("NORMAL").unwrap(), Bc::Normal { slope: None });
    assert_eq!(Bc::parse("normal:0.002").unwrap(), Bc::Normal { slope: Some(0.002) });
    assert_eq!(Bc::parse("critical").unwrap(), Bc::Critical);
    assert!(Bc::parse("normal:-1").is_err() && Bc::parse("weir").is_err());
    for b in [Bc::KnownWs { ws: 3.25 }, Bc::Normal { slope: None }, Bc::Normal { slope: Some(0.01) }, Bc::Critical] {
        assert_eq!(Bc::parse(&b.text()).unwrap(), b);
    }
}

#[test]
fn upstream_stationing_turns_the_sections_and_flow_changes_apply_downstream() {
    let (_t, p) = river_project("riv-up", 200.0, -0.001, &TRAP_COLS, trapezoid);
    // Stations grow upstream: the bed rises with the station.
    let mut m = model(0.03);
    m.stationing = Stationing::Upstream;
    let mut pf = FlowProfile::new("Q", 10.0);
    pf.changes.push(FlowChange { station: 100.0, q: 15.0 });
    m.profiles = vec![pf.clone()];
    m.downstream = Bc::Normal { slope: None };
    // Asymmetric banks typed as offsets: river left is the alignment's right.
    m.setting_mut(100.0).banks = Some([-3.0, 5.0]);
    let d = river_data(&p, &m).unwrap();
    let (xs, _) = build_sections(&m, &d).unwrap();
    assert_eq!(xs[0].station, 200.0, "upstream first");
    let at100 = xs.iter().find(|x| x.station == 100.0).unwrap();
    assert_eq!(at100.banks, [5.0, -3.0], "river left, river right");
    assert_eq!(at100.section.banks(), (-5.0, 3.0), "XS stations grow to the river's right");
    assert_eq!(discharge_at(&m, &pf, 200.0), 10.0);
    assert_eq!(discharge_at(&m, &pf, 100.0), 15.0);
    assert_eq!(discharge_at(&m, &pf, 0.0), 15.0);
    let r = run("Up", &m, &d).unwrap();
    let x = &r.profiles[0].xs;
    assert!(r.profiles[0].error.is_none(), "{:?}", r.profiles[0].error);
    assert_eq!(x.first().unwrap().q, 10.0);
    assert_eq!(x.last().unwrap().q, 15.0);
    assert!(x.windows(2).all(|w| w[0].egl > w[1].egl), "energy falls downstream");
}

#[test]
fn floodplain_on_a_v_valley_matches_the_analytic_top_widths() {
    // z = 100 − 0.001·s + 0.1·|o|: top width 2·(WS − bed)/0.1.
    let k = 0.1;
    let (_t, p) = river_project("riv-v", 300.0, 0.001, &[-30.0, -20.0, 0.0, 20.0, 30.0], |o| k * o.abs());
    let bed = |s: f64| 100.0 - 0.001 * s;
    let mut m = model(0.035);
    m.profiles = vec![FlowProfile::new("Q5", 5.0)];
    m.downstream = Bc::KnownWs { ws: bed(300.0) + 1.5 };
    m.flood_step = 2.5;
    let d = river_data(&p, &m).unwrap();
    let r = run("V", &m, &d).unwrap();
    let pf = &r.profiles[0];
    for x in &pf.xs {
        let t = 2.0 * (x.ws - bed(x.station)) / k;
        assert_close!(x.top_width, t, 1e-6);
        assert_close!(x.edges[1] - x.edges[0], t, 1e-6);
        assert_close!(x.edges[0], -t / 2.0, 1e-6);
    }
    let cuts = profile_floodplain(&m, &d, pf);
    // Every 2.5 m over 300 m, the sections included.
    assert_eq!(cuts.len(), 121);
    for c in &cuts {
        let t = 2.0 * (c.ws - bed(c.station)) / k;
        assert_close!(c.edges[1] - c.edges[0], t, 1e-6);
        assert_close!(c.left.distance(c.right), t, 1e-6);
    }
    // Between sections the WS is linear in station.
    let x0 = &pf.xs[0];
    let x1 = &pf.xs[1];
    let mid = cuts.iter().find(|c| (c.station - (x0.station + x1.station) / 2.0).abs() < 1e-9).unwrap();
    assert_close!(mid.ws, (x0.ws + x1.ws) / 2.0, 1e-12);
    // The polygon's area is ∫T ds (T linear between cuts).
    let poly = flood_polygon(&cuts);
    assert_eq!(poly.len(), 2 * cuts.len());
    let want: f64 = cuts.windows(2).map(|w| (w[1].station - w[0].station) * (w[0].edges[1] - w[0].edges[0] + w[1].edges[1] - w[1].edges[0]) / 2.0).sum();
    assert_close!(polygon_area(&poly), want, 1e-6 * want);
}

#[test]
fn model_and_results_round_trip_and_the_files_list() {
    let t = TempDir::new("riv-files");
    let dir = t.path();
    assert!(river_names(dir).is_empty());
    assert!(load_river(dir, "x").unwrap_err().contains("none yet"));
    let mut m = model(0.04);
    m.stationing = Stationing::Upstream;
    m.regime = RiverRegime::Mixed;
    m.upstream = Bc::Normal { slope: Some(0.003) };
    m.downstream = Bc::KnownWs { ws: 98.25 };
    let mut pf = FlowProfile::new("100 yr", 250.0);
    pf.changes.push(FlowChange { station: 120.0, q: 300.0 });
    pf.upstream = Some(Bc::Critical);
    m.profiles = vec![FlowProfile::new("2 yr", 40.0), pf];
    let s = m.setting_mut(50.0);
    s.banks = Some([-6.0, 7.5]);
    s.n = Some([0.08, 0.035, 0.07]);
    s.lengths = Some([30.0, 25.0, 20.0]);
    s.contraction = Some(0.3);
    s.expansion = Some(0.5);
    s.ineffective = [Some([-10.0, 101.0]), None];
    s.levees = [None, Some([12.0, 102.5])];
    m.setting_mut(75.0).n_changes = vec![[-20.0, 0.07], [-5.0, 0.03], [5.0, 0.06]];
    m.setting_mut(10.0);
    m.tidy();
    assert_eq!(m.xs.len(), 2, "empty settings dropped");
    let back = RiverModel::from_json(&m.to_json()).unwrap();
    assert_eq!(back, m);
    // Missing fields read as defaults.
    let min = RiverModel::from_json(r#"{"alignment":"A","group":"G","surface":"S"}"#).unwrap();
    assert_eq!(min.n, [0.06, 0.035, 0.06]);
    assert_eq!((min.contraction, min.expansion), (0.1, 0.3));
    assert_eq!(min.profiles.len(), 1);
    assert!(RiverModel::from_json("[1]").is_err() && RiverModel::from_json(r#"{"kind":"x"}"#).is_err());
    save_river(dir, "Creek A", &m).unwrap();
    assert!(save_river(dir, "a/b", &m).unwrap_err().contains("may hold"));
    let res = RiverResults {
        river: "Creek A".into(),
        alignment: "River".into(),
        group: "XS".into(),
        surface: "EG".into(),
        regime: RiverRegime::Mixed,
        inputs_hash: "abc".into(),
        date: "2026-11-15".into(),
        profiles: vec![ProfileResult { name: "2 yr".into(), xs: vec![], jumps: vec![JumpResult { station: 1.0, from_station: 0.0, to_station: 2.0, ws_before: 1.0, ws_after: 2.0 }], error: Some("x".into()), structures: vec![] }],
        warnings: vec!["w".into()],
    };
    save_results(dir, "Creek A", &res).unwrap();
    assert_eq!(load_results(dir, "Creek A").unwrap(), res);
    assert_eq!(river_names(dir), ["Creek A"], "results files are not rivers");
    let (real, got) = load_river(dir, "creek_a").unwrap();
    assert_eq!((real.as_str(), &got), ("Creek A", &m));
    delete_river(dir, "Creek A").unwrap();
    assert!(river_names(dir).is_empty());
    assert!(rivers_dir(dir).join("deleted").join("Creek A.results.json").is_file());
}

#[test]
fn results_go_out_of_date_and_feed_the_reports() {
    let (_t, p) = river_project("riv-stale", 100.0, 0.001, &TRAP_COLS, trapezoid);
    let mut m = model(0.03);
    m.profiles = vec![FlowProfile::new("2 yr", 5.0), FlowProfile::new("100 yr", 20.0)];
    m.downstream = Bc::Normal { slope: None };
    save_river(&p.dir, "Creek", &m).unwrap();
    assert_eq!(out_of_date(&p, "Creek"), None, "no results yet");
    let d = river_data(&p, &m).unwrap();
    let r = run("Creek", &m, &d).unwrap();
    save_results(&p.dir, "Creek", &r).unwrap();
    assert_eq!(out_of_date(&p, "Creek"), Some(false));
    // Reports: one row per section per profile.
    let meta = crate::report_sources::Meta::new("P", "2026-11-15");
    let t = profile_table(&meta, "Creek", &m, &r, false);
    assert_eq!(t.len(), 2 * 5);
    let csv = t.to_csv();
    assert!(csv.contains("W.S. Elev") && csv.contains("100 yr"), "{csv}");
    let x = xs_table(&meta, "Creek", &m, &r, true);
    assert!(x.to_csv().contains("Q Channel") && x.to_html().contains("OUT OF DATE"));
    use crate::report_creator::sources::{load, Params, SourceKind};
    let set = load(&p, SourceKind::RiverResults, &Params::default()).unwrap();
    assert_eq!(set.rows.len(), 10);
    assert!(set.rows.iter().all(|r| r.len() == set.fields.len()));
    let status = set.field("Status").unwrap();
    assert_eq!(set.rows[0][status], crate::report::Cell::Text("current".into()));
    // A surface edit marks them out of date.
    save_surface(&p, 100.0, 0.001, &TRAP_COLS, &|o| trapezoid(o) * 1.1);
    assert_eq!(out_of_date(&p, "Creek"), Some(true));
    // So does a model edit.
    save_surface(&p, 100.0, 0.001, &TRAP_COLS, &trapezoid);
    assert_eq!(out_of_date(&p, "Creek"), Some(false));
    m.n = [0.04; 3];
    save_river(&p.dir, "Creek", &m).unwrap();
    assert_eq!(out_of_date(&p, "Creek"), Some(true));
    // Ineffective areas and levees reach the solver through the model.
    let mut m2 = model(0.03);
    m2.profiles = vec![FlowProfile::new("Q", 20.0)];
    m2.downstream = Bc::KnownWs { ws: 99.9 + 3.0 };
    let base = run("A", &m2, &river_data(&p, &m2).unwrap()).unwrap();
    for s in [0.0, 25.0, 50.0, 75.0, 100.0] {
        let x = m2.setting_mut(s);
        x.ineffective = [Some([-1.0, 200.0]), None];
        x.levees = [None, Some([1.5, 200.0])];
    }
    let cut = run("B", &m2, &river_data(&p, &m2).unwrap()).unwrap();
    let (a, b) = (base.profiles[0].xs.last().unwrap(), cut.profiles[0].xs.last().unwrap());
    assert!(b.area < a.area - 1.0, "{} vs {}", b.area, a.area);
    assert!(b.edges[1] <= 1.5 + 1e-9, "the levee holds the water: {:?}", b.edges);
}
