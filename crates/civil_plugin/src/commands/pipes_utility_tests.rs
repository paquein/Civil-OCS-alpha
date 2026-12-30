// SPDX-License-Identifier: GPL-3.0-or-later
//! U1 in the plugin: network kinds and their layers, plan widths at the
//! outside diameter, 3D polylines, crossing pipes as ellipses in profile
//! views (vertical exaggeration applied), section circles at OD,
//! `RD_PIPEDRAW` and the sanitary and quantity reports.

use super::*;
use super::super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
use crate::pipedraw::{self, Lay};
use civil_engine::hydraulics::catalog::Catalog;
use civil_engine::hydraulics::pipenet::{self, Draw3D, NetKind};
use civil_engine::profile::Pvi;
use civil_engine::surface::{Definition, SurfaceData, Tin};
use ocs_plugin_api::host::codec::entities::LwPolyline;

/// z = `z0` − `fall` × northing.
fn sloping(z0: f64, fall: f64) -> SurfaceData {
    let pts = [(-50.0, -100.0), (-50.0, 100.0), (300.0, -100.0), (300.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z0 - fall * n)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

fn project(tag: &str) -> Project {
    let p = hunt_project(tag, 200.0, false, 100.0);
    p.save_surface(&sloping(100.0, 0.01)).unwrap();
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

fn net(p: &Project, name: &str) -> PipeNetwork {
    pipenet::load_network(&p.dir, name).unwrap().1
}

fn closed_polys<'a>(host: &'a TestHost, layer: &str, n: usize) -> Vec<&'a LwPolyline> {
    host.on_layer(layer)
        .into_iter()
        .filter_map(|e| match e {
            EntityType::LwPolyline(l) if l.vertices.len() == n && l.is_closed => Some(l),
            _ => None,
        })
        .collect()
}

fn extent(l: &LwPolyline) -> (f64, f64, f64, f64) {
    let xs = l.vertices.iter().map(|v| v.location.x);
    let ys = l.vertices.iter().map(|v| v.location.y);
    (xs.clone().fold(f64::MAX, f64::min), xs.fold(f64::MIN, f64::max), ys.clone().fold(f64::MAX, f64::min), ys.fold(f64::MIN, f64::max))
}

#[test]
fn kind_options_and_the_draw_and_sanitary_lines_parse() {
    let mut n = PipeNetwork::default();
    let (said, _) = apply_net_options(&mut n, &split_args("KIND=sanitary 3D=all MINDIA=250 DROP=0.8D").0).unwrap();
    assert!(said.iter().any(|s| s.contains("KIND")), "{said:?}");
    assert_eq!((n.kind, n.draw3d, n.rules.min_diameter), (NetKind::Sanitary, Draw3D::All, 0.25));
    assert_eq!(n.rules.drop, DropRule::MatchFill { fill: 0.8 });
    assert_eq!(n.parts.default_material, "PVC");
    assert!(!n.rules.min_slope_by_d.is_empty());
    for (bad, why) in [("KIND=gas", "KIND"), ("3D=some", "3D"), ("DROP=2D", "DROP")] {
        let e = apply_net_options(&mut PipeNetwork::default(), &split_args(bad).0).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    // RD_PIPEDRAW: networks with spaces, *, flags peeled off the end.
    let names = vec!["Storm A".to_owned(), "San".to_owned()];
    let (t, w) = parse_pipe_draw("Storm_A PLAN 3D", &names).unwrap();
    assert_eq!((t, w.plan, w.three_d, w.sections, w.all()), (vec!["Storm A".to_owned()], true, true, false, false));
    let (t, w) = parse_pipe_draw("* SECTIONS PROFILE=V_1 3D=off", &names).unwrap();
    assert_eq!(t, names);
    assert_eq!((w.sections, w.profile.as_deref(), w.mode), (true, Some("V 1"), Some(Draw3D::Off)));
    // Hunt 3: `PROFILE` with no view named is the views of the network's
    // alignments, as the help says; it read as part of the network's name
    // (`No pipe network 'San PROFILE'`).
    let (t, w) = parse_pipe_draw("San PROFILE", &names).unwrap();
    assert_eq!((t, w.profiles, w.profile.clone(), w.all()), (vec!["San".to_owned()], true, None, false));
    let (_, w) = parse_pipe_draw("San PROFILE= PLAN", &names).unwrap();
    assert!(w.profiles && w.plan && w.profile.is_none());
    let (t, w) = parse_pipe_draw("San", &names).unwrap();
    assert!(w.all() && t == ["San"]);
    assert!(parse_pipe_draw("", &names).unwrap_err().contains("Name the network"));
    assert!(parse_pipe_draw("San FOO=1", &names).unwrap_err().contains("Unknown option 'FOO'"));
    assert!(parse_pipe_draw("San 3D=up", &names).unwrap_err().contains("CENTER, ALL or OFF"));
    // Sanitary options.
    let mut s = PipeNetwork::default();
    s.set_kind(NetKind::Sanitary, &Catalog::shipped());
    pipenet::layout_points(&mut s, &[[0.0, 0.0], [0.0, 50.0], [0.0, 100.0]]).unwrap();
    sanitary_options(&mut s, &split_args("LPCD=250 PEAK=babbitt PEAKMAX=4 ILLICIT=10% INFIL=0.3 STRUCT=S1 POP=800 UNITS=4 UNITQ=900").0).unwrap();
    let ss = s.sanitary.clone().unwrap();
    assert_eq!((ss.lpcd, ss.peak_max, ss.illicit_share, ss.infil_km, ss.unit_flow), (250.0, Some(4.0), 0.1, 0.3, 900.0));
    assert_eq!((s.structures[0].population, s.structures[0].units), (800.0, 4.0));
    assert!(sanitary_options(&mut s, &split_args("POP=5").0).unwrap_err().contains("follows STRUCT="));
    assert!(sanitary_options(&mut s, &split_args("PEAK=0.5").0).unwrap_err().contains("HARMON, BABBITT"));
    assert!(sanitary_options(&mut s, &split_args("STRUCT=S9 POP=5").0).unwrap_err().contains("No structure S9"));
}

#[test]
fn a_sanitary_network_draws_its_plan_at_the_outside_diameter_and_its_3d_lines() {
    let p = project("u1-plan");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "San KIND=sanitary 3D=all AT=0,0;0,50;0,100");
    let n = net(&p, "San");
    assert_eq!((n.kind, n.pipes[0].material.as_str(), n.pipes[0].nominal), (NetKind::Sanitary, "PVC", Some(0.2)));
    assert!(host.on_layer("C-STRM-PIPE").is_empty() && host.on_layer(pipedraw::LAYER_PIPE).is_empty());
    // Two side lines at ± OD/2 (PVC SDR 35 200 mm: 213.4) and a centre
    // line per pipe, along x = 0 (the pipes run north).
    let od = n.pipes[0].outside_span();
    assert!((od - 0.2134).abs() < 1e-12, "{od}");
    let mut xs: Vec<f64> = host
        .on_layer(pipedraw::layer(NetKind::Sanitary, Lay::Pipe))
        .into_iter()
        .filter_map(|e| match e {
            EntityType::Line(l) if (l.start.y - l.end.y).abs() > 1.0 && l.start.y < 50.0 => Some(l.start.x),
            _ => None,
        })
        .collect();
    xs.sort_by(f64::total_cmp);
    assert_eq!(xs.len(), 3, "{xs:?}");
    assert!((xs[0] + od / 2.0).abs() < 1e-9 && xs[1].abs() < 1e-9 && (xs[2] - od / 2.0).abs() < 1e-9, "{xs:?}");
    assert!(!host.on_layer(pipedraw::layer(NetKind::Sanitary, Lay::Strc)).is_empty());
    // 3D: per pipe centre, invert and crown; per manhole rim to floor.
    let l3: Vec<Vec<[f64; 3]>> = host
        .on_layer(pipedraw::layer(NetKind::Sanitary, Lay::ThreeD))
        .into_iter()
        .filter_map(|e| match e {
            EntityType::Polyline3D(pl) => Some(pl.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect()),
            _ => None,
        })
        .collect();
    let p0 = &n.pipes[0];
    let (a, _) = n.pipe_points(0).unwrap();
    let centre = l3.iter().find(|v| (v[0][1] - a[1]).abs() < 1e-9 && (v[0][2] - (p0.inv_start + p0.shape.rise() / 2.0)).abs() < 1e-9);
    assert!(centre.is_some(), "{l3:?}");
    assert!((centre.unwrap()[1][2] - (p0.inv_end + p0.shape.rise() / 2.0)).abs() < 1e-9);
    assert!(l3.iter().any(|v| (v[0][2] - (p0.inv_start + p0.shape.rise())).abs() < 1e-9), "crown");
    let s1 = &n.structures[0];
    let floor = n.bottom(0).unwrap();
    assert!(l3.iter().any(|v| v.len() == 2 && v[0][0] == s1.x && v[0][1] == s1.y && (v[0][2] - s1.rim).abs() < 1e-9 && (v[1][2] - floor).abs() < 1e-9), "rim to floor");
    let structure_lines = l3.iter().filter(|v| v[0][0] == v[1][0] && v[0][1] == v[1][1]).count();
    assert_eq!(l3.len(), 3 * n.pipes.len() + structure_lines);
    // 3D=off through RD_PIPEDRAW saves and erases them.
    run(&p, &mut host, pipe_draw, "San 3D=off");
    assert_eq!(net(&p, "San").draw3d, Draw3D::Off);
    assert!(host.on_layer(pipedraw::layer(NetKind::Sanitary, Lay::ThreeD)).is_empty());
    assert!(!host.on_layer(pipedraw::layer(NetKind::Sanitary, Lay::Pipe)).is_empty(), "the plan is kept");
    assert_eq!(host.undo.last().map(String::as_str), Some("Draw Pipe Network"));
    assert!(refused(&p, pipe_draw, "Nope").contains("Nope"));
}

#[test]
fn a_crossing_pipe_is_an_ellipse_in_the_profile_view_and_a_circle_in_sections() {
    let p = project("u1-cross");
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 98.0)]);
    let mut g = civil_engine::section::SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (50.0, 50.0, 50.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let mut host = TestHost::new();
    run(&p, &mut host, profile_view, "AT=0:0 NAME=V1 DATUM=90 Main Road");
    // The alignment runs north along x = 0; this sanitary pipe crosses it
    // at (0, 100) at 45°.
    run(&p, &mut host, pipe_net, "San KIND=sanitary AT=-20,80;20,120");
    let n = net(&p, "San");
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let (u, st, sin) = pipedraw::crossing(&a, &n, 0).expect("crosses");
    assert!((sin - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-6, "{sin}");
    assert!((a.internal_to_station(st) - 100.0).abs() < 1e-3, "{st}");
    let pipe = &n.pipes[0];
    let (od, id) = (pipe.outside_rise(), pipe.shape.rise());
    assert!(od > id + 0.01);
    // The view was redrawn by the new network (it crosses Main Road).
    let ellipses = closed_polys(&host, pipedraw::layer(NetKind::Sanitary, Lay::Pipe), 48);
    assert_eq!(ellipses.len(), 2, "outside and inside");
    let vexag = p.profile_views().into_iter().find(|v| v.name == "V1").unwrap().vexag;
    let mut sizes: Vec<(f64, f64, f64)> = ellipses
        .iter()
        .map(|l| {
            let (x0, x1, y0, y1) = extent(l);
            (x1 - x0, y1 - y0, (y0 + y1) / 2.0)
        })
        .collect();
    sizes.sort_by(|a, b| b.0.total_cmp(&a.0));
    for ((w, h, _), d) in sizes.iter().zip([od, id]) {
        assert!((w - d / sin).abs() < 1e-6, "width {w} for {d} (sin {sin})");
        assert!((h - d * vexag).abs() < 1e-6, "height {h} for {d} × {vexag}");
    }
    // Centre at the pipe's centre elevation there, over the datum (90).
    let inv = pipe.inv_start + (pipe.inv_end - pipe.inv_start) * u;
    let zc = sizes[0].2;
    let origin = p.profile_views().into_iter().find(|v| v.name == "V1").unwrap().origin;
    assert!((zc - (origin[1] + (inv + id / 2.0 - 90.0) * vexag)).abs() < 1e-6, "{zc}");
    // Section views: the sample line at 100 cuts it; circles at OD and ID
    // (the crossing is found to the alignment's 1 mm offset snap).
    run(&p, &mut host, section_views, "AT=0:-300 GROUP=SL VEXAG=1 Main Road");
    let lines = g.lines(&a).unwrap();
    let cuts = pipedraw::section_cuts(&[("San".into(), n.clone(), None)], &lines);
    let at100: Vec<&pipedraw::PipeCut> = cuts.iter().flatten().collect();
    assert_eq!(at100.len(), 1);
    let c = at100[0];
    assert!(c.offset.abs() < 1e-6 && (c.invert - inv).abs() < 1e-4 && (c.wall - pipe.wall_t()).abs() < 1e-12, "{c:?} inv {inv} u {u}");
    let ents = pipedraw::section_cut_entities(&[c.clone()], &|o, z| (o, z), 0.2, (-20.0, 20.0), (80.0, 110.0));
    let rings: Vec<f64> = ents
        .iter()
        .filter_map(|e| match e {
            EntityType::LwPolyline(l) if l.is_closed && l.vertices.len() == 48 => {
                let (x0, x1, y0, y1) = extent(l);
                assert!(((y0 + y1) / 2.0 - (inv + id / 2.0)).abs() < 1e-4 && ((x0 + x1) / 2.0).abs() < 1e-6);
                Some(x1 - x0)
            }
            _ => None,
        })
        .collect();
    assert_eq!(rings.len(), 2);
    assert!(rings.iter().any(|w| (w - od).abs() < 1e-9) && rings.iter().any(|w| (w - id).abs() < 1e-9), "{rings:?}");
    assert!(closed_polys(&host, pipedraw::layer(NetKind::Sanitary, Lay::Pipe), 48).len() >= 4, "drawn in the section view too");
}

#[test]
fn sanitary_flows_design_and_the_sanitary_and_quantity_reports() {
    let p = project("u1-sanitary");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "San KIND=sanitary ALIGN=Main_Road EVERY=50 OFFSET=3");
    assert!(refused(&p, pipe_flow, "San SANITARY PEAK=foo").contains("PEAK=foo"));
    run(&p, &mut host, pipe_flow, "San SANITARY STRUCT=S1 POP=2000 STRUCT=S3 POP=3000");
    assert!(net(&p, "San").sanitary.is_some());
    run(&p, &mut host, pipe_run, "San DESIGN");
    let n = net(&p, "San");
    let r = pipenet::load_results(&p.dir, "San").unwrap();
    assert_eq!(r.kind, NetKind::Sanitary);
    for (i, q) in r.pipes.iter().enumerate() {
        assert!(q.fill.is_some_and(|f| f <= 0.75 + 1e-9) && q.velocity >= 0.6 - 1e-6, "{q:?}");
        assert!(n.slope(i) >= n.rules.table_slope(n.pipes[i].nominal_size()) - 1e-9);
        assert!(q.outside > q.rise);
    }
    for f in ["San_SanitarySewer", "San_PipeQuantities", "San_Pipes"] {
        assert!(p.dir.join("reports").join(format!("{f}.csv")).is_file(), "{f}");
    }
    let csv = std::fs::read_to_string(p.dir.join("reports").join("San_Pipes.csv")).unwrap();
    assert!(csv.lines().next().unwrap().contains("ID (mm),OD (mm)"), "{csv}");
    // The report commands; quantities need no results.
    let mut h = TestHost::new();
    with_config(&p, || super::super::rpt(&mut h, "RD_RPTSANITARY", "San OUT=csv"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    run(&p, &mut host, pipe_net, "Other AT=0,0;0,30");
    with_config(&p, || super::super::rpt(&mut h, "RD_RPTPIPEQTY", "Other OUT=csv"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(p.dir.join("reports").join("Other_PipeQuantities.csv").is_file());
    // Sanitary flows on a storm network are refused; a water network is
    // not analysed yet.
    assert!(refused(&p, pipe_flow, "Other SANITARY").contains("sanitary"));
    run(&p, &mut host, pipe_net, "Water KIND=water AT=0,0;30,0;30,30");
    assert!(refused(&p, pipe_run, "Water").to_lowercase().contains("water"));
}
