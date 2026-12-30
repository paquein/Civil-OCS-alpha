// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 15 (#1907): the label and table commands at the command level.
//! `RD_ALIGNLABELS`, `RD_ALIGNTABLE`, `RD_POINTTABLE`, `RD_PROFLABELS`,
//! `RD_STAOFFLABEL`, `RD_SURFLABEL` and `RD_VOLUMETABLE` run on a temporary
//! project through a fake host: nothing is drawn outside it and no window
//! opens. The project is written, then reopened from its files before each
//! check, so everything here goes through a save and a load. Hand values for
//! the text and table rows are exact arithmetic checked to `EPS`.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::corridor::CorridorData;
use civil_engine::points::{CogoPoint, PointGroup, PointStore};
use civil_engine::profile::{Pvi, ProfileData, Source, VCurve};
use civil_engine::section::SampleLines;
use civil_engine::surface::{Definition, SurfaceData, SurfaceLabel, Tin};
use civil_engine::Point;
use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

const EPS: f64 = 1e-9;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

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
    /// How many times a command asked for the whole drawing.
    doc_reads: std::cell::Cell<usize>,
    /// Named XRecords (`CIVIL/TEXTSTYLE`), by name.
    xrecords: std::collections::HashMap<String, Vec<ocs_plugin_api::host::XRecordEntry>>,
    /// The shared document view the host would open, if any.
    view: Option<std::path::PathBuf>,
    /// The drawing is "killed" when read whole: `document()` counts it, and
    /// `died` says a read happened, so a test can check the order of events.
    events: std::cell::RefCell<Vec<&'static str>>,
}

