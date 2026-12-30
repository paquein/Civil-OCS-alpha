// SPDX-License-Identifier: GPL-3.0-or-later
//! The Corridor tab's engine side: a corridor's regions with their slots,
//! the checks before a save, and the save as a version-history entry.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::AlignmentData;
use civil_engine::corridor::{CorridorData, Region, Side};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::history;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::project::Project;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef, TargetKind, ASSEMBLY_VERSION,
    VERSION,
};
use civil_engine::test_support::TempDir;
use civil_engine::Point;

fn lane() -> Subassembly {
    let edge = PointTemplate { rme: Vec::new(),
        name: "E".into(),
        codes: vec!["ETW".into()],
        line_by_name: false,
        from: None,
        rule: RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: Some("Edge".into()),
        elevation_target: Some("Grade".into()),
        mark: Mark::Always,
        auxiliary: false,
    };
    Subassembly {
        version: VERSION,
        name: "Lane".into(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: vec![
            TargetDef { name: "Edge".into(), kind: TargetKind::Offset },
            TargetDef { name: "Grade".into(), kind: TargetKind::Elevation },
        ],
        geometry: Vec::new(),
        points: vec![edge],
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "E".into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn project(tag: &str) -> (TempDir, Project) {
    let root = TempDir::new(tag);
    let p = Project::new("P", root.path().join("proj"));
    let dir = p.dir.join("composer");
    lane().save(&dir.join("subassemblies").join("Lane.json")).unwrap();
    let piece = Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false };
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".into(), pieces: vec![piece] }.save(&dir.join("assemblies").join("Road.json")).unwrap();
    for (name, x) in [("Main", 0.0), ("Edge", 5.0)] {
        let pis = [Pi::new(Point::new(x, 0.0), None), Pi::new(Point::new(x, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    }
    let prof = |name: &str, alignment: &str| ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 10.0)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    };
    p.save_profile(&prof("FG", "Main")).unwrap();
    p.save_profile(&prof("Edge FG", "Edge")).unwrap();
    let c: CorridorData = serde_json::from_value(serde_json::json!({
        "name": "Main Road", "alignment": "Main", "profile": "FG", "assembly": "Road", "frequency": 10.0
    }))
    .unwrap();
    std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
    std::fs::write(p.corridor_path("Main Road"), serde_json::to_string_pretty(&c).unwrap()).unwrap();
    (root, p)
}

fn range(slot: &str, start: f64, end: f64, line: SlotLine) -> SlotRange {
    SlotRange { piece: 1, slot: slot.into(), mirrored: false, start, end, line }
}

fn edge_line() -> SlotLine {
    SlotLine::Alignment { alignment: "Edge".into() }
}

#[test]
fn a_corridor_without_regions_is_one_region_with_the_assemblys_slots() {
    let (_r, p) = project("cse_regions");
    let regions = p.corridor_slot_regions("main road").unwrap();
    assert_eq!(regions.len(), 1);
    let r = &regions[0];
    assert_eq!((r.index, r.assembly.as_str(), r.note.clone()), (None, "Road", None));
    assert_eq!(r.pieces, vec!["Lane"]);
    let slots: Vec<(&str, TargetKind)> = r.uses.iter().map(|u| (u.slot.as_str(), u.kind)).collect();
    assert!(slots.contains(&("Edge", TargetKind::Offset)) && slots.contains(&("Grade", TargetKind::Elevation)), "{slots:?}");
}

#[test]
fn stored_regions_are_listed_with_their_own_maps_and_an_old_assembly_says_why_it_has_none() {
    let (_r, p) = project("cse_stored");
    let mut c = p.corridor_stored("Main Road").unwrap();
    let map = SlotMap { ranges: vec![range("Edge", 0.0, 50.0, edge_line())] };
    c.regions = vec![
        Region { start: 0.0, end: 50.0, assembly: "Road".into(), frequency: None, slots: map.clone(), overrides: Vec::new() },
        Region { start: 50.0, end: 100.0, assembly: "Old".into(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() },
    ];
    std::fs::write(p.corridor_path("Main Road"), serde_json::to_string(&c).unwrap()).unwrap();
    let regions = p.corridor_slot_regions("Main Road").unwrap();
    assert_eq!(regions.len(), 2);
    assert_eq!((regions[0].index, regions[0].slots.clone()), (Some(0), map));
    assert!(regions[1].uses.is_empty());
    assert!(regions[1].note.as_deref().unwrap().contains("not a composer assembly"), "{:?}", regions[1].note);
}

#[test]
fn project_lines_list_alignments_profiles_and_surfaces() {
    let (_r, p) = project("cse_lines");
    let l = p.slot_lines();
    assert_eq!(l.alignments, vec!["Edge", "Main"]);
    assert!(l.profiles.contains(&("Edge".into(), "Edge FG".into())) && l.profiles.contains(&("Main".into(), "FG".into())));
    assert!(l.surfaces.is_empty());
}

#[test]
fn a_map_is_checked_for_its_slot_kind_overlaps_and_missing_lines_before_it_is_saved() {
    let (_r, p) = project("cse_check");
    let mut c = p.corridor_stored("Main Road").unwrap();
    let check = |c: &mut CorridorData, ranges: Vec<SlotRange>| {
        c.slots = SlotMap { ranges };
        p.check_corridor_slots(c).map_err(|e| e.to_string())
    };
    assert!(check(&mut c, vec![range("Edge", 0.0, 100.0, edge_line())]).is_ok());
    let e = check(&mut c, vec![range("Edge", 0.0, 100.0, SlotLine::Surface { surface: "EG".into() })]).unwrap_err();
    assert!(e.contains("follows an alignment"), "{e}");
    let e = check(&mut c, vec![range("Edge", 0.0, 60.0, edge_line()), range("Edge", 50.0, 100.0, edge_line())]).unwrap_err();
    assert!(e.contains("overlapping"), "{e}");
    let e = check(&mut c, vec![range("Edge", 0.0, 100.0, SlotLine::Alignment { alignment: "Nope".into() })]).unwrap_err();
    assert!(e.contains("'Nope'") && e.contains("does not have"), "{e}");
    let e = check(&mut c, vec![range("Nothing", 0.0, 100.0, edge_line())]).unwrap_err();
    assert!(e.contains("not used by the assembly"), "{e}");
    let e = check(&mut c, vec![range("Grade", 0.0, 100.0, SlotLine::Profile { alignment: "Edge".into(), profile: "Nope".into() })]).unwrap_err();
    assert!(e.contains("profile 'Nope'"), "{e}");
}

#[test]
fn saving_slots_is_a_history_entry_marks_the_corridor_and_keeps_the_rest() {
    let (_r, p) = project("cse_save");
    let before = std::fs::read_to_string(p.corridor_path("Main Road")).unwrap();
    let mut c = p.corridor_stored("Main Road").unwrap();
    c.slots = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, edge_line())] };
    c.frequency = 99.0; // not a slot edit: ignored
    let rec = history::apply_corridor_slots(&p, &c, "Corridor tab").unwrap();
    assert_eq!(rec.applied.name, "Main Road");
    let saved = p.corridor_stored("Main Road").unwrap();
    assert_eq!(saved.slots.ranges.len(), 1);
    assert_eq!(saved.frequency, 10.0);
    assert!(history::finished(&p, &rec.save.id));
    // The corridor's file, and its edge lines (it has none: noted as not
    // there, so a Restore removes any made since).
    let kept: Vec<(&str, bool)> = rec.save.files.iter().map(|f| (f.path.as_str(), f.existed)).collect();
    assert_eq!(kept, [("corridor/Main Road.json", true), ("corridor-edges/Main Road.json", false)]);
    let out = civil_engine::corridor_state::out_of_date(&p.dir);
    assert_eq!(out.len(), 1);
    assert!(out[0].out_of_date.as_deref().unwrap().contains("composer"));
    // Restore puts the old file back.
    history::restore(&p, &rec.save.id).unwrap();
    assert_eq!(std::fs::read_to_string(p.corridor_path("Main Road")).unwrap(), before);
}

#[test]
fn a_refused_save_writes_nothing_and_records_nothing() {
    let (_r, p) = project("cse_refuse");
    let before = std::fs::read_to_string(p.corridor_path("Main Road")).unwrap();
    let mut c = p.corridor_stored("Main Road").unwrap();
    c.slots = SlotMap { ranges: vec![range("Edge", 40.0, 40.0, edge_line())] };
    let e = history::apply_corridor_slots(&p, &c, "Corridor tab").unwrap_err();
    assert!(e.contains("start must be below the end"), "{e}");
    assert_eq!(std::fs::read_to_string(p.corridor_path("Main Road")).unwrap(), before);
    assert!(history::saves(&p).is_empty());
    assert!(civil_engine::corridor_state::out_of_date(&p.dir).is_empty());
    // A corridor that lost its regions since it was opened is refused too.
    c.slots = SlotMap::default();
    c.regions = vec![Region { start: 0.0, end: 100.0, assembly: "Road".into(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() }];
    assert!(history::apply_corridor_slots(&p, &c, "x").unwrap_err().contains("changed its regions"));
}

#[test]
fn the_preview_places_the_given_slots_unsaved_and_says_why_it_cannot() {
    let (_r, p) = project("cse_preview");
    let stored = p.corridor_stored("Main Road").unwrap();
    let before = std::fs::read_to_string(p.corridor_path("Main Road")).unwrap();
    let edge = |c: &CorridorData| p.corridor_preview(c, 50.0).unwrap().placed.points.iter().map(|q| q.1.abs()).fold(0.0, f64::max);
    let plain = edge(&stored);
    assert!((plain - 3.5).abs() < 1e-6, "{plain}");
    // The unsaved map moves the edge to the Edge alignment, 5 m out.
    let mut edited = stored.clone();
    edited.slots = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, edge_line())] };
    let moved = edge(&edited);
    assert!((moved - 5.0).abs() < 1e-6, "{moved}");
    // A station outside the corridor says so; a missing line says which.
    let err = p.corridor_preview(&stored, 500.0).unwrap_err();
    assert!(err.contains("outside"), "{err}");
    edited.slots = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, SlotLine::Alignment { alignment: "Gone".into() })] };
    let err = p.corridor_preview(&edited, 50.0).unwrap_err();
    assert!(err.contains("Gone"), "{err}");
    // Nothing was written.
    assert_eq!(std::fs::read_to_string(p.corridor_path("Main Road")).unwrap(), before);
}

