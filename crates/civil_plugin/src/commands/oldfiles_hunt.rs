// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 43 (#2315): project files written by earlier builds.
//!
//! The project folder is the source of truth (Land Desktop style), so a file
//! written by any earlier build must still load: `docs/oldfiles-hunt.md` has
//! one row per format change and a fixture test here per old shape. Each
//! check parses an old-format file, writes it back through the same writer
//! the commands use, reads that again and compares: no field may be lost on
//! the way, and a second save must not differ.
//!
//! [`the_real_projects_load_every_object`] is ignored by default (it needs
//! the user's `~/CivilProjects`): it copies Cad_Test and FP_CEPA to a temp
//! folder and loads every file, never the originals. Run it with
//! `cargo test -p civil_plugin --lib -- --ignored oldfiles`.

use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};

use civil_engine::alignment::AlignmentData;
use civil_engine::corridor::{Assembly, CorridorData};
use civil_engine::history::SaveManifest;
use civil_engine::points::PointStore;
use civil_engine::profile::ProfileData;
use civil_engine::subassembly::{AssemblyFile, PCodeLibrary, Subassembly};
use civil_engine::surface::SurfaceData;

/// The JSON at `path` parsed as `T`; the error names the file and the reason.
fn load<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn check<T: DeserializeOwned>(failures: &mut Vec<String>, what: &str, path: &Path) {
    if let Err(e) = load::<T>(path) {
        failures.push(format!("{what}: {e}"));
    }
}

/// Every file under `dir` with the extension `ext` (recursively), sorted.
fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = vec![dir.to_path_buf()];
    while let Some(d) = seen.pop() {
        for entry in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                seen.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some(ext) {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// A directory tree copied to `to`.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let dest = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &dest);
        } else {
            std::fs::copy(&path, &dest).unwrap();
        }
    }
}

