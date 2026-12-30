// SPDX-License-Identifier: GPL-3.0-or-later
//! Corridor region parameter overrides (Sections window stage 2): a region's
//! own values for its assembly's Subassembly Parameters change the sections
//! inside that region only, through the one path the build, the section views
//! and the preview share (`CorridorInputs`); a corridor file without any
//! loads and saves byte for byte as before; the region checks and the save
//! refuse what the build would.
//!
//! Fixture: tools/data/super_window (the straight 400 m `Drain Straight`, its
//! profile FG, the surface EG and the corridors `Drain Road` and
//! `Drain Road 2` on the assembly `Road`) with tools/data/sections_window on
//! top (the assembly `Param Road`, whose lane `Param Lane` has the parameters
//! LaneWidth 3.5, LaneSlope -2 and ShoulderWidth 1.5).

use civil_engine::alignment::Alignment;
use civil_engine::corridor::{region_problems, section_slotted, CorridorData, CorridorSection, GroundAt, ParamOverride, Region};
use civil_engine::corridor_inputs::ground_of;
use civil_engine::history;
use civil_engine::project::Project;
use civil_engine::test_support::TempDir;

fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn fixture(tag: &str) -> (TempDir, Project) {
    let dir = TempDir::new(tag);
    let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/data");
    copy_tree(&data.join("super_window"), dir.path());
    copy_tree(&data.join("sections_window"), dir.path());
    let p = Project::new("P", dir.path());
    (dir, p)
}

fn alignment(p: &Project) -> Alignment {
    Alignment::new(&p.alignment_stored("Drain Straight").unwrap()).unwrap()
}

fn region(start: f64, end: f64, assembly: &str, overrides: Vec<ParamOverride>) -> Region {
    Region { start, end, assembly: assembly.into(), frequency: None, slots: Default::default(), overrides }
}

fn width(n: f64) -> ParamOverride {
    ParamOverride { piece: 1, name: "LaneWidth".into(), value: n.into() }
}

/// The placed offset of point `code` at `station`, as the section views
/// place it.
fn offset_at(p: &Project, c: &CorridorData, station: f64, code: &str) -> f64 {
    let a = alignment(p);
    let inputs = p.corridor_inputs(c, &p.surfaces()).unwrap();
    let g = inputs.surface.as_ref().map(ground_of);
    let g = g.as_ref().map(|g| g as GroundAt);
    let targets = inputs.targets();
    let s = inputs
        .with_slots(|slotted, lines| section_slotted(&a, &inputs.profile, slotted, c, station, g, &targets, lines))
        .unwrap()
        .unwrap();
    s.placed.points.iter().find(|(n, ..)| n == code).unwrap_or_else(|| panic!("no {code} in {:?}", s.placed.points)).1
}

fn built(p: &Project, c: &CorridorData) -> Vec<CorridorSection> {
    p.corridor_inputs(c, &p.surfaces()).unwrap().build(&alignment(p), c).unwrap()
}

#[test]
fn an_override_changes_the_sections_inside_its_region_only() {
    let (_dir, p) = fixture("ov-inside");
    let mut c = p.corridor_stored("Drain Road").unwrap();
    c.regions = vec![region(0.0, 100.0, "Param Road", vec![]), region(100.0, 200.0, "Param Road", vec![width(4.25)]), region(200.0, 400.0, "Param Road", vec![])];
    let names: Vec<String> = built(&p, &c)[0].placed.points.iter().map(|q| q.0.clone()).collect();
    let etw_r = names.iter().find(|n| n.starts_with("ETW") && n.ends_with("_R")).cloned().unwrap_or_else(|| panic!("{names:?}"));
    assert!((offset_at(&p, &c, 50.0, &etw_r) - 3.5).abs() < 1e-9, "before the region: the assembly's 3.5");
    assert!((offset_at(&p, &c, 150.0, &etw_r) - 4.25).abs() < 1e-9, "inside: the override");
    assert!((offset_at(&p, &c, 300.0, &etw_r) - 3.5).abs() < 1e-9, "after: 3.5 again");
    // The mirrored copy shares the piece's values.
    let etw_l = etw_r.replace("_R", "_L");
    assert!((offset_at(&p, &c, 150.0, &etw_l) + 4.25).abs() < 1e-9, "the mirror takes it too");
    // The build agrees with the section views.
    for s in built(&p, &c) {
        let x = s.placed.get(&etw_r).unwrap().0;
        // A shared edge takes the later region, as the build does.
        let want = if s.station > 100.0 - 1e-9 && s.station < 200.0 - 1e-9 { 4.25 } else { 3.5 };
        assert!((x - want).abs() < 1e-9, "station {}: {x}", s.station);
    }
}