/// The corridor's parameters as the Corridor tab starts them.
fn parameters(p: &Project, c: &CorridorData) -> (civil_engine::alignment::Alignment, history::CorridorParameters) {
    let a = civil_engine::alignment::Alignment::new(&p.alignment_stored(&c.alignment).unwrap()).unwrap();
    let edit = history::CorridorParameters::of(c, &a);
    (a, edit)
}

#[test]
fn saving_parameters_writes_the_regions_and_the_baseline_as_one_history_entry() {
    use civil_engine::corridor_region_edit as region_edit;
    let (_r, p) = project("cse_params");
    let before = std::fs::read_to_string(p.corridor_path("Main Road")).unwrap();
    let stored = p.corridor_stored("Main Road").unwrap();
    let (a, mut edit) = parameters(&p, &stored);
    assert_eq!(edit.regions.len(), 1, "no stored regions: one over the whole alignment");
    assert_eq!(history::corridor_parameters_problem(&p, "Main Road", &edit), None);
    // Unchanged parameters put back into the corridor are the corridor.
    assert_eq!(edit.put_into(&stored, &a), stored);

    region_edit::split_at(&mut edit.regions, &a, 30.0).unwrap();
    edit.regions[1].frequency = Some(2.5);
    edit.regions[1].slots = SlotMap { ranges: vec![range("Edge", 30.0, 100.0, edge_line())] };
    edit.frequency = 20.0;
    assert_eq!(history::corridor_parameters_problem(&p, "Main Road", &edit), None);
    let rec = history::apply_corridor_parameters(&p, &stored, &edit, "Corridor tab").unwrap();
    assert_eq!(rec.applied.name, "Main Road");
    let saved = p.corridor_stored("Main Road").unwrap();
    assert_eq!(saved.frequency, 20.0);
    assert_eq!(saved.regions.iter().map(|r| (r.start, r.end, r.frequency)).collect::<Vec<_>>(), [(0.0, 30.0, None), (30.0, 100.0, Some(2.5))]);
    assert_eq!(saved.regions[1].slots.ranges.len(), 1);
    assert!(history::finished(&p, &rec.save.id));
    let out = civil_engine::corridor_state::out_of_date(&p.dir);
    assert_eq!(out.len(), 1);
    assert!(out[0].out_of_date.as_deref().unwrap().contains("composer"));
    // Restore puts the old file back.
    history::restore(&p, &rec.save.id).unwrap();
    assert_eq!(std::fs::read_to_string(p.corridor_path("Main Road")).unwrap(), before);

    // Another baseline: its own profile, and the stored FROM/TO of the old one go.
    let mut stored = p.corridor_stored("Main Road").unwrap();
    (stored.start, stored.end) = (Some(10.0), Some(90.0));
    std::fs::write(p.corridor_path("Main Road"), serde_json::to_string(&stored).unwrap()).unwrap();
    let stored = p.corridor_stored("Main Road").unwrap();
    let (_, mut edit) = parameters(&p, &stored);
    assert_eq!((edit.regions[0].start, edit.regions[0].end), (10.0, 90.0));
    edit.alignment = "Edge".into();
    assert!(history::corridor_parameters_problem(&p, "Main Road", &edit).unwrap().contains("has no profile 'FG'"));
    edit.profile = "Edge FG".into();
    history::apply_corridor_parameters(&p, &stored, &edit, "Corridor tab").unwrap();
    let saved = p.corridor_stored("Main Road").unwrap();
    assert_eq!((saved.alignment.as_str(), saved.profile.as_str(), saved.start, saved.end), ("Edge", "Edge FG", None, None));
    assert_eq!(saved.regions.iter().map(|r| (r.start, r.end)).collect::<Vec<_>>(), [(10.0, 90.0)], "the region keeps its stations");
}

