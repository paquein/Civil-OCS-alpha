// SPDX-License-Identifier: GPL-3.0-or-later
//! What a corridor's slot maps name: delete's "what uses this" counts them
//! and a rename of an alignment or profile rewrites them (corridor and
//! region maps alike). Surfaces are renamed in the plugin's project layer,
//! which has its own test.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::AlignmentData;
use civil_engine::corridor::{CorridorData, Region};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::test_support::TempDir;
use civil_engine::project::Project;
use civil_engine::Point;

fn line(name: &str) -> AlignmentData {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
    AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

fn prof(alignment: &str, name: &str) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
}

fn range(slot: &str, line: SlotLine) -> SlotRange {
    SlotRange { piece: 1, slot: slot.into(), mirrored: false, start: 0.0, end: 100.0, line }
}

fn corridor(name: &str, alignment: &str, profile: &str, slots: SlotMap, regions: Vec<Region>) -> CorridorData {
    CorridorData {
        name: name.into(),
        alignment: alignment.into(),
        profile: profile.into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions,
        slots,
        curve_frequency: None,
    }
}

fn save(p: &Project, c: &CorridorData) {
    let path = p.dir.join("corridor").join(format!("{}.json", c.name));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(c).unwrap()).unwrap();
}

fn alignment_line(a: &str) -> SlotLine {
    SlotLine::Alignment { alignment: a.into() }
}
fn profile_line(a: &str, pr: &str) -> SlotLine {
    SlotLine::Profile { alignment: a.into(), profile: pr.into() }
}
fn surface_line(s: &str) -> SlotLine {
    SlotLine::Surface { surface: s.into() }
}

/// "Mid" follows Side's alignment and profile only in its slot maps (its
/// own alignment is Main); "Quiet" has an empty map.
fn project(tag: &str) -> (TempDir, Project) {
    let root = TempDir::new(tag);
    let p = Project::new("P", root.path());
    for a in ["Main", "Side", "Other"] {
        p.save_alignment(&line(a)).unwrap();
    }
    p.write_profile(&prof("Side", "FG")).unwrap();
    p.write_profile(&prof("Side", "Keep")).unwrap();
    p.write_profile(&prof("Other", "FG")).unwrap();
    p.write_profile(&prof("Main", "FG")).unwrap();
    let corridor_map = SlotMap {
        ranges: vec![range("Edge", alignment_line("Side")), range("Grade", profile_line("Side", "FG")), range("Ground", surface_line("EG"))],
    };
    let region_map = SlotMap { ranges: vec![range("Edge", alignment_line("side")), range("Grade", profile_line("Other", "FG"))] };
    let region = Region { start: 0.0, end: 100.0, assembly: "Road".into(), frequency: None, slots: region_map, overrides: Vec::new() };
    save(&p, &corridor("Mid", "Main", "FG", corridor_map, vec![region]));
    save(&p, &corridor("Quiet", "Main", "FG", SlotMap::default(), vec![]));
    (root, p)
}

#[test]
fn delete_names_the_corridor_whose_slot_map_follows_it() {
    let (_r, p) = project("slot-refs-delete");
    let d = p.alignment_dependents("Side");
    assert_eq!(d.corridors, ["Mid"], "the corridor and its region map both name Side; the empty-map corridor does not");
    assert_eq!(p.alignment_dependents("Other").corridors, ["Mid"], "a region's profile slot names Other's profile, so the alignment too");
    assert_eq!(p.profile_dependents("Side", "FG").corridors, ["Mid"]);
    assert!(p.profile_dependents("Side", "Keep").corridors.is_empty(), "a profile no slot follows");
    assert_eq!(p.profile_dependents("Other", "FG").corridors, ["Mid"], "the region map's profile");
    assert_eq!(p.surface_dependents("EG").corridors, Vec::<String>::new(), "no EG surface in the project: no dependents");
}

#[test]
fn rename_alignment_rewrites_corridor_and_region_maps() {
    let (_r, p) = project("slot-refs-rename-al");
    p.rename_alignment(&line("Side"), "Branch").unwrap();
    let c = p.corridors().into_iter().find(|c| c.name == "Mid").unwrap();
    assert_eq!(c.slots.ranges[0].line, alignment_line("Branch"));
    assert_eq!(c.slots.ranges[1].line, profile_line("Branch", "FG"));
    assert_eq!(c.slots.ranges[2].line, surface_line("EG"), "a surface is not an alignment");
    assert_eq!(c.regions[0].slots.ranges[0].line, alignment_line("Branch"), "matched ignoring case");
    assert_eq!(c.regions[0].slots.ranges[1].line, profile_line("Other", "FG"), "another alignment's profile");
    assert!(p.corridors().iter().find(|c| c.name == "Quiet").unwrap().slots.is_empty(), "an empty map stays empty");
}

#[test]
fn rename_profile_leaves_a_profile_of_another_alignment() {
    let (_r, p) = project("slot-refs-rename-pr");
    p.rename_profile("Side", "FG", "Finished").unwrap();
    let c = p.corridors().into_iter().find(|c| c.name == "Mid").unwrap();
    assert_eq!(c.slots.ranges[1].line, profile_line("Side", "Finished"));
    assert_eq!(c.regions[0].slots.ranges[1].line, profile_line("Other", "FG"), "Other's FG is a different profile");
    assert_eq!(c.profile, "FG", "the corridor's own profile is Main's");
    assert!(p.corridors().iter().find(|c| c.name == "Quiet").unwrap().slots.is_empty());
}

#[test]
fn empty_map_renames_nothing() {
    let mut m = SlotMap::default();
    assert!(!m.rename_alignment("A", "B") && !m.rename_profile("A", "P", "Q") && !m.rename_surface("S", "T"));
    assert!(!m.names_alignment("A") && !m.names_profile("A", "P") && !m.names_surface("S"));
    let mut m = SlotMap { ranges: vec![range("Ground", surface_line("EG"))] };
    assert!(m.rename_surface("eg", "Existing") && m.names_surface("EXISTING") && !m.names_surface("EG"));
}