/// One project folder's files, loaded by the type each folder holds. Every
/// failure is collected with its path; the project itself is never touched.
fn audit_project(root: &Path) -> Vec<String> {
    let mut failures = Vec::new();

    // project.json: the fields Project::create has always written.
    let project = root.join("project.json");
    match std::fs::read_to_string(&project) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(v) if v.get("name").and_then(|n| n.as_str()).is_none() => failures.push(format!("{}: no name", project.display())),
            Ok(_) => {}
            Err(e) => failures.push(format!("{}: {e}", project.display())),
        },
        Err(_) => failures.push(format!("{}: unreadable", project.display())),
    }

    for path in files(&root.join("align"), "json") {
        match load::<AlignmentData>(&path) {
            Ok(d) => {
                if let Err(e) = civil_engine::alignment::Alignment::new(&d) {
                    failures.push(format!("alignment build: {}: {e}", path.display()));
                }
            }
            Err(e) => failures.push(format!("alignment: {e}")),
        }
    }
    for path in files(&root.join("profile"), "json") {
        match load::<ProfileData>(&path) {
            Ok(d) => {
                if let Err(e) = d.profile() {
                    failures.push(format!("profile build: {}: {e}", path.display()));
                }
            }
            Err(e) => failures.push(format!("profile: {e}")),
        }
    }
    let surface = root.join("surface");
    for path in files(&surface, "json") {
        if path.parent() == Some(surface.as_path()) {
            check::<SurfaceData>(&mut failures, "surface", &path);
        }
    }
    for path in files(&surface.join("labels"), "json") {
        check::<Vec<civil_engine::surface::SurfaceLabel>>(&mut failures, "surface labels", &path);
    }
    for path in files(&root.join("assembly"), "json") {
        check::<Assembly>(&mut failures, "assembly", &path);
    }
    for path in files(&root.join("corridor"), "json") {
        check::<CorridorData>(&mut failures, "corridor", &path);
    }
    let points = root.join("points.json");
    if points.is_file() {
        check::<PointStore>(&mut failures, "points", &points);
    }
    let desckeys = root.join("desckeys.json");
    if desckeys.is_file() {
        check::<Vec<civil_engine::points::DescKey>>(&mut failures, "description keys", &desckeys);
    }
    let history = root.join("history");
    for path in files(&history, "json") {
        if path.file_name().and_then(|n| n.to_str()) == Some("manifest.json") {
            check::<SaveManifest>(&mut failures, "history save", &path);
        }
    }
    // The copies a history save keeps of the files it changes.
    let saved = history.join("files");
    for path in files(&saved, "json") {
        let rel = path.strip_prefix(&saved).unwrap();
        let first = rel.components().next().and_then(|c| c.as_os_str().to_str()).unwrap_or("");
        match first {
            "align" => check::<AlignmentData>(&mut failures, "history copy", &path),
            "profile" => check::<ProfileData>(&mut failures, "history copy", &path),
            "surface" => check::<SurfaceData>(&mut failures, "history copy", &path),
            "corridor" => check::<CorridorData>(&mut failures, "history copy", &path),
            "assembly" => check::<Assembly>(&mut failures, "history copy", &path),
            _ => {}
        }
    }
    let profileviews = root.join("profileviews.json");
    if profileviews.is_file() {
        check::<Vec<crate::pview::ProfileView>>(&mut failures, "profile views", &profileviews);
    }
    let sectionviews = root.join("sectionviews.json");
    if sectionviews.is_file() {
        check::<Vec<crate::sview::SectionViews>>(&mut failures, "section views", &sectionviews);
    }
    let label_set = root.join("labels.json");
    if label_set.is_file() {
        check::<crate::draw::LabelSet>(&mut failures, "label set", &label_set);
    }
    for path in files(&root.join("super"), "json") {
        check::<civil_engine::superelevation::SuperFile>(&mut failures, "superelevation", &path);
    }
    for path in files(&root.join("samplelines"), "json") {
        check::<civil_engine::section::SampleLines>(&mut failures, "sample lines", &path);
    }
    for path in files(&root.join("grading"), "json") {
        check::<crate::project::GradingData>(&mut failures, "grading", &path);
    }
    for path in files(&root.join("composer").join("subassemblies"), "json") {
        check::<Subassembly>(&mut failures, "subassembly copy", &path);
    }
    for path in files(&root.join("composer").join("assemblies"), "json") {
        check::<AssemblyFile>(&mut failures, "assembly copy", &path);
    }
    let codes = root.join("composer").join("codes.json");
    if codes.is_file() {
        check::<PCodeLibrary>(&mut failures, "P-code library", &codes);
    }
    failures
}

/// The user's two real projects, written by builds from 2026-10-31 on.
#[test]
#[ignore = "needs the user's ~/CivilProjects; copies them to a temp folder"]
fn the_real_projects_load_every_object() {
    let projects = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join("CivilProjects");
    let mut failures = Vec::new();
    let mut loaded = 0;
    for name in ["Cad_Test", "FP_CEPA"] {
        let from = projects.join(name);
        if !from.is_dir() {
            eprintln!("{}: not there, skipped", from.display());
            continue;
        }
        let tmp = civil_engine::test_support::TempDir::new(&format!("oldfiles-{name}"));
        let copy = tmp.path().join(name);
        copy_tree(&from, &copy);
        let found = audit_project(&copy);
        let count = files(&copy, "json").len();
        eprintln!("{name}: {count} JSON files, {} failures", found.len());
        loaded += count;
        failures.extend(found);
    }
    assert!(loaded > 0, "no project files found under {}", projects.display());
    assert!(failures.is_empty(), "{} unreadable file(s):\n{}", failures.len(), failures.join("\n"));
}

// --- Fixtures from each earlier format ---
//
// One fixture per shape the writers had. The date and commit of each change
// are in docs/oldfiles-hunt.md; the fixture itself is the shape, so a field
// that stops reading fails here even after the history is long.

use civil_engine::project::Project as EngineProject;
use civil_engine::test_support::TempDir;