#[test]
fn a_build_without_the_project_refuses_an_override_it_was_not_given() {
    let (_dir, p) = fixture("ov-plain");
    let mut c = p.corridor_stored("Drain Road").unwrap();
    c.regions = vec![region(0.0, 400.0, "Param Road", vec![width(4.0)])];
    let (asm, _) = p.resolve_assembly_copy("Param Road").unwrap();
    let prof = p.profiles("Drain Straight").into_iter().next().unwrap().profile().unwrap();
    let e = civil_engine::corridor::build(&alignment(&p), &prof, &[asm], &c, None, &Default::default()).unwrap_err().to_string();
    assert!(e.contains("overrides parameters"), "{e}");
    // An unknown parameter or piece is refused, naming it.
    c.regions[0].overrides = vec![ParamOverride { piece: 1, name: "Nope".into(), value: 1.0.into() }];
    let e = p.corridor_inputs(&c, &p.surfaces()).err().unwrap();
    assert!(e.contains("Nope"), "{e}");
    c.regions[0].overrides = vec![ParamOverride { piece: 3, name: "LaneWidth".into(), value: 1.0.into() }];
    let e = p.corridor_inputs(&c, &p.surfaces()).err().unwrap();
    assert!(e.contains("piece 3"), "{e}");
}

#[test]
fn an_old_corridor_file_round_trips_unchanged() {
    let (_dir, p) = fixture("ov-roundtrip");
    let path = p.corridor_path("Drain Road");
    let before = std::fs::read(&path).unwrap();
    let c: CorridorData = serde_json::from_slice(&before).unwrap();
    // The file is the project's pretty JSON (by hand, with a final newline).
    assert_eq!(serde_json::to_string_pretty(&c).unwrap(), String::from_utf8(before).unwrap().trim_end());
    // Regions with no overrides write no `overrides` key.
    let mut c2 = c.clone();
    c2.regions = vec![region(0.0, 400.0, "Road", vec![])];
    let text = serde_json::to_string(&c2).unwrap();
    assert!(!text.contains("overrides"), "{text}");
    let back: CorridorData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, c2);
    c2.regions[0].overrides = vec![width(4.0)];
    let back: CorridorData = serde_json::from_str(&serde_json::to_string(&c2).unwrap()).unwrap();
    assert_eq!(back.regions[0].overrides, vec![width(4.0)]);
}

#[test]
fn region_checks_name_the_row_the_build_would_refuse() {
    let (_dir, p) = fixture("ov-checks");
    let a = alignment(&p);
    let ok = vec![region(0.0, 100.0, "Road", vec![]), region(100.0, 400.0, "Road", vec![])];
    assert!(region_problems(&a, &ok, 10.0).is_empty(), "touching ranges are fine");
    let overlap = vec![region(0.0, 150.0, "Road", vec![]), region(100.0, 400.0, "Road", vec![])];
    let pr = region_problems(&a, &overlap, 10.0);
    assert_eq!(pr.len(), 2);
    assert!(pr[0].1.contains("overlaps"));
    let bad = vec![region(-5.0, 10.0, "Road", vec![]), region(20.0, 15.0, "Road", vec![]), region(300.0, 450.0, "Road", vec![]), region(15.0, 20.0, "Road", vec![width(f64::NAN)]), region(30.0, 40.0, "Road", vec![width(1.0), width(2.0)])];
    let pr = region_problems(&a, &bad, 10.0);
    let why = |k: usize| pr.iter().find(|(r, _)| *r == k).map(|(_, w)| w.clone()).unwrap_or_default();
    assert!(why(0).contains("before the alignment's start"), "{}", why(0));
    assert!(why(1).contains("after the start"), "{}", why(1));
    assert!(why(2).contains("past the end"), "{}", why(2));
    assert!(why(3).contains("not a number"), "{}", why(3));
    assert!(why(4).contains("twice"), "{}", why(4));
    let mut f = vec![region(0.0, 400.0, "Road", vec![])];
    f[0].frequency = Some(0.0);
    assert!(region_problems(&a, &f, 10.0)[0].1.contains("frequency"));
}

