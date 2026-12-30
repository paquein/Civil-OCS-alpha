// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 11 (#1855): sample lines, section views and the earthwork
//! commands at the command level. The typed bodies (`RD_SAMPLELINES`,
//! `RD_SECTIONVIEWS`, `RD_VOLUMES`, `RD_VOLUMETABLE`) run on a temporary
//! project through a fake host: nothing is drawn and no window opens. The
//! project is written, then reopened from its files before each check, so
//! everything here goes through a save and a load.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::corridor::{CorridorData, Region};
use civil_engine::profile::{Pvi, ProfileData, Source};
use civil_engine::section::SampleLines;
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

    /// The entities on a layer.
    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }

    /// The value of every text entity on a layer.
    fn texts_on(&self, layer: &str) -> Vec<String> {
        self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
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
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt11");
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

/// A flat TIN at `z` over a rectangle wide enough for the sample lines.
fn flat_surface(name: &str, z: f64) -> SurfaceData {
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A flat TIN at `z` over a band of northings (`n0` to `n1`), east −100
/// to 100: wide enough for sample lines, but not for a whole alignment.
fn flat_surface_band(name: &str, z: f64, n0: f64, n1: f64) -> SurfaceData {
    let pts = [(n0, -100.0), (n0, 100.0), (n1, -100.0), (n1, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// "Main Road" (a north-running line `len` m), its flat profile FG at
/// 1 m, a corridor "Main" on the composer copy "Road" and the flat
/// ground surface `old_ground` at 0 m. With `equation`, displayed 0+050
/// becomes 1+150 at internal 50.
fn hunt_project(tag: &str, len: f64, equation: bool) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("old_ground", 0.0)).unwrap();
    crate::project::tests::save_composer_copy(&p, "Road");
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    }
    p.save_alignment(&data).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(len, 1.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
    let c = CorridorData {
        name: "Main".into(),
        alignment: "Main Road".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: Some("old_ground".into()),
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    p.save_corridor(&c).unwrap();
    p
}

fn save_group(p: &Project, name: &str, inc: f64, left: f64, right: f64) {
    let mut g = SampleLines::new(name, "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (inc, inc, inc);
    (g.left, g.right) = (left, right);
    p.save_sample_group(&g).unwrap();
}

/// The CSV of a report, as rows of fields (the header dropped).
fn csv_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.split(',').collect()).collect()
}

fn field(row: &[&str], i: usize) -> f64 {
    let v: f64 = row[i].parse().unwrap_or_else(|_| panic!("{row:?}"));
    assert!(v.is_finite(), "{row:?}");
    v
}

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= 1e-9, "{got} vs hand {want}");
}

// The hand fill area of the composer copy "Road" over flat ground at 0:
// its 3.5 m lane falls at 2 % from the profile's 1 m, so the datum line
// runs from 1.00 m at the centre to 0.93 m at the edge. With nothing on
// the left, fill = (1.00 + 0.93)/2 × 3.5 = 3.3775 m² at every section.
const HAND_FILL_AREA: f64 = 3.3775;

/// Every drawn entity's coordinates are finite (no NaN or infinity from
/// an empty section or a surface edge).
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
            EntityType::Text(t) => {
                assert!(t.insertion_point.x.is_finite() && t.insertion_point.y.is_finite(), "text {:?}", t.value);
            }
            _ => {}
        }
    }
}

// --- RD_SAMPLELINES ---