use crate::project::Project as PluginProject;

/// The first build's `project.json` and `settings.json` (`ba64c07`): the
/// project file never changed; settings without `current_project` did not
/// exist, so the field must default.
const FIRST_PROJECT: &str = r#"{"name":"Old Job","units":"metric"}"#;
const FIRST_SETTINGS: &str = r#"{"projects_root":"/home/user/CivilProjects"}"#;

#[test]
fn a_project_file_and_settings_from_the_first_build_load() {
    let tmp = TempDir::new("oldfiles-project");
    let dir = tmp.path().join("Old Job");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), FIRST_PROJECT).unwrap();
    let p = PluginProject::open(tmp.path(), "Old Job").expect("the first build's project.json opens");
    assert_eq!(p.name, "Old Job");
    let settings: crate::project::Settings = serde_json::from_str(FIRST_SETTINGS).expect("old settings load");
    assert_eq!(settings.current_project, None);
}

/// The first build's alignment (`ba64c07`): no `offsetOf`, `designSpeeds`
/// or `kind`, and a CoordGeom of lines and curves only.
const FIRST_ALIGNMENT: &str = r#"{
  "name": "Old Road",
  "desc": "written by the first build",
  "length": 139.26990816987242,
  "staStart": 100.0,
  "start": [0.0, 0.0],
  "StaEquation": [{"staBack": 0.0, "staAhead": 50.0, "staInternal": 100.0, "desc": "start"}],
  "CoordGeom": [
    {"Type": "Line", "name": "L1", "staStart": 0.0, "Start": [0.0, 0.0], "End": [100.0, 0.0], "length": 100.0, "dir": 1.5707963267948966},
    {"Type": "Curve", "rot": "ccw", "Start": [100.0, 0.0], "Center": [100.0, 25.0], "End": [125.0, 25.0], "PI": [117.67766952966369, 17.67766952966369], "length": 39.269908169872416}
  ]
}"#;

#[test]
fn an_alignment_from_the_first_build_loads_and_saves_without_losing_fields() {
    let old: AlignmentData = serde_json::from_str(FIRST_ALIGNMENT).expect("the first build's alignment loads");
    assert!(old.offset_of.is_none());
    assert!(old.design_speeds.is_empty());
    assert!(old.kind.is_none());
    let tmp = TempDir::new("oldfiles-align");
    let p = EngineProject::new("Old", tmp.path());
    p.save_alignment(&old).unwrap();
    let path = p.alignment_path("Old Road");
    let reread = p.alignment("Old Road").expect("the alignment saved by the first build is found");
    assert_eq!(reread, old, "every field of the old alignment comes back");
    // Old -> new -> save -> reload, and saving the reload changes nothing.
    let written = std::fs::read_to_string(&path).unwrap();
    p.save_alignment(&reread).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "a second save writes the same file");
}

/// The first build's profile (`49a14dd`): no `offsetOf` or `superimposedOf`
/// links, all three vertical curve kinds, a source offset and a gap.
const FIRST_PROFILE: &str = r#"{
  "name": "Old EG",
  "alignment": "Old Road",
  "desc": "sampled by the first build",
  "source": {"type": "Surface", "surface": "Old Ground", "offset": 2.5},
  "pvis": [
    {"station": 0.0, "elevation": 10.0},
    {"station": 50.0, "elevation": 12.0, "curve": {"type": "ParaCurve", "length": 20.0}},
    {"station": 100.0, "elevation": 11.0, "curve": {"type": "UnsymParaCurve", "lengthIn": 10.0, "lengthOut": 15.0}},
    {"station": 150.0, "elevation": 13.0, "curve": {"type": "CircCurve", "radius": 300.0}}
  ],
  "gaps": [[160.0, 170.0]]
}"#;

