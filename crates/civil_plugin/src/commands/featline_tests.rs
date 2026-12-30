// SPDX-License-Identifier: GPL-3.0-or-later
//! Feature lines and their gradings on a synthetic project (alignment "Main
//! Road" running north 200 m, flat surface "EG" at 100 m): typed options,
//! creation from a polyline, an alignment and a profile, the edits, the
//! grading, volumes and balance, delete, the list and the dialogs. All
//! through the fake host; no window opens.

use super::*;
use super::super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
use civil_engine::profile::Pvi;
use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex};
use ocs_plugin_api::host::codec::types::Vector2;
use std::collections::HashMap;

fn run(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) {
    with_config(p, || f(host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
}

fn refused(p: &Project, f: fn(&mut dyn HostApi, &str), args: &str) -> String {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host.errors.last().cloned().unwrap_or_else(|| panic!("{args}: not refused ({:?})", host.infos))
}

/// A closed 20 m square (x 10..30, y 10..30) drawn at elevation 0.
fn square(host: &mut TestHost) -> String {
    let mut lw = LwPolyline::new();
    for (x, y) in [(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
    }
    lw.is_closed = true;
    format!("{:X}", u64::from(host.add_entity(EntityType::LwPolyline(lw))))
}

fn project(tag: &str) -> Project {
    hunt_project(tag, 200.0, false, 100.0)
}

#[test]
fn typed_options_are_read_and_bad_ones_refused() {
    let a = line_args("NAME=Kerb_Line SITE=Lot_1 SURF=EG DZ=0.15").unwrap();
    assert_eq!((a.name.as_deref(), a.site.as_deref()), (Some("Kerb Line"), Some("Lot 1")));
    assert_eq!(a.elev, ElevFrom::Surface { surf: "EG".into(), dz: 0.15, off_z: None });
    assert_eq!(a.source, Source::Poly);
    let a = line_args("ALIGN=Main_Road STEP=5 START=100 GRADE=2%").unwrap();
    assert_eq!(a.source, Source::Align { align: "Main_Road".into(), profile: None, step: 5.0 });
    assert_eq!(a.elev, ElevFrom::Grade { start: 100.0, grade: 0.02 });
    for (bad, why) in [
        ("FOO=1", "Unknown option"),
        ("Kerb", "NAME="),
        ("SURF=EG ELEV=3", "one of SURF="),
        ("DZ=1", "DZ= goes with SURF="),
        ("STEP=5", "goes with ALIGN="),
        ("ALIGN=A CORRIDOR=C", "not both"),
        ("CORRIDOR=C", "CODE="),
        ("#1A ALIGN=A", "no pick"),
        ("ELEV=x", "needs a number"),
    ] {
        let e = line_args(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let e = edit_args("Kerb ELEV=1:101,3:102.5 GRADE=1-3:-2 RAISE=0.5 FROM=10 TO=0+050 FILLET=2:5 SMOOTH=MAX WEED=1:0.1:0 REVERSE=yes").unwrap();
    assert_eq!(e.name, "Kerb");
    assert_eq!(e.edits[0], Edit::Elev { pt: 0, z: 101.0 });
    assert_eq!(e.edits[1], Edit::Elev { pt: 2, z: 102.5 });
    assert_eq!(e.edits[2], Edit::Grade { a: 0, b: 2, g: -0.02 });
    assert_eq!(e.range, Some((10.0, 50.0)));
    assert_eq!(e.edits.last(), Some(&Edit::Reverse));
    for (bad, why) in [
        ("K FROM=10", "go with RAISE= or SURF="),
        ("K DZ=1", "DZ= goes with SURF="),
        ("K ELEV=0:1", "from 1"),
        ("K GRADE=1:2", "<point>-<point>"),
        ("K WEED=1:2", "<angle°>"),
        ("K REST=X", "goes with BREAK="),
        ("K BREAK=10 BREAK=20", "One BREAK="),
        ("K BOGUS=1", "Unknown option"),
    ] {
        let e = edit_args(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let g = grade_args("Kerb SIDE=left DIST=5 GRADE=-2").unwrap();
    assert_eq!((g.side, g.target.clone()), (Some(GradeSide::Left), Some(Target::Distance { distance: 5.0, grade: -0.02 })));
    assert_eq!(grade_args("K DZ=-1").unwrap().target, Some(Target::Relative { dz: -1.0, slope: 2.0 }));
    for (bad, why) in [("K SIDE=up", "LEFT or RIGHT"), ("K TARGET=ELEVATION", "ELEV="), ("K DIST=5 CUT=2", "doesn't go"), ("K TARGET=WALL", "SURFACE, DISTANCE"), ("K INFILL=maybe", "yes or no")] {
        let e = grade_args(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let v = volume_args("Grading_1 CUT=1.2 BALANCE").unwrap();
    assert_eq!((v.name.as_str(), v.cut, v.balance), ("Grading_1", Some(1.2), true));
    assert!(volume_args("* BALANCE").unwrap_err().contains("not *"));
    assert!(volume_args("G CUT=0").unwrap_err().contains("above 0"));
}

#[test]
fn a_polyline_keeps_its_bulges_and_closed_flag() {
    let mut lw = LwPolyline::new();
    for (x, y, b) in [(0.0, 0.0, 0.0), (10.0, 0.0, 0.5), (10.0, 10.0, 0.0), (0.0, 0.0, 0.0)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), b));
    }
    lw.elevation = 3.0;
    lw.is_closed = true;
    let (pts, bulges, closed) = polyline_of(&EntityType::LwPolyline(lw.clone())).unwrap();
    assert!(closed);
    assert_eq!(pts, [[0.0, 0.0, 3.0], [0.0, 10.0, 3.0], [10.0, 10.0, 3.0]], "the repeated start is dropped");
    assert_eq!(bulges, [0.0, 0.5, 0.0]);
    lw.is_closed = false;
    let (pts, bulges, closed) = polyline_of(&EntityType::LwPolyline(lw)).unwrap();
    assert!(!closed);
    assert_eq!((pts.len(), bulges), (4, vec![0.0, 0.5, 0.0]));
}

#[test]
fn a_feature_line_is_made_edited_graded_measured_and_deleted() {
    let p = project("feat-flow");
    let mut host = TestHost::new();
    let hex = square(&mut host);
    run(&p, &mut host, feat_line, &format!("#{hex} NAME=Pad SURF=EG DZ=2"));
    assert_eq!(host.undo, ["Create Feature Line"]);
    let fl = fline::find(&p.dir, "Pad").unwrap();
    assert!(fl.closed && fl.pis.len() == 4);
    assert!(fl.pis.iter().all(|q| (q[2] - 102.0).abs() < 1e-9), "{:?}", fl.pis);
    assert!(p.dir.join("featurelines").join("default").join("Pad.json").is_file());
    assert_eq!(host.on_layer(draw::LAYER_FEAT).len(), 1);
    assert!(host.infos.last().unwrap().contains("feature line 'Pad' (4 points (4 PIs), 80.000 m, closed"), "{:?}", host.infos);
    assert!(refused(&p, feat_line, &format!("#{hex} NAME=Pad")).contains("exists"));

    // Edits: raise, one elevation, an elevation point, a grade.
    run(&p, &mut host, feat_edit, "Pad RAISE=1");
    assert!(fline::find(&p.dir, "Pad").unwrap().pis.iter().all(|q| (q[2] - 103.0).abs() < 1e-9));
    run(&p, &mut host, feat_edit, "Pad INSERT=10 ELEV=1:104");
    let fl = fline::find(&p.dir, "Pad").unwrap();
    assert_eq!((fl.nodes().len(), fl.elev_points.len()), (5, 1));
    assert!((fl.nodes()[0].z - 104.0).abs() < 1e-9);
    assert!((fl.nodes()[1].z - 103.0).abs() < 1e-9, "the inserted point takes the line elevation there (before ELEV= moved point 1): {:?}", fl.nodes()[1]);
    run(&p, &mut host, feat_edit, "Pad DELETE=2 ELEV=1:103");
    assert_eq!(fline::find(&p.dir, "Pad").unwrap().nodes().len(), 4);
    assert!(refused(&p, feat_edit, "Pad DELETE=9").contains('9'));
    assert!(refused(&p, feat_edit, "Nowhere RAISE=1").contains("Nowhere"));
    assert_eq!(host.on_layer(draw::LAYER_FEAT).len(), 1, "redrawn, not added");

    // Grade outward to EG: all fill (the pad is 3 m up), a surface of its own.
    let side = if featgrade::outward(&fl.pis, GradeSide::Right) { "RIGHT" } else { "LEFT" };
    run(&p, &mut host, feat_grade, &format!("Pad SIDE={side} SURF=EG CUT=2 FILL=2 STEP=2"));
    let g = featgrade::find(&p.dir, "Grading 1").unwrap();
    assert_eq!((g.feature_line.as_str(), g.surface.as_deref()), ("Pad", Some("EG")));
    let s = p.surface("Grading 1").unwrap();
    assert!(matches!(&s.definition, Definition::Grading { grading } if grading == "Grading 1"));
    assert!(!host.on_layer(draw::LAYER_GRAD).is_empty());
    let msg = host.infos.last().unwrap().clone();
    assert!(msg.contains("cut 0.000 m³") && msg.contains("fill"), "{msg}");
    // A pad 3 m high, 20 m square with 2:1 slopes: more than its own prism.
    let (gr, ground) = feat_grade_of(&p, &g).unwrap();
    let (cut, fill, _) = featgrade::volumes(&gr, &ground.unwrap().tin);
    assert!(cut < 1e-6 && fill > 20.0 * 20.0 * 3.0, "{cut} {fill}");

    // Raising the line regrades it.
    run(&p, &mut host, feat_edit, "Pad RAISE=1");
    assert!(host.infos.iter().any(|l| l.contains("Updated:") && l.contains("Grading 1")), "{:?}", host.infos);
    let (gr2, ground) = feat_grade_of(&p, &g).unwrap();
    assert!(featgrade::volumes(&gr2, &ground.unwrap().tin).1 > fill);

    // Volumes report with factors kept on the grading.
    run(&p, &mut host, feat_volume, "Grading_1 CUT=1.1 FILL=1.25");
    let csv = std::fs::read_to_string(p.dir.join("reports").join("Grading_1_FeatVolume.csv")).unwrap_or_else(|_| std::fs::read_to_string(p.dir.join("reports").join("Grading 1_FeatVolume.csv")).unwrap());
    assert!(csv.starts_with("Grading,Feature Line,Side") && csv.contains("Grading 1,Pad,"), "{csv}");
    assert_eq!(featgrade::find(&p.dir, "Grading 1").unwrap().fill_factor, 1.25);
    run(&p, &mut host, feat_volume, "*");
    assert!(p.dir.join("reports").join("FeatureGradings_Volume.csv").is_file());

    // The list and its report.
    run(&p, &mut host, feat_list, "");
    assert!(host.infos.iter().any(|l| l.starts_with("  Pad (site default)")));
    run(&p, &mut host, feat_list, "*");
    let csv = std::fs::read_to_string(p.dir.join("reports").join("FeatureLines_Elevations.csv")).unwrap();
    assert_eq!(csv.lines().count(), 1 + 4);

    // Delete: the line is refused while graded; the grading goes first.
    assert!(refused(&p, feat_delete, "Pad").contains("graded by Grading 1"));
    run(&p, &mut host, feat_delete, "GRADING=Grading_1");
    assert!(featgrade::find(&p.dir, "Grading 1").is_err() && p.surface("Grading 1").is_err());
    assert!(host.on_layer(draw::LAYER_GRAD).is_empty());
    run(&p, &mut host, feat_delete, "Pad");
    assert!(fline::find(&p.dir, "Pad").is_err());
    assert!(host.on_layer(draw::LAYER_FEAT).is_empty());
    assert!(p.dir.join("featurelines").join("deleted").join("default__Pad.json").is_file());
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

#[test]
fn a_feature_line_from_an_alignment_follows_its_profile_and_breaks_and_joins() {
    let p = project("feat-align");
    save_design(&p, "Design", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 104.0)]);
    let mut host = TestHost::new();
    run(&p, &mut host, feat_line, "ALIGN=Main_Road STEP=50");
    let fl = fline::find(&p.dir, "Feature Line 1").unwrap();
    assert!((fl.length() - 200.0).abs() < 1e-6);
    let z = |s: f64| fl.z_at(s).unwrap();
    assert!((z(0.0) - 100.0).abs() < 1e-6 && (z(100.0) - 102.0).abs() < 1e-6 && (z(200.0) - 104.0).abs() < 1e-6);
    assert!(refused(&p, feat_line, "ALIGN=Main_Road PROFILE=Nope").contains("no profile 'Nope'"));

    run(&p, &mut host, feat_edit, "Feature_Line_1 BREAK=120 REST=North");
    let (a, b) = (fline::find(&p.dir, "Feature Line 1").unwrap(), fline::find(&p.dir, "North").unwrap());
    assert!((a.length() - 120.0).abs() < 1e-6 && (b.length() - 80.0).abs() < 1e-6);
    assert_eq!(host.on_layer(draw::LAYER_FEAT).len(), 2);
    run(&p, &mut host, feat_edit, "Feature_Line_1 JOIN=North");
    assert!(fline::find(&p.dir, "North").is_err());
    assert!((fline::find(&p.dir, "Feature Line 1").unwrap().length() - 200.0).abs() < 1e-6);
    assert_eq!(host.on_layer(draw::LAYER_FEAT).len(), 1);

    // A grading at a distance needs no ground.
    run(&p, &mut host, feat_grade, "Feature_Line_1 NAME=Verge SIDE=LEFT DIST=4 GRADE=-2");
    assert!(host.infos.last().unwrap().contains("no ground surface, so no volumes"), "{:?}", host.infos.last());
    assert!(refused(&p, feat_volume, "Verge BALANCE").contains("no ground surface"));
    run(&p, &mut host, feat_grade, "LIST");
    assert!(host.infos.last().unwrap().contains("Verge: 'Feature Line 1' left side"), "{:?}", host.infos.last());
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

#[test]
fn a_feature_line_added_to_a_points_surface_is_a_breakline_that_follows_it() {
    use civil_engine::surface::{DrawingObjects, ObjectKind, Tin};
    let p = project("feat-surface");
    let pts = vec![[0.0, 0.0, 100.0], [0.0, 40.0, 100.0], [40.0, 0.0, 100.0], [40.0, 40.0, 100.0]];
    let tin = Tin::build(&pts.iter().map(|q| (civil_engine::Point::new(q[0], q[1]), q[2])).collect::<Vec<_>>(), &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData {
        name: "Site".into(),
        desc: None,
        definition: Definition::Points { groups: vec![], breaklines: vec![], contours: vec![], objects: vec![DrawingObjects { kind: ObjectKind::Points, points: pts, edges: vec![], source: None }], max_length: 500.0, max_angle: 180.0 },
        style: Default::default(),
        edits: vec![],
        boundaries: vec![],
        base: None,
        tin,
    })
    .unwrap();
    let mut host = TestHost::new();
    let hex = square(&mut host);
    run(&p, &mut host, feat_line, &format!("#{hex} NAME=Pad ELEV=103"));
    host.infos.clear();
    run(&p, &mut host, feat_edit, "Pad ADDTO=Site");
    // Hunt: the surface was rebuilt twice, with two Updated lines.
    assert_eq!(host.infos.iter().filter(|m| m.contains("Updated:")).count(), 1, "{:?}", host.infos);
    let z_at = |p: &Project| {
        let s = p.surface("Site").unwrap();
        civil_engine::surface::TinIndex::new(&s.tin).elevation_at(civil_engine::Point::new(20.0, 10.0)).unwrap()
    };
    assert!((z_at(&p) - 103.0).abs() < 1e-6, "{}", z_at(&p));
    assert!(refused(&p, feat_edit, "Pad ADDTO=Site").contains("already"));
    assert!(refused(&p, feat_edit, "Pad ADDTO=EG").contains("isn't made from points"));
    // The surface follows the line.
    run(&p, &mut host, feat_edit, "Pad RAISE=1");
    assert!((z_at(&p) - 104.0).abs() < 1e-6, "{}", z_at(&p));
    // An edit and a link together: the linked surface takes the new line.
    run(&p, &mut host, feat_edit, "Pad REMOVEFROM=Site");
    host.infos.clear();
    run(&p, &mut host, feat_edit, "Pad RAISE=1 ADDTO=Site");
    assert!((z_at(&p) - 105.0).abs() < 1e-6, "{}", z_at(&p));
    assert_eq!(host.infos.iter().filter(|m| m.contains("Updated:")).count(), 1, "{:?}", host.infos);
    run(&p, &mut host, feat_edit, "Pad RAISE=-1");
    run(&p, &mut host, feat_edit, "Pad REMOVEFROM=Site");
    assert!((z_at(&p) - 100.0).abs() < 1e-6);
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

fn submit(d: &mut dyn InteractiveCommand, values: &[(&str, DialogValue)]) -> CommandStep {
    let mut v: HashMap<String, DialogValue> = d.modal_dialog().map(|def| super::super::dialogs_hunt::defaults(&def)).unwrap_or_default();
    v.extend(values.iter().map(|(k, v)| (k.to_string(), v.clone())));
    d.on_dialog_response(DialogResponse::Submitted(v))
}

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

#[test]
fn the_create_dialog_picks_inside_itself_or_dispatches_the_typed_line() {
    let p = project("feat-dlg-line");
    save_design(&p, "Design", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 104.0)]);
    let mut d = FeatLineDialog::from_project(&p);
    assert_eq!(d.name, "Feature Line 1");
    // A polyline: OK asks for the pick in the same command, never a dispatch.
    assert!(matches!(submit(&mut d, &[("source", choice(0)), ("name", DialogValue::Text("Kerb".into()))]), CommandStep::NeedPoint));
    assert_eq!(d.page, 1);
    let step = submit(&mut d, &[("elev", choice(1)), ("surf", choice(0)), ("dz", DialogValue::Text("0.15".into()))]);
    assert!(matches!(step, CommandStep::NeedPoint));
    assert!(d.needs_object_pick() && d.modal_dialog().is_none());
    assert_eq!(d.then.as_ref().unwrap().args, "NAME=Kerb SURF=EG DZ=0.15");
    // An alignment: the typed line.
    let mut d = FeatLineDialog::from_project(&p);
    submit(&mut d, &[("source", choice(1))]);
    let CommandStep::Dispatch(line) = submit(&mut d, &[("pair", choice(0)), ("step", DialogValue::Text("5".into()))]) else { panic!("no dispatch") };
    assert_eq!(line, "RD_FEATLINE NAME=Feature_Line_1 ALIGN=Main_Road PROFILE=Design STEP=5");
    // A bad value stays in the dialog with the reason.
    let mut d = FeatLineDialog::from_project(&p);
    submit(&mut d, &[("source", choice(1))]);
    assert!(matches!(submit(&mut d, &[("step", DialogValue::Text("".into()))]), CommandStep::NeedPoint));
    assert!(d.error.as_deref().unwrap().contains("Spacing"));
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

/// Every point is in the one table, with no "Rows" choice and no "Show
/// the chosen rows" tick (user, 2026-11-25: show them all at once).
#[test]
fn the_elevation_editor_lists_every_point_and_dispatches_the_typed_values() {
    let pis: Vec<[f64; 3]> = (0..25).map(|k| [k as f64 * 10.0, 0.0, 100.0 + k as f64 * 0.1]).collect();
    let fl = FeatureLine::new("Long Line", pis, false).unwrap();
    let mut d = FeatEditDialog::new(vec![fl], vec!["EG".into()], Some("Long Line"));
    assert_eq!(d.page, 1);
    let def = d.modal_dialog().unwrap();
    let rows = d.rows(0);
    assert_eq!(rows.len(), 25, "all 25 points in one table");
    assert_eq!(rows[1], ["2", "PI 2", "10.000", "100.100", "1.000", "1.000", "10.000"]);
    let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| &r.controls).collect();
    assert!(!controls.iter().any(|c| matches!(c, DialogControl::Choice { id, .. } if id == "rows")), "no Rows page choice");
    assert!(!controls.iter().any(|c| matches!(c, DialogControl::Checkbox { id, .. } if id == "show")), "no Show-rows tick");
    // Type point 2's elevation and point 21's grade ahead in the one table.
    let mut edited = rows.clone();
    edited[1][3] = "101".into();
    edited[20][5] = "-1".into();
    let CommandStep::Dispatch(line) = submit(&mut d, &[("table", DialogValue::Table(edited))]) else { panic!("no dispatch: {:?}", d.error) };
    assert_eq!(line, "RD_FEATEDIT Long_Line ELEV=2:101 GRADE=21-22:-1");
    edit_args(line.strip_prefix("RD_FEATEDIT ").unwrap()).unwrap();
    // Raise from page 1.
    let fl = FeatureLine::new("Long Line", vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0]], false).unwrap();
    let mut d = FeatEditDialog::new(vec![fl], vec![], None);
    submit(&mut d, &[("line", choice(0)), ("action", choice(1))]);
    let CommandStep::Dispatch(line) = submit(&mut d, &[("dz", DialogValue::Text("0.5".into())), ("from", DialogValue::Text("2".into()))]) else { panic!() };
    assert_eq!(line, "RD_FEATEDIT Long_Line RAISE=0.5 FROM=2");
}

#[test]
fn the_grade_volume_and_delete_dialogs_dispatch_typed_lines() {
    let p = project("feat-dlg-grade");
    let fl = FeatureLine::new("Kerb", vec![[0.0, 0.0, 101.0], [50.0, 0.0, 101.0]], false).unwrap();
    fline::save(&p.dir, &fl).unwrap();
    let mut d = FeatGradeDialog::new(&p, vec![fl]);
    assert_eq!(d.surfaces, ["(none)", "EG"]);
    submit(&mut d, &[("line", choice(0)), ("side", choice(0)), ("target", choice(0))]);
    let CommandStep::Dispatch(line) = submit(&mut d, &[("surf", choice(1))]) else { panic!("{:?}", d.error) };
    assert_eq!(line, "RD_FEATGRADE Kerb NAME=Grading_1 SIDE=LEFT SURF=EG TARGET=SURFACE CUT=2 FILL=2 MAXDIST=100 STEP=5 INFILL=yes");
    let mut d = FeatGradeDialog::new(&p, vec![FeatureLine::new("Kerb", vec![[0.0, 0.0, 1.0], [5.0, 0.0, 1.0]], false).unwrap()]);
    submit(&mut d, &[]);
    assert!(matches!(submit(&mut d, &[("surf", choice(0))]), CommandStep::NeedPoint));
    assert!(d.error.as_deref().unwrap().contains("ground surface"));

    let mut v = FeatVolumeDialog::new(vec!["Grading 1".into()]);
    let CommandStep::Dispatch(line) = submit(&mut v, &[("grading", choice(1)), ("balance", DialogValue::Bool(true))]) else { panic!() };
    assert_eq!(line, "RD_FEATVOLUME Grading_1 CUT=1 FILL=1 BALANCE");
    let mut v = FeatVolumeDialog::new(vec!["Grading 1".into()]);
    assert!(matches!(submit(&mut v, &[("balance", DialogValue::Bool(true))]), CommandStep::NeedPoint), "balance takes one grading");

    let mut del = FeatDeleteDialog { items: vec!["Feature line: Kerb".into(), "Grading: Grading 1".into()], graded: Vec::new(), choice: 0, error: None, closed: false };
    let CommandStep::Dispatch(line) = submit(&mut del, &[("item", choice(1))]) else { panic!() };
    assert_eq!(line, "RD_FEATDELETE GRADING=Grading_1");
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

#[test]
fn balance_moves_the_line_until_cut_meets_fill() {
    // A line on a 10% slope graded on its downhill side: at its own level
    // it cuts on the high side of each section and fills on the low.
    use civil_engine::surface::Tin;
    let p = crate::project::tests::temp_project("feat-balance");
    let pts = [(-50.0, -50.0), (-50.0, 150.0), (150.0, -50.0), (150.0, 150.0)].iter().map(|&(n, e)| (civil_engine::Point::new(n, e), 100.0 - 0.1 * e)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    fline::save(&p.dir, &FeatureLine::new("Bench", vec![[0.0, 0.0, 100.0], [50.0, 0.0, 100.0]], false).unwrap()).unwrap();
    let mut host = TestHost::new();
    // Looking north along the line, east (falling ground) is the right.
    run(&p, &mut host, feat_grade, "Bench SIDE=RIGHT DIST=10 GRADE=0");
    run(&p, &mut host, feat_grade, "Grading_1 SURF=EG");
    run(&p, &mut host, feat_volume, "Grading_1 BALANCE");
    let fl = fline::find(&p.dir, "Bench").unwrap();
    let dz = fl.pis[0][2] - 100.0;
    assert!(dz < 0.0, "lowered to balance: {dz}");
    let g = featgrade::find(&p.dir, "Grading 1").unwrap();
    let (gr, ground) = feat_grade_of(&p, &g).unwrap();
    let (cut, fill, _) = featgrade::volumes(&gr, &ground.unwrap().tin);
    assert!((cut - fill).abs() < 0.01 * (cut + fill).max(1.0), "{cut} {fill}");
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

#[test]
fn feature_lines_and_gradings_sharing_a_file_are_refused() {
    // Hunt (Windows-safe names): `X*Y` silently replaced `X:Y` (both
    // X_Y.json), and `CON.` the graded line `CON` (both CON_.json).
    let p = project("feat-stem-clash");
    let mut host = TestHost::new();
    let hex = square(&mut host);
    run(&p, &mut host, feat_line, &format!("#{hex} NAME=X:Y ELEV=100"));
    with_config(&p, || feat_line(&mut host, &format!("#{hex} NAME=X*Y ELEV=101")));
    let e = host.errors.pop().expect("refused");
    assert!(e.contains("same file") && e.contains("'X:Y'"), "{e}");
    assert_eq!(fline::find(&p.dir, "X:Y").unwrap().pis[0][2], 100.0);
    run(&p, &mut host, feat_grade, "X:Y NAME=G:1 SIDE=RIGHT TARGET=DISTANCE DIST=2 GRADE=-2");
    assert!(refused(&p, feat_grade, "X:Y NAME=G*1 SIDE=RIGHT TARGET=DISTANCE DIST=2 GRADE=-2").contains("same file"));
    // BREAK's rest clashing leaves the line whole.
    run(&p, &mut host, feat_line, &format!("#{hex} NAME=Z:1 ELEV=100"));
    fline::save(&p.dir, &FeatureLine::new("Open", vec![[0.0, 0.0, 100.0], [0.0, 40.0, 100.0]], false).unwrap()).unwrap();
    assert!(refused(&p, feat_edit, "Open BREAK=10 REST=Z*1").contains("same file"));
    assert!((fline::find(&p.dir, "Open").unwrap().length() - 40.0).abs() < 1e-9);
    assert!(fline::find(&p.dir, "Z:1").unwrap().closed);
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}

/// Night follow-up (2026-11-15): a 2D polyline with vertices off the
/// surface is refused, listing them, instead of leaving them at z 0;
/// OFFZ= gives their elevation.
#[test]
fn a_2d_polyline_off_the_surface_is_refused_unless_offz_is_given() {
    let p = project("feat-offsurf");
    let mut host = TestHost::new();
    // EG covers northing -20..400: the last vertex (y -60) is off it.
    let mut lw = LwPolyline::new();
    for (x, y) in [(10.0, 10.0), (10.0, 100.0), (40.0, 100.0), (40.0, -60.0)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
    }
    let hex = format!("{:X}", u64::from(host.add_entity(EntityType::LwPolyline(lw))));
    with_config(&p, || feat_line(&mut host, &format!("#{hex} NAME=Edge SURF=EG")));
    let e = host.errors.pop().expect("refused");
    assert!(e.contains("1 vertex of the 2D polyline lies off surface 'EG'") && e.contains("4 (40.000, -60.000)") && e.contains("OFFZ="), "{e}");
    assert!(fline::find(&p.dir, "Edge").is_err(), "nothing saved");
    assert!(line_args("SURF=EG OFFZ=x").unwrap_err().contains("OFFZ"));
    assert!(line_args("ELEV=3 OFFZ=1").unwrap_err().contains("goes with SURF="));
    run(&p, &mut host, feat_line, &format!("#{hex} NAME=Edge SURF=EG DZ=0.5 OFFZ=98"));
    let z: Vec<f64> = fline::find(&p.dir, "Edge").unwrap().nodes().iter().map(|n| n.z).collect();
    assert_eq!(z, vec![100.5, 100.5, 100.5, 98.0]);
    assert!(host.infos.last().unwrap().contains("1 point off it at OFFZ 98.000"), "{:?}", host.infos.last());
    std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
}
