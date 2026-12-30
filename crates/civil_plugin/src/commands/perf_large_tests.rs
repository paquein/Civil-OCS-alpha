// SPDX-License-Identifier: GPL-3.0-or-later
//! Performance on an L101-size corridor (night job 3, 2026-11-23): the four
//! paths the user waits on, measured on a fake host that counts every host
//! request as the real plugin-side `HostApi` makes them.
//!
//! 1. **Selection**: a click on a corridor line (`objsel::expand` to its
//!    region tints, the grips' `SelectionChangedV4` handling, the Civil
//!    Properties fill), then the echo of the selection `objsel` set.
//! 2. **Edge grips**: the declaration batch on the selected corridor, and
//!    a drag (begin, 20 moves, settle with its rebuild and redraw).
//! 3. **Region highlight**: `RegionWatch::tick` (first show, an unchanged
//!    tick, another region), and the region readability drawing.
//! 4. **Rebuild**: `RD_REBUILD <corridor>` over a drawn corridor, with the
//!    grips' refresh that follows every command.
//!
//! A corridor this size (about 35 stations of 10 points) builds in a few
//! milliseconds; what the user waits for is the host. Each request is a
//! round trip to OCS: about 100 ms when the host is idle (the notification
//! and worker paths) and about 5.6 ms inside a command (`docs/lag-check.md`).
//! So each path is reported as plugin time plus requests, and the test
//! below bounds the request counts, which are exact and repeatable.
//!
//! `perf_synthetic` is the regression test. `perf_real_copy` (`#[ignore]`)
//! runs the same paths on a copy of a real project:
//! `CIVIL_PERF_PROJECT=~/.cache/perf-lewvan CIVIL_PERF_CORRIDOR=L101
//! cargo test -p civil_plugin perf_real_copy -- --ignored --nocapture`.
//! It copies the folder again before it writes anything.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::region_live_watch::RegionWatch;
use civil_engine::region_live::{write_region, LiveRegion};
use ocs_plugin_api::host::{CustomGripEvent, CustomGripPhase as Ph, EntityPage, HostNotification, PluginGrip, PluginGripShape, PluginRequestError, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

/// One host request while the host is idle, and inside a command
/// (`docs/lag-check.md`, parts 1 and 3).
const IDLE_MS: f64 = 100.0;
const BUSY_MS: f64 = 5.6;

type Counts = BTreeMap<&'static str, usize>;

fn total(c: &Counts) -> usize {
    c.values().sum()
}

/// Does `layer` match the host's query pattern (a trailing `*` is a prefix)?
fn layer_matches(layer: &str, pattern: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => layer.to_ascii_uppercase().starts_with(&prefix.to_ascii_uppercase()),
        None => layer.eq_ignore_ascii_case(pattern),
    }
}

/// The host's `QueryEntities` over `entities` (each with its records on it).
fn answer_query<'a>(entities: impl Iterator<Item = &'a EntityType>, query: &str) -> EntityPage {
    let q: serde_json::Value = serde_json::from_str(query).unwrap_or_default();
    let handles: Option<HashSet<u64>> = q["handles"].as_array().map(|a| a.iter().filter_map(|h| u64::from_str_radix(h.as_str()?, 16).ok()).collect());
    let app = q["xdata_app"].as_str();
    let all: Vec<&EntityType> = entities
        .filter(|e| q["layer"].as_str().is_none_or(|l| layer_matches(&e.common().layer, l)))
        .filter(|e| handles.as_ref().is_none_or(|hs| hs.contains(&u64::from(e.common().handle))))
        .filter(|e| app.is_none_or(|a| e.common().extended_data.get_record(a).is_some()))
        .collect();
    let offset = q["offset"].as_u64().unwrap_or(0) as usize;
    let limit = q["limit"].as_u64().unwrap_or(1000) as usize;
    let count = all.len() as u64;
    let entities: Vec<EntityType> = all.into_iter().skip(offset).take(limit).cloned().collect();
    let end = (offset + entities.len()) as u64;
    EntityPage { entities, count, next_offset: (end < count).then_some(end) }
}

/// The drawing behind the plugin request sender (the notification and
/// worker paths): a copy of the host's entities with their tags on them.
#[derive(Default)]
struct PerfDrawing {
    entities: Mutex<BTreeMap<u64, EntityType>>,
    calls: Mutex<Counts>,
    /// Entities sent to the plugin in answers.
    sent: AtomicUsize,
    next: AtomicU64,
    selection: Mutex<Vec<Handle>>,
    grips: Mutex<Vec<PluginGrip>>,
}

impl PerfDrawing {
    fn take(&self) -> (Counts, usize) {
        (std::mem::take(&mut *self.calls.lock().unwrap()), self.sent.swap(0, Ordering::Relaxed))
    }
}

