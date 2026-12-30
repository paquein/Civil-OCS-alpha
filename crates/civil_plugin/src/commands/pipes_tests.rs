// SPDX-License-Identifier: GPL-3.0-or-later
//! RD_PIPENET and its commands on a synthetic project (alignment "Main
//! Road" running north 200 m, surface "EG" falling 1% northwards): typed
//! options, layout along the alignment, the plan drawing, edits, flows,
//! the run and its reports, out-of-date marking, the profile and section
//! view drawings and the page dialog. Everything runs through the fake
//! host; no window opens.

use super::*;
use super::super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
use civil_engine::hydraulics::pipenet;
use civil_engine::profile::Pvi;
use civil_engine::surface::{Definition, SurfaceData, Tin};
use ocs_plugin_api::host::codec::entities::LwPolyline;
use std::collections::HashMap;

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

fn opts(line: &str) -> Vec<(String, String)> {
    split_args(line).0
}

#[test]
fn typed_options_set_the_rules_and_refuse_bad_values() {
    let mut n = PipeNetwork::default();
    let (said, lay) = apply_net_options(
        &mut n,
        &opts("SURF=Final_Grade ALIGN=Main_Road TW=101.5 MINCOVER=1.2 MAXCOVER=5 MINSLOPE=0.4 MAXSLOPE=8 VMIN=0.7 VMAX=4 DROP=0.03 SIZES=450,300,375 MAXLEN=100 MAXFILL=75 FREEBOARD=0.25 MATERIAL=pvc STRUCTD=1.5 SUMP=0.2 K=0.8 EVERY=40 OFFSET=-2 START=0+010 END=150 DIR=back"),
    )
    .unwrap();
    assert_eq!(said.len(), 18);
    assert_eq!((n.surface.as_str(), n.alignment.as_str()), ("Final Grade", "Main Road"));
    assert_eq!(n.tailwater, Tailwater::KnownWs { ws: 101.5 });
    let r = &n.rules;
    assert_eq!((r.min_cover, r.max_cover, r.min_velocity, r.max_velocity, r.max_length, r.freeboard), (1.2, 5.0, 0.7, 4.0, 100.0, 0.25));
    assert!((r.min_slope - 0.004).abs() < 1e-12 && (r.max_slope - 0.08).abs() < 1e-12 && (r.max_fill - 0.75).abs() < 1e-12);
    assert_eq!(r.drop, DropRule::Fixed { drop: 0.03 });
    assert_eq!(n.parts.sizes, vec![0.3, 0.375, 0.45]);
    assert_eq!((n.parts.default_material.as_str(), n.parts.structure_diameter, n.parts.sump, n.parts.k), ("PVC", 1.5, 0.2, 0.8));
    assert_eq!(lay, Layout { every: Some(40.0), offset: -2.0, start: Some(10.0), end: Some(150.0), back: true, at: None, off_z: None });
    let (_, lay) = apply_net_options(&mut n, &opts("AT=0,0;10,5;20,10 TW=free DROP=inverts SURF=-")).unwrap();
    assert_eq!(lay.at, Some(vec![[0.0, 0.0], [10.0, 5.0], [20.0, 10.0]]));
    assert_eq!((n.tailwater, n.rules.drop, n.surface.as_str()), (Tailwater::Free, DropRule::MatchInverts, ""));
    for (bad, why) in [
        ("FOO=1", "Unknown option 'FOO'"),
        ("TW=high", "free, normal"),
        ("DROP=-2", "crowns, inverts"),
        ("MAXFILL=120", "up to 100"),
        ("MATERIAL=clay", "one of Concrete, PVC, HDPE"),
        ("EVERY=0", "above 0"),
        ("EVERY=10 AT=0,0;1,1", "not both"),
        ("MINCOVER=3 MAXCOVER=2", "minimum is above"),
        ("DIR=sideways", "ahead"),
        ("AT=1;2", "AT=x,y"),
    ] {
        let e = apply_net_options(&mut PipeNetwork::default(), &opts(bad)).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
}

#[test]
fn layout_along_the_alignment_saves_lays_inverts_and_draws_the_plan() {
    let p = project("pipes-layout");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=50 OFFSET=3");
    assert_eq!(host.undo, ["Pipe Network"]);
    let n = net(&p, "Storm");
    assert_eq!((n.surface.as_str(), n.alignment.as_str()), ("EG", "Main Road"));
    assert_eq!(n.structures.len(), 5);
    assert_eq!(n.pipes.len(), 4);
    assert_eq!(n.structures[4].kind, StructKind::Outfall);
    // The alignment runs north: 3 m right is 3 m east.
    for (k, s) in n.structures.iter().enumerate() {
        assert!((s.x - 3.0).abs() < 1e-9 && (s.y - 50.0 * k as f64).abs() < 1e-9, "{s:?}");
        assert!((s.rim - (100.0 - 0.01 * s.y)).abs() < 1e-6, "{s:?}");
    }
    // Minimum cover 0.9 m over a 300 mm concrete pipe (51 mm wall) at the
    // first manhole, less the ground's fall to the pipe's face (the cover
    // holds along it).
    let start = n.pipes[0].inv_start;
    assert!(start <= 98.8 - 0.051 + 1e-9 && start > 98.8 - 0.051 - 0.01, "{start}");
    assert!(n.pipes.iter().enumerate().all(|(i, _)| n.slope(i) >= 0.005 - 1e-9));
    // Plan: two lines at the outside diameter, a centre line and an arrow
    // per pipe, outside and inside circles per manhole and a triangle for
    // the outfall, labels.
    assert_eq!(host.on_layer(STRM_PIPE).len(), 16);
    assert_eq!(host.on_layer(STRM_STRC).len(), 9);
    let labels = host.on_layer(STRM_LABL).len();
    assert!(labels >= 4 + 5 * 2, "{labels}");
    assert!(host.infos.last().unwrap().starts_with("Civil-OCS: pipe network 'Storm' made, laid out along 'Main Road' every 50 m (5 structures, flowing ahead)"), "{:?}", host.infos);
    // Again with a wider spacing: the parts and the plan are replaced.
    run(&p, &mut host, pipe_net, "Storm EVERY=100 DIR=back");
    let n = net(&p, "Storm");
    assert_eq!(n.structures.len(), 3);
    assert!((n.structures[0].y - 200.0).abs() < 1e-9, "flows back: the first is at the end");
    assert_eq!(host.on_layer(STRM_PIPE).len(), 8);
    assert!(host.infos.last().unwrap().contains("(replacing 5 structures)"));
    // LIST, INFO, DRAW and the refusals.
    run(&p, &mut host, pipe_net, "LIST");
    run(&p, &mut host, pipe_net, "Storm INFO");
    assert_eq!(host.infos.last().unwrap(), "Civil-OCS: pipe network 'Storm'.");
    run(&p, &mut host, pipe_net, "storm DRAW");
    assert_eq!(host.on_layer(STRM_PIPE).len(), 8);
    assert!(refused(&p, pipe_net, "Other EVERY=50").contains("give ALIGN= too"));
    assert!(refused(&p, pipe_net, "Other ALIGN=Nowhere").contains("Nowhere"));
    assert!(refused(&p, pipe_net, "Storm ALIGN=Main_Road EVERY=50 START=0+300").contains("outside the alignment"));
    assert!(refused(&p, pipe_net, "Other AT=0,0").contains("two structures"));
    // DELETE erases the plan and moves the file.
    run(&p, &mut host, pipe_net, "Storm DELETE");
    assert!(host.on_layer(STRM_PIPE).is_empty());
    assert!(pipenet::network_names(&p.dir).is_empty());
}

#[test]
fn edits_add_move_and_delete_parts_and_keep_hand_values() {
    let p = project("pipes-edits");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm AT=0,0;0,50;0,100");
    run(&p, &mut host, struct_add, "Storm AT=20,25 KIND=grate Q=0.02 TO=S2 SIZE=375");
    let n = net(&p, "Storm");
    assert_eq!(n.structures.len(), 4);
    let s4 = &n.structures[3];
    assert_eq!((s4.id.as_str(), s4.kind, s4.inflow, s4.diameter), ("S4", StructKind::InletGrate, 0.02, 0.9));
    let p3 = &n.pipes[2];
    assert_eq!((p3.id.as_str(), p3.from.as_str(), p3.to.as_str(), p3.shape), ("P3", "S4", "S2", PipeShape::Circular { d: 0.375 }));
    // Matching crowns at S2: P2 (300) leaves at the 375's crown less 300.
    assert!(n.pipes[1].inv_start <= (p3.inv_end + 0.375 - 0.3).min(n.pipes[0].inv_end) + 1e-9);
    // A pipe by hand: size and inverts kept by the rules.
    run(&p, &mut host, pipe_edit, "Storm P1 D=450 INV=98.5,98.0 MATERIAL=HDPE");
    let n = net(&p, "Storm");
    let p1 = &n.pipes[0];
    assert_eq!((p1.shape, p1.inv_start, p1.inv_end, p1.locked, p1.fixed_size, p1.material.as_str(), p1.n), (PipeShape::Circular { d: 0.45 }, 98.5, 98.0, true, true, "HDPE", 0.012));
    run(&p, &mut host, pipe_edit, "Storm P1 SHAPE=box SPAN=900 RISE=600");
    assert_eq!(net(&p, "Storm").pipes[0].shape, PipeShape::Box { span: 0.9, rise: 0.6 });
    run(&p, &mut host, pipe_edit, "Storm P1 INV=auto SHAPE=circular");
    let n = net(&p, "Storm");
    let start = n.pipes[0].inv_start;
    assert!(!n.pipes[0].locked && start <= 98.5 + 1e-9 && start > 98.4, "{start}");
    // A structure by hand: rim kept off the surface, K none.
    run(&p, &mut host, struct_edit, "Storm S2 RIM=105 K=none SUMP=0.3 AT=1,50");
    let s2 = net(&p, "Storm").structures[1].clone();
    assert_eq!((s2.rim, s2.rim_auto, s2.loss, s2.sump, s2.x), (105.0, false, LossMethod::None, 0.3, 1.0));
    run(&p, &mut host, struct_edit, "Storm ID=S2 RIM=auto");
    assert!((net(&p, "Storm").structures[1].rim - 99.5).abs() < 1e-6);
    // Refusals: a second outlet, unknown parts and options.
    assert!(refused(&p, pipe_add, "Storm FROM=S1 TO=S3").contains("2 outlet pipes"));
    assert!(refused(&p, pipe_add, "Storm FROM=S1").contains("FROM=<upstream structure> TO="));
    assert!(refused(&p, pipe_edit, "Storm P9 D=300").contains("No pipe P9"));
    assert!(refused(&p, struct_edit, "Storm S2 FOO=1").contains("Unknown option 'FOO'"));
    assert!(refused(&p, struct_add, "Storm AT=5,5 TO=S1 FROM=S2").contains("not both"));
    // Deleting a structure takes its pipes with it; a pipe alone.
    run(&p, &mut host, pipe_del, "Storm STRUCT=S4");
    let n = net(&p, "Storm");
    assert_eq!((n.structures.len(), n.pipes.len()), (3, 2));
    assert!(host.infos.last().unwrap().contains("S4 (and P3)"));
    run(&p, &mut host, pipe_del, "Storm P2");
    run(&p, &mut host, pipe_add, "Storm FROM=S2 TO=S3 ID=X1");
    let ids: Vec<String> = net(&p, "Storm").pipes.iter().map(|q| q.id.clone()).collect();
    assert_eq!(ids, ["P1", "X1"]);
    // Bare STRUCTADD picks a point and runs the line with AT=.
    let mut h2 = TestHost::new();
    with_config(&p, || struct_add(&mut h2, "Storm TO=S3"));
    assert!(h2.errors.is_empty(), "{:?}", h2.errors);
    let mut pick = h2.started.pop().expect("a pick");
    assert_eq!(dispatched(pick.on_point([7.0, 8.0, 0.0])).as_deref(), Some("RD_STRUCTADD Storm TO=S3 AT=7,8"));
}

#[test]
fn flows_run_reports_out_of_date_and_design() {
    let p = project("pipes-run");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=50");
    run(&p, &mut host, pipe_flow, "Storm STRUCT=S1 Q=0.05 STRUCT=s3 Q=0.25");
    let n = net(&p, "Storm");
    assert_eq!((n.structures[0].inflow, n.structures[2].inflow), (0.05, 0.25));
    assert!(host.infos.last().unwrap().contains("at the outfalls S5 0.3000 m³/s"), "{:?}", host.infos);
    assert!(refused(&p, pipe_flow, "Storm Q=1").contains("Q= follows STRUCT="));
    assert!(refused(&p, pipe_flow, "Storm STRUCT=S1").contains("needs its Q="));
    assert!(pipenet::load_results(&p.dir, "Storm").is_none());
    run(&p, &mut host, pipe_run, "Storm");
    assert_eq!(host.undo.last().map(String::as_str), Some("Compute Pipe Network"));
    let r = pipenet::load_results(&p.dir, "Storm").unwrap();
    assert_eq!(r.pipes.len(), 4);
    assert!((r.pipes[3].q - 0.3).abs() < 1e-12);
    // 300 mm pipes at 1% carry ~0.097 m³/s full: the lower two surcharge.
    assert!(r.pipes[2].surcharged && r.pipes[3].flags.iter().any(|f| f.starts_with("over capacity")), "{:?}", r.pipes[3]);
    for f in ["Storm_Pipes", "Storm_Structures", "Storm_PipeViolations"] {
        for ext in ["csv", "html"] {
            assert!(p.dir.join("reports").join(format!("{f}.{ext}")).is_file(), "{f}.{ext}");
        }
    }
    let csv = std::fs::read_to_string(p.dir.join("reports").join("Storm_Pipes.csv")).unwrap();
    assert!(csv.starts_with("Pipe,From,To,Size,Material,ID (mm),OD (mm),Length (m),Slope (%)"), "{csv}");
    assert_eq!(pipenet::out_of_date(&p.core(), "Storm"), Some(false));
    // The reports commands and the Report Creator read the saved results.
    let mut h = TestHost::new();
    with_config(&p, || super::super::rpt(&mut h, "RD_RPTSTRUCTURES", "Storm OUT=csv"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let rows = civil_engine::report_creator::sources::pipe_rows(&civil_engine::report_creator::sources::pipe_runs(&p.core()));
    assert_eq!(rows.rows.len(), 4);
    // A surface change marks the results out of date.
    p.save_surface(&sloping(100.5, 0.01)).unwrap();
    assert_eq!(pipenet::out_of_date(&p.core(), "Storm"), Some(true));
    // Design: sizes grow downstream, the overload goes.
    run(&p, &mut host, pipe_run, "Storm DESIGN");
    let n = net(&p, "Storm");
    let d: Vec<f64> = n.pipes.iter().map(|q| q.shape.rise()).collect();
    assert!(d.windows(2).all(|w| w[1] >= w[0]), "{d:?}");
    assert!(d[3] > 0.3, "{d:?}");
    let r = pipenet::load_results(&p.dir, "Storm").unwrap();
    // DESIGN sizes for the flow, then upsizes until the HGL (structure
    // pools at the outlet EGL plus K·V²/2g, HEC-22) surcharges no pipe:
    // with a free outfall none is surcharged or over capacity.
    assert!(r.design && r.pipes.iter().all(|q| !q.surcharged && q.q_ratio.is_some_and(|x| x <= 1.0) && !q.flags.iter().any(|f| f.starts_with("over capacity") || f.starts_with("surcharged"))), "{:?}", r.pipes);
    assert!(host.infos.last().unwrap().contains("0 surcharged"), "{:?}", host.infos.last());
    assert!((r.structures[0].rim - 100.5).abs() < 1e-6, "rims follow the new surface");
    assert_eq!(pipenet::out_of_date(&p.core(), "Storm"), Some(false));
}

#[test]
fn backwater_from_a_high_tailwater_is_flagged_and_not_designed_away() {
    let p = project("pipes-backwater");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=50");
    run(&p, &mut host, pipe_flow, "Storm STRUCT=S1 Q=0.05 STRUCT=s3 Q=0.25");
    run(&p, &mut host, pipe_run, "Storm DESIGN");
    let free: Vec<f64> = net(&p, "Storm").pipes.iter().map(|q| q.shape.rise()).collect();
    // A known water surface over the outfall pipe's crown backs up into it.
    let n = net(&p, "Storm");
    let last = n.pipes.last().unwrap();
    let ws = last.inv_end + last.shape.rise() + 0.5;
    run(&p, &mut host, pipe_net, &format!("Storm TW={ws}"));
    run(&p, &mut host, pipe_run, "Storm");
    let r = pipenet::load_results(&p.dir, "Storm").unwrap();
    let p4 = r.pipes.last().unwrap();
    assert!(p4.surcharged && p4.backwater, "{p4:?}");
    assert!(p4.flags.iter().any(|f| f.starts_with("surcharged by backwater from S5")), "{:?}", p4.flags);
    assert!(!p4.flags.iter().any(|f| f.starts_with("surcharged: HGL")), "{:?}", p4.flags);
    assert!(r.pipes.iter().all(|q| !q.surcharged || q.backwater), "{:?}", r.pipes);
    // DESIGN with that tailwater sizes as with a free outfall: the
    // backwater is reported, not designed away.
    run(&p, &mut host, pipe_run, "Storm DESIGN");
    let d: Vec<f64> = net(&p, "Storm").pipes.iter().map(|q| q.shape.rise()).collect();
    assert_eq!(d, free);
    let r = pipenet::load_results(&p.dir, "Storm").unwrap();
    assert!(r.pipes.last().unwrap().backwater);
}

#[test]
fn profile_and_section_views_draw_the_pipes_and_the_hgl() {
    let p = project("pipes-views");
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 98.0)]);
    let mut g = civil_engine::section::SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (50.0, 50.0, 50.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let mut host = TestHost::new();
    // A datum low enough for the pipes (a view keeps its own height).
    run(&p, &mut host, profile_view, "AT=0:0 NAME=V1 DATUM=95 Main Road");
    run(&p, &mut host, section_views, "AT=0:-300 GROUP=SL VEXAG=1 Main Road");
    assert!(host.on_layer(STRM_PIPE).is_empty());
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=40 OFFSET=3");
    run(&p, &mut host, pipe_flow, "Storm STRUCT=S1 Q=0.03");
    run(&p, &mut host, pipe_run, "Storm");
    // Profile view: 6 structure rectangles, inside and outside walls of 5
    // pipes; an HGL and an EGL (green) line per pipe on the HGL layer.
    assert_eq!(polys(&host, STRM_HGL), 10);
    assert_eq!(host.on_layer(STRM_HGL).into_iter().filter(|e| e.common().color == ocs_plugin_api::host::codec::types::Color::from_index(crate::pipedraw::EGL_COLOR)).count(), 5);
    // Section views: sample lines at 0, 50, …, 200; each but the first
    // meets one pipe (the first pipe starts at its manhole's face, 0.6 m
    // past station 0; the outfall has no width): outside and inside
    // circles.
    let circles: Vec<&LwPolyline> = host
        .on_layer(STRM_PIPE)
        .into_iter()
        .filter_map(|e| match e {
            EntityType::LwPolyline(l) if l.vertices.len() == 48 && l.is_closed => Some(l),
            _ => None,
        })
        .collect();
    assert_eq!(circles.len(), 8);
    assert!(polys(&host, STRM_STRC) >= 6, "{}", polys(&host, STRM_STRC));
    assert!(polys(&host, STRM_PIPE) >= 8 + 20, "{}", polys(&host, STRM_PIPE));
    // The cut itself: 3 m right, the invert between the pipe's ends.
    let n = net(&p, "Storm");
    let lines = g.lines(&Alignment::new(&p.alignment("Main Road").unwrap()).unwrap()).unwrap();
    let cuts = crate::pipedraw::section_cuts(&[("Storm".into(), n.clone(), None)], &lines);
    assert_eq!(cuts.iter().map(Vec::len).collect::<Vec<_>>(), vec![0, 1, 1, 1, 1]);
    let c = &cuts[1][0];
    assert!((c.offset - 3.0).abs() < 1e-9, "{c:?}");
    let q = &n.pipes[1];
    let u = (50.0 - 40.0 - 0.6) / (40.0 - 1.2);
    assert!((c.invert - (q.inv_start + (q.inv_end - q.inv_start) * u)).abs() < 1e-9, "{c:?} {q:?}");
    // Deleting the network takes its lines out of the views.
    run(&p, &mut host, pipe_net, "Storm DELETE");
    assert_eq!(polys(&host, STRM_HGL), 0);
    assert!(host.on_layer(STRM_PIPE).is_empty());
}

const STRM_PIPE: &str = crate::pipedraw::KIND_LAYERS[0][0];
const STRM_STRC: &str = crate::pipedraw::KIND_LAYERS[0][1];
const STRM_LABL: &str = crate::pipedraw::KIND_LAYERS[0][2];
const STRM_HGL: &str = crate::pipedraw::KIND_LAYERS[0][3];

fn polys(host: &TestHost, layer: &str) -> usize {
    host.on_layer(layer).into_iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count()
}

fn dispatched(s: CommandStep) -> Option<String> {
    match s {
        CommandStep::Dispatch(l) => Some(l),
        _ => None,
    }
}

fn submit(d: &mut PipeNetDialog, values: Vec<(&str, DialogValue)>) -> CommandStep {
    let map: HashMap<String, DialogValue> = values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    d.on_dialog_response(DialogResponse::Submitted(map))
}

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn text(s: &str) -> DialogValue {
    DialogValue::Text(s.into())
}

fn rules_page() -> Vec<(&'static str, DialogValue)> {
    vec![
        ("mincover", text("1")),
        ("maxcover", text("6")),
        ("minslope", text("0.5")),
        ("maxslope", text("10")),
        ("vmin", text("0.6")),
        ("vmax", text("5")),
        ("maxlen", text("120")),
        ("maxfill", text("80")),
        ("freeboard", text("0.3")),
        ("sizes", text("300, 450, 600")),
        ("structd", text("1.2")),
        ("sump", text("0.15")),
        ("k", text("0.5")),
        ("drop", choice(1)),
        ("material", choice(1)),
    ]
}

#[test]
fn the_page_dialog_dispatches_the_typed_line_and_owns_its_pick() {
    let p = project("pipes-dialog");
    let mut d = PipeNetDialog::new(&p);
    assert_eq!(d.page, 1);
    assert!(d.dialog().rows.len() > 5);
    // Page 1: a bad name stays on the page.
    assert!(matches!(submit(&mut d, vec![("net", choice(0)), ("name", text("x.results")), ("surface", choice(1)), ("align", choice(1)), ("tw", choice(0))]), CommandStep::NeedPoint));
    assert!(d.error.is_some() && d.page == 1);
    submit(&mut d, vec![("net", choice(0)), ("name", text("Storm A")), ("surface", choice(1)), ("align", choice(1)), ("tw", choice(2)), ("ws", text("97.5"))]);
    assert_eq!((d.page, d.error.as_deref()), (2, None));
    submit(&mut d, rules_page());
    assert_eq!(d.page, 3);
    let step = submit(&mut d, vec![("layout", choice(1)), ("every", text("50")), ("offset", text("2")), ("start", text("")), ("end", text("")), ("dir", choice(0)), ("run", DialogValue::Bool(true))]);
    let CommandStep::Dispatch(lines) = step else { panic!("{step:?}") };
    assert_eq!(
        lines,
        "RD_PIPENET Storm_A SURF=EG ALIGN=Main_Road TW=97.5 MINCOVER=1 MAXCOVER=6 MINSLOPE=0.5 MAXSLOPE=10 VMIN=0.6 VMAX=5 MAXLEN=120 MAXFILL=80 FREEBOARD=0.3 SIZES=300,450,600 STRUCTD=1.2 SUMP=0.15 K=0.5 DROP=inverts MATERIAL=PVC EVERY=50 OFFSET=2\nRD_PIPERUN Storm_A"
    );
    // The line runs as typed.
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, lines.lines().next().unwrap().trim_start_matches("RD_PIPENET "));
    let n = net(&p, "Storm A");
    assert_eq!((n.structures.len(), n.tailwater, n.rules.drop, n.parts.default_material.as_str()), (5, Tailwater::KnownWs { ws: 97.5 }, DropRule::MatchInverts, "PVC"));

    // Picking: the dialog closes, takes the clicks, Enter runs the line.
    let mut d = PipeNetDialog::new(&p);
    submit(&mut d, vec![("net", choice(1)), ("name", text("")), ("surface", choice(1)), ("align", choice(0)), ("tw", choice(0)), ("parts", choice(0))]);
    assert_eq!(d.name, "Storm A");
    submit(&mut d, rules_page());
    assert!(matches!(submit(&mut d, vec![("layout", choice(2)), ("dir", choice(0))]), CommandStep::NeedPoint));
    assert!(d.modal_dialog().is_none());
    assert!(d.prompt().contains("pick structure 1"));
    d.on_point([0.0, 0.0, 0.0]);
    d.on_point([10.0, 30.0, 0.0]);
    d.on_point([20.0, 60.0, 0.0]);
    let CommandStep::Dispatch(line) = d.on_enter() else { panic!() };
    assert!(line.starts_with("RD_PIPENET Storm_A SURF=EG ALIGN=- TW=free "), "{line}");
    assert!(line.ends_with(" AT=0,0;10,30;20,60"), "{line}");
    // Back goes to the page before.
    let mut d = PipeNetDialog::new(&p);
    submit(&mut d, vec![("net", choice(0)), ("name", text("Storm B")), ("surface", choice(0)), ("align", choice(0)), ("tw", choice(1))]);
    assert_eq!(d.page, 2);
    submit(&mut d, vec![("back", DialogValue::Bool(true))]);
    assert_eq!(d.page, 1);
    // Along the alignment with none chosen is refused on page 3.
    submit(&mut d, vec![("net", choice(0)), ("name", text("Storm B")), ("surface", choice(0)), ("align", choice(0)), ("tw", choice(1))]);
    submit(&mut d, rules_page());
    assert!(matches!(submit(&mut d, vec![("layout", choice(1)), ("every", text("50"))]), CommandStep::NeedPoint));
    assert!(d.error.as_deref().unwrap_or("").contains("needs an alignment"));
}

