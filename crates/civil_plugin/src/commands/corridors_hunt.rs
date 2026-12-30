// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 14 (#1893): the corridor and grading commands at the command
//! level, on hand-built assemblies (imported PKTs are covered by
//! docs/pkt-corridor-hunt.md). The typed bodies (`RD_CORRIDOR`,
//! `RD_CORRIDORSURF`, `RD_SUPERELEV`, `RD_PAD`, `RD_PADRAISE`,
//! `RD_PADBALANCE`, `RD_PADVOLUME`) and the dependency commands
//! (`RD_SURFDELETE`/`RD_SURFRENAME`, `RD_ALIGNRENAME`, `RD_PROFRENAME`,
//! `RD_CORRIDORRENAME`/`RD_CORRDELETE`/`RD_CORRRESTORE`) run on a temporary
//! project through a fake host: nothing is drawn outside it and no window
//! opens. The project is written, then reopened from its files before each
//! check, so everything here goes through a save and a load.
//!
//! The engine level of the same hunt is `crates/civil_engine/tests/corridors_hunt.rs`.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::alignment::Alignment;
use civil_engine::corridor::CorridorData;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use ocs_plugin_api::dialog::{DialogControl, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::{Line, LwPolyline, LwVertex};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig, XDataValue};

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
    /// The command a `start_interactive` opened, for tests that drive its
    /// dialog (elsewhere only the count matters).
    dialog: Option<Box<dyn InteractiveCommand>>,
    /// The drawing's selection, as a test sets it.
    selected: Vec<Handle>,
    /// The plugin grips last declared (F1.6 region grips).
    grips: Vec<ocs_plugin_api::host::PluginGrip>,
}

impl TestHost {
    fn new() -> Self {
        Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), interactive: 0, dialog: None, selected: Vec::new(), grips: Vec::new() }
    }

    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }

    /// The plan points of the 3D polylines on a layer (x = easting, y = northing, z).
    fn polylines3d_on(&self, layer: &str) -> Vec<Vec<[f64; 3]>> {
        self.on_layer(layer)
            .into_iter()
            .filter_map(|e| match e {
                EntityType::Polyline3D(p) => Some(p.vertices.iter().map(|v| [v.position.x, v.position.y, v.position.z]).collect()),
                _ => None,
            })
            .collect()
    }
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn selection(&self) -> Vec<Handle> {
        self.selected.clone()
    }
    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.selected = handles.to_vec();
        Ok(())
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
    fn remove_entity(&mut self, handle: Handle) -> bool {
        // A real host drops the entity's XDATA with it.
        self.records.remove(&u64::from(handle));
        self.doc.remove_entity(handle).is_some()
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
    }
    /// The entities with their CIVIL tags, as the host hands them out.
    fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
        Ok(handles
            .iter()
            .map(|h| {
                let mut e = self.doc.get_entity(*h)?.clone();
                if let Some(r) = self.records.get(&u64::from(*h)) {
                    e.common_mut().extended_data.upsert_record(r.clone());
                }
                Some(e)
            })
            .collect())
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
    fn set_plugin_grips(&mut self, _plugin_id: &str, grips: Vec<ocs_plugin_api::host::PluginGrip>) -> Result<(), String> {
        // As the host does (`src/plugin/grip_points.rs`, `declare`): one id
        // twice refuses the whole batch and the old grips stay.
        let mut seen = std::collections::HashSet::new();
        if let Some(twice) = grips.iter().find(|g| !seen.insert(g.grip_id)) {
            let e = format!("grip id {} declared twice in one batch", twice.grip_id);
            self.errors.push(e.clone());
            return Err(e);
        }
        self.grips = grips;
        Ok(())
    }
    fn push_error(&mut self, msg: &str) {
        self.errors.push(msg.into());
    }
    fn start_interactive(&mut self, command: Box<dyn InteractiveCommand>) {
        self.interactive += 1;
        self.dialog = Some(command);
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
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt14");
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

/// A flat TIN at `z` over a rectangle wide enough for the corridor and pad.
fn flat_surface(name: &str, z: f64) -> SurfaceData {
    let pts = [(-50.0, -400.0), (-50.0, 400.0), (500.0, -400.0), (500.0, 400.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A project with the north-running "Main Road" 100 m long, its flat "FG"
/// design profile at 100, and the flat surface "EG" at `z`.
fn hunt_project(tag: &str, z: f64) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("EG", z)).unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "Main Road".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)],
        ..Default::default()
    })
    .unwrap();
    p
}

/// A project whose "Main Road" runs 500 m north and then 45° right on
/// R 200 (the superelevated curve of the engine tests), with "FG" flat at
/// 100 over its whole length.
fn curved_project(tag: &str) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("EG", 99.0)).unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, 500.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "Main Road".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(2000.0, 100.0)],
        ..Default::default()
    })
    .unwrap();
    p
}

/// A composer copy of a half-road saved into the project: `lane` m at -2 %
/// from the origin, a shoulder of `shoulder` m at -4 % when above 0, a
/// daylight at `daylight` % cut/fill when given, and pavement `depth` m deep
/// with the `DATUM` link when above 0. The assembly places the left piece
/// and its mirror on the right.
pub(super) fn save_assembly(p: &Project, name: &str, lane: f64, shoulder: f64, depth: f64, daylight: Option<(f64, f64)>) {
    use civil_engine::subassembly::*;
    let pt = |name: &str, code: &str, from: Option<&str>, rule: RuleTemplate| PointTemplate { rme: Vec::new(),
        name: name.into(),
        codes: vec![code.into()],
        line_by_name: false,
        from: from.map(str::to_owned),
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    };
    let link = |from: &str, to: &str, code: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec![code.into()], mark: Mark::Always, auxiliary: false };
    let mut points = vec![PointTemplate {
        superelevation: true,
        ..pt("E", "ETW", None, RuleTemplate::WidthSlope { width: ParamValue::Number(lane), slope: ParamValue::Number(-2.0) })
    }];
    let mut links = vec![link("Origin", "E", "Top")];
    let mut last = "E";
    if shoulder > 0.0 {
        points.push(PointTemplate {
            shoulder: true,
            ..pt("S", "EPS", Some("E"), RuleTemplate::WidthSlope { width: ParamValue::Number(shoulder), slope: ParamValue::Number(-4.0) })
        });
        links.push(link("E", "S", "Top"));
        last = "S";
    }
    if let Some((cut, fill)) = daylight {
        points.push(pt("D", "DL", Some(last), RuleTemplate::SlopeToSurface { cut: ParamValue::Number(cut), fill: ParamValue::Number(fill) }));
        links.push(link(last, "D", "Top"));
    }
    let mut shapes = Vec::new();
    if depth > 0.0 {
        let down = || RuleTemplate::Depth { depth: ParamValue::Number(depth) };
        points.push(pt("EB", "ETWB", Some("E"), down()));
        points.push(pt("PB", "PB", None, down()));
        links.extend([link("E", "EB", "Top"), link("EB", "PB", "DATUM"), link("Origin", "PB", "Top")]);
        shapes.push(ShapeTemplate { rme: Vec::new(), name: "Pave".into(), code: Some("Pavement".into()), points: vec!["Origin".into(), "E".into(), "EB".into(), "PB".into()], look: None });
    }
    let sub = Subassembly {
        version: VERSION,
        name: format!("{name} Lane"),
        side: civil_engine::corridor::Side::Left,
        parameters: Vec::new(),
        targets: Vec::new(),
        geometry: Vec::new(),
        points,
        links,
        shapes,
        logic: None,
    };
    let file = AssemblyFile {
        version: ASSEMBLY_VERSION,
        name: name.into(),
        pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror: true }],
    };
    let dir = p.dir.join("composer");
    sub.save(&dir.join("subassemblies").join(format!("{name} Lane.json"))).unwrap();
    file.save(&dir.join("assemblies").join(format!("{name}.json"))).unwrap();
}

/// The project's corridor `name`, as a fresh open reads it.
fn corridor_of(p: &Project, name: &str) -> CorridorData {
    p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(name)).unwrap_or_else(|| panic!("no corridor {name}: {:?}", p.corridors()))
}

/// The corridor built from the project's files, as a rebuild places it.
fn built(p: &Project, c: &CorridorData) -> Vec<civil_engine::corridor::CorridorSection> {
    let a = Alignment::new(&p.alignment(&c.alignment).unwrap()).unwrap();
    let surfaces = p.surfaces();
    let inp = p.core().corridor_inputs(c, &surfaces).unwrap();
    inp.build(&a, c).unwrap()
}

/// Every drawn entity's coordinates are finite (no NaN or infinity).
fn assert_entities_finite(host: &TestHost) {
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
            EntityType::Polyline3D(p) => {
                for v in &p.vertices {
                    assert!(v.position.x.is_finite() && v.position.y.is_finite() && v.position.z.is_finite(), "3d polyline {v:?}");
                }
            }
            EntityType::Text(t) => {
                assert!(t.insertion_point.x.is_finite() && t.insertion_point.y.is_finite(), "text {:?}", t.value);
                assert!(!t.value.contains("NaN") && !t.value.contains("inf"), "text {:?}", t.value);
            }
            EntityType::Circle(c) => {
                assert!(c.center.x.is_finite() && c.center.y.is_finite() && c.radius.is_finite(), "circle {c:?}");
            }
            _ => {}
        }
    }
}

/// The last error a command left contains `want` (the wrapper prefixes it
/// with `Civil-OCS: `).
fn assert_err(host: &mut TestHost, want: &str) {
    let e = host.errors.last().unwrap_or_else(|| panic!("no error, wanted {want:?}")).clone();
    host.errors.clear();
    assert!(e.contains(want), "{e:?} does not contain {want:?}");
}

/// A closed lightweight square pad footprint at `z`, added to the drawing.
fn add_pad(host: &mut TestHost, z: f64, side: f64) -> Handle {
    let mut lw = LwPolyline::new();
    for (x, y) in [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
    }
    lw.elevation = z;
    lw.is_closed = true;
    host.add_entity(EntityType::LwPolyline(lw))
}