impl PluginRequestSender for PerfDrawing {
    fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
        let mut ents = self.entities.lock().unwrap();
        let (kind, response): (&'static str, PluginResponse) = match req {
            PluginRequest::QueryEntities { query } => {
                let page = answer_query(ents.values(), &query);
                self.sent.fetch_add(page.entities.len(), Ordering::Relaxed);
                ("QueryEntities", PluginResponse::EntityPage(Ok(page)))
            }
            PluginRequest::GetEntitiesBatch { handles } => {
                self.sent.fetch_add(handles.len(), Ordering::Relaxed);
                ("GetEntitiesBatch", PluginResponse::GetEntitiesBatchResult(Ok(handles.iter().map(|h| ents.get(&u64::from(*h)).cloned()).collect())))
            }
            PluginRequest::ReadRecord { handle, app_name } => {
                ("ReadRecord", PluginResponse::Record(ents.get(&u64::from(handle)).and_then(|e| e.common().extended_data.get_record(&app_name).cloned())))
            }
            PluginRequest::ReadXRecord { .. } => ("ReadXRecord", PluginResponse::XRecordEntries(Ok(Vec::new()))),
            PluginRequest::SetSelection { handles } => {
                *self.selection.lock().unwrap() = handles;
                ("SetSelection", PluginResponse::SelectionResult(Ok(())))
            }
            PluginRequest::SetPluginGrips { grips, .. } => {
                *self.grips.lock().unwrap() = grips;
                ("SetPluginGrips", PluginResponse::SetPluginGripsResult(Ok(())))
            }
            PluginRequest::AddEntities(list) => {
                let handles = list
                    .into_iter()
                    .map(|mut e| {
                        let h = 900_000 + self.next.fetch_add(1, Ordering::Relaxed);
                        e.common_mut().handle = Handle::new(h);
                        ents.insert(h, e);
                        Handle::new(h)
                    })
                    .collect();
                ("AddEntities", PluginResponse::Handles(handles))
            }
            PluginRequest::UpdateEntity(e) => {
                let h = u64::from(e.common().handle);
                ("UpdateEntity", PluginResponse::Bool(ents.contains_key(&h) && ents.insert(h, e).is_some()))
            }
            PluginRequest::RemoveEntity { handle } => ("RemoveEntity", PluginResponse::Bool(ents.remove(&u64::from(handle)).is_some())),
            PluginRequest::WriteRecord { handle, record } => (
                "WriteRecord",
                match ents.get_mut(&u64::from(handle)) {
                    Some(e) => {
                        e.common_mut().extended_data.upsert_record(record);
                        PluginResponse::Bool(true)
                    }
                    None => PluginResponse::Bool(false),
                },
            ),
            PluginRequest::AddLayer(_) => ("AddLayer", PluginResponse::OptHandle(None)),
            PluginRequest::UpdatePanel { .. } => ("UpdatePanel", PluginResponse::Ok),
            PluginRequest::PushInfo(_) | PluginRequest::PushOutput(_) | PluginRequest::PushError(_) => ("Push", PluginResponse::Ok),
            _ => ("Other", PluginResponse::Ok),
        };
        *self.calls.lock().unwrap().entry(kind).or_default() += 1;
        Ok(response)
    }
}

/// The sender a host session hands out: the shared drawing.
struct Shared(Arc<PerfDrawing>);

impl PluginRequestSender for Shared {
    fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
        self.0.request(req)
    }
}

/// The command path's host: a real `Document` and `CIVIL` records, as the
/// other fake hosts, counting each call that is a request to OCS in the
/// real plugin-side host (`ocs_plugin_api` `ipc/v4/client.rs`): a record
/// read is one unless that record was read before in this session.
struct PerfHost {
    doc: Document,
    records: HashMap<u64, ExtendedDataRecord>,
    selected: Vec<Handle>,
    grips: Vec<PluginGrip>,
    errors: Vec<String>,
    infos: Vec<String>,
    undo: Vec<String>,
    calls: RefCell<Counts>,
    read: RefCell<HashSet<u64>>,
    view_open: Cell<bool>,
    xrecords: HashMap<String, Vec<ocs_plugin_api::host::XRecordEntry>>,
    drawing: Arc<PerfDrawing>,
}

impl PerfHost {
    fn new() -> Self {
        Self {
            doc: Document::new(),
            records: HashMap::new(),
            selected: Vec::new(),
            grips: Vec::new(),
            errors: Vec::new(),
            infos: Vec::new(),
            undo: Vec::new(),
            calls: RefCell::new(Counts::new()),
            read: RefCell::new(HashSet::new()),
            view_open: Cell::new(false),
            xrecords: HashMap::new(),
            drawing: Arc::new(PerfDrawing::default()),
        }
    }

    fn count(&self, kind: &'static str) {
        *self.calls.borrow_mut().entry(kind).or_default() += 1;
    }

