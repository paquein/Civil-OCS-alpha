// SPDX-License-Identifier: GPL-3.0-or-later
//! The survey commands on a synthetic project: a 100 × 50 m rectangle loop
//! A(0,0) B(100,0) C(100,50) D(0,50) (N, E) with AB measured 100.10 m
//! (precision 1:3001), typed and from field book and course table CSVs;
//! adjusting, COGO points, reports, drawing, listing, deleting and the
//! bare dialogs. No window opens.

use super::*;
use super::super::profiles_hunt::{hunt_project, with_config, TestHost};

fn run(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) {
    with_config(p, || f(host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
}

fn refused(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) -> String {
    with_config(p, || f(host, args));
    host.errors.pop().unwrap_or_else(|| panic!("{args}: not refused"))
}

/// The rectangle as typed courses: the start fixed, its backsight the
/// azimuth to D (90°), angles right 270° at each corner.
const LOOP: &str = "Loop CONTROL=A:0,0,100 BSAZ=90-00-00:D COURSES=A,270-00-00,100.10;B,270,50;C,270,100;D,270,50;A";

fn values(v: Vec<(&str, DialogValue)>) -> Values {
    v.into_iter().map(|(k, x)| (k.to_owned(), x)).collect()
}

fn c(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn t(s: &str) -> DialogValue {
    DialogValue::Text(s.into())
}

#[test]
fn typed_loop_adjusts_writes_points_reports_and_draws() {
    let p = hunt_project("survey-loop", 200.0, false, 100.0);
    let mut host = TestHost::new();
    run(&p, &mut host, trav_cmd, LOOP);
    assert!(host.infos.last().unwrap().contains("made"), "{:?}", host.infos);
    let tr = sv::find(&p.dir, "Loop").unwrap();
    assert_eq!((tr.setups.len(), tr.close_point.as_deref()), (4, Some("A")));
    // Adjust: compass rule, 1:3001.
    run(&p, &mut host, trav_adjust, "Loop");
    let all = host.infos.join("\n");
    assert!(all.contains("1:3001"), "{all}");
    let tr = sv::find(&p.dir, "Loop").unwrap();
    let a = tr.result.as_ref().unwrap();
    // Compass: B moves by −0.10·100.10/300.10.
    assert!((a.station("B").unwrap().n - (100.10 - 0.10 * 100.10 / 300.10)).abs() < 1e-9, "{:?}", a.station("B"));
    // Points: B, C, D (A is the control).
    run(&p, &mut host, trav_points, "Loop N=10");
    let store = p.points().unwrap();
    assert_eq!(store.points.len(), 3);
    assert_eq!(store.get(10).unwrap().name.as_deref(), Some("B"));
    assert!((store.get(11).unwrap().easting - 50.0).abs() < 1e-3);
    assert_eq!(sv::find(&p.dir, "Loop").unwrap().written, [10, 11, 12]);
    // Again after another adjustment: rewritten in place, no new points.
    run(&p, &mut host, trav_adjust, "Loop METHOD=TRANSIT");
    run(&p, &mut host, trav_points, "Loop");
    assert_eq!(p.points().unwrap().points.len(), 3);
    assert!(host.infos.last().unwrap().contains("0 new, 3 rewritten"), "{:?}", host.infos.last());
    // A number another point holds is refused.
    let mut s = p.points().unwrap();
    s.add(vec![civil_engine::points::CogoPoint { number: 20, name: None, northing: 1.0, easting: 1.0, elevation: None, desc: "X".into(), layer: None }], None);
    p.save_points(&s).unwrap();
    let n20 = s.points.iter().map(|q| q.number).max().unwrap();
    assert!(refused(&p, &mut host, trav_points, &format!("Loop N={}", n20 - 1)).contains("already exists"));
    // Reports: observations, courses, adjustment, stations, sideshots.
    run(&p, &mut host, trav_report, "*");
    for stem in ["TravObservations", "TravCourses", "TravAdjustment", "TravStations", "TravSideshots"] {
        assert!(p.dir.join("reports").join(format!("Loop_{stem}.csv")).is_file(), "{stem}");
    }
    assert!(!p.dir.join("reports/Loop_TravResiduals.csv").is_file());
    // Draw: one polyline of 5 vertices, 4 triangles and names.
    run(&p, &mut host, trav_draw, "Loop");
    assert_eq!(host.on_layer(LAYER_SURV_TRAV).len(), 1);
    assert_eq!(host.on_layer(LAYER_SURV_SETUP).len(), 8);
    run(&p, &mut host, trav_draw, "*");
    assert_eq!(host.on_layer(LAYER_SURV_SETUP).len(), 8, "redraw replaces");
    assert_eq!(host.undo.iter().filter(|u| *u == "Draw Traverse").count(), 2);
    // List and delete.
    run(&p, &mut host, trav_list, "");
    assert!(host.infos.iter().any(|l| l.contains("Loop: 4 setups") && l.contains("Transit")), "{:?}", host.infos);
    run(&p, &mut host, trav_delete, "Loop");
    assert!(host.on_layer(LAYER_SURV_TRAV).is_empty() && host.on_layer(LAYER_SURV_SETUP).is_empty());
    assert!(sv::all(&p.dir).is_empty());
    assert!(p.dir.join("survey/deleted").is_dir());
    assert_eq!(p.points().unwrap().points.len(), 4, "its points stay");
}

#[test]
fn least_squares_writes_residuals_and_field_book_import_finds_the_loop() {
    let p = hunt_project("survey-fbk", 200.0, false, 100.0);
    let mut host = TestHost::new();
    // A field book of the same rectangle (horizontal distances), with the
    // backsight readings and one sideshot from B.
    let fbk = "# rectangle\nsetup,bs,fs,ha,hd,hi,ht,desc\n\
A,D,D,0,,1.5,1.5,\nA,D,B,270-00-00,100.10,1.5,1.5,\n\
B,A,A,0,,1.5,1.5,\nB,A,C,270,50,1.5,1.5,\nB,A,T1,315,10,1.5,1.5,TREE\n\
C,B,B,0,,1.5,1.5,\nC,B,D,270,100,1.5,1.5,\n\
D,C,C,0,,1.5,1.5,\nD,C,A,270,50,1.5,1.5,\n";
    std::fs::write(p.dir.join("field book.csv"), fbk).unwrap();
    run(&p, &mut host, trav_cmd, "Field CONTROL=A:0,0 BSAZ=90 FROM=\"field book.csv\"");
    let tr = sv::find(&p.dir, "Field").unwrap();
    assert_eq!(tr.close_point.as_deref(), Some("A"), "the loop closes on its start");
    assert_eq!(tr.counts().1, 1);
    run(&p, &mut host, trav_adjust, "Field METHOD=LSQ");
    assert!(host.infos.iter().any(|l| l.contains("least squares")), "{:?}", host.infos);
    run(&p, &mut host, trav_report, "Field");
    assert!(p.dir.join("reports/Field_TravResiduals.csv").is_file());
    let side = std::fs::read_to_string(p.dir.join("reports/Field_TravSideshots.csv")).unwrap();
    assert!(side.contains("T1") && side.contains("TREE"), "{side}");
    run(&p, &mut host, trav_points, "Field WHAT=SIDESHOTS GROUP=Trees");
    let store = p.points().unwrap();
    assert_eq!(store.points.len(), 1);
    assert_eq!(store.points[0].desc, "TREE");
}

#[test]
fn bad_input_is_refused_and_unready_traverses_say_why() {
    let p = hunt_project("survey-bad", 200.0, false, 100.0);
    let mut host = TestHost::new();
    assert!(refused(&p, &mut host, trav_cmd, "New").contains("is new"));
    assert!(refused(&p, &mut host, trav_cmd, "X UNIT=RAD COURSES=A,1,1;B").contains("UNIT=RAD"));
    assert!(refused(&p, &mut host, trav_cmd, "X FOO=1").contains("Unknown option"));
    assert!(refused(&p, &mut host, trav_cmd, "X FROM=nothere.csv").contains("Cannot read"));
    assert!(refused(&p, &mut host, trav_adjust, "Nope").contains("Nope"));
    // No control for the start: saved, not ready.
    run(&p, &mut host, trav_cmd, "Raw COURSES=A,270,100;B,270,50;C");
    assert!(host.infos.iter().any(|l| l.contains("not ready")), "{:?}", host.infos);
    assert!(!refused(&p, &mut host, trav_adjust, "Raw").is_empty());
    assert!(refused(&p, &mut host, trav_points, "Raw").contains("not adjusted"));
    assert!(refused(&p, &mut host, trav_draw, "Raw").len() > 0);
    // Adding the control later makes it an open traverse that adjusts.
    run(&p, &mut host, trav_cmd, "Raw CONTROL=A:0,0 BSAZ=180");
    run(&p, &mut host, trav_adjust, "Raw");
    assert!(host.infos.iter().any(|l| l.contains("open traverse")), "{:?}", host.infos);
}

#[test]
fn bare_commands_open_dialogs_and_their_lines_run() {
    let p = hunt_project("survey-dlg", 200.0, false, 100.0);
    let mut host = TestHost::new();
    run(&p, &mut host, trav_cmd, "");
    assert_eq!(host.interactive, 1);
    assert!(refused(&p, &mut host, trav_adjust, "").contains("no traverses"));
    // Page 1: typed courses; a new traverse with no observations refuses.
    let mut d = TraverseDialog::new(&p);
    assert_eq!(d.name, "Traverse 1");
    let page1 = |src: usize, courses: &str| vec![("trav", c(0)), ("name", t("Lot Survey")), ("source", c(src)), ("file", t("")), ("courses", t(courses)), ("unit", c(0)), ("kind", c(0))];
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values(page1(0, "")))), CommandStep::NeedPoint));
    assert!(d.error.as_deref().unwrap().contains("needs its observations"));
    d.on_dialog_response(DialogResponse::Submitted(values(page1(2, "A,270-00-00,100.10;B,270,50;C,270,100;D,270,50;A"))));
    assert!(d.error.is_none() && d.page == 2, "{:?}", d.error);
    assert_eq!(d.close, "A");
    // Page 2 without the control: reopens with the reason.
    let page2 = |ctl: &str| vec![("controls", t(ctl)), ("bs", t("")), ("bsaz", t("90-00-00:D")), ("close", t("A")), ("closebs", t("")), ("closeaz", t("")), ("cr", DialogValue::Bool(false)), ("k", t("0.13")), ("sa", t("5")), ("sd", t("5,5")), ("back", DialogValue::Bool(false))];
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values(page2("")))), CommandStep::NeedPoint));
    assert!(d.error.is_some());
    let CommandStep::Dispatch(l) = d.on_dialog_response(DialogResponse::Submitted(values(page2("A:0,0,100")))) else { panic!("no line: {:?}", d.error) };
    assert!(l.starts_with("RD_TRAVERSE Lot_Survey COURSES=") && l.contains("CONTROL=A:0,0,100") && l.contains("BSAZ=90-00-00:D"), "{l}");
    run(&p, &mut host, trav_cmd, l.strip_prefix("RD_TRAVERSE").unwrap().trim());
    // The adjust dialog: least squares, then the line runs.
    let mut a = AdjustDialog::new(&p).unwrap();
    let CommandStep::Dispatch(l) = a.on_dialog_response(DialogResponse::Submitted(values(vec![("trav", c(0)), ("method", c(3)), ("balance", DialogValue::Bool(true))]))) else { panic!("{:?}", a.error) };
    assert_eq!(l, "RD_TRAVADJUST Lot_Survey METHOD=LSQ ANGLES=BALANCE");
    run(&p, &mut host, trav_adjust, l.strip_prefix("RD_TRAVADJUST").unwrap().trim());
    assert_eq!(sv::find(&p.dir, "Lot Survey").unwrap().result.unwrap().method, Method::Lsq);
    // A saved traverse reopens with its values on page 2.
    let mut d = TraverseDialog::new(&p);
    d.on_dialog_response(DialogResponse::Submitted(values(vec![("trav", c(1)), ("name", t("")), ("source", c(0)), ("file", t("")), ("courses", t("")), ("unit", c(0)), ("kind", c(0))])));
    assert!(d.error.is_none() && d.page == 2, "{:?}", d.error);
    assert_eq!(d.controls, "A:0,0,100");
    assert!(d.bsaz.ends_with(":D"), "{}", d.bsaz);
}

