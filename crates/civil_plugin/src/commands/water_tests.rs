// SPDX-License-Identifier: GPL-3.0-or-later
//! U2 in the plugin: the water commands' parsing, a network made, fitted,
//! sourced, demanded, lowered and run end to end on a synthetic project,
//! its reports, and the drawing (3D polylines on the sampled centre line,
//! fitting glyphs, pressure labels).

use super::*;
use super::super::pipes::{apply_net_options, pipe_net};
use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
use crate::pipedraw::{self, Lay};
use civil_engine::hydraulics::catalog::Catalog;
use civil_engine::hydraulics::pipenet::{NetKind, StructKind};
use civil_engine::surface::{Definition, SurfaceData, Tin};

/// z = 100 − 0.01 × northing.
fn sloping() -> SurfaceData {
    let pts = [(-50.0, -100.0), (-50.0, 100.0), (300.0, -100.0), (300.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 100.0 - 0.01 * n)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

fn project(tag: &str) -> Project {
    let p = hunt_project(tag, 200.0, false, 100.0);
    p.save_surface(&sloping()).unwrap();
    p
}

fn run(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) {
    with_config(p, || f(host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
}

fn refused(p: &Project, f: fn(&mut dyn HostApi, &str), args: &str) -> String {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host.errors.last().cloned().unwrap_or_else(|| panic!("{args}: not refused ({:?})", host.infos))
}

fn load(p: &Project, name: &str) -> PipeNetwork {
    pipenet::load_network(&p.dir, name).unwrap().1
}

#[test]
fn water_command_options_parse() {
    // RD_WATERFIT.
    let f = parse_fit(&split_args("AT=S2 TYPE=gate OPEN=no K=0.3").0).unwrap();
    assert_eq!(f.at, FitAt::Node("S2".into()));
    assert_eq!((f.fitting, f.open, f.k), (Some(Fitting::GateValve), Some(false), Some(Some(0.3))));
    let f = parse_fit(&split_args("PIPE=P1 STA=12.5 TYPE=hydrant FIRE=30").0).unwrap();
    assert_eq!(f.at, FitAt::Along("P1".into(), 12.5));
    assert_eq!((f.fitting, f.fire), (Some(Fitting::Hydrant), Some(0.03)));
    let f = parse_fit(&split_args("STA=0+045 TYPE=prv SETTING=35 DOWN=P_2").0).unwrap();
    assert_eq!(f.at, FitAt::Station(45.0));
    assert_eq!((f.fitting, f.down.as_deref()), (Some(Fitting::Prv { setting: 35.0 }), Some("P 2")));
    assert_eq!(parse_fit(&split_args("AT=S1 TYPE=auto").0).unwrap().fitting, None);
    assert_eq!(parse_fit(&split_args("AT=S1 TYPE=bend ANGLE=22.5").0).unwrap().fitting, Some(Fitting::Bend { angle: 22.5 }));
    for (bad, why) in [
        ("TYPE=tee", "Say where"),
        ("AT=S1", "TYPE="),
        ("AT=S1 TYPE=pipe", "TYPE=pipe"),
        ("AT=S1 TYPE=prv", "SETTING"),
        ("AT=S1 TYPE=bend", "ANGLE"),
        ("AT=S1 TYPE=tee OPEN=no", "valves"),
        ("AT=S1 TYPE=pump", "RD_WATERSOURCE"),
        ("AT=S1 TYPE=tee COLOR=red", "Unknown"),
    ] {
        let e = parse_fit(&split_args(bad).0).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    // RD_WATERLOWER.
    let (pipe, from, to, ch, b) = parse_lower(&split_args("PIPE=P1 FROM=40 TO=60 DZ=-1.5").0).unwrap();
    assert_eq!((pipe.as_str(), from, to, ch, b), ("P1", 40.0, 60.0, Lower::By(-1.5), 45.0));
    let (_, _, _, ch, b) = parse_lower(&split_args("PIPE=P1 FROM=40 TO=60 ELEV=95 BENDS=22.5").0).unwrap();
    assert_eq!((ch, b), (Lower::To(95.0), 22.5));
    for (bad, why) in [("FROM=1 TO=2 DZ=1", "PIPE"), ("PIPE=P1 FROM=1 TO=2", "DZ"), ("PIPE=P1 FROM=1 TO=2 DZ=1 ELEV=3", "not both"), ("PIPE=P1 FROM=1 TO=2 DZ=1 BENDS=30", "BENDS")] {
        let e = parse_lower(&split_args(bad).0).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    // RD_WATERRUN: the scenario and setup changes.
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Water, &Catalog::shipped());
    let o = parse_run(&mut net, &split_args("SCENARIO=fire HYDRANT=H_1 FLOW=40 PMIN=20 METHOD=dw").0).unwrap();
    assert_eq!(o.scenario, Scenario::Fire { hydrant: "H 1".into(), flow: Some(0.04) });
    let w = net.water.clone().unwrap();
    assert_eq!((w.min_pressure, w.method), (20.0, HeadLoss::DarcyWeisbach));
    assert_eq!(parse_run(&mut net, &split_args("SCENARIO=peakhour HOUR=7").0).unwrap(), RunOptions { scenario: Scenario::PeakHour, hour: Some(7) });
    for (bad, why) in [("SCENARIO=fire", "HYDRANT"), ("HYDRANT=H1", "SCENARIO=FIRE"), ("SCENARIO=night", "SCENARIO"), ("PMIN=80 PMAX=40", "minimum"), ("COLOR=1", "Unknown")] {
        let e = parse_run(&mut net.clone(), &split_args(bad).0).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    // Pump curves in l/s:m.
    let c = curve_points("50:40").unwrap();
    assert_eq!(c.points, vec![[0.05, 40.0]]);
    assert!(curve_points("0:60,40:50,80:30").is_ok());
    assert!(curve_points("40").is_err() && curve_points("0:30,40:50,80:60").is_err());
    // RD_PIPENET's water options; refused on a gravity network.
    let (said, _) = apply_net_options(&mut net, &split_args("FG=Final_Grade STEP=2.5 METHOD=hw EXTRACOVER=0.2").0).unwrap();
    assert!(said.iter().any(|s| s.starts_with("FG")), "{said:?}");
    let w = net.water.unwrap();
    assert_eq!((w.finished.as_str(), w.step, w.method, w.extra_cover), ("Final Grade", 2.5, HeadLoss::HazenWilliams, 0.2));
    let e = apply_net_options(&mut PipeNetwork::default(), &split_args("FG=X").0).unwrap_err();
    assert!(e.contains("water"), "{e}");
}

#[test]
fn a_water_network_end_to_end() {
    let p = project("water_e2e");
    let mut host = TestHost::new();
    // A loop S1-S2-S3-S4 with a tail S4-S5: rims on the sloping EG.
    run(&p, &mut host, pipe_net, "W KIND=water AT=0,0;0,60;40,60;40,0");
    let mut net = load(&p, "W");
    assert_eq!(net.kind, NetKind::Water);
    assert!(net.structures.iter().all(|s| s.kind == StructKind::Fitting), "water layouts are plain nodes");
    assert_eq!(net.rules.min_cover, 1.0);
    // Close the loop by hand.
    let (a, b) = (net.structures[3].id.clone(), net.structures[0].id.clone());
    let pp = net.new_pipe(&a, &b);
    net.pipes.push(pp);
    pipenet::save_network(&p.dir, "W", &net).unwrap();
    // Without a source the run is refused clearly.
    assert!(refused(&p, water_run, "W").contains("no reservoir or tank"));
    run(&p, &mut host, water_source, "W AT=S1 RESERVOIR HEAD=150");
    run(&p, &mut host, water_demand, "W AT=S3 Q=8");
    run(&p, &mut host, water_demand, "W AT=S2,S4 Q=2.5");
    run(&p, &mut host, water_fit, "W AT=S2 TYPE=gate");
    run(&p, &mut host, water_fit, "W PIPE=P2 STA=20 TYPE=hydrant FIRE=25");
    let net = load(&p, "W");
    assert_eq!(net.structures.len(), 5);
    let h = net.structures.iter().find(|s| s.kind == StructKind::Hydrant).unwrap();
    assert!((h.x - 20.0).abs() < 1e-9 && (h.y - 60.0).abs() < 1e-9, "{h:?}");
    assert_eq!(h.water.as_ref().unwrap().fire_flow, 0.025);
    // S1 holds 2 pipes at a right angle: a 90° bend; S3 a bend too.
    assert_eq!(net.structures[0].water.as_ref().unwrap().fitting, Fitting::Bend { angle: 90.0 });
    assert_eq!(net.structures[1].water.as_ref().unwrap().fitting, Fitting::GateValve);
    // Average day.
    run(&p, &mut host, water_run, "W");
    let r = pipenet::load_results(&p.dir, "W").unwrap();
    let w = r.water.clone().unwrap();
    assert!(w.converged && w.imbalance < 1e-6, "{:?}", w.warnings);
    assert!((w.total_demand - 0.013).abs() < 1e-12);
    for n in w.nodes.iter().filter(|n| n.source.is_empty()) {
        // ~150 − 99.x: about 50 m, inside 14–70.
        let pr = n.pressure.unwrap();
        assert!(pr > 45.0 && pr < 55.0, "{}: {pr}", n.id);
        assert!(n.flags.is_empty() || n.flags.iter().all(|f| !f.contains("pressure")), "{:?}", n.flags);
    }
    assert_eq!(pipenet::out_of_date(&p.core(), "W"), Some(false));
    for f in ["W_WaterNodes.csv", "W_WaterLinks.csv", "W_WaterFittings.csv", "W_PipeQuantities.csv", "W_WaterNodes.html"] {
        assert!(p.dir.join("reports").join(f).is_file(), "{f}");
    }
    let csv = std::fs::read_to_string(p.dir.join("reports").join("W_WaterNodes.csv")).unwrap();
    assert!(csv.contains("Pressure kPa"), "{csv}");
    let links = std::fs::read_to_string(p.dir.join("reports").join("W_WaterLinks.csv")).unwrap();
    assert!(links.contains("gate valve") && links.contains("Headloss/km"), "{links}");
    // The plan: glyph codes and pressure labels on the water layers.
    let texts: Vec<String> = host.on_layer(pipedraw::layer(NetKind::Water, Lay::Labl)).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
    assert!(texts.iter().any(|t| t == "S2 GV"), "{texts:?}");
    assert!(texts.iter().any(|t| t.ends_with(" H")), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("P ") && t.contains("kPa")), "{texts:?}");
    // Fire flow at the hydrant (its own 25 l/s) on the maximum day.
    let hid = net.structures.iter().find(|s| s.kind == StructKind::Hydrant).unwrap().id.clone();
    run(&p, &mut host, water_run, &format!("W SCENARIO=FIRE HYDRANT={hid}"));
    let w = pipenet::load_results(&p.dir, "W").unwrap().water.unwrap();
    let f = w.fire.unwrap();
    assert!((f.flow - 0.025).abs() < 1e-12 && f.ok, "{f:?}");
    assert!(p.dir.join("reports").join("W_FireFlow.csv").is_file());
    // Closing the valve still feeds everyone round the loop.
    run(&p, &mut host, water_fit, "W AT=S2 TYPE=gate OPEN=no");
    run(&p, &mut host, water_run, "W");
    let w = pipenet::load_results(&p.dir, "W").unwrap().water.unwrap();
    assert!(w.links.iter().any(|l| l.id == "S2" && l.status == "closed"));
    // Peak hour scales the demand.
    run(&p, &mut host, water_run, "W SCENARIO=PEAKHOUR");
    let w = pipenet::load_results(&p.dir, "W").unwrap().water.unwrap();
    assert!((w.total_demand - 0.013 * 2.5).abs() < 1e-12);
    // Gravity commands refuse it, the water ones refuse gravity networks.
    run(&p, &mut host, pipe_net, "Storm AT=0,0;0,30");
    assert!(refused(&p, water_run, "Storm").contains("water networks"));
    assert!(refused(&p, water_demand, "W AT=S9 Q=1").contains("No node"));
}

#[test]
fn waterlower_typed_makes_bends_and_locks_the_pipe() {
    let p = project("water_lower");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "L KIND=water AT=0,0;0,100");
    let before = load(&p, "L");
    let inv = before.invert_at(0, 0.5);
    run(&p, &mut host, water_lower, "L PIPE=P1 FROM=40 TO=60 DZ=-1.2 BENDS=45");
    let net = load(&p, "L");
    assert!(net.pipes[0].locked);
    assert!((net.invert_at(0, 0.5) - (inv - 1.2)).abs() < 1e-6, "{} vs {inv}", net.invert_at(0, 0.5));
    let bends = waternet::vertical_bends(&net, 0);
    assert_eq!(bends.len(), 4, "{bends:?}");
    assert!(host.infos.iter().any(|i| i.contains("lowered by 1.20 m")), "{:?}", host.infos);
    assert!(refused(&p, water_lower, "L PIPE=P1 FROM=1 TO=60 DZ=-5 BENDS=11.25").contains("No room"));
    assert!(refused(&p, water_lower, "L PIPE=P9 FROM=40 TO=60 DZ=-1").contains("No pipe"));
}

#[test]
fn three_d_polylines_follow_the_sampled_centre_line() {
    // A ridge across the pipe: the centre line bends with the ground.
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Water, &Catalog::shipped());
    pipenet::layout_points(&mut net, &[[0.0, 0.0], [100.0, 0.0]]).unwrap();
    let g = |x: f64, _: f64| Some(100.0 + 3.0 - (x - 50.0).abs() * 0.06);
    pipenet::rims_from_ground(&mut net, &g);
    pipenet::lay_inverts(&mut net, &g).unwrap();
    let prof = net.profile_points(0);
    assert!(prof.len() > 2, "{prof:?}");
    let ents = pipedraw::entities_3d(&net);
    let l3 = pipedraw::layer(NetKind::Water, Lay::ThreeD);
    let polys: Vec<Vec<[f64; 3]>> = ents
        .iter()
        .filter_map(|e| match e {
            EntityType::Polyline3D(pl) if pl.common.layer == l3 => Some(pl.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect()),
            _ => None,
        })
        .collect();
    let centre = &polys[0];
    let r = net.pipes[0].shape.rise() / 2.0;
    assert_eq!(centre.len(), prof.len());
    for (v, q) in centre.iter().zip(&prof) {
        assert!((v[0] - q[0]).abs() < 1e-9 && v[1].abs() < 1e-9, "{v:?} {q:?}");
        assert!((v[2] - (q[1] + r)).abs() < 1e-9);
        // Under the cover line everywhere.
        let od = net.pipes[0].outside_rise();
        assert!(v[2] <= g(v[0], 0.0).unwrap() - 1.0 - od / 2.0 + 1e-6, "{v:?}");
    }
    // Markers: one tick per node (and per vertical bend), each short.
    let ticks = polys.iter().skip(1).filter(|p| p.len() == 2 && (p[0][0] - p[1][0]).abs() < 1e-12).count();
    assert_eq!(ticks, 2 + waternet::vertical_bends(&net, 0).len());
    // The profile view crossing and section cuts read the profile too.
    let mid = net.invert_at(0, 0.5);
    assert!((mid - pipenet::profile_z(&prof, 50.0)).abs() < 1e-9);
}

#[test]
fn a_water_network_draws_in_its_profile_view_with_the_hgl() {
    let p = project("water_view");
    // A ground profile gives the view its height (it fits its profiles).
    super::super::profiles_hunt::save_design(&p, "FG", vec![civil_engine::profile::Pvi::new(0.0, 100.0), civil_engine::profile::Pvi::new(200.0, 98.0)]);
    let mut host = TestHost::new();
    run(&p, &mut host, profile_view, "AT=0:0 NAME=V1 DATUM=95 Main Road");
    // Along Main Road (north along x = 0), a node every 50 m.
    run(&p, &mut host, pipe_net, "W KIND=water ALIGN=Main_Road EVERY=50 START=0 END=200");
    // A low head keeps the HGL inside the view (it clips what is above).
    run(&p, &mut host, water_source, "W AT=S1 RESERVOIR HEAD=100.5");
    run(&p, &mut host, water_demand, "W AT=S5 Q=3");
    run(&p, &mut host, water_fit, "W AT=S3 TYPE=butterfly");
    run(&p, &mut host, water_run, "W");
    let hgl = host.on_layer(pipedraw::layer(NetKind::Water, Lay::Hgl));
    assert!(!hgl.is_empty(), "the HGL is drawn in the profile view");
    let texts: Vec<String> = host.on_layer(pipedraw::layer(NetKind::Water, Lay::Labl)).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
    assert!(texts.iter().any(|t| t == "S3 BV"), "{texts:?}");
    super::super::profiles_hunt::assert_entities_finite(&host);
}
