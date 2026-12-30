// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 22: the composer's files. Project copies that are damaged, the
//! library's own files going missing or bad, and Update's job of bringing a
//! copy back from the library.

use std::path::Path;

use civil_engine::corridor::Side;
use civil_engine::project::Project;
use civil_engine::project_assemblies::{CopyState, RecordKind};
use civil_engine::subassembly::{AssemblyFile, Entity, ParamValue, Parameter, ParameterValue, Piece, PointTemplate, RuleTemplate, LinkTemplate, Mark, Subassembly, ASSEMBLY_VERSION};
use civil_engine::test_support::TempDir;

fn sub(name: &str, width: f64) -> Subassembly {
    Subassembly {
        version: civil_engine::subassembly::VERSION,
        name: name.into(),
        side: Side::Right,
        parameters: vec![Parameter::new("Width", ParameterValue::Number(width))],
        targets: vec![],
        geometry: vec![Entity::Polyline { vertices: vec![[0.0, 0.0], [width, -0.07]], closed: false }],
        points: vec![PointTemplate { rme: Vec::new(),
            name: "P1".into(),
            codes: vec!["EOP".into()],
            line_by_name: false,
            from: None,
            rule: RuleTemplate::WidthSlope { width: ParamValue::Name("Width".into()), slope: ParamValue::Number(-2.0) },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        }],
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "P1".into(), codes: vec!["TOP".into()], mark: Mark::Always, auxiliary: false }],
        shapes: vec![],
        logic: None,
    }
}

fn piece(name: &str) -> Piece {
    Piece { subassembly: name.into(), side: Some(Side::Right), attach: None, values: vec![], mirror: false }
}

fn write_lib(lib: &Path, asm: &str, subs: &[(&str, f64)]) {
    for (n, w) in subs {
        sub(n, *w).save(&lib.join(format!("{n}.json"))).unwrap();
    }
    let pieces = subs.iter().map(|(n, _)| piece(n)).collect();
    AssemblyFile { version: ASSEMBLY_VERSION, name: asm.into(), pieces }
        .save(&lib.join("assemblies").join(format!("{asm}.json")))
        .unwrap();
}

fn setup(tag: &str) -> (TempDir, Project, std::path::PathBuf) {
    let root = TempDir::new(tag);
    let lib = root.path().join("lib");
    let p = Project::new("P", root.path().join("proj"));
    (root, p, lib)
}

fn project_copy(p: &Project, kind: &str, name: &str) -> std::path::PathBuf {
    p.dir.join("composer").join(kind).join(format!("{name}.json"))
}

/// A project assembly copy that cannot be read is repaired by Update from
/// the library, which is the copy's source of truth; refusing because the
/// damaged copy cannot be loaded leaves the project with a copy that no
/// corridor can use and no way to fix it from the window.
#[test]
fn update_repairs_a_damaged_assembly_copy() {
    let (_r, p, lib) = setup("hunt_repair_asm");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    std::fs::write(project_copy(&p, "assemblies", "Road"), "{not json").unwrap();
    assert!(p.load_assembly_copy("Road").is_err());
    let report = p.update_assembly_copy(&lib, "Road").expect("Update repairs the copy");
    assert!(report.updated.iter().any(|r| r.kind == civil_engine::project_assemblies::RecordKind::Assembly && r.name == "Road"));
    let (file, subs) = p.load_assembly_copy("Road").expect("repaired");
    assert_eq!(file.name, "Road");
    assert_eq!(subs.len(), 1);
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
}

/// The same for a damaged subassembly copy: the library's file is good, so
/// Update rewrites it.
#[test]
fn update_repairs_a_damaged_subassembly_copy() {
    let (_r, p, lib) = setup("hunt_repair_sub");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    std::fs::write(project_copy(&p, "subassemblies", "Lane"), "[]").unwrap();
    assert!(p.load_assembly_copy("Road").is_err());
    let report = p.update_assembly_copy(&lib, "Road").expect("Update repairs the copy");
    assert!(report.updated.iter().any(|r| r.name == "Lane"));
    assert!(p.load_assembly_copy("Road").is_ok());
}

/// A project copy that is missing a subassembly copy is repaired the same
/// way: the library has every piece, so the copy is completed.
#[test]
fn update_completes_a_copy_missing_its_subassembly() {
    let (_r, p, lib) = setup("hunt_repair_missing_sub");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    std::fs::remove_file(project_copy(&p, "subassemblies", "Curb")).unwrap();
    assert!(p.load_assembly_copy("Road").is_err());
    p.update_assembly_copy(&lib, "Road").expect("Update completes the copy");
    assert!(p.load_assembly_copy("Road").is_ok());
    assert_eq!(p.subassembly_copies(), vec!["Curb", "Lane"]);
}

