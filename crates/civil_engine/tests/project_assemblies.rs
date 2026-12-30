// SPDX-License-Identifier: GPL-3.0-or-later
//! Project copies of composer assemblies: save, list, load, status by
//! content, update, a gone library file, and case clashes.

use std::path::Path;

use civil_engine::corridor::{CorridorData, Side};
use civil_engine::project::Project;
use civil_engine::project_assemblies::{CopyState, RecordKind};
use civil_engine::subassembly::{AssemblyFile, Entity, Piece, Subassembly, ASSEMBLY_VERSION};
use civil_engine::test_support::TempDir;

fn sub(name: &str, width: f64) -> Subassembly {
    Subassembly::from_geometry(
        name,
        Side::Right,
        [0.0, 0.0],
        &[Entity::Polyline { vertices: vec![[0.0, 0.0], [width, -0.07]], closed: false }],
    )
    .unwrap()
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

fn corridor(name: &str, assembly: &str) -> CorridorData {
    serde_json::from_value(serde_json::json!({
        "name": name, "alignment": "A", "profile": "P", "assembly": assembly, "frequency": 10.0
    }))
    .unwrap()
}

#[test]
fn save_copies_assembly_and_its_subassemblies() {
    let (_r, p, lib) = setup("pa_save");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    let written = p.save_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(written.updated.len(), 3);
    assert_eq!(p.assembly_copies(), vec!["Road"]);
    assert_eq!(p.subassembly_copies(), vec!["Curb", "Lane"]);
    let (file, subs) = p.load_assembly_copy("road").unwrap();
    assert_eq!(file.name, "Road");
    assert_eq!(subs.len(), 2);
    assert!(file.resolve(&subs).is_ok());
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
}

#[test]
fn library_edit_shows_as_newer_then_update_fixes_it() {
    let (_r, p, lib) = setup("pa_newer");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    let c = corridor("C1", "road");
    let path = p.dir.join("corridor").join("C1.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(&c).unwrap()).unwrap();
    // Re-saving identical content in other spacing is not an edit.
    let text = std::fs::read_to_string(lib.join("Lane.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    std::fs::write(lib.join("Lane.json"), serde_json::to_string(&value).unwrap()).unwrap();
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
    // A real edit.
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    let st = p.assembly_copy_status(&lib);
    let lane = st.iter().find(|s| s.kind == RecordKind::Subassembly && s.name == "Lane").unwrap();
    assert_eq!(lane.state, CopyState::Newer);
    let asm = st.iter().find(|s| s.kind == RecordKind::Assembly).unwrap();
    assert_eq!(asm.state, CopyState::Current);
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(report.updated.len(), 1);
    assert_eq!(report.updated[0].name, "Lane");
    assert_eq!(report.corridors, vec!["C1"]);
    assert!(p.assembly_copy_status(&lib).iter().all(|s| s.state == CopyState::Current));
}

#[test]
fn update_copies_a_subassembly_the_library_assembly_now_uses() {
    let (_r, p, lib) = setup("pa_newsub");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    let names: Vec<_> = report.updated.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["Road", "Curb"]);
    assert_eq!(p.subassembly_copies(), vec!["Curb", "Lane"]);
}

#[test]
fn library_file_gone_does_not_break_the_copy() {
    let (_r, p, lib) = setup("pa_gone");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    std::fs::remove_file(lib.join("Lane.json")).unwrap();
    let st = p.assembly_copy_status(&lib);
    let lane = st.iter().find(|s| s.name == "Lane").unwrap();
    assert_eq!(lane.state, CopyState::Gone);
    let (file, subs) = p.load_assembly_copy("Road").unwrap();
    assert!(file.resolve(&subs).is_ok());
    // Whole library assembly gone: update writes nothing and says so.
    std::fs::remove_file(lib.join("assemblies").join("Road.json")).unwrap();
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    assert!(report.updated.is_empty());
    let names: Vec<_> = report.gone.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, vec!["Road", "Lane"]);
    assert!(p.load_assembly_copy("Road").is_ok());
}

#[test]
fn name_clash_ignoring_case_is_refused() {
    let (_r, p, lib) = setup("pa_clash");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    // A second library assembly uses a subassembly that differs only in case.
    let other = TempDir::new("pa_clash_lib2");
    let lib2 = other.path().to_path_buf();
    write_lib(&lib2, "Street", &[("lane", 3.0)]);
    let e = p.save_assembly_copy(&lib2, "Street").unwrap_err().0;
    assert!(e.contains("differs only in case") && e.contains("'Lane'"), "{e}");
    assert_eq!(p.assembly_copies(), vec!["Road"]);
    assert_eq!(p.subassembly_copies(), vec!["Lane"]);
    // The same spelling again just replaces.
    assert!(p.save_assembly_copy(&lib, "road").is_ok());
}

#[test]
fn missing_subassembly_and_assembly_are_refused() {
    let (_r, p, lib) = setup("pa_missing");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    std::fs::remove_file(lib.join("Lane.json")).unwrap();
    let e = p.save_assembly_copy(&lib, "Road").unwrap_err().0;
    assert!(e.contains("does not have"), "{e}");
    assert!(p.assembly_copies().is_empty());
    assert!(p.save_assembly_copy(&lib, "Nope").unwrap_err().0.contains("no assembly named 'Nope'"));
}

fn put_corridor(p: &Project, name: &str, assembly: &str) {
    let path = p.dir.join("corridor").join(format!("{name}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(&corridor(name, assembly)).unwrap()).unwrap();
}

#[test]
fn update_with_one_sub_gone_still_updates_the_rest() {
    let (_r, p, lib) = setup("pa_partial");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    // Curb is deleted from the library, Lane is edited.
    std::fs::remove_file(lib.join("Curb.json")).unwrap();
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    let up: Vec<_> = report.updated.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(up, vec!["Lane"]);
    let gone: Vec<_> = report.gone.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(gone, vec!["Curb"]);
    // Curb's copy is kept and the assembly still resolves.
    assert_eq!(p.subassembly_copies(), vec!["Curb", "Lane"]);
    let (file, subs) = p.load_assembly_copy("Road").unwrap();
    assert!(file.resolve(&subs).is_ok());
    // Save stays strict: it refuses and writes nothing.
    sub("Lane", 5.0).save(&lib.join("Lane.json")).unwrap();
    assert!(p.save_assembly_copy(&lib, "Road").unwrap_err().0.contains("does not have"));
    let st = p.assembly_copy_status(&lib);
    assert_eq!(st.iter().find(|s| s.name == "Lane").unwrap().state, CopyState::Newer);
}

#[test]
fn gone_lists_only_this_assemblys_records() {
    let (_r, p, lib) = setup("pa_gone_mine");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    write_lib(&lib, "Street", &[("Walk", 1.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    p.save_assembly_copy(&lib, "Street").unwrap();
    std::fs::remove_file(lib.join("Walk.json")).unwrap();
    std::fs::remove_file(lib.join("Lane.json")).unwrap();
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    let gone: Vec<_> = report.gone.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(gone, vec!["Lane"]);
}

#[test]
fn shared_sub_names_the_other_assemblys_corridors() {
    let (_r, p, lib) = setup("pa_shared");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    write_lib(&lib, "Street", &[("Lane", 3.5), ("Walk", 1.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    p.save_assembly_copy(&lib, "Street").unwrap();
    put_corridor(&p, "CRoad", "Road");
    put_corridor(&p, "CStreet", "street");
    put_corridor(&p, "CWalkOnly", "Nope");
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    // Updating Road rewrites the shared Lane, so Street's corridor changes too.
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(report.corridors, vec!["CRoad", "CStreet"]);
    // Nothing changed now: no corridors named.
    assert!(p.update_assembly_copy(&lib, "Road").unwrap().corridors.is_empty());
    // Save reports the same way.
    sub("Lane", 4.5).save(&lib.join("Lane.json")).unwrap();
    let saved = p.save_assembly_copy(&lib, "Street").unwrap();
    assert_eq!(saved.corridors, vec!["CRoad", "CStreet"]);
}

/// The one update model: Update marks the corridors that use the copy out
/// of date, and through the version history it is a finished save the
/// plugin's watcher sees, with the copy's files snapshotted for Restore.
#[test]
fn update_marks_the_corridors_out_of_date_and_records_a_history_save() {
    use civil_engine::{corridor_state, history};
    let (_r, p, lib) = setup("pa_update_marks");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    put_corridor(&p, "CRoad", "Road");
    put_corridor(&p, "COther", "Other");
    corridor_state::set_rebuild_after_save(&p.dir, "CRoad", false).unwrap();
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();

    let recorded = history::apply_assembly_update(&p, &lib, "Road").unwrap();
    assert_eq!(recorded.applied.corridors, vec!["CRoad"]);
    let marked = corridor_state::out_of_date(&p.dir);
    assert_eq!(marked.len(), 1);
    assert_eq!(marked[0].name, "CRoad");
    assert_eq!(marked[0].out_of_date.as_deref(), Some("Assembly 'Road' was updated from the library"));
    assert!(!marked[0].rebuild_after_save, "the setting is kept");
    // The save: finished, named, with the copy and its subassembly in it.
    assert!(history::finished(&p, &recorded.save.id));
    assert_eq!(recorded.save.label, "Update assembly Road");
    assert!(recorded.save.alignments.is_empty());
    let files: Vec<&str> = recorded.save.files.iter().map(|f| f.path.as_str()).collect();
    assert!(files.iter().any(|f| f.ends_with("assemblies/Road.json")), "{files:?}");
    assert!(files.iter().any(|f| f.ends_with("subassemblies/Lane.json")), "{files:?}");
    assert_eq!(history::saves(&p).len(), 1);

    // A refused update (no such copy) writes no mark and still leaves a
    // finished entry, as every save does.
    let err = history::apply_assembly_update(&p, &lib, "Nope").unwrap_err();
    assert!(err.contains("no assembly named 'Nope'"), "{err}");
    assert_eq!(corridor_state::out_of_date(&p.dir).len(), 1);
}

#[test]
fn library_with_lane_and_lane_in_one_plan_is_refused() {
    let (_r, p, lib) = setup("pa_two_case");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("lane", 3.0)]);
    let e = p.save_assembly_copy(&lib, "Road").unwrap_err().0;
    assert!(e.contains("'Lane' and 'lane'") && e.contains("only in case"), "{e}");
    assert!(p.assembly_copies().is_empty() && p.subassembly_copies().is_empty());
    // A piece spelt 'LANE' when both files exist is ambiguous.
    write_lib(&lib, "Street", &[("Lane", 3.5), ("lane", 3.0)]);
    let mut f = AssemblyFile::load(&lib.join("assemblies").join("Street.json")).unwrap();
    f.pieces = vec![piece("LANE")];
    f.save(&lib.join("assemblies").join("Street.json")).unwrap();
    assert!(p.save_assembly_copy(&lib, "Street").unwrap_err().0.contains("rename one"));
    assert!(p.subassembly_copies().is_empty());
}

#[test]
fn unreadable_library_file_leaves_the_copy_untouched() {
    let (_r, p, lib) = setup("pa_bad");
    write_lib(&lib, "Road", &[("Lane", 3.5), ("Curb", 0.15)]);
    p.save_assembly_copy(&lib, "Road").unwrap();
    let copy = |n: &str| std::fs::read(p.dir.join("composer").join("subassemblies").join(format!("{n}.json")));
    let before = (copy("Lane").unwrap(), copy("Curb").unwrap());
    // Curb gets an unknown field; Lane changes validly.
    let curb = lib.join("Curb.json");
    let text = std::fs::read_to_string(&curb).unwrap();
    std::fs::write(&curb, text.replacen("\"name\"", "\"note\": \"x\",\n  \"name\"", 1)).unwrap();
    sub("Lane", 4.0).save(&lib.join("Lane.json")).unwrap();
    for result in [p.update_assembly_copy(&lib, "Road"), p.save_assembly_copy(&lib, "Road")] {
        let e = result.unwrap_err().to_string();
        assert!(e.contains("Curb") && e.contains("nothing was copied"), "{e}");
    }
    assert_eq!((copy("Lane").unwrap(), copy("Curb").unwrap()), before);
    p.load_assembly_copy("Road").unwrap();
}

#[test]
fn save_and_update_merge_the_library_codes_into_the_project() {
    use civil_engine::subassembly::{PCode, PCodeLibrary};
    let (_r, p, lib) = setup("pa_codes");
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    // No library codes: the project resolves with the starter codes.
    p.save_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(p.project_codes().unwrap(), PCodeLibrary::default());
    assert!(p.resolve_assembly_copy("Road").is_ok());

    let mut codes = PCodeLibrary::default();
    codes.add_point(PCode { name: "ETW".into(), side: false }).unwrap();
    codes.points.iter_mut().find(|c| c.name == "EOP").unwrap().side = false;
    codes.add_link("Pave").unwrap();
    codes.save(&PCodeLibrary::path(&lib)).unwrap();
    // A project-only code survives the merge.
    let mut mine = PCodeLibrary::default();
    mine.add_point(PCode { name: "MINE".into(), side: true }).unwrap();
    mine.save(&p.dir.join("composer").join("codes.json")).unwrap();
    p.update_assembly_copy(&lib, "Road").unwrap();
    let got = p.project_codes().unwrap();
    assert!(!got.find_point("ETW").unwrap().side);
    assert!(!got.find_point("EOP").unwrap().side, "the library wins");
    assert!(got.find_point("MINE").unwrap().side, "project-only code kept");
    assert!(got.find_link("Pave").is_some());
}

/// F3.4: a shape's colour changed in the library is an edit: the copy shows
/// as newer, Update brings the colour in and marks the corridor, so the
/// rebuild redraws its hatches in that colour.
#[test]
fn a_shape_colour_change_is_an_update_that_marks_the_corridor() {
    use civil_engine::corridor::ShapeLook;
    use civil_engine::subassembly::ShapeTemplate;
    let (_r, p, lib) = setup("pa_look");
    let shaped = |look: Option<ShapeLook>| {
        let mut s = sub("Lane", 3.5);
        s.points.push(civil_engine::subassembly::PointTemplate { name: "Deep".into(), ..s.points[0].clone() });
        let mut pts: Vec<String> = s.points.iter().map(|p| p.name.clone()).collect();
        pts.insert(0, civil_engine::corridor::ORIGIN.into());
        s.shapes.push(ShapeTemplate { rme: Vec::new(), name: "Pave".into(), code: None, points: pts, look });
        s
    };
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    shaped(None).save(&lib.join("Lane.json")).unwrap();
    p.save_assembly_copy(&lib, "Road").unwrap();
    let path = p.dir.join("corridor").join("C1.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(&corridor("C1", "Road")).unwrap()).unwrap();
    shaped(Some(ShapeLook { color: 30, pattern: Some("GRAVEL".into()) })).save(&lib.join("Lane.json")).unwrap();
    let st = p.assembly_copy_status(&lib);
    assert_eq!(st.iter().find(|s| s.name == "Lane").unwrap().state, CopyState::Newer);
    let report = p.update_assembly_copy(&lib, "Road").unwrap();
    assert_eq!(report.corridors, vec!["C1"]);
    let (_, subs) = p.load_assembly_copy("Road").unwrap();
    assert_eq!(subs[0].shapes[0].look.as_ref().map(|l| l.color), Some(30));
    assert!(civil_engine::corridor_state::read(&p.dir, "C1").out_of_date.is_some());
}

/// F5: an RME code typed on a shape in the library is an edit like a
/// colour: the copy shows as newer, Update brings the code into the
/// project and marks the corridor, and the assembly the corridor places
/// carries it (so the rebuild measures the shape).
#[test]
fn an_rme_code_reaches_the_project_copy_and_the_corridors_assembly() {
    use civil_engine::corridor::RmeKind;
    use civil_engine::subassembly::ShapeTemplate;
    let (_r, p, lib) = setup("pa_rme");
    let shaped = |rme: &[&str]| {
        let mut s = sub("Lane", 3.5);
        s.points.push(civil_engine::subassembly::PointTemplate { name: "Deep".into(), ..s.points[0].clone() });
        let mut pts: Vec<String> = s.points.iter().map(|p| p.name.clone()).collect();
        pts.insert(0, civil_engine::corridor::ORIGIN.into());
        s.shapes.push(ShapeTemplate { rme: rme.iter().map(|c| (*c).to_owned()).collect(), name: "Pave".into(), code: None, points: pts, look: None });
        s
    };
    write_lib(&lib, "Road", &[("Lane", 3.5)]);
    shaped(&[]).save(&lib.join("Lane.json")).unwrap();
    p.save_assembly_copy(&lib, "Road").unwrap();
    let path = p.dir.join("corridor").join("C1.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string(&corridor("C1", "Road")).unwrap()).unwrap();
    assert!(p.resolve_assembly_copy("Road").unwrap().0.components.iter().all(|c| c.rme.is_empty()));
    shaped(&["CON-19", "SUB-2"]).save(&lib.join("Lane.json")).unwrap();
    assert_eq!(p.assembly_copy_status(&lib).iter().find(|s| s.name == "Lane").unwrap().state, CopyState::Newer);
    assert_eq!(p.update_assembly_copy(&lib, "Road").unwrap().corridors, vec!["C1"]);
    let (_, subs) = p.load_assembly_copy("Road").unwrap();
    assert_eq!(subs[0].shapes[0].rme, ["CON-19", "SUB-2"]);
    assert!(civil_engine::corridor_state::read(&p.dir, "C1").out_of_date.is_some());
    let (asm, _) = p.resolve_assembly_copy("Road").unwrap();
    let tag = &asm.components[0].rme[0];
    assert_eq!((tag.kind, tag.name.as_str(), tag.codes.as_slice()), (RmeKind::Shape, "Pave", &["CON-19".to_owned(), "SUB-2".to_owned()][..]));
}