#[test]
fn a_profile_from_the_first_build_loads_and_saves_without_losing_fields() {
    let old: ProfileData = serde_json::from_str(FIRST_PROFILE).expect("the first build's profile loads");
    assert!(old.offset_of.is_none() && old.superimposed_of.is_none());
    let tmp = TempDir::new("oldfiles-profile");
    let p = PluginProject::create(tmp.path(), "Old").unwrap();
    p.save_profile(&old).unwrap();
    let reread = p.profiles("Old Road").into_iter().next().expect("the saved profile is found");
    assert_eq!(reread, old, "every field of the old profile comes back");
    let path = tmp.path().join("Old").join("profile").join("Old Road").join("Old EG.json");
    let written = std::fs::read_to_string(&path).unwrap();
    p.save_profile(&reread).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "a second save writes the same file");
}

/// The first build's surface (`d8f4186`): a `Points` definition with raw
/// breakline arrays, the six style fields of that time, and a TIN; no
/// `edits`, `boundaries` or `base`.
const FIRST_SURFACE: &str = r#"{
  "name": "Old Ground",
  "desc": "written by the first build",
  "definition": {
    "type": "Points",
    "groups": ["EP"],
    "breaklines": [[[0.0, 0.0, 10.0], [10.0, 0.0, 10.2]]],
    "maxLength": 50.0,
    "maxAngle": 170.0
  },
  "style": {"minorInterval": 1.0, "majorInterval": 5.0, "contours": true, "triangles": false, "boundary": true, "labels": true},
  "tin": {
    "vertices": [[0.0, 0.0, 10.0], [50.0, 0.0, 10.0], [0.0, 50.0, 11.0]],
    "triangles": [[0, 1, 2]]
  }
}"#;

#[test]
fn a_surface_from_the_first_build_loads_and_saves_without_losing_fields() {
    let old: SurfaceData = serde_json::from_str(FIRST_SURFACE).expect("the first build's surface loads");
    let civil_engine::surface::Definition::Points { breaklines, .. } = &old.definition else { panic!("not a Points surface") };
    assert!(breaklines.len() == 1, "the raw breakline array still reads");
    assert!(old.edits.is_empty() && old.boundaries.is_empty() && old.base.is_none());
    assert_eq!(old.style, civil_engine::surface::SurfaceStyle { minor_interval: 1.0, major_interval: 5.0, contours: true, triangles: false, boundary: true, labels: true, ..Default::default() });
    let tmp = TempDir::new("oldfiles-surface");
    let p = PluginProject::create(tmp.path(), "Old").unwrap();
    p.save_surface(&old).unwrap();
    let reread = p.surfaces().into_iter().next().expect("the saved surface is found");
    assert_eq!(reread, old, "every field of the old surface comes back");
    let path = tmp.path().join("Old").join("surface").join("Old Ground.json");
    let written = std::fs::read_to_string(&path).unwrap();
    p.save_surface(&reread).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "a second save writes the same file");
}

/// A surface from after boundaries, edits, analyses and typed breaklines
/// (October 31 – November 1): every one of those fields is set.
const MIDDLE_SURFACE: &str = r#"{
  "name": "Clipped",
  "definition": {
    "type": "Points",
    "groups": ["*"],
    "breaklines": [
      [[0.0, 0.0, 10.0], [10.0, 0.0, 10.2]],
      {"type": "Proximity", "points": [[0.0, 5.0, 0.0], [10.0, 5.0, 0.0]]}
    ],
    "contours": [{"points": [[0.0, 0.0, 10.0], [10.0, 10.0, 11.0]], "weed": [0.5, 10.0]}],
    "objects": [],
    "maxLength": 50.0,
    "maxAngle": 170.0
  },
  "style": {
    "minorInterval": 2.0, "majorInterval": 10.0, "contours": true, "triangles": true,
    "boundary": false, "labels": false, "bands": true, "contourColor": "range",
    "userContours": [7.5], "slopeArrows": true, "arrowLength": 3.0, "watersheds": true,
    "analysis": {"kind": "elevation", "ranges": 4, "breaks": [20.0, 30.0]},
    "legend": [100.0, 200.0]
  },
  "edits": [{"type": "Smooth", "iterations": 2, "lambda": 0.5}, {"type": "Raise", "dz": 1.5}],
  "boundaries": [{"name": "Site", "kind": "outer", "nonDestructive": true, "points": [[0.0, 0.0], [50.0, 0.0], [50.0, 50.0]]}],
  "tin": {
    "vertices": [[0.0, 0.0, 10.0], [50.0, 0.0, 10.0], [0.0, 50.0, 11.0]],
    "triangles": [[0, 1, 2]]
  }
}"#;