/// Update never writes anything when the library's own file cannot be read;
/// the damaged copy is left as it is (the library cannot repair it).
#[test]
fn a_damaged_library_file_still_blocks_update() {
    let (_r, p, lib) = setup("hunt_bad_lib");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    // Both the library piece and the project's assembly copy are damaged;
    // the library cannot repair anything, so the copy is left as it is.
    std::fs::write(lib.join("Lane.json"), "{oops").unwrap();
    std::fs::write(project_copy(&p, "assemblies", "Road"), "{oops").unwrap();
    assert!(p.update_assembly_copy(&lib, "Road").is_err());
    assert_eq!(std::fs::read(project_copy(&p, "assemblies", "Road")).unwrap(), b"{oops");
}

/// Save to project is the explicit replace: a damaged copy is rewritten from
/// the library without a refusal (Update repairs it too, but a corridor
/// cannot use it until one of the two runs).
#[test]
fn save_to_project_replaces_a_damaged_copy() {
    let (_r, p, lib) = setup("hunt_save_damaged");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    std::fs::write(project_copy(&p, "assemblies", "Road"), "{not json").unwrap();
    std::fs::write(project_copy(&p, "subassemblies", "Lane"), "").unwrap();
    let report = p.save_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(report.updated.len(), 2);
    assert!(p.load_assembly_copy("Road").is_ok());
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
}

/// The composer lists a file saved as `.JSON`, so Save to project must find
/// it too (the copy is written as `.json`).
#[test]
fn a_library_file_with_an_uppercase_extension_is_found() {
    let (_r, p, lib) = setup("hunt_upper_ext");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    std::fs::rename(lib.join("Lane.json"), lib.join("Lane.JSON")).unwrap();
    p.save_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(p.subassembly_copies(), vec!["Lane"]);
    assert!(p.load_assembly_copy("Road").is_ok());
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
}

/// A library file that Update cannot use is `Unreadable`, not `Newer`: the
/// window names the damage instead of offering an Update that would refuse
/// with the loader's error.
#[test]
fn a_damaged_library_file_is_unreadable_not_newer() {
    let (_r, p, lib) = setup("hunt_unreadable");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    let state = |kind, name: &str| {
        p.assembly_copy_status(&lib).into_iter().find(|s| s.kind == kind && s.name == name).unwrap().state
    };
    // A parse error.
    std::fs::write(lib.join("Lane.json"), "{not json").unwrap();
    assert_eq!(state(RecordKind::Subassembly, "Lane"), CopyState::Unreadable);
    assert_eq!(state(RecordKind::Subassembly, "Curb"), CopyState::Current);
    assert_eq!(state(RecordKind::Assembly, "Road"), CopyState::Current);
    // A version this build does not read, and an unknown field, are as
    // unusable for Update as a parse error.
    let text = std::fs::read_to_string(lib.join("Curb.json")).unwrap();
    std::fs::write(
        lib.join("Curb.json"),
        text.replacen(&format!("\"version\": {}", civil_engine::subassembly::VERSION), "\"version\": 999", 1),
    )
    .unwrap();
    assert_eq!(state(RecordKind::Subassembly, "Curb"), CopyState::Unreadable);
    // Update still refuses and leaves the copies as they were.
    assert!(p.update_assembly_copy(&lib, "Road").is_err());
}

/// A name with spaces at its ends would make a project copy that no typed
/// name can reach (the lookups trim), so Save to project refuses it.
#[test]
fn a_name_with_spaces_at_its_ends_is_refused_when_copied() {
    let (_r, p, lib) = setup("hunt_spaces");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    let path = lib.join("assemblies").join("Road.json");
    let mut file = AssemblyFile::load(&path).unwrap();
    file.name = " Road ".into();
    file.save(&path).unwrap();
    let e = p.save_assembly_copy(&lib, "Road").unwrap_err().0;
    assert!(e.contains("spaces at its ends"), "{e}");
    assert!(p.assembly_copies().is_empty() && p.subassembly_copies().is_empty());
}