#[test]
fn names_sharing_a_file_are_refused_not_overwritten() {
    // Hunt (Windows-safe names): `Q*1` was saved over `Q:1` (both
    // Q_1.json), and a site `S*1` over `S:1`.
    let p = hunt_project("survey-stem-clash", 200.0, false, 100.0);
    let mut host = TestHost::new();
    run(&p, &mut host, trav_cmd, "Q:1 CONTROL=A:0,0 BSAZ=0 COURSES=A,0,10;B,90,10;C CLOSE=-");
    let e = refused(&p, &mut host, trav_cmd, "Q*1 CONTROL=A:0,0 BSAZ=0 COURSES=A,0,20;B,90,20;C CLOSE=-");
    assert!(e.contains("same file") && e.contains("'Q:1'"), "{e}");
    let t = sv::find(&p.dir, "Q:1").unwrap();
    assert_eq!(t.name, "Q:1");
    // The same traverse typed again still changes it.
    run(&p, &mut host, trav_cmd, "Q:1 CONTROL=A:0,0 BSAZ=0 COURSES=A,0,30;B,90,30;C CLOSE=-");
    // A device name and the same name with a dot.
    run(&p, &mut host, trav_cmd, "CON CONTROL=A:0,0 BSAZ=0 COURSES=A,0,10;B,90,10;C CLOSE=-");
    assert!(refused(&p, &mut host, trav_cmd, "CON. CONTROL=A:0,0 BSAZ=0 COURSES=A,0,10;B,90,10;C CLOSE=-").contains("same file"));
    // Parcel sites.
    let mut lw = ocs_plugin_api::host::codec::entities::LwPolyline::new();
    for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)] {
        lw.add_vertex(ocs_plugin_api::host::codec::entities::LwVertex::with_bulge(ocs_plugin_api::host::codec::types::Vector2::new(x, y), 0.0));
    }
    lw.is_closed = true;
    let h = format!("{:X}", u64::from(host.add_entity(EntityType::LwPolyline(lw))));
    run(&p, &mut host, super::super::parcels::parcel_cmd, &format!("POLY={h} SITE=S:1"));
    let e = refused(&p, &mut host, super::super::parcels::parcel_cmd, &format!("POLY={h} SITE=S*1"));
    assert!(e.contains("same file") && e.contains("'S:1'"), "{e}");
    assert_eq!(civil_engine::parcel::sites(&p.dir).iter().map(|s| s.name.clone()).collect::<Vec<_>>(), vec!["S:1".to_owned()]);
}
