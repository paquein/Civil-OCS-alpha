// SPDX-License-Identifier: GPL-3.0-or-later
//! RD_DATAREF on two temporary projects under one root: `Source A` holds
//! alignment `Main`, profile `FG` on it, surface `EG` and alignment `Side`;
//! the current project `P` references them.

use super::super::profiles_hunt::{flat_surface, with_config, TestHost};
use super::*;
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::corridor::CorridorData;
use civil_engine::corridor_state;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::Point;

fn line(name: &str, len: f64) -> AlignmentData {
    let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
    AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

fn fg(z1: f64) -> ProfileData {
    ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, z1)], ..Default::default() }
}

/// (`P`, the current project, and `Source A`) under one root.
fn projects(tag: &str) -> (Project, Project) {
    let b = crate::project::tests::temp_project(tag);
    let a = Project::create(b.dir.parent().unwrap(), "Source A").unwrap();
    a.save_alignment(&line("Main", 100.0)).unwrap();
    a.save_alignment(&line("Side", 50.0)).unwrap();
    a.save_profile(&fg(12.0)).unwrap();
    a.save_surface(&flat_surface("EG", 9.0)).unwrap();
    (b, a)
}

fn run(host: &mut TestHost, b: &Project, args: &str) {
    with_config(b, || data_ref(host, args));
}

fn text(host: &TestHost) -> String {
    host.infos.join("\n")
}

