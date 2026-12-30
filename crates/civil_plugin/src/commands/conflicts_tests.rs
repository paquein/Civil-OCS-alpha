// SPDX-License-Identifier: GPL-3.0-or-later
//! U3 in the plugin: `RD_CONFLICTS` parsing, a check across a water and a
//! storm network on a synthetic project (markers in plan, 3D and the
//! profile view, reports), a water fix shown, applied and rechecked, the
//! out-of-date refusal, the rules table typed and by the dialog, and the
//! section view marks.

use super::*;
use super::super::pipes::pipe_net;
use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
use crate::confdraw::{self, LAYER_UTIL_CONF};
use civil_engine::section::SampleLine;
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

#[test]
fn conflicts_command_parses() {
    assert_eq!(parse("").unwrap(), ConfCmd::Dialog);
    let ConfCmd::Run(o) = parse("NETS=Storm_1,W SURF=EG ALIGN=Main_Road").unwrap() else { panic!() };
    assert_eq!((o.networks, o.surface.as_str(), o.alignment.as_str()), (vec!["Storm 1".to_owned(), "W".to_owned()], "EG", "Main Road"));
    let ConfCmd::Run(o) = parse("NETS=* SURF=-").unwrap() else { panic!() };
    assert!(o.networks.is_empty() && o.surface.is_empty());
    assert_eq!(parse("FIX C3").unwrap(), ConfCmd::Fix { id: "C3".into(), apply: false, force: false });
    assert_eq!(parse("fix c3 apply force").unwrap(), ConfCmd::Fix { id: "c3".into(), apply: true, force: true });
    assert_eq!(parse("FIX * APPLY").unwrap(), ConfCmd::Fix { id: "*".into(), apply: true, force: false });
    assert_eq!(parse("LIST").unwrap(), ConfCmd::List);
    assert_eq!(parse("CLEAR").unwrap(), ConfCmd::Clear);
    let ConfCmd::Rules { reset, edits } = parse("RULES RESET PAIR=water,sanitary H=2.5").unwrap() else { panic!() };
    assert!(reset && edits.len() == 2);
    for (bad, why) in [("FIX", "name the conflict"), ("FIX C1 FORCE", "FORCE goes with APPLY"), ("FIX C1 NOW", "APPLY"), ("NETS=a COLOR=red", "Unknown option"), ("Storm", "FIX, RULES"), ("RULES NOW", "RESET"), ("#1A", "no pick")] {
        let e = parse(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
    // RULES edits in order.
    let mut c = Clearances::generic();
    let said = apply_rules(&mut c, &split_args("PAIR=sanitary,water H=2.5 ABOVE=no COVER=storm MIN=1.2").0).unwrap();
    assert_eq!(said.len(), 3);
    let r = c.pair(NetKind::Water, NetKind::Sanitary);
    assert_eq!((r.horizontal, r.water_above), (2.5, false));
    assert_eq!(c.cover_of(NetKind::Storm).min, 1.2);
    for (bad, why) in [("H=1", "follows PAIR"), ("MIN=1", "follows COVER"), ("PAIR=water H=1", "two kinds"), ("PAIR=water,oil H=1", "KIND"), ("PAIR=water,storm ABOVE=maybe", "yes or no"), ("COVER=water MIN=5", "minimum"), ("PAIR=water,storm V=-1", "0 or more")] {
        let e = apply_rules(&mut Clearances::generic(), &split_args(bad).0).unwrap_err();
        assert!(e.to_lowercase().contains(&why.to_lowercase()), "{bad}: {e}");
    }
}

/// A water main east–west at northing 50 and a storm sewer along Main
/// Road (x = 0) crossing it too close.
fn two_networks(p: &Project, host: &mut TestHost) {
    run(p, host, pipe_net, "W KIND=water AT=-60,50;60,50");
    run(p, host, pipe_net, "St KIND=storm AT=0,20;0,80 ALIGN=Main_Road");
}

#[test]
fn a_check_draws_markers_and_a_water_fix_clears_it() {
    let p = project("conf_e2e");
    let mut host = TestHost::new();
    two_networks(&p, &mut host);
    run(&p, &mut host, conflicts, "NETS=* SURF=EG ALIGN=Main_Road");
    let set = itf::load_conflicts(&p.dir).expect("saved");
    assert_eq!(set.networks, vec!["St".to_owned(), "W".to_owned()]);
    let c = set.conflicts.iter().find(|c| c.what == "crossing").unwrap_or_else(|| panic!("{:#?}", set.conflicts));
    assert!(matches!(c.kind, ConflictType::Hard | ConflictType::Clearance), "{c:?}");
    assert!((c.x).abs() < 1e-6 && (c.y - 50.0).abs() < 1e-6);
    // Station on Main Road (north along x = 0).
    assert!((c.station.unwrap() - 50.0).abs() < 1e-6, "{:?}", c.station);
    let FixAction::Water { pipe, dz, bend_count, .. } = &c.fix.action else { panic!("{:?}", c.fix) };
    assert_eq!((pipe.as_str(), *bend_count), ("P1", 4));
    assert!(*dz < 0.0, "{:#?}", set.conflicts);
    assert_eq!(set.crossings.len(), 1);
    assert_eq!(itf::out_of_date(&p.core()), Some(false));
    // Markers: a plan circle and label, a vertical 3D polyline and a 3D
    // circle at the conflict's elevation.
    let on = host.on_layer(LAYER_UTIL_CONF);
    let vert: Vec<&EntityType> = on.iter().copied().filter(|e| matches!(e, EntityType::Polyline3D(pl) if pl.vertices.len() == 2 && (pl.vertices[0].position.x - c.x).abs() < 1e-9 && (pl.vertices[0].position.z - (c.z - confdraw::MARK_3D)).abs() < 1e-9 && (pl.vertices[1].position.z - (c.z + confdraw::MARK_3D)).abs() < 1e-9)).collect();
    assert_eq!(vert.len(), 1, "{on:?}");
    assert!(on.iter().any(|e| matches!(e, EntityType::Circle(k) if (k.center.z - c.z).abs() < 1e-9)), "a 3D circle");
    assert!(on.iter().any(|e| matches!(e, EntityType::Circle(k) if k.center.z == 0.0)), "a plan circle");
    let label = confdraw::label(c);
    assert!(on.iter().any(|e| matches!(e, EntityType::Text(t) if t.value == label)), "{label}");
    // Reports.
    for f in [format!("{}_Conflicts.csv", p.name), format!("{}_UtilityCrossings.csv", p.name), format!("{}_Conflicts.html", p.name)] {
        assert!(p.dir.join("reports").join(&f).is_file(), "{f}");
    }
    let csv = std::fs::read_to_string(p.dir.join("reports").join(format!("{}_UtilityCrossings.csv", p.name))).unwrap();
    assert!(csv.contains("conflict C"), "{csv}");
    with_config(&p, || rpt(&mut host, "RD_RPTCONFLICTS", ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // FIX shows, APPLY performs and rechecks: the crossing is clear.
    let id = c.id.clone();
    run(&p, &mut host, conflicts, &format!("FIX {id}"));
    assert!(host.infos.last().unwrap().contains("to apply it, type RD_CONFLICTS FIX"), "{:?}", host.infos.last());
    run(&p, &mut host, conflicts, &format!("FIX {id} APPLY"));
    assert!(host.infos.last().unwrap().contains(&format!("rechecked: {id} cleared")), "{:?}", host.infos.last());
    let after = itf::load_conflicts(&p.dir).unwrap();
    assert!(!after.conflicts.iter().any(|c| c.what == "crossing"), "{:#?}", after.conflicts);
    assert!(after.crossings[0].ok && after.crossings[0].clear >= 0.3 - 1e-9, "{:?}", after.crossings[0]);
    let w = pipenet::load_network(&p.dir, "W").unwrap().1;
    assert!(w.pipes[0].locked && waternet::vertical_bends(&w, 0).len() == 4);
    // An edit makes the check out of date: APPLY is refused.
    run(&p, &mut host, pipe_net, "St MINCOVER=1.2");
    assert_eq!(itf::out_of_date(&p.core()), Some(true));
    run(&p, &mut host, conflicts, "LIST");
    assert!(host.infos.last().unwrap().contains("OUT OF DATE"), "{:?}", host.infos.last());
    if let Some(c) = after.conflicts.first() {
        assert!(refused(&p, conflicts, &format!("FIX {} APPLY", c.id)).contains("out of date"));
    }
    // CLEAR erases the markers.
    run(&p, &mut host, conflicts, "CLEAR");
    let plan = host.on_layer(LAYER_UTIL_CONF).into_iter().filter(|e| matches!(e, EntityType::Polyline3D(_) | EntityType::Circle(_))).count();
    assert_eq!(plan, 0);
    assert!(!itf::load_conflicts(&p.dir).unwrap().shown);
}

#[test]
fn the_alignment_profile_view_shows_the_conflict_with_both_ods() {
    let p = project("conf_view");
    super::super::profiles_hunt::save_design(&p, "FG", vec![civil_engine::profile::Pvi::new(0.0, 100.0), civil_engine::profile::Pvi::new(200.0, 98.0)]);
    let mut host = TestHost::new();
    run(&p, &mut host, profile_view, "AT=0:0 NAME=V1 DATUM=95 Main Road");
    two_networks(&p, &mut host);
    run(&p, &mut host, conflicts, "SURF=EG ALIGN=Main_Road");
    let set = itf::load_conflicts(&p.dir).unwrap();
    let c = set.conflicts.iter().find(|c| c.what == "crossing").unwrap();
    let texts: Vec<String> = host.on_layer(LAYER_UTIL_CONF).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
    let want = format!("{}: ", confdraw::label(c));
    let t = texts.iter().find(|t| t.starts_with(&want)).unwrap_or_else(|| panic!("{texts:?}"));
    assert!(t.contains(&format!("W P1 OD {:.0}", c.a.od.max(c.b.as_ref().unwrap().od) * 1000.0)) || t.contains(" OD "), "{t}");
    assert_eq!(t.matches(" OD ").count(), 2, "{t}");
    // The outlines are view polylines (the plan has none).
    assert!(host.on_layer(LAYER_UTIL_CONF).iter().any(|e| matches!(e, EntityType::LwPolyline(_))));
    super::super::profiles_hunt::assert_entities_finite(&host);
}

#[test]
fn section_marks_fall_on_nearby_sample_lines() {
    let mut set = ConflictSet { shown: true, ..Default::default() };
    let w = itf::PartRef { network: "W".into(), kind: NetKind::Water, pipe: true, id: "P1".into(), od: 0.12, z: 98.4 };
    set.conflicts.push(itf::Conflict { id: "C1".into(), kind: ConflictType::Order, what: "crossing".into(), x: 3.0, y: 50.0, z: 98.5, a: w, b: None, station: None, offset: None, direction: "vertical".into(), measured: 0.2, required: 0.45, fix: Default::default() });
    let line = |n: f64| SampleLine { station: n, left: Point::new(n, -20.0), center: Point::new(n, 0.0), right: Point::new(n, 20.0) };
    let marks = confdraw::section_marks(&set, &[line(45.0), line(80.0)]);
    assert_eq!(marks[0].len(), 1);
    assert!((marks[0][0].offset - 3.0).abs() < 1e-9 && marks[0][0].z == 98.5 && marks[0][0].label == "C1 ORDER");
    assert!(marks[1].is_empty(), "80 is 30 m away");
    let ents = confdraw::section_mark_entities(&marks[0], &|o, z| (o, z), 0.2, (-20.0, 20.0), (95.0, 101.0));
    assert_eq!(ents.len(), 3);
    assert!(confdraw::section_mark_entities(&marks[0], &|o, z| (o, z), 0.2, (-20.0, 20.0), (99.0, 101.0)).is_empty(), "under the view");
    set.shown = false;
    assert!(confdraw::section_marks(&set, &[line(45.0)])[0].is_empty());
}

#[test]
fn rules_typed_and_by_the_dialog() {
    let p = project("conf_rules");
    let mut host = TestHost::new();
    run(&p, &mut host, conflicts, "RULES");
    assert!(host.infos.last().unwrap().contains("generic"), "{:?}", host.infos);
    assert!(!itf::clearances_path(&p.dir).exists());
    run(&p, &mut host, conflicts, "RULES PAIR=water,sanitary H=2.5 V=0.5");
    let (c, from_file) = itf::load_clearances(&p.dir).unwrap();
    assert!(from_file);
    assert_eq!(c.pair(NetKind::Water, NetKind::Sanitary).vertical, 0.5);
    // The rules file is not a network.
    assert!(pipenet::network_names(&p.dir).is_empty());
    assert!(pipenet::check_network_name("clearances").is_err() && pipenet::check_network_name("conflicts").is_err());
    run(&p, &mut host, conflicts, "RULES RESET");
    assert_eq!(itf::load_clearances(&p.dir).unwrap().0, Clearances::generic());
    // The bare command opens the dialog.
    run(&p, &mut host, conflicts, "");
    assert_eq!(host.interactive, 1);
    // Page 1, run: the typed line.
    let mut d = ConflictsDialog::new(&p);
    let v = |pairs: Vec<(&str, DialogValue)>| pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect::<Values>();
    let t = |s: &str| DialogValue::Text(s.into());
    let ch = |i: usize| DialogValue::Choice { index: i, text: String::new() };
    let CommandStep::Dispatch(l) = d.on_dialog_response(DialogResponse::Submitted(v(vec![("nets", t("*")), ("surf", ch(1)), ("align", ch(1)), ("action", ch(0))]))) else { panic!("{:?}", d.error) };
    assert_eq!(l, "RD_CONFLICTS NETS=* SURF=EG ALIGN=Main_Road");
    // Page 1, edit rules: pages 2–4, then the RULES line.
    let mut d = ConflictsDialog::new(&p);
    assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v(vec![("nets", t("*")), ("surf", ch(0)), ("align", ch(0)), ("action", ch(1))]))), CommandStep::NeedPoint));
    assert_eq!(d.page, 2);
    let pair = |id: &str, h: &str| vec![(format!("{id}_h"), t(h)), (format!("{id}_run"), t("6")), (format!("{id}_v"), t("0.45")), (format!("{id}_s"), t("0.3")), (format!("{id}_above"), ch(1))];
    let mut page2: Values = Values::new();
    for (k, val) in pair("water_sanitary", "2.75").into_iter().chain(pair("water_storm", "1")).chain(pair("water_water", "0.5")) {
        page2.insert(k, val);
    }
    d.on_dialog_response(DialogResponse::Submitted(page2.clone()));
    assert_eq!(d.page, 3, "{:?}", d.error);
    // A bad value on page 3 keeps it with the reason.
    let mut page3: Values = Values::new();
    for (k, val) in pair("sanitary_storm", "x").into_iter().chain(pair("sanitary_sanitary", "0.5")).chain(pair("storm_storm", "0.5")) {
        page3.insert(k, val);
    }
    d.on_dialog_response(DialogResponse::Submitted(page3.clone()));
    assert!(d.page == 3 && d.error.is_some());
    page3.insert("sanitary_storm_h".into(), t("1"));
    d.on_dialog_response(DialogResponse::Submitted(page3));
    assert_eq!(d.page, 4);
    let mut page4: Values = Values::new();
    for k in ["storm", "sanitary", "water"] {
        page4.insert(format!("{k}_min"), t("0.9"));
        page4.insert(format!("{k}_max"), t("5"));
    }
    let CommandStep::Dispatch(l) = d.on_dialog_response(DialogResponse::Submitted(page4)) else { panic!("{:?}", d.error) };
    run(&p, &mut host, conflicts, l.strip_prefix("RD_CONFLICTS").unwrap().trim());
    let (c, _) = itf::load_clearances(&p.dir).unwrap();
    assert_eq!(c.pair(NetKind::Water, NetKind::Sanitary).horizontal, 2.75);
    assert!(c.pair(NetKind::Water, NetKind::Storm).water_above);
    assert_eq!(c.cover_of(NetKind::Water).max, 5.0);
    // A check with no networks is refused clearly.
    assert!(refused(&p, conflicts, "NETS=*").contains("no pipe networks"));
}