    /// The calls since the last take; a new host session starts (the
    /// record cache and the document view are per command).
    fn take(&self) -> Counts {
        self.read.borrow_mut().clear();
        self.view_open.set(false);
        std::mem::take(&mut *self.calls.borrow_mut())
    }

    fn tagged(&self, e: &EntityType) -> EntityType {
        let mut e = e.clone();
        if let Some(r) = self.records.get(&u64::from(e.common().handle)) {
            e.common_mut().extended_data.upsert_record(r.clone());
        }
        e
    }

    /// Hand the drawing as it is now to the sender side.
    fn sync(&self) {
        let mut ents = self.drawing.entities.lock().unwrap();
        // The highlight the watcher keeps lives on the sender side only.
        ents.retain(|h, _| *h >= 900_000);
        for e in self.doc.entities() {
            ents.insert(u64::from(e.common().handle), self.tagged(e));
        }
        *self.drawing.selection.lock().unwrap() = self.selected.clone();
    }

    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer.eq_ignore_ascii_case(layer)).collect()
    }
}

impl HostApi for PerfHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn selection(&self) -> Vec<Handle> {
        self.count("GetSelection");
        self.selected.clone()
    }
    fn set_selection(&mut self, handles: &[Handle]) -> Result<(), String> {
        self.count("SetSelection");
        self.selected = handles.to_vec();
        Ok(())
    }
    fn document(&self) -> &Document {
        self.count("DocumentSnapshot");
        &self.doc
    }
    fn document_mut(&mut self) -> &mut Document {
        self.count("DocumentSnapshot");
        &mut self.doc
    }
    fn add_entity(&mut self, entity: EntityType) -> Handle {
        self.count("AddEntity");
        crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
    }
    fn add_entities(&mut self, entities: Vec<EntityType>) -> Vec<Handle> {
        self.count("AddEntities");
        // A tag that came on the entity stays on it, as in the real host.
        entities.into_iter().map(|e| crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, e)).collect()
    }
    fn update_entity(&mut self, entity: EntityType) -> bool {
        self.count("UpdateEntity");
        let h = entity.common().handle;
        match self.doc.get_entity_mut(h) {
            Some(e) => {
                *e = entity;
                true
            }
            None => false,
        }
    }
    fn add_layer(&mut self, _config: LayerConfig) -> Option<Handle> {
        self.count("AddLayer");
        None
    }
    fn bump_geometry(&mut self) {
        self.count("BumpGeometry");
    }
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        let found = crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name);
        // The real host caches a record it found, for the session.
        if found.is_none() || self.read.borrow_mut().insert(u64::from(handle)) {
            self.count("ReadRecord");
        }
        found
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        self.count("WriteRecord");
        if self.doc.get_entity(handle).is_none() {
            return false;
        }
        self.read.borrow_mut().remove(&u64::from(handle));
        crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
    }
    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.count("RemoveEntity");
        self.records.remove(&u64::from(handle));
        self.doc.remove_entity(handle).is_some()
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        self.count("RemoveRecord");
        crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
    }
    fn query_entities(&mut self, query: &str) -> Result<EntityPage, String> {
        self.count("QueryEntities");
        let all: Vec<EntityType> = self.doc.entities().map(|e| self.tagged(e)).collect();
        Ok(answer_query(all.iter(), query))
    }
    fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
        self.count("GetEntitiesBatch");
        Ok(handles.iter().map(|h| self.doc.get_entity(*h).map(|e| self.tagged(e))).collect())
    }
    fn push_undo(&mut self, label: &str) {
        self.count("PushUndo");
        self.undo.push(label.into());
    }
    fn set_dirty(&mut self) {
        self.count("SetDirty");
    }
    fn push_info(&mut self, msg: &str) {
        self.count("Push");
        self.infos.push(msg.into());
    }
    fn push_output(&mut self, msg: &str) {
        self.count("Push");
        self.infos.push(msg.into());
    }
    fn push_error(&mut self, msg: &str) {
        self.count("Push");
        self.errors.push(msg.into());
    }
    fn set_plugin_grips(&mut self, _plugin_id: &str, grips: Vec<PluginGrip>) -> Result<(), String> {
        self.count("SetPluginGrips");
        self.grips = grips;
        Ok(())
    }
    fn table_operation(&mut self, _operation: ocs_plugin_api::host::TableOperation) -> Result<Handle, String> {
        self.count("TableOperation");
        // As a drawing that has the Civil text style already.
        Err("exists".into())
    }
    fn read_xrecord(&self, dictionary_path: &[&str], name: &str) -> Result<Vec<ocs_plugin_api::host::XRecordEntry>, String> {
        self.count("ReadXRecord");
        self.xrecords.get(&format!("{}/{name}", dictionary_path.join("/"))).cloned().ok_or_else(|| "none".to_owned())
    }
    fn create_xrecord(&mut self, dictionary_path: &[&str], name: &str, entries: Vec<ocs_plugin_api::host::XRecordEntry>) -> Result<Handle, String> {
        self.count("CreateXRecord");
        self.xrecords.insert(format!("{}/{name}", dictionary_path.join("/")), entries);
        Ok(Handle::new(1))
    }
    fn plugin_request_sender(&self) -> Option<Box<dyn PluginRequestSender>> {
        Some(Box::new(Shared(Arc::clone(&self.drawing))))
    }
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
    fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
        None
    }
    fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn ensure_plugin_state_any(&mut self, _plugin_id: &'static str, _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
        if !self.view_open.replace(true) {
            self.count("OpenDocumentView");
        }
        Box::new(CadDocumentReader(&self.doc))
    }
}