// --- RD_CORRIDOR ---

#[test]
fn corridor_command_builds_a_road_through_a_load() {
    let p = hunt_project("hunt14-cor", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.3, None);
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Create Corridor"]);
    let info = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
    assert!(host.infos.last().unwrap().contains("Next: Road Design › Cross Sections › Section Viewer at a Picked Station; Road Design › Corridors › Corridor Surface"), "the closing line names the next step: {:?}", host.infos.last());
    assert!(info.contains("Created corridor 'Main Road' on 'Main Road': 5 stations."), "{info}");
    // The saved corridor: its alignment, profile, assembly, target surface,
    // frequency, and no regions (one over the whole alignment).
    let p = reloaded(&p);
    let c = corridor_of(&p, "Main Road");
    assert_eq!((c.alignment.as_str(), c.profile.as_str(), c.assembly.as_str()), ("Main Road", "FG", "Road"));
    assert_eq!((c.surface.as_deref(), c.frequency), (Some("EG"), 25.0));
    assert!(c.regions.is_empty());
    // Drawn: one 3D polyline per feature line and per frequency section; the
    // section polylines are at the profile's elevation.
    let sections = host.polylines3d_on(crate::sview::LAYER_CORR_SECT);
    assert_eq!(sections.len(), 5);
    for (k, s) in sections.iter().enumerate() {
        let station = if k == 4 { 100.0 } else { k as f64 * 25.0 };
        assert!(s.iter().all(|v| (v[1] - station).abs() < 1e-6), "{s:?}");
        // A flat profile at 100 and the hand section from 99.63 (the
        // pavement bottom) to 100.
        assert!(s.iter().all(|v| (99.6..=100.0 + 1e-9).contains(&v[2])), "{s:?}");
    }
    let feats = host.polylines3d_on(crate::sview::LAYER_CORR_FEAT);
    assert_eq!(feats.len(), 9, "Origin, ETW, EPS, ETWB and PB per side");
    assert!(feats.iter().all(|f| f.len() == 5));
    assert_entities_finite(&host);
    // The hand points survive: each frequency section runs from easting
    // -5 (EPS_L at offset -5) to +5, at the profile's elevation.
    let s = &sections[0];
    let xs: Vec<f64> = s.iter().map(|v| v[0]).collect();
    assert!(xs.first().unwrap() < &-4.9 && xs.last().unwrap() > &4.9, "{xs:?}");

    // Changing the frequency replaces the corridor and its drawing.
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=50 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("3 stations")), "{:?}", host.infos);
    assert_eq!(reloaded(&p).corridors().len(), 1, "the same corridor is updated, not duplicated");
    assert_eq!(corridor_of(&reloaded(&p), "Main Road").frequency, 50.0);
    assert_eq!(host.polylines3d_on(crate::sview::LAYER_CORR_SECT).len(), 3);
    // An update keeps the target surface it was not told to change.
    assert_eq!(corridor_of(&reloaded(&p), "Main Road").surface.as_deref(), Some("EG"));

    // A single build with no SURF and a daylight assembly: the daylights
    // are left out and the message says why.
    save_assembly(&p, "CutFill", 3.5, 1.5, 0.0, Some((50.0, 100.0 / 3.0)));
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=CutFill NAME=CutFill Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("no target surface, so daylights are left out")), "{:?}", host.infos);
    let c = corridor_of(&reloaded(&p), "CutFill");
    let secs = built(&reloaded(&p), &c);
    assert!(secs.iter().all(|s| s.placed.get("DL_R").is_none() && s.placed.get("DL_L").is_none()));
    let dl = host.polylines3d_on(crate::sview::LAYER_CORR_FEAT);
    assert!(dl.iter().all(|f| f.iter().all(|v| v[2].is_finite())));
    assert_entities_finite(&host);
}