#[test]
fn store_regions_keeps_a_whole_corridor_without_regions() {
    let (_dir, p) = fixture("ov-store");
    let a = alignment(&p);
    let mut c = p.corridor_stored("Drain Road").unwrap();
    let mut one = c.effective_regions(&a);
    one[0].assembly = "Param Road".into();
    c.store_regions(&a, one.clone());
    assert!(c.regions.is_empty(), "same ends, nothing of its own: still no regions");
    assert_eq!(c.assembly, "Param Road");
    one[0].overrides = vec![width(4.0)];
    c.store_regions(&a, one);
    assert_eq!(c.regions.len(), 1, "an override needs a stored region");
}

#[test]
fn the_save_writes_the_regions_and_refuses_a_file_changed_since_read() {
    let (_dir, p) = fixture("ov-save");
    let picked = p.corridor_stored("Drain Road").unwrap();
    let regions = vec![region(0.0, 100.0, "Road", vec![]), region(100.0, 400.0, "Param Road", vec![width(4.0)])];
    // A range the build refuses is refused before anything is written.
    let before = std::fs::read(p.corridor_path("Drain Road")).unwrap();
    let e = history::apply_corridor_regions(&p, &picked, vec![region(0.0, 500.0, "Road", vec![])], "t").unwrap_err();
    assert!(e.contains("past the end"), "{e}");
    let e = history::apply_corridor_regions(&p, &picked, vec![region(0.0, 400.0, "Param Road", vec![ParamOverride { piece: 1, name: "Nope".into(), value: 1.0.into() }])], "t").unwrap_err();
    assert!(e.contains("Nope"), "{e}");
    assert_eq!(std::fs::read(p.corridor_path("Drain Road")).unwrap(), before);
    assert!(history::saves(&p).is_empty());
    let done = history::apply_corridor_regions(&p, &picked, regions.clone(), "Sections window").unwrap();
    assert_eq!(done.applied.name, "Drain Road");
    let stored = p.corridor_stored("Drain Road").unwrap();
    assert_eq!(stored.regions, regions);
    assert_eq!(history::saves(&p).len(), 1, "a version-history save");
    assert!(civil_engine::corridor_state::read(&p.dir, "Drain Road").out_of_date.is_some(), "marked out of date");
    // The window's copy is now old: a second save from it is refused.
    let e = history::apply_corridor_regions(&p, &picked, regions, "t").unwrap_err();
    assert!(e.contains("changed since"), "{e}");
}

/// A Choice parameter overridden in one region switches a point's
/// condition there only; the override is written as the choice's text.
#[test]
fn a_choice_override_switches_a_points_condition_in_its_region() {
    use civil_engine::subassembly::{Mark, ParamType, ParamValue, Parameter, PointTemplate, RuleTemplate, Subassembly};
    let (dir, p) = fixture("ov-choice");
    let path = dir.path().join("composer/subassemblies/Param Lane.json");
    let mut lane = Subassembly::load(&path).unwrap();
    lane.parameters.push(Parameter::typed("CurbType", ParamType::Choice, "Mountable", vec!["Mountable".into(), "Barrier".into()]));
    lane.points.push(PointTemplate { rme: Vec::new(),
        name: "B".into(),
        codes: vec!["BARRIER".into()],
        line_by_name: false,
        from: Some("S".into()),
        rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(0.0), dy: ParamValue::Number(0.8) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    });
    lane.set_condition("B", Some("CurbType = Barrier")).unwrap();
    lane.save(&path).unwrap();
    let barrier = ParamOverride { piece: 1, name: "CurbType".into(), value: "Barrier".into() };
    let mut c = p.corridor_stored("Drain Road").unwrap();
    c.regions = vec![region(0.0, 100.0, "Param Road", vec![]), region(100.0, 400.0, "Param Road", vec![barrier.clone()])];
    for s in built(&p, &c) {
        let has = s.placed.points.iter().any(|(n, ..)| n.starts_with("BARRIER"));
        assert_eq!(has, s.station > 100.0 - 1e-9, "station {}: {:?}", s.station, s.placed.points.iter().map(|q| &q.0).collect::<Vec<_>>());
    }
    let json = serde_json::to_string(&barrier).unwrap();
    assert!(json.contains(r#""value":"Barrier""#), "{json}");
    // A value that is not one of the choices is refused by the build.
    c.regions[1].overrides[0].value = "Gutter".into();
    let e = p.corridor_inputs(&c, &p.surfaces()).and_then(|i| i.build(&alignment(&p), &c)).map(|_| ()).unwrap_err().to_string();
    assert!(e.contains("not one of its choices"), "{e}");
}