fn ok(host: &TestHost) {
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

#[test]
fn each_kind_is_added_listed_and_read_like_a_local_one() {
    let (b, a) = projects("dataref-add");
    let mut host = TestHost::new();
    // A profile brings its alignment with it.
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    ok(&host);
    assert!(text(&host).contains("Its alignment came with it: alignment Main"), "{}", text(&host));
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG AS=Ground_A");
    ok(&host);
    let refs = b.core().references();
    assert_eq!(refs.len(), 3);
    // Stored relative to the projects root.
    assert!(refs.iter().all(|r| r.from == "Source A"), "{refs:?}");
    assert_eq!(b.alignment("Main").unwrap().coord_geom, a.alignment("Main").unwrap().coord_geom);
    assert_eq!(b.profiles("Main").iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["FG"]);
    assert_eq!(b.surface("Ground A").unwrap().tin.vertices.len(), a.surface("EG").unwrap().tin.vertices.len());
    // Nothing was copied into P.
    assert!(b.core().local_alignments().is_empty() && b.core().local_surfaces().is_empty());

    // A local object or another reference of the name is a clash.
    b.save_alignment(&line("Side", 20.0)).unwrap();
    run(&mut host, &b, "ADD KIND=alignment FROM=Source_A NAME=Side");
    assert!(host.errors.last().unwrap().contains("already has its own alignment 'Side'"), "{:?}", host.errors);
    run(&mut host, &b, "ADD KIND=alignment FROM=Source_A NAME=Main");
    assert!(host.errors.last().unwrap().contains("already a reference"), "{:?}", host.errors);
    run(&mut host, &b, "ADD KIND=alignment FROM=Source_A NAME=Nope");
    assert!(host.errors.last().unwrap().contains("has no alignment 'Nope' (Main, Side)"), "{:?}", host.errors);
    run(&mut host, &b, "ADD KIND=alignment FROM=P NAME=Side");
    assert!(host.errors.last().unwrap().contains("is this project"), "{:?}", host.errors);
    // AS= sidesteps the clash.
    host.errors.clear();
    run(&mut host, &b, "ADD KIND=alignment FROM=Source_A NAME=Side AS=Side_A");
    ok(&host);

    host.infos.clear();
    run(&mut host, &b, "LIST");
    let t = text(&host);
    assert!(t.contains("4 data references"), "{t}");
    assert!(t.contains("↗ profile FG (Main) ← project 'Source A' (FG on Main): current"), "{t}");
    assert!(t.contains("↗ surface Ground A ← project 'Source A' (EG): current"), "{t}");

    // The panel marks them.
    let mut values = std::collections::HashMap::new();
    values.insert(crate::panels::ALIGNMENTS_TABLE.to_string(), DialogValue::Table(vec![vec!["Main".into()], vec!["Side".into()]]));
    crate::panels::mark_references(&mut values, &b.core().references());
    assert_eq!(values[crate::panels::ALIGNMENTS_TABLE], DialogValue::Table(vec![vec!["Main ↗".into()], vec!["Side".into()]]));
}

#[test]
fn a_referenced_object_cannot_be_edited_here() {
    let (b, _a) = projects("dataref-edit");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG");
    ok(&host);
    let want = "is referenced from project 'Source A'; edit it there or PROMOTE it";
    let e = b.save_alignment(&line("Main", 80.0)).unwrap_err();
    assert!(e.contains(want), "{e}");
    let e = b.save_profile(&fg(20.0)).unwrap_err();
    assert!(e.contains(want), "{e}");
    let e = b.save_surface(&flat_surface("EG", 1.0)).unwrap_err();
    assert!(e.contains(want), "{e}");
    let e = b.core().delete_alignment("Main").unwrap_err();
    assert!(e.contains(want), "{e}");
    let e = b.core().delete_surface("EG").unwrap_err();
    assert!(e.contains(want), "{e}");
    let e = b.rename_alignment(&b.alignment("Main").unwrap(), "Other").unwrap_err();
    assert!(e.contains(want), "{e}");
    // A command editing it says so.
    with_config(&b, || super::super::prof_raise(&mut host, "FG DZ=1"));
    assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{:?}", host.errors);
    // A new local profile on the referenced alignment is fine.
    b.save_profile(&ProfileData { name: "Mine".into(), ..fg(11.0) }).unwrap();
    assert_eq!(b.profiles("Main").len(), 2);
}

#[test]
fn a_corridor_on_references_goes_out_of_date_and_sync_rebuilds_it() {
    let (b, a) = projects("dataref-corridor");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG");
    ok(&host);
    crate::project::tests::save_composer_copy(&b, "Road");
    b.save_corridor(&CorridorData {
        name: "Main Road".into(),
        alignment: "Main".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: Some("EG".into()),
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    })
    .unwrap();
    with_config(&b, || super::super::rebuild(&mut host, "CORRIDORS ALL"));
    ok(&host);
    assert!(text(&host).contains("Updated: corridor Main Road"), "{}", text(&host));
    let core = b.core();
    assert!(core.references().iter().all(|r| core.ref_status(r) == RefStatus::Current));
    assert!(stale_note(&b).is_none());

    // The source changes: the reference is out of date, nothing else yet.
    a.save_profile(&fg(14.0)).unwrap();
    let r = core.find_reference("FG", None, None).unwrap();
    assert_eq!(core.ref_status(&r), RefStatus::OutOfDate);
    assert!(stale_note(&b).unwrap().contains("profile FG (Main) out of date"));
    assert!(corridor_state::out_of_date(&b.dir).is_empty());
    // What P reads is the source as it is now.
    assert_eq!(b.profiles("Main")[0].pvis[1].elevation, 14.0);

    host.infos.clear();
    run(&mut host, &b, "SYNC NAME=FG");
    ok(&host);
    let t = text(&host);
    assert!(t.contains("synced profile FG (Main) (changed)"), "{t}");
    assert!(t.contains("Updated: corridor Main Road"), "{t}");
    assert_eq!(core.ref_status(&core.find_reference("FG", None, None).unwrap()), RefStatus::Current);
    assert!(corridor_state::out_of_date(&b.dir).is_empty(), "rebuilt, so no longer marked");
    assert_eq!(host.undo.last().map(String::as_str), Some("Data Reference"));

    // A surface change, synced with ALL: the unchanged ones say so.
    a.save_surface(&flat_surface("EG", 8.0)).unwrap();
    host.infos.clear();
    run(&mut host, &b, "SYNC ALL");
    ok(&host);
    let t = text(&host);
    assert!(t.contains("alignment Main (no change)") && t.contains("surface EG (changed)"), "{t}");
    assert!(t.contains("Updated: corridor Main Road"), "{t}");
}

/// Day plan: SYNC respects a corridor's "rebuild after save": off, the
/// corridor keeps its last build, is marked out of date and is listed as
/// needing RD_REBUILD.
#[test]
fn sync_leaves_a_corridor_with_rebuild_after_save_off() {
    let (b, a) = projects("dataref-sync-noauto");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    ok(&host);
    crate::project::tests::save_composer_copy(&b, "Road");
    let corridor = |name: &str| CorridorData {
        name: name.into(),
        alignment: "Main".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    b.save_corridor(&corridor("Auto Road")).unwrap();
    b.save_corridor(&corridor("Manual Road")).unwrap();
    with_config(&b, || super::super::rebuild(&mut host, "CORRIDORS ALL"));
    ok(&host);
    corridor_state::set_rebuild_after_save(&b.dir, "Manual Road", false).unwrap();

    a.save_profile(&fg(14.0)).unwrap();
    host.infos.clear();
    let steps = host.undo.len();
    run(&mut host, &b, "SYNC NAME=FG");
    ok(&host);
    // F2.3 review: the waiting corridor's cue is drawn inside the sync's one
    // group (synced before the group closes), never as a step of its own.
    assert_eq!(host.undo[steps..], ["Data Reference"], "{:?}", host.undo);
    let drawn = !host.on_layer(crate::sview::LAYER_CORR_SECT).is_empty();
    assert_eq!(host.on_layer(crate::stale_cue::LAYER_STALE).len(), usize::from(drawn), "one cue for Manual Road when it is drawn");
    let t = text(&host);
    assert!(t.contains("Updated: corridor Auto Road"), "{t}");
    assert!(!t.contains("Updated: corridor Manual Road"), "{t}");
    assert!(t.contains("corridor Manual Road (rebuild after save off: data reference profile FG (Main) was synced; Civil-OCS › Update › Rebuild Out of Date rebuilds it)"), "{t}");
    let stale = corridor_state::out_of_date(&b.dir);
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert!(format!("{stale:?}").contains("Manual Road"), "{stale:?}");
}

/// SYNC rebuilds the intersections on a synced reference, as a save does:
/// with its corridor's "rebuild after save" off it waits, listed as needing
/// a rebuild; on, it rebuilds and its corridor after it.
#[test]
fn sync_rebuilds_intersections_respecting_rebuild_after_save() {
    use civil_engine::intersection::IntersectionRequest;
    let (b, a) = projects("dataref-sync-intersection");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    ok(&host);
    // Cross, local, crosses the referenced Main at its station 50.
    let pis = vec![Pi::new(Point::new(-50.0, 50.0), None), Pi::new(Point::new(50.0, 50.0), None)];
    b.save_alignment(&AlignmentData { name: Some("Cross".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    b.save_profile(&ProfileData { name: "FG".into(), alignment: "Cross".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 11.0), Pvi::new(100.0, 11.0)], ..Default::default() }).unwrap();
    crate::project::tests::save_composer_copy(&b, "Road");
    b.save_corridor(&CorridorData {
        name: "Cross Road".into(),
        alignment: "Cross".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    })
    .unwrap();
    let core = b.core();
    core.create_intersection(&IntersectionRequest { primary: "Main".into(), secondary: "Cross".into(), radius: 5.0, offset: Some(3.0), ..Default::default() }).unwrap();
    let stale = |core: &civil_engine::project::Project| core.intersection_out_of_date(&core.intersections()[0]);
    assert_eq!(stale(&core), None);
    corridor_state::set_rebuild_after_save(&b.dir, "Cross Road", false).unwrap();

    // Main's profile changes in the source: off, the intersection waits.
    a.save_profile(&fg(14.0)).unwrap();
    assert!(stale(&core).is_some());
    host.infos.clear();
    run(&mut host, &b, "SYNC NAME=FG");
    ok(&host);
    let t = text(&host);
    assert!(t.contains("intersection Intersection 1 (") && t.contains(&crate::commands::say_the_buttons("RD_INTERSECTION REBUILD rebuilds it")) && !t.contains("RD_INTERSECTION"), "{t}");
    assert!(!t.contains("Updated: intersection"), "{t}");
    assert!(stale(&core).is_some(), "not rebuilt");

    // On: the next sync rebuilds it, then its corridor.
    corridor_state::set_rebuild_after_save(&b.dir, "Cross Road", true).unwrap();
    a.save_profile(&fg(16.0)).unwrap();
    host.infos.clear();
    run(&mut host, &b, "SYNC NAME=FG");
    ok(&host);
    let t = text(&host);
    assert!(t.contains("intersection Intersection 1") && t.contains("corridor Cross Road") && t.contains("Updated:"), "{t}");
    assert!(!t.contains("REBUILD Intersection_1"), "{t}");
    assert_eq!(stale(&core), None);
    assert!(corridor_state::out_of_date(&b.dir).is_empty(), "{:?}", corridor_state::out_of_date(&b.dir));
}

#[test]
fn promote_makes_a_local_copy_that_no_longer_follows() {
    let (b, a) = projects("dataref-promote");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG");
    run(&mut host, &b, "ADD KIND=alignment FROM=Source_A NAME=Main");
    ok(&host);
    run(&mut host, &b, "PROMOTE NAME=EG");
    ok(&host);
    assert!(text(&host).contains("surface EG promoted"), "{}", text(&host));
    assert_eq!(b.core().local_surfaces().len(), 1);
    assert_eq!(b.core().references().len(), 1);
    a.save_surface(&flat_surface("EG", 3.0)).unwrap();
    assert_eq!(b.surface("EG").unwrap().tin.vertices[0][2], 9.0, "the copy keeps its own data");
    b.save_surface(&flat_surface("EG", 5.0)).expect("a promoted surface is editable");
    run(&mut host, &b, "PROMOTE Main");
    ok(&host);
    assert!(b.core().references().is_empty() && !b.core().references_path().exists());
    b.save_alignment(&line("Main", 60.0)).unwrap();
}

#[test]
fn a_missing_source_is_named_listed_broken_and_can_be_removed() {
    let (b, a) = projects("dataref-missing");
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG");
    ok(&host);
    std::fs::rename(&a.dir, a.dir.with_file_name("Moved")).unwrap();
    let e = b.alignment("Main").unwrap_err();
    assert!(e.contains("referenced from project 'Source A'") && e.contains(&a.dir.display().to_string()), "{e}");
    let e = b.surface("EG").unwrap_err();
    assert!(e.contains("is missing"), "{e}");
    assert!(b.alignments().is_empty());
    host.infos.clear();
    run(&mut host, &b, "LIST");
    assert!(text(&host).contains("alignment Main ← project 'Source A' (Main): broken: source project folder"), "{}", text(&host));
    assert!(stale_note(&b).unwrap().contains("alignment Main broken"));
    run(&mut host, &b, "SYNC NAME=Main");
    assert!(host.errors.last().unwrap().contains(&a.dir.display().to_string()), "{:?}", host.errors);
    run(&mut host, &b, "PROMOTE NAME=EG");
    assert!(host.errors.last().unwrap().contains("is missing"), "{:?}", host.errors);
    host.errors.clear();
    // SYNC ALL reports the broken ones and goes on.
    run(&mut host, &b, "SYNC");
    ok(&host);
    assert!(text(&host).contains("Broken:"), "{}", text(&host));
    run(&mut host, &b, "REMOVE NAME=Main KIND=alignment");
    ok(&host);
    assert!(text(&host).contains("The profile references on it went too: profile FG (Main)"), "{}", text(&host));
    run(&mut host, &b, "REMOVE NAME=EG");
    ok(&host);
    assert!(b.core().references().is_empty());
}

#[test]
fn the_dialog_picks_project_kind_and_object_and_dispatches_add() {
    let (b, _a) = projects("dataref-dialog");
    let mut host = TestHost::new();
    run(&mut host, &b, "");
    ok(&host);
    assert_eq!(host.interactive, 1);
    let mut d = host.started.pop().unwrap();
    let def = d.modal_dialog().expect("page one");
    assert!(format!("{def:?}").contains("Source A"));
    let pick = |pairs: &[(&str, DialogValue)]| DialogResponse::Submitted(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect());
    let ch = |i: usize| DialogValue::Choice { index: i, text: String::new() };
    assert!(matches!(d.on_dialog_response(pick(&[("project", ch(0)), ("kind", ch(1))])), CommandStep::NeedPoint));
    let def = d.modal_dialog().expect("page two");
    assert!(format!("{def:?}").contains("Main / FG"), "{def:?}");
    match d.on_dialog_response(pick(&[("object", ch(0)), ("as", DialogValue::Text("Design FG".into()))])) {
        CommandStep::Dispatch(l) => assert_eq!(l, "RD_DATAREF ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main AS=Design_FG"),
        _ => panic!("no dispatch"),
    }
    assert!(d.modal_dialog().is_none());
    // The line it dispatches adds the reference.
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main AS=Design_FG");
    ok(&host);
    assert_eq!(b.profiles("Main")[0].name, "Design FG");
    // Cancel ends it.
    run(&mut host, &b, "");
    let mut d = host.started.pop().unwrap();
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
}

#[test]
fn a_quoted_from_path_may_hold_spaces() {
    // Copies hunt: a typed path with spaces (common on Windows) was split at
    // its spaces, and a quoted one kept its quotes and was refused.
    let (b, a) = projects("dataref-quoted");
    let mut host = TestHost::new();
    let path = a.dir.display().to_string();
    assert!(path.contains(' '), "{path}");
    run(&mut host, &b, &format!("ADD KIND=alignment FROM=\"{path}\" NAME=Main"));
    ok(&host);
    // The key in any case, among other options.
    run(&mut host, &b, &format!("ADD KIND=alignment NAME=Side from=\"{path}\" AS=Side_A"));
    ok(&host);
    assert_eq!(b.core().references().len(), 2);
    run(&mut host, &b, &format!("ADD KIND=surface FROM=\"{path}\" FROM=Source_A NAME=EG"));
    assert!(host.errors.last().unwrap().contains("FROM= given twice"), "{:?}", host.errors);
}

#[test]
fn take_quoted_opt_leaves_unquoted_values_alone() {
    use super::super::common::take_quoted_opt;
    assert_eq!(take_quoted_opt("ADD FROM=Source_A NAME=x", "FROM"), ("ADD FROM=Source_A NAME=x".into(), None));
    assert_eq!(take_quoted_opt("ADD FROM=\"C:\\My Projects\\A\" NAME=x", "FROM"), ("ADD NAME=x".into(), Some("C:\\My Projects\\A".into())));
    assert_eq!(take_quoted_opt("ADD XFROM=\"a b\" FROM=\"c d", "FROM"), ("ADD XFROM=\"a b\"".into(), Some("c d".into())));
}

/// Copies hunt: `MATCH=*` takes the references too; the batch deleted the
/// local objects sorted before the first reference, then stopped with an
/// error. Now (day plan) the references are skipped and named, the local
/// ones go, and a list of nothing but references still refuses.
#[test]
fn a_batch_delete_skips_references_and_names_them() {
    let (b, _a) = projects("dataref-batchdel");
    b.save_alignment(&line("Local", 30.0)).unwrap();
    b.save_surface(&flat_surface("Local EG", 5.0)).unwrap();
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG AS=Ref_EG");
    ok(&host);
    b.save_profile(&ProfileData { name: "Local FG".into(), ..fg(11.0) }).unwrap();
    let names = |v: Vec<Option<String>>| v.into_iter().flatten().collect::<Vec<_>>();

    // NAMES= of nothing but references refuses, as before.
    let mut host = TestHost::new();
    with_config(&b, || {
        crate::commands::align_delete(&mut host, "NAMES=Main");
        crate::commands::surf_delete(&mut host, "NAMES=Ref_EG");
        super::super::profile::prof_delete(&mut host, "NAMES=Main/FG");
    });
    assert_eq!(host.errors.len(), 3, "{:?}", host.errors);
    assert!(host.errors.iter().all(|e| e.contains("is referenced from project 'Source A'") && e.contains("nothing was deleted")), "{:?}", host.errors);
    assert_eq!(names(b.alignments().into_iter().map(|a| a.name).collect()), ["Local", "Main"]);

    // MATCH=*: the local ones go, the references stay and are named.
    let mut host = TestHost::new();
    with_config(&b, || {
        super::super::profile::prof_delete(&mut host, "ALIGN=Main MATCH=*");
        crate::commands::surf_delete(&mut host, "MATCH=*");
        crate::commands::align_delete(&mut host, "MATCH=*");
    });
    ok(&host);
    let t = text(&host);
    assert!(t.contains("'Local FG'") && t.contains("Skipped 1 data reference (RD_DATAREF REMOVE drops one): 'Main / FG'."), "{t}");
    assert!(t.contains("'Local EG'") && t.contains("Skipped 1 data reference (RD_DATAREF REMOVE drops one): 'Ref EG'."), "{t}");
    assert!(t.contains("'Local'") && t.contains("Skipped 1 data reference (RD_DATAREF REMOVE drops one): 'Main'."), "{t}");
    // The alignment message names the folder they are kept in.
    let kept = b.dir.join("align").join("deleted");
    assert!(t.contains(&format!("kept in {})", kept.display())), "{t}");
    assert_eq!(names(b.alignments().into_iter().map(|a| a.name).collect()), ["Main"]);
    assert_eq!(b.surfaces().into_iter().map(|s| s.name).collect::<Vec<_>>(), ["Ref EG"]);
    assert_eq!(b.profiles("Main").into_iter().map(|p| p.name).collect::<Vec<_>>(), ["FG"]);
}

/// SYNC of a changed surface redraws its plan drawing from the synced
/// source, in SYNC's own undo group, replacing what was drawn (the old
/// triangles go); a surface not drawn here stays undrawn.
#[test]
fn sync_redraws_a_drawn_surface_in_plan() {
    let (b, a) = projects("dataref-surface-redraw");
    let tin_style = |mut s: civil_engine::surface::SurfaceData| {
        s.style.triangles = true;
        s
    };
    a.save_surface(&tin_style(flat_surface("EG", 9.0))).unwrap();
    a.save_surface(&tin_style(flat_surface("OG", 9.0))).unwrap();
    let mut host = TestHost::new();
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=EG");
    run(&mut host, &b, "ADD KIND=surface FROM=Source_A NAME=OG");
    ok(&host);
    with_config(&b, || super::super::surface::draw_surface(&mut host, &b, &b.surface("EG").unwrap()));
    let drawn = |host: &TestHost| -> Vec<String> {
        let mut out: Vec<String> = draw::SURFACE_LAYERS.iter().flat_map(|l| host.on_layer(l)).map(|e| format!("{e:?}")).collect();
        out.sort();
        out
    };
    let before = drawn(&host);
    assert!(!before.is_empty());
    assert!(before.iter().any(|e| e.contains("9.0")), "drawn at 9: {before:?}");

    // Both sources change; only EG is drawn here.
    a.save_surface(&tin_style(flat_surface("EG", 7.5))).unwrap();
    a.save_surface(&tin_style(flat_surface("OG", 7.5))).unwrap();
    let undo = host.undo.len();
    host.infos.clear();
    run(&mut host, &b, "SYNC ALL");
    ok(&host);
    let t = text(&host);
    assert!(t.contains("surface EG (changed)") && t.contains("surface OG (changed)"), "{t}");
    assert!(t.contains("Updated: surface EG"), "{t}");
    assert!(!t.contains("surface OG\n") && !t.contains("Updated: surface OG"), "{t}");
    assert_eq!(host.undo.len(), undo + 1);
    assert_eq!(host.undo.last().map(String::as_str), Some("Data Reference"));
    let after = drawn(&host);
    assert_eq!(after.len(), before.len(), "redrawn, not drawn twice");
    assert!(after.iter().any(|e| e.contains("7.5")) && !after.iter().any(|e| e.contains("9.0")), "{after:?}");
}