#[test]
fn corridor_command_regions_and_targets_through_a_load() {
    let p = hunt_project("hunt14-reg", 99.0);
    save_assembly(&p, "Road", 3.5, 0.0, 0.0, None);
    save_assembly(&p, "Wide", 5.0, 0.0, 0.0, None);
    // A target alignment 4 m east of the road, from station 0 to 100.
    let edge = AlignmentData {
        name: Some("Edge".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.0, 4.0), None), Pi::new(Point::new(100.0, 4.0), None)]).unwrap(),
        ..Default::default()
    };
    p.save_alignment(&edge).unwrap();
    let mut host = TestHost::new();
    with_config(
        &p,
        || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road TARGET=ETW_R:Edge REGION=0:40:Road:10 REGION=40:60:- REGION=60:100:Wide Main Road"),
    );
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.clone();
    assert!(info.iter().any(|l| l.contains("Region 0+000.00 to 0+040.00: Road, every 10 m")), "{info:?}");
    assert!(info.iter().any(|l| l.contains("Region 0+060.00 to 0+100.00: Wide")), "{info:?}");
    assert!(info.iter().any(|l| l.contains("Created corridor 'Main Road' on 'Main Road': 10 stations; no target surface")), "{info:?}");
    // The saved regions, target and assembly.
    let p = reloaded(&p);
    let c = corridor_of(&p, "Main Road");
    assert_eq!(c.targets.len(), 1);
    assert_eq!((c.targets[0].point.as_str(), c.targets[0].alignment.as_str()), ("ETW_R", "Edge"));
    assert_eq!(c.regions.iter().map(|r| (r.start, r.end, r.assembly.as_str(), r.frequency)).collect::<Vec<_>>(), [(0.0, 40.0, "Road", Some(10.0)), (60.0, 100.0, "Wide", None)]);
    // Hand stations: every 10 m to 40, then the gap, then every 10 m again
    // (the corridor's default frequency, which the unstated region uses).
    let secs = built(&p, &c);
    assert_eq!(secs.iter().map(|s| s.station).collect::<Vec<_>>(), [0.0, 10.0, 20.0, 30.0, 40.0, 60.0, 70.0, 80.0, 90.0, 100.0]);
    for s in &secs {
        let wide = s.station >= 60.0;
        // The width target reaches 4 m on the right from station 0 to 100;
        // the lane is 3.5 or 5 m as the region says.
        assert!((s.placed.get("ETW_R").unwrap().0 - 4.0).abs() < 1e-7, "{}: {:?}", s.station, s.placed.get("ETW_R"));
        assert!((s.placed.get("ETW_L").unwrap().0 + if wide { 5.0 } else { 3.5 }).abs() < 1e-9, "{}", s.station);
        assert_eq!(s.gap_before, s.station == 60.0);
    }
    // Drawn: the gap breaks the feature lines and the sections.
    let sections = host.polylines3d_on(crate::sview::LAYER_CORR_SECT);
    assert_eq!(sections.len(), 10);
    assert!(sections.iter().all(|s| s.iter().all(|v| (99.9..=100.0 + 1e-9).contains(&v[2]))));
    assert_entities_finite(&host);

    // Re-running with REGION=- goes back to one region of the whole line.
    with_config(&p, || super::corridor(&mut host, "REGION=- Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p2 = reloaded(&p);
    let c = corridor_of(&p2, "Main Road");
    assert!(c.regions.is_empty());
    assert_eq!(built(&p2, &c).len(), 11, "every 10 m");
}

#[test]
fn corridor_surf_command_makes_the_top_and_datum_surfaces() {
    let p = hunt_project("hunt14-surf", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.3, None);
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::corridor_surf(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("surface 'Main Road Top' from corridor 'Main Road'"), "{:?}", host.infos.last());
    // The saved surface is the corridor's top, hand elevations.
    let p = reloaded(&p);
    let top = p.surface_stored("Main Road Top").unwrap();
    assert!(matches!(&top.definition, Definition::Corridor { corridor, code: None, .. } if corridor == "Main Road"));
    assert!(top.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    let at = |n: f64, e: f64| top.tin.elevation_at(Point::new(n, e)).unwrap();
    // Lane 3.5 at -2 %: ETW at 99.93; shoulder 1.5 at -4 %: EPS at 99.89.
    assert!((at(50.0, 0.0) - 100.0).abs() < 1e-9);
    assert!((at(50.0, 3.5) - 99.93).abs() < 1e-9);
    assert!((at(50.0, 5.0) - 99.87).abs() < 1e-9);
    assert!((at(50.0, -5.0) - 99.87).abs() < 1e-9);
    assert!(top.tin.elevation_at(Point::new(50.0, 5.5)).is_none());
    // Its volume against EG (1 m below the grade) is the section's area
    // (9.455 m²) × 100 m = 945.5 m³.
    let (cut, fill, area) = civil_engine::surface::tin_volume(&p.surface_stored("EG").unwrap().tin, &top.tin);
    assert!(cut.abs() < 1e-9, "{cut}");
    assert!((fill - 945.5).abs() < 1e-6, "{fill}");
    assert!((area - 1000.0).abs() < 1e-6, "{area}");
    // The volume command prints the same, to its one decimal.
    with_config(&p, || super::surf_volume(&mut host, "EG Main_Road_Top"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let msg = host.infos.last().unwrap();
    assert!(msg.contains("fill 945.5 m³"), "{msg}");
    assert!(msg.contains("over 1000.0 m²"), "{msg}");

    // The datum surface (pavement bottom): the volume between it and the
    // top is 2 × 3.5 × 0.3 × 100 = 210 m³.
    with_config(&p, || super::corridor_surf(&mut host, "CODE=DATUM NAME=Road_Datum Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let datum = p.surface_stored("Road Datum").unwrap();
    assert!(matches!(&datum.definition, Definition::Corridor { code: Some(c), .. } if c == "DATUM"));
    let (cut, fill, area) = civil_engine::surface::tin_volume(&datum.tin, &top.tin);
    assert!(cut.abs() < 1e-9, "{cut}");
    assert!((fill - 210.0).abs() < 1e-6, "{fill}");
    assert!((area - 700.0).abs() < 1e-6, "{area}");
    // Re-running CODE=DATUM under the same NAME replaces it.
    with_config(&p, || super::corridor_surf(&mut host, "CODE=DATUM NAME=Road_Datum Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).surfaces().len(), 3, "EG, the top and the datum");

    // An assembly without pavement leaves no DATUM code: a rebuild keeps the
    // old surface and says which code is gone.
    save_assembly(&p, "Plain", 3.5, 1.5, 0.0, None);
    p.save_corridor(&CorridorData { assembly: "Plain".into(), ..corridor_of(&p, "Main Road") }).unwrap();
    with_config(&p, || super::corridor(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("link code 'DATUM' is gone")), "{:?}", host.infos);
    let p = reloaded(&p);
    assert!(p.surface_stored("Road Datum").is_ok(), "the old datum surface is kept");
    assert!((p.surface_stored("Main Road Top").unwrap().tin.elevation_at(Point::new(50.0, 0.0)).unwrap() - 100.0).abs() < 1e-9);

    // Refusals name what is missing or bad.
    with_config(&p, || super::corridor_surf(&mut host, "CODE=Nowhere Main Road"));
    assert_err(&mut host, "has no link code 'Nowhere' (codes: TOP)");
    with_config(&p, || super::corridor_surf(&mut host, "CODE=TOP NAME=EG Main Road"));
    assert_err(&mut host, "is the corridor's own target surface");
    with_config(&p, || super::corridor_surf(&mut host, "BOUNDARY=Nowhere Main Road"));
    assert_err(&mut host, "has no link code 'Nowhere' for its boundary");
    with_config(&p, || super::corridor_surf(&mut host, "OVERHANG=SIDEWAYS Main Road"));
    assert_err(&mut host, "use TOP (top links) or BOTTOM (bottom links)");
    with_config(&p, || super::corridor_surf(&mut host, "Unknown=1 Main Road"));
    assert_err(&mut host, "Unknown option 'UNKNOWN'");
    with_config(&p, || super::corridor_surf(&mut host, "No Corridor"));
    assert_err(&mut host, "No corridor 'No Corridor'");
    assert_entities_finite(&host);
}

/// A damaged profile, assembly or corridor file is named in the refusal, as
/// a damaged surface file already was, instead of being skipped without a
/// word and reading as "none" (task #2361).
#[test]
fn damaged_profile_assembly_and_corridor_files_are_named_in_the_refusals() {
    let p = hunt_project("hunt14-damaged", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    let mut host = TestHost::new();
    let bad = |host: &mut TestHost, args: &str| with_config(&p, || super::corridor(host, args));
    let damage = |path: std::path::PathBuf| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "{ not json").unwrap();
    };
    // The last error names the object and the damaged file beside it
    // (`assert_err` clears the errors, so this checks both on one message).
    let names_both = |host: &TestHost, what: &str, damaged: &str| {
        let e = host.errors.last().unwrap_or_else(|| panic!("no error, wanted {what:?}"));
        assert!(e.contains(what) && e.contains(damaged), "{e:?} does not name {what:?} and {damaged:?}");
    };

    // A profile file that does not parse: named beside the profiles listed.
    damage(p.dir.join("profile").join("Main Road").join("Broken.json"));
    bad(&mut host, "PROFILE=Nope ASSEMBLY=Road Main Road");
    names_both(&host, "No profile named 'Nope'", "Unreadable profile file: profile/Main Road/Broken.json");
    host.errors.clear();

    // A damaged old assembly file (`assembly/<name>.json`).
    damage(p.dir.join("assembly").join("Broken.json"));
    bad(&mut host, "PROFILE=FG ASSEMBLY=Nope Main Road");
    names_both(&host, "No assembly 'Nope'", "Unreadable assembly file: assembly/Broken.json");
    host.errors.clear();

    // A damaged corridor file.
    damage(p.dir.join("corridor").join("Broken.json"));
    with_config(&p, || super::corr_delete(&mut host, "Broken"));
    names_both(&host, "No corridor named 'Broken'", "Unreadable corridor file: corridor/Broken.json");
}

#[test]
fn corridor_command_refusals_name_the_reason_and_write_nothing() {
    let p = hunt_project("hunt14-ref", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    let mut host = TestHost::new();
    let bad = |host: &mut TestHost, args: &str| with_config(&p, || super::corridor(host, args));
    bad(&mut host, "PROFILE=Nope ASSEMBLY=Road Main Road");
    assert_err(&mut host, "No profile named 'Nope'");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Nope Main Road");
    assert_err(&mut host, "No assembly 'Nope'");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road SURF=Nope Main Road");
    assert_err(&mut host, "No surface named 'Nope'");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=0 Main Road");
    assert_err(&mut host, "FREQ=0: needs a positive number");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=nan Main Road");
    assert_err(&mut host, "needs a positive number");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road FROM=50 TO=10 Main Road");
    assert_err(&mut host, "TO (0+010.00) must be past FROM (0+050.00)");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road FROM=200 Main Road");
    assert_err(&mut host, "is past the end of the alignment");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road REGION=0:50:Nope Main Road");
    assert_err(&mut host, "No assembly 'Nope'");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road REGION=0:50:Road:0 Main Road");
    assert_err(&mut host, "Region frequency '0': needs a positive number");
    bad(&mut host, "PROFILE=FG ASSEMBLY=Road BOGUS=1 Main Road");
    assert_err(&mut host, "Unknown option 'BOGUS'");
    assert!(reloaded(&p).corridors().is_empty(), "a refusal writes nothing");
    // A corridor made with NAME= is a second corridor on the alignment; the
    // misnamed look-up is refused by name.
    save_assembly(&p, "Other Road", 3.5, 0.0, 0.0, None);
    let mut host2 = TestHost::new();
    with_config(&p, || super::corridor(&mut host2, "PROFILE=FG ASSEMBLY=Other_Road NAME=Second Main Road"));
    assert!(host2.errors.is_empty(), "{:?}", host2.errors);
    assert!(reloaded(&p).corridors().iter().any(|c| c.name == "Second"));
    // A NAME that is blank is refused before writing.
    let mut host3 = TestHost::new();
    with_config(&p, || super::corridor(&mut host3, "PROFILE=FG ASSEMBLY=Road NAME=_ Main Road"));
    assert_err(&mut host3, "NAME=: needs a corridor name");
}

// --- RD_SUPERELEV with a corridor ---

#[test]
fn superelevation_command_feeds_the_corridor_through_a_load() {
    let p = curved_project("hunt14-super");
    save_assembly(&p, "Road", 3.5, 1.0, 0.3, None);
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "SPEED=80 EMAX=6 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap().contains("superelevated: 1 curve, "), "{:?}", host.infos);
    // The saved file has the settings and the curve; the report exists.
    let p = reloaded(&p);
    let f = p.load_super_file("Main Road").expect("the superelevation file");
    assert_eq!((f.settings.design_speed_kmh, f.settings.e_max, f.settings.normal_crown), (80.0, 6.0, 2.0));
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let curves = civil_engine::superelevation::calculate_file(&a, &f).0;
    assert_eq!(curves.len(), 1);
    assert_eq!(curves[0].e_design, 6.0);
    assert!(p.dir.join("reports").join("Main_Road_Superelevation.csv").is_file() || p.dir.join("reports").join("Main Road_Superelevation.csv").is_file());
    // Build the corridor on the reloaded project: full super is 6 % on the
    // right curve's outside (left) and -6 % inside (right).
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let c = corridor_of(&p, "Main Road");
    let secs = built(&p, &c);
    let curve = &curves[0];
    let full = secs.iter().find(|s| s.station >= curve.begin_full_super && s.station <= curve.end_full_super).expect("a section in full super");
    assert!((full.placed.get("ETW_L").unwrap().1 - 0.21).abs() < 1e-9, "{:?}", full.placed.get("ETW_L"));
    assert!((full.placed.get("ETW_R").unwrap().1 + 0.21).abs() < 1e-9, "{:?}", full.placed.get("ETW_R"));
    // A tangent section keeps the normal crown (-2 %).
    let tangent = secs.iter().find(|s| s.station < curve.begin_normal_crown - 20.0).unwrap();
    assert!((tangent.placed.get("ETW_L").unwrap().1 + 0.07).abs() < 1e-9);
    assert_entities_finite(&host);
    // Removing it puts the corridor back at normal crown.
    with_config(&p, || super::super_elev(&mut host, "Main Road -"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("removed the superelevation"), "{:?}", host.infos.last());
    let p = reloaded(&p);
    assert!(p.load_super_file("Main Road").is_none());
    let secs = built(&p, &corridor_of(&p, "Main Road"));
    assert!(secs.iter().all(|s| (s.placed.get("ETW_L").unwrap().1 + 0.07).abs() < 1e-9));
    // Bad settings and corridors on a straight run are refused or warn.
    let mut host2 = TestHost::new();
    with_config(&p, || super::super_elev(&mut host2, "SPEED=10 Main Road"));
    assert_err(&mut host2, "the design speed must be 20 to 130 km/h");
    with_config(&p, || super::super_elev(&mut host2, "EMAX=1 NC=2 Main Road"));
    assert_err(&mut host2, "e max must be more than the normal crown");
}

/// The superelevation window's Save (#2326, design section 10): a corridor
/// built after it uses the very rows the window computed from the file it
/// saved (hand override included), and a corridor that existed is marked out
/// of date by it and rebuilds to the new rows.
#[test]
fn a_corridor_built_after_the_window_save_gets_the_window_rows_and_a_marked_one_rebuilds() {
    use civil_engine::superelevation::{calculate_file, CurveOverride, SuperFile};
    let p = curved_project("hunt-super-window-save");
    save_assembly(&p, "Road", 3.5, 1.0, 0.3, None);
    let mut host = TestHost::new();
    // A corridor already exists, built with no superelevation.
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let c = corridor_of(&p, "Main Road");
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let plain = calculate_file(&a, &SuperFile::default()).0;
    assert_eq!(plain.len(), 1);
    // The window saves a file with a hand override of the design e.
    let data = p.alignment_stored("Main Road").unwrap();
    let window = SuperFile { overrides: vec![CurveOverride { curve_start: plain[0].start, e_design: Some(5.0), ..Default::default() }], ..Default::default() };
    civil_engine::history::apply_super(&p.core(), "Main Road", None, &data, &window, "Superelevation window").unwrap();
    let state = civil_engine::corridor_state::read(&p.dir, "Main Road");
    assert!(state.out_of_date.as_deref().is_some_and(|r| r.contains("superelevation window")), "{state:?}");
    // The window's rows are what the saved file makes, and the corridor
    // rebuilt now places its full-super lanes on them (5 % of 3.5 m).
    let rows = calculate_file(&a, &SuperFile { formula: Some(civil_engine::superelevation::SuperFormula::Method5), ..window }).0;
    assert_eq!(rows[0].e_design, 5.0);
    let secs = crate::commands::corridor::rebuild_corridor(&p, &c).unwrap().sections;
    let full = secs.iter().find(|s| s.station >= rows[0].begin_full_super && s.station <= rows[0].end_full_super).expect("a section in full super");
    assert!((full.placed.get("ETW_L").unwrap().1 - 0.175).abs() < 1e-9, "{:?}", full.placed.get("ETW_L"));
    assert!((full.placed.get("ETW_R").unwrap().1 + 0.175).abs() < 1e-9, "{:?}", full.placed.get("ETW_R"));
    // A corridor built by the command after the save agrees with the rebuild.
    let mut host2 = TestHost::new();
    with_config(&p, || super::corridor(&mut host2, "PROFILE=FG ASSEMBLY=Road FREQ=25 NAME=Second Main Road"));
    assert!(host2.errors.is_empty(), "{:?}", host2.errors);
    let p2 = reloaded(&p);
    let again = built(&p2, &corridor_of(&p2, "Second"));
    let full2 = again.iter().find(|s| s.station >= rows[0].begin_full_super && s.station <= rows[0].end_full_super).unwrap();
    assert_eq!(full2.placed.get("ETW_L"), full.placed.get("ETW_L"));
}

/// With the balance on, an unedited table applies as "no changes" (the
/// balanced rows are the base, not the plain ones); a hand edit becomes an
/// override and putting the value back clears it.
#[test]
fn superapply_with_balance_on_compares_against_the_balanced_rows() {
    let p = curved_project("hunt-super-apply-balance");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "BALANCE=on Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let path = p.super_table_path("Main Road");
    let original = std::fs::read_to_string(&path).unwrap();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("no changes"), "{:?}", host.infos.last());
    assert!(reloaded(&p).load_super_file("Main Road").unwrap().overrides.is_empty());
    // Edit the design e.
    let mut lines: Vec<String> = original.lines().map(String::from).collect();
    let mut f: Vec<String> = lines[1].split(',').map(String::from).collect();
    f[3] = "5.000".into();
    lines[1] = f.join(",");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).load_super_file("Main Road").unwrap().overrides.len(), 1);
    // Back to the balanced value: the override goes.
    std::fs::write(&path, &original).unwrap();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p).load_super_file("Main Road").unwrap().overrides.is_empty());
}

/// RD_SUPEREDIT opens the table in a dialog (#2239): an edited table file is
/// shown as it is and said so, an unreadable one is reported, and neither is
/// overwritten before OK.
#[test]
fn super_edit_opens_the_dialog_and_keeps_an_edited_table() {
    let p = curved_project("hunt-tables-in-ocs");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, 1, "the table dialog opens");
    assert!(host.infos.iter().any(|l| l.contains("superelevation table of 'Main Road'")), "{:?}", host.infos);
    let path = p.super_table_path("Main Road");
    // An edit in the file is shown as it is, and said so; not overwritten.
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut f: Vec<String> = lines[1].split(',').map(String::from).collect();
    f[3] = "4.500".into();
    lines[1] = f.join(",");
    let edited = lines.join("\n") + "\n";
    std::fs::write(&path, &edited).unwrap();
    host.infos.clear();
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("changes not applied yet; they are shown")), "{:?}", host.infos);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited, "the edit is kept");
    // An unreadable file is reported and kept too.
    std::fs::write(&path, "garbage").unwrap();
    host.infos.clear();
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("cannot be read")), "{:?}", host.infos);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "garbage");
}