#[test]
fn run_and_flow_need_a_network() {
    let p = project("pipes-none");
    assert!(refused(&p, pipe_run, "").contains("make one with Site & Utilities \u{203a} Pipe Networks \u{203a} Pipe Network"));
    assert!(refused(&p, pipe_flow, "X STRUCT=S1 Q=1").contains("No pipe network 'X'"));
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "A AT=0,0;0,10");
    run(&p, &mut host, pipe_net, "B AT=5,0;5,10");
    // Bare with two: a dialog picks, OK dispatches the typed line.
    with_config(&p, || pipe_run(&mut host, ""));
    let mut pick = host.started.pop().expect("a dialog");
    assert!(pick.modal_dialog().is_some());
    let map: HashMap<String, DialogValue> = [("net".to_owned(), choice(1)), ("design".to_owned(), DialogValue::Bool(true))].into_iter().collect();
    assert_eq!(dispatched(pick.on_dialog_response(DialogResponse::Submitted(map))).as_deref(), Some("RD_PIPERUN B DESIGN"));
}

#[test]
fn rational_flows_from_catchments_idf_and_the_storm_sewer_report() {
    use super::super::{idf_cmd, pipe_catch};
    use civil_engine::hydraulics::rational::IdfTable;
    let p = project("pipes-rational");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=50");
    // No curves yet: RATIONAL is refused and says how to add them.
    assert!(refused(&p, pipe_flow, "Storm RATIONAL RP=10").contains("no IDF curves"));
    run(&p, &mut host, idf_cmd, "EXAMPLE");
    assert!(host.infos.last().unwrap().contains("EXAMPLE ONLY"), "{:?}", host.infos.last());
    assert!(refused(&p, idf_cmd, "EXAMPLE").contains("has IDF curves already"));
    run(&p, &mut host, idf_cmd, "EVAL RP=10 T=10");
    let i10 = IdfTable::example().curve(10.0).unwrap().intensity(10.0);
    assert!((i10 - 1500.0 / 20f64.powf(0.8)).abs() < 1e-9);
    assert!(host.infos.last().unwrap().contains(&format!("{i10:.2} mm/h")), "{:?}", host.infos.last());
    run(&p, &mut host, idf_cmd, "SET RP=7 A=1400 B=12 C=0.75");
    assert!(refused(&p, idf_cmd, "SET RP=3 A=1000").contains("SET needs B="));
    assert!(refused(&p, idf_cmd, "FOO").contains("LIST, SET"));
    // A closed polyline of 100 x 50 m drains to S1; a composite area to S3.
    let mut pl = LwPolyline::new();
    for q in [(0.0, 10.0), (100.0, 10.0), (100.0, 60.0), (0.0, 60.0)] {
        pl.add_point(ocs_plugin_api::host::codec::types::Vector2::new(q.0, q.1));
    }
    pl.is_closed = true;
    let h = host.add_entity(EntityType::LwPolyline(pl));
    run(&p, &mut host, pipe_catch, &format!("Storm S1 #{:X} C=0.5", u64::from(h)));
    assert!(host.infos.last().unwrap().contains("0.5000 ha, C 0.500"), "{:?}", host.infos.last());
    run(&p, &mut host, pipe_catch, "Storm S3 C=0.9@0.3,0.3@0.5 TC=10 NAME=Yard");
    assert!(refused(&p, pipe_catch, "Storm S2 AREA=1").contains("C=:"));
    assert!(refused(&p, pipe_catch, "Storm S2 C=0.5").contains("Give the area"));
    assert!(refused(&p, pipe_catch, "Storm S9 C=0.5 AREA=1").contains("No structure"));
    let n = net(&p, "Storm");
    assert_eq!(n.catchments.len(), 2);
    let yard = &n.catchments[1];
    assert_eq!((yard.name.as_str(), yard.structure.as_str(), yard.tc), ("Yard", "S3", Some(10.0)));
    assert!((yard.area - 0.8).abs() < 1e-12 && (yard.c - 0.42 / 0.8).abs() < 1e-12, "{yard:?}");
    assert!(refused(&p, pipe_flow, "Storm RATIONAL RP=3").contains("No IDF curve for 3 years"));
    run(&p, &mut host, pipe_flow, "Storm RATIONAL RP=10");
    assert!(host.infos.last().unwrap().contains("rational method"), "{:?}", host.infos.last());
    run(&p, &mut host, pipe_run, "Storm");
    let r = pipenet::load_results(&p.dir, "Storm").unwrap();
    assert_eq!(r.storm.len(), 4);
    let last = r.storm.last().unwrap();
    assert!((last.sum_ca - (0.25 + 0.42)).abs() < 1e-9, "{last:?}");
    assert!(last.tc >= 10.0, "the yard's 10 min sets the time downstream: {last:?}");
    let i = IdfTable::example().curve(10.0).unwrap().intensity(last.tc);
    assert!((last.q - last.base - 0.67 * i / 360.0).abs() < 1e-9, "{last:?}");
    assert!((r.pipes[3].q - last.q).abs() < 1e-9);
    for ext in ["csv", "html"] {
        assert!(p.dir.join("reports").join(format!("Storm_StormSewer.{ext}")).is_file());
    }
    let mut h = TestHost::new();
    with_config(&p, || super::super::rpt(&mut h, "RD_RPTSTORMSEWER", "Storm OUT=csv"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let rows = civil_engine::report_creator::sources::storm_rows(&civil_engine::report_creator::sources::pipe_runs(&p.core()));
    assert_eq!(rows.rows.len(), 4);
    // Off again: the structure inflows (none here) carry the pipes.
    run(&p, &mut host, pipe_flow, "Storm RATIONAL OFF");
    assert!(net(&p, "Storm").rational.is_none());
    run(&p, &mut host, pipe_catch, "Storm DELETE=Yard");
    assert_eq!(net(&p, "Storm").catchments.len(), 1);
}

/// Bug hunt on project copies (2026-11-15): RD_PIPERUN ended every run with
/// "results now out of date (RD_PIPERUN)" (the network is saved after its
/// results), and a layout on a surface that covers none of it was made
/// with rims 0 and inverts below -1 m, listed as following the surface.
#[test]
fn a_run_is_current_and_a_layout_off_the_surface_is_refused() {
    let p = project("pipes-hunt");
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm ALIGN=Main_Road EVERY=50");
    run(&p, &mut host, pipe_flow, "Storm STRUCT=S1 Q=0.05");
    run(&p, &mut host, pipe_run, "Storm");
    let msg = host.infos.last().unwrap();
    assert!(msg.contains("analysed") && !msg.contains("out of date"), "{msg}");
    assert_eq!(pipenet::out_of_date(&p.core(), "Storm"), Some(false));
    // An edit after the run does mark it.
    run(&p, &mut host, struct_edit, "Storm S1 SUMP=0.3");
    assert!(host.infos.last().unwrap().contains("results now out of date"), "{:?}", host.infos.last());
    // A surface far from the alignment: no structure on it.
    let pts = [(10_000.0, 0.0), (10_000.0, 100.0), (10_100.0, 0.0)].iter().map(|&(n, e)| (Point::new(n, e), 50.0)).collect::<Vec<_>>();
    let far = SurfaceData { name: "Far".into(), tin: Tin::build(&pts, &[], 1e9, 180.0).unwrap().0, ..sloping(100.0, 0.01) };
    p.save_surface(&far).unwrap();
    let e = refused(&p, pipe_net, "Off ALIGN=Main_Road EVERY=50 SURF=Far");
    assert!(e.contains("None of the 5 structures lies on surface 'Far'") && e.contains("RIM="), "{e}");
    assert!(pipenet::load_network(&p.dir, "Off").is_err(), "nothing saved");
    // One structure off the surface keeps its rim, named with its value.
    run(&p, &mut host, pipe_net, "Part ALIGN=Main_Road EVERY=50 SURF=EG");
    run(&p, &mut host, struct_edit, "Part S1 RIM=104");
    run(&p, &mut host, struct_add, "Part AT=0,-5000 ID=X1 RIM=99 TO=S1");
    run(&p, &mut host, struct_edit, "Part X1 RIM=auto");
    assert!(host.infos.iter().rev().take(4).any(|m| m.contains("Off surface 'EG', rims kept") && m.contains("X1 99.000")), "{:?}", host.infos);
}

/// Night follow-ups (2026-11-15): a new network takes existing ground, not
/// a grading surface listed before it; structures placed off the surface
/// with no rim are listed and refused unless OFFZ= gives their rim; names
/// and ids keep characters such as : / * (files escaped as for other
/// objects).
#[test]
fn default_surface_off_surface_points_and_escaped_names() {
    let p = project("pipes-followups");
    // "A Pad" sorts before "EG" and is a grading surface.
    let pad = SurfaceData { name: "A Pad".into(), definition: Definition::Grading { grading: "A Pad".into() }, ..sloping(110.0, 0.0) };
    p.save_surface(&pad).unwrap();
    let mut host = TestHost::new();
    run(&p, &mut host, pipe_net, "Storm:West ALIGN=Main_Road EVERY=50");
    assert_eq!(net(&p, "Storm:West").surface, "EG");
    assert!(pipenet::network_path(&p.dir, "Storm:West").ends_with("Storm_West.json"));
    let dialog = PipeNetDialog::new(&p);
    assert_eq!(dialog.net.surface, "EG");
    // Ids with / and a space (typed as _).
    run(&p, &mut host, struct_add, "Storm:West AT=5,20 ID=MH/1_A RIM=99 TO=S2");
    run(&p, &mut host, struct_edit, "Storm:West MH/1_A SUMP=0.4");
    assert!(net(&p, "Storm:West").structures.iter().any(|s| s.id == "MH/1_A" && s.sump == 0.4));
    assert!(refused(&p, struct_add, "Storm:West AT=5,30 ID=A,B").contains("separates ids"));
    // Points off EG (it ends at northing 300): listed and refused.
    let e = refused(&p, pipe_net, "Off AT=0,100;0,250;0,400;0,450");
    assert!(e.contains("2 structures lie off surface 'EG'") && e.contains("S3 (0.000, 400.000)") && e.contains("S4 (0.000, 450.000)") && e.contains("OFFZ="), "{e}");
    assert!(pipenet::load_network(&p.dir, "Off").is_err(), "nothing saved");
    run(&p, &mut host, pipe_net, "Off AT=0,100;0,250;0,400;0,450 OFFZ=96");
    let n = net(&p, "Off");
    assert_eq!(n.structures.iter().map(|s| (s.rim, s.rim_auto)).collect::<Vec<_>>(), vec![(99.0, true), (97.5, true), (96.0, false), (96.0, false)]);
}