#[test]
fn a_surface_with_boundaries_edits_and_analysis_loads() {
    let old: SurfaceData = serde_json::from_str(MIDDLE_SURFACE).expect("the boundary-era surface loads");
    let tmp = TempDir::new("oldfiles-surface-mid");
    let p = PluginProject::create(tmp.path(), "Old").unwrap();
    p.save_surface(&old).unwrap();
    let reread = p.surfaces().into_iter().next().expect("the saved surface is found");
    assert_eq!(reread, old, "every field of the boundary-era surface comes back");
}

/// The first assembly command's file (`d50b4b0`, `assembly/<name>.json`):
/// a `corridor::Assembly` of components with points and links, before link
/// codes, marks, shapes or the composer's `AssemblyFile`.
const FIRST_ASSEMBLY: &str = r#"{
  "name": "First Road",
  "components": [{
    "name": "Road L",
    "side": "Left",
    "points": [
      {"name": "ETW_L", "rule": {"type": "DeltaXSlope", "dx": 3.5, "slope": -2.0}},
      {"name": "EPS_L", "from": "ETW_L", "rule": {"type": "DeltaXSlope", "dx": 1.5, "slope": -4.0}, "reverse": true}
    ],
    "links": [["ETW_L", "EPS_L"]]
  }]
}"#;

#[test]
fn an_assembly_from_the_first_assembly_command_loads() {
    let old: Assembly = serde_json::from_str(FIRST_ASSEMBLY).expect("the first assembly loads");
    let tmp = TempDir::new("oldfiles-assembly");
    let p = EngineProject::new("Old", tmp.path());
    std::fs::create_dir_all(tmp.path().join("assembly")).unwrap();
    std::fs::write(tmp.path().join("assembly").join("First Road.json"), FIRST_ASSEMBLY).unwrap();
    let all = p.assemblies();
    assert_eq!(all.len(), 1, "the old assembly is found");
    assert_eq!(all[0], old, "every field of the old assembly comes back");
    // The current shape writes back to the same value (the new lists are
    // empty, so nothing old is lost).
    let text = serde_json::to_string(&all[0]).unwrap();
    assert_eq!(serde_json::from_str::<Assembly>(&text).unwrap(), old);
}

/// The composer's assembly file (`eba9e8d`): version 1, pieces with an
/// attach point, values and mirror. `side` came later (`9a093b8`) and is
/// left out, so the fixture also proves a piece without one loads.
const FIRST_ASSEMBLY_FILE: &str = r#"{
  "version": 1,
  "name": "First Assembly",
  "pieces": [{
    "subassembly": "Lane",
    "attach": "ETW_L",
    "values": [{"name": "Width", "value": 3.5}],
    "mirror": true
  }]
}"#;

#[test]
fn an_assembly_file_from_the_composer_loads_and_saves() {
    let old: AssemblyFile = serde_json::from_str(FIRST_ASSEMBLY_FILE).expect("the first composer assembly loads");
    let tmp = TempDir::new("oldfiles-assembly-file");
    let path = tmp.path().join("assemblies").join("First Assembly.json");
    old.save(&path).expect("the old assembly file saves");
    let reread = AssemblyFile::load(&path).expect("the saved assembly file loads");
    assert_eq!(reread, old, "every field of the old assembly file comes back");
}