/// The typed command writes the group, draws its plan lines, and running
/// it again replaces them: a reopened project reads the same group back.
#[test]
fn sample_lines_command_saves_and_redraws_through_a_load() {
    let p = hunt_project("hunt11-sl", 40.0, false);
    let mut host = TestHost::new();
    with_config(&p, || super::sample_lines(&mut host, "NAME=SL INC=10 LEFT=20 RIGHT=20 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Sample Lines"]);
    assert!(host.infos.iter().any(|m| m.contains("created: 5 lines, 20 m left, 20 m right")), "{:?}", host.infos);

    // Reopened from disk: the group is there, with its options.
    let p = reloaded(&p);
    let groups = p.sample_groups("Main Road");
    assert_eq!(groups.len(), 1);
    let g = &groups[0];
    assert_eq!((g.name.as_str(), g.inc_tangent, g.left, g.right, g.at_geometry), ("SL", 10.0, 20.0, 20.0, true));

    // Plan: one polyline and one station label per line, on their layers.
    assert_eq!(host.on_layer(crate::sview::LAYER_SECT_SAMP).len(), 5);
    assert_eq!(host.on_layer(crate::sview::LAYER_SECT_TEXT).len(), 5);
    assert_entities_finite(&host);

    // Running it again erases the first set: no duplicates.
    let before = host.doc.entities().count();
    with_config(&p, || super::sample_lines(&mut host, "NAME=SL LEFT=15 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before, "the old lines were replaced");
    assert_eq!(reloaded(&p).sample_groups("Main Road")[0].left, 15.0);

    // A bad increment is refused and saves nothing.
    let groups_before = p.sample_groups("Main Road");
    with_config(&p, || super::sample_lines(&mut host, "NAME=Bad INC=0 Main Road"));
    assert!(host.errors.last().unwrap().contains("Increment for Line must be positive"), "{:?}", host.errors);
    assert_eq!(p.sample_groups("Main Road"), groups_before);
}

/// Without NAME=, RD_SAMPLELINES makes a new group `<alignment> - SL n`,
/// the first number no group of the alignment uses (case ignored), so a
/// bare run adds a group; a typed NAME= is kept as is.
#[test]
fn sample_lines_without_a_name_take_the_alignments_next_default() {
    let p = hunt_project("hunt-sl-default", 40.0, false);
    let mut host = TestHost::new();
    with_config(&p, || super::sample_lines(&mut host, "INC=10 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("sample line group 'Main Road - SL 1' of 'Main Road' created")) && host.infos.last().unwrap().contains("Next: Road Design › Cross Sections › Section Views › Section Views"), "{:?}", host.infos);
    with_config(&p, || super::sample_lines(&mut host, "INC=20 Main Road"));
    with_config(&p, || super::sample_lines(&mut host, "NAME=main_road_-_sl_3 Main Road"));
    with_config(&p, || super::sample_lines(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut names: Vec<String> = p.sample_groups("Main Road").into_iter().map(|g| g.name).collect();
    names.sort();
    assert_eq!(names, ["Main Road - SL 1", "Main Road - SL 2", "Main Road - SL 4", "main road - sl 3"]);
    // The first run's group kept its own increment: the second made a new one.
    let first = p.sample_groups("Main Road").into_iter().find(|g| g.name == "Main Road - SL 1").unwrap();
    assert_eq!(first.inc_tangent, 10.0);
}

// --- RD_SECTIONVIEWS ---

/// The layout is saved and read back, the views draw every surface, and
/// a redraw after a load leaves one set of entities.
#[test]
fn section_views_command_saves_and_redraws_through_a_load() {
    let p = hunt_project("hunt11-sv", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "COLS=3 AT=100:200 GROUP=SL HGRID=5 VGRID=1 VEXAG=1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Section Views"]);

    // The layout survives a fresh open.
    let p = reloaded(&p);
    let views = p.section_views();
    assert_eq!(views.len(), 1);
    let v = &views[0];
    assert_eq!((v.alignment.as_str(), v.group.as_str(), v.origin, v.columns, v.hgrid, v.vgrid, v.vexag), ("Main Road", "SL", [100.0, 200.0], 3, 5.0, 1.0, 1.0));
    // Five lines in rows of three: five ground polylines (one run each)
    // and a grid with texts, all finite.
    assert_eq!(host.on_layer(crate::sview::LAYER_SECT_EG).len(), 5);
    assert!(!host.on_layer(crate::sview::LAYER_SECT_GRID).is_empty());
    assert!(!host.texts_on(crate::sview::LAYER_SECT_TEXT).is_empty());
    assert_entities_finite(&host);
    let eg: Vec<_> = host.on_layer(crate::sview::LAYER_SECT_EG).into_iter().filter_map(|e| match e { EntityType::LwPolyline(p) => Some(p), _ => None }).collect();
    // Flat ground at 0 m; the view's datum is one grid line under it, so
    // the first row (three views) is at y = origin[1] + 1 = 201, and the
    // second row starts a view height plus the gap lower.
    for pl in &eg[..3] {
        assert!(pl.vertices.iter().all(|p| (p.location.y - 201.0).abs() < 1e-6), "{:?}", pl.vertices[0].location);
    }
    assert!(eg[3..].iter().all(|pl| pl.vertices.iter().all(|p| p.location.y < 201.0)), "{:?}", eg[3].vertices[0].location);

    // Again after a load: the same set, no duplicates.
    let before = host.doc.entities().count();
    with_config(&p, || super::section_views(&mut host, "AT=100:200 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before, "the old views were replaced");

    // A new layout with no corner and no AT asks for the corner and
    // saves nothing.
    let p2 = hunt_project("hunt11-sv2", 40.0, false);
    save_group(&p2, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p2, || super::section_views(&mut host, "GROUP=SL Main Road"));
    assert_eq!(host.interactive, 1);
    assert!(p2.section_views().is_empty());

    // No surfaces: the views are the grid and labels alone, and the
    // message says the project has none.
    let p3 = hunt_project("hunt11-sv3", 40.0, false);
    std::fs::remove_file(p3.dir.join("surface/old_ground.json")).unwrap();
    save_group(&p3, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p3, || super::section_views(&mut host, "AT=0:0 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.on_layer(crate::sview::LAYER_SECT_EG).is_empty());
    assert!(!host.on_layer(crate::sview::LAYER_SECT_GRID).is_empty());
    assert!(host.infos.iter().any(|m| m.contains("with 0 surfaces. Create a surface first: ")), "{:?}", host.infos);
    assert_entities_finite(&host);
}

/// A damaged saved layout or group file is skipped on load (the project
/// still opens), rather than taking the command down with it.
#[test]
fn damaged_section_files_are_skipped_not_fatal() {
    let p = hunt_project("hunt11-damaged", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    std::fs::write(p.dir.join("sectionviews.json"), "{not json").unwrap();
    std::fs::write(p.dir.join("samplelines/Main Road/SL.json"), "[1,2,3]").unwrap();
    assert!(p.section_views().is_empty(), "a damaged layout file reads as none");
    assert!(p.sample_groups("Main Road").is_empty(), "a damaged group file is skipped");
    // The commands still run: volumes now says the group is missing.
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.last().unwrap().contains("has no sample line group"), "{:?}", host.errors);
}

// --- RD_VOLUMES ---

/// A flat prism: the CSV's cut and fill match the hand area at every
/// section and the total, to the CSV's 3-decimal rounding (5e-4 m³).
#[test]
fn volumes_command_matches_a_hand_prism_and_writes_the_csv() {
    let p = hunt_project("hunt11-vol", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.undo.is_empty(), "RD_VOLUMES writes a report, not the drawing");
    // 10 m³ hand area over 40 m: cut 0, fill 3.3775 × 40 = 135.1 m³.
    // One decimal in the message.
    assert!(host.infos.iter().any(|m| m.contains("over 5 sections: cut 0.0 m³, fill 135.1 m³, net +135.1 m³ (fill positive)")), "{:?}", host.infos);
    // Full coverage: no warning line.
    assert!(!host.infos.iter().any(|m| m.contains("have no section") || m.contains("do not cross")), "{:?}", host.infos);

    let path = p.dir.join("reports").join("Main_SL_Volumes.csv");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let rows = csv_rows(&text);
    assert_eq!(rows.len(), 5, "{text}");
    let stations: Vec<f64> = rows.iter().map(|r| hand_station(r[0])).collect();
    assert_eq!(stations, [0.0, 10.0, 20.0, 30.0, 40.0]);
    for (k, r) in rows.iter().enumerate() {
        // The CSV rounds each field to 3 decimals; 1e-3 covers that.
        assert!((field(r, 1) - 0.0).abs() < 1e-3, "cut area {r:?}");
        assert!((field(r, 2) - HAND_FILL_AREA).abs() < 1e-3, "fill area {r:?}");
        assert!((field(r, 3) - 0.0).abs() < 1e-3, "cut {r:?}");
        // The first row is the datum; after it each 10 m segment adds the
        // hand area × 10 to the fill.
        let segment = if k == 0 { 0.0 } else { HAND_FILL_AREA * 10.0 };
        let cum = segment * k as f64;
        assert!((field(r, 4) - segment).abs() < 1e-3, "fill {r:?} vs {segment}");
        assert!((field(r, 5) - 0.0).abs() < 1e-3, "cum cut {r:?}");
        assert!((field(r, 6) - cum).abs() < 1e-3, "cum fill {r:?} vs {cum}");
        assert_eq!(field(r, 7), field(r, 6), "cum net is cum fill minus cum cut (fill positive), and there is no cut {r:?}");
    }
    assert!((field(&rows[4], 6) - 135.1).abs() < 1e-3, "{:?}", rows[4]);
    assert!((field(&rows[4], 7) - 135.1).abs() < 1e-3, "{:?}", rows[4]);

    // Running it again writes the same report, there is no second file.
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert_eq!(csv_rows(&std::fs::read_to_string(&path).unwrap()).len(), 5);
}

/// A frustum: the profile rises 1 m → 3 m, so the fill area grows linearly
/// 3.3775 → 10.3775 m²; average end area is exact for that,
/// (3.3775 + 10.3775)/2 × 40 = 275.1 m³.
#[test]
fn volumes_command_matches_a_hand_frustum() {
    let p = hunt_project("hunt11-frustum", 40.0, false);
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(40.0, 3.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    assert_eq!(rows.len(), 5, "{text}");
    // Fill area = 3.5 × profile elevation − the lane's 0.07 m drop over half
    // its width: 3.5 z − 0.1225.
    let want = [3.3775, 5.1275, 6.8775, 8.6275, 10.3775];
    for (r, w) in rows.iter().zip(&want) {
        assert!((field(r, 2) - w).abs() < 1e-3, "fill area {r:?} vs {w}");
    }
    assert!((field(&rows[4], 6) - 275.1).abs() < 1e-3, "{:?}", rows[4]);
}

/// A station equation is not distance: the same flat prism over a 100 m
/// alignment whose display jumps +100 m must total the true 100 m, not
/// 200 m. The rows still show displayed stations.
#[test]
fn volumes_command_measures_along_the_alignment_not_across_an_equation() {
    let p = hunt_project("hunt11-eq", 100.0, true);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    // Road keeps the multiples inside the gap (golden lcl_ccw_equation),
    // so the group has 21 lines. Every line on the equation point reads as
    // its ahead station (1+150): the back value 0+050 is not a row of its
    // own, and the 11 rows there add no length.
    assert_eq!(rows.len(), 21, "{text}");
    let stations: Vec<f64> = rows.iter().map(|r| hand_station(r[0])).collect();
    assert!(stations.windows(2).all(|w| w[0] <= w[1]), "{stations:?}");
    assert_eq!(stations.iter().filter(|s| (**s - 50.0).abs() < 1e-6).count(), 0, "{stations:?}");
    assert_eq!(stations.iter().filter(|s| (**s - 150.0).abs() < 1e-6).count(), 11, "{stations:?}");
    assert!((field(&rows[20], 6) - HAND_FILL_AREA * 100.0).abs() < 5e-3, "fill total {text}");
    assert_eq!(field(&rows[20], 3), 0.0, "cut total {text}");
}

/// The refusals name what is missing, and no report is written.
#[test]
fn volumes_command_refuses_without_corridor_group_or_surface() {
    let p = hunt_project("hunt11-refuse", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let run = |host: &mut TestHost, args: &str| with_config(&p, || super::volumes(host, args));
    let mut host = TestHost::new();

    // No corridor at all.
    std::fs::remove_file(p.dir.join("corridor/Main.json")).unwrap();
    run(&mut host, "GROUP=SL Main Road");
    assert!(host.errors.last().unwrap().contains("Create a corridor for 'Main Road' first: Road Design › Corridors › Create Corridor."), "{:?}", host.errors);
    let c = CorridorData {
        name: "Main".into(),
        alignment: "Main Road".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: Some("old_ground".into()),
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    p.save_corridor(&c).unwrap();

    // An unknown group, corridor and surface.
    for (args, want) in [
        ("GROUP=Gone CORRIDOR=Main Main Road", "'Main Road' has no sample line group 'Gone'"),
        ("GROUP=SL CORRIDOR=Gone Main Road", "'Main Road' has no corridor 'Gone'"),
        ("GROUP=SL CORRIDOR=Main SURF=Gone Main Road", "No surface 'Gone'"),
    ] {
        run(&mut host, args);
        assert!(host.errors.last().unwrap().contains(want), "{args}: {:?}", host.errors);
    }

    // No SURF and the corridor names no target surface.
    let mut bare = c.clone();
    bare.surface = None;
    p.save_corridor(&bare).unwrap();
    run(&mut host, "GROUP=SL CORRIDOR=Main Main Road");
    assert!(host.errors.last().unwrap().contains("Name the existing ground surface with SURF="), "{:?}", host.errors);
    p.save_corridor(&c).unwrap();

    // A group with one line only (an alignment of no length, or FROM
    // = TO in a damaged file): fewer than two sections.
    let mut one = SampleLines::new("One", "Main Road");
    one.start = Some(10.0);
    one.end = Some(10.0);
    p.save_sample_group(&one).unwrap();
    run(&mut host, "GROUP=One CORRIDOR=Main SURF=old_ground Main Road");
    assert!(host.errors.last().unwrap().contains("Fewer than two sample lines lie on the corridor's profile."), "{:?}", host.errors);

    assert!(!p.dir.join("reports").exists(), "a refusal wrote a report");
}

/// A corridor that covers only part of the sample lines: the lines outside
/// its stations have no section and are left out of the table, and the
/// message says how many there are and where, so a shorter table is not
/// mistaken for a shorter job. The volume spans only the covered stations.
/// The two lines are not neighbours in the group, so each is its own span.
#[test]
fn volumes_command_skips_sample_lines_without_a_section() {
    let p = hunt_project("hunt11-gap", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    (c.start, c.end) = (Some(10.0), Some(30.0));
    p.save_corridor(&c).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    let stations: Vec<f64> = rows.iter().map(|r| hand_station(r[0])).collect();
    assert_eq!(stations, [10.0, 20.0, 30.0], "{text}");
    // 20 m covered: 3.3775 × 20 = 67.55 m³.
    assert!((field(&rows[2], 6) - 67.55).abs() < 1e-3, "{:?}", rows[2]);
    // The message names the two lines left out and their span; the CSV is
    // unchanged.
    let msg = host.infos.iter().find(|m| m.contains("over 3 sections")).expect("the volume message");
    assert!(msg.contains("2 sample lines (0+000.00, 0+040.00) have no section on corridor 'Main' and are left out."), "{msg}");

    // RD_VOLUMETABLE says the same in its message.
    let mut host = TestHost::new();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=0:0 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let msg = host.infos.iter().find(|m| m.contains("volume table with 3 rows")).expect("the table message");
    assert!(msg.contains("have no section on corridor 'Main'"), "{msg}");
}

/// Lines off both ends and one in a gap between regions: each run of
/// consecutive lines is its own span (the ends do not read as one
/// "0+000 to 0+200" span), and the line between regions says it has no
/// section rather than that it lies outside the corridor.
#[test]
fn volumes_command_reports_each_run_of_lines_without_a_section() {
    let p = hunt_project("hunt11-runs", 200.0, false);
    save_group(&p, "SL", 20.0, 20.0, 20.0);
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    c.regions = vec![
        Region { start: 40.0, end: 80.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
        Region { start: 120.0, end: 160.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() },
    ];
    p.save_corridor(&c).unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    // The six lines inside the regions make the sections; the two runs off
    // the ends and the line between the regions are left out.
    let stations: Vec<f64> = rows.iter().map(|r| hand_station(r[0])).collect();
    assert_eq!(stations, [40.0, 60.0, 80.0, 120.0, 140.0, 160.0], "{text}");
    let msg = host.infos.iter().find(|m| m.contains("over 6 sections")).expect("the volume message");
    assert!(msg.contains("5 sample lines (0+000.00 to 0+020.00, 0+100.00, 0+180.00 to 0+200.00) have no section on corridor 'Main' and are left out."), "{msg}");
}

/// Sample lines that never cross the ground surface: no area at all,
/// and a table of zeros rather than an error or a NaN.
#[test]
fn volumes_command_with_no_ground_coverage_is_zero_not_nan() {
    let p = hunt_project("hunt11-nocover", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    // Move the ground far east of every line.
    let pts = [(100.0, 100.0), (100.0, 200.0), (400.0, 100.0), (400.0, 200.0)].iter().map(|&(n, e)| (Point::new(n, e), 0.0)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "old_ground".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    assert_eq!(rows.len(), 5);
    for r in &rows {
        for i in 1..8 {
            assert_eq!(field(r, i), 0.0, "{r:?}");
        }
        assert!(!r.iter().any(|f| f.contains("NaN") || f.contains("inf")), "{r:?}");
    }
    // A zero is not a measured zero here: the message says the lines cross
    // no ground.
    let msg = host.infos.iter().find(|m| m.contains("over 5 sections")).expect("the volume message");
    assert!(msg.contains("5 sample lines (0+000.00 to 0+040.00) do not cross surface 'old_ground'; their areas count as zero."), "{msg}");
}

// --- RD_VOLUMETABLE ---

/// The table draws at the given corner with the CSV's numbers, one undo
/// group, and a redraw after a load leaves one table.
#[test]
fn volume_table_command_draws_and_survives_a_load() {
    let p = hunt_project("hunt11-table", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100:200 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Volume Table"]);
    assert!(host.infos.iter().any(|m| m.contains("volume table with 5 rows")), "{:?}", host.infos);

    // 5 data rows + the header: 1 title + 6 × 8 cells, 7 horizontal and
    // 9 vertical frame lines, all on C-ANNO-TABL.
    let table: Vec<_> = host.on_layer(crate::sview::LAYER_TABLE).to_vec();
    assert_eq!(table.len(), 1 + 6 * 8 + 7 + 9, "{}", table.len());
    let texts = host.texts_on(crate::sview::LAYER_TABLE);
    assert!(texts[0].starts_with("Volumes: Main (SL vs old_ground)"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Station") && texts.iter().any(|t| t == "Cum Net (fill positive)"), "{texts:?}");
    for t in &texts {
        if let Ok(v) = t.parse::<f64>() {
            assert!(v.is_finite(), "{t}");
        }
        assert!(!t.contains("NaN") && !t.contains("inf"), "{t}");
    }
    assert_entities_finite(&host);
    // The upper-left corner is the picked one.
    let line = table.iter().find_map(|e| match e { EntityType::Line(l) => Some(l), _ => None }).unwrap();
    assert_eq!((line.start.x, line.start.y), (100.0, 200.0));

    // A redraw after a load replaces the first table.
    let before = host.doc.entities().count();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100:200 Main Road"));
    assert_eq!(host.doc.entities().count(), before);

    // A bad corner is refused.
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=x:y Main Road"));
    assert!(host.errors.last().unwrap().contains("bad point"), "{:?}", host.errors);
}

/// B4: a drawn table records its inputs in `volumetables.json` and follows
/// a change to its corridor's ground (the refresh every corridor rebuild
/// ends with) and RD_LABELSIZE, in the caller's undo step. A table drawn
/// with no record (an older drawing) is left as drawn, with no error.
#[test]
fn a_recorded_volume_table_follows_rebuilds_and_label_size() {
    let p = hunt_project("hunt11-table-follow", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100:200 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let rec = p.volume_tables();
    assert_eq!(
        rec,
        [crate::sview::VolumeTable { alignment: "Main Road".into(), group: "SL".into(), corridor: "Main".into(), surface: "old_ground".into(), at: [100.0, 200.0] }]
    );
    let first = host.texts_on(crate::sview::LAYER_TABLE);
    let count = host.on_layer(crate::sview::LAYER_TABLE).len();

    // The ground rises 1 m: the refresh redraws the table with new numbers,
    // the same size, at the same corner, and no second table.
    p.save_surface(&flat_surface("old_ground", 1.0)).unwrap();
    with_config(&p, || super::refresh_sections(&mut host, &p, None));
    assert!(host.errors.is_empty() && !host.infos.iter().any(|m| m.contains("not updated")), "{:?} {:?}", host.errors, host.infos);
    let second = host.texts_on(crate::sview::LAYER_TABLE);
    assert_eq!(host.on_layer(crate::sview::LAYER_TABLE).len(), count);
    assert_ne!(second, first, "the table follows the ground");
    assert_eq!(second[0], first[0], "same title");
    // Another alignment's refresh leaves it alone.
    p.save_surface(&flat_surface("old_ground", 2.0)).unwrap();
    with_config(&p, || super::refresh_sections(&mut host, &p, Some("Other")));
    assert_eq!(host.texts_on(crate::sview::LAYER_TABLE), second);

    // RD_LABELSIZE redraws it with bigger text (and the new ground).
    let height = |host: &TestHost| {
        host.on_layer(crate::sview::LAYER_TABLE).iter().find_map(|e| match e { EntityType::Text(t) => Some(t.height), _ => None }).unwrap()
    };
    let h1 = height(&host);
    host.infos.clear();
    with_config(&p, || super::label_size::label_size_in(&mut host, &p, "2")).unwrap();
    assert!((height(&host) - 2.0 * h1).abs() < 1e-9, "{} vs {h1}", height(&host));
    assert_ne!(host.texts_on(crate::sview::LAYER_TABLE), second);
    let msg = host.infos.last().unwrap();
    assert!(msg.contains("1 volume table") && !msg.contains("volume tables drawn before"), "{msg}");
    assert_eq!(host.on_layer(crate::sview::LAYER_TABLE).len(), count);
    assert_eq!(host.undo.last().map(String::as_str), Some("Label Size"));

    // An older drawing: the table is drawn but the project has no record.
    // Nothing redraws it and nothing says an error.
    std::fs::remove_file(p.dir.join("volumetables.json")).unwrap();
    let kept = host.texts_on(crate::sview::LAYER_TABLE);
    p.save_surface(&flat_surface("old_ground", 3.0)).unwrap();
    with_config(&p, || super::refresh_sections(&mut host, &p, None));
    assert!(host.errors.is_empty() && !host.infos.iter().any(|m| m.contains("not updated")), "{:?} {:?}", host.errors, host.infos);
    assert_eq!(host.texts_on(crate::sview::LAYER_TABLE), kept);
    with_config(&p, || super::label_size::label_size_in(&mut host, &p, "1")).unwrap();
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.texts_on(crate::sview::LAYER_TABLE), kept);
    assert!(host.infos.last().unwrap().contains("volume tables drawn before they were recorded"), "{:?}", host.infos.last());
}

// --- Real data ---

/// A copy of the user's FP_CEPA project (it has a corridor and a
/// surface; Cad_Test has neither) with a sample group added to the copy:
/// the real corridor's volumes are finite, non-negative and internally
/// consistent with average end area. The original is never written.
#[test]
fn volumes_on_a_copy_of_a_real_project() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_HUNT_PROJECT").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(&home).join("CivilProjects/FP_CEPA"));
    if !src.join("corridor/Construccion.json").is_file() || !src.join("surface/parq.json").is_file() {
        eprintln!("skipped: no FP_CEPA project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("hunt11-real");
    copy_dir(&src, &root.path().join("FP_CEPA"));
    let p = Project::open(root.path(), "FP_CEPA").unwrap();
    // The project predates composer copies (its assemblies are the old
    // files that are no longer built), so give the copied corridor the test
    // lane. Everything else (alignment, profile, surface, the real ground)
    // is the project's own.
    crate::project::tests::save_composer_copy(&p, "Hunt Lane");
    let mut corridor = p.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case("Construccion")).unwrap();
    corridor.assembly = "Hunt Lane".into();
    p.save_corridor(&corridor).unwrap();
    // A group written to the copy only.
    let mut g = SampleLines::new("Hunt", "Construccion");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=Hunt CORRIDOR=Construccion SURF=parq Construccion"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Construccion_Hunt_Volumes.csv")).unwrap();
    let rows = csv_rows(&text);
    assert!(rows.len() > 10, "{} rows", rows.len());
    let mut last_station = f64::MIN;
    for (k, r) in rows.iter().enumerate() {
        let s = hand_station(r[0]);
        assert!(s >= last_station, "stations ascend {rows:?}");
        last_station = s;
        for i in 1..8 {
            assert!(field(r, i) >= 0.0, "{r:?}");
        }
        if k > 0 {
            let prev = &rows[k - 1];
            let l = s - hand_station(prev[0]);
            let want_cut = (field(prev, 1) + field(r, 1)) / 2.0 * l;
            let want_fill = (field(prev, 2) + field(r, 2)) / 2.0 * l;
            // The areas entering these averages are rounded to 3 decimals,
            // so allow that rounding (5e-4 m² at each end) over the length,
            // plus the volume's own 3-decimal rounding.
            let tol = 1e-3 + 5e-4 * l;
            assert!((field(r, 3) - want_cut).abs() < tol, "cut row {k}: {r:?} vs {want_cut}");
            assert!((field(r, 4) - want_fill).abs() < tol, "fill row {k}: {r:?} vs {want_fill}");
        }
    }
    // The original has no such group or report: only the copy was used.
    assert!(!src.join("samplelines/Construccion/Hunt.json").exists());
    assert!(!src.join("reports/Construccion_Hunt_Volumes.csv").exists());
}

/// `draw::format_station` text back to a number ("1+150.00" → 1150).
fn hand_station(s: &str) -> f64 {
    match s.split_once('+') {
        Some((km, m)) => km.parse::<f64>().unwrap() * 1000.0 + m.parse::<f64>().unwrap(),
        None => s.parse().unwrap(),
    }
}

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


// --- A station stored before an equation puts it in a gap (#1866) ---

/// Give "Main Road" the equation 0+050 → 1+150 at internal 50.
fn add_equation(p: &Project) {
    let mut data = p.alignment("Main Road").unwrap();
    data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    p.save_alignment(&data).unwrap();
}

/// A group's stored ADD and FROM, valid when saved, fall in an equation's
/// gap once the equation is added: the refusal names the group and what to
/// change, and nothing is written or saved.
#[test]
fn stored_group_stations_put_in_a_gap_by_an_equation_name_the_group() {
    let p = hunt_project("hunt11-groupgap", 100.0, false);
    let mut add = SampleLines::new("SL", "Main Road");
    add.extra = vec![60.0];
    p.save_sample_group(&add).unwrap();
    let mut from = SampleLines::new("FR", "Main Road");
    (from.start, from.end) = (Some(60.0), Some(100.0));
    p.save_sample_group(&from).unwrap();
    // Both groups are fine under the stationing they were saved with.
    let a = civil_engine::alignment::Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    for g in p.sample_groups("Main Road") {
        assert!(g.lines(&a).is_ok(), "{} was refused before the equation", g.name);
    }
    add_equation(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    let e = host.errors.last().unwrap();
    assert!(e.contains("Sample line group 'SL'") && e.contains("ADD station 0+060.00"), "{e}");
    // The typed key keeps its command; the equation is named by its button.
    assert!(e.contains("change ADD= (RD_SAMPLELINES)") && e.contains(&format!("or the equation ({})", ribbon_path("RD_ALIGNSTATION"))), "{e}");
    assert!(!p.dir.join("reports").exists(), "a refusal wrote a report");
    with_config(&p, || super::volumes(&mut host, "GROUP=FR CORRIDOR=Main SURF=old_ground Main Road"));
    let e = host.errors.last().unwrap();
    assert!(e.contains("Sample line group 'FR'") && e.contains("FROM station 0+060.00"), "{e}");
    // RD_SAMPLELINES refuses to save over it either, and keeps the group.
    let before = p.sample_groups("Main Road");
    with_config(&p, || super::sample_lines(&mut host, "NAME=SL LEFT=15 Main Road"));
    let e = host.errors.last().unwrap();
    assert!(e.contains("Sample line group 'SL'") && e.contains("ADD station 0+060.00"), "{e}");
    assert_eq!(p.sample_groups("Main Road"), before, "the refused run changed the group");
}

fn corridor_entity_count(host: &TestHost) -> usize {
    crate::sview::CORRIDOR_LAYERS.iter().map(|l| host.on_layer(l).len()).sum()
}

/// A corridor FROM stored before an equation falls in its gap: the typed
/// command refuses, naming the corridor and FROM; a rebuild reports the same
/// and leaves the old corridor drawn.
#[test]
fn stored_corridor_from_put_in_a_gap_by_an_equation_is_named_and_keeps_the_drawing() {
    let p = hunt_project("hunt11-corgap", 100.0, false);
    let mut host = TestHost::new();
    // Drawn as it was (the whole alignment).
    with_config(&p, || super::corridor(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let drawn = corridor_entity_count(&host);
    assert!(drawn > 0, "the corridor drew nothing");
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    (c.start, c.end) = (Some(60.0), Some(100.0));
    p.save_corridor(&c).unwrap();
    add_equation(&p);

    // The typed command refuses before anything is drawn or saved.
    with_config(&p, || super::corridor(&mut host, "NAME=Main Main Road"));
    let e = host.errors.last().unwrap();
    assert!(e.contains("Corridor 'Main': FROM (0+060.00) is in the gap of a station equation (0+050.00 to 0+150.00)"), "{e}");
    assert!(e.contains("change FROM= (RD_CORRIDOR)") && e.contains(&format!("or the equation ({})", ribbon_path("RD_ALIGNSTATION"))), "{e}");
    assert_eq!(p.corridors().into_iter().find(|c| c.name == "Main").unwrap().start, Some(60.0), "a refused run changed the corridor");

    // A rebuild (`*`) reports the same and keeps the old entities.
    with_config(&p, || super::corridor(&mut host, "*"));
    assert!(host.infos.iter().any(|m| m.contains("Main: Corridor 'Main': its FROM station 0+060.00 is in the gap of a station equation")), "{:?}", host.infos);
    assert_eq!(corridor_entity_count(&host), drawn, "the failed rebuild erased the old corridor");
}

/// The same for a region end stored before the equation, and its rebuild.
#[test]
fn stored_region_end_put_in_a_gap_by_an_equation_is_named_and_keeps_the_drawing() {
    let p = hunt_project("hunt11-regiongap", 100.0, false);
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    c.regions = vec![Region { start: 0.0, end: 60.0, assembly: "Road".into(), frequency: None, slots: Default::default(), overrides: Vec::new() }];
    p.save_corridor(&c).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::corridor(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let drawn = corridor_entity_count(&host);
    assert!(drawn > 0, "the corridor drew nothing");
    add_equation(&p);
    with_config(&p, || super::corridor(&mut host, "*"));
    assert!(host.infos.iter().any(|m| m.contains("Main: Corridor 'Main': its region end station 0+060.00 is in the gap of a station equation")), "{:?}", host.infos);
    assert!(host.infos.iter().any(|m| m.contains("RD_CORRIDOR REGION=") && m.contains("RD_ALIGNSTATION")), "{:?}", host.infos);
    assert_eq!(corridor_entity_count(&host), drawn, "the failed rebuild erased the old corridor");
}

// --- Bug hunt 16 (#1937) ---

/// A project whose corridor has material shapes: "Main Road" `len` m (with
/// `equation`, displayed 0+050 becomes 1+150 at internal 50), its flat
/// profile FG at 1 m and corridor "Main" on the two-sided composer copy
/// "Road" with 0.5 m pavement: a 3.5 × 0.5 m parallelogram each side, so
/// 3.5 m² of `Pavement` at every section.
fn road_project(tag: &str, len: f64, equation: bool) -> Project {
    let p = crate::project::tests::temp_project(tag);
    crate::project::tests::save_road_copy(&p, "Road", 0.5);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    }
    p.save_alignment(&data).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(len, 1.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
    p.save_corridor(&CorridorData {
        name: "Main".into(),
        alignment: "Main Road".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    })
    .unwrap();
    p
}

/// RD_QUANTITIES: 3.5 m² of pavement at every section, volumes by average
/// end area. Across a station equation's gap the generated sample lines all
/// sit on the equation point (Road's station generator keeps them), so the
/// 21 rows carry 10 real 10 m intervals: 350 m³, not the 700 the displayed
/// jump used to add. The CSV shows displayed stations, as RD_VOLUMES does.
#[test]
fn quantities_hand_values_across_a_station_equation() {
    let p = road_project("hunt16-qty", 100.0, true);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::quantities(&mut host, "GROUP=SL CORRIDOR=Main Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("over 21 sections") && m.contains("Pavement 350.0 m³")), "{:?}", host.infos);
    assert!(host.undo.is_empty(), "a report draws nothing");

    let text = std::fs::read_to_string(p.dir.join("reports/Main_SL_Quantities.csv")).unwrap();
    assert_eq!(text.lines().next().unwrap(), "Station,Pavement Area,Pavement Volume,Pavement Cumulative");
    let rows: Vec<Vec<&str>> = text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.split(',').collect()).collect();
    assert_eq!(rows.len(), 21, "{text}");
    for r in &rows {
        assert_eq!(r.len(), 4, "{r:?}");
        close(field(r, 1), 3.5);
    }
    // The first row is no volume; every real 10 m interval adds 35 m³,
    // the last one into the equation point (0+040 → 0+150 displayed).
    close(field(&rows[0], 2), 0.0);
    close(field(&rows[1], 2), 35.0);
    close(field(&rows[5], 2), 35.0);
    // The equation point's duplicates add no distance, and all read the
    // ahead station (0+150, the equation's displayed value), as the volumes
    // report shows them.
    for r in &rows[6..16] {
        assert_eq!(r[0], "0+150.00", "{}", r[0]);
        close(field(r, 2), 0.0);
    }
    assert_eq!(rows[16][0], "0+160.00");
    assert_eq!(rows[20][0], "0+200.00");
    close(field(&rows[20], 2), 35.0);
    close(field(&rows[20], 3), 350.0);
}

/// RD_QUANTITIES leaves out the same lines RD_VOLUMES does (no corridor
/// section there), and now says so, naming their stations, rather than
/// reporting only a smaller count.
#[test]
fn quantities_command_warns_about_sample_lines_without_a_section() {
    let p = road_project("hunt16-qty-gap", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main").unwrap();
    (c.start, c.end) = (Some(10.0), Some(30.0));
    p.save_corridor(&c).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::quantities(&mut host, "GROUP=SL CORRIDOR=Main Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let msg = host.infos.iter().rev().find(|l| l.starts_with("Civil-OCS:")).unwrap();
    assert!(msg.contains("over 3 sections"), "{msg}");
    assert!(msg.contains("2 sample lines (0+000.00, 0+040.00) have no section on corridor 'Main' and are left out."), "{msg}");
}

/// A corridor whose assembly has no shapes has no material quantities: the
/// command says so and writes no report.
#[test]
fn quantities_without_shapes_is_refused() {
    let p = hunt_project("hunt16-qty-noshape", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::quantities(&mut host, "GROUP=SL CORRIDOR=Main Main Road"));
    assert!(host.errors.last().unwrap().contains("have no shapes"), "{:?}", host.errors);
    assert!(!p.dir.join("reports/Main_SL_Quantities.csv").exists());
}

/// Fractional grid steps label the lines they actually draw: a 2.5 m grid
/// used to print below/at/above 0 as "-2", "0", "2" (or "3"), naming a
/// line at -2.5 as -2. It now prints the decimals, as profile views do.
/// Close labels of the bottom row are thinned out (their grid lines stay).
#[test]
fn section_views_label_fractional_grids_honestly() {
    let p = hunt_project("hunt16-sv-grid", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "AT=0:0 GROUP=SL HGRID=2.5 VGRID=2.5 VEXAG=1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(crate::sview::LAYER_SECT_TEXT);
    // The elevation labels (both sides) are all drawn; the bottom row is
    // thinned where the face's real widths leave no room, so -17.50 and 15
    // are left out while their grid lines stay.
    for want in ["-2.50", "2.50", "7.50", "-15", "17.50"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    for wrong in ["-2", "2", "3", "7", "8", "-18"] {
        assert!(!texts.iter().any(|t| t == wrong), "{wrong:?} mislabels a 2.5 m grid: {texts:?}");
    }
    assert_entities_finite(&host);
}

/// A quarter-metre grid is labelled exactly too: one decimal rounded 0.25
/// to "0.2" and 0.75 to "0.8", naming lines that are not drawn. Close
/// labels of the bottom row are thinned out (their grid lines stay), as
/// any label that would overlap one already kept.
#[test]
fn section_views_label_quarter_metre_grids_honestly() {
    let p = hunt_project("hunt16-sv-grid-quarter", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "AT=0:0 GROUP=SL HGRID=0.25 VGRID=0.25 VEXAG=1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(crate::sview::LAYER_SECT_TEXT);
    // Elevation labels (every 0.25 m down the sides) all fit; the bottom
    // row keeps every other one.
    for want in ["0.25", "0.75", "-0.25", "1.25", "-19.5"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    for wrong in ["0.2", "0.8", "-0.2", "-0.8", "17.8"] {
        assert!(!texts.iter().any(|t| t == wrong), "{wrong:?} mislabels a 0.25 m grid: {texts:?}");
    }
    assert_entities_finite(&host);
}

/// A damaged `sectionviews.json` holds a grid a hand edit can leave behind
/// (a zero or negative step). It is skipped on load, as a damaged profile
/// view is; the draw loop would otherwise never end. The command then makes
/// a sound layout and draws it.
#[test]
fn damaged_section_layouts_are_skipped_not_fatal() {
    let p = hunt_project("hunt16-sv-damaged", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    std::fs::write(
        p.dir.join("sectionviews.json"),
        r#"[{"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":0},
            {"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":-5,"vgrid":1},
            {"alignment":"Main Road","group":"SL","origin":[0,0],"columns":0,"vexag":1,"hgrid":5,"vgrid":1},
            {"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":0,"hgrid":5,"vgrid":1},
            {"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":0.001,"vgrid":1},
            {"alignment":"Main Road","group":"SL","origin":[0,0],"columns":5,"vexag":1,"hgrid":5,"vgrid":0.001}]"#,
    )
    .unwrap();
    let p = reloaded(&p);
    assert!(p.section_views().is_empty(), "every damaged layout is skipped");
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "AT=0:0 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(p.section_views().len(), 1, "a sound layout replaced the broken ones");
    assert!(!host.on_layer(crate::sview::LAYER_SECT_GRID).is_empty());
    assert_entities_finite(&host);
}

/// RD_SECTIONVIEWS takes AT=x,y as the other commands do (the pick's
/// AT=x:y also works), and refuses a corner that isn't a finite point, as
/// the other tables do.
#[test]
fn section_views_corner_spellings() {
    let p = hunt_project("hunt16-sv-at", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "AT=100,200 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(p.section_views()[0].origin, [100.0, 200.0]);
    for bad in ["AT=NaN:0", "AT=inf,0", "AT=1:2:3"] {
        host.errors.clear();
        with_config(&p, || super::section_views(&mut host, &format!("{bad} GROUP=SL Main Road")));
        assert!(host.errors.last().unwrap().contains("bad point"), "{bad}: {:?}", host.errors);
        assert_eq!(p.section_views()[0].origin, [100.0, 200.0], "{bad} changed the layout");
    }
}

/// A grid below the minimum would draw millions of lines; the typed option
/// is refused (as the stored layouts are skipped, see the damaged-file
/// test), and the minimum itself is still usable.
#[test]
fn section_views_refuse_a_tiny_grid() {
    let p = hunt_project("hunt16-sv-tinygrid", 40.0, false);
    save_group(&p, "SL", 10.0, 1.0, 1.0);
    let mut host = TestHost::new();
    for (opt, bad) in [("HGRID", "0"), ("HGRID", "0.001"), ("VGRID", "1e-9"), ("VGRID", "0.009")] {
        host.errors.clear();
        with_config(&p, || super::section_views(&mut host, &format!("AT=0:0 GROUP=SL {opt}={bad} Main Road")));
        let e = host.errors.last().unwrap_or_else(|| panic!("{opt}={bad} was accepted"));
        assert!(e.contains(&format!("{opt}={bad}")) && e.contains("at least 0.01"), "{opt}={bad}: {e:?}");
        assert!(p.section_views().is_empty(), "{opt}={bad} saved a layout");
        assert!(host.on_layer(crate::sview::LAYER_SECT_GRID).is_empty(), "{opt}={bad} drew");
    }
    // A centimetre grid is fine (the lines are narrowed so the draw is small).
    host.errors.clear();
    with_config(&p, || super::section_views(&mut host, "AT=0:0 GROUP=SL HGRID=0.01 VGRID=0.01 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!host.on_layer(crate::sview::LAYER_SECT_GRID).is_empty());
}

/// RD_VOLUMES takes no AT= (the corner is RD_VOLUMETABLE's): it says so
/// instead of silently ignoring it, and writes no report.
#[test]
fn volumes_refuses_the_table_corner() {
    let p = hunt_project("hunt16-vol-at", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=5,5 Main Road"));
    let e = host.errors.last().unwrap();
    assert!(e.contains("AT") && e.contains("Quantity Takeoff \u{203a} Volume Table"), "{e}");
    assert!(!p.dir.join("reports/Main_SL_Volumes.csv").exists());
}

/// RD_SECTIONREPORT writes one row per section point, surface names with a
/// comma quoted; a deleted surface leaves no rows and the file is replaced,
/// not appended.
#[test]
fn section_report_hand_values_and_deleted_surface() {
    let p = hunt_project("hunt16-report", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    p.save_surface(&flat_surface("A,B", 3.0)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::section_report(&mut host, "GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("5 sections × 2 surfaces")), "{:?}", host.infos);
    let path = p.dir.join("reports/Main Road_SL_Sections.csv");
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().next().unwrap(), "Station,Surface,Offset,Elevation");
    assert_eq!(text.lines().count(), 1 + 5 * 2 * 3, "{text}");
    for want in ["0+000.00,\"A,B\",-20.000,3.000", "0+000.00,old_ground,-20.000,0.000", "0+040.00,old_ground,20.000,0.000"] {
        assert!(text.contains(want), "missing {want:?}: {text}");
    }
    for v in text.lines().skip(1).flat_map(|l| l.split(',').skip(2).filter_map(|f| f.trim_matches('"').parse::<f64>().ok())) {
        assert!(v.is_finite(), "{v}");
    }

    // The other surface goes: only its rows leave, and a rerun replaces
    // the file rather than appending.
    p.core().delete_surface("A,B").unwrap();
    host.errors.clear();
    host.infos.clear();
    with_config(&p, || super::section_report(&mut host, "GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("5 sections × 1 surface")), "{:?}", host.infos);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 1 + 5 * 3, "{text}");
    assert!(!text.contains("A,B"), "{text}");
}

/// Lines that cross no surface write no rows; the message names them, as
/// RD_VOLUMES names the lines that cross no ground, rather than leaving
/// the count of sections to be read as "all of them have points".
#[test]
fn section_report_warns_when_lines_cross_no_surface() {
    let p = crate::project::tests::temp_project("hunt16-report-nosurf");
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(400.0, 0.0), None)];
    let data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    p.save_alignment(&data).unwrap();
    // The surface ends at 250: the lines at 300 and 400 cross nothing.
    p.save_surface(&flat_surface_band("EG", 0.0, -20.0, 250.0)).unwrap();
    save_group(&p, "SL", 100.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_report(&mut host, "GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap();
    assert!(info.contains("5 sections × 1 surface"), "{info}");
    assert!(info.contains("2 sample lines (0+300.00 to 0+400.00) cross no surface; they have no section points."), "{info}");
    let text = std::fs::read_to_string(p.dir.join("reports/Main Road_SL_Sections.csv")).unwrap();
    // Three lines have points; the TIN's diagonal crosses 0+100 at offset
    // 11.111, adding one breakpoint there (3 + 4 + 3 rows).
    assert_eq!(text.lines().count(), 1 + 3 + 4 + 3, "{text}");
}

/// The section and report commands say a stored name the typed line cannot
/// carry (spaces at its ends) must be renamed, as the offset and label
/// commands do, rather than "No alignment named"; the `_` spelling still
/// reaches the name.
#[test]
fn section_commands_say_rename_for_a_name_the_line_cannot_carry() {
    let p = hunt_project("hunt16-rename", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let d = p.alignment("Main Road").unwrap();
    // The project's rename carries the sample group and the corridor's
    // reference to the new spelling.
    p.rename_alignment(&d, "Main Road ").unwrap();
    let mut host = TestHost::new();
    let want = "has doubled, leading or trailing spaces, which the typed line can't carry; rename it first";
    let run = |host: &mut TestHost, cmd: &str, args: &str| match cmd {
        "RD_SAMPLELINES" => super::sample_lines(host, args),
        "RD_SECTIONVIEWS" => super::section_views(host, args),
        "RD_QUANTITIES" => super::quantities(host, args),
        "RD_VOLUMES" => super::volumes(host, args),
        "RD_VOLUMETABLE" => super::volume_table(host, args),
        "RD_SECTIONREPORT" => super::section_report(host, args),
        _ => super::align_report(host, args),
    };
    for (cmd, args) in [
        ("RD_SAMPLELINES", "NAME=SL Main Road"),
        ("RD_SECTIONVIEWS", "AT=0:0 GROUP=SL Main Road"),
        ("RD_QUANTITIES", "GROUP=SL CORRIDOR=Main Main Road"),
        ("RD_VOLUMES", "GROUP=SL CORRIDOR=Main Main Road"),
        ("RD_VOLUMETABLE", "GROUP=SL CORRIDOR=Main AT=0:0 Main Road"),
        ("RD_SECTIONREPORT", "GROUP=SL Main Road"),
        ("RD_ALIGNREPORT", "Main Road"),
    ] {
        host.errors.clear();
        with_config(&p, || run(&mut host, cmd, args));
        let e = host.errors.last().unwrap_or_else(|| panic!("{cmd} accepted the name"));
        assert!(e.contains(want), "{cmd}: {e:?}");
        assert!(e.contains("'Main Road '"), "{cmd}: {e:?}");
        assert!(!e.contains("No alignment named"), "{cmd}: {e:?}");
    }

    // The `_` spelling still reaches the stored name.
    host.errors.clear();
    with_config(&p, || super::section_report(&mut host, "GROUP=SL Main Road_"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

// --- Real data ---

/// On a copy of the user's Cad_Test (never the original): sample lines,
/// section views and the section report on its shortest alignment (its
/// surfaces are large), and the alignment and surface reports over the
/// whole project. Every CSV is finite and a rerun replaces its files; the
/// copy's sample lines and views are saved in the copy only.
#[test]
fn sections_on_a_copy_of_cad_test() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align").is_dir() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("hunt16-real");
    copy_dir(&src, &root.path().join("Cad_Test"));
    let p = Project::open(root.path(), "Cad_Test").unwrap();
    // The shortest alignment whose lines actually cross one of its
    // surfaces: a best-fit line elsewhere (PlFit) has no sections to
    // report, and a long one would make thousands of views.
    let surfaces = p.surfaces();
    let surfs: Vec<(&str, &Tin)> = surfaces.iter().map(|s| (s.name.as_str(), &s.tin)).collect();
    let mut candidates: Vec<(String, f64)> = Vec::new();
    for d in p.alignments() {
        let Some(n) = d.name.clone() else { continue };
        if n.ends_with(' ') || n.contains('=') || n.starts_with('#') || n == "*" {
            continue;
        }
        let Ok(a) = civil_engine::alignment::Alignment::new(&d) else { continue };
        candidates.push((n, a.length));
    }
    candidates.sort_by(|a, b| a.1.total_cmp(&b.1));
    let chosen = candidates.into_iter().find(|(n, _)| {
        let Ok(a) = civil_engine::alignment::Alignment::new(&p.alignment(n).unwrap()) else { return false };
        let mut g = SampleLines::new("SL", n);
        (g.inc_tangent, g.inc_curve, g.inc_spiral) = (20.0, 20.0, 20.0);
        g.at_geometry = false;
        (g.left, g.right) = (10.0, 10.0);
        let Ok(lines) = g.lines(&a) else { return false };
        civil_engine::section::sections(&lines, &surfs).iter().any(|row| row.iter().any(|(_, runs)| !runs.is_empty()))
    });
    let Some((name, _)) = chosen else {
        eprintln!("skipped: no Cad_Test alignment crosses a surface");
        return;
    };
    let mut host = TestHost::new();
    with_config(&p, || super::sample_lines(&mut host, &format!("NAME=SL INC=20 GEOM=NO LEFT=10 RIGHT=10 {name}")));
    assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
    assert!(!p.sample_groups(&name).is_empty());
    assert_entities_finite(&host);

    with_config(&p, || super::section_views(&mut host, &format!("AT=0,0 GROUP=SL COLS=4 {name}")));
    assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
    assert_eq!(p.section_views().len(), 1);
    assert_entities_finite(&host);

    with_config(&p, || super::section_report(&mut host, &format!("GROUP=SL {name}")));
    assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
    let path = p.dir.join(format!("reports/{}_SL_Sections.csv", crate::project::file_stem(&name)));
    let filed = std::fs::read_to_string(&path).unwrap();
    let rows = filed.lines().skip(1).filter(|l| !l.trim().is_empty()).count();
    assert!(rows > 0, "{path:?} has only a header: {filed}");
    for line in filed.lines() {
        for word in ["NaN", "inf"] {
            assert!(!line.contains(word), "{word} in {line:?}");
        }
    }
    // A rerun replaces the file with the same rows.
    with_config(&p, || super::section_report(&mut host, &format!("GROUP=SL {name}")));
    assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().skip(1).filter(|l| !l.trim().is_empty()).count(), rows);

    // The whole project's alignment and surface reports, on the copy.
    with_config(&p, || super::surf_stats(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let stats = p.dir.join("reports");
    for s in p.surfaces() {
        let f = stats.join(format!("{}_Statistics.csv", crate::project::file_stem(&s.name)));
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("NaN") && !text.contains("inf"), "{f:?}: {text}");
    }
    with_config(&p, || super::align_report(&mut host, "* STEP=100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let stations = stats.join(format!("{}_Stations.csv", crate::project::file_stem(&name)));
    let text = std::fs::read_to_string(&stations).unwrap();
    assert!(text.lines().count() > 1, "{stations:?}: {text}");
    assert!(!text.contains("NaN") && !text.contains("inf"), "{stations:?}");
}

// --- RD_SECTIONPROJECT ---

/// "Main Road" with group SL (a line every 10 m, 20 m each side) and its
/// section views drawn, over flat ground at 0 (the views reach -1 to 4).
fn projected_project(tag: &str) -> (Project, TestHost) {
    let p = hunt_project(tag, 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let mut host = TestHost::new();
    with_config(&p, || super::section_views(&mut host, "AT=100:200 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    (p, host)
}

fn proj_texts(host: &TestHost) -> Vec<String> {
    let mut t = host.texts_on(crate::sview::LAYER_SECT_PROJ);
    t.sort();
    t
}

/// Points in a sample line's swath project at their elevation; one out of
/// the views' elevations and one near no line are skipped and counted; a
/// redraw of the views places them again; CLEAR removes them.
#[test]
fn section_project_points_redraw_and_clear() {
    use civil_engine::points::{CogoPoint, PointStore};
    let (p, mut host) = projected_project("sproj-points");
    let pt = |number, n: f64, e: f64, z: f64| CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: "TP".into(), layer: None };
    // 1 is 2 m past station 10, 3 is 3 m past 30, 2 is too high for the
    // views, 4 is far past the end, 5 has no elevation.
    let mut store = PointStore { points: vec![pt(1, 12.0, 5.0, 2.0), pt(2, 12.0, -5.0, 50.0), pt(3, 33.0, 0.0, 1.5), pt(4, 200.0, 0.0, 1.0)], ..Default::default() };
    store.points.push(CogoPoint { elevation: None, ..pt(5, 20.0, 1.0, 0.0) });
    p.save_points(&store).unwrap();
    with_config(&p, || super::section_project(&mut host, "POINTS=1-5"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().map(String::as_str), Some("Project Objects into Views"));
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("projected 3 points; skipped 1 near no sample line, 1 without an elevation"), "{info}");
    assert!(info.contains("2 marks placed (skipped 1 outside the views)"), "{info}");
    assert_eq!(reloaded(&p).section_views()[0].points, [1, 2, 3]);
    assert_eq!(proj_texts(&host), ["1 TP", "3 TP"]);
    // An X (two lines) and a label per placed point.
    assert_eq!(host.on_layer(crate::sview::LAYER_SECT_PROJ).len(), 2 * 3);

    // RD_SECTIONVIEWS redraws the views: the marks come back, once.
    with_config(&p, || super::section_views(&mut host, "AT=100:200 GROUP=SL Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(proj_texts(&host), ["1 TP", "3 TP"]);
    assert_eq!(reloaded(&p).section_views()[0].points, [1, 2, 3]);

    // SWATH= alone changes the swath and redraws.
    with_config(&p, || super::section_project(&mut host, "SWATH=30"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).section_views()[0].swath, Some(30.0));

    // CLEAR POINTS= takes some; CLEAR alone the rest.
    with_config(&p, || super::section_project(&mut host, "CLEAR POINTS=1"));
    assert_eq!(reloaded(&p).section_views()[0].points, [2, 3]);
    with_config(&p, || super::section_project(&mut host, "CLEAR"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p).section_views()[0].points.is_empty());
    assert!(host.on_layer(crate::sview::LAYER_SECT_PROJ).is_empty());
}

/// A feature line crossing the sample lines is marked where it crosses
/// each one, at its elevation there, labelled with its name; saved with
/// the views, placed again from the project on redraw; CLEAR FEAT= takes
/// it off.
#[test]
fn section_project_feature_lines() {
    let (p, mut host) = projected_project("sproj-feat");
    // Beside the alignment at offset 5 m, from station 5 (z 1) to 35 (z 2.5).
    let fl = civil_engine::featureline::FeatureLine::new("Ditch", vec![[5.0, 5.0, 1.0], [35.0, 5.0, 2.5]], false).unwrap();
    civil_engine::featureline::save(&p.dir, &fl).unwrap();
    with_config(&p, || super::section_project(&mut host, "FEAT=Ditch"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("feature line Ditch crosses 3 sample lines"), "{info}");
    assert!(info.contains("1 feature line in all"), "{info}");
    assert_eq!(reloaded(&p).section_views()[0].featurelines, ["Ditch"]);
    assert_eq!(proj_texts(&host), ["Ditch", "Ditch", "Ditch"]);
    // Redraw places them again.
    with_config(&p, || super::section_views(&mut host, "AT=100:200 GROUP=SL Main Road"));
    assert_eq!(proj_texts(&host).len(), 3);
    // An unknown one is refused.
    with_config(&p, || super::section_project(&mut host, "FEAT=Nope"));
    assert!(host.errors.last().is_some_and(|e| e.contains("No feature line named 'Nope'")), "{:?}", host.errors);
    with_config(&p, || super::section_project(&mut host, "CLEAR FEAT=ditch"));
    assert!(reloaded(&p).section_views()[0].featurelines.is_empty());
    assert!(host.on_layer(crate::sview::LAYER_SECT_PROJ).is_empty());

    // RD_PROFILEPROJECT FEAT= draws it in a profile view as a line through
    // its stations and elevations, saved with the view.
    with_config(&p, || super::profile_view(&mut host, "AT=0:-300 NAME=V1 Main Road"));
    assert!(host.errors.len() == 1, "{:?}", host.errors);
    let before = host.on_layer(crate::pview::LAYER_PROF_PROJ).len();
    with_config(&p, || super::profile_project(&mut host, "VIEW=V1 FEAT=Ditch"));
    assert_eq!(host.errors.len(), 1, "{:?}", host.errors);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("projected feature line Ditch") && info.contains("1 feature line in all"), "{info}");
    assert_eq!(reloaded(&p).profile_views()[0].featurelines, ["Ditch"]);
    assert!(host.on_layer(crate::pview::LAYER_PROF_PROJ).len() > before);
    with_config(&p, || super::profile_project(&mut host, "VIEW=V1 CLEAR FEAT=Ditch"));
    assert!(reloaded(&p).profile_views()[0].featurelines.is_empty());
}

/// A projected point edited by a point command (elevation, move,
/// renumber, delete) redraws the section views holding it, inside the
/// command's own undo group, and a renumber or delete follows into the
/// saved numbers.
#[test]
fn section_project_points_follow_point_edits() {
    use civil_engine::points::{CogoPoint, PointStore};
    let (p, mut host) = projected_project("sproj-point-edits");
    let pt = |number, n: f64, e: f64, z: f64| CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(z), desc: "TP".into(), layer: None };
    p.save_points(&PointStore { points: vec![pt(1, 12.0, 5.0, 2.0), pt(3, 33.0, 0.0, 1.5)], ..Default::default() }).unwrap();
    with_config(&p, || super::section_project(&mut host, "POINTS=1,3"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(proj_texts(&host), ["1 TP", "3 TP"]);
    let run = |host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str| {
        let undo = host.undo.len();
        with_config(&p, || f(host, args));
        assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
        assert_eq!(host.undo.len(), undo + 1, "{args}: one undo group: {:?}", host.undo);
    };
    // Raised above the views (they reach -1 to 4): its mark goes.
    run(&mut host, super::point_edit, "1 Z=50");
    assert_eq!(proj_texts(&host), ["3 TP"]);
    assert!(host.infos.iter().any(|i| i.contains("Section views of 'Main Road/SL' redrawn with their projected points")), "{:?}", host.infos);
    // Lowered into them again: it comes back.
    run(&mut host, super::point_edit, "1 Z=2");
    assert_eq!(proj_texts(&host), ["1 TP", "3 TP"]);
    // Moved 20 m on, past the last sample line's swath.
    run(&mut host, super::point_move, "3 DN=20 DE=0");
    assert_eq!(proj_texts(&host), ["1 TP"]);
    run(&mut host, super::point_move, "3 DN=-20 DE=0");
    assert_eq!(proj_texts(&host), ["1 TP", "3 TP"]);
    // Renumbered: the saved number follows.
    run(&mut host, super::point_renumber, "1 ADD=100");
    assert_eq!(reloaded(&p).section_views()[0].points, [3, 101]);
    assert_eq!(proj_texts(&host), ["101 TP", "3 TP"]);
    // Deleted: dropped from the saved numbers, its mark gone.
    run(&mut host, super::point_del, "3");
    assert_eq!(reloaded(&p).section_views()[0].points, [101]);
    assert_eq!(proj_texts(&host), ["101 TP"]);
}

/// A 3D polyline projects where it crosses a sample line, its elevation
/// interpolated; a 2D one needs ELEV=; both are looked up again on a redraw.
#[test]
fn section_project_polylines() {
    use ocs_plugin_api::host::codec::entities::{LwPolyline, Polyline3D};
    use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
    let (p, mut host) = projected_project("sproj-obj");
    let mut wall = Polyline3D::from_points(vec![Vector3::new(-10.0, 16.0, 1.0), Vector3::new(-10.0, 24.0, 3.0)]);
    wall.common.layer = "WALL".into();
    let h3 = host.add_entity(EntityType::Polyline3D(wall));
    let mut kerb = LwPolyline::new();
    kerb.add_point(Vector2::new(5.0, 26.0));
    kerb.add_point(Vector2::new(5.0, 34.0));
    kerb.common.layer = "KERB".into();
    let h2 = host.add_entity(EntityType::LwPolyline(kerb));
    let (h3, h2) = (format!("{:X}", u64::from(h3)), format!("{:X}", u64::from(h2)));
    with_config(&p, || super::section_project(&mut host, &format!("OBJ={h3},{h2}")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("projected 1 object; 1 2D object kept without an elevation"), "{info}");
    assert_eq!(proj_texts(&host), ["WALL"]);
    // Where it crossed: 10 m left of the centre of the station 20 view
    // (its title stands under the centre), the label a text height right.
    let wall_text = host.on_layer(crate::sview::LAYER_SECT_PROJ).into_iter().find_map(|e| match e { EntityType::Text(t) => Some(t.clone()), _ => None }).unwrap();
    let centre = host
        .on_layer(crate::sview::LAYER_SECT_TEXT)
        .into_iter()
        // The views start at x 100; the plan's station labels lie by the
        // alignment, at x about 0.
        .find_map(|e| match e { EntityType::Text(t) if t.value == "0+020.00" => Some(t.alignment_point.unwrap_or(t.insertion_point)).filter(|p| p.x > 50.0), _ => None })
        .expect("station 20's title");
    let h = crate::sview::label_height(&reloaded(&p).section_views()[0], &p.label_set_for("Main Road"));
    let at = wall_text.alignment_point.unwrap();
    assert!((at.x - h - (centre.x - 10.0)).abs() < 1e-6, "{at:?} vs centre {centre:?}");

    // ELEV= places the 2D one too.
    with_config(&p, || super::section_project(&mut host, &format!("OBJ={h2} ELEV=2")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(proj_texts(&host), ["KERB", "WALL"]);
    assert_eq!(reloaded(&p).section_views()[0].objects, [h3.clone(), h2.clone()]);
    // Erased from the drawing: skipped on the next redraw, and counted.
    host.doc.remove_entity(Handle::from(u64::from_str_radix(&h3, 16).unwrap()));
    with_config(&p, || super::section_project(&mut host, "SWATH=10"));
    assert_eq!(proj_texts(&host), ["KERB"]);
    assert!(host.infos.last().unwrap().contains("1 no longer in the project or drawing"), "{:?}", host.infos.last());
    // CLEAR OBJ= removes the objects.
    with_config(&p, || super::section_project(&mut host, "CLEAR OBJ="));
    assert!(reloaded(&p).section_views()[0].objects.is_empty());
    assert!(proj_texts(&host).is_empty());
}

/// An alignment running beside a sample line inside its swath, crossing
/// none, is skipped: it is not marked at its vertices as a drawn line is.
/// One crossing a line twice counts that line once.
#[test]
fn section_project_alignment_beside_a_line_is_not_a_crossing() {
    let (p, mut host) = projected_project("sproj-align-beside");
    let pis = [Pi::new(Point::new(22.0, -8.0), None), Pi::new(Point::new(22.0, 8.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Beside".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "BP".into(), alignment: "Beside".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(16.0, 1.0)], ..Default::default() }).unwrap();
    with_config(&p, || super::section_project(&mut host, "ALIGN=Beside PROFILE=BP"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("Beside crosses no sample line, skipped"), "{info}");
    assert!(proj_texts(&host).is_empty());
    // Back and forth across the line at 20 (2 m either side): one line.
    let pis = [Pi::new(Point::new(18.0, -6.0), None), Pi::new(Point::new(22.0, -2.0), None), Pi::new(Point::new(18.0, 2.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Beside".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    with_config(&p, || super::section_project(&mut host, "ALIGN=Beside PROFILE=BP"));
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("Beside crosses 1 sample line"), "{info}");
    assert_eq!(proj_texts(&host), ["Beside", "Beside"]);
}

/// Another alignment crossing the sample lines is marked where it crosses
/// each, at its profile's elevation; without a profile it is kept but has
/// no elevation to place.
#[test]
fn section_project_crossing_alignment() {
    let (p, mut host) = projected_project("sproj-align");
    // From 5 m north, 30 m west to 45 m north, 30 m east: it crosses the
    // lines at 20 (7.5 m left) and 30 (7.5 m right); at 10 and 40 it is
    // past their ends.
    let pis = [Pi::new(Point::new(5.0, -30.0), None), Pi::new(Point::new(45.0, 30.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Cross".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let len = 40f64.hypot(60.0);
    p.save_profile(&ProfileData { name: "CP".into(), alignment: "Cross".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(len, 3.0)], ..Default::default() }).unwrap();
    with_config(&p, || super::section_project(&mut host, "ALIGN=Cross"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("Cross crosses 2 sample lines (no PROFILE="), "{info}");
    assert!(proj_texts(&host).is_empty());
    with_config(&p, || super::section_project(&mut host, "ALIGN=Cross PROFILE=CP"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(proj_texts(&host), ["Cross", "Cross"]);
    let v = reloaded(&p).section_views().remove(0);
    assert_eq!(v.crossings, [crate::pview::CrossingRef { alignment: "Cross".into(), profile: Some("CP".into()) }]);
    // Renaming its profile and then itself follows into the saved crossing,
    // and the views marking it are redrawn with its new name.
    with_config(&p, || super::prof_rename(&mut host, "Cross/CP = CP2"));
    with_config(&p, || super::align_rename(&mut host, "Cross = CrossSt"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let v = reloaded(&p).section_views().remove(0);
    assert_eq!(v.crossings, [crate::pview::CrossingRef { alignment: "CrossSt".into(), profile: Some("CP2".into()) }]);
    assert_eq!(proj_texts(&host), ["CrossSt", "CrossSt"]);
    with_config(&p, || super::prof_rename(&mut host, "CrossSt/CP2 = CP"));
    with_config(&p, || super::align_rename(&mut host, "CrossSt = Cross"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(proj_texts(&host), ["Cross", "Cross"]);
    // The view's own alignment and an unknown profile are refused.
    with_config(&p, || super::section_project(&mut host, "ALIGN=Main_Road"));
    assert!(host.errors.last().unwrap().contains("own alignment"), "{:?}", host.errors);
    with_config(&p, || super::section_project(&mut host, "ALIGN=Cross PROFILE=Nope"));
    assert!(host.errors.last().unwrap().contains("has no profile"), "{:?}", host.errors);
    with_config(&p, || super::section_project(&mut host, "CLEAR ALIGN=Cross"));
    assert!(reloaded(&p).section_views()[0].crossings.is_empty());
    assert!(proj_texts(&host).is_empty());
}

/// Ground rising 1 m in 20 m along the alignment (north), so a design
/// line at 1 m is in fill first and in cut after station 20.
fn sloped_surface(name: &str, lift: f64) -> SurfaceData {
    let pts = [(-20.0, -100.0, -1.0), (-20.0, 100.0, -1.0), (400.0, -100.0, 20.0), (400.0, 100.0, 20.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z + lift))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// RD_MASSHAUL end to end: it draws the view at AT on the C-MASS layers in
/// one undo step, writes its report from RD_VOLUMES' own volumes (the
/// final ordinate is swell × cut − shrink × fill of the Volumes CSV),
/// records its inputs, follows a ground change, redraws in place by NAME
/// alone, and DELETE removes drawing and record.
#[test]
fn mass_haul_draws_reports_and_follows() {
    use crate::masshaul::{LAYER_MASS_LINE, MASS_LAYERS};
    let p = hunt_project("hunt11-masshaul", 40.0, false);
    p.save_surface(&sloped_surface("old_ground", 0.0)).unwrap();
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::mass_haul(&mut host, "GROUP=SL SWELL=1.25 SHRINK=0.9 FREEHAUL=10 AT=100,200 NAME=MH_A Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Mass Haul"]);
    assert!(host.infos.iter().any(|m| m.starts_with("  Balance points: 0+0")), "{:?}", host.infos);
    assert!(host.infos.iter().any(|m| m.contains("mass haul view 'MH A'")), "{:?}", host.infos);
    let curve = |host: &TestHost| -> Vec<(f64, f64)> {
        let ps: Vec<_> = host.on_layer(LAYER_MASS_LINE).into_iter().filter_map(|e| match e { EntityType::LwPolyline(p) => Some(p.clone()), _ => None }).collect();
        assert_eq!(ps.len(), 1);
        ps[0].vertices.iter().map(|v| (v.location.x, v.location.y)).collect()
    };
    let first = curve(&host);
    assert_eq!(first.len(), 5);
    assert_eq!(first[0].0, 100.0);
    assert_eq!(first[4].0, 140.0);
    assert_entities_finite(&host);
    let count = |host: &TestHost| MASS_LAYERS.iter().map(|l| host.on_layer(l).len()).sum::<usize>();
    assert!(count(&host) > 20);
    assert_eq!(
        p.mass_hauls(),
        [crate::masshaul::MassHaulView {
            name: "MH A".into(),
            alignment: "Main Road".into(),
            group: "SL".into(),
            corridor: "Main".into(),
            surface: "old_ground".into(),
            swell: 1.25,
            shrink: 0.9,
            freehaul: Some(10.0),
            at: [100.0, 200.0]
        }]
    );
    // The report's final ordinate is RD_VOLUMES' cut and fill, factored.
    with_config(&p, || super::volumes(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground Main Road"));
    let reports: Vec<_> = std::fs::read_dir(p.dir.join("reports")).unwrap().map(|e| e.unwrap().path()).collect();
    let read = |suffix: &str| std::fs::read_to_string(reports.iter().find(|r| r.to_string_lossy().ends_with(suffix)).unwrap()).unwrap();
    let vol = read("_Volumes.csv");
    let last: Vec<f64> = vol.lines().last().unwrap().split(',').skip(1).map(|x| x.parse().unwrap()).collect();
    let (cum_cut, cum_fill) = (last[4], last[5]);
    assert!(cum_cut > 0.0 && cum_fill > 0.0, "{vol}");
    let mh = read("_MassHaul.csv");
    let rows: Vec<&str> = mh.lines().take_while(|l| !l.is_empty()).collect();
    assert_eq!(rows.len(), 6, "{mh}");
    let cum: f64 = rows[5].rsplit(',').next().unwrap().parse().unwrap();
    assert!((cum - (1.25 * cum_cut - 0.9 * cum_fill)).abs() < 1e-2, "{cum} vs {cum_cut} {cum_fill}");
    assert!(mh.contains("\nBalancePoint\n") && mh.contains("Overhaul"), "{mh}");

    // The ground rises 0.5 m: the refresh redraws it, same place, one curve.
    p.save_surface(&sloped_surface("old_ground", 0.5)).unwrap();
    host.infos.clear();
    with_config(&p, || super::refresh_sections(&mut host, &p, None));
    assert!(host.errors.is_empty() && host.infos.iter().any(|m| m.contains("mass haul view MH A")), "{:?} {:?}", host.errors, host.infos);
    let second = curve(&host);
    assert_ne!(second, first, "the view follows the ground");
    assert_eq!(second[0].0, 100.0);

    // NAME alone redraws it where it is, with its recorded values.
    let before = host.interactive;
    let n = count(&host);
    with_config(&p, || super::mass_haul(&mut host, "NAME=MH_A"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, before, "no pick");
    assert_eq!(curve(&host), second);
    assert_eq!(count(&host), n);
    assert_eq!(p.mass_hauls()[0].freehaul, Some(10.0));

    // A bad factor is refused before anything is drawn.
    with_config(&p, || super::mass_haul(&mut host, "NAME=MH_A SWELL=-1"));
    assert!(host.errors.last().unwrap().contains("SWELL=-1"), "{:?}", host.errors);

    // DELETE removes the drawing and the record.
    with_config(&p, || super::mass_haul(&mut host, "NAME=MH_A DELETE"));
    assert!(host.errors.len() == 1, "{:?}", host.errors);
    assert_eq!(count(&host), 0);
    assert!(p.mass_hauls().is_empty());
}


/// A mass haul view follows renames of what it names: its alignment
/// (RD_ALIGNRENAME), its corridor (RD_CORRIDORRENAME) and its ground
/// (RD_SURFRENAME). Each rewrites the record and redraws the drawn view in
/// the rename's own undo group, its title with the new name; NAME= alone
/// then still redraws it.
#[test]
fn mass_haul_follows_renames() {
    use crate::masshaul::LAYER_MASS_TEXT;
    let p = hunt_project("masshaul-renames", 40.0, false);
    p.save_surface(&sloped_surface("old_ground", 0.0)).unwrap();
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::mass_haul(&mut host, "GROUP=SL AT=100,200 NAME=MH_A Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let title = |host: &TestHost| host.texts_on(LAYER_MASS_TEXT).into_iter().find(|t| t.starts_with("Mass haul MH A")).unwrap();
    assert!(title(&host).contains("Main (SL vs old_ground)"), "{}", title(&host));
    let run = |host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str| {
        let undo = host.undo.len();
        with_config(&p, || f(host, args));
        assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
        assert_eq!(host.undo.len(), undo + 1, "{args}: one undo group: {:?}", host.undo);
    };
    run(&mut host, super::align_rename, "Main Road = Ring Road");
    run(&mut host, super::corridor_rename, "Main = Spine");
    run(&mut host, super::surf_rename, "old_ground = EG");
    let v = &reloaded(&p).mass_hauls()[0];
    assert_eq!((v.alignment.as_str(), v.corridor.as_str(), v.surface.as_str(), v.group.as_str()), ("Ring Road", "Spine", "EG", "SL"));
    assert!(title(&host).contains("Spine (SL vs EG)"), "{}", title(&host));
    // Drawn once, under its own tag.
    assert_eq!(host.texts_on(LAYER_MASS_TEXT).iter().filter(|t| t.starts_with("Mass haul MH A")).count(), 1);
    run(&mut host, super::mass_haul, "NAME=MH_A");
    assert!(title(&host).contains("Spine (SL vs EG)"), "{}", title(&host));
}

/// A volume table follows renames of what it names: its alignment
/// (RD_ALIGNRENAME), its corridor (RD_CORRIDORRENAME, also in its tag) and
/// its ground (RD_SURFRENAME). Each rewrites the record and redraws the
/// drawn table in the rename's own undo group, its title with the new
/// names, still one table; a ground change then still redraws it.
/// (Sample line groups have no rename command.)
#[test]
fn volume_table_follows_renames() {
    use crate::sview::LAYER_TABLE;
    let p = hunt_project("volumetable-renames", 40.0, false);
    save_group(&p, "SL", 10.0, 20.0, 20.0);
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100:200 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let count = host.on_layer(LAYER_TABLE).len();
    let title = |host: &TestHost| host.texts_on(LAYER_TABLE).into_iter().find(|t| t.starts_with("Volumes:")).unwrap();
    assert_eq!(title(&host), "Volumes: Main (SL vs old_ground)");
    let run = |host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str| {
        let undo = host.undo.len();
        with_config(&p, || f(host, args));
        assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
        assert!(!host.infos.iter().any(|o| o.contains("not redrawn")), "{args}: {:?}", host.infos);
        assert_eq!(host.undo.len(), undo + 1, "{args}: one undo group: {:?}", host.undo);
    };
    run(&mut host, super::align_rename, "Main Road = Ring Road");
    run(&mut host, super::corridor_rename, "Main = Spine");
    assert_eq!(title(&host), "Volumes: Spine (SL vs old_ground)");
    run(&mut host, super::surf_rename, "old_ground = EG");
    assert_eq!(
        reloaded(&p).volume_tables(),
        [crate::sview::VolumeTable { alignment: "Ring Road".into(), group: "SL".into(), corridor: "Spine".into(), surface: "EG".into(), at: [100.0, 200.0] }]
    );
    assert_eq!(title(&host), "Volumes: Spine (SL vs EG)");
    assert_eq!(host.on_layer(LAYER_TABLE).len(), count, "one table, not a second");
    assert_eq!(host.texts_on(LAYER_TABLE).iter().filter(|t| t.starts_with("Volumes:")).count(), 1);
    // The renamed table still follows a change of its ground.
    let before = host.texts_on(LAYER_TABLE);
    p.save_surface(&flat_surface("EG", 1.0)).unwrap();
    with_config(&p, || super::refresh_sections(&mut host, &p, None));
    assert!(host.errors.is_empty() && !host.infos.iter().any(|m| m.contains("not updated")), "{:?} {:?}", host.errors, host.infos);
    assert_ne!(host.texts_on(LAYER_TABLE), before);
    assert_eq!(host.on_layer(LAYER_TABLE).len(), count);
}