/// The table dialog's rows and a Superelevation window Save in another
/// process (#2476): OK does not apply the rows it showed over the window's
/// change. The dialog keeps itself open with the current rows, writes no
/// table file, and its dispatch line carries the fingerprint the apply
/// checks, so a stale line is refused even outside the dialog.
#[test]
fn a_super_table_dialog_does_not_apply_rows_over_a_change_made_meanwhile() {
    use civil_engine::superelevation::{calculate_file, CurveOverride};
    let p = curved_project("hunt-super-dialog-race");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let old_expect = super::source_fingerprint(&[p.core().alignment_path("Main Road"), p.core().super_path("Main Road")]);
    let mut host = TestHost::new();
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut d = host.dialog.take().expect("the superelevation table dialog");
    let dialog_rows = |d: &dyn InteractiveCommand| -> Vec<Vec<String>> {
        let def = d.modal_dialog().expect("the dialog is offered");
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, rows, .. } if id == "table" => Some(rows.clone()),
                _ => None,
            })
            .expect("the table")
    };
    let submit = |rows: Vec<Vec<String>>| DialogResponse::Submitted([("table".to_string(), DialogValue::Table(rows))].into_iter().collect());
    let rows = dialog_rows(d.as_ref());
    let csv = std::fs::read_to_string(p.super_table_path("Main Road")).unwrap();
    // The window saves a hand override while the dialog waits: Level Crown
    // 5 m later.
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let mut file = p.load_super_file("Main Road").unwrap();
    let (curves, _) = calculate_file(&a, &file);
    let (start, level) = (curves[0].start, curves[0].stations()[1]);
    let hand = CurveOverride { curve_start: start, stations: [None, Some(level + 5.0), None, None, None, None, None, None], e_design: None };
    file.overrides = vec![hand.clone()];
    p.save_super_file("Main Road", &file).unwrap();
    // OK with the rows on screen: kept open, nothing written or applied.
    assert!(matches!(d.on_dialog_response(submit(rows.clone())), CommandStep::NeedPoint));
    assert!(d.prompt().contains("changed while this dialog was open"), "{}", d.prompt());
    assert_eq!(p.load_super_file("Main Road").unwrap(), file, "the window's save is kept");
    assert_eq!(std::fs::read_to_string(p.super_table_path("Main Road")).unwrap(), csv, "the table file is not rewritten with the stale rows");
    let current = dialog_rows(d.as_ref());
    assert_ne!(current, rows, "the current rows replace the ones on screen");
    assert_eq!(current, crate::supertable::rows(&a, &calculate_file(&a, &file).0));
    // OK again, with the current rows: the dispatch carries the new
    // fingerprint and applies cleanly.
    let CommandStep::Dispatch(line) = d.on_dialog_response(submit(current)) else { panic!("the second OK applies") };
    assert!(line.starts_with("RD_SUPERAPPLY Main Road EXPECT="), "{line}");
    let mut host = TestHost::new();
    with_config(&p, || super::super_apply(&mut host, line.strip_prefix("RD_SUPERAPPLY ").unwrap()));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("no changes"), "{:?}", host.infos.last());
    // The old fingerprint (a line kept from before the change) is refused.
    let mut host = TestHost::new();
    with_config(&p, || super::super_apply(&mut host, &format!("Main Road EXPECT={old_expect}")));
    assert!(host.errors.iter().any(|e| e.contains("changed while its table was open")), "{:?}", host.errors);
    assert_eq!(p.load_super_file("Main Road").unwrap().overrides, vec![hand], "the refusal changed nothing");
}

/// The superelevation cells show 3 decimals but the stored override keeps
/// its exact value (#2275): a no-edit OK applies nothing and does not save
/// the rounded value.
#[test]
fn super_apply_keeps_the_exact_override_value_when_nothing_is_edited() {
    let p = curved_project("hunt-super-exact");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let path = p.super_table_path("Main Road");
    // Hand-edit e with more decimals than the table shows.
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut f: Vec<String> = lines[1].split(',').map(String::from).collect();
    f[3] = "5.123456".into();
    lines[1] = f.join(",");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let saved = reloaded(&p).load_super_file("Main Road").unwrap();
    assert_eq!(saved.overrides[0].e_design, Some(5.123456));
    // Opening the table and applying it as it is keeps the exact override.
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("no changes")), "{:?}", host.infos);
    assert_eq!(reloaded(&p).load_super_file("Main Road").unwrap().overrides, saved.overrides, "the exact value is kept");
}

/// A superelevation table older than the alignment is stale, not an edit
/// (#2275): RD_SUPEREDIT shows the current rows and says so, the file is
/// kept until OK, and applying it neither reverts nor saves anything.
#[test]
fn super_edit_shows_current_rows_for_a_stale_table_and_keeps_it_until_ok() {
    let p = curved_project("hunt-super-stale");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let path = p.super_table_path("Main Road");
    let exported = std::fs::read_to_string(&path).unwrap();
    // An alignment edit (here a wider curve) changes the rows: its file is
    // newer than the table.
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(250.0)), Pi::new(Point::new(1000.0, 500.0), None)];
    let mut data = p.alignment("Main Road").unwrap();
    data.coord_geom = from_pis(&pis).unwrap();
    p.save_alignment(&data).unwrap();
    let f = std::fs::File::options().write(true).open(&path).unwrap();
    f.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))).unwrap();
    drop(f);
    let mut host = TestHost::new();
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("older than the alignment")), "{:?}", host.infos);
    assert!(!host.infos.iter().any(|l| l.contains("changes not applied")), "{:?}", host.infos);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), exported, "the stale file is kept until OK");
    // A typed apply on the stale table would revert the edit: refused.
    let mut host = TestHost::new();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.iter().any(|e| e.contains("older than the alignment")), "{:?}", host.errors);
    assert!(reloaded(&p).load_super_file("Main Road").unwrap().overrides.is_empty());
    // The dialog shows the current rows and says why; its OK rewrites the
    // file with them, and applying that finds nothing to change.
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let file = p.load_super_file("Main Road").unwrap();
    let (curves, _) = civil_engine::superelevation::calculate_file(&a, &file);
    let (rows, notice) = super::super_rows_to_open(&mut host, &p, &a, "Main Road", &path, &curves).unwrap();
    assert!(notice.as_deref().unwrap_or("").contains("older than the alignment"), "{notice:?}");
    let stale = crate::supertable::read(&path, &a).unwrap();
    let stale_cells = crate::supertable::cells(&a, &stale, &curves);
    // The stations start at cell 8 (after Curve, Side, Radius, E and the 4 run
    // lengths); the run cells come from the curves, not the table's stations.
    assert_ne!(rows[0][8], stale_cells[0][8], "the current rows are shown, not the table's");
    crate::supertable::write_rows(&path, &a, &crate::supertable::from_rows(&a, &rows).unwrap(), &curves).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("no changes"), "{:?}", host.infos);
    assert!(reloaded(&p).load_super_file("Main Road").unwrap().overrides.is_empty(), "the alignment edit is not reverted");
}