/// The composer's subassembly file, version 2 (`eba9e8d`): before the
/// optional `logic` block of version 3, with a numeric value.
const SECOND_SUBASSEMBLY: &str = r#"{
  "version": 2,
  "name": "Lane",
  "side": "Right",
  "parameters": [{"name": "Width", "value": 3.5}],
  "points": [{"name": "EOP", "rule": {"type": "DeltaXSlope", "dx": 3.5, "slope": -2.0}}],
  "links": [{"from": "Origin", "to": "EOP", "code": "TOP"}]
}"#;

/// The first subassembly format, version 1 (`48b6dff`): `links` were pairs
/// of names, not link objects. No build with a window or command wrote it
/// (the composer came after version 2), so it is refused by version, with
/// the version named, rather than by a parse error.
const FIRST_SUBASSEMBLY: &str = r#"{
  "version": 1,
  "name": "Lane",
  "side": "Right",
  "points": [{"name": "EOP", "rule": {"type": "DeltaXSlope", "dx": 3.5, "slope": -2.0}}],
  "links": [["Origin", "EOP"]]
}"#;

#[test]
fn a_subassembly_from_the_composer_version_two_loads_and_saves() {
    let old: Subassembly = serde_json::from_str(SECOND_SUBASSEMBLY).expect("the version 2 subassembly loads");
    let tmp = TempDir::new("oldfiles-subassembly");
    let path = tmp.path().join("Lane.json");
    old.save(&path).expect("the version 2 subassembly saves");
    let reread = Subassembly::load(&path).expect("the saved subassembly loads");
    assert_eq!(reread, old, "every field of the version 2 subassembly comes back");
    assert_eq!(reread.version, 2, "a file without logic stays version 2");
}

#[test]
fn a_version_one_subassembly_is_refused_with_its_version() {
    let tmp = TempDir::new("oldfiles-subassembly-v1");
    let path = tmp.path().join("Lane.json");
    std::fs::write(&path, FIRST_SUBASSEMBLY).unwrap();
    let e = Subassembly::load(&path).expect_err("the version 1 shape is not read");
    assert!(e.0.contains("version 1 is not supported"), "the reason names the version: {}", e.0);
}

/// The composer's P-code library (`9a093b8`): version 1, point codes, and
/// before links were part of the library no `links` at all, which load as
/// the starter `TOP` and `DATUM`.
const FIRST_CODES: &str = r#"{"version": 1, "points": [{"name": "ETW"}, {"name": "CL", "side": false}]}"#;

#[test]
fn a_p_code_library_from_the_composer_loads_and_saves() {
    let old: PCodeLibrary = serde_json::from_str(FIRST_CODES).expect("the first P-code library loads");
    assert_eq!(old.links, vec!["TOP".to_string(), "DATUM".to_string()], "the starter links fill in");
    assert!(old.points[0].side, "a code without `side` takes the assigned side");
    let tmp = TempDir::new("oldfiles-codes");
    let path = tmp.path().join("codes.json");
    old.save(&path).expect("the old library saves");
    let reread = PCodeLibrary::load(&path).expect("the saved library loads");
    assert_eq!(reread, old, "every field of the old library comes back");
}

/// The first build's corridor (`89d882f`): no targets, elevation targets,
/// regions or slot maps.
const FIRST_CORRIDOR: &str = r#"{
  "name": "Old Corr",
  "alignment": "Old Road",
  "profile": "Old EG",
  "assembly": "First Road",
  "surface": "Old Ground",
  "start": 0.0,
  "end": 100.0,
  "frequency": 10.0
}"#;

