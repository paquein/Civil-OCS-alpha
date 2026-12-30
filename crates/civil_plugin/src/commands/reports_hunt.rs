// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 26 (#2161): the report commands and the report text at the
//! command level. `RD_ALIGNREPORT`, `RD_PROFREPORT` and `RD_SURFSTATS` run on
//! a temporary project through a fake host: nothing is drawn and no window
//! opens. The project is written, then reopened from its files before each
//! check.


use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, CurveData, ElementData, Rotation};
use civil_engine::profile::{Pvi, ProfileData, Source, VCurve};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

// --- The fake host ---

/// The closest host these tests can build: a real `CadDocument`, `CIVIL`
/// XDATA records, layers and the command line.
struct TestHost {
    doc: Document,
    layers: Vec<String>,
    records: std::collections::HashMap<u64, ExtendedDataRecord>,
    undo: Vec<String>,
    infos: Vec<String>,
    errors: Vec<String>,
    interactive: usize,
}

impl TestHost {
    fn new() -> Self {
        Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), interactive: 0 }
    }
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
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {
        self.interactive += 1;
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
fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt26");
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

/// The project as a fresh open reads it back from its files.
fn reloaded(p: &Project) -> Project {
    Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
}

fn hunt_project(tag: &str) -> Project {
    crate::project::tests::temp_project(tag)
}

/// A straight east-running alignment `len` m from drawing (0, 0), laid out

fn road(p: &Project, len: f64) {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
}

/// The text of a report file in the project, or `None` if it isn't there.
fn report_file(p: &Project, name: &str) -> Option<String> {
    let f = std::fs::read_to_string(p.dir.join("reports").join(name)).ok();
    if f.is_none() {
        let ls: Vec<_> = std::fs::read_dir(p.dir.join("reports")).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        eprintln!("no {name}; reports has {ls:?}");
    }
    f
}

/// A hair below zero reads `0.000` in the report text, never `-0.000`.
#[test]
fn a_tiny_negative_value_is_not_minus_zero() {
    assert_eq!(crate::report::f3(-0.0004), "0.000");
    assert_eq!(crate::report::f3(-0.0), "0.000");
    assert_eq!(crate::report::f3(-0.0006), "-0.001");
    assert_eq!(crate::report::f3(12.3456), "12.346");
}

/// The PVI, stations and vertical curve CSVs of a profile whose elevation
/// is a hair below zero hold no `-0.000`.
#[test]
fn profile_reports_hold_no_minus_zero() {
    let p = hunt_project("rh26-prof");
    road(&p, 100.0);
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "Main Road".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, -0.0004), Pvi { station: 50.0, elevation: -0.0004, curve: Some(VCurve::Parabola { length: Some(20.0), k: None }) }, Pvi::new(100.0, -0.0004)],
        ..Default::default()
    })
    .unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::prof_report(&mut host, "FG"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    for suffix in ["PVI", "Stations", "VerticalCurves"] {
        let t = report_file(&p, &format!("Main Road_FG_{suffix}.csv")).unwrap_or_else(|| panic!("no {suffix} file"));
        assert!(!t.contains("-0.000"), "{suffix}: {t}");
        assert!(t.contains("0.000"), "{suffix}: {t}");
    }
}

/// An alignment with no PI form (a half circle) leaves no `_PI.csv`: the
/// one from when it had a PI form described a shape it no longer has.
#[test]
fn a_stale_pi_report_is_removed() {
    let p = hunt_project("rh26-pi");
    road(&p, 100.0);
    let mut host = TestHost::new();
    with_config(&p, || super::align_report(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(report_file(&p, "Main Road_PI.csv").is_some());
    let half = ElementData::Curve(CurveData {
        name: None,
        desc: None,
        sta_start: Some(0.0),
        rot: Rotation::Cw,
        start: Point::new(0.0, -100.0),
        center: Point::new(0.0, 0.0),
        end: Point::new(0.0, 100.0),
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    });
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: vec![half], ..Default::default() }).unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::align_report(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(report_file(&p, "Main Road_Elements.csv").is_some());
    assert!(report_file(&p, "Main Road_PI.csv").is_none(), "the old PI report stays");
}

/// A surface that lost its triangles loses its statistics file, and the
/// summary counts only the files written.
#[test]
fn surface_statistics_of_an_empty_surface_are_removed() {
    let p = hunt_project("rh26-stats");
    let mut s = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin: Tin::default() };
    p.save_surface(&s).unwrap();
    std::fs::create_dir_all(p.dir.join("reports")).unwrap();
    std::fs::write(p.dir.join("reports").join("EG_Statistics.csv"), "old").unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::surf_stats(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(report_file(&p, "EG_Statistics.csv").is_none());
    assert!(host.infos.iter().any(|m| m.contains("statistics of 0 surfaces")), "{:?}", host.infos);
    s.name = "EG".into();
}