/// Update only replaces copies that exist: it never creates one from a
/// library assembly alone.
#[test]
fn update_does_not_create_a_missing_copy() {
    let (_r, p, lib) = setup("hunt_update_missing");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    let e = p.update_assembly_copy(&lib, "Road").unwrap_err().0;
    assert!(e.contains("no assembly named 'Road'"), "{e}");
    assert!(p.assembly_copies().is_empty() && p.subassembly_copies().is_empty());
    assert!(!project_copy(&p, "assemblies", "Road").exists());
}

/// A corridor that uses an assembly only in one of its regions is named
/// when that assembly's copy changes, as one using it as its own assembly
/// is: skipping it hides the rebuild the edit needs.
#[test]
fn a_regions_assembly_change_names_the_corridor() {
    use civil_engine::corridor::CorridorData;

    let (_r, p, lib) = setup("hunt_region");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    write_lib(&lib, "Street", &[("Walk", 1.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    p.save_assembly_copy(&lib, "Street").unwrap();
    // Road is the corridor's own assembly; Street is only a region's.
    let c: CorridorData = serde_json::from_value(serde_json::json!({
        "name": "C", "alignment": "A", "profile": "P", "assembly": "Road", "frequency": 10.0,
        "regions": [
            {"start": 0.0, "end": 50.0, "assembly": "Street"},
            {"start": 50.0, "end": 200.0, "assembly": "Road"}
        ]
    }))
    .unwrap();
    let path = p.dir.join("corridor").join("C.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string(&c).unwrap()).unwrap();
    // A changed piece of Street's reaches the corridor through its region.
    sub("Walk", 2.0).save(&lib.join("Walk.json")).unwrap();
    let report = p.update_assembly_copy(&lib, "Street").unwrap();
    assert_eq!(report.corridors, vec!["C"]);
    // Changing Road names it as well.
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    assert_eq!(p.update_assembly_copy(&lib, "Road").unwrap().corridors, vec!["C"]);
}

/// A corridor built through `corridor_inputs` (what RD_CORRIDOR rebuilds
/// with) places the copy as it is on disk now: after an edit and Update it
/// has the new width, without the corridor file changing.
#[test]
fn a_corridor_rebuild_uses_the_updated_copy() {
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::{Alignment, AlignmentData};
    use civil_engine::corridor::CorridorData;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::Point;

    let (_r, p, lib) = setup("hunt_corridor");
    let data = AlignmentData {
        name: Some("A".into()),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(),
        ..Default::default()
    };
    p.save_alignment(&data).unwrap();
    p.save_profile(&ProfileData {
        name: "P".into(),
        alignment: "A".into(),
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)],
        ..Default::default()
    })
    .unwrap();
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    let c: CorridorData = serde_json::from_value(serde_json::json!({
        "name": "C", "alignment": "A", "profile": "P", "assembly": "Road", "frequency": 50.0
    }))
    .unwrap();
    let a = Alignment::new(&data).unwrap();
    let edge = |p: &Project| {
        let sections = p.corridor_inputs(&c, &[]).unwrap().build(&a, &c).unwrap();
        let (x, _) = sections[0].placed.get("EOP_R").expect("the lane's edge is placed");
        x
    };
    assert!((edge(&p) - 3.5).abs() < 1e-9);
    sub("Lane", 4.25).save(&lib.join("Lane.json")).unwrap();
    // The copy still has the old width until Update.
    assert!((edge(&p) - 3.5).abs() < 1e-9);
    p.update_assembly_copy(&lib, "Road").unwrap();
    assert!((edge(&p) - 4.25).abs() < 1e-9, "the rebuild places the updated copy");
}

/// An unreadable project `composer/codes.json` stops Save to project and
/// Update before any copy is written.
#[test]
fn unreadable_project_codes_write_nothing() {
    let (_r, p, lib) = setup("hunt_bad_codes");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    // A readable copy that differs from the library: Update would rewrite it
    // if the codes did not stop it first.
    let path = project_copy(&p, "assemblies", "Road");
    let mut copy = AssemblyFile::load(&path).unwrap();
    copy.pieces[0].side = Some(Side::Left);
    copy.save(&path).unwrap();
    let before = std::fs::read(&path).unwrap();
    std::fs::write(p.dir.join("composer/codes.json"), "{oops").unwrap();
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    assert!(p.update_assembly_copy(&lib, "Road").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(p.project_codes().is_err());
    // The copy itself still loads; it is resolving that needs the codes.
    assert!(p.load_assembly_copy("Road").is_ok());
    assert!(p.resolve_assembly_copy("Road").is_err());
}