// --- The measurements ---

/// One measured step: what it is, the plugin's own time, its host requests
/// and what a request costs on its path.
struct Step {
    path: &'static str,
    what: String,
    ms: f64,
    requests: Counts,
    each_ms: f64,
}

impl Step {
    fn requests(&self) -> usize {
        total(&self.requests)
    }
    /// Plugin time plus the host's round trips.
    fn modelled_ms(&self) -> f64 {
        self.ms + self.requests() as f64 * self.each_ms
    }
}

struct Report {
    name: String,
    sections: usize,
    entities: usize,
    steps: Vec<Step>,
}

impl Report {
    fn push(&mut self, path: &'static str, what: &str, ms: f64, requests: Counts, each_ms: f64) {
        self.steps.push(Step { path, what: what.into(), ms, requests, each_ms });
    }

    /// The requests and the plugin time of every step of `path`.
    fn of(&self, path: &str) -> (usize, f64) {
        let steps = self.steps.iter().filter(|s| s.path == path);
        (steps.clone().map(Step::requests).sum(), steps.map(|s| s.ms).sum())
    }

    fn step(&self, what: &str) -> &Step {
        self.steps.iter().find(|s| s.what == what).unwrap_or_else(|| panic!("no step {what}"))
    }

    fn markdown(&self) -> String {
        let mut out = format!("### {} ({} stations, {} corridor entities drawn)\n\n| Path | Step | Plugin ms | Host requests | With the host, ms |\n|---|---|---|---|---|\n", self.name, self.sections, self.entities);
        for s in &self.steps {
            let detail: Vec<String> = s.requests.iter().map(|(k, n)| format!("{n} {k}")).collect();
            out.push_str(&format!("| {} | {} | {:.1} | {} ({}) | {:.0} |\n", s.path, s.what, s.ms, s.requests(), detail.join(", "), s.modelled_ms()));
        }
        for path in ["1 selection", "2 edge grips", "3 highlight", "4 rebuild"] {
            let (requests, ms) = self.of(path);
            let with: f64 = self.steps.iter().filter(|s| s.path == path).map(Step::modelled_ms).sum();
            out.push_str(&format!("| **{path}** | **total** | **{ms:.1}** | **{requests}** | **{with:.0}** |\n"));
        }
        out
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// Run the four paths on corridor `name` of project `p` (which is written
/// to: a temporary project or a copy).
fn measure(p: &Project, name: &str) -> Report {
    let c = corridor_of(p, name);
    let mut report = Report { name: name.into(), sections: 0, entities: 0, steps: Vec::new() };
    let mut host = PerfHost::new();
    let drawing = Arc::clone(&host.drawing);
    let grips = PiGrips::new();
    let run = |host: &mut PerfHost, grips: &PiGrips, args: &str| {
        // A command, then what follows every command (`lib.rs`).
        let t = Instant::now();
        super::super::rebuild::rebuild(host, args);
        let (command_ms, command) = (ms(t), host.take());
        let t = Instant::now();
        grips.refresh(host);
        let (refresh_ms, refresh) = (ms(t), host.take());
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        host.sync();
        (command_ms, command, refresh_ms, refresh)
    };

    with_config(p, || {
        // The engine alone.
        let t = Instant::now();
        let sections = super::super::corridor_sections(p, &c).expect("the corridor builds");
        report.sections = sections.len();
        report.push("4 rebuild", "engine: build the sections (no host)", ms(t), Counts::new(), 0.0);

        // 4. Rebuild: the first draw, then the redraw the user waits for.
        // Every corridor of the project is drawn, as in the user's drawing.
        let arg = name.replace(' ', "_");
        let _ = run(&mut host, &grips, "CORRIDORS ALL");
        report.entities = host.doc.entities().filter(|e| Tag::read(&host, e.common().handle).is_some_and(|t| t.kind == "CORR" && t.name.eq_ignore_ascii_case(name))).count();
        host.take();
        let (command_ms, command, refresh_ms, refresh) = run(&mut host, &grips, &arg);
        report.push("4 rebuild", "RD_REBUILD <corridor> over the drawn corridor", command_ms, command, BUSY_MS);
        report.push("4 rebuild", "grips declared again after the command", refresh_ms, refresh, BUSY_MS);
        drawing.take();
        // The host then tells what the command changed, and the grips are
        // declared once more through the sender, the host idle again.
        let redrawn: Vec<Handle> = host.doc.entities().map(|e| e.common().handle).filter(|h| Tag::read(&host, *h).is_some_and(|t| t.kind == "CORR" && t.name.eq_ignore_ascii_case(name))).collect();
        host.take();
        let t = Instant::now();
        grips.on_notification(&HostNotification::DocumentChangedRegions { tab_id: 0, version: 1, entities: redrawn, records: Vec::new() });
        report.push("4 rebuild", "grips declared again at the host's change notice", ms(t), drawing.take().0, IDLE_MS);

        // 3. Region readability: the drawing a rebuild emits.
        let t = Instant::now();
        let style = crate::corrstyle::DrawStyle::of(p, &c);
        let made = crate::corrstyle::corridor_drawing(&sections, &style);
        report.push("3 highlight", &format!("region readability drawing ({} entities, no host)", made.entities.len()), ms(t), Counts::new(), 0.0);

        // 1. Selection: a click on a feature line of the corridor.
        let pick = host
            .on_layer(crate::sview::LAYER_CORR_FEAT)
            .into_iter()
            .map(|e| e.common().handle)
            .find(|h| Tag::read(&host, *h).is_some_and(|t| t.name.eq_ignore_ascii_case(name)))
            .expect("a drawn feature line");
        host.take();
        let project = || -> Option<Project> { None };
        let t = Instant::now();
        let whole = crate::objsel::expand(drawing.as_ref(), &[pick], &project).expect("the drawing is read").expect("the corridor has region tints");
        let _ = drawing.request(PluginRequest::SetSelection { handles: whole.clone() });
        report.push("1 selection", "objsel: the click becomes the region tints", ms(t), drawing.take().0, IDLE_MS);
        let select = |handles: &[Handle]| grips.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 0, handles: handles.to_vec() });
        let t = Instant::now();
        select(&[pick]);
        report.push("1 selection", "grips: SelectionChangedV4 of the click", ms(t), drawing.take().0, IDLE_MS);
        let t = Instant::now();
        select(&whole);
        report.push("1 selection", "grips: SelectionChangedV4 of the tints (the echo)", ms(t), drawing.take().0, IDLE_MS);
        let fill = |handles: &[Handle]| {
            let project = crate::project::current_via_sender(drawing.as_ref()).map(|p| p.name);
            let values = crate::panels::selection_values(drawing.as_ref(), project.as_deref(), handles);
            assert!(!values.is_empty());
            let _ = drawing.request(PluginRequest::UpdatePanel { panel_id: "p".into(), values });
        };
        let t = Instant::now();
        fill(&[pick]);
        report.push("1 selection", "Civil Properties: fill for the click", ms(t), drawing.take().0, IDLE_MS);
        let t = Instant::now();
        fill(&whole);
        report.push("1 selection", "Civil Properties: fill for the tints (the echo)", ms(t), drawing.take().0, IDLE_MS);
        // Another click on the same corridor, and one beside it.
        let t = Instant::now();
        select(&whole[..1]);
        select(&[]);
        select(&whole);
        report.push("1 selection", "grips: deselect, then select the corridor again", ms(t), drawing.take().0, IDLE_MS);

        // 2. Edge grips: the batch the selection declared, and a drag.
        host.selected = whole.clone();
        let declared = drawing.grips.lock().unwrap().clone();
        let edge: Vec<&PluginGrip> = declared.iter().filter(|g| g.shape == PluginGripShape::Triangle).collect();
        assert!(edge.len() >= report.sections, "edge grips at the stations: {} for {} stations", edge.len(), report.sections);
        let t = Instant::now();
        grips.refresh(&mut host);
        report.push("2 edge grips", &format!("declaration batch through a command ({} grips, {} on the edges)", declared.len(), edge.len()), ms(t), host.take(), BUSY_MS);
        // A grip near the middle whose side can be dragged (a side with
        // no offset slot and no width parameter refuses at the start).
        let mut begun = None;
        for g in edge.iter().skip(edge.len() / 2).take(4) {
            let t = Instant::now();
            grips.on_event(&mut host, CustomGripEvent { grip_id: g.grip_id, phase: Ph::Begin, point: g.point, anchor: g.anchor });
            if host.errors.is_empty() {
                report.push("2 edge grips", "drag: begin", ms(t), host.take(), BUSY_MS);
                begun = Some((*g).clone());
                break;
            }
            host.errors.clear();
            host.take();
        }
        let g = begun.expect("a grip that can be dragged");
        let axis = g.axis.expect("an edge grip moves along its section line");
        let to = |d: f64| [g.point[0] + axis[0] * d, g.point[1] + axis[1] * d, 0.0];
        let event = |phase: Ph, point: [f64; 3]| CustomGripEvent { grip_id: g.grip_id, phase, point, anchor: g.anchor };
        let t = Instant::now();
        for k in 1..=20 {
            grips.on_event(&mut host, event(Ph::Move, to(0.05 * f64::from(k))));
        }
        let moves = host.take();
        report.push("2 edge grips", "drag: 20 moves with their preview", ms(t), moves, BUSY_MS);
        let t = Instant::now();
        grips.on_event(&mut host, event(Ph::Settle, to(1.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        report.push("2 edge grips", "drag: settle (save, rebuild, redraw, grips, reselect)", ms(t), host.take(), BUSY_MS);
        host.sync();
        drawing.take();

        // 3. The composer's region highlight.
        let c = corridor_of(&reloaded(p), name);
        let (start, end) = c.regions.first().map_or((c.start.unwrap_or(0.0), c.end.unwrap_or(0.0)), |r| (r.start, r.end));
        let live = |start: f64, end: f64| LiveRegion { corridor: c.name.clone(), alignment: c.alignment.clone(), number: 1, assembly: c.assembly.clone(), start, end, left: 0.5, right: 3.75, color: [214, 112, 20], pid: std::process::id(), time_ms: 0 };
        let dir = p.dir.as_path();
        let mut w = RegionWatch::default();
        w.follow(1);
        let t0 = Instant::now();
        write_region(dir, &live(start, end)).unwrap();
        let t = Instant::now();
        w.tick(drawing.as_ref(), Some(dir), t0).unwrap();
        report.push("3 highlight", "watcher: first show of a region (builds the corridor)", ms(t), drawing.take().0, IDLE_MS);
        let t = Instant::now();
        for k in 1..=10u64 {
            w.tick(drawing.as_ref(), Some(dir), t0 + Duration::from_millis(50 * k)).unwrap();
        }
        report.push("3 highlight", "watcher: 10 ticks with nothing changed", ms(t), drawing.take().0, IDLE_MS);
        write_region(dir, &live(start, (start + end) / 2.0)).unwrap();
        let t = Instant::now();
        w.tick(drawing.as_ref(), Some(dir), t0 + Duration::from_millis(900)).unwrap();
        report.push("3 highlight", "watcher: another region of the same corridor", ms(t), drawing.take().0, IDLE_MS);
        let t = Instant::now();
        w.tick(drawing.as_ref(), Some(dir), t0 + Duration::from_millis(2500)).unwrap();
        report.push("3 highlight", "watcher: the 2 s check (project stamp, layer read)", ms(t), drawing.take().0, IDLE_MS);
        assert_eq!(w.builds(), 1, "the build is kept");
        civil_engine::region_live::remove_region(dir, std::process::id());
    });
    report
}

// --- The synthetic corridor ---

/// A corridor the size of the one the user works on: a 319 m baseline (a
/// line and a long curve, stations from 100+990), every 10 m, two regions,
/// a curb piece of 6 points on the left and a lane of 4 on the right whose
/// edge follows a second alignment in offset and elevation, over a TIN of
/// about 3,500 points.
fn synthetic(tag: &str) -> Project {
    synthetic_every(tag, 10.0)
}

/// [`synthetic`] with a section every `frequency` metres.
fn synthetic_every(tag: &str, frequency: f64) -> Project {
    let p = crate::project::tests::temp_project(tag);
    let start = 100_990.007;
    let mut pts = Vec::new();
    for i in 0..60 {
        for j in 0..59 {
            let (n, e) = (-30.0 + 6.5 * f64::from(i), -90.0 + 4.0 * f64::from(j));
            pts.push((Point::new(n, e), 99.0 + 0.4 * (n / 40.0).sin() + 0.3 * (e / 25.0).cos()));
        }
    }
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "Ground".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    let main = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(110.0, 0.0), Some(1000.0)), Pi::new(Point::new(318.0, 20.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Perf".into()), sta_start: Some(start), coord_geom: from_pis(&main).unwrap(), ..Default::default() }).unwrap();
    let side = [Pi::new(Point::new(-20.0, 4.5), None), Pi::new(Point::new(350.0, 30.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: from_pis(&side).unwrap(), ..Default::default() }).unwrap();
    let profile = |name: &str, alignment: &str, pvis: Vec<Pvi>| ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source: Source::Layout, pvis, ..Default::default() };
    p.save_profile(&profile("FG", "Perf", vec![Pvi::new(start - 10.0, 100.0), Pvi::new(start + 150.0, 101.5), Pvi::new(start + 340.0, 100.5)])).unwrap();
    p.save_profile(&profile("Side FG", "Side", vec![Pvi::new(-10.0, 99.8), Pvi::new(400.0, 101.0)])).unwrap();

    let dir = p.dir.join("composer");
    let write = |folder: &str, name: &str, v: serde_json::Value| {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join(format!("{name}.json")), serde_json::to_string_pretty(&v).unwrap()).unwrap();
    };
    let xy = |dx: f64, dy: f64| serde_json::json!({ "type": "DeltaXY", "dx": dx, "dy": dy });
    write(
        "subassemblies",
        "Perf Curb",
        serde_json::json!({
            "version": 2, "name": "Perf Curb", "side": "Right",
            "points": [
                { "name": "P1", "rule": xy(0.0, 0.0) },
                { "name": "P2", "code": "FL", "from": "P1", "rule": xy(0.3, -0.02) },
                { "name": "P3", "code": "TC", "from": "P2", "rule": xy(0.05, 0.15) },
                { "name": "P4", "code": "BC", "from": "P3", "rule": xy(0.15, 0.0) },
                { "name": "P5", "from": "P4", "rule": xy(0.0, -0.35) },
                { "name": "P6", "from": "P1", "rule": xy(0.0, -0.22) },
            ],
            "links": [
                { "from": "P1", "to": "P2", "code": "Top" }, { "from": "P2", "to": "P3", "code": "Top" }, { "from": "P3", "to": "P4", "code": "Top" },
                { "from": "P4", "to": "P5" }, { "from": "P5", "to": "P6" }, { "from": "P6", "to": "P1" },
            ],
            "shapes": [{ "name": "S1", "code": "CONC", "points": ["P1", "P2", "P3", "P4", "P5", "P6"], "look": { "color": 8 } }],
        }),
    );
    write(
        "subassemblies",
        "Perf Lane",
        serde_json::json!({
            "version": 2, "name": "Perf Lane", "side": "Left",
            "parameters": [{ "name": "XSLOPE", "value": -3.0 }, { "name": "DEPTH", "value": 0.075 }, { "name": "LANE_WIDTH", "value": 3.75 }],
            "targets": [{ "name": "EDGE", "kind": "offset" }, { "name": "GRADE", "kind": "elevation" }],
            "points": [
                { "name": "P1", "rule": xy(0.0, 0.0) },
                { "name": "P2", "code": "EOP", "from": "P1", "rule": { "type": "DeltaXSlope", "dx": "LANE_WIDTH", "slope": "-XSLOPE" }, "target": "EDGE", "elevation_target": "GRADE" },
                { "name": "P3", "from": "P1", "rule": { "type": "DeltaXY", "dx": 0.0, "dy": "-DEPTH" } },
                { "name": "P4", "from": "P2", "rule": { "type": "DeltaXY", "dx": 0.0, "dy": "-DEPTH" } },
            ],
            "links": [{ "from": "P1", "to": "P2", "code": "Top" }, { "from": "P1", "to": "P3" }, { "from": "P2", "to": "P4" }, { "from": "P3", "to": "P4" }],
            "shapes": [{ "name": "S1", "code": "ACP", "points": ["P1", "P2", "P4", "P3"], "look": { "color": 6 } }],
        }),
    );
    write(
        "assemblies",
        "Perf",
        serde_json::json!({ "version": 1, "name": "Perf", "pieces": [{ "subassembly": "Perf Curb", "side": "Left" }, { "subassembly": "Perf Lane", "side": "Right" }] }),
    );
    let (split, end) = (start + 290.0, start + 318.0);
    let corridor = serde_json::json!({
        "name": "Perf", "alignment": "Perf", "profile": "FG", "assembly": "Perf", "frequency": frequency,
        "regions": [
            {
                "start": start, "end": split, "assembly": "Perf",
                "slots": { "ranges": [
                    { "piece": 2, "slot": "GRADE", "mirrored": false, "start": start, "end": split, "line": { "kind": "profile", "alignment": "Side", "profile": "Side FG" } },
                    { "piece": 2, "slot": "EDGE", "mirrored": false, "start": start, "end": split, "line": { "kind": "alignment", "alignment": "Side" } },
                ] },
                "overrides": [{ "piece": 2, "name": "LANE_WIDTH", "value": 5.0 }],
            },
            { "start": split, "end": end, "assembly": "Perf" },
        ],
    });
    std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
    std::fs::write(p.dir.join("corridor").join("Perf.json"), serde_json::to_string_pretty(&corridor).unwrap()).unwrap();
    p
}

fn show(report: &Report) {
    let text = report.markdown();
    println!("{text}");
    if let Some(dir) = std::env::var_os("CIVIL_PERF_OUT") {
        let _ = std::fs::write(Path::new(&dir).join(format!("perf-{}.md", report.name.replace(' ', "_"))), text);
    }
}

/// The regression test: the four paths on the synthetic corridor. The
/// request counts are exact, so each bound is the count measured after the
/// 2026-11-23 work plus a margin (`docs/perf-large-corridor.md` has the
/// counts before it); the time bound is generous (a debug build on a busy
/// machine).
#[test]
fn perf_synthetic() {
    let p = synthetic("perf-large");
    let report = measure(&p, "Perf");
    show(&report);
    assert!(report.sections >= 33, "a station every 10 m over 318 m: {}", report.sections);
    for (path, most) in [("1 selection", BOUND_SELECTION), ("2 edge grips", BOUND_EDGE), ("3 highlight", BOUND_HIGHLIGHT), ("4 rebuild", BOUND_REBUILD)] {
        let (requests, ms) = report.of(path);
        assert!(requests <= most, "{path}: {requests} host requests, at most {most} wanted\n{}", report.markdown());
        assert!(ms < 5000.0, "{path}: {ms:.0} ms in the plugin\n{}", report.markdown());
    }
    // Per corridor entity, a redraw costs no more than its removal.
    let redraw = report.step("RD_REBUILD <corridor> over the drawn corridor");
    assert!(redraw.requests() <= report.entities + 30, "{} requests to redraw {} entities", redraw.requests(), report.entities);
    // A drag's moves never talk to the host.
    assert_eq!(report.step("drag: 20 moves with their preview").requests(), 0);
}

/// The most host requests each path may make on the synthetic corridor.
const BOUND_SELECTION: usize = 22;
const BOUND_EDGE: usize = 130;
const BOUND_HIGHLIGHT: usize = 9;
const BOUND_REBUILD: usize = 115;

/// The same paths on a copy of a real project (never the project itself):
/// see the module notes.
#[test]
#[ignore = "needs CIVIL_PERF_PROJECT (a copy of a real project folder) and CIVIL_PERF_CORRIDOR"]
fn perf_real_copy() {
    let Some(source) = std::env::var_os("CIVIL_PERF_PROJECT").map(PathBuf::from) else {
        println!("CIVIL_PERF_PROJECT is not set: nothing measured");
        return;
    };
    let name = std::env::var("CIVIL_PERF_CORRIDOR").expect("CIVIL_PERF_CORRIDOR names the corridor");
    let root = civil_engine::test_support::TempDir::new("perf-real");
    let dir = root.path().join("Real");
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (src, dst) = (e.path(), to.join(e.file_name()));
            // The version history and the imagery are not read here.
            if e.file_name() == "history" || e.file_name() == "imagery" {
                continue;
            }
            if src.is_dir() {
                copy(&src, &dst);
            } else {
                std::fs::copy(&src, &dst).unwrap();
            }
        }
    }
    copy(&source, &dir);
    let p = Project::open(root.path(), "Real").expect("the copy opens");
    show(&measure(&p, &name));
}

/// How the plugin's own work grows with the stations (no host): the build,
/// the drawing and the edge grip batch at a section every 10, 5, 2, 1 and
/// 0.5 m. It should grow with the station count, not with its square.
/// `cargo test -p civil_plugin perf_scaling -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check: prints a table"]
fn perf_scaling() {
    println!("| Every (m) | Stations | Build ms | Drawing ms (entities) | Edge grip batch ms (grips) | Batch again ms |\n|---|---|---|---|---|---|");
    let mut per_station = Vec::new();
    for (k, every) in [10.0, 5.0, 2.0, 1.0, 0.5].into_iter().enumerate() {
        let p = synthetic_every(&format!("perf-scaling-{k}"), every);
        let c = corridor_of(&p, "Perf");
        let t = Instant::now();
        let sections = super::super::corridor_sections(&p, &c).expect("the corridor builds");
        let build = ms(t);
        let t = Instant::now();
        let made = crate::corrstyle::corridor_drawing(&sections, &crate::corrstyle::DrawStyle::of(&p, &c));
        let drawing = ms(t);
        let anchors = || vec![("Perf".to_owned(), Handle::new(1))];
        let t = Instant::now();
        let (grips, _) = super::super::edge_grips::grips_for(&p, anchors(), 4096);
        let first = ms(t);
        let t = Instant::now();
        let _ = super::super::edge_grips::grips_for(&p, anchors(), 4096);
        let again = ms(t);
        println!("| {every} | {} | {build:.1} | {drawing:.1} ({}) | {first:.1} ({}) | {again:.1} |", sections.len(), made.entities.len(), grips.len());
        per_station.push(build / sections.len() as f64);
    }
    // Twenty times the stations may cost a few times more per station (a
    // debug build, a cold cache), never twenty times.
    assert!(per_station[4] < per_station[0] * 6.0 + 1.0, "the build grows faster than the stations: {per_station:?} ms per station");
}