#[test]
fn a_corridor_from_the_first_build_loads_and_saves_without_losing_fields() {
    let old: CorridorData = serde_json::from_str(FIRST_CORRIDOR).expect("the first build's corridor loads");
    assert!(old.targets.is_empty() && old.elevation_targets.is_empty() && old.regions.is_empty());
    let tmp = TempDir::new("oldfiles-corridor");
    let p = PluginProject::create(tmp.path(), "Old").unwrap();
    p.save_corridor(&old).unwrap();
    let reread = p.corridors().into_iter().next().expect("the saved corridor is found");
    assert_eq!(reread, old, "every field of the old corridor comes back");
    let path = tmp.path().join("Old").join("corridor").join("Old Corr.json");
    let written = std::fs::read_to_string(&path).unwrap();
    p.save_corridor(&reread).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "a second save writes the same file");
}

/// The first build's `points.json` (`058c3a9`): points and fixed-number
/// groups only, no rules, styles, locks or next number.
const FIRST_POINTS: &str = r#"{
  "points": [
    {"number": 1, "name": "P1", "northing": 0.0, "easting": 0.0, "elevation": 10.0, "desc": "EP"},
    {"number": 2, "northing": 10.0, "easting": 0.0, "desc": "TREE"}
  ],
  "groups": [{"name": "EP", "points": [1]}]
}"#;

#[test]
fn a_points_file_from_the_first_build_loads_and_saves_without_losing_fields() {
    let old: PointStore = serde_json::from_str(FIRST_POINTS).expect("the first build's points load");
    assert!(old.locked.is_empty() && old.next_number.is_none());
    let tmp = TempDir::new("oldfiles-points");
    let p = PluginProject::create(tmp.path(), "Old").unwrap();
    p.save_points(&old).unwrap();
    let reread = p.points().expect("the saved points load");
    // Loading adds the built-in "All Points" group (WC3, #1244-era), which a
    // save then writes out; every stored point and group is otherwise kept.
    assert_eq!(reread.points, old.points);
    assert_eq!(&reread.groups[..old.groups.len()], &old.groups[..], "the old groups come back");
    assert_eq!(reread.groups.len(), old.groups.len() + 1, "the built-in All Points group is added");
    assert_eq!(reread.groups[old.groups.len()].name, "All Points");
    // Saving the reloaded store keeps it, and a second save writes the same
    // file: the built-in group is written once, not added again.
    p.save_points(&reread).unwrap();
    let path = tmp.path().join("Old").join("points.json");
    let written = std::fs::read_to_string(&path).unwrap();
    let again = p.points().unwrap();
    assert_eq!(again, reread);
    p.save_points(&again).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written, "a second save writes the same file");
}

/// The first version-history manifest (`f58e210`): the five fields of that
/// time, before deleted/renamed/view alignments, surfaces, corridors and
/// the `drawn` flag.
const FIRST_MANIFEST: &str = r#"{
  "id": "save-000000000000000018e48e7cc0e97e1d-000000",
  "time": "2026-11-02T23:04:51Z",
  "label": "Save",
  "alignments": ["Old Road"],
  "files": [{"path": "align/Old Road.json", "existed": true}]
}"#;

#[test]
fn a_history_manifest_from_the_first_version_history_loads() {
    let tmp = TempDir::new("oldfiles-history");
    let p = EngineProject::new("Old", tmp.path());
    let id = "save-000000000000000018e48e7cc0e97e1d-000000";
    let dir = tmp.path().join("history").join(id);
    std::fs::create_dir_all(dir.join("files")).unwrap();
    std::fs::write(dir.join("manifest.json"), FIRST_MANIFEST).unwrap();
    std::fs::write(dir.join("done"), "").unwrap();
    let saves = civil_engine::history::saves(&p);
    assert_eq!(saves.len(), 1, "the old manifest is listed");
    let save = &saves[0];
    assert_eq!(save.alignments, vec!["Old Road".to_string()]);
    assert!(save.deleted.is_empty() && save.renamed.is_empty());
    assert!(save.surfaces.is_empty() && save.corridors.is_empty());
    assert!(!save.drawn);
    // Its fields survive a write in the current shape.
    let text = serde_json::to_string(save).unwrap();
    assert_eq!(&serde_json::from_str::<SaveManifest>(&text).unwrap(), save);
}



