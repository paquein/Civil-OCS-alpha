// SPDX-License-Identifier: GPL-3.0-or-later
//! A first corridor ties into the ground out of the box (workflow review
//! F1, F6, B3): the starter Basic Road assembly from the library, the
//! Corridor dialog's defaults, and the warning for a daylight surface no
//! piece uses.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use super::corridor::{library_folder, CorridorDialog};
use ocs_plugin_api::dialog::{DialogControl, DialogValue};
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

struct TestHost {
    doc: Document,
    infos: Vec<String>,
    errors: Vec<String>,
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn document(&self) -> &Document {
        &self.doc
    }
    fn document_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn add_entity(&mut self, entity: EntityType) -> Handle {
        self.doc.add_entity(entity).expect("add entity")
    }
    fn add_layer(&mut self, _config: LayerConfig) -> Option<Handle> {
        None
    }
    fn bump_geometry(&mut self) {}
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        crate::fake_xdata::read_on_entity(&self.doc, handle, app_name)
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        crate::fake_xdata::write_on_entity(&mut self.doc, handle, record)
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        crate::fake_xdata::remove_on_entity(&mut self.doc, handle, app_name)
    }
    fn push_undo(&mut self, _label: &str) {}
    fn set_dirty(&mut self) {}
    fn push_info(&mut self, msg: &str) {
        self.infos.push(msg.into());
    }
    fn push_output(&mut self, msg: &str) {
        self.infos.push(msg.into());
    }
    fn push_error(&mut self, msg: &str) {
        self.errors.push(msg.into());
    }
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
    fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
        None
    }
    fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn ensure_plugin_state_any(
        &mut self,
        _plugin_id: &'static str,
        _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
    ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
        Box::new(CadDocumentReader(&self.doc))
    }
}

fn host() -> TestHost {
    TestHost { doc: Document::new(), infos: Vec::new(), errors: Vec::new() }
}