#[test]
fn refused_parameters_write_nothing_and_name_the_problem() {
    let (_r, p) = project("cse_params_refuse");
    let before = std::fs::read_to_string(p.corridor_path("Main Road")).unwrap();
    let stored = p.corridor_stored("Main Road").unwrap();
    let (_, start) = parameters(&p, &stored);
    let refuse = |change: &dyn Fn(&mut history::CorridorParameters)| {
        let mut edit = start.clone();
        change(&mut edit);
        let problem = history::corridor_parameters_problem(&p, "Main Road", &edit).expect("a problem");
        let e = history::apply_corridor_parameters(&p, &stored, &edit, "Corridor tab").unwrap_err();
        assert_eq!(e, problem, "the check and the save say the same");
        e
    };
    let region = |start: f64, end: f64, assembly: &str| Region { start, end, assembly: assembly.into(), frequency: None, slots: SlotMap::default(), overrides: Vec::new() };
    assert!(refuse(&|e| e.alignment = "Nope".into()).contains("Nope"));
    assert!(refuse(&|e| e.alignment = String::new()).contains("No baseline alignment"));
    assert!(refuse(&|e| e.profile = "Nope".into()).contains("has no profile 'Nope'"));
    assert!(refuse(&|e| e.profile = String::new()).contains("No profile of 'Main' is chosen"));
    assert!(refuse(&|e| e.surface = Some("Nope".into())).contains("no surface 'Nope'"));
    assert!(refuse(&|e| e.frequency = f64::NAN).contains("frequency must be a positive number"));
    assert!(refuse(&|e| e.regions.clear()).contains("at least one region"));
    assert!(refuse(&|e| e.regions = vec![region(0.0, 60.0, "Road"), region(40.0, 100.0, "Road")]).contains("overlaps the region"));
    assert!(refuse(&|e| e.regions = vec![region(0.0, 160.0, "Road")]).contains("past the end of the alignment"));
    assert!(refuse(&|e| e.regions[0].frequency = Some(-1.0)).contains("frequency must be positive"));
    let e = refuse(&|e| e.regions = vec![region(0.0, 50.0, "Road"), region(50.0, 100.0, "Old")]);
    assert!(e.contains("Region 0+050.00 to 0+100.00 ('Old')"), "{e}");
    let e = refuse(&|e| e.regions[0].overrides = vec![civil_engine::corridor::ParamOverride { piece: 4, name: "W".into(), value: 1.0.into() }]);
    assert!(e.contains("piece 4"), "{e}");
    let e = refuse(&|e| e.regions[0].slots = SlotMap { ranges: vec![range("Gone", 0.0, 100.0, edge_line())] });
    assert!(e.contains("Slot 'Gone'") && e.contains("not used by the assembly"), "{e}");
    let e = refuse(&|e| e.regions[0].slots = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, SlotLine::Alignment { alignment: "Gone".into() })] });
    assert!(e.contains("alignment 'Gone'"), "{e}");
    assert_eq!(std::fs::read_to_string(p.corridor_path("Main Road")).unwrap(), before);
    assert!(history::saves(&p).is_empty());
    assert!(civil_engine::corridor_state::out_of_date(&p.dir).is_empty());

    // The file changed since it was read: nothing is written over it.
    let mut other = stored.clone();
    other.frequency = 5.0;
    std::fs::write(p.corridor_path("Main Road"), serde_json::to_string(&other).unwrap()).unwrap();
    let e = history::apply_corridor_parameters(&p, &stored, &start, "Corridor tab").unwrap_err();
    assert!(e.contains("was changed since"), "{e}");
    assert_eq!(p.corridor_stored("Main Road").unwrap().frequency, 5.0);
    assert!(history::saves(&p).is_empty());
}