impl TestHost {
    fn new() -> Self {
        Self {
            doc: Document::new(),
            layers: Vec::new(),
            records: Default::default(),
            undo: Vec::new(),
            infos: Vec::new(),
            errors: Vec::new(),
            interactive: 0,
            doc_reads: Default::default(),
            xrecords: Default::default(),
            view: None,
            events: Default::default(),
        }
    }
    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }
    fn texts_on(&self, layer: &str) -> Vec<String> {
        self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
    }
    fn lines_on(&self, layer: &str) -> Vec<&Line> {
        self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Line(l) => Some(l), _ => None }).collect()
    }
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn document(&self) -> &Document {
        self.doc_reads.set(self.doc_reads.get() + 1);
        self.events.borrow_mut().push("read");
        &self.doc
    }
    fn document_view_v4(&mut self, _tab_id: u64) -> Option<ocs_plugin_api::shm::DocumentViewInfo> {
        self.view.as_ref().map(|p| ocs_plugin_api::shm::DocumentViewInfo { path: p.display().to_string(), version: 1 })
    }
    fn close_document_view_v4(&mut self, _tab_id: u64) {
        self.events.borrow_mut().push("close");
    }
    fn create_xrecord(&mut self, _path: &[&str], name: &str, entries: Vec<ocs_plugin_api::host::XRecordEntry>) -> Result<Handle, String> {
        self.events.borrow_mut().push("mark");
        self.xrecords.insert(name.into(), entries);
        Ok(Handle::from(1u64))
    }
    fn read_xrecord(&self, _path: &[&str], name: &str) -> Result<Vec<ocs_plugin_api::host::XRecordEntry>, String> {
        self.xrecords.get(name).cloned().ok_or_else(|| "no such record".to_string())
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
    /// The text style table, as the host serves it: a create for a name that
    /// exists is refused, and a modify changes only the fields it sets.
    fn table_operation(&mut self, operation: ocs_plugin_api::host::TableOperation) -> Result<Handle, String> {
        use ocs_plugin_api::host::TableOperation;
        match operation {
            TableOperation::TextStyleCreate { config } => {
                if self.doc.text_styles.get(&config.name).is_some() {
                    return Err(format!("text style {:?} already exists", config.name));
                }
                let mut style = ocs_plugin_api::host::codec::tables::TextStyle::new(config.name.clone());
                if let Some(font) = config.true_type_font {
                    style.true_type_font = font;
                }
                if let Some(height) = config.height {
                    style.height = height;
                }
                if let Some(width) = config.width_factor {
                    style.width_factor = width;
                }
                style.handle = self.doc.allocate_handle();
                let handle = style.handle;
                self.doc.text_styles.add(style).map_err(|e| e.to_string())?;
                Ok(handle)
            }
            TableOperation::TextStyleModify { config } => {
                let style = self.doc.text_styles.get_mut(&config.name).ok_or_else(|| format!("text style {:?} does not exist", config.name))?;
                if let Some(font) = config.true_type_font {
                    style.true_type_font = font;
                }
                Ok(style.handle)
            }
            other => Err(format!("table operation not supported: {other:?}")),
        }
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
    /// The control API's entity query, as the host runs it: the layer and
    /// type filters, the `CIVIL` record on every entity that carries one,
    /// and one page. The plugin reads drawn labels through it.
    fn query_entities(&mut self, query: &str) -> Result<ocs_plugin_api::host::EntityPage, String> {
        let q: serde_json::Value = serde_json::from_str(query).map_err(|e| e.to_string())?;
        let layer = q["layer"].as_str().unwrap_or_default();
        let offset = q["offset"].as_u64().unwrap_or(0) as usize;
        let limit = q["limit"].as_u64().unwrap_or(10_000) as usize;
        let mut all: Vec<EntityType> = self
            .doc
            .entities()
            .filter(|e| layer.is_empty() || e.common().layer.eq_ignore_ascii_case(layer))
            .filter(|e| self.records.contains_key(&u64::from(e.common().handle)))
            .cloned()
            .collect();
        for e in &mut all {
            if let Some(record) = self.records.get(&u64::from(e.common().handle)) {
                e.common_mut().extended_data.upsert_record(record.clone());
            }
        }
        let count = all.len() as u64;
        let entities: Vec<EntityType> = all.into_iter().skip(offset).take(limit).collect();
        let end = (offset + entities.len()) as u64;
        Ok(ocs_plugin_api::host::EntityPage { entities, count, next_offset: (end < count).then_some(end) })
    }
}

// --- Projects ---

/// Point the plugin's settings at `p` for the duration of `f`, then put
/// `$XDG_CONFIG_HOME` back. Serialised against the other tests that do
/// this, so the user's settings are never read or written.
fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt15");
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

/// Every drawn entity's coordinates are finite (no NaN or infinity).
fn assert_entities_finite(host: &TestHost) {
    for e in host.doc.entities() {
        match e {
            EntityType::Line(l) => {
                for v in [l.start, l.end] {
                    assert!(v.x.is_finite() && v.y.is_finite() && v.z.is_finite(), "line {v:?}");
                }
            }
            EntityType::LwPolyline(q) => {
                for v in &q.vertices {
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

/// How many entities on `layers` carry `tag`.
fn tagged(host: &TestHost, layers: &[&str], tag: &crate::draw::Tag) -> usize {
    crate::draw::count_tagged(host, layers, tag)
}

/// The last error a command left contains `want` (the command wrapper
/// prefixes it with `Civil-OCS: `).
fn assert_err(host: &TestHost, want: &str) {
    let e = host.errors.last().unwrap_or_else(|| panic!("no error, wanted {want:?}"));
    assert!(e.contains(want), "{e:?} does not contain {want:?}");
}

/// A straight east-running alignment `len` m from drawing (0, 0), laid out
/// by the command and saved.
fn straight(p: &Project, host: &mut TestHost, name: &str, len: f64, s: f64) {
    with_config(p, || super::align_layout(host, &format!("NAME={name} S={s} AT=0,0;{len},0")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

/// "Main Road" (a north-running line `len` m), with a station equation at
/// internal 50 turning displayed 0+050 into 1+150.
fn road(p: &Project, len: f64, equation: bool) {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![civil_engine::alignment::data::StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    }
    p.save_alignment(&data).unwrap();
}

fn save_design(p: &Project, name: &str, pvis: Vec<Pvi>) {
    p.save_profile(&ProfileData { name: name.into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis, ..Default::default() }).unwrap();
}

/// A flat TIN at `z` over a rectangle wide enough for the test geometry.
fn flat_surface(name: &str, z: f64) -> SurfaceData {
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// The project `hunt_project`s of the volume table: a north-running "Main
/// Road" 40 m, its flat profile FG at 1 m, a corridor "Main" on the
/// composer copy "Road" and the flat ground `old_ground` at 0 m.
fn volume_project(tag: &str) -> Project {
    let p = hunt_project(tag);
    p.save_surface(&flat_surface("old_ground", 0.0)).unwrap();
    crate::project::tests::save_composer_copy(&p, "Road");
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(40.0, 0.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(40.0, 1.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
    p.save_corridor(&CorridorData {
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
    })
    .unwrap();
    p
}

// --- RD_ALIGNLABELS ---

#[test]
fn align_labels_hand_text_and_redraw() {
    let p = hunt_project("hunt15-alignlabels");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 300.0, 1000.0);
    host.infos.clear();
    host.undo.clear();
    with_config(&p, || super::align_labels(&mut host, "MAJOR=100 MINOR=50 TEXT=2 TICK=4"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Alignment Labels"]);
    let lbl = crate::draw::LAYER_ALIGN_LBL;
    // Major station labels at the multiples of 100, none at the 50 m ticks,
    // and one segment label for the single line.
    let texts = host.texts_on(lbl);
    assert_eq!(texts.iter().filter(|t| t.starts_with("1+")).count(), 4, "{texts:?}");
    for want in ["1+000", "1+100", "1+200", "1+300"] {
        assert_eq!(texts.iter().filter(|t| *t == want).count(), 1, "missing or doubled {want}: {texts:?}");
    }
    assert!(texts.iter().any(|t| t == "N 90°00'00.0\" E  300.000"), "the segment label: {texts:?}");
    // The station label rides the left (north) side, upright and centred
    // along the normal one text height past the tick's end: its centre is
    // (station, 3 + half its width), reading along the normal (90°), the
    // width from the label face's advances.
    let t = host.on_layer(lbl).into_iter().find_map(|e| match e {
        EntityType::Text(t) if t.value == "1+100" => Some(t),
        _ => None,
    }).expect("the 1+100 label");
    close(t.insertion_point.x, 100.0);
    close(t.insertion_point.y, 3.0 + crate::plabel::width("1+100", 2.0) / 2.0);
    close(t.rotation, std::f64::consts::FRAC_PI_2);
    close(t.height, 2.0);
    // Seven ticks (0 to 300 by 50); the major ones 4 m, the minor 2 m.
    let lines = host.lines_on(lbl);
    assert_eq!(lines.len(), 7, "{lines:?}");
    let tick_at = |x: f64| lines.iter().find(|l| (l.start.x - x).abs() < EPS && (l.end.x - x).abs() < EPS).copied().expect("a tick");
    let major = tick_at(100.0);
    close(major.start.y, -2.0);
    close(major.end.y, 2.0);
    let minor = tick_at(50.0);
    close(minor.start.y, -1.0);
    close(minor.end.y, 1.0);
    assert_entities_finite(&host);
    // Every entity drawn is tagged with the alignment, so a redraw finds it.
    let on_align = crate::draw::ALIGN_LAYERS.iter().map(|l| host.on_layer(l).len()).sum::<usize>();
    assert_eq!(tagged(&host, &crate::draw::ALIGN_LAYERS, &crate::draw::Tag::alignment("Main")), on_align);

    // A change redraws: seven labels at 50 (the same ticks), and the old
    // drawing is gone rather than drawn again.
    host.infos.clear();
    with_config(&p, || super::align_labels(&mut host, "MAJOR=50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(lbl);
    assert_eq!(texts.iter().filter(|t| t.starts_with("1+")).count(), 7, "{texts:?}");
    assert_eq!(texts.iter().filter(|t| *t == "1+100").count(), 1, "one 1+100: {texts:?}");
    assert_eq!(host.lines_on(lbl).len(), 7);

    // ALIGN= overrides just this alignment; the project's set is untouched.
    host.infos.clear();
    with_config(&p, || super::align_labels(&mut host, "ALIGN=Main MAJOR=200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(lbl);
    assert_eq!(texts.iter().filter(|t| t.starts_with("1+")).count(), 2, "{texts:?}");
    assert!(texts.iter().any(|t| t == "1+000") && texts.iter().any(|t| t == "1+200"), "{texts:?}");
    assert_eq!(reloaded(&p).label_set().major_station, 50.0, "the project set is unchanged");
    assert_eq!(reloaded(&p).label_overrides("Main").major_station, Some(200.0));

    // The override follows a rename, and the new name is what is drawn.
    with_config(&p, || super::align_rename(&mut host, "Main = Main St"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).label_overrides("Main St").major_station, Some(200.0));
    assert_eq!(reloaded(&p).label_overrides("Main").major_station, None);
    assert_eq!(host.texts_on(lbl).iter().filter(|t| t.starts_with("1+")).count(), 2);

    // Deleting it takes its labels off the drawing and its own set away.
    with_config(&p, || super::align_delete(&mut host, "Main St"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(lbl).is_empty(), "{:?}", host.texts_on(lbl));
    assert_eq!(reloaded(&p).label_overrides("Main St").major_station, None);
}

/// The plan label texts in the drawing (the whole label layer).
fn plan_texts(host: &TestHost) -> Vec<EntityType> {
    host.doc
        .entities()
        .filter(|e| e.common().layer == crate::draw::LAYER_ALIGN_LBL && matches!(e, EntityType::Text(_)))
        .cloned()
        .collect()
}

/// Two alignments on the same line, named A and B.
fn two_on_one_line(p: &Project) {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), None)];
    let geom = from_pis(&pis).unwrap();
    for n in ["A", "B"] {
        p.save_alignment(&AlignmentData { name: Some(n.into()), sta_start: Some(0.0), coord_geom: geom.clone(), ..Default::default() }).unwrap();
    }
}

/// How many plan texts read exactly `value`.
fn count_text(host: &TestHost, value: &str) -> usize {
    plan_texts(host).iter().filter(|e| matches!(e, EntityType::Text(t) if t.value == value)).count()
}

/// Drawn together in one command, two alignments share one label space: the
/// labels of the one drawn second are thinned out where they would sit on
/// the first's, so nothing reads twice on the same ink.
#[test]
fn align_draw_star_thins_labels_across_alignments() {
    let p = hunt_project("hunt15-aligndraw-shared");
    two_on_one_line(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::align_draw(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = plan_texts(&host);
    assert!(texts.len() > 4, "{:?}", host.texts_on(crate::draw::LAYER_ALIGN_LBL));
    assert_eq!(crate::draw::overlapping_texts(&texts), Vec::new());
    // Both alignments' geometry is drawn; only one set of labels is.
    for n in ["A", "B"] {
        assert!(tagged(&host, &crate::draw::ALIGN_LAYERS, &crate::draw::Tag::alignment(n)) > 0, "{n} is drawn");
    }
    for station in ["0+000", "0+100", "0+200", "0+300"] {
        assert_eq!(count_text(&host, station), 1, "{station}: {:?}", host.texts_on(crate::draw::LAYER_ALIGN_LBL));
    }
}

/// A single draw is seeded from the labels already in the drawing: the
/// alignment drawn second thins against the first, so redrawing them one at
/// a time gives the same clean drawing as drawing them together.
#[test]
fn align_draw_seeds_from_the_labels_already_drawn() {
    let p = hunt_project("hunt15-aligndraw-seed");
    two_on_one_line(&p);
    let mut host = TestHost::new();
    with_config(&p, || {
        super::align_draw(&mut host, "A");
        super::align_draw(&mut host, "B");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = plan_texts(&host);
    assert_eq!(crate::draw::overlapping_texts(&texts), Vec::new());
    for station in ["0+000", "0+100", "0+200", "0+300"] {
        assert_eq!(count_text(&host, station), 1, "{station}: {:?}", host.texts_on(crate::draw::LAYER_ALIGN_LBL));
    }
}

/// Drawing the same alignments again draws the same labels at the same
/// places: the thinning does not drift with the drawing's history.
#[test]
fn a_redraw_draws_the_same_labels() {
    let p = hunt_project("hunt15-aligndraw-stable");
    two_on_one_line(&p);
    let mut host = TestHost::new();
    let snapshot = |host: &TestHost| -> Vec<(String, i64, i64)> {
        let mut out: Vec<(String, i64, i64)> = plan_texts(host)
            .into_iter()
            .filter_map(|e| match e {
                EntityType::Text(t) => Some((t.value, (t.insertion_point.x * 1000.0).round() as i64, (t.insertion_point.y * 1000.0).round() as i64)),
                _ => None,
            })
            .collect();
        out.sort();
        out
    };
    with_config(&p, || super::align_draw(&mut host, "*"));
    let first = snapshot(&host);
    assert!(!first.is_empty());
    with_config(&p, || super::align_draw(&mut host, "*"));
    assert_eq!(snapshot(&host), first);
}

/// A plan label whose spot the drawing may shift to stand clear of linework
/// (a bearing/segment label, curve or spiral data, or a PI block), as
/// opposed to the labels anchored to their own station or point.
fn shiftable_plan_text(value: &str) -> bool {
    value.starts_with("R ")
        || value.starts_with("Ls ")
        || value.starts_with('\u{394}')
        || value.starts_with("PI ")
        || (matches!(value.chars().next(), Some('N' | 'S' | 'E' | 'W')) && value.contains('\u{00b0}'))
}

/// The shiftable plan labels a tick or PI tangent line still cuts.
fn cut_shiftable_plan_texts(host: &TestHost) -> Vec<(String, &'static str)> {
    let ents: Vec<EntityType> = host.doc.entities().cloned().collect();
    crate::draw::cut_plan_texts(&ents).into_iter().filter(|(value, _)| shiftable_plan_text(value)).collect()
}

/// Two alignments 3 m apart, drawn together: the labels that can shift
/// stand clear of the other alignment's ticks and PI tangent line, not only
/// of their own (#2469). The other alignment's minor tick under the middle
/// of each bearing label crosses the spot where A alone would leave it;
/// without the other alignment's linework in the space, the label stays on
/// it. The anchored station labels stay on their stations.
#[test]
fn align_draw_star_clears_labels_of_the_other_alignments_linework() {
    let p = hunt_project("hunt15-aligndraw-linework");
    let mut host = TestHost::new();
    with_config(&p, || {
        super::align_layout(&mut host, "NAME=A S=0 AT=0,0;300,0");
        super::align_layout(&mut host, "NAME=B S=0 AT=0,3;300,3");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_draw(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(crate::draw::LAYER_ALIGN_LBL);
    assert_eq!(texts.iter().filter(|t| t.starts_with("N 90\u{00b0}00'00.0\" E")).count(), 2, "both bearings are drawn: {texts:?}");
    assert_eq!(cut_shiftable_plan_texts(&host), Vec::new(), "{:?}", texts);
}

/// Every text a drawing command adds names the one Civil text style, so one
/// style record (see `draw::TEXT_FONT`) controls all of the plugin's drawn
/// text.
#[test]
fn drawn_texts_use_the_one_civil_text_style() {
    let p = hunt_project("hunt15-textstyle");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 300.0, 1000.0);
    let texts: Vec<&EntityType> = host.doc.entities().filter(|e| matches!(e, EntityType::Text(_))).collect();
    assert!(!texts.is_empty(), "the alignment drew labels");
    for e in texts {
        let EntityType::Text(t) = e else { unreachable!() };
        assert_eq!(t.style, crate::draw::TEXT_STYLE, "'{}' names the wrong style", t.value);
    }
}

/// The one style reaches more than the plan labels: the surface legend, the
/// geometry and point tables, COGO point labels, the volume table, the
/// superelevation diagram and the section views each draw text too, and
/// every one of them names the CIVIL style (#2442). A command that added
/// text without it — or stopped drawing text at all — fails here.
#[test]
fn every_drawn_text_uses_the_one_civil_text_style() {
    let p = volume_project("hunt15-textstyle-all");
    // A plane rising 10 % east, for the analysis legend (a flat surface has
    // no relief to range).
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), 100.0 + 0.1 * e)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    p.save_points(&PointStore {
        points: vec![CogoPoint { number: 1, name: None, northing: 5.0, easting: 5.0, elevation: Some(100.0), desc: "TREE".into(), layer: None }],
        ..Default::default()
    })
    .unwrap();
    let mut g = SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let p = reloaded(&p);

    let mut host = TestHost::new();
    for (cmd, run) in [
        ("RD_ALIGNTABLE", 0),
        ("RD_POINTTABLE", 1),
        ("RD_POINTDRAW", 2),
        ("RD_SURFSTYLE", 3),
        ("RD_SURFLEGEND", 4),
        ("RD_VOLUMETABLE", 5),
        ("RD_SUPERELEV", 6),
        ("RD_SUPERVIEW", 7),
        ("RD_SECTIONVIEWS", 8),
    ] {
        host.errors.clear();
        with_config(&p, || match run {
            0 => super::align_table(&mut host, "Main Road TYPE=SEGMENT AT=10,20"),
            1 => super::point_table(&mut host, "AT=0,0"),
            2 => super::point_draw(&mut host, ""),
            3 => super::surf_style(&mut host, "EG ANALYSIS=elevation RANGES=2 CONTOURS=off"),
            4 => super::surf_legend(&mut host, "EG AT=0,0"),
            5 => super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=0:0 Main Road"),
            6 => super::super_elev(&mut host, "Main Road"),
            7 => super::super_view(&mut host, "AT=100:200 Main Road"),
            8 => super::section_views(&mut host, "AT=0:0 GROUP=SL Main Road"),
            _ => unreachable!(),
        });
        assert!(host.errors.is_empty(), "{cmd}: {:?}", host.errors);
    }
    // Every area drew text, and all of it names the one style.
    for layer in [
        crate::draw::LAYER_SURF_LEGD,
        crate::sview::LAYER_TABLE,
        crate::ptable::LAYER_POINT_TABLE,
        crate::draw::LAYER_POINTS_LBL,
        crate::superview::LAYER_SUPER_TEXT,
        crate::sview::LAYER_SECT_TEXT,
    ] {
        assert!(!host.texts_on(layer).is_empty(), "no text on {layer}");
    }
    let texts: Vec<&EntityType> = host.doc.entities().filter(|e| matches!(e, EntityType::Text(_))).collect();
    assert!(texts.len() > 30, "only {} texts drawn", texts.len());
    for e in texts {
        let EntityType::Text(t) = e else { unreachable!() };
        assert_eq!(t.style, crate::draw::TEXT_STYLE, "'{}' names the wrong style", t.value);
    }
}

/// The one Civil style (#2411): a drawing with none gets this build's face;
/// a record an older build made — naming the old face, which OCS draws as
/// its stroke font where it is not installed — is moved to this build's
/// face; any other face is left alone.
#[test]
fn the_civil_text_style_moves_only_from_the_old_face() {
    use ocs_plugin_api::host::codec::tables::TextStyle;
    let style_with = |font: &str| {
        let mut style = TextStyle::new(crate::draw::TEXT_STYLE);
        style.true_type_font = font.into();
        style
    };
    let font_after = |style: TextStyle| {
        let mut host = TestHost::new();
        host.doc.text_styles.add(style).unwrap();
        crate::draw::ensure_layers(&mut host);
        host.doc.text_styles.get(crate::draw::TEXT_STYLE).unwrap().true_type_font.clone()
    };
    // A drawing without the style gets it in this build's face.
    let mut fresh = TestHost::new();
    crate::draw::ensure_layers(&mut fresh);
    assert_eq!(fresh.doc.text_styles.get(crate::draw::TEXT_STYLE).unwrap().true_type_font, crate::draw::TEXT_FONT);
    // An old record moves; a face the user chose stays.
    assert_eq!(font_after(style_with(crate::draw::TEXT_FONT_LEGACY)), crate::draw::TEXT_FONT);
    assert_eq!(font_after(style_with("DejaVu Sans")), "DejaVu Sans");
}

/// A legacy style (#2535). With the `CIVIL/TEXTSTYLE` record present the
/// drawing is not read at all and the old face stays; without it the style is
/// moved once and the record written; on a big drawing the record is written,
/// the drawing is not read, one line says the style was not checked, and the
/// next command does not look again. The mark is written BEFORE the read, so a
/// read that kills the plugin cannot repeat.
#[test]
fn the_text_style_check_reads_a_drawing_once_and_never_a_big_one() {
    use ocs_plugin_api::host::codec::tables::TextStyle;
    if crate::draw::TEXT_FONT == crate::draw::TEXT_FONT_LEGACY {
        return; // nothing to upgrade on this platform
    }
    let legacy = || {
        let mut host = TestHost::new();
        let mut style = TextStyle::new(crate::draw::TEXT_STYLE);
        style.true_type_font = crate::draw::TEXT_FONT_LEGACY.into();
        host.doc.text_styles.add(style).unwrap();
        host
    };
    let face = |host: &TestHost| host.doc.text_styles.get(crate::draw::TEXT_STYLE).unwrap().true_type_font.clone();
    let dir = civil_engine::test_support::TempDir::new("style-check");
    // Record present: no read, the old face stays.
    let mut marked = legacy();
    marked.xrecords.insert("TEXTSTYLE".into(), Vec::new());
    crate::draw::ensure_text_style(&mut marked);
    assert_eq!(marked.doc_reads.get(), 0, "a marked drawing is not read");
    assert_eq!(face(&marked), crate::draw::TEXT_FONT_LEGACY);
    // No record, no view (size unknown): marked first, then read once, moved.
    let mut unknown = legacy();
    crate::draw::ensure_text_style(&mut unknown);
    assert_eq!(*unknown.events.borrow(), ["mark", "read"], "the mark comes before the read");
    assert_eq!(face(&unknown), crate::draw::TEXT_FONT);
    crate::draw::ensure_text_style(&mut unknown);
    assert_eq!(unknown.doc_reads.get(), 1, "the second command does not read again");
    // A small view: read once, moved. A big one: not read, said, marked.
    let mut small = legacy();
    small.view = Some(crate::draw::write_view_file(dir.path(), 1 << 20));
    crate::draw::ensure_text_style(&mut small);
    assert_eq!((small.doc_reads.get(), face(&small).as_str()), (1, crate::draw::TEXT_FONT));
    // The view the size came from is closed before the drawing is read, so the
    // host does not keep re-serializing the drawing after every edit (#2539).
    assert_eq!(*small.events.borrow(), ["mark", "close", "read"]);
    let mut big = legacy();
    big.view = Some(crate::draw::write_view_file(dir.path(), crate::draw::BIG_DRAWING_BYTES + 1));
    crate::draw::ensure_text_style(&mut big);
    crate::draw::ensure_text_style(&mut big);
    assert_eq!(big.doc_reads.get(), 0, "a big drawing is not read");
    assert_eq!(*big.events.borrow(), ["mark", "close"], "closed after the measure; the second command measures nothing");
    assert_eq!(face(&big), crate::draw::TEXT_FONT_LEGACY);
    assert!(big.xrecords.contains_key("TEXTSTYLE"));
    assert_eq!(big.infos.iter().filter(|l| l.contains("not checked")).count(), 1, "{:?}", big.infos);
}

/// Station labels across a station equation: stations in the equation's
/// gap do not exist on the alignment, so no tick or label is drawn for
/// them; the equation itself gets one tick and its "back = ahead" text.
#[test]
fn align_labels_skip_equation_gap_stations() {
    let p = hunt_project("hunt15-alignlabels-eq");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 300.0, 1000.0);
    with_config(&p, || super::align_station(&mut host, "Main EQ=1+050:1+150"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let lbl = crate::draw::LAYER_ALIGN_LBL;
    let texts = host.texts_on(lbl);
    assert!(texts.iter().any(|t| t == "1+050.00 = 1+150.00"), "the equation label: {texts:?}");
    // 1+100 lies in the gap (1+050 .. 1+150): it does not exist on the
    // alignment, so neither a label nor a tick is drawn for it.
    assert!(!texts.iter().any(|t| t == "1+100"), "{texts:?}");
    let majors: Vec<&String> = texts.iter().filter(|t| t.starts_with("1+") && !t.contains('=')).collect();
    assert_eq!(majors, ["1+000", "1+200", "1+300", "1+400"], "the gap station is the missing 1+100: {texts:?}");
    // At the equation point (x = 50 here): the equation's own major tick,
    // and the ticks of the back and ahead stations that map there.
    let ticks = host.lines_on(lbl);
    assert_eq!(ticks.iter().filter(|l| (l.start.x - 50.0).abs() < EPS && (l.end.x - 50.0).abs() < EPS).count(), 3, "{ticks:?}");
    assert_eq!(ticks.len(), 33, "32 existing stations (41 less the 9 in the gap) and the equation");
}

// --- RD_ALIGNTABLE ---

#[test]
fn align_table_rows_tags_and_redraw() {
    let p = hunt_project("hunt15-aligntable");
    let mut host = TestHost::new();
    // North 100 m, then east 100 m, R 50: tangent 50, curve 78.5398.
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,100;100,100 R=50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.infos.clear();
    host.undo.clear();
    with_config(&p, || super::align_table(&mut host, "Main TYPE=CURVE AT=10,20"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Geometry Table"]);
    let tabl = crate::sview::LAYER_TABLE;
    let texts = host.texts_on(tabl);
    assert_eq!(texts[0], "Curve Table — Main", "{texts:?}");
    // C1: R 50, length π/2 · 50, Δ 90°, T 50, chord √(50²+50²) at N 45° E.
    for want in ["Tag", "Radius", "Length", "Delta", "Tangent", "Chord", "Chord Bearing", "C1", "50.000", "78.540", "90°00'00.0\"", "70.711", "N 45°00'00.0\" E"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    // Tag mode: the curve's segment label is its tag, not its numbers.
    let lbl = host.texts_on(crate::draw::LAYER_ALIGN_LBL);
    assert!(lbl.iter().any(|t| t == "C1"), "the curve's tag label: {lbl:?}");
    assert!(!lbl.iter().any(|t| t == "Δ 90°00'00.0\"  T 50.000"), "no full curve label: {lbl:?}");
    // The frame's upper-left corner is the typed one.
    let frame = host.lines_on(tabl).into_iter().next().expect("a frame line");
    close(frame.start.x, 10.0);
    close(frame.start.y, 20.0);
    assert_entities_finite(&host);
    // The table carries its CIVIL tag (<alignment>/<Kind>).
    assert_eq!(tagged(&host, &[tabl], &crate::draw::Tag::bare("ATABLE", "Main/Curve")), host.on_layer(tabl).len());

    // The same table at another corner replaces it (one per type).
    let before = host.doc.entities().count();
    with_config(&p, || super::align_table(&mut host, "Main TYPE=CURVE AT=100,200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before);
    let frame = host.lines_on(tabl).into_iter().next().expect("a frame line");
    close(frame.start.x, 100.0);
    close(frame.start.y, 200.0);
    // LIST reads the stored corner back.
    host.infos.clear();
    with_config(&p, || super::align_table(&mut host, "Main LIST"));
    assert!(host.infos.iter().any(|m| m.contains("Curve table at (100.000, 200.000)")), "{:?}", host.infos);

    // DEL takes the table and the tag mode away; the full label comes back.
    with_config(&p, || super::align_table(&mut host, "Main DEL=CURVE"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(tabl).is_empty(), "{:?}", host.texts_on(tabl));
    let lbl = host.texts_on(crate::draw::LAYER_ALIGN_LBL);
    assert!(lbl.iter().any(|t| t == "Δ 90°00'00.0\"  T 50.000"), "the full curve label is back: {lbl:?}");
    assert!(!lbl.iter().any(|t| t == "C1"), "{lbl:?}");

    // A rename carries the stored table and redraws it under the new name.
    with_config(&p, || super::align_table(&mut host, "Main TYPE=LINE AT=0,0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!host.lines_on(tabl).is_empty());
    with_config(&p, || super::align_rename(&mut host, "Main = Main St"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(tabl).iter().any(|t| t == "Line Table — Main St"), "{:?}", host.texts_on(tabl));
    assert_eq!(tagged(&host, &[tabl], &crate::draw::Tag::bare("ATABLE", "Main St/Line")), host.on_layer(tabl).len());
    assert_eq!(tagged(&host, &[tabl], &crate::draw::Tag::bare("ATABLE", "Main/Line")), 0);

    // Deleting the alignment takes any table with it.
    with_config(&p, || super::align_delete(&mut host, "Main St"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.on_layer(tabl).is_empty(), "the table went with its alignment");
}

// --- RD_POINTTABLE ---

#[test]
fn point_table_rows_and_replaces() {
    let p = hunt_project("hunt15-pointtable");
    let points = vec![
        CogoPoint { number: 12, name: None, northing: 1000.5, easting: 2000.25, elevation: Some(100.125), desc: "TREE".into(), layer: None },
        CogoPoint { number: 13, name: None, northing: -2.0, easting: 3.0, elevation: None, desc: String::new(), layer: None },
    ];
    p.save_points(&PointStore { points, groups: vec![PointGroup { name: "Tree Group".into(), points: vec![12, 13], ..Default::default() }], ..Default::default() }).unwrap();
    let mut host = TestHost::new();
    host.undo.clear();
    // AT is (northing, easting): the drawing corner is (easting, northing).
    with_config(&p, || super::point_table(&mut host, "GROUP=Tree_Group AT=0,0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Point Table"]);
    let tabl = crate::ptable::LAYER_POINT_TABLE;
    let texts = host.texts_on(tabl);
    assert_eq!(texts[0], "Point Table", "{texts:?}");
    for want in ["Point", "Northing", "Easting", "Elevation", "Description", "12", "1000.500", "2000.250", "100.125", "TREE", "13", "-2.000", "3.000"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    // Point 13 has no elevation: its Z cell is left out, not "NaN".
    assert_eq!(texts.iter().filter(|t| *t == "13").count(), 1);
    // Rows in the order given, one cell per column above each row's number.
    let frame = host.lines_on(tabl).into_iter().next().expect("a frame line");
    close(frame.start.x, 0.0);
    close(frame.start.y, 0.0);
    assert_entities_finite(&host);
    assert_eq!(tagged(&host, &[tabl], &crate::draw::Tag::point_table()), host.on_layer(tabl).len());

    // A re-run replaces the table: its corner moves and the rows are the
    // points the range holds (a range names numbers, not points).
    let before = host.doc.entities().count();
    with_config(&p, || super::point_table(&mut host, "POINTS=13 AT=60,50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(tabl);
    assert_eq!(texts.iter().filter(|t| *t == "13").count(), 1, "{texts:?}");
    assert!(!texts.iter().any(|t| *t == "12"), "{texts:?}");
    assert!(host.doc.entities().count() < before, "one row narrower: {}", host.doc.entities().count());
    let frame = host.lines_on(tabl).into_iter().next().expect("a frame line");
    close(frame.start.x, 60.0);
    close(frame.start.y, 50.0);

    // Bad input: an unknown group and a range that holds no points.
    with_config(&p, || super::point_table(&mut host, "GROUP=Nope AT=0,0"));
    assert_err(&host, "No point group named 'Nope'");
    with_config(&p, || super::point_table(&mut host, "POINTS=99 AT=0,0"));
    assert_err(&host, "No points to tabulate");
}

// --- RD_PROFLABELS ---

#[test]
fn prof_labels_hand_values_and_toggle() {
    let p = hunt_project("hunt15-proflabels");
    road(&p, 200.0, false);
    save_design(&p, "FG", vec![
        Pvi::new(0.0, 100.0),
        Pvi { station: 100.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) },
        Pvi::new(200.0, 100.0),
    ]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let lbl = crate::plabel::LAYER_PROF_LBL;
    let texts = host.texts_on(lbl);
    // Grades +2 % and −2 %, the PVI box, the BVC/EVC ticks and the crest.
    // K is metres per percent of grade change: 40 m over 4 % is 10.
    for want in ["+2.00%", "-2.00%", "STA: 0+100.00", "Elev: 102.000", "K 10.00", "LVC 40.00", "BVC STA 0+080.00 EL 101.600", "EVC STA 0+120.00 EL 101.600", "HIGH PT 0+100.00 EL 101.800"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert_eq!(texts.iter().filter(|t| *t == "HIGH PT 0+100.00 EL 101.800").count(), 1, "{texts:?}");
    assert_entities_finite(&host);
    // The labels belong to the view, so its redraw replaces them.
    assert_eq!(tagged(&host, &[lbl], &crate::draw::Tag::profile_view("V1")), host.on_layer(lbl).len());

    // The label set is project-wide: turning grades off redraws the view.
    host.undo.clear();
    with_config(&p, || super::prof_labels(&mut host, "GRADES=OFF"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Profile Labels"]);
    let texts = host.texts_on(lbl);
    assert!(!texts.iter().any(|t| t.ends_with('%')), "no grades: {texts:?}");
    assert!(texts.iter().any(|t| t == "STA: 0+100.00"), "the box stays: {texts:?}");
    assert_eq!(texts.iter().filter(|t| *t == "STA: 0+100.00").count(), 1, "no duplicates: {texts:?}");
    assert!(!reloaded(&p).profile_label_set().grades);

    // DEFAULT brings everything back.
    with_config(&p, || super::prof_labels(&mut host, "DEFAULT"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(lbl);
    assert!(texts.iter().any(|t| t == "+2.00%"), "{texts:?}");
    assert_eq!(texts.iter().filter(|t| *t == "+2.00%").count(), 1, "no duplicates: {texts:?}");
}

/// A view whose alignment has been deleted must not stop a label-set
/// change from redrawing the other views (and a view whose design profile
/// is gone still draws).
#[test]
fn prof_labels_with_deleted_sources_still_redraws_the_rest() {
    let p = hunt_project("hunt15-proflabels-gone");
    road(&p, 200.0, false);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)]);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 50.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(200.0, 10.0)], ..Default::default() }).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::profile_view(&mut host, "AT=0:100 NAME=V2 Side"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // The design profile goes: both views still draw, V1 without it.
    p.core().delete_profile("Main Road", "FG").unwrap();
    host.errors.clear();
    host.infos.clear();
    with_config(&p, || super::prof_labels(&mut host, "GRADES=OFF"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("2 profile views redrawn")), "{:?}", host.infos);
    assert!(!host.texts_on(crate::plabel::LAYER_PROF_LBL).iter().any(|t| t.ends_with('%')), "{:?}", host.texts_on(crate::plabel::LAYER_PROF_LBL));

    // The alignment goes too, leaving V1 naming it: V2 is still redrawn,
    // and the one that could not is reported rather than failing the run.
    with_config(&p, || super::align_delete(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).profile_views().len(), 2);
    host.errors.clear();
    host.infos.clear();
    with_config(&p, || super::prof_labels(&mut host, "DEFAULT"));
    assert!(host.errors.is_empty(), "one bad view is not a command failure: {:?}", host.errors);
    assert!(host.texts_on(crate::plabel::LAYER_PROF_LBL).iter().any(|t| t.ends_with('%')), "V2 got its grades back: {:?}", host.texts_on(crate::plabel::LAYER_PROF_LBL));
    assert!(host.infos.iter().any(|m| m.contains("'V1'") && m.contains("not redrawn")), "the orphan is named: {:?}", host.infos);
}

/// Every stored view failing is not "no views": RD_PROFILEDRAW says none
/// could be redrawn and names each failure, rather than asking for one.
#[test]
fn profile_draw_says_when_none_could_be_redrawn() {
    let p = hunt_project("hunt15-proflabels-all-gone");
    road(&p, 200.0, false);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(200.0, 100.0)]);
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=0:0 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_delete(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.errors.clear();
    host.infos.clear();
    with_config(&p, || super::profile_draw(&mut host, ""));
    assert_err(&host, "None of the 1 profile view could be redrawn");
    assert!(!host.errors.last().unwrap().contains("No profile views to draw"), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("'V1'") && m.contains("not redrawn")), "{:?}", host.infos);
}

// --- RD_STAOFFLABEL ---
#[test]
fn staoff_labels_hand_values_equations_and_redraw() {
    let p = hunt_project("hunt15-staoff");
    // North-running 120 m, displayed 0+050 becomes 1+150 at internal 50.
    road(&p, 120.0, true);
    let mut host = TestHost::new();
    host.undo.clear();
    // East of a north-running line is its right; west is its left.
    with_config(&p, || super::staoff_label(&mut host, "Main Road AT=5,20;-5,60;-2,60"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Station / Offset Label"]);
    let lbl = crate::draw::LAYER_ALIGN_LBL;
    let texts = host.texts_on(lbl);
    // (easting, northing) (5,20): station 0+020, 5 m right; (-5,60): station
    // 0+160 (past the equation 0+050 = 0+150), 5 m left; (-2,60): 2 m left.
    for want in ["STA 0+020.00", "OFF 5.00 R", "STA 0+160.00", "OFF 2.00 L", "OFF 5.00 L"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert_entities_finite(&host);
    // The two labels at 0+160 are separate labels, both drawn once.
    assert_eq!(texts.iter().filter(|t| *t == "STA 0+160.00").count(), 2, "{texts:?}");
    // Stored and read back through a fresh open.
    assert_eq!(reloaded(&p).staoff_labels("Main Road").len(), 3);

    // LIST shows the values; DEL takes one.
    host.infos.clear();
    with_config(&p, || super::staoff_label(&mut host, "Main Road LIST"));
    let listing: Vec<&String> = host.infos.iter().filter(|m| m.contains("STA ")).collect();
    assert_eq!(listing.len(), 3, "{:?}", host.infos);
    assert!(listing[0].contains("STA 0+020.00"), "{:?}", host.infos);
    with_config(&p, || super::staoff_label(&mut host, "Main Road DEL=2"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).staoff_labels("Main Road").len(), 2);

    // A point beyond MAXOFF gets no label, and nothing is added when all
    // of them are.
    host.errors.clear();
    with_config(&p, || super::staoff_label(&mut host, "Main Road AT=20,20 MAXOFF=10"));
    assert_err(&host, "beyond MAXOFF=10 m");
    assert_err(&host, "Nothing added");
    assert_eq!(reloaded(&p).staoff_labels("Main Road").len(), 2);

    // A point not beside it is refused, and nothing changes.
    host.errors.clear();
    with_config(&p, || super::staoff_label(&mut host, "Main Road AT=50,5000"));
    assert_err(&host, "is not beside 'Main Road'. Nothing added.");
    assert_eq!(reloaded(&p).staoff_labels("Main Road").len(), 2);

    // A stored label whose point is not beside it (a damaged or edited
    // file) shows "?" and warns; the drawing stays finite.
    p.save_staoff_labels("Main Road", &[[5000.0, 5000.0]]).unwrap();
    host.infos.clear();
    host.errors.clear();
    with_config(&p, || super::align_draw(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(lbl).iter().any(|t| t == "?"), "{:?}", host.texts_on(lbl));
    assert!(host.infos.iter().any(|m| m.contains("not beside the alignment; shown as ?")), "{:?}", host.infos);
    assert_entities_finite(&host);
    p.save_staoff_labels("Main Road", &[[20.0, 5.0], [60.0, -2.0]]).unwrap();

    // A rename moves the labels with the alignment and draws them under
    // the new name; a redraw does not double them.
    host.errors.clear();
    with_config(&p, || super::align_rename(&mut host, "Main Road = Ridge"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).staoff_labels("Ridge").len(), 2);
    let n = host.texts_on(lbl).len();
    with_config(&p, || super::align_draw(&mut host, "Ridge"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.texts_on(lbl).len(), n, "no second set of labels");

    // Deleting the alignment takes its labels and their file away.
    with_config(&p, || super::align_delete(&mut host, "Ridge"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(lbl).is_empty(), "the labels went with it: {:?}", host.texts_on(lbl));
    assert!(reloaded(&p).staoff_labels("Ridge").is_empty());
}

/// A stored name with a space at its end (a real Cad_Test spelling) says
/// what is wrong and asks for a rename, as RD_ALIGNOFFSET does, rather than
/// "No alignment named", in the label and table lookups too.
#[test]
fn names_with_spaces_at_their_ends_say_rename() {
    let p = hunt_project("hunt15-label-space");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 300.0, 0.0);
    let mut d = p.alignment("Main").unwrap();
    d.name = Some("Main ".into());
    p.save_alignment(&d).unwrap();
    p.delete_alignment("Main").unwrap();
    host.errors.clear();

    let want = "has doubled, leading or trailing spaces, which the typed line can't carry; rename it first";
    for line in ["ALIGN=Main LIST", "Main AT=0,0", "Main AT=5,0"] {
        host.errors.clear();
        with_config(&p, || match line {
            "ALIGN=Main LIST" => super::align_labels(&mut host, line),
            "Main AT=0,0" => super::align_table(&mut host, line),
            _ => super::staoff_label(&mut host, line),
        });
        assert_err(&host, want);
        let e = host.errors.last().unwrap();
        assert!(e.contains("'Main '"), "{line}: {e:?}");
        assert!(!e.contains("No alignment named"), "{line}: {e:?}");
    }

    // The `_` spelling still reaches the stored name.
    host.errors.clear();
    with_config(&p, || super::align_labels(&mut host, "ALIGN=Main_ LIST"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

// --- RD_SURFLABEL ---

#[test]
fn surf_labels_hand_values_and_redraw() {
    let p = hunt_project("hunt15-surflabel");
    // A plane rising 10 m per 100 m east: z = 100 + 0.1 e.
    let pts = [(0.0, 0.0, 100.0), (0.0, 100.0, 110.0), (100.0, 0.0, 100.0), (100.0, 100.0, 110.0)].iter().map(|&(n, e, z)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "Ground".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    let mut host = TestHost::new();
    host.undo.clear();
    with_config(&p, || super::surf_label(&mut host, "Ground SPOT AT=50,50;100,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Spot / Slope Labels"]);
    let spot = crate::draw::LAYER_TOPO_SPOT;
    let texts = host.texts_on(spot);
    assert!(texts.iter().any(|t| t == "105.00"), "spot at (50,50): {texts:?}");
    assert!(texts.iter().any(|t| t == "110.00"), "spot at (100,100): {texts:?}");
    assert_entities_finite(&host);
    let all: usize = crate::draw::SURFACE_LAYERS.iter().map(|l| host.on_layer(l).len()).sum();
    assert_eq!(tagged(&host, &crate::draw::SURFACE_LAYERS, &crate::draw::Tag::surface("Ground")), all);

    // A one-point slope and a two-point slope: 10 % down to the west.
    host.infos.clear();
    with_config(&p, || super::surf_label(&mut host, "Ground SLOPE AT=20,50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::surf_label(&mut host, "Ground SLOPE2 AT=0,50;100,50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(spot);
    assert_eq!(texts.iter().filter(|t| *t == "10.00%").count(), 2, "{texts:?}");
    // The one-point slope's arrow points downhill (west): its longest line
    // runs from east to west.
    let lines = host.lines_on(spot);
    assert!(lines.iter().any(|l| l.start.x - l.end.x > 2.0), "an arrow to the west: {lines:?}");

    // Editing the surface and redrawing updates the values; the old
    // drawing is replaced, not doubled.
    let mut s = p.surface("Ground").unwrap();
    let pts = [(0.0, 0.0, 101.0), (0.0, 100.0, 111.0), (100.0, 0.0, 101.0), (100.0, 100.0, 111.0)].iter().map(|&(n, e, z)| (Point::new(n, e), z)).collect::<Vec<_>>();
    s.tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&s).unwrap();
    let before = host.texts_on(spot).len();
    with_config(&p, || super::surf_draw(&mut host, "Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(spot);
    assert!(texts.iter().any(|t| t == "106.00"), "the updated spot: {texts:?}");
    assert!(!texts.iter().any(|t| t == "105.00"), "the old value is gone: {texts:?}");
    assert_eq!(texts.len(), before, "no duplicate labels: {texts:?}");
    assert_eq!(reloaded(&p).surface_labels("Ground").len(), 4);

    // A stored label whose point is off the surface shows '?' and warns.
    p.save_surface_labels("Ground", &[SurfaceLabel::Spot { at: [500.0, 500.0] }]).unwrap();
    host.infos.clear();
    with_config(&p, || super::surf_draw(&mut host, "Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.texts_on(spot).iter().any(|t| t == "?"), "{:?}", host.texts_on(spot));
    assert!(host.infos.iter().any(|m| m.contains("off the surface; shown as ?")), "{:?}", host.infos);

    // An off-surface add is refused, and the labels stay as they were.
    host.errors.clear();
    with_config(&p, || super::surf_label(&mut host, "Ground SPOT AT=500,500"));
    assert_err(&host, "is off surface 'Ground'. Nothing added.");
    assert_eq!(reloaded(&p).surface_labels("Ground").len(), 1);
}

// --- RD_VOLUMETABLE ---

#[test]
fn volume_table_hand_rows_and_replaces() {
    let p = volume_project("hunt15-volumetable");
    let mut g = SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    host.undo.clear();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100:200 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Volume Table"]);
    let tabl = crate::sview::LAYER_TABLE;
    let texts = host.texts_on(tabl);
    assert_eq!(texts[0], "Volumes: Main (SL vs old_ground)", "{texts:?}");
    // The composer lane's datum falls from 1.00 m at the centre to 0.93 m
    // at the edge, so fill = (1.00 + 0.93)/2 × 3.5 = 3.3775 m² at every
    // section. The first row is the start (no volume yet); the next at
    // 10 m is (3.3775 + 3.3775)/2 × 10 = 33.775 m³, shown "33.77" (the
    // stored value is a hair under 33.775). Cum Fill at 0+020 is 67.55,
    // and Cum Net is the same: net is fill − cut, fill positive, and
    // there is no cut (so 67.55 is in the table twice).
    for want in ["Station", "Cut Area", "Fill Area", "Cut Vol", "Fill Vol", "Cum Cut", "Cum Fill", "Cum Net (fill positive)", "0+000.00", "0+010.00", "0+020.00", "3.38", "33.77", "67.55"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert_entities_finite(&host);
    assert_eq!(tagged(&host, &[tabl], &crate::draw::Tag::bare("VTABLE", "Main/SL")), host.on_layer(tabl).len());

    // A redraw replaces the table: one set of entities, not two.
    let before = host.doc.entities().count();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=0:0 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), before);
    let frame = host.lines_on(tabl).into_iter().next().expect("a frame line");
    close(frame.start.x, 0.0);
    close(frame.start.y, 0.0);

    // Nothing to tabulate is refused before any drawing.
    with_config(&p, || super::volume_table(&mut host, "GROUP=Nope CORRIDOR=Main SURF=old_ground AT=0:0 Main Road"));
    assert_err(&host, "no sample line group 'Nope'");
}

/// `AT=x,y`, as the other tables accept, is the table's corner as well as
/// the picked `AT=x:y` spelling.
#[test]
fn volume_table_takes_the_comma_at_spelling() {
    let p = volume_project("hunt15-volumetable-at");
    let mut g = SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    (g.left, g.right) = (20.0, 20.0);
    p.save_sample_group(&g).unwrap();
    let p = reloaded(&p);
    let mut host = TestHost::new();
    with_config(&p, || super::volume_table(&mut host, "GROUP=SL CORRIDOR=Main SURF=old_ground AT=100,200 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let frame = host.lines_on(crate::sview::LAYER_TABLE).into_iter().next().expect("a frame line");
    close(frame.start.x, 100.0);
    close(frame.start.y, 200.0);
    assert_entities_finite(&host);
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

/// A copy of the user's Cad_Test project: every alignment draws its labels
/// and its segment table with finite text, and a name with a trailing space
/// keeps the documented "No alignment named" refusal for the table (the
/// drawing command takes the whole line as the name and finds it). The
/// original is never written.
#[test]
fn labels_on_a_copy_of_cad_test() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align").is_dir() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("hunt15-real");
    copy_dir(&src, &root.path().join("Cad_Test"));
    let p = Project::open(root.path(), "Cad_Test").unwrap();
    let names: Vec<String> = reloaded(&p).alignments().into_iter().filter_map(|a| a.name).collect();
    assert!(!names.is_empty(), "Cad_Test has alignments");
    let spellable = names.iter().filter(|n| !n.ends_with(' ')).count();
    let mut host = TestHost::new();
    with_config(&p, || super::align_labels(&mut host, "MAJOR=100 MINOR=10 TEXT=2"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // Every alignment draws; the trailing-space name is found by the
    // drawing command, which takes the whole line as its name.
    let mut drawn = 0;
    for name in &names {
        host.errors.clear();
        with_config(&p, || super::align_draw(&mut host, name));
        assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
        drawn += 1;
    }
    assert_eq!(drawn, names.len());
    assert_entities_finite(&host);

    // A segment table for each: the stored name with a trailing space says
    // what is wrong and asks for a rename, as RD_ALIGNOFFSET does.
    let mut tables = 0;
    for name in &names {
        host.errors.clear();
        with_config(&p, || super::align_table(&mut host, &format!("{name} TYPE=SEGMENT AT=0,0")));
        if name.ends_with(' ') {
            assert_vec_has(&host.errors, "has doubled, leading or trailing spaces", name);
            assert_vec_has(&host.errors, "rename it first", name);
        } else {
            assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
            tables += 1;
        }
    }
    assert_eq!(tables, spellable);
    assert_entities_finite(&host);

    // A station/offset label beside each of the first five alignments: its
    // two lines are finite and carry the displayed stations.
    let lbl = crate::draw::LAYER_ALIGN_LBL;
    for name in names.iter().filter(|n| !n.ends_with(' ')).take(5) {
        let Ok(a) = Alignment::new(&reloaded(&p).alignment(name).unwrap()) else { continue };
        let mid = a.sta_start + a.length / 2.0;
        let Ok((q, left)) = a.orthogonal_at_station(mid, civil_engine::alignment::Side::Left) else { continue };
        let at = Point::new(q.n + 5.0 * left.n, q.e + 5.0 * left.e);
        host.errors.clear();
        with_config(&p, || super::staoff_label(&mut host, &format!("{name} AT={:.3},{:.3}", at.e, at.n)));
        assert!(host.errors.is_empty(), "{name:?}: {:?}", host.errors);
        assert!(host.texts_on(lbl).iter().any(|t| t.starts_with("STA ")), "{name:?}: {:?}", host.texts_on(lbl));
    }
    assert_entities_finite(&host);
}

/// The last error contains `want` (with the name in the message).
#[track_caller]
fn assert_vec_has(errors: &[String], want: &str, name: &str) {
    let e = errors.last().unwrap_or_else(|| panic!("{name:?}: no error, wanted {want:?}"));
    assert!(e.contains(want), "{name:?}: {e:?} does not contain {want:?}");
}

/// Hunt 37 (#2519): erasing a corridor's drawing finds its entities with the
/// host's tag query (pages, not a `ReadRecord` request per entity) and takes
/// exactly the lines of that tag: not the other corridor's on the same layer,
/// not an untagged line, across more than one page of 2000.
#[test]
fn erase_tagged_through_the_query_takes_only_its_tag() {
    use crate::draw::{self, Tag};
    let layer = "C-CORR-SECT";
    let mut host = TestHost::new();
    host.add_layer(LayerConfig { name: layer.into(), ..Default::default() });
    let line = |x: f64| {
        let mut l = Line::from_coords(x, 0.0, 0.0, x + 1.0, 1.0, 0.0);
        l.common.layer = layer.into();
        EntityType::Line(l)
    };
    // Two draws of 2500 (each under the size that is added in one batch, which
    // this mock does not read tags back from): 5000 lines, three pages.
    let n = 5000;
    for part in 0..2 {
        draw::add_tagged(&mut host, (0..n / 2).map(|i| line(f64::from(i + part))).collect(), &Tag::corridor("Road"));
    }
    draw::add_tagged(&mut host, (0..n / 2).map(|i| line(f64::from(i))).collect(), &Tag::corridor("Road_2"));
    host.add_entity(line(-5.0)); // no tag
    assert_eq!(host.on_layer(layer).len(), n as usize * 3 / 2 + 1);

    assert_eq!(draw::erase_tagged(&mut host, &[layer], &Tag::corridor("road")), n as usize, "every page, names ignore case");
    assert_eq!(host.on_layer(layer).len(), n as usize / 2 + 1);
    assert_eq!(draw::erase_tagged(&mut host, &[layer], &Tag::corridor("Road")), 0, "nothing of it is left");
    assert_eq!(draw::erase_tagged(&mut host, &[layer], &Tag::corridor("Road_2")), n as usize / 2);
    assert_eq!(host.on_layer(layer).len(), 1, "the untagged line stays");
}

/// Hunt 37 (#2524): a page of the tag query is sized from the biggest entity
/// seen, so even a layer of very big polylines never asks for a reply near the
/// host's 64 MiB message limit (an over-size reply is dropped, no answer).
#[test]
fn tag_query_page_size_follows_the_biggest_entity() {
    use crate::draw::next_page_limit;
    const MAX_MESSAGE: usize = 64 * 1024 * 1024;
    assert_eq!(next_page_limit(0, 0), 128, "small first page before anything is measured");
    assert_eq!(next_page_limit(200, 128), 2000, "grows at most sixteen times a page, to the cap");
    assert_eq!(next_page_limit(200, 1000), 2000, "tiny entities: the cap");
    let mut limit = next_page_limit(0, 0);
    let mut pages = 0;
    while limit < 2000 {
        limit = next_page_limit(200, limit);
        pages += 1;
    }
    assert!(pages <= 3, "{pages} pages to reach the cap");
    for big in [33_000usize, 1 << 20, 4 << 20, 16 << 20, 100 << 20] {
        // page weight in JSON-sized bytes, with room for an entity twice the biggest seen
        let l = next_page_limit(big, 2000);
        assert!(l >= 1);
        if big <= 16 << 20 {
            assert!(l * big * 2 <= MAX_MESSAGE, "{l} x {big} bytes");
        }
    }
    assert_eq!(next_page_limit(33_000, 2000), 1016);
}

/// Writes the drawing for the big-layer hunt (#2524): `CIVIL_BIG_DXF` names the
/// file; 2000 polylines of 1500 vertices (~40 KB each, over 64 MiB together)
/// on C-TOPO-MAJR, each tagged as the surface `_Existing Ground` (Cad_Test). Not a test: `tools/hunt_big.py`
/// runs it with `--ignored` and opens the file in the real host.
#[test]
#[ignore]
fn write_big_layer_dxf() {
    use ocs_plugin_api::host::acadrust::entities::{LwPolyline, LwVertex};
    use ocs_plugin_api::host::acadrust::io::dxf::DxfWriter;
    use ocs_plugin_api::host::acadrust::tables::AppId;
    let path = std::env::var("CIVIL_BIG_DXF").expect("CIVIL_BIG_DXF");
    let mut doc = Document::new();
    doc.app_ids.add(AppId::new("CIVIL")).ok();
    let record = crate::draw::Tag::surface("_Existing Ground").record();
    // CIVIL_BIG_LEGACY=1: the drawing already holds the Civil text style in the
    // old face and no CIVIL/TEXTSTYLE record, as an older build left it (#2535).
    if std::env::var_os("CIVIL_BIG_LEGACY").is_some() {
        let mut style = ocs_plugin_api::host::codec::tables::TextStyle::new(crate::draw::TEXT_STYLE);
        style.true_type_font = crate::draw::TEXT_FONT_LEGACY.into();
        doc.text_styles.add(style).expect("style");
    }
    let n: i32 = std::env::var("CIVIL_BIG_N").ok().and_then(|v| v.parse().ok()).unwrap_or(2000);
    let verts: i32 = std::env::var("CIVIL_BIG_V").ok().and_then(|v| v.parse().ok()).unwrap_or(1500);
    for i in 0..n {
        let mut p = LwPolyline::new();
        for v in 0..verts {
            p.add_vertex(LwVertex::from_coords(f64::from(v) * 0.37, f64::from(i) * 3.1 + f64::from(v % 7)));
        }
        p.common.layer = "C-TOPO-MAJR".into();
        p.common.extended_data.upsert_record(record.clone());
        doc.add_entity(EntityType::LwPolyline(p)).expect("add");
    }
    DxfWriter::new(&doc).write_to_file(&path).expect("write dxf");
}

// --- RD_LABELSIZE ---

/// Each layer's distinct text heights, in micrometres (so they compare).
fn layer_heights(host: &TestHost) -> std::collections::BTreeMap<String, std::collections::BTreeSet<i64>> {
    let mut out: std::collections::BTreeMap<String, std::collections::BTreeSet<i64>> = Default::default();
    for e in host.doc.entities() {
        if let EntityType::Text(t) = e {
            out.entry(t.common.layer.clone()).or_default().insert((t.height * 1e6).round() as i64);
        }
    }
    out
}

/// `RD_LABELSIZE +` multiplies every label family's text by 1.25 — plan
/// labels, profile view, section views and sample lines, superelevation
/// view, points and surface spot labels — in one undo group, leaves an
/// undrawn view undrawn, and `-` puts every height back.
#[test]
fn label_size_scales_every_family_in_one_undo_group() {
    let p = hunt_project("hunt15-labelsize");
    road(&p, 300.0, false);
    save_design(&p, "FG", vec![Pvi::new(0.0, 1.0), Pvi::new(150.0, 3.0), Pvi::new(300.0, 1.0)]);
    p.save_surface(&flat_surface("Ground", 0.0)).unwrap();
    p.save_surface_labels("Ground", &[SurfaceLabel::Spot { at: [50.0, 50.0] }]).unwrap();
    p.save_points(&PointStore {
        points: vec![CogoPoint { number: 1, name: None, northing: 5.0, easting: 5.0, elevation: Some(100.0), desc: "TREE".into(), layer: None }],
        ..Default::default()
    })
    .unwrap();
    p.save_super_file("Main Road", &civil_engine::superelevation::SuperFile::default()).unwrap();
    p.save_sample_group(&SampleLines::new("G", "Main Road")).unwrap();
    p.save_section_views(&[crate::sview::SectionViews::new("Main Road", "G", [-600.0, 0.0])]).unwrap();
    p.save_profile_views(&[crate::pview::ProfileView::new("V", "Main Road", [600.0, 0.0]), crate::pview::ProfileView::new("V2", "Main Road", [600.0, 400.0])]).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || {
        super::align_draw(&mut host, "Main Road");
        super::point_draw(&mut host, "");
        super::surf_draw(&mut host, "Ground");
        super::super_view(&mut host, "Main Road AT=0:-400");
    });
    let a = civil_engine::alignment::Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    super::profile::draw_profile_view(&mut host, &p, &p.profile_views()[0]).unwrap();
    super::corridor::draw_group(&mut host, &p, &a, &p.sample_groups("Main Road")[0]).unwrap();
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let before = layer_heights(&host);
    for family in [
        crate::draw::LAYER_ALIGN_LBL,
        crate::pview::LAYER_PROF_TEXT,
        crate::sview::LAYER_SECT_TEXT,
        crate::superview::LAYER_SUPER_TEXT,
        crate::draw::LAYER_POINTS_LBL,
        crate::draw::LAYER_TOPO_SPOT,
    ] {
        assert!(before.contains_key(family), "{family} has text before: {before:?}");
    }
    let undo = host.undo.len();
    with_config(&p, || super::label_size(&mut host, "+"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo[undo..], ["Label Size".to_string()], "one undo group");
    let after = layer_heights(&host);
    for (layer, hs) in &before {
        let want: std::collections::BTreeSet<i64> = hs.iter().map(|h| (*h as f64 * 1.25).round() as i64).collect();
        assert_eq!(after.get(layer), Some(&want), "{layer}: every height × 1.25");
    }
    assert!(!super::profile::view_drawn(&host, "V2"), "an undrawn view stays undrawn");
    assert!(host.infos.last().unwrap().contains("label size ×1.25"), "{:?}", host.infos.last());
    with_config(&p, || super::label_size(&mut host, "-"));
    assert_eq!(layer_heights(&host), before, "- puts every height back");
    assert_eq!(host.undo.len(), undo + 2);
}

/// `RD_ALIGNDELETE NAMES=… / MATCH=…`: an unknown name refuses the whole
/// batch; a batch erases every named alignment in one undo group with one
/// summary line, and leaves the others drawn.
#[test]
fn align_delete_batch_is_one_undo_group() {
    let p = hunt_project("align-delete-batch");
    let mut host = TestHost::new();
    for name in ["L1", "L2", "Main", "Side St"] {
        straight(&p, &mut host, &name.replace(' ', "_"), 200.0, 0.0);
    }
    let drawn = |host: &TestHost, name: &str| tagged(host, &crate::draw::ALIGN_LAYERS, &crate::draw::Tag::alignment(name));
    assert!(["L1", "L2", "Main", "Side St"].iter().all(|n| drawn(&host, n) > 0));
    let (undos, infos) = (host.undo.len(), host.infos.len());

    with_config(&p, || super::align_delete(&mut host, "NAMES=L1,Nope,Main"));
    assert_err(&host, "No alignment named 'Nope'");
    assert_eq!(reloaded(&p).alignments().len(), 4, "nothing was deleted");
    assert_eq!((host.undo.len(), drawn(&host, "L1") > 0), (undos, true));
    host.errors.clear();
    host.infos.truncate(infos);

    with_config(&p, || super::align_delete(&mut host, "MATCH=L*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let left: Vec<String> = reloaded(&p).alignments().into_iter().filter_map(|a| a.name).collect();
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|n| n == "Main" || n == "Side St"), "{left:?}");
    assert_eq!((drawn(&host, "L1"), drawn(&host, "L2")), (0, 0));
    assert!(drawn(&host, "Main") > 0 && drawn(&host, "Side St") > 0);
    assert_eq!(host.undo.len(), undos + 1, "one undo group");
    assert_eq!(host.undo.last().unwrap(), "Delete Alignment");
    assert_eq!(host.infos.len(), infos + 1, "one summary line: {:?}", host.infos);
    assert!(host.infos.last().unwrap().contains("deleted 2 alignments") && host.infos.last().unwrap().contains("'L1', 'L2'"), "{:?}", host.infos);
    assert!(p.dir.join("align").join("deleted").is_dir());

    with_config(&p, || super::align_delete(&mut host, "NAMES=side_st,MAIN"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p).alignments().is_empty());
    assert_eq!(host.undo.len(), undos + 2);
    assert_eq!(drawn(&host, "Main") + drawn(&host, "Side St"), 0);
}