/// Run `f` with `p` as the current project, in a config folder of its own.
fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-basic-road");
    let old = std::env::var_os("XDG_CONFIG_HOME");
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    Settings { projects_root: p.dir.parent().expect("a project under a root").to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();
    let out = f();
    match old {
        Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    out
}

/// A flat TIN at `z` over the whole alignment and 100 m each side.
fn flat(name: &str, z: f64, definition: Definition) -> SurfaceData {
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (220.0, -100.0), (220.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// "Main Road", 200 m north; ground "EG" flat at 0 m and its surface
/// profile "EG"; the design profile "FG" from 2 m up (fill) to 2 m down
/// (cut); a second surface "Other" and a corridor surface "Main Top".
/// No composer copies: the assemblies come from the library.
fn project(tag: &str) -> Project {
    let p = project_without_ground_profile(tag);
    p.save_profile(&ProfileData {
        name: "EG".into(),
        alignment: "Main Road".into(),
        source: Source::Surface { surface: "EG".into(), offset: 0.0 },
        pvis: vec![Pvi::new(0.0, 0.0), Pvi::new(200.0, 0.0)],
        ..Default::default()
    })
    .unwrap();
    p
}

fn project_without_ground_profile(tag: &str) -> Project {
    let p = crate::project::tests::temp_project(tag);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main Road".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 2.0), Pvi::new(200.0, -2.0)], ..Default::default() }).unwrap();
    p.save_surface(&flat("EG", 0.0, Definition::Tin)).unwrap();
    // Sorted before EG, so a default by position would pick it.
    p.save_surface(&flat("Another", 5.0, Definition::Tin)).unwrap();
    p.save_surface(&flat("Main Top", 1.0, Definition::Corridor { corridor: "Main".into(), code: None, boundary: None, overhang: None })).unwrap();
    p
}

/// The library folder tests use: not there, so only the starters.
fn no_library() -> std::path::PathBuf {
    library_folder()
}

#[test]
fn basic_road_builds_a_corridor_whose_edges_meet_eg() {
    let p = project("basic-road-builds");
    let mut h = host();
    with_config(&p, || super::corridor(&mut h, "PROFILE=FG ASSEMBLY=Basic_Road SURF=EG NAME=Main Main Road"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    // Copied in from the starter library, then built.
    assert_eq!(p.core().assembly_copies(), ["Basic Road"]);
    assert_eq!(p.core().subassembly_copies(), ["Daylight", "Lane", "Shoulder"]);
    assert!(h.infos.iter().any(|m| m.contains("Assembly 'Basic Road' copied from the starter library")), "{:?}", h.infos);
    assert!(!h.infos.iter().any(|m| m.contains("not used")), "{:?}", h.infos);
    let c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    assert_eq!((c.assembly.as_str(), c.surface.as_deref()), ("Basic Road", Some("EG")));
    let built = rebuild_corridor(&p, &c).unwrap();
    assert!(built.sections.len() > 10);
    let (mut fill, mut cut) = (0, 0);
    for s in &built.sections {
        for side in ["L", "R"] {
            let (x, y) = s.placed.get(&format!("Daylight_{side}")).unwrap_or_else(|| panic!("no daylight at {}", s.station));
            // The edge is on EG (0 m), outside the 5 m of lane and shoulder.
            assert!((s.grade + y).abs() < 1e-6, "{} {side}: edge at {}", s.station, s.grade + y);
            let (sx, sy) = s.placed.get(&format!("ShoulderEdge_{side}")).unwrap();
            assert!((sx.abs() - 5.0).abs() < 1e-9 && x.abs() >= sx.abs() - 1e-9, "{} {side}: {x} {sx}", s.station);
            // 3:1 down in fill, 2:1 up in cut, from the shoulder edge.
            let (run, rise) = (x.abs() - sx.abs(), y - sy);
            if rise < -1e-6 {
                fill += 1;
                assert!((run / -rise - 3.0).abs() < 1e-6, "{} {side}: fill {run}/{rise}", s.station);
            } else if rise > 1e-6 {
                cut += 1;
                assert!((run / rise - 2.0).abs() < 1e-6, "{} {side}: cut {run}/{rise}", s.station);
            }
        }
    }
    assert!(fill > 0 && cut > 0, "fill {fill}, cut {cut}");
}

#[test]
fn a_daylight_surface_no_piece_uses_is_said_on_the_build() {
    let p = project("basic-road-b3");
    p.core().copy_library_assembly(&no_library(), "Sample").unwrap();
    let mut h = host();
    with_config(&p, || super::corridor(&mut h, "PROFILE=FG ASSEMBLY=Sample SURF=EG NAME=S Main Road"));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let want = "Daylight surface 'EG' not used: assembly 'Sample' has no daylight piece.";
    assert!(h.infos.iter().any(|m| m.contains(want)), "{:?}", h.infos);
    // A rebuild says it again; no surface, nothing said.
    let mut h = host();
    with_config(&p, || super::corridor(&mut h, "*"));
    assert!(h.infos.iter().any(|m| m.contains(want)), "{:?}", h.infos);
    let mut h = host();
    with_config(&p, || super::corridor(&mut h, "SURF=- NAME=S Main Road"));
    assert!(!h.infos.iter().any(|m| m.contains("not used")), "{:?}", h.infos);
}

#[test]
fn the_typed_form_refuses_the_corridors_own_surface() {
    let p = project("basic-road-own-surface");
    let mut h = host();
    with_config(&p, || super::corridor(&mut h, "PROFILE=FG ASSEMBLY=Basic_Road SURF=Main_Top NAME=Main Main Road"));
    let e = h.errors.last().expect("refused");
    assert!(e.contains("'Main Top' is built from corridor 'Main' itself"), "{e}");
    assert!(p.corridors().is_empty(), "nothing was saved");
}

fn choices(def: &ocs_plugin_api::dialog::DialogDef) -> Vec<(Vec<String>, usize)> {
    def.rows
        .iter()
        .flat_map(|r| r.controls.iter())
        .filter_map(|c| match c {
            DialogControl::Choice { options, default_index, .. } => Some((options.clone(), *default_index)),
            _ => None,
        })
        .collect()
}

fn infos(def: &ocs_plugin_api::dialog::DialogDef) -> String {
    def.rows
        .iter()
        .flat_map(|r| r.controls.iter())
        .filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn submit(d: &mut CorridorDialog, assembly: usize, surface: usize) -> CommandStep {
    let mut v = std::collections::HashMap::new();
    for (id, i) in [("alignment", 0), ("assembly", assembly), ("surface", surface)] {
        v.insert(id.to_string(), DialogValue::Choice { index: i, text: String::new() });
    }
    for (id, x) in [("freq", "10"), ("from", ""), ("to", ""), ("name", "")] {
        v.insert(id.to_string(), DialogValue::Text(x.into()));
    }
    d.on_dialog_response(ocs_plugin_api::dialog::DialogResponse::Submitted(v))
}

#[test]
fn the_dialog_offers_the_library_and_defaults_to_the_ground_profiles_surface() {
    let p = project("basic-road-dialog");
    let mut d = CorridorDialog::from_project_with(&p, &no_library()).expect("the starters are always offered");
    let def = d.modal_dialog().unwrap();
    let c = choices(&def);
    // The starters, marked; Basic Road (the one that daylights) picked.
    assert_eq!(c[1], (vec!["Basic Road (library)".to_string(), "Sample (library, no daylight)".to_string()], 0));
    // The ground profile's surface, not the first listed; never the
    // corridor's own surface.
    assert_eq!(c[2], (vec!["(none)".to_string(), "Another".to_string(), "EG".to_string()], 2));
    let text = infos(&def);
    // Batch 9: one help line; what an assembly is, is said in its row.
    assert!(text.contains("Builds the road along the alignment") && !text.contains("copied into the project") && !text.contains("No daylight piece"), "{text}");
    match submit(&mut d, 0, 2) {
        CommandStep::Dispatch(line) => assert_eq!(line, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Basic_Road SURF=EG Main Road"),
        _ => panic!("not dispatched"),
    }
    // The dialog itself writes nothing.
    assert!(p.core().assembly_copies().is_empty());
}

#[test]
fn the_dialog_warns_for_an_assembly_without_daylight() {
    let p = project("basic-road-dialog-b3");
    p.core().copy_library_assembly(&no_library(), "Sample").unwrap();
    let mut d = CorridorDialog::from_project_with(&p, &no_library()).unwrap();
    let c = choices(&d.modal_dialog().unwrap());
    // The project's Sample first, then the library's Basic Road, picked
    // because a daylight surface is.
    assert_eq!(c[1], (vec!["Sample (no daylight)".to_string(), "Basic Road (library)".to_string()], 1));
    // Sample with EG builds (a warning is no refusal); when the dialog
    // reopens on another error it says so for the values chosen.
    let mut v = std::collections::HashMap::new();
    for (id, i) in [("alignment", 0), ("assembly", 0), ("surface", 2)] {
        v.insert(id.to_string(), DialogValue::Choice { index: i, text: String::new() });
    }
    for (id, x) in [("freq", "0"), ("from", ""), ("to", ""), ("name", "")] {
        v.insert(id.to_string(), DialogValue::Text(x.into()));
    }
    assert!(matches!(d.on_dialog_response(ocs_plugin_api::dialog::DialogResponse::Submitted(v)), CommandStep::NeedPoint));
    let text = infos(&d.modal_dialog().unwrap());
    assert!(text.contains("Daylight surface 'EG' not used: assembly 'Sample' has no daylight piece."), "{text}");
    // Without a ground profile and with several surfaces: none, and then
    // the project's first assembly.
    let q = project_without_ground_profile("basic-road-dialog-none");
    q.core().copy_library_assembly(&no_library(), "Sample").unwrap();
    let mut d = CorridorDialog::from_project_with(&q, &no_library()).unwrap();
    let c = choices(&d.modal_dialog().unwrap());
    assert_eq!((c[1].1, c[2].1), (0, 0));
    match submit(&mut d, 0, 0) {
        CommandStep::Dispatch(line) => assert_eq!(line, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Sample Main Road"),
        _ => panic!("not dispatched"),
    }
}

/// A project made before the starters: its Sample copy, its corridor and
/// its library folder are read as they are, and nothing in them changes
/// when the dialog lists the library or the corridor is rebuilt.
#[test]
fn old_project_files_load_unchanged() {
    let p = project("basic-road-old-files");
    let composer = p.dir.join("composer");
    // Files as the composer wrote them before Shoulder and Daylight.
    std::fs::create_dir_all(composer.join("assemblies")).unwrap();
    std::fs::create_dir_all(composer.join("subassemblies")).unwrap();
    std::fs::write(composer.join("assemblies").join("Sample.json"), serde_json::to_string_pretty(&civil_engine::starter::sample()).unwrap()).unwrap();
    for sub in [civil_engine::starter::lane(), civil_engine::starter::curb()] {
        std::fs::write(composer.join("subassemblies").join(format!("{}.json", sub.name)), serde_json::to_string_pretty(&sub).unwrap()).unwrap();
    }
    let corridor = r#"{"name":"Old","alignment":"Main Road","profile":"FG","assembly":"Sample","surface":"EG","frequency":20.0}"#;
    std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
    std::fs::write(p.dir.join("corridor").join("Old.json"), corridor).unwrap();
    // An old library: Lane, Curb and Sample only.
    let lib = civil_engine::test_support::TempDir::new("basic-road-old-library");
    std::fs::create_dir_all(lib.join("assemblies")).unwrap();
    std::fs::write(lib.join("assemblies").join("Sample.json"), serde_json::to_string_pretty(&civil_engine::starter::sample()).unwrap()).unwrap();
    for sub in [civil_engine::starter::lane(), civil_engine::starter::curb()] {
        std::fs::write(lib.join(format!("{}.json", sub.name)), serde_json::to_string_pretty(&sub).unwrap()).unwrap();
    }
    let snapshot = |dir: &std::path::Path| {
        let mut v: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    v.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        v.sort();
        v
    };
    let before = (snapshot(&composer), snapshot(lib.path()), std::fs::read(p.dir.join("corridor").join("Old.json")).unwrap());
    let c = p.corridors().into_iter().find(|c| c.name == "Old").expect("the old corridor loads");
    assert_eq!((c.assembly.as_str(), c.surface.as_deref(), c.frequency), ("Sample", Some("EG"), 20.0));
    let d = CorridorDialog::from_project_with(&p, lib.path()).unwrap();
    // The old library still offers Basic Road, from the starters.
    assert_eq!(choices(&d.modal_dialog().unwrap())[1].0, ["Sample (no daylight)", "Basic Road (library)"]);
    let built = rebuild_corridor(&p, &c).unwrap();
    assert!(built.lines.iter().any(|l| l.contains("Daylight surface 'EG' not used: assembly 'Sample'")), "{:?}", built.lines);
    let after = (snapshot(&composer), snapshot(lib.path()), std::fs::read(p.dir.join("corridor").join("Old.json")).unwrap());
    assert!(before == after, "an old file changed");
}

#[test]
fn a_library_assembly_is_copied_from_the_folder_when_it_has_one() {
    let p = project("basic-road-from-folder");
    let lib = civil_engine::test_support::TempDir::new("basic-road-folder-library");
    for (path, text) in civil_engine::starter::files().unwrap() {
        let to = lib.join(&path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&to, text).unwrap();
    }
    // The user widened the library's shoulder: the copy is theirs.
    let mut shoulder = civil_engine::starter::shoulder();
    shoulder.parameters[0].value = civil_engine::subassembly::ParameterValue::Number(2.5);
    std::fs::write(lib.join("Shoulder.json"), serde_json::to_string_pretty(&shoulder).unwrap()).unwrap();
    let (name, lines) = p.core().copy_library_assembly(lib.path(), "basic road").unwrap();
    assert_eq!(name, "Basic Road");
    assert!(lines.iter().any(|l| l.contains("copied from the library")), "{lines:?}");
    let (_, subs) = p.core().load_assembly_copy("Basic Road").unwrap();
    let s = subs.iter().find(|s| s.name == "Shoulder").unwrap();
    assert_eq!(s.parameters[0].value.as_number(), Some(2.5));
}
