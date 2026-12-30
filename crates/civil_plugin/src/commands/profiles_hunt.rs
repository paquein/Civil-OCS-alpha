// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 12 (#1867): the profile commands at the command level. The typed
//! bodies (`RD_PROFILESURF`, `RD_PVI`, `RD_PVIINSERT`, `RD_PVIDELETE`,
//! `RD_PVIMOVE`, `RD_PVICURVE`, `RD_PROFRAISE`, `RD_PROFILEVIEW`,
//! `RD_PROFILEDRAW`, `RD_QUICKPROFILE`) run on a temporary project through a
//! fake host: nothing is drawn outside it and no window opens. The project
//! is written, then reopened from its files before each check, so everything
//! here goes through a save and a load.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::profile::{Profile, ProfileData, Pvi, Source, VCurve};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

// --- The fake host ---

/// The closest host these tests can build: a real `CadDocument`, `CIVIL`
/// XDATA records, layers and the command line.
pub(super) struct TestHost {
    pub(super) doc: Document,
    pub(super) layers: Vec<String>,
    pub(super) records: std::collections::HashMap<u64, ExtendedDataRecord>,
    pub(super) undo: Vec<String>,
    pub(super) infos: Vec<String>,
    pub(super) errors: Vec<String>,
    pub(super) interactive: usize,
    /// The commands a run started, for the dialog hunt (#2296) to ask for
    /// their dialog and answer it.
    pub(super) started: Vec<Box<dyn InteractiveCommand>>,
    /// The drawing's selection, as the host reports it.
    pub(super) selected: Vec<Handle>,
    /// The project the drawing's `CIVIL/PROJECT` link names, when a test
    /// gives it one (the host stores no other xrecord).
    pub(super) link: Option<String>,
    /// Answer `query_entities` (with no entities: the editor windows read
    /// the drawing's plain lines for their backdrop). Off, as a host
    /// without the control API.
    pub(super) lines: bool,
}

impl TestHost {
    pub(super) fn new() -> Self {
        Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), interactive: 0, started: Vec::new(), selected: Vec::new(), link: None, lines: false }
    }

    pub(super) fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }

    fn texts_on(&self, layer: &str) -> Vec<String> {
        self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
    }

    fn polylines_on(&self, layer: &str) -> Vec<Vec<[f64; 2]>> {
        self.on_layer(layer)
            .into_iter()
            .filter_map(|e| match e {
                EntityType::LwPolyline(p) => Some(p.vertices.iter().map(|v| [v.location.x, v.location.y]).collect()),
                _ => None,
            })
            .collect()
    }
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn read_xrecord(&self, path: &[&str], name: &str) -> Result<Vec<ocs_plugin_api::host::XRecordEntry>, String> {
        match &self.link {
            Some(project) if path == ["CIVIL"] && name == "PROJECT" => Ok(vec![ocs_plugin_api::host::XRecordEntry::new(1, ocs_plugin_api::host::XRecordValue::String(project.clone()))]),
            _ => Err("no such record".to_string()),
        }
    }
    fn document(&self) -> &Document {
        &self.doc
    }
    fn document_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn add_entity(&mut self, entity: EntityType) -> Handle {
        crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
    }
    fn add_layer(&mut self, config: LayerConfig) -> Option<Handle> {
        self.layers.push(config.name);
        None
    }
    fn bump_geometry(&mut self) {}
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
    }
    fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
        Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
    }
    fn push_undo(&mut self, label: &str) {
        self.undo.push(label.into());
    }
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
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.interactive += 1;
        self.started.push(command);
    }
    fn selection(&self) -> Vec<Handle> {
        self.selected.clone()
    }
    fn query_entities(&mut self, _query: &str) -> Result<ocs_plugin_api::host::EntityPage, String> {
        if self.lines {
            Ok(ocs_plugin_api::host::EntityPage { entities: Vec::new(), count: 0, next_offset: None })
        } else {
            Err("query_entities is not supported by this host".to_owned())
        }
    }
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

// --- Projects ---