/// `BALANCE=on` is stored in the file and used by every rebuild; off (the
/// default) leaves the file and the rows as they were; hand overrides apply
/// on top of a balanced row; a bad value is refused.
#[test]
fn superelev_balance_option_is_stored_and_opt_in() {
    let p = curved_project("hunt-super-balance");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let path = p.dir.join("super").join(format!("{}.json", civil_engine::names::file_stem("Main Road")));
    let plain_json = std::fs::read_to_string(&path).unwrap();
    assert!(!plain_json.contains("balance"), "{plain_json}");
    let f = p.load_super_file("Main Road").unwrap();
    assert!(!f.balance);
    // Typing BALANCE=off on a file that is off changes nothing.
    with_config(&p, || super::super_elev(&mut host, "BALANCE=off Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), plain_json);
    // On: stored; the rows are the balanced ones.
    with_config(&p, || super::super_elev(&mut host, "BALANCE=on Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let f = p.load_super_file("Main Road").unwrap();
    assert!(f.balance);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    assert_eq!(civil_engine::superelevation::calculate_file(&a, &f).0, civil_engine::balance::calculate_balanced(&a, &f.settings).0);
    // A later run without the option keeps it on (and the settings it changes).
    with_config(&p, || super::super_elev(&mut host, "EMAX=7 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let f = reloaded(&p).load_super_file("Main Road").unwrap();
    assert!(f.balance && f.settings.e_max == 7.0);
    // Off again: back to the bare-compatible file.
    with_config(&p, || super::super_elev(&mut host, "BALANCE=off EMAX=6 Main Road"));
    let f = reloaded(&p).load_super_file("Main Road").unwrap();
    assert!(!f.balance);
    let mut host2 = TestHost::new();
    with_config(&p, || super::super_elev(&mut host2, "BALANCE=maybe Main Road"));
    assert_err(&mut host2, "BALANCE=maybe: use on or off");
}

/// `RD_SUPERVIEW` draws the project's own rows once at the picked corner,
/// all in one undo step; a rerun replaces the drawing (another corner, other
/// grids), and an alignment with no superelevation is refused.
#[test]
fn superview_draws_replaces_and_refuses() {
    use crate::superview::{LAYER_SUPER_GRID, LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT, LAYER_SUPER_TEXT};
    let p = curved_project("hunt-superview");
    let mut host = TestHost::new();
    with_config(&p, || super::super_view(&mut host, "AT=10:20 Main Road"));
    assert_err(&mut host, "no superelevation");
    assert!(host.doc.entities().next().is_none() && host.undo.is_empty(), "a refusal draws and undoes nothing");
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let before = host.doc.entities().count();
    with_config(&p, || super::super_view(&mut host, "AT=10:20 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Draw Superelevation");
    let n = host.doc.entities().count() - before;
    assert!(n > 20, "{n}");
    for layer in [LAYER_SUPER_GRID, LAYER_SUPER_TEXT, LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT] {
        assert!(!host.on_layer(layer).is_empty(), "{layer}");
        assert!(host.layers.iter().any(|l| l == layer), "layer {layer} made");
    }
    // The rows are the project's: the right lane's polyline is calculate_file's.
    let p = reloaded(&p);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let file = p.load_super_file("Main Road").unwrap();
    let (curves, _) = civil_engine::superelevation::calculate_file(&a, &file);
    let pts = crate::superview::slope_points(&a, &curves, &file.settings);
    let polylines = |h: &TestHost| h.on_layer(LAYER_SUPER_RIGHT).into_iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count();
    let right = host.on_layer(LAYER_SUPER_RIGHT);
    let EntityType::LwPolyline(pl) = right.iter().find(|e| matches!(e, EntityType::LwPolyline(_))).unwrap() else { unreachable!() };
    assert_eq!(pl.vertices.len(), pts.len());
    assert!((pl.vertices[0].location.x - 10.0).abs() < 1e-9, "the corner is the picked x");
    // A rerun for the same alignment replaces: same count, a new corner.
    with_config(&p, || super::super_view(&mut host, "AT=500:-40 VGRID=2 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.iter().filter(|u| *u == "Draw Superelevation").count(), 2);
    assert!(host.doc.entities().count() >= before + 10 && polylines(&host) == 1, "the old drawing is gone");
    let right = host.on_layer(LAYER_SUPER_RIGHT);
    let EntityType::LwPolyline(pl) = right.iter().find(|e| matches!(e, EntityType::LwPolyline(_))).unwrap() else { unreachable!() };
    assert!((pl.vertices[0].location.x - 500.0).abs() < 1e-9);
    // Bad options draw nothing more.
    let count = host.doc.entities().count();
    with_config(&p, || super::super_view(&mut host, "AT=0:0 VSCALE=0 Main Road"));
    assert_err(&mut host, "VSCALE");
    with_config(&p, || super::super_view(&mut host, "AT=0:0 HGRID=0.01 Main Road"));
    assert_err(&mut host, "larger step");
    with_config(&p, || super::super_view(&mut host, "AT=0:0 VGRID=0.001 Main Road"));
    assert_err(&mut host, "slope lines");
    assert_eq!(host.doc.entities().count(), count);
    // No corner: the pick starts; bare with superelevation: the dialog.
    let ints = host.interactive;
    with_config(&p, || super::super_view(&mut host, "Main Road"));
    with_config(&p, || super::super_view(&mut host, ""));
    assert_eq!(host.interactive, ints + 2);
}

/// The drawn view follows the project's rows: a hand override, and the
/// balance switch, each move the lane lines on a rerun. Deleting the
/// alignment erases the view in the same undo step.
#[test]
fn superview_follows_overrides_and_balance_and_dies_with_the_alignment() {
    use crate::superview::{super_view_entities, SUPER_VIEW_LAYERS, LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT};
    let p = curved_project("hunt-superview-rows");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let lanes = |h: &TestHost| -> Vec<Vec<(f64, f64)>> {
        [LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT]
            .iter()
            .map(|l| {
                h.on_layer(l)
                    .iter()
                    .find_map(|e| match e {
                        EntityType::LwPolyline(pl) => Some(pl.vertices.iter().map(|v| (v.location.x, v.location.y)).collect()),
                        _ => None,
                    })
                    .unwrap()
            })
            .collect()
    };
    // What the view must draw for the file as stored now.
    let expected = |p: &Project| -> Vec<Vec<(f64, f64)>> {
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let f = p.load_super_file("Main Road").unwrap();
        let (curves, _) = civil_engine::superelevation::calculate_file(&a, &f);
        let ents = super_view_entities(&a, &curves, &f.settings, [0.0, 0.0], &crate::superview::SuperViewOptions { hgrid: 100.0, vgrid: 1.0, vscale: 10.0, text_height: 2.0, station_format: Default::default() });
        [LAYER_SUPER_LEFT, LAYER_SUPER_RIGHT]
            .iter()
            .map(|l| {
                ents.iter()
                    .find_map(|e| match e {
                        EntityType::LwPolyline(pl) if pl.common.layer == *l => Some(pl.vertices.iter().map(|v| (v.location.x, v.location.y)).collect()),
                        _ => None,
                    })
                    .unwrap()
            })
            .collect()
    };
    let redraw = |host: &mut TestHost, p: &Project| {
        with_config(p, || super::super_view(host, "AT=0:0 HGRID=100 Main Road"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
    };
    redraw(&mut host, &p);
    let plain = lanes(&host);
    assert_eq!(plain, expected(&reloaded(&p)));
    // A hand override of the design e.
    let p = reloaded(&p);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let mut f = p.load_super_file("Main Road").unwrap();
    let (curves, _) = civil_engine::superelevation::calculate_file(&a, &f);
    f.overrides.push(civil_engine::superelevation::CurveOverride { curve_start: curves[0].start, e_design: Some(curves[0].e_design - 1.0), ..Default::default() });
    p.save_super_file("Main Road", &f).unwrap();
    redraw(&mut host, &p);
    let over = lanes(&host);
    assert_ne!(over, plain, "the override moved the line");
    assert_eq!(over, expected(&reloaded(&p)));
    // The balance switch (the override is dropped to compare on its own).
    f.overrides.clear();
    f.balance = true;
    p.save_super_file("Main Road", &f).unwrap();
    redraw(&mut host, &p);
    let balanced = lanes(&host);
    assert_eq!(balanced, expected(&reloaded(&p)));
    assert_ne!(balanced, plain, "BALANCE=on moved the line");
    // Deleting the alignment takes the view with it, in its own undo step.
    assert!(!host.on_layer(LAYER_SUPER_RIGHT).is_empty());
    with_config(&p, || super::align_delete(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    for l in SUPER_VIEW_LAYERS {
        assert!(host.on_layer(l).is_empty(), "{l} cleared");
    }
    assert_eq!(host.undo.last().unwrap(), "Delete Alignment");
}

/// A superelevation file from before Method 5 says once, on its first
/// rebuild, how many curves' design e changes, then records the formula; a
/// later rebuild says nothing.
#[test]
fn a_superelevation_file_without_the_formula_marker_is_noted_once_then_marked() {
    let p = curved_project("hunt-super-marker");
    save_assembly(&p, "Road", 3.5, 1.0, 0.3, None);
    let mut host = TestHost::new();
    // 40 km/h on R 200: Method 5 gives 3.86 %, the old formula 2.84 %.
    with_config(&p, || super::super_elev(&mut host, "SPEED=40 EMAX=6 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // Make the saved file look like one written before the marker.
    let p = reloaded(&p);
    let mut f = p.load_super_file("Main Road").expect("the superelevation file");
    f.formula = None;
    p.save_super_file("Main Road", &f).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let lines: Vec<&String> = host.infos.iter().filter(|l| l.contains("Method 5 changes the design superelevation of 1 curve")).collect();
    assert_eq!(lines.len(), 1, "one line, once: {:?}", host.infos);
    let p = reloaded(&p);
    assert_eq!(
        p.load_super_file("Main Road").unwrap().formula,
        Some(civil_engine::superelevation::SuperFormula::Method5),
        "the rebuild records the formula"
    );
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road Main Road"));
    assert!(host.infos.iter().all(|l| !l.contains("Method 5 changes")), "a marked file is quiet: {:?}", host.infos);
}

// --- RD_PAD, RD_PADRAISE, RD_PADBALANCE, RD_PADVOLUME ---

/// The hand volume of the 40 m square pad in the pad tests: pad, four side
/// strips of width `d = depth × ratio`, and four 6-wedge corner fans at 15°.
fn pad_hand(depth: f64) -> (f64, f64) {
    let (side, d, fan) = (40.0, depth * 2.0, 15.0_f64.to_radians().sin());
    let wedge = 0.5 * d * d * fan;
    let area = side * side + 4.0 * side * d + 4.0 * 6.0 * wedge;
    let volume = side * side * depth + 2.0 * side * d * depth + 4.0 * 6.0 * wedge * depth / 3.0;
    (volume, area)
}

#[test]
fn pad_commands_on_a_plane_through_a_load() {
    let p = hunt_project("hunt14-pad", 98.0);
    let mut host = TestHost::new();
    let h = add_pad(&mut host, 100.0, 40.0);
    let line = format!("NAME=Pad_1 SURF=EG CUT=2 FILL=2 STEP=5 MAXDIST=100 #{:X}", u64::from(h));
    with_config(&p, || super::pad(&mut host, &line));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // Hand values: 40 m square, 2 m above the ground, 2:1: 3873.129 m³ of
    // fill over 2289.693 m², every daylight 4 m out.
    let (volume, area) = pad_hand(2.0);
    assert!((volume - 3873.1288).abs() < 1e-4, "hand formula broken");
    let info = host.infos.last().unwrap();
    assert!(info.contains(&format!("fill {volume:.3} m³")), "{info}");
    assert!(info.contains(&format!("over {area:.3} m²")), "{info}");
    assert!(info.contains("(2:1 cut, 2:1 fill)"), "{info}");
    assert_eq!(host.undo.last().unwrap(), "Create Pad");
    // The saved grading and its surface, through a fresh open.
    let p = reloaded(&p);
    let g = p.grading("Pad 1").unwrap();
    assert_eq!((g.surface.as_str(), g.cut, g.fill, g.step, g.max_dist), ("EG", 2.0, 2.0, 5.0, 100.0));
    assert_eq!(g.footprint.len(), 4);
    let sd = p.surface_stored("Pad 1").unwrap();
    assert!(matches!(&sd.definition, Definition::Grading { grading } if grading == "Pad 1"));
    assert!(sd.tin.vertices.iter().all(|v| v.iter().all(|c| c.is_finite())));
    // The pad top at 100, 2 m out from a side at 99, the daylight at 98.
    let at = |n: f64, e: f64| sd.tin.elevation_at(Point::new(n, e));
    assert!((at(20.0, 20.0).unwrap() - 100.0).abs() < 1e-9);
    assert!((at(20.0, 42.0).unwrap() - 99.0).abs() < 1e-9);
    assert!((at(20.0, 44.0).unwrap() - 98.0).abs() < 1e-9);
    assert!(at(20.0, 45.0).is_none());
    // Drawn: the footprint, the daylight line and a line per projection.
    assert!(!host.on_layer(crate::draw::LAYER_GRAD_FEAT).is_empty());
    assert!(!host.on_layer(crate::draw::LAYER_GRAD_DAYL).is_empty());
    assert!(!host.on_layer(crate::draw::LAYER_GRAD_PROJ).is_empty());
    assert_entities_finite(&host);

    // The volume report agrees, to three decimals.
    with_config(&p, || super::pad_volume(&mut host, "Pad 1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let csv = std::fs::read_to_string(p.dir.join("reports").join("Pad 1_Volume.csv")).unwrap();
    let rows: Vec<&str> = csv.lines().collect();
    assert_eq!(rows[0], "Grading,Surface,CutSlope,FillSlope,Offset,Area,Cut,Fill,CutFactor,FillFactor,AdjustedCut,AdjustedFill,Net (fill positive)");
    let fields: Vec<&str> = rows[1].split(',').collect();
    assert_eq!(&fields[..5], ["Pad 1", "EG", "2", "2", "0.000"]);
    assert_eq!(&fields[5..8], [format!("{area:.3}").as_str(), "0.000", format!("{volume:.3}").as_str()]);
    // Raise it 1 m: every daylight widens to 6 m and the hand prism grows.
    with_config(&p, || super::pad_raise(&mut host, "DZ=1 Pad_1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("moved +1.000 m; offset now +1.000 m")), "{:?}", host.infos);
    let p = reloaded(&p);
    assert!((p.grading("Pad 1").unwrap().raise - 1.0).abs() < 1e-9);
    let (volume3, area3) = pad_hand(3.0);
    let info = host.infos.last().unwrap();
    assert!(info.contains(&format!("fill {volume3:.3} m³")), "{info}");
    assert!(info.contains(&format!("over {area3:.3} m²")), "{info}");
    assert!(info.contains("raised +1.000 m"), "{info}");
    // The list shows the offset.
    with_config(&p, || super::pad(&mut host, "LIST"));
    assert!(host.infos.iter().any(|l| l.contains("Pad 1: to 'EG', 2:1 cut, 2:1 fill") && l.contains("raised +1.000 m")), "{:?}", host.infos);

    // Balance on flat ground: cut = fill only with the pad on the ground, so
    // it moves the 3 m down (from 101 to 98) and the volumes go to zero.
    with_config(&p, || super::pad_balance(&mut host, "Pad_1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let balanced = host.infos.iter().rev().find(|l| l.contains("balanced")).unwrap().clone();
    assert!(balanced.contains("moving it -3.000 m; offset now -2.000 m"), "{balanced}");
    let info = host.infos.last().unwrap();
    assert!(info.contains("raised -2.000 m"), "{info}");
    let p = reloaded(&p);
    assert!((p.grading("Pad 1").unwrap().raise + 2.0).abs() < 1e-3);
    // A factor report, then all pads with a total row.
    with_config(&p, || super::pad_volume(&mut host, "CUT=2 FILL=3 Pad_1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let csv = std::fs::read_to_string(p.dir.join("reports").join("Pad 1_Volume.csv")).unwrap();
    assert!(csv.lines().nth(1).unwrap().contains("2,3,"), "{csv}");
    with_config(&p, || super::pad_volume(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let csv = std::fs::read_to_string(p.dir.join("reports").join("Gradings_Volume.csv")).unwrap();
    assert!(csv.lines().last().unwrap().starts_with("Total,"), "{csv}");
    assert_entities_finite(&host);
}

#[test]
fn pad_command_refusals_name_the_reason_and_write_nothing() {
    let p = hunt_project("hunt14-padref", 98.0);
    let mut host = TestHost::new();
    let h = add_pad(&mut host, 100.0, 40.0);
    let hex = format!("{:X}", u64::from(h));
    let bad = |host: &mut TestHost, args: &str| with_config(&p, || super::pad(host, args));
    bad(&mut host, &format!("NAME=A SURF=Nope #{hex}"));
    assert_err(&mut host, "No surface named 'Nope'");
    bad(&mut host, &format!("NAME=A SURF=EG CUT=0 #{hex}"));
    assert_err(&mut host, "CUT=0: needs a number above 0");
    bad(&mut host, &format!("NAME=A SURF=EG FILL=nan #{hex}"));
    assert_err(&mut host, "needs a number above 0");
    bad(&mut host, &format!("NAME=A SURF=EG STEP=-1 #{hex}"));
    assert_err(&mut host, "STEP=-1: needs a number above 0");
    bad(&mut host, &format!("NAME=A SURF=EG ELEV=nan #{hex}"));
    assert_err(&mut host, "ELEV=nan: needs an elevation");
    bad(&mut host, &format!("NAME=A SURF=EG RAISE=nan #{hex}"));
    assert_err(&mut host, "RAISE=nan: needs a number of metres");
    bad(&mut host, &format!("NAME=A SURF=EG BOGUS=1 #{hex}"));
    assert_err(&mut host, "Unknown option 'BOGUS'");
    bad(&mut host, &format!("NAME=A SURF=EG #{hex}ZZZ"));
    assert_err(&mut host, "bad handle");
    let missing = format!("{:X}", u64::from(h) + 1000);
    bad(&mut host, &format!("NAME=A SURF=EG #{missing}"));
    assert_err(&mut host, "is not in the drawing");
    // A line is not a footprint.
    let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
    let lh = host.add_entity(EntityType::Line(line));
    bad(&mut host, &format!("NAME=A SURF=EG #{:X}", u64::from(lh)));
    assert_err(&mut host, "not a polyline; pick a closed polyline");
    // An open lightweight polyline is refused.
    let mut lw = LwPolyline::new();
    for (x, y) in [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
    }
    let oh = host.add_entity(EntityType::LwPolyline(lw));
    bad(&mut host, &format!("NAME=A SURF=EG #{:X}", u64::from(oh)));
    assert_err(&mut host, "not closed");
    // A footprint at elevation 0 needs ELEV=.
    let zero = add_pad(&mut host, 0.0, 40.0);
    with_config(&p, || super::pad(&mut host, &format!("NAME=Zero SURF=EG #{:X}", u64::from(zero))));
    assert_err(&mut host, "footprint is at elevation 0");
    assert!(reloaded(&p).gradings().is_empty(), "a refusal writes nothing");
    // A grading needs a ground surface (bare, the dialog says so).
    let p2 = crate::project::tests::temp_project("hunt14-padref2");
    let mut host2 = TestHost::new();
    with_config(&p2, || super::pad(&mut host2, ""));
    let e = host2.errors.last().cloned().unwrap_or_default();
    assert_err(&mut host2, "has no surface to grade to");
    assert!(e.contains("New Surface \u{203a} Create Surface"), "{e}");
    // Creating a good pad, then the raise and volume refusals.
    let p = hunt_project("hunt14-padref3", 98.0);
    let mut host3 = TestHost::new();
    let h3 = add_pad(&mut host3, 100.0, 40.0);
    with_config(&p, || super::pad(&mut host3, &format!("NAME=Pad_1 SURF=EG #{:X}", u64::from(h3))));
    assert!(host3.errors.is_empty(), "{:?}", host3.errors);
    let mut host = TestHost::new();
    for (args, want) in [
        ("DZ=0 Pad_1", "a number other than 0"),
        ("DZ=nan Pad_1", "needs a number of metres"),
        ("Pad_1", "Give the change in elevation"),
        ("DZ=1 Nope", "No grading named 'Nope'"),
        ("DZ=1 Pad_1 BOGUS=1", "Unknown option 'BOGUS'"),
    ] {
        with_config(&p, || super::pad_raise(&mut host, args));
        assert_err(&mut host, want);
    }
    for (args, want) in [("FACTOR=0 Pad_1", "needs a factor above 0"), ("FACTOR=nan Pad_1", "needs a factor above 0"), ("Nope", "No grading named 'Nope'")] {
        with_config(&p, || super::pad_balance(&mut host, args));
        assert_err(&mut host, want);
    }
    for (args, want) in [("CUT=-1 Pad_1", "needs a factor of 0 or more"), ("Nope", "No grading named 'Nope'"), ("BOGUS=1", "Unknown option 'BOGUS'")] {
        with_config(&p, || super::pad_volume(&mut host, args));
        assert_err(&mut host, want);
    }
    assert!(reloaded(&p).gradings().len() == 1, "the refusals changed nothing");
    // A volume surface built from the pad's surface blocks the grading's
    // delete too, as it blocks RD_SURFDELETE: the surface goes with the
    // grading.
    with_config(&p, || super::surf_volgrid(&mut host3, "Vol BASE=Pad_1 COMP=EG GRID=5"));
    assert!(host3.errors.is_empty(), "{:?}", host3.errors);
    with_config(&p, || super::pad(&mut host3, "DEL=Pad_1"));
    assert_err(&mut host3, "volume surface 'Vol' (built from it)");
    assert!(reloaded(&p).gradings().len() == 1, "the refused delete changed nothing");
}

// --- Deleted and renamed dependencies ---

#[test]
fn renames_carry_the_corridor_and_its_surfaces() {
    let p = hunt_project("hunt14-ren", 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, Some((50.0, 50.0)));
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=25 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::corridor_surf(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // A surface profile sampled from EG blocks its delete.
    p.save_profile(&ProfileData {
        name: "EGProf".into(),
        alignment: "Main Road".into(),
        desc: None,
        source: Source::Surface { surface: "EG".into(), offset: 0.0 },
        pvis: vec![Pvi::new(0.0, 99.0), Pvi::new(100.0, 99.0)],
        ..Default::default()
    })
    .unwrap();
    with_config(&p, || super::surf_delete(&mut host, "EG"));
    let e = host.errors.last().cloned().unwrap_or_default();
    host.errors.clear();
    assert!(e.contains("is used by corridor 'Main Road' (targets it)"), "{e}");
    assert!(e.contains("surface profile 'EGProf (Main Road)'"), "{e}");
    // Renaming EG carries the corridor's target and the profile's source.
    with_config(&p, || super::surf_rename(&mut host, "EG = Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p2 = reloaded(&p);
    assert_eq!(corridor_of(&p2, "Main Road").surface.as_deref(), Some("Ground"));
    assert!(matches!(&p2.profiles("Main Road").iter().find(|q| q.name == "EGProf").unwrap().source, Source::Surface { surface, .. } if surface == "Ground"));
    // Renaming the design profile carries the corridor's profile.
    with_config(&p2, || super::prof_rename(&mut host, "FG = Final Grade"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p3 = reloaded(&p2);
    assert_eq!(corridor_of(&p3, "Main Road").profile, "Final Grade");
    // Renaming the alignment carries the corridor's alignment.
    with_config(&p3, || super::align_rename(&mut host, "Main Road = Main Avenue"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p4 = reloaded(&p3);
    let c = corridor_of(&p4, "Main Road");
    assert_eq!(c.alignment, "Main Avenue");
    assert_eq!(c.profile, "Final Grade");
    // It still builds from its new names, and the corridor surface follows.
    let secs = built(&p4, &c);
    assert_eq!(secs.len(), 5);
    assert!((secs[0].placed.get("DL_R").unwrap().0 - 6.74).abs() < 1e-7, "{:?}", secs[0].placed.get("DL_R"));
    with_config(&p4, || super::corridor(&mut host, "NAME=Main_Road Main Avenue"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("corridor 'Main Road' on 'Main Avenue'")), "{:?}", host.infos);
    // A ditch mark drawn for the corridor takes its new name too.
    let mark = {
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        line.common.layer = draw::LAYER_DITCH.into();
        host.add_entity(EntityType::Line(line))
    };
    let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
    record.add_value(XDataValue::String("DITCH".into()));
    record.add_value(XDataValue::String("Main Road".into()));
    host.write_record(mark, record);
    // Renaming the corridor carries its corridor surface: its definition,
    // and its name while that is still the one Corridor Surface gave it.
    with_config(&p4, || super::corridor_rename(&mut host, "Main Road = Main Corridor"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let tag = Tag::from_record(host.records.get(&u64::from(mark)).expect("the mark keeps its record")).unwrap();
    assert!(tag.same_as(&Tag::ditch_marks("Main Corridor")), "{tag:?}");
    let p5 = reloaded(&p4);
    assert!(p5.corridors().iter().any(|c| c.name == "Main Corridor"));
    let top = p5.surface_stored("Main Corridor Top").unwrap();
    assert!(matches!(&top.definition, Definition::Corridor { corridor, .. } if corridor == "Main Corridor"));
    // Its delete is refused while that surface is built from it.
    with_config(&p5, || super::corr_delete(&mut host, "Main Corridor"));
    assert_err(&mut host, "is used by corridor surface 'Main Corridor Top' (built from it)");
    // Delete the surface, then the corridor; both move to their deleted
    // folders, and the restore puts the corridor back.
    with_config(&p5, || super::surf_delete(&mut host, "Main Corridor Top"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p5, || super::corr_delete(&mut host, "Main Corridor"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p5).corridors().is_empty());
    with_config(&p5, || super::corr_restore(&mut host, "Main Corridor"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p6 = reloaded(&p5);
    let c = corridor_of(&p6, "Main Corridor");
    assert_eq!((c.alignment.as_str(), c.profile.as_str()), ("Main Avenue", "Final Grade"));
    assert_eq!(built(&p6, &c).len(), 5);
    assert_entities_finite(&host);
}

#[test]
fn deleted_dependencies_are_refused_or_reported() {
    let p = hunt_project("hunt14-del", 98.0);
    save_assembly(&p, "Road", 3.5, 0.0, 0.0, Some((50.0, 50.0)));
    let mut host = TestHost::new();
    let h = add_pad(&mut host, 100.0, 40.0);
    with_config(&p, || super::pad(&mut host, &format!("NAME=Pad_1 SURF=EG #{:X}", u64::from(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // A corridor whose ground is the pad's own surface.
    with_config(&p, || super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road SURF=Pad_1 NAME=On_Pad Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // The pad's delete names the corridor using its surface.
    with_config(&p, || super::pad(&mut host, "DEL=Pad_1"));
    assert_err(&mut host, "'Pad 1' is used by corridor 'On Pad'");
    // A grading graded to the pad's surface also blocks its delete.
    let g = crate::project::GradingData {
        name: "Second".into(),
        footprint: vec![[0.0, 0.0, 100.0], [10.0, 0.0, 100.0], [10.0, 10.0, 100.0], [0.0, 10.0, 100.0]],
        surface: "Pad 1".into(),
        cut: 2.0,
        fill: 2.0,
        step: 5.0,
        max_dist: 100.0,
        elev: None,
        raise: 0.0,
    };
    p.save_grading(&g).unwrap();
    with_config(&p, || super::pad(&mut host, "DEL=Pad_1"));
    assert_err(&mut host, "grading 'Second'");
    // Deleting the corridor first frees it.
    with_config(&p, || super::corr_delete(&mut host, "On Pad"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    p.delete_grading("Second").unwrap();
    with_config(&p, || super::pad(&mut host, "DEL=Pad_1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("deleted grading 'Pad 1'"), "{:?}", host.infos.last());
    assert!(reloaded(&p).gradings().is_empty());
    // A corridor that names a deleted surface fails its rebuild with the
    // reason, and its file stays as it was.
    let mut c = CorridorData { name: "Lost".into(), alignment: "Main Road".into(), profile: "FG".into(), assembly: "Road".into(), surface: Some("Gone".into()), start: None, end: None, frequency: 25.0, targets: vec![], elevation_targets: vec![], regions: vec![], slots: Default::default(), curve_frequency: None };
    c.name = "Lost".into();
    p.save_corridor(&c).unwrap();
    let before = std::fs::read_to_string(p.core().corridor_path("Lost")).unwrap();
    let mut host2 = TestHost::new();
    with_config(&p, || super::corridor(&mut host2, "PROFILE=FG ASSEMBLY=Road NAME=Lost Main Road"));
    assert_err(&mut host2, "No surface 'Gone'");
    assert_eq!(std::fs::read_to_string(p.core().corridor_path("Lost")).unwrap(), before, "a failed rebuild leaves the file");
}

/// A saved polyline section samples one surface, so that surface's delete
/// is refused until the section is gone: `RD_SURFDELETE` and `RD_PAD DEL`
/// both name it. (The saved path and view are not read by the dependency
/// check; the handle and surface are.)
#[test]
fn a_polyline_section_blocks_its_surfaces_delete() {
    let p = hunt_project("hunt14-polysect", 98.0);
    p.save_surface(&flat_surface("Clean", 98.0)).unwrap();
    let mut host = TestHost::new();
    let h = add_pad(&mut host, 100.0, 40.0);
    with_config(&p, || super::pad(&mut host, &format!("NAME=Pad_1 SURF=EG #{:X}", u64::from(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // '2A' samples the pad's own surface; '3C' samples a plain one.
    std::fs::write(
        p.dir.join("polysections.json"),
        r#"[{"handle":"2A","surface":"Pad 1"},{"handle":"3C","surface":"Clean"}]"#,
    )
    .unwrap();
    // RD_PAD DEL takes the grading and its surface together, but the section
    // on that surface still blocks it.
    with_config(&p, || super::pad(&mut host, "DEL=Pad_1"));
    assert_err(&mut host, "polyline section '2A' (samples it)");
    assert!(p.grading("Pad 1").is_ok(), "the grading and its surface are kept");
    // RD_SURFDELETE of the plain surface is refused, naming its section.
    with_config(&p, || super::surf_delete(&mut host, "Clean"));
    assert_err(&mut host, "polyline section '3C' (samples it)");
    assert!(p.surface_stored("Clean").is_ok(), "the surface is kept");
}

// --- Bug hunt 19 (#2097): the superelevation chain ---

/// A table written by `RD_SUPEREDIT` and then left alone must not turn into
/// hand overrides because the settings changed after it was written.
#[test]
fn an_untouched_table_is_not_applied_after_the_settings_change() {
    let p = curved_project("hunt19-stale-settings");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "SPEED=80 Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::super_elev(&mut host, "SPEED=60 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.infos.clear();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    eprintln!("errors {:?}\ninfos {:?}", host.errors, host.infos);
    let f = reloaded(&p).load_super_file("Main Road").unwrap();
    eprintln!("overrides {:?}", f.overrides);
    assert!(f.overrides.is_empty(), "the old table became overrides: {:?}", f.overrides);
}

/// The same after the alignment itself is edited: the table is of the old
/// geometry.
#[test]
fn an_untouched_table_is_not_applied_after_the_alignment_moves() {
    let p = curved_project("hunt19-stale-alignment");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut d = p.alignment("Main Road").unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), Some(200.0)), Pi::new(Point::new(1000.0, -500.0), None)];
    d.coord_geom = from_pis(&pis).unwrap();
    p.save_alignment(&d).unwrap();
    // Left turn now; the old table says right.
    host.infos.clear();
    with_config(&p, || super::super_apply(&mut host, "Main Road"));
    eprintln!("errors {:?}\ninfos {:?}", host.errors, host.infos);
    let f = reloaded(&p).load_super_file("Main Road").unwrap();
    eprintln!("overrides {:?}", f.overrides);
    assert!(f.overrides.is_empty(), "the old table became overrides: {:?}", f.overrides);
}

/// A table with edits not yet applied is kept when the settings change, and
/// the command says so.
#[test]
fn an_edited_table_is_kept_when_the_settings_change() {
    let p = curved_project("hunt19-edited-table");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "SPEED=80 Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    let path = p.super_table_path("Main Road");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut f: Vec<String> = lines[1].split(',').map(String::from).collect();
    f[3] = "4.500".into();
    lines[1] = f.join(",");
    let edited = lines.join("\n") + "\n";
    std::fs::write(&path, &edited).unwrap();
    host.infos.clear();
    with_config(&p, || super::super_elev(&mut host, "SPEED=60 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited, "the unapplied edit is kept");
    assert!(host.infos.iter().any(|l| l.contains("edits that were not applied")), "{:?}", host.infos);
    // An untouched table is rewritten, and says so.
    let p = curved_project("hunt19-untouched-table");
    with_config(&p, || super::super_elev(&mut host, "SPEED=80 Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    host.infos.clear();
    with_config(&p, || super::super_elev(&mut host, "SPEED=60 Main Road"));
    assert!(host.infos.iter().any(|l| l.contains("rewritten to the new rows")), "{:?}", host.infos);
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let rows = crate::supertable::read(&p.super_table_path("Main Road"), &a).unwrap();
    assert!(crate::supertable::matches(&rows, &civil_engine::superelevation::calculate_file(&a, &reloaded(&p).load_super_file("Main Road").unwrap()).0));
    // A switch with the same settings and no change in the rows leaves the table alone.
    host.infos.clear();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    assert!(host.infos.iter().all(|l| !l.contains("rewritten") && !l.contains("not applied")), "{:?}", host.infos);
}

/// The table follows its alignment: a rename moves it, a delete takes it to
/// the bin, a Restore brings it back, and removing the superelevation
/// removes it.
#[test]
fn the_super_table_follows_its_alignment() {
    let p = curved_project("hunt19-table-follows");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    with_config(&p, || super::super_edit(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(p.super_table_path("Main Road").is_file());
    with_config(&p, || super::align_rename(&mut host, "Main Road = Avenue"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    assert!(!p.super_table_path("Main Road").exists(), "no orphan under the old name");
    assert!(p.super_table_path("Avenue").is_file() && p.load_super_file("Avenue").is_some());
    let before = std::fs::read_to_string(p.super_table_path("Avenue")).unwrap();
    with_config(&p, || super::align_delete(&mut host, "Avenue"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!p.super_table_path("Avenue").exists(), "a later alignment with this name must not find the old table");
    assert!(p.dir.join("align").join("deleted").join("Avenue.super.csv").is_file());
    // The window's Delete goes through the version history: Restore brings
    // the alignment, its superelevation and its table back.
    std::fs::rename(p.dir.join("align").join("deleted").join("Avenue.json"), p.dir.join("align").join("Avenue.json")).unwrap();
    std::fs::rename(p.dir.join("align").join("deleted").join("Avenue.super.json"), p.dir.join("super").join("Avenue.json")).unwrap();
    std::fs::rename(p.dir.join("align").join("deleted").join("Avenue.super.csv"), p.super_table_path("Avenue")).unwrap();
    let rec = civil_engine::history::apply_delete(&p.core(), "Avenue", "Delete alignment").unwrap();
    assert!(!p.super_table_path("Avenue").exists());
    civil_engine::history::restore(&p.core(), &rec.save.id).unwrap();
    assert_eq!(std::fs::read_to_string(p.super_table_path("Avenue")).unwrap(), before, "Restore brings the table back");
}

/// Hand overrides stay on their curve when BALANCE is switched, and the
/// rows they sit on follow the switch.
#[test]
fn overrides_survive_a_balance_toggle() {
    let p = curved_project("hunt19-balance-toggle");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "BALANCE=on Main Road"));
    let mut f = reloaded(&p).load_super_file("Main Road").unwrap();
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let (rows, _) = civil_engine::superelevation::calculate_file(&a, &f);
    f.overrides = vec![civil_engine::superelevation::CurveOverride { curve_start: rows[0].start, e_design: Some(5.0), ..Default::default() }];
    p.save_super_file("Main Road", &f).unwrap();
    for sw in ["off", "on", "off"] {
        with_config(&p, || super::super_elev(&mut host, &format!("BALANCE={sw} Main Road")));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let f = reloaded(&p).load_super_file("Main Road").unwrap();
        assert_eq!(f.balance, sw == "on");
        assert_eq!(f.overrides.len(), 1, "the override stays with the file");
        let (rows, w) = civil_engine::superelevation::calculate_file(&a, &f);
        assert_eq!(rows[0].e_design, 5.0, "BALANCE={sw}: {w:?}");
        assert!(rows[0].overridden[8]);
    }
}

/// An unreadable superelevation file is not "no superelevation": RD_SUPERELEV
/// refuses and leaves it, instead of writing defaults over its overrides.
#[test]
fn an_unreadable_superelevation_file_is_not_overwritten() {
    let p = curved_project("hunt19-unreadable");
    let mut host = TestHost::new();
    with_config(&p, || super::super_elev(&mut host, "Main Road"));
    let path = p.core().super_path("Main Road");
    std::fs::write(&path, "{ not json").unwrap();
    with_config(&p, || super::super_elev(&mut host, "SPEED=60 Main Road"));
    assert_err(&mut host, "cannot be read");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
}

/// The composer's selected region highlighted at the built width, on this
/// hunt's host and assemblies.
#[path = "region_live_tests.rs"]
mod region_live_tests;

/// `RD_CORRSTYLE` (corridor styles) on this hunt's project and host.
#[path = "corridor_style_tests.rs"]
mod corridor_style_tests;

/// `RD_CORRHATCH` and the plan hatches on this hunt's project and host.
#[path = "corridor_hatch_tests.rs"]
mod corridor_hatch_tests;

/// `RD_CORRREGION` (F1.2) on this hunt's project and host.
#[path = "corridor_region_tests.rs"]
mod corridor_region_tests;

/// The corridor edge grips and `RD_CORREDGE` on this hunt's project and host.
#[path = "edge_grips_tests.rs"]
mod edge_grips_tests;

/// The sample line and section view grips on this hunt's project and host.
#[path = "section_grips_tests.rs"]
mod section_grips_tests;

// Performance on an L101-size corridor (night job 3): `perf_large_tests.rs`.
#[path = "perf_large_tests.rs"]
mod perf_large_tests;