/// Point the plugin's settings at `p` for the duration of `f`, then put
/// `$XDG_CONFIG_HOME` back. Serialised against the other tests that do
/// this, so the user's settings are never read or written.
pub(super) fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt12");
    let old = std::env::var_os("XDG_CONFIG_HOME");
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    Settings { projects_root: p.dir.parent().expect("a project under a root").to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();
    let out = f();
    match old {
        Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    // Remove the config folder now, not at thread end: loops call this
    // thousands of times per test, and a killed run used to leave them all.
    let _ = std::fs::remove_dir_all(config.path());
    out
}

/// As [`with_config`] with no project open: the settings name a projects
/// root (`root`) and no current project, as on a first start.
pub(super) fn with_no_project<T>(root: &std::path::Path, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-noproject");
    let old = std::env::var_os("XDG_CONFIG_HOME");
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    Settings { projects_root: root.to_path_buf(), current_project: None, select_object: false }.save().unwrap();
    let out = f();
    match old {
        Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    // Remove the config folder now, not at thread end: loops call this
    // thousands of times per test, and a killed run used to leave them all.
    let _ = std::fs::remove_dir_all(config.path());
    out
}

/// The project as a fresh open reads it back from its files.
pub(super) fn reloaded(p: &Project) -> Project {
    Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
}

/// A flat TIN at `z` over a rectangle wide enough for the profile tools.
pub(super) fn flat_surface(name: &str, z: f64) -> SurfaceData {
    let pts = [(-20.0, -200.0), (-20.0, 400.0), (400.0, -200.0), (400.0, 400.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A slope: z = `z0` + `grade` × northing over 0..400, easting -200..400.
fn slope_surface(name: &str, z0: f64, grade: f64) -> SurfaceData {
    let pts = [(0.0, -200.0), (0.0, 400.0), (400.0, -200.0), (400.0, 400.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), z0 + grade * n))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A project with a north-running alignment "Main Road" of `len` m (with an
/// optional station equation), and the flat surface "EG" at `z`.
pub(super) fn hunt_project(tag: &str, len: f64, equation: bool, z: f64) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("EG", z)).unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    }
    p.save_alignment(&data).unwrap();
    p
}

/// A design profile written to the project as the tests' hand cases use.
pub(super) fn save_design(p: &Project, name: &str, pvis: Vec<Pvi>) {
    p.save_profile(&ProfileData { name: name.into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis, ..Default::default() }).unwrap();
}

/// Every drawn entity's coordinates are finite (no NaN or infinity).
pub(super) fn assert_entities_finite(host: &TestHost) {
    for e in host.doc.entities() {
        match e {
            EntityType::Line(l) => {
                for v in [l.start, l.end] {
                    assert!(v.x.is_finite() && v.y.is_finite() && v.z.is_finite(), "line {v:?}");
                }
            }
            EntityType::LwPolyline(p) => {
                for v in &p.vertices {
                    assert!(v.location.x.is_finite() && v.location.y.is_finite(), "polyline {v:?}");
                }
            }
            EntityType::Text(t) => {
                assert!(t.insertion_point.x.is_finite() && t.insertion_point.y.is_finite(), "text {:?}", t.value);
                assert!(!t.value.contains("NaN") && !t.value.contains("inf"), "text {:?}", t.value);
            }
            _ => {}
        }
    }
}

/// The last error a command left contains `want` (the command wrapper
/// prefixes it with `Civil-OCS: `).
pub(super) fn assert_err(host: &TestHost, want: &str) {
    let e = host.errors.last().unwrap_or_else(|| panic!("no error, wanted {want:?}"));
    assert!(e.contains(want), "{e:?} does not contain {want:?}");
}

// --- RD_PROFILESURF ---

#[test]
fn profile_surf_saves_and_redraws_through_a_load() {
    let p = hunt_project("hunt12-ps", 100.0, false, 10.0);
    let mut host = TestHost::new();
    // A view first: the profile is drawn into it when it is made.
    with_config(&p, || super::profile_view(&mut host, "AT=100:200 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.on_layer(crate::pview::LAYER_PROF_EG).is_empty());

    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Profile View", "Ground Profile from Surface"]);
    let info = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
    assert!(info.contains("created profile 'EG' of 'Main Road' from surface 'EG'"), "{info}");
    assert!(info.contains("elevation 10.000 to 10.000"), "{info}");

    // Reopened from disk: a surface profile from EG with its PVIs.
    let p = reloaded(&p);
    let profiles = p.profiles("Main Road");
    assert_eq!(profiles.len(), 1);
    let prof = &profiles[0];
    assert_eq!((prof.name.as_str(), prof.alignment.as_str()), ("EG", "Main Road"));
    assert_eq!(prof.source, Source::Surface { surface: "EG".into(), offset: 0.0 });
    assert!(prof.gaps.is_empty());
    assert!(prof.pvis.len() >= 2);
    assert!(prof.pvis.windows(2).all(|w| w[1].station > w[0].station), "{:?}", prof.pvis);
    assert!(prof.pvis.iter().all(|q| (q.elevation - 10.0).abs() < 1e-9), "{:?}", prof.pvis);
    assert!((prof.pvis.first().unwrap().station - 0.0).abs() < 1e-9 && (prof.pvis.last().unwrap().station - 100.0).abs() < 1e-9);

    // Drawn: one EG polyline from (100, 210) to (200, 210): datum 9,
    // vexag 10, origin (100, 200), flat ground at 10.
    let eg = host.polylines_on(crate::pview::LAYER_PROF_EG);
    assert_eq!(eg.len(), 1, "{eg:?}");
    assert!((eg[0][0][0] - 100.0).abs() < 1e-6 && (eg[0][0][1] - 210.0).abs() < 1e-6, "{:?}", eg[0][0]);
    assert!((eg[0].last().unwrap()[0] - 200.0).abs() < 1e-6 && (eg[0].last().unwrap()[1] - 210.0).abs() < 1e-6, "{:?}", eg[0].last());
    assert!(eg[0].iter().all(|v| (v[1] - 210.0).abs() < 1e-6), "{eg:?}");
    assert_entities_finite(&host);

    // OFFSET makes a second profile, named for the side and offset.
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG OFFSET=5 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("created profile 'EG R5'"), "{:?}", host.infos.last());
    let p2 = reloaded(&p);
    let off = p2.profiles("Main Road").into_iter().find(|x| x.name == "EG R5").unwrap();
    assert_eq!(off.source, Source::Surface { surface: "EG".into(), offset: 5.0 });
    assert!(off.pvis.iter().all(|q| (q.elevation - 10.0).abs() < 1e-9));

    // The same name again replaces it, so no third profile.
    with_config(&p2, || super::profile_surf(&mut host, "SURF=EG OFFSET=5 NAME=EG_R5 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("updated profile 'EG R5'"), "{:?}", host.infos.last());
    assert_eq!(reloaded(&p2).profiles("Main Road").len(), 2);

    // A sloped surface: z = 100 + 5 % of northing, and the alignment runs
    // north, so the profile's elevation at station s is 100 + 0.05 s.
    let p3 = hunt_project("hunt12-ps3", 100.0, false, 10.0);
    p3.save_surface(&slope_surface("SLOPE", 100.0, 0.05)).unwrap();
    let mut host = TestHost::new();
    with_config(&p3, || super::profile_surf(&mut host, "SURF=SLOPE Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("elevation 100.000 to 105.000"), "{:?}", host.infos.last());
    let slope = reloaded(&p3).profiles("Main Road").into_iter().find(|x| x.name == "SLOPE").unwrap();
    assert!(slope.pvis.iter().all(|q| (q.elevation - (100.0 + 0.05 * q.station)).abs() < 1e-9), "{:?}", slope.pvis);
}

#[test]
fn profile_surf_refusals_name_what_is_missing() {
    let p = hunt_project("hunt12-psr", 100.0, false, 10.0);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_surf(&mut host, "SURF=Nope Main Road"));
    assert!(host.errors.last().unwrap().contains("No surface named 'Nope'"), "{:?}", host.errors);
    // An offset far off the surface's east edge: the alignment misses it.
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG OFFSET=1000 Main Road"));
    assert_err(&host, "The alignment does not cross the surface");
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG OFFSET=nan Main Road"));
    assert!(host.errors.last().unwrap().contains("OFFSET=nan: needs a number"), "{:?}", host.errors);
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG HGRID=5 Main Road"));
    assert!(host.errors.last().unwrap().contains("Unknown option 'HGRID'"), "{:?}", host.errors);
    assert!(reloaded(&p).profiles("Main Road").is_empty(), "a refusal writes nothing");

    // A project with no surfaces at all.
    let p2 = hunt_project("hunt12-psr2", 100.0, false, 10.0);
    std::fs::remove_file(p2.dir.join("surface/EG.json")).unwrap();
    let mut host = TestHost::new();
    with_config(&p2, || super::profile_surf(&mut host, "Main Road"));
    assert_err(&host, "Create a surface first: Survey & Ground › Surfaces › New Surface › Create Surface.");
}

// --- RD_PVI ---

/// Without NAME=, RD_PVI names the profile `<alignment> - FG n`, the first
/// number not used on that alignment (case ignored), so a bare run adds a
/// profile instead of replacing one; a typed NAME= is kept as is.
#[test]
fn pvi_without_a_name_takes_the_alignments_next_default() {
    let p = hunt_project("hunt-pvi-default", 100.0, false, 10.0);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/100:100 V1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("created design profile 'Main Road - FG 1'"), "{:?}", host.infos.last());
    // The next bare run does not replace it; a typed name wins, and a
    // default taken in another case is skipped.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/100:101 V1"));
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/100:102 NAME=main_road_-_fg_3 V1"));
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/100:103 V1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // (`profiles()` sorts by name, case ignored.)
    let names: Vec<String> = p.profiles("Main Road").into_iter().filter(|x| x.source == Source::Layout).map(|x| x.name).collect();
    assert_eq!(names, ["Main Road - FG 1", "Main Road - FG 2", "main road - fg 3", "Main Road - FG 4"]);
}

/// Without NAME=, RD_PROFILEVIEW names the view `<alignment> - PV n`, the
/// first number not used by any view of the project; a typed NAME= is
/// kept, and an `EVERY=` set `'<name> k'` counts as its base name.
#[test]
fn profile_view_without_a_name_takes_the_alignments_next_default() {
    let p = hunt_project("hunt-pview-default", 100.0, false, 10.0);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("profile view 'Main Road - PV 1'")), "{:?}", host.infos);
    with_config(&p, || super::profile_view(&mut host, "AT=0:500 NAME=Main_Road_-_PV_2 Main Road"));
    with_config(&p, || super::profile_view(&mut host, "AT=0:1000 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut names: Vec<String> = p.profile_views().into_iter().map(|v| v.name).collect();
    names.sort();
    assert_eq!(names, ["Main Road - PV 1", "Main Road - PV 2", "Main Road - PV 3"]);
    // Several views at once take the next number as their base.
    with_config(&p, || super::profile_view(&mut host, "AT=0:2000 EVERY=50 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut names: Vec<String> = p.profile_views().into_iter().map(|v| v.name).collect();
    names.sort();
    assert_eq!(names, ["Main Road - PV 1", "Main Road - PV 2", "Main Road - PV 3", "Main Road - PV 4 1", "Main Road - PV 4 2"]);
    // ...and hold that number for the next default.
    with_config(&p, || super::profile_view(&mut host, "AT=0:3000 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(p.profile_views().iter().any(|v| v.name == "Main Road - PV 5"), "{:?}", p.profile_views().iter().map(|v| v.name.clone()).collect::<Vec<_>>());
}

#[test]
fn pvi_command_lays_out_a_design_profile_with_curves() {
    let p = hunt_project("hunt12-pvi", 100.0, false, 10.0);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:102/100:100 NAME=FG L=40 V1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Profile View", "Design Profile by PVIs"]);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("created design profile 'FG' of 'Main Road' with 3 PVIs"), "{:?}", host.infos.last());

    // Through a load: the PVIs and the curve are stored as typed.
    let p = reloaded(&p);
    let fg = p.profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert_eq!(fg.source, Source::Layout);
    assert_eq!(fg.pvis.iter().map(|q| (q.station, q.elevation)).collect::<Vec<_>>(), [(0.0, 100.0), (50.0, 102.0), (100.0, 100.0)]);
    assert_eq!(fg.pvis[1].curve, Some(VCurve::Parabola { length: Some(40.0), k: None }));
    // The hand profile: BVC 30 at 101.2, EVC 70 at 101.2, the curve 101.6
    // at the PVI and the high point there.
    let prof = fg.profile().unwrap();
    assert!((prof.elevation_at(30.0).unwrap() - 101.2).abs() < 1e-9);
    assert!((prof.elevation_at(70.0).unwrap() - 101.2).abs() < 1e-9);
    assert!((prof.elevation_at(50.0).unwrap() - 101.6).abs() < 1e-9);

    // Drawn into the view: the datum is 99 (one grid line under 100), so
    // the PVI's curve point is 26 drawing units up and the ends 10.
    let fg_lines = host.polylines_on(crate::pview::LAYER_PROF_FG);
    assert_eq!(fg_lines.len(), 1, "{fg_lines:?}");
    let has = |x: f64, y: f64| fg_lines[0].iter().any(|v| (v[0] - x).abs() < 1e-6 && (v[1] - y).abs() < 1e-6);
    assert!(has(0.0, 10.0) && has(100.0, 10.0), "{:?}", fg_lines[0]);
    assert!(has(50.0, 26.0), "the PVI's curve point: {:?}", fg_lines[0]);
    // Labels: the PVI box, the curve's ends, the high point and both grades.
    let labels = host.texts_on(crate::plabel::LAYER_PROF_LBL);
    for want in ["STA: 0+050.00", "Elev: 102.000", "K 5.00", "LVC 40.00", "BVC STA 0+030.00 EL 101.200", "EVC STA 0+070.00 EL 101.200", "HIGH PT 0+050.00 EL 101.600", "+4.00%", "-4.00%"] {
        assert!(labels.iter().any(|t| t == want), "missing {want:?}: {labels:?}");
    }
    assert_entities_finite(&host);

    // K 10 is the same 40 m curve: the profile is replaced, not doubled.
    let before = host.doc.entities().count();
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:102/100:100 NAME=FG K=10 V1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("replaced design profile 'FG'"), "{:?}", host.infos.last());
    assert_eq!(host.doc.entities().count(), before, "the old view entities were replaced");
    let fg = reloaded(&p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert_eq!(fg.pvis[1].curve, Some(VCurve::Parabola { length: None, k: Some(10.0) }));

    // No L/K clears the curves.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:102/100:100 NAME=FG V1"));
    let fg = reloaded(&p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert!(fg.pvis.iter().all(|q| q.curve.is_none()));
}

#[test]
fn pvi_refuses_bad_pvi_lists_without_changing_the_profile() {
    let p = hunt_project("hunt12-pvir", 100.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let before = p.profiles("Main Road");
    // Same station twice, and a station past the alignment.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:101/50:102 NAME=FG V1"));
    assert!(host.errors.last().unwrap().contains("PVI stations must increase (0+050.00 then 0+050.00)"), "{:?}", host.errors);
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/150:101 NAME=FG V1"));
    assert!(host.errors.last().unwrap().contains("is off the alignment"), "{:?}", host.errors);
    // A NaN elevation has no useful meaning: refused, not saved as NaN.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:NaN/100:101 NAME=FG V1"));
    assert!(host.errors.last().unwrap().contains("has an elevation that is not a finite number"), "{:?}", host.errors);
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:inf/100:101 NAME=FG V1"));
    assert!(host.errors.last().unwrap().contains("is not a finite number"), "{:?}", host.errors);
    assert_eq!(p.profiles("Main Road"), before, "every refusal left the profile as it was");

    // A curve list of the wrong length names the count.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:102/100:100 NAME=FG L=10,20 V1"));
    assert!(host.errors.last().unwrap().contains("L= has 2 values but the profile has 1 PVI between the first and last"), "{:?}", host.errors);
    // A curve longer than the tangent leaves no room.
    with_config(&p, || super::pvi(&mut host, "PTS=0:100/50:102/100:100 NAME=FG L=300 V1"));
    assert!(host.errors.last().unwrap().contains("overlaps the next or previous one"), "{:?}", host.errors);
}

/// A click on the end lands on the end. `PTS=` carries 4 decimals, so a
/// profile end at 238.22396 is clicked and written as 238.2240; the 1e-6
/// check used to read that as outside and throw the whole list away
/// (#2227).
#[test]
fn pvi_end_click_rounds_to_the_end() {
    let p = hunt_project("hunt12-pvi-end", 238.22396, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(238.22396, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    // What the picker dispatches: the end clicked, formatted {:.4}.
    with_config(&p, || super::pvi(&mut host, "PTS=0.0000:100.0000/238.2240:100.0000 NAME=FG V1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().all(|m| !m.contains("off the alignment")), "no warning for a click on the end: {:?}", host.infos);
    let fg = reloaded(&p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert_eq!(fg.pvis.len(), 2);
    assert!((fg.pvis[1].station - 238.22396).abs() < 1e-9, "{:?}", fg.pvis);
}

/// A clicked PVI outside the alignment is dropped alone, with a warning:
/// the other clicks still make the profile (#2227).
#[test]
fn pvi_clicks_outside_drop_only_that_pick() {
    let p = hunt_project("hunt12-pvi-outside", 400.0, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(400.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let a = Alignment::new(&p.alignment_stored("Main Road").unwrap()).unwrap();
    let view = p.profile_views().into_iter().find(|v| v.name == "V1").unwrap();
    let frame = crate::pview::Frame::new(&a, &p.profiles("Main Road"), &view);
    let at = |s: f64| {
        let (x, y) = frame.xy(&view, s, 100.0);
        format!("{x}:{y}")
    };
    // Three picks as the view picker sends them: two inside and one past
    // the end.
    let xys = [at(0.0), at(100.0), at(450.0)].join("/");
    with_config(&p, || super::pvi(&mut host, &format!("XYS={xys} NAME=FG V1")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("off the alignment") && m.contains("dropped")), "{:?}", host.infos);
    let fg = reloaded(&p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert_eq!(fg.pvis.len(), 2, "the two inside clicks are kept: {:?}", fg.pvis);
    assert!(fg.pvis.iter().all(|q| (0.0..=400.0).contains(&q.station)), "{:?}", fg.pvis);
}

/// A move typed onto the end at 4 decimals lands on the end, as RD_PVI's
/// clicks do, instead of being refused by the 1e-6 check.
#[test]
fn pvi_move_onto_the_rounded_end() {
    let p = hunt_project("hunt12-move-end", 238.22396, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+100 AT=0+238.224:100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let fg = reloaded(&p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap();
    assert!((fg.pvis[1].station - 238.22396).abs() < 1e-9, "{:?}", fg.pvis);
}

// --- Insert / delete / move PVI ---

/// A PVI typed past either profile end but on the alignment makes a new
/// first or last PVI, no curve, and extends the profile (#2236).
#[test]
fn insert_past_the_profile_ends_extends_it() {
    let p = hunt_project("hunt12-insert-ends", 200.0, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(50.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(150.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let profile = |p: &Project| reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis;

    // Before the first PVI.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+020:101"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Insert PVI");
    let pvis = profile(&p);
    assert_eq!((pvis.len(), pvis[0].station, pvis[0].curve), (4, 20.0, None));

    // Past the last.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+180:99"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let pvis = profile(&p);
    assert_eq!((pvis.len(), pvis[4].station, pvis[4].curve), (5, 180.0, None));
    assert_eq!(pvis.iter().map(|q| q.station).collect::<Vec<_>>(), [20.0, 50.0, 100.0, 150.0, 180.0]);
    // Off the alignment is still refused and changes nothing.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+250:100"));
    assert_err(&host, "Station 0+250.00 is off the alignment (0+000.00 to 0+200.00).");
    assert_eq!(profile(&p).len(), 5);
}

#[test]
fn insert_delete_and_move_pvi_through_a_load() {
    let p = hunt_project("hunt12-edit", 200.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let stations = |p: &Project| reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis.iter().map(|q| (q.station, q.elevation)).collect::<Vec<_>>();

    // Insert a PVI by displayed station and elevation.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+050:101.5"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Insert PVI");
    assert!(host.infos.last().unwrap().contains("'FG': PVI inserted at 0+050.00 elevation 101.500 (4 PVIs)."), "{:?}", host.infos.last());
    assert_eq!(stations(&p), [(0.0, 100.0), (50.0, 101.5), (100.0, 102.0), (200.0, 100.0)]);

    // Within 1 mm is the same station, an end included.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+050.0005:101.5"));
    assert_err(&host, "There is already a PVI at 0+050.00");
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+000:100"));
    assert_err(&host, "There is already a PVI at 0+000.00");
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+200:100"));
    assert_err(&host, "There is already a PVI at 0+200.00");
    // Off the alignment is refused; on it, past a profile end, the profile
    // extends (the next test).
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+250:100"));
    assert_err(&host, "Station 0+250.00 is off the alignment (0+000.00 to 0+200.00).");
    assert_eq!(stations(&p).len(), 4);

    // Move it 10 m and up 0.3 m; it keeps no curve here.
    host.errors.clear();
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+050 AT=0+060:101.8"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("'FG': PVI 2 moved from 0+050.00 to 0+060.00 elevation 101.800."), "{:?}", host.infos.last());
    assert_eq!(stations(&p)[1], (60.0, 101.8));
    // It cannot pass the next PVI or leave the alignment.
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+060 AT=0+150:101"));
    assert_err(&host, "Station 0+150.00 would pass the next PVI at 0+100.00");
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+100 AT=0+250:101"));
    assert_err(&host, "Station 0+250.00 is off the alignment.");
    // FROM without AT is refused.
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+060"));
    assert!(host.errors.last().unwrap().contains("needs both FROM=<station> and AT=<station>:<elevation>"), "{:?}", host.errors);

    // Delete the nearest PVI.
    host.errors.clear();
    with_config(&p, || super::pvi_delete(&mut host, "V1 NAME=FG AT=0+060"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("'FG': PVI at 0+060.00 deleted (3 PVIs)."), "{:?}", host.infos.last());
    assert_eq!(stations(&p), [(0.0, 100.0), (100.0, 102.0), (200.0, 100.0)]);
    // An end can go while two remain; then the last two are kept.
    host.errors.clear();
    with_config(&p, || super::pvi_delete(&mut host, "V1 NAME=FG AT=0+000"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(stations(&p), [(100.0, 102.0), (200.0, 100.0)]);
    with_config(&p, || super::pvi_delete(&mut host, "V1 NAME=FG AT=0+200"));
    assert_err(&host, "A profile needs at least 2 PVIs");
    assert_eq!(stations(&p).len(), 2);
    // The view was redrawn each time: still one FG polyline.
    assert_eq!(host.polylines_on(crate::pview::LAYER_PROF_FG).len(), 1);
    assert_entities_finite(&host);
}

#[test]
fn pvi_tools_use_displayed_stations_past_a_station_equation() {
    let p = hunt_project("hunt12-eq", 100.0, true, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let stations = |p: &Project| reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis.iter().map(|q| (q.station, q.elevation)).collect::<Vec<_>>();

    // The equation has displayed 0+050 become 0+150 at internal 50 (a
    // +100 m jump): 0+150 is internal 50, so the PVI goes there.
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+150:101"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("PVI inserted at 0+150.00"), "{:?}", host.infos.last());
    assert_eq!(stations(&p), [(0.0, 100.0), (50.0, 101.0), (100.0, 102.0)]);
    // 0+180 is internal 80.
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+150 AT=0+180:101.5"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(stations(&p)[1], (80.0, 101.5));
    with_config(&p, || super::pvi_delete(&mut host, "V1 NAME=FG AT=0+180"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(stations(&p), [(0.0, 100.0), (100.0, 102.0)]);

    // A station in the equation's gap (0+100 is not on the alignment) is
    // refused: station_to_internal maps it to the equation point, so the
    // tools would silently edit a different station than the one typed.
    // The end 0+150 and 0+000 are real stations and stay usable.
    let before = stations(&p);
    with_config(&p, || super::pvi_insert(&mut host, "V1 NAME=FG AT=0+100:101"));
    assert_err(&host, "AT (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change AT= (RD_PVIINSERT)");
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+150 AT=0+100:101"));
    assert_err(&host, "AT (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change AT= (RD_PVIMOVE)");
    with_config(&p, || super::pvi_move(&mut host, "V1 NAME=FG FROM=0+100 AT=0+150:101"));
    assert_err(&host, "FROM (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change FROM= (RD_PVIMOVE)");
    with_config(&p, || super::pvi_delete(&mut host, "V1 NAME=FG AT=0+100"));
    assert_err(&host, "AT (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change AT= (RD_PVIDELETE)");
    with_config(&p, || super::pvi_curve(&mut host, "FG STA=0+100 L=40"));
    assert_err(&host, "STA (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change STA= (RD_PVICURVE)");
    with_config(&p, || super::pvi_curve(&mut host, "FG STA=0+150 THRU=0+100:101"));
    assert_err(&host, "THRU (0+100.00) is in the gap of a station equation (0+050.00 to 0+150.00); change THRU= (RD_PVICURVE)");
    assert_eq!(stations(&p), before, "a refusal leaves the profile as it was");
}

// --- RD_PVICURVE ---

#[test]
fn pvi_curve_sets_each_kind_and_clears() {
    let p = hunt_project("hunt12-curve", 200.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    let curve = |p: &Project| reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis[1].curve;
    let set = |host: &mut TestHost, args: &str| {
        with_config(&p, || super::pvi_curve(host, args));
        assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
        assert_eq!(host.undo.last().unwrap(), "Vertical Curve");
    };

    // Parabola by L, then by K (K 25 on a 4 % change is L 100).
    set(&mut host, "FG STA=0+100 L=40");
    assert_eq!(curve(&p), Some(VCurve::Parabola { length: Some(40.0), k: None }));
    assert!(host.infos.last().unwrap().contains("'FG': curve at PVI 2 (0+100.00) set."), "{:?}", host.infos.last());
    set(&mut host, "FG STA=0+100 K=25");
    assert_eq!(curve(&p), Some(VCurve::Parabola { length: None, k: Some(25.0) }));
    // Circular by radius, then by length.
    set(&mut host, "FG STA=0+100 R=1000");
    assert_eq!(curve(&p), Some(VCurve::Circular { length: None, radius: Some(1000.0) }));
    set(&mut host, "FG STA=0+100 TYPE=CIRCULAR L=40");
    assert_eq!(curve(&p), Some(VCurve::Circular { length: Some(40.0), radius: None }));
    // Unsymmetric.
    set(&mut host, "FG STA=0+100 TYPE=UNSYMMETRIC LIN=30 LOUT=50");
    assert_eq!(curve(&p), Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 }));
    // Through a point: (0+125, 101.5) is on the outgoing tangent, so the
    // curve ends there: L 50, K 12.5.
    set(&mut host, "FG STA=0+100 THRU=0+125:101.5");
    assert_eq!(curve(&p), Some(VCurve::Parabola { length: Some(50.0), k: None }));
    assert!(host.infos.last().unwrap().contains("(parabola, L 50.000 m, K 12.500, through 0+125.00 at 101.500)"), "{:?}", host.infos.last());
    // Through a point, circular: the same length, radius from the angles
    // (L / |atan g2 − atan g1| = 50 / 0.039995 = 1250.167).
    set(&mut host, "FG STA=0+100 THRU=0+125:101.5 TYPE=CIRCULAR");
    let Some(VCurve::Circular { length: Some(l), radius: None }) = curve(&p) else { panic!("{:?}", curve(&p)) };
    assert!((l - 50.0).abs() < 1e-9);
    assert!(host.infos.last().unwrap().contains("(circular, L 50.000 m, R 1250.167 m"), "{:?}", host.infos.last());
    // `-` clears it.
    set(&mut host, "FG STA=0+100 -");
    assert_eq!(curve(&p), None);
    assert!(host.infos.last().unwrap().contains("curve at PVI 2 (0+100.00) removed"), "{:?}", host.infos.last());
}

#[test]
fn pvi_curve_refusals_name_the_reason() {
    let p = hunt_project("hunt12-curver", 200.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0), Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    let before = p.profiles("Main Road");
    let fail = |host: &mut TestHost, args: &str, want: &str| {
        with_config(&p, || super::pvi_curve(host, args));
        let e = host.errors.last().expect("an error");
        assert!(e.contains(want), "{args}: {e}");
    };
    fail(&mut host, "FG L=40", "Give STA=<station> of the PVI.");
    fail(&mut host, "FG STA=0+150 L=40", "No PVI within 0.5 m of 0+150.00; the nearest is at 0+100.00.");
    fail(&mut host, "FG STA=0+100 L=0", "L=0: needs a positive number");
    fail(&mut host, "FG STA=0+100 L=NaN", "L=NaN: needs a positive number");
    fail(&mut host, "FG STA=0+100 L=40 K=10", "A parabola needs L=<length> or K=<K> (one of them).");
    fail(&mut host, "FG STA=0+100 TYPE=UNSYMMETRIC LIN=30", "An unsymmetric parabola needs LIN=<m> and LOUT=<m>.");
    fail(&mut host, "FG STA=0+100 TYPE=CIRCULAR L=40 R=1000", "A circular curve needs R=<radius> or L=<length> (one of them).");
    fail(&mut host, "FG STA=0+000 L=40", "The first and last PVIs can't have a curve");
    fail(&mut host, "FG STA=0+200 L=40", "The first and last PVIs can't have a curve");
    fail(&mut host, "FG STA=0+100 L=300", "overlaps the next or previous one");
    fail(&mut host, "FG STA=0+100 THRU=0+150:102 L=40", "THRU= sets the length itself");
    fail(&mut host, "FG STA=0+100 THRU=0+125:102", "above the tangents of this crest");
    fail(&mut host, "FG STA=0+100 THRU=0+100:102", "the PVI itself");
    fail(&mut host, "FG STA=0+100 L=40 TYPE=BOGUS", "TYPE=BOGUS: use PARABOLA, UNSYMMETRIC or CIRCULAR");
    fail(&mut host, "Nope STA=0+100 L=40", "No profile named 'Nope'");
    assert_eq!(p.profiles("Main Road"), before, "nothing was saved");

    // A surface profile takes no curves.
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    fail(&mut host, "EG STA=0+100 L=40", "'EG' is a surface profile; curves go on design profiles.");
    host.errors.clear();

    // Bare: the dialog.
    with_config(&p, || super::pvi_curve(&mut host, ""));
    assert_eq!(host.interactive, 1);
}

// --- RD_PROFRAISE ---

#[test]
fn prof_raise_moves_pvis_by_range_through_a_load() {
    let p = hunt_project("hunt12-raise", 200.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) }, Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    let pvis = |p: &Project| reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis.clone();

    with_config(&p, || super::prof_raise(&mut host, "FG DZ=1.5"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("'FG': 3 PVIs raised 1.500 m."), "{:?}", host.infos.last());
    let now = pvis(&p);
    assert_eq!(now.iter().map(|q| q.elevation).collect::<Vec<_>>(), [101.5, 103.5, 101.5]);
    assert_eq!(now[1].curve, Some(VCurve::Parabola { length: Some(40.0), k: None }), "curves keep their length");
    assert!(host.texts_on(crate::plabel::LAYER_PROF_LBL).iter().any(|t| t == "Elev: 103.500"), "the view was redrawn");

    // FROM/TO are displayed stations, inclusive.
    with_config(&p, || super::prof_raise(&mut host, "FG DZ=-2 FROM=0+100 TO=0+200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("'FG': 2 PVIs lowered 2.000 m."), "{:?}", host.infos.last());
    assert_eq!(pvis(&p).iter().map(|q| q.elevation).collect::<Vec<_>>(), [101.5, 101.5, 99.5]);

    // A range with no PVI, a missing DZ, a non-finite DZ, and no name.
    with_config(&p, || super::prof_raise(&mut host, "FG DZ=1 FROM=0+050 TO=0+060"));
    assert_err(&host, "No PVIs in that range.");
    with_config(&p, || super::prof_raise(&mut host, "FG"));
    assert_err(&host, "Give DZ=<m> (negative lowers).");
    with_config(&p, || super::prof_raise(&mut host, "FG DZ=NaN"));
    assert_err(&host, "DZ=NaN: needs a number");
    with_config(&p, || super::prof_raise(&mut host, "DZ=1"));
    assert!(host.errors.last().unwrap().contains("Name the profile"), "{:?}", host.errors);
    // A surface profile is not raised.
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    with_config(&p, || super::prof_raise(&mut host, "EG DZ=1"));
    assert!(host.errors.last().unwrap().contains(&format!("'EG' is a surface profile; copy it to a design profile first ({}).", ribbon_path("RD_PROFCOPY"))), "{:?}", host.errors);
    assert_eq!(pvis(&p).iter().map(|q| q.elevation).collect::<Vec<_>>(), [101.5, 101.5, 99.5], "nothing more moved");

    // Across a station equation the range is displayed: the equation has
    // 0+050 become 0+150 at internal 50, so a raise from 0+150 to 0+200
    // moves the PVIs at internal 50 and 100.
    let pe = hunt_project("hunt12-raise-eq", 100.0, true, 10.0);
    save_design(&pe, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(50.0, 101.0), Pvi::new(100.0, 102.0)]);
    let mut host = TestHost::new();
    with_config(&pe, || super::prof_raise(&mut host, "FG DZ=1 FROM=0+150 TO=0+200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let got = reloaded(&pe).profiles("Main Road").into_iter().find(|x| x.name == "FG").unwrap().pvis.iter().map(|q| (q.station, q.elevation)).collect::<Vec<_>>();
    assert_eq!(got, [(0.0, 100.0), (50.0, 102.0), (100.0, 103.0)]);
}

// --- RD_PROFILEVIEW ---

#[test]
fn profile_view_draws_profiles_with_hand_elevations() {
    let p = hunt_project("hunt12-view", 200.0, false, 10.0);
    // A design profile with a curve at the middle PVI.
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) }, Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::profile_view(&mut host, "AT=100:200 NAME=V1 VEXAG=10 HGRID=10 VGRID=1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Profile View");
    assert!(host.infos.iter().any(|l| l.contains("profile view 'V1' with 2 profiles")) && host.infos.last().unwrap().contains("Next: Road Design › Profiles › Edit Profile"), "{:?}", host.infos);

    // Saved, and read back by a fresh open.
    let p = reloaded(&p);
    let views = p.profile_views();
    assert_eq!(views.len(), 1);
    let v = &views[0];
    assert_eq!((v.name.as_str(), v.alignment.as_str(), v.origin, v.vexag, v.hgrid, v.vgrid), ("V1", "Main Road", [100.0, 200.0], 10.0, 10.0, 1.0));

    // Ground 10 to design 102: datum 9, so EG is at y = 200 + 10 = 210 and
    // the design runs from 200 + 910 = 1110 up to the curve's 101.8 at
    // y = 200 + 928 = 1128 (a 4 % change, e = −0.2).
    let eg = host.polylines_on(crate::pview::LAYER_PROF_EG);
    assert_eq!(eg.len(), 1);
    assert!(eg[0].iter().all(|q| (q[1] - 210.0).abs() < 1e-6), "{eg:?}");
    let fg = host.polylines_on(crate::pview::LAYER_PROF_FG);
    assert_eq!(fg.len(), 1);
    let has = |x: f64, y: f64| fg[0].iter().any(|q| (q[0] - x).abs() < 1e-6 && (q[1] - y).abs() < 1e-6);
    assert!(has(100.0, 1110.0) && has(300.0, 1110.0), "ends: {:?}", fg[0]);
    assert!(has(200.0, 1128.0), "the curve at the middle PVI: {:?}", fg[0]);

    // Station labels every major station (100 m by default) and at the
    // ends, and elevation labels on both sides.
    let texts = host.texts_on(crate::pview::LAYER_PROF_TEXT);
    for want in ["0+000", "0+100", "0+200", "Main Road (vertical scale ×10)"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert!(texts.iter().any(|t| t == "10") && texts.iter().any(|t| t == "102"), "{texts:?}");
    // The two tangents' grades, as hand values (+2 % in, −2 % out).
    let labels = host.texts_on(crate::plabel::LAYER_PROF_LBL);
    assert!(labels.iter().any(|t| t == "+2.00%") && labels.iter().any(|t| t == "-2.00%"), "{labels:?}");
    assert_entities_finite(&host);

    // A set datum and height: the bottom is z = 100 and 10 m tall, so the
    // design's ends are at y = 0 and the curve's 101.8 at y = 18. A project
    // of its own, so the redraw below does not draw this view too.
    let p4 = hunt_project("hunt12-view-datum", 200.0, false, 10.0);
    save_design(&p4, "FG", vec![Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) }, Pvi::new(200.0, 100.0)]);
    let mut h2 = TestHost::new();
    with_config(&p4, || super::profile_view(&mut h2, "AT=0:0 NAME=V3 DATUM=100 HEIGHT=10 Main Road"));
    assert!(h2.errors.is_empty(), "{:?}", h2.errors);
    let fg = h2.polylines_on(crate::pview::LAYER_PROF_FG);
    assert_eq!(fg.len(), 1, "{fg:?}");
    let has = |x: f64, y: f64| fg[0].iter().any(|q| (q[0] - x).abs() < 1e-6 && (q[1] - y).abs() < 1e-6);
    assert!(has(0.0, 0.0) && has(200.0, 0.0) && has(100.0, 18.0), "{:?}", fg[0]);
    assert_entities_finite(&h2);

    // Moving the view by reusing its name keeps its style and profiles,
    // and leaves one set of entities.
    let before = host.doc.entities().count();
    with_config(&p, || super::profile_view(&mut host, "AT=400:500 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before, "the old view's entities were replaced");
    assert_eq!(reloaded(&p).profile_views().into_iter().find(|v| v.name == "V1").unwrap().origin, [400.0, 500.0]);
    assert!(host.polylines_on(crate::pview::LAYER_PROF_FG)[0][0][0] > 399.0);

    // RD_PROFILEDRAW redraws in place.
    with_config(&p, || super::profile_draw(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Redraw Profile Views");
    assert_eq!(host.doc.entities().count(), before);
    assert_entities_finite(&host);

    // Bad options and a VIEW with no length.
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V2 VEXAG=0 Main Road"));
    assert_err(&host, "VEXAG=0: needs a positive number");
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V2 FROM=0+100 TO=0+050 Main Road"));
    assert!(host.errors.last().unwrap().contains("FROM= must come before TO="), "{:?}", host.errors);
    assert_eq!(p.profile_views().len(), 1, "a refusal saved no view");
}

#[test]
fn profile_view_labels_stations_past_a_station_equation() {
    let p = hunt_project("hunt12-view-eq", 100.0, true, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(50.0, 102.0), Pvi::new(100.0, 100.0)]);
    let mut host = TestHost::new();
    // Major stations every 10 m so the equation's jump is on the grid.
    with_config(&p, || super::align_labels(&mut host, "ALIGN=Main_Road MAJOR=10"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // The labels are displayed stations: the equation makes displayed
    // 0+050 become 0+150 at internal 50, so internal 0..40 are 0+000..0+040,
    // internal 50 is 0+150 and internal 60..100 are 0+160..0+200.
    let texts = host.texts_on(crate::pview::LAYER_PROF_TEXT);
    for want in ["0+000", "0+010", "0+040", "0+150", "0+160", "0+200"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert!(!texts.iter().any(|t| t == "0+050"), "0+050 is in the equation's gap: {texts:?}");
    // The interior PVI's label uses displayed stations too; ends get none.
    let labels = host.texts_on(crate::plabel::LAYER_PROF_LBL);
    assert!(labels.iter().any(|t| t == "STA: 0+150.00"), "{labels:?}");
    // FROM/TO are displayed: 0+150 to 0+200 draws the second half only.
    // A fresh host so the first view's labels are not in the list.
    let mut host2 = TestHost::new();
    with_config(&p, || super::profile_view(&mut host2, "AT=0:0 NAME=V2 FROM=0+150 TO=0+200 Main Road"));
    assert!(host2.errors.is_empty(), "{:?}", host2.errors);
    let v2 = reloaded(&p).profile_views().into_iter().find(|v| v.name == "V2").unwrap();
    assert_eq!((v2.from, v2.to), (Some(150.0), Some(200.0)));
    let texts = host2.texts_on(crate::pview::LAYER_PROF_TEXT);
    assert!(texts.iter().any(|t| t == "0+150") && texts.iter().any(|t| t == "0+200"), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "0+000"), "the first half is outside the view: {texts:?}");
}

#[test]
fn views_of_gapped_profiles_are_drawn_without_joining_the_gap() {
    let p = hunt_project("hunt12-gap", 100.0, false, 10.0);
    // A surface profile with a gap from 30 to 60 (two runs).
    let prof = ProfileData::from_runs("EG", "Main Road", Source::Surface { surface: "EG".into(), offset: 0.0 }, &[
        vec![(5.0, 10.0), (30.0, 10.0)],
        vec![(60.0, 10.0), (95.0, 10.0)],
    ])
    .unwrap();
    assert_eq!(prof.gaps, vec![[30.0, 60.0]]);
    p.save_profile(&prof).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let eg = host.polylines_on(crate::pview::LAYER_PROF_EG);
    assert_eq!(eg.len(), 2, "two runs, never one across the gap: {eg:?}");
    assert!((eg[0].last().unwrap()[0] - 30.0).abs() < 1e-6, "{eg:?}");
    assert!((eg[1][0][0] - 60.0).abs() < 1e-6, "{eg:?}");
    // No elevation at the gap: the bands get no value there either.
    let bands = host.texts_on(crate::plabel::LAYER_PROF_BAND);
    assert!(!bands.iter().any(|t| t.contains("NaN")), "{bands:?}");
    assert_entities_finite(&host);
}

#[test]
fn damaged_profile_and_view_files_are_skipped_not_fatal() {
    let p = hunt_project("hunt12-damaged", 100.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]);
    std::fs::write(p.dir.join("profile/Main Road/broken.json"), "{not json").unwrap();
    // A view whose grid makes no sense (a hand-edited file, not one the
    // command can write) is skipped on load instead of hanging the redraw
    // on a zero, negative or vanishingly small grid step.
    std::fs::write(
        p.dir.join("profileviews.json"),
        r#"[{"name":"Bad","alignment":"Main Road","origin":[0,0],"hgrid":-10,"vgrid":0,"vexag":0},{"name":"TinyH","alignment":"Main Road","origin":[0,0],"hgrid":0.001,"vgrid":1,"vexag":10},{"name":"TinyV","alignment":"Main Road","origin":[0,0],"hgrid":10,"vgrid":0.001,"vexag":10},{"name":"Good","alignment":"Main Road","origin":[0,0],"hgrid":10,"vgrid":1,"vexag":10}]"#,
    )
    .unwrap();
    let p = reloaded(&p);
    assert_eq!(p.profiles("Main Road").len(), 1, "the broken profile file is skipped");
    let views = p.profile_views();
    assert_eq!(views.len(), 1, "the bad view is skipped: {views:?}");
    assert_eq!(views[0].name, "Good");
    // The version-history redraw takes the view from its own snapshot, not
    // from `profile_views`: `view_entities_from` guards it the same way.
    for (hgrid, vgrid, vexag) in [(0.0, 1.0, 10.0), (-10.0, 0.0, 0.0), (10.0, 1.0, f64::NAN), (0.001, 1.0, 10.0), (10.0, 0.001, 10.0)] {
        let bad = crate::pview::ProfileView { hgrid, vgrid, vexag, ..views[0].clone() };
        match super::view_entities_from(&p, &bad, &[]) {
            Err(e) => assert!(e.contains("not usable"), "{e}"),
            Ok(_) => panic!("a bad grid ({hgrid}, {vgrid}, {vexag}) must be refused"),
        }
    }
    assert!(super::view_entities_from(&p, &views[0], &[]).is_ok());
    let mut host = TestHost::new();
    with_config(&p, || super::profile_draw(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Redraw Profile Views");
    assert_entities_finite(&host);

    // A syntactically broken layout reads as no views.
    std::fs::write(p.dir.join("profileviews.json"), "{not json").unwrap();
    let p = reloaded(&p);
    assert!(p.profile_views().is_empty());
    let mut host = TestHost::new();
    with_config(&p, || super::profile_draw(&mut host, ""));
    assert_err(&host, "No profile views to draw. Make one with Road Design \u{203a} Profiles \u{203a} Profile View \u{203a} Profile View.");
    // A readable file whose every view is unusable is not "no views": the
    // command says the stored ones could not be redrawn.
    let undrawable = crate::pview::ProfileView { hgrid: 0.0, ..views[0].clone() };
    std::fs::write(p.dir.join("profileviews.json"), serde_json::to_string(&[undrawable]).unwrap()).unwrap();
    let p = reloaded(&p);
    assert!(p.profile_views().is_empty());
    let mut host = TestHost::new();
    with_config(&p, || super::profile_draw(&mut host, ""));
    assert_err(&host, "None of the 1 profile view could be redrawn");
    assert!(!host.errors.last().unwrap().contains("No profile views to draw"), "{:?}", host.errors);
}

/// A grid below the minimum would draw millions of lines; the typed option
/// is refused (as the stored views are skipped, see the damaged-file test),
/// and the minimum itself is still usable.
#[test]
fn profile_view_refuses_a_tiny_grid() {
    let p = hunt_project("hunt16-view-tinygrid", 2.0, false, 10.0);
    let mut host = TestHost::new();
    for (opt, bad) in [("HGRID", "0"), ("HGRID", "0.001"), ("VGRID", "1e-9"), ("VGRID", "0.009")] {
        host.errors.clear();
        with_config(&p, || super::profile_view(&mut host, &format!("AT=0:0 NAME=T {opt}={bad} Main Road")));
        let e = host.errors.last().unwrap_or_else(|| panic!("{opt}={bad} was accepted"));
        assert!(e.contains(&format!("{opt}={bad}")) && e.contains("at least 0.01"), "{opt}={bad}: {e:?}");
        assert!(p.profile_views().is_empty(), "{opt}={bad} saved a view");
        assert!(host.on_layer(crate::pview::LAYER_PROF_TEXT).is_empty(), "{opt}={bad} drew");
    }
    // A centimetre grid is fine.
    host.errors.clear();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=T HGRID=0.01 VGRID=0.01 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(p.profile_views().len(), 1);
    assert!(!host.on_layer(crate::pview::LAYER_PROF_TEXT).is_empty());
}

// --- RD_QUICKPROFILE ---

/// Two profile views placed on each other draw their texts around one
/// another: every new label keeps clear of the texts already in the drawing,
/// and a redraw of both is the same both times (#2461).
#[test]
fn overlapping_profile_views_thin_their_texts_against_each_other() {
    let p = hunt_project("hunt-label-avoid", 200.0, false, 10.0);
    let mut host = TestHost::new();
    save_design(&p, "FG", vec![Pvi::new(0.0, 9.8), Pvi::new(200.0, 10.2)]);
    with_config(&p, || super::profile_view(&mut host, "AT=100:200 NAME=V1 Main Road"));
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    with_config(&p, || super::profile_view(&mut host, "AT=100:205 NAME=V2 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = |host: &TestHost| -> Vec<EntityType> { host.doc.entities().filter(|e| matches!(e, EntityType::Text(_))).cloned().collect() };
    let clashes = crate::draw::overlapping_texts(&texts(&host));
    assert!(clashes.is_empty(), "the views draw their labels on each other: {clashes:?}");
    // A redraw of both keeps them apart, and draws the same labels: the old
    // drawings do not thin the new ones.
    let before = texts(&host);
    with_config(&p, || super::profile_draw(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("redrew 2 profile views"), "{:?}", host.infos);
    let after = texts(&host);
    assert!(crate::draw::overlapping_texts(&after).is_empty());
    let values = |es: &[EntityType]| es.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect::<Vec<_>>();
    let mut vb = values(&before);
    let mut va = values(&after);
    vb.sort();
    va.sort();
    assert_eq!(va, vb, "a second redraw draws the same labels ({} then {}): {va:?} / {vb:?}", va.len(), vb.len());
}

/// A line entity from northing/easting `(n0, e0)` to `(n1, e1)` in the
/// drawing (the drawing's x is easting and y is northing).
fn add_line(host: &mut TestHost, n0: f64, e0: f64, n1: f64, e1: f64) -> Handle {
    let l = Line::from_points(Vector3::new(e0, n0, 0.0), Vector3::new(e1, n1, 0.0));
    host.add_entity(EntityType::Line(l))
}

#[test]
fn quick_profile_draws_hand_values_and_replaces_its_view() {
    let p = hunt_project("hunt12-quick", 100.0, false, 10.0);
    p.save_surface(&slope_surface("SLOPE", 100.0, 0.05)).unwrap();
    let mut host = TestHost::new();
    let h = add_line(&mut host, 0.0, 50.0, 100.0, 50.0);
    let hex = format!("{:X}", u64::from(h));

    with_config(&p, || super::quick_profile(&mut host, &format!("SURF=SLOPE #{hex}")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap();
    assert!(info.contains("quick profile along 100.00 m of object"), "{info}");
    assert!(info.contains("SLOPE"), "{info}");

    // The view is drawing-only: nothing is saved in the project.
    let names = |p: &Project| p.profiles("Main Road").into_iter().map(|x| x.name).collect::<Vec<_>>();
    assert!(names(&p).is_empty(), "quick profiles are not stored");
    assert!(p.profile_views().is_empty());
    // Hand values: 100 m along the path, the surface rising 5 % from 100
    // (at northing 0) to 105. Ten times vertical exaggeration over the
    // text height: the line's y grows by 5 × 10 = 50 across the view.
    let quick = host.polylines_on(crate::quickprof::LAYER_QUICK_PROFILE);
    assert_eq!(quick.len(), 1, "{quick:?}");
    let first = quick[0].first().unwrap();
    let last = quick[0].last().unwrap();
    assert!((last[0] - first[0] - 100.0).abs() < 1e-6, "{quick:?}");
    assert!((last[1] - first[1] - 50.0).abs() < 1e-6, "{quick:?}");
    assert!(quick[0].iter().all(|q| q[0].is_finite() && q[1].is_finite()), "{quick:?}");
    let texts = host.texts_on(crate::quickprof::LAYER_QUICK_PROFILE);
    assert!(texts.iter().any(|t| t.starts_with("Quick Profile: 100.0 m")), "{texts:?}");
    assert!(texts.iter().any(|t| t == "SLOPE"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "100.00") && texts.iter().any(|t| t == "105.00"), "{texts:?}");
    assert_entities_finite(&host);

    // Again for the same path: the view is replaced, not doubled; and the
    // other surface is not sampled without SURF= naming it.
    let before = host.doc.entities().count();
    with_config(&p, || super::quick_profile(&mut host, &format!("SURF=SLOPE #{hex}")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before);
    with_config(&p, || super::quick_profile(&mut host, &format!("#{hex}")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(crate::quickprof::LAYER_QUICK_PROFILE);
    assert!(texts.iter().any(|t| t.contains("EG, SLOPE")), "both surfaces without SURF=: {texts:?}");

    // A path off every surface, and one that isn't a line.
    let off = add_line(&mut host, 500.0, 500.0, 600.0, 500.0);
    with_config(&p, || super::quick_profile(&mut host, &format!("#{:X}", u64::from(off))));
    assert_err(&host, "The path is not on any of the chosen surfaces.");
    let t = host.add_entity(EntityType::Text(ocs_plugin_api::host::codec::entities::Text::with_value("x", Vector3::new(0.0, 0.0, 0.0))));
    with_config(&p, || super::quick_profile(&mut host, &format!("#{:X}", u64::from(t))));
    assert!(host.errors.last().unwrap().contains("Pick a line, arc or polyline."), "{:?}", host.errors);
    // Unknown surface, no surfaces, a bad handle, a missing object.
    with_config(&p, || super::quick_profile(&mut host, &format!("SURF=Nope #{hex}")));
    assert!(host.errors.last().unwrap().contains("No surface named 'Nope'"), "{:?}", host.errors);
    with_config(&p, || super::quick_profile(&mut host, "#ZZ"));
    assert_err(&host, "bad handle 'ZZ'");
    with_config(&p, || super::quick_profile(&mut host, "#FFFF"));
    assert_err(&host, "Object FFFF is not in the drawing.");
    let p2 = crate::project::tests::temp_project("hunt12-quick-nosurf");
    let mut host2 = TestHost::new();
    with_config(&p2, || super::quick_profile(&mut host2, &format!("#{hex}")));
    assert_err(&host2, "Project 'P' has no surfaces. Make one with Survey & Ground \u{203a} Surfaces \u{203a} New Surface \u{203a} Create Surface.");
}

#[test]
fn quick_profile_follows_an_arc_path() {
    use ocs_plugin_api::host::codec::entities::Arc;
    use std::f64::consts::FRAC_PI_2;
    let p = hunt_project("hunt12-quick-arc", 100.0, false, 10.0);
    let mut host = TestHost::new();
    // A quarter circle R 100 (drawing x = easting, y = northing), so the
    // path is 100 × π/2 = 157.0796 m long, all on the flat 10 m surface.
    let mut arc = Arc::new();
    (arc.center, arc.radius, arc.start_angle, arc.end_angle) = (Vector3::new(100.0, 100.0, 0.0), 100.0, 3.0 * FRAC_PI_2, 0.0);
    let h = host.add_entity(EntityType::Arc(arc));
    with_config(&p, || super::quick_profile(&mut host, &format!("#{:X}", u64::from(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap();
    assert!(info.contains(&format!("along {:.2} m", 100.0 * FRAC_PI_2)), "{info}");
    let quick = host.polylines_on(crate::quickprof::LAYER_QUICK_PROFILE);
    assert_eq!(quick.len(), 1, "{quick:?}");
    assert!((quick[0].last().unwrap()[0] - quick[0][0][0] - 100.0 * FRAC_PI_2).abs() < 1e-3, "{quick:?}");
    assert!(quick[0].windows(2).all(|w| (w[0][1] - w[1][1]).abs() < 1e-6), "flat ground: {quick:?}");
    assert_entities_finite(&host);
}

#[test]
fn a_zero_length_path_is_refused() {
    let p = hunt_project("hunt12-quick-zero", 100.0, false, 10.0);
    let mut host = TestHost::new();
    let h = add_line(&mut host, 10.0, 50.0, 10.0, 50.0);
    with_config(&p, || super::quick_profile(&mut host, &format!("#{:X}", u64::from(h))));
    assert!(!host.errors.is_empty());
    let e = host.errors.last().unwrap();
    assert!(e.contains("no length") || e.contains("zero-length") || e.contains("length"), "{e}");
}

// --- Real data ---

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (a, b) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&a, &b);
        } else {
            std::fs::copy(&a, &b).unwrap();
        }
    }
}

/// Cad_Test's 11th Avenue has a design profile with curves and a 2050-PVI
/// surface profile: a view of both draws finite lines and labels whose
/// elevations agree with the stored PVIs. The original is never written.
#[test]
fn real_profiles_draw_finite_hand_checked_elevations() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align/11th Avenue.json").is_file() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("hunt12-real");
    copy_dir(&src, &root.path().join("Cad_Test"));
    let p = Project::open(root.path(), "Cad_Test").unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=Real 11th Avenue"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // The view draws both of 11th Avenue's profiles: the long surface one
    // and the design one with its 8 curves.
    let profiles = reloaded(&p).profiles("11th Avenue");
    assert_eq!(profiles.len(), 2, "{:?}", profiles.iter().map(|q| &q.name).collect::<Vec<_>>());
    let design = profiles.iter().find(|q| q.source == Source::Layout).unwrap();
    assert!(design.pvis.iter().filter(|q| q.curve.is_some()).count() >= 8, "{:?}", design.pvis);
    assert!(!host.polylines_on(crate::pview::LAYER_PROF_EG).is_empty());
    assert!(!host.polylines_on(crate::pview::LAYER_PROF_FG).is_empty());
    assert_entities_finite(&host);
    // The design profile's labels say its interior PVIs' own elevations
    // (end PVIs get no PVI box).
    assert!(design.pvis.len() > 2);
    let labels = host.texts_on(crate::plabel::LAYER_PROF_LBL);
    for q in &design.pvis[1..design.pvis.len() - 1] {
        let want = format!("Elev: {:.3}", q.elevation);
        assert!(labels.contains(&want), "missing {want:?} of {}: {labels:?}", design.name);
    }
    // The drawn design line is the built profile: every drawn vertex is
    // where the frame puts the profile's elevation at that station (1e-3
    // covers a clip point added on a 1 m chord of a curve).
    let a = Alignment::new(&p.alignment_stored("11th Avenue").unwrap()).unwrap();
    let v = p.profile_views().into_iter().find(|v| v.name == "Real").unwrap();
    let built = Profile::new(&design.pvis).unwrap();
    let frame = crate::pview::Frame::new(&a, &profiles, &v);
    let fg = host.polylines_on(crate::pview::LAYER_PROF_FG);
    let mut checked = 0;
    for line in &fg {
        for [x, y] in line {
            let s = x - 0.0; // the view's origin is (0, 0): x = station
            if let Some(z) = built.elevation_at(s) {
                let (wx, wy) = frame.xy(&v, s, z);
                assert!((x - wx).abs() < 1e-3 && (y - wy).abs() < 1e-3, "station {s}: drawn ({x}, {y}), frame ({wx}, {wy})");
                checked += 1;
            }
        }
    }
    assert!(checked > 10, "checked {checked} drawn vertices");
    // The original has no view named Real: only the copy was used.
    assert!(std::fs::read_to_string(src.join("profileviews.json")).unwrap_or_default().find("\"Real\"").is_none());
}

/// A quarter-metre elevation grid is labelled exactly: a one-decimal label
/// rounded 0.25 to "0.2" and 0.75 to "0.8", naming lines that are not
/// drawn. Section views share the label.
#[test]
fn profile_view_labels_quarter_metre_elevations_honestly() {
    let p = hunt_project("hunt16-view-grid-quarter", 200.0, false, 0.0);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_surf(&mut host, "SURF=EG Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=Q HGRID=10 VGRID=0.25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(crate::pview::LAYER_PROF_TEXT);
    for want in ["0.25", "0.75", "-0.25"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    for wrong in ["0.2", "0.8", "-0.2"] {
        assert!(!texts.iter().any(|t| t == wrong), "{wrong:?} mislabels a 0.25 m grid: {texts:?}");
    }
    assert_entities_finite(&host);
}

// --- Hunt 30: RD_LANDXMLIMPORT at the command level ---

mod import_tests {
    use super::*;

    fn stamp() -> civil_landxml::write::Stamp {
        civil_landxml::write::Stamp { date: "2026-01-01".into(), time: "00:00:00".into() }
    }

    fn align_data(name: &str, len: f64) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
        AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    fn profile(alignment: &str, name: &str, z: f64) -> ProfileData {
        let pvis = vec![Pvi::new(0.0, z), Pvi::new(100.0, z)];
        ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source: Source::Layout, pvis, ..Default::default() }
    }

    /// Run an import of `xml` into a fresh project; return the host and project.
    fn import(tag: &str, xml: &str) -> (TestHost, Project) {
        let p = crate::project::tests::temp_project(tag);
        let file = p.dir.join("in.xml");
        std::fs::write(&file, xml).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || super::super::project_io::landxml_import(&mut host, file.to_str().unwrap()));
        (host, p)
    }

    #[test]
    fn an_empty_file_is_refused_and_changes_nothing() {
        let xml = civil_landxml::write::write_all("X", &[], &civil_landxml::write::Extras::default(), &stamp());
        let (host, p) = import("hunt30-empty", &xml);
        assert_err(&host, "no alignments, points, profiles or surfaces");
        assert!(host.undo.is_empty());
        assert!(reloaded(&p).alignments().is_empty());
    }

    #[test]
    fn a_name_repeated_in_the_file_keeps_the_first() {
        let a1 = Alignment::new(&align_data("Road", 100.0)).unwrap();
        let a2 = Alignment::new(&align_data("road", 300.0)).unwrap();
        let profiles = [profile("Road", "FG", 5.0), profile("Road", "fg", 9.0)];
        let surfaces = [flat_surface("EG", 1.0), flat_surface("eg", 2.0)];
        let extras = civil_landxml::write::Extras { profiles: &profiles, surfaces: &surfaces, ..Default::default() };
        let xml = civil_landxml::write::write_all("X", &[a1, a2], &extras, &stamp());
        let (host, p) = import("hunt30-dup", &xml);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Import LandXML"], "one undo group for the whole import");
        let p = reloaded(&p);
        let als = p.alignments();
        assert_eq!(als.len(), 1);
        let len = Alignment::new(&als[0]).unwrap().sta_end();
        assert!((len - 100.0).abs() < 1e-6, "first alignment kept, got {len}");
        let profs = p.profiles("Road");
        assert_eq!(profs.len(), 1);
        assert!((profs[0].pvis[0].elevation - 5.0).abs() < 1e-9, "first profile kept");
        let surfs = p.surfaces();
        assert_eq!(surfs.len(), 1);
        assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("1 surface"), "{:?}", host.infos);
    }

    #[test]
    fn a_skipped_duplicate_alignments_profile_does_not_attach_to_the_first() {
        let doc = |len: f64, prof: &str| {
            let a = Alignment::new(&align_data("Road", len)).unwrap();
            let profiles = [profile("Road", prof, 5.0)];
            let extras = civil_landxml::write::Extras { profiles: &profiles, ..Default::default() };
            civil_landxml::write::write_all("X", &[a], &extras, &stamp())
        };
        let (first, second) = (doc(100.0, "A"), doc(300.0, "B"));
        // Splice the second document's alignment in after the first's.
        let from = second.find("<Alignment ").unwrap();
        let to = second.rfind("</Alignments>").unwrap();
        let xml = first.replacen("</Alignments>", &format!("{}</Alignments>", &second[from..to]), 1);
        let (host, p) = import("hunt31-dupprof", &xml);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let profs = reloaded(&p).profiles("Road");
        assert_eq!(profs.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), ["A"]);
    }

    #[test]
    fn an_alignment_that_fails_to_build_does_not_block_a_later_valid_one() {
        let good = Alignment::new(&align_data("Road", 100.0)).unwrap();
        let xml = civil_landxml::write::write_all("X", &[good], &civil_landxml::write::Extras::default(), &stamp());
        // A first, unbuildable alignment of the same name (no elements).
        let bad = xml.replacen("<Alignment ", "<Alignment name=\"Road\" length=\"1\" staStart=\"0\"><CoordGeom><Line><Start>0 0</Start><End>0 0</End></Line></CoordGeom></Alignment><Alignment ", 1);
        let (host, p) = import("hunt31-failfirst", &bad);
        assert!(host.infos.iter().any(|l| l.contains("Road: skipped")), "the bad one must reach the builder: {:?}", host.infos);
        assert!(!reloaded(&p).alignments().is_empty(), "{:?} {:?}", host.errors, host.infos);
    }

    #[test]
    fn two_unnamed_alignments_import_apart_with_their_profiles() {
        let a1 = Alignment::new(&align_data("One", 100.0)).unwrap();
        let a2 = Alignment::new(&align_data("Two", 300.0)).unwrap();
        let profiles = [profile("One", "FG", 5.0), profile("Two", "FG", 9.0)];
        let extras = civil_landxml::write::Extras { profiles: &profiles, ..Default::default() };
        let xml = civil_landxml::write::write_all("X", &[a1, a2], &extras, &stamp());
        let xml = xml.replace("<Alignment name=\"One\"", "<Alignment").replace("<Alignment name=\"Two\"", "<Alignment");
        assert!(!xml.contains("name=\"One\"") || xml.contains("<Profile name=\"One\""), "names stripped");
        let (host, p) = import("hunt32-unnamed", &xml);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let p = reloaded(&p);
        let mut names: Vec<String> = p.alignments().iter().filter_map(|a| a.name.clone()).collect();
        names.sort();
        assert_eq!(names, ["Alignment 1", "Alignment 2"]);
        let e = |n: &str| p.profiles(n).first().map(|q| q.pvis[0].elevation);
        assert_eq!(e("Alignment 1"), Some(5.0));
        assert_eq!(e("Alignment 2"), Some(9.0));
    }

    /// `RD_LANDXMLIMPORT` draws what it imported: an alignment-only file
    /// leaves the alignment on `C-ALIGN`, in the import's one undo group.
    #[test]
    fn an_imported_alignment_is_drawn() {
        let a = Alignment::new(&align_data("Road", 100.0)).unwrap();
        let xml = civil_landxml::write::write_all("X", &[a], &civil_landxml::write::Extras::default(), &stamp());
        let (host, _p) = import("hunt39-draw", &xml);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Import LandXML"], "one undo group for the import");
        assert!(
            host.doc.entities().any(|e| e.common().layer == crate::draw::LAYER_ALIGN),
            "the imported alignment must be drawn on C-ALIGN: {:?}",
            host.infos
        );
    }

    #[test]
    fn a_profiles_only_import_opens_an_undo_group() {
        let a = Alignment::new(&align_data("Road", 100.0)).unwrap();
        let profiles = [profile("Road", "FG", 5.0)];
        let extras = civil_landxml::write::Extras { profiles: &profiles, ..Default::default() };
        let xml = civil_landxml::write::write_all("X", &[a], &extras, &stamp());
        let (host, _p) = import("hunt30-prof", &xml);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo.len(), 1, "{:?}", host.undo);
    }
}

/// Bug hunt 31: the surface commands no earlier hunt named.
#[cfg(test)]
mod surface_cmd_tests {
    use super::*;
    use civil_engine::surface::ObjectKind;
    use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex, Point as DxfPoint};
    use ocs_plugin_api::host::codec::types::Vector2;

    /// A project with `surfaces` saved; runs `f` on it with the settings pointed at it.
    fn run(tag: &str, surfaces: &[SurfaceData], f: impl FnOnce(&mut TestHost)) -> (TestHost, Project) {
        let p = crate::project::tests::temp_project(tag);
        for s in surfaces {
            p.save_surface(s).unwrap();
        }
        let mut host = TestHost::new();
        with_config(&p, || f(&mut host));
        (host, p)
    }

    fn points_surface(name: &str) -> SurfaceData {
        let objects = vec![civil_engine::surface::DrawingObjects {
            kind: ObjectKind::Points,
            points: vec![[0.0, 0.0, 1.0], [0.0, 10.0, 2.0], [10.0, 0.0, 3.0], [10.0, 10.0, 4.0]],
            edges: Vec::new(),
            source: None,
        }];
        SurfaceData {
            name: name.into(),
            desc: None,
            definition: Definition::Points { groups: Vec::new(), breaklines: Vec::new(), contours: Vec::new(), objects, max_length: 500.0, max_angle: 180.0 },
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin: Tin::build(&[(Point::new(0.0, 0.0), 1.0), (Point::new(0.0, 10.0), 2.0), (Point::new(10.0, 0.0), 3.0), (Point::new(10.0, 10.0), 4.0)], &[], 1e9, 180.0).unwrap().0,
        }
    }

    fn hex(h: ocs_plugin_api::host::Handle) -> String {
        format!("{:X}", u64::from(h))
    }

    #[test]
    fn a_damaged_surface_file_is_named_in_the_refusal() {
        let p = crate::project::tests::temp_project("hunt31-damaged");
        p.save_surface(&flat_surface("Good", 1.0)).unwrap();
        std::fs::write(p.dir.join("surface").join("Bad.json"), "{ not json").unwrap();
        let e = p.surface("Bad").unwrap_err();
        assert!(e.contains("Unreadable surface file") && e.contains("Bad.json"), "{e}");
        assert!(p.surface("Good").is_ok());
    }

    #[test]
    fn a_point_with_a_non_finite_coordinate_is_not_added_to_a_surface() {
        let (host, p) = run("hunt31-nanpt", &[points_surface("EG")], |host| {
            let good = host.add_entity(EntityType::Point(DxfPoint::from_coords(5.0, 5.0, 2.5)));
            let bad = host.add_entity(EntityType::Point(DxfPoint::from_coords(f64::NAN, 5.0, 2.5)));
            super::super::surface_objects::surf_add_obj(host, &format!("EG POINTS HANDLES={},{}", hex(good), hex(bad)));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let s = p.surface("EG").unwrap();
        let Definition::Points { objects, .. } = &s.definition else { panic!() };
        let n: usize = objects.iter().map(|o| o.points.len()).sum();
        assert_eq!(n, 5, "4 + the one good point");
        assert!(s.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
        assert_eq!(host.undo, ["Add Data: Drawing Objects"]);
    }

    #[test]
    fn only_a_non_finite_point_is_refused_and_changes_nothing() {
        let (host, p) = run("hunt31-nanonly", &[points_surface("EG")], |host| {
            let bad = host.add_entity(EntityType::Point(DxfPoint::from_coords(1.0, f64::INFINITY, 2.5)));
            super::super::surface_objects::surf_add_obj(host, &format!("EG POINTS HANDLES={}", hex(bad)));
        });
        assert_err(&host, "No points to add");
        assert!(host.undo.is_empty());
        let s = p.surface("EG").unwrap();
        let Definition::Points { objects, .. } = &s.definition else { panic!() };
        assert_eq!(objects.iter().map(|o| o.points.len()).sum::<usize>(), 4);
    }

    #[test]
    fn a_contour_with_a_non_finite_elevation_or_vertex_is_refused() {
        let (host, p) = run("hunt31-nancontour", &[points_surface("EG")], |host| {
            let mk = |z: f64, x: f64| {
                let mut pl = LwPolyline::new();
                pl.elevation = z;
                pl.vertices.push(LwVertex::new(Vector2::new(x, 0.0)));
                pl.vertices.push(LwVertex::new(Vector2::new(5.0, 5.0)));
                EntityType::LwPolyline(pl)
            };
            let a = host.add_entity(mk(f64::NAN, 1.0));
            super::super::surface_edit::surf_contour(host, &format!("EG #{}", hex(a)));
            let b = host.add_entity(mk(2.0, f64::NAN));
            super::super::surface_edit::surf_contour(host, &format!("EG #{}", hex(b)));
        });
        assert_eq!(host.errors.len(), 2, "{:?}", host.errors);
        assert!(host.errors[0].contains("elevation is not a number"), "{:?}", host.errors);
        assert!(host.errors[1].contains("not a number"), "{:?}", host.errors);
        assert!(host.undo.is_empty());
        let s = p.surface("EG").unwrap();
        let Definition::Points { contours, .. } = &s.definition else { panic!() };
        assert!(contours.is_empty());
    }

    #[test]
    fn extracting_the_border_keeps_the_surface_elevation() {
        let (host, _p) = run("hunt31-border", &[flat_surface("EG", 5.0)], |host| {
            super::super::surface::surf_extract(host, "EG BORDER");
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Extract Objects"]);
        let rings: Vec<_> = host.doc.entities().filter_map(|e| match e { EntityType::Polyline3D(p) => Some(p.clone()), _ => None }).collect();
        assert_eq!(rings.len(), 1);
        assert!(rings[0].vertices.iter().all(|v| (v.position.z - 5.0).abs() < 1e-9), "{:?}", rings[0].vertices.iter().map(|v| v.position.z).collect::<Vec<_>>());
    }

    #[test]
    fn stats_takes_a_name_with_spaces_around_it() {
        let (host, p) = run("hunt31-stats", &[flat_surface("EG", 5.0)], |host| {
            super::super::reports::surf_stats(host, "  EG  ");
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(p.dir.join("reports").join("EG_Statistics.csv").exists());
    }

    #[test]
    fn elevation_outside_the_surface_is_said_so() {
        let (host, _p) = run("hunt31-elev", &[flat_surface("EG", 5.0)], |host| {
            super::super::surface::surf_elev(host, "EG AT=1000,1000");
            super::super::surface::surf_elev(host, "EG AT=100,100");
        });
        assert!(host.infos.iter().any(|l| l.contains("outside the surface")), "{:?}", host.infos);
        assert!(host.infos.iter().any(|l| l.contains("elevation 5.000")), "{:?}", host.infos);
    }
}

/// Bug hunt 32: RD_PROFILEDELETE and RD_SIGHTDIST at the command level.
#[cfg(test)]
mod misc_cmd_tests {
    use super::*;

    fn two_alignments(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        for n in ["One", "Two"] {
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
            p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
            let pvis = vec![Pvi::new(0.0, 5.0), Pvi::new(100.0, 5.0)];
            p.save_profile(&ProfileData { name: "FG".into(), alignment: n.into(), desc: None, source: Source::Layout, pvis, ..Default::default() }).unwrap();
        }
        p
    }

    #[test]
    fn profile_delete_of_an_unknown_name_is_refused_and_keeps_everything() {
        let p = two_alignments("hunt32-del-unknown");
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, "Nope ALIGN=One"));
        assert_err(&host, "Nope");
        assert_eq!(reloaded(&p).profiles("One").len(), 1);
    }

    #[test]
    fn profile_delete_of_a_name_on_two_alignments_needs_the_alignment() {
        let p = two_alignments("hunt32-del-ambiguous");
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, "FG"));
        assert!(!host.errors.is_empty(), "an ambiguous name must not delete either");
        let q = reloaded(&p);
        assert_eq!((q.profiles("One").len(), q.profiles("Two").len()), (1, 1));
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, "FG ALIGN=Two"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let q = reloaded(&p);
        assert_eq!((q.profiles("One").len(), q.profiles("Two").len()), (1, 0));
    }

    #[test]
    fn sight_distance_refuses_bad_options_without_writing() {
        let p = two_alignments("hunt32-sight");
        for (args, want) in [
            ("One FG STEP=0", "above 0"),
            ("One FG EYE=nan", "above 0"),
            ("One FG MAX=-5", "above 0"),
            ("One FG FROM=80 TO=20", "FROM must be before TO"),
            ("One FG FROM=500 TO=600", "No stations"),
            ("One FG STEP=0.0000001", "STEP"),
            ("One Nope", "Nope"),
        ] {
            let mut host = TestHost::new();
            with_config(&p, || super::super::sight::sight_dist(&mut host, args));
            assert_err(&host, want);
            assert!(!p.dir.join("reports").exists(), "{args}: nothing is written on a refusal");
        }
    }
}
