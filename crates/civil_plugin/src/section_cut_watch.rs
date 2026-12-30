// SPDX-License-Identifier: GPL-3.0-or-later
//! Show the Sections window's cut line in the drawing.
//!
//! The Sections window (`civil-editor --sections`) is its own process; while
//! it is open it keeps `<project>/.civil-live/section-cut.json` saying where
//! its cut line is (`civil_engine::section_live`). The `civil-panels` worker
//! checks that file about every 100 ms for the bound drawing's project and
//! keeps one line (left end, centre, right end) and a small station label at
//! the centre on [`LAYER_SECT_CUT`], tagged `CIVIL` `SCUT <alignment>`. When
//! the file goes (the window closed), or its process is dead (the window
//! crashed), the two entities are removed.
//!
//! The host has no overlay a plugin can show outside one of its interactive
//! commands (`PreviewWire`s live only while a command asks for a point), so
//! the line is two real entities, written through the worker's request
//! sender. Those writes open no undo scope: the host records an undo step
//! only for a plugin's `PushUndo` (or a group), never for a bare add, update
//! or remove, so dragging the station leaves the drawing's undo list alone.
//! The entities are updated in place (same handles) while the window moves
//! the line. The host's undo is a snapshot of the whole drawing, though, so
//! an undo can bring back an old copy of the line or take it away: every
//! few seconds the watcher reads the layer again, adopts or removes what it
//! finds and redraws. The same read removes a line left by a crash, or one
//! saved in the drawing, the first time a drawing of the project is bound.
//!
//! The host answers one blocking request per thread on each of its 100 ms
//! drains, so the line and its label are written from two threads at once.

use std::path::Path;
use std::time::{Duration, Instant};

use civil_engine::alignment::Alignment;
use civil_engine::section::line_at;
use civil_engine::section_live::{self, SectionCut};
use ocs_plugin_api::host::codec::entities::{LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
use ocs_plugin_api::host::{EntityType, Handle, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::draw::{Tag, XDATA_APP};
use crate::history_watch::{add_layers, query_civil, request};
use crate::project::Project;

/// The Sections window's live cut line in plan.
pub const LAYER_SECT_CUT: &str = "C-SECT-CUT";
/// Its colour: magenta, apart from the cyan sample lines.
pub const CUT_COLOR: i16 = 6;
/// The tag kind of the cut line and its label.
pub const KIND: &str = "SCUT";

/// How often the layer is read again while a line is shown, and while none is.
const SWEEP_LIVE: Duration = Duration::from_secs(2);
const SWEEP_IDLE: Duration = Duration::from_secs(5);

/// What the drawn line shows.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    alignment: String,
    station: f64,
    left: f64,
    right: f64,
    text_height: f64,
    station_format: crate::draw::StationFormat,
}

/// The watcher's memory of the one line it keeps, for one binding.
#[derive(Debug, Default)]
pub(crate) struct CutWatch {
    /// The line's and the label's handles.
    drawn: Option<[Handle; 2]>,
    /// What they show; `None` makes the next tick write them again.
    shown: Option<Shown>,
    /// When the layer was last read; `None`: read it on the next tick.
    swept: Option<Instant>,
    layer_added: bool,
    /// The binding (watch generation) the handles belong to.
    generation: Option<u64>,
}

impl CutWatch {
    /// Follow the panels' binding: handles from another drawing or project
    /// mean nothing here, so a new binding starts over with a read.
    pub(crate) fn follow(&mut self, generation: u64) {
        if self.generation != Some(generation) {
            *self = Self { generation: Some(generation), ..Self::default() };
        }
    }

    /// One poll: draw, move or remove the line so the drawing shows what
    /// the live file of the project in `project_dir` says. A project with no
    /// live file and no line drawn costs one file check (and a layer read
    /// every few seconds).
    pub(crate) fn tick(&mut self, sender: &dyn PluginRequestSender, project_dir: Option<&Path>, now: Instant) -> Result<(), String> {
        let Some(dir) = project_dir else {
            return Ok(());
        };
        let want = section_live::live_cut(dir).and_then(|cut| wanted(dir, &cut));
        let period = if want.is_some() || self.drawn.is_some() { SWEEP_LIVE } else { SWEEP_IDLE };
        if self.swept.is_none_or(|t| now.saturating_duration_since(t) >= period) {
            self.sweep(sender)?;
            self.swept = Some(now);
        }
        match (want, self.drawn) {
            (Some((shown, _)), Some(_)) if self.shown.as_ref() == Some(&shown) => Ok(()),
            (Some((shown, entities)), Some(handles)) => {
                let [line, label] = with_handles(entities, handles);
                let (a, b) = both(sender, PluginRequest::UpdateEntity(line), PluginRequest::UpdateEntity(label));
                if matches!((a?, b?), (PluginResponse::Bool(true), PluginResponse::Bool(true))) {
                    self.shown = Some(shown);
                } else {
                    // One of them is gone (an undo took it): start again.
                    self.remove(sender)?;
                    self.swept = None;
                }
                Ok(())
            }
            (Some((shown, entities)), None) => self.add(sender, shown, entities),
            (None, Some(_)) => self.remove(sender),
            (None, None) => Ok(()),
        }
    }

    /// Read the layer: keep the line and label already known when they are
    /// there, else adopt the first pair found, and remove every other
    /// tagged cut entity (a crash's, an undo's copy). What is kept is
    /// rewritten on this tick.
    fn sweep(&mut self, sender: &dyn PluginRequestSender) -> Result<(), String> {
        let mut lines = Vec::new();
        let mut labels = Vec::new();
        for e in query_civil(sender, LAYER_SECT_CUT)? {
            let tagged = e.common().extended_data.get_record(XDATA_APP).and_then(Tag::from_record).is_some_and(|t| t.kind == KIND);
            if !tagged {
                continue;
            }
            match e {
                EntityType::LwPolyline(_) => lines.push(e.common().handle),
                EntityType::Text(_) => labels.push(e.common().handle),
                _ => lines.push(e.common().handle),
            }
        }
        let keep = match self.drawn {
            Some([l, t]) if lines.contains(&l) && labels.contains(&t) => Some([l, t]),
            _ => match (lines.first(), labels.first()) {
                (Some(&l), Some(&t)) => Some([l, t]),
                _ => None,
            },
        };
        let extra: Vec<Handle> = lines.iter().chain(&labels).copied().filter(|h| keep.is_none_or(|k| !k.contains(h))).collect();
        for pair in extra.chunks(2) {
            let reqs: Vec<PluginRequest> = pair.iter().map(|&handle| PluginRequest::RemoveEntity { handle }).collect();
            many(sender, reqs).into_iter().collect::<Result<Vec<_>, _>>()?;
        }
        self.drawn = keep;
        self.shown = None;
        Ok(())
    }

    fn add(&mut self, sender: &dyn PluginRequestSender, shown: Shown, entities: [EntityType; 2]) -> Result<(), String> {
        if !self.layer_added {
            add_layers(sender, &[(LAYER_SECT_CUT, CUT_COLOR)])?;
            self.layer_added = true;
        }
        // Added bare, then tagged: the record write registers the `CIVIL`
        // app id in a drawing that has none yet.
        let record = Tag::bare(KIND, &shown.alignment).record();
        let bare: Vec<EntityType> = entities
            .into_iter()
            .map(|mut e| {
                e.common_mut().extended_data = Default::default();
                e
            })
            .collect();
        let handles = match request(sender, PluginRequest::AddEntities(bare))? {
            PluginResponse::Handles(h) if h.len() == 2 => [h[0], h[1]],
            other => return Err(format!("Unexpected answer adding the cut line: {other:?}")),
        };
        let (a, b) = both(
            sender,
            PluginRequest::WriteRecord { handle: handles[0], record: record.clone() },
            PluginRequest::WriteRecord { handle: handles[1], record },
        );
        self.drawn = Some(handles);
        a?;
        b?;
        self.shown = Some(shown);
        Ok(())
    }

    fn remove(&mut self, sender: &dyn PluginRequestSender) -> Result<(), String> {
        let Some([line, label]) = self.drawn.take() else { return Ok(()) };
        self.shown = None;
        let (a, b) = both(sender, PluginRequest::RemoveEntity { handle: line }, PluginRequest::RemoveEntity { handle: label });
        a?;
        b?;
        Ok(())
    }
}

/// The line and label for `cut`, with what they show, if the project has
/// its alignment and the station is on it.
fn wanted(dir: &Path, cut: &SectionCut) -> Option<(Shown, [EntityType; 2])> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let project = Project { name, dir: dir.to_path_buf() };
    let data = project.alignment(&cut.alignment).ok()?;
    let alignment = Alignment::new(&data).ok()?;
    let set = project.label_set_for(&cut.alignment);
    let shown = Shown { alignment: cut.alignment.clone(), station: cut.station, left: cut.left, right: cut.right, text_height: set.text_height, station_format: set.station_format };
    let entities = cut_entities(&alignment, &shown)?;
    Some((shown, entities))
}

/// The tagged line (left end, centre, right end) and the station label at
/// the centre, reading left to right along the line, half a text height
/// off it.
fn cut_entities(a: &Alignment, s: &Shown) -> Option<[EntityType; 2]> {
    let l = line_at(a, s.station, s.left, s.right).ok()?;
    let record = Tag::bare(KIND, &s.alignment).record();
    let mut pl = LwPolyline::new();
    for p in [l.left, l.center, l.right] {
        pl.add_point(Vector2::new(p.e, p.n));
    }
    pl.common.layer = LAYER_SECT_CUT.into();
    pl.common.extended_data.upsert_record(record.clone());
    let (mut de, mut dn) = (l.right.e - l.left.e, l.right.n - l.left.n);
    if de < 0.0 || (de == 0.0 && dn < 0.0) {
        (de, dn) = (-de, -dn);
    }
    let len = de.hypot(dn);
    // A zero-width cut has no direction: the label stays level.
    let (ue, un) = if len > 1e-12 { (de / len, dn / len) } else { (1.0, 0.0) };
    let h = s.text_height;
    let at = Vector3::new(l.center.e - un * h * 0.5, l.center.n + ue * h * 0.5, 0.0);
    let mut t = Text::with_value(s.station_format.format(s.station), at).with_height(h);
    t.rotation = un.atan2(ue);
    t.horizontal_alignment = TextHorizontalAlignment::Center;
    t.vertical_alignment = TextVerticalAlignment::Baseline;
    t.alignment_point = Some(at);
    t.common.layer = LAYER_SECT_CUT.into();
    t.common.extended_data.upsert_record(record);
    Some([EntityType::LwPolyline(pl), EntityType::Text(t)])
}

fn with_handles(entities: [EntityType; 2], handles: [Handle; 2]) -> [EntityType; 2] {
    let [mut a, mut b] = entities;
    a.common_mut().handle = handles[0];
    b.common_mut().handle = handles[1];
    [a, b]
}

/// Send two requests at once, each from its own thread (module docs).
fn both(sender: &dyn PluginRequestSender, a: PluginRequest, b: PluginRequest) -> (Result<PluginResponse, String>, Result<PluginResponse, String>) {
    let mut out = many(sender, vec![a, b]).into_iter();
    (out.next().unwrap_or_else(|| Err("no answer".into())), out.next().unwrap_or_else(|| Err("no answer".into())))
}

fn many(sender: &dyn PluginRequestSender, reqs: Vec<PluginRequest>) -> Vec<Result<PluginResponse, String>> {
    std::thread::scope(|scope| {
        let workers: Vec<_> = reqs.into_iter().map(|r| scope.spawn(move || request(sender, r))).collect();
        workers.into_iter().map(|w| w.join().unwrap_or_else(|_| Err("the request thread panicked".into()))).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::section_live::{write_cut, SectionCut};
    use civil_engine::test_support::TempDir;
    use civil_engine::Point;
    use ocs_plugin_api::host::{EntityPage, PluginRequestError};

    /// A drawing behind a request sender: it keeps the entities, answers
    /// layer queries, adds, updates and removes, and logs every request.
    #[derive(Default)]
    struct Drawing {
        entities: Mutex<BTreeMap<u64, EntityType>>,
        next: Mutex<u64>,
        log: Mutex<Vec<PluginRequest>>,
    }

    impl PluginRequestSender for Drawing {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let mut ents = self.entities.lock().unwrap();
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let q: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = q["layer"].as_str().unwrap().to_owned();
                    let entities: Vec<EntityType> = ents.values().filter(|e| e.common().layer == layer).cloned().collect();
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(list) => {
                    let mut next = self.next.lock().unwrap();
                    let handles = list
                        .iter()
                        .map(|e| {
                            *next += 1;
                            let mut e = e.clone();
                            e.common_mut().handle = Handle::new(100 + *next);
                            ents.insert(100 + *next, e);
                            Handle::new(100 + *next)
                        })
                        .collect();
                    PluginResponse::Handles(handles)
                }
                PluginRequest::UpdateEntity(e) => {
                    let h = u64::from(e.common().handle);
                    PluginResponse::Bool(ents.contains_key(&h) && ents.insert(h, e.clone()).is_some())
                }
                PluginRequest::RemoveEntity { handle } => PluginResponse::Bool(ents.remove(&u64::from(*handle)).is_some()),
                PluginRequest::WriteRecord { handle, record } => match ents.get_mut(&u64::from(*handle)) {
                    Some(e) => {
                        e.common_mut().extended_data.upsert_record(record.clone());
                        PluginResponse::Bool(true)
                    }
                    None => PluginResponse::Bool(false),
                },
                PluginRequest::AddLayer(_) => PluginResponse::OptHandle(None),
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    impl Drawing {
        fn on_layer(&self) -> Vec<EntityType> {
            self.entities.lock().unwrap().values().filter(|e| e.common().layer == LAYER_SECT_CUT).cloned().collect()
        }
        fn line_points(&self) -> Vec<(f64, f64)> {
            self.on_layer()
                .iter()
                .find_map(|e| match e {
                    EntityType::LwPolyline(p) => Some(p.vertices.iter().map(|v| (v.location.x, v.location.y)).collect()),
                    _ => None,
                })
                .unwrap_or_default()
        }
        fn label(&self) -> Option<String> {
            self.on_layer().iter().find_map(|e| match e {
                EntityType::Text(t) => Some(t.value.clone()),
                _ => None,
            })
        }
        fn no_undo(&self) {
            let log = self.log.lock().unwrap();
            assert!(
                !log.iter().any(|r| matches!(r, PluginRequest::PushUndo { .. } | PluginRequest::BeginUndoGroup { .. } | PluginRequest::UpdateEntitiesTransaction { .. })),
                "no undo step: {log:?}"
            );
        }
    }

    /// A project with one straight alignment, "Main", running north from
    /// (N 0, E 0) for 200 m.
    fn project() -> TempDir {
        let dir = TempDir::new("cut-watch");
        let p = Project { name: "P".into(), dir: dir.path().to_path_buf() };
        let coord_geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap();
        let data = AlignmentData { name: Some("Main".into()), coord_geom, ..Default::default() };
        std::fs::create_dir_all(dir.path().join("align")).unwrap();
        p.save_alignment(&data).unwrap();
        dir
    }

    fn cut(station: f64, left: f64, right: f64, pid: u32) -> SectionCut {
        SectionCut { alignment: "Main".into(), station, left, right, pid, time_ms: 0 }
    }

    fn close(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p.0 - q.0).abs() < 1e-6 && (p.1 - q.1).abs() < 1e-6)
    }

    #[test]
    fn the_line_follows_the_live_file_and_goes_with_it() {
        let dir = project();
        let d = Drawing::default();
        let mut w = CutWatch::default();
        w.follow(1);
        let t0 = Instant::now();
        let me = std::process::id();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        assert!(d.on_layer().is_empty(), "no file, no line");

        write_cut(dir.path(), &cut(50.0, 10.0, 15.0, me)).unwrap();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        // North-running alignment: left is west (-x), right east.
        assert!(close(&d.line_points(), &[(-10.0, 50.0), (0.0, 50.0), (15.0, 50.0)]), "{:?}", d.line_points());
        assert_eq!(d.label().as_deref(), Some(crate::draw::format_station(50.0, 2).as_str()));
        let handles: Vec<Handle> = d.on_layer().iter().map(|e| e.common().handle).collect();
        assert!(d.on_layer().iter().all(|e| e.common().extended_data.get_record(XDATA_APP).and_then(Tag::from_record).is_some_and(|t| t.kind == KIND && t.name == "Main")));

        // A new station and new widths move the same two entities.
        write_cut(dir.path(), &cut(120.0, 4.0, 6.0, me)).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(100)).unwrap();
        assert!(close(&d.line_points(), &[(-4.0, 120.0), (0.0, 120.0), (6.0, 120.0)]), "{:?}", d.line_points());
        assert_eq!(d.on_layer().iter().map(|e| e.common().handle).collect::<Vec<_>>(), handles, "updated in place");
        assert!(d.on_layer().iter().all(|e| e.common().extended_data.get_record(XDATA_APP).is_some()), "the tag stays on");

        // Nothing changed: no request at all.
        let n = d.log.lock().unwrap().len();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(200)).unwrap();
        assert_eq!(d.log.lock().unwrap().len(), n);

        // The window closed: the line goes.
        section_live::remove_cut(dir.path(), me);
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(300)).unwrap();
        assert!(d.on_layer().is_empty());
        d.no_undo();
    }

    #[test]
    fn a_dead_window_is_ignored_and_its_leftover_line_removed() {
        let dir = project();
        let d = Drawing::default();
        // A line a crashed session left in the drawing.
        {
            let mut w = CutWatch::default();
            write_cut(dir.path(), &cut(50.0, 10.0, 10.0, std::process::id())).unwrap();
            w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
            assert_eq!(d.on_layer().len(), 2);
        }
        // Its window is dead too.
        write_cut(dir.path(), &cut(80.0, 10.0, 10.0, u32::MAX - 1)).unwrap();
        let mut w = CutWatch::default();
        w.follow(2);
        w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
        assert!(d.on_layer().is_empty(), "the first read removes the old line");
        assert!(!section_live::cut_path(dir.path()).exists(), "the stale file is deleted");
        d.no_undo();
    }

    #[test]
    fn an_alignment_the_project_lacks_draws_nothing() {
        let dir = project();
        let d = Drawing::default();
        let mut w = CutWatch::default();
        let mut c = cut(50.0, 10.0, 10.0, std::process::id());
        c.alignment = "Other".into();
        write_cut(dir.path(), &c).unwrap();
        w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
        assert!(d.on_layer().is_empty());
        // No project bound: nothing is read or drawn.
        let n = d.log.lock().unwrap().len();
        w.tick(&d, None, Instant::now()).unwrap();
        assert_eq!(d.log.lock().unwrap().len(), n);
    }

    #[test]
    fn a_line_an_undo_took_away_is_drawn_again() {
        let dir = project();
        let d = Drawing::default();
        let mut w = CutWatch::default();
        let t0 = Instant::now();
        write_cut(dir.path(), &cut(50.0, 10.0, 10.0, std::process::id())).unwrap();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        d.entities.lock().unwrap().clear();
        write_cut(dir.path(), &cut(60.0, 10.0, 10.0, std::process::id())).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(100)).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(200)).unwrap();
        assert!(close(&d.line_points(), &[(-10.0, 60.0), (0.0, 60.0), (10.0, 60.0)]), "{:?}", d.line_points());
        assert_eq!(d.on_layer().len(), 2);
        section_live::remove_cut(dir.path(), std::process::id());
    }

    #[test]
    fn a_new_binding_starts_over() {
        let mut w = CutWatch { drawn: Some([Handle::new(5), Handle::new(6)]), generation: Some(1), ..CutWatch::default() };
        w.follow(1);
        assert!(w.drawn.is_some());
        w.follow(2);
        assert!(w.drawn.is_none() && w.swept.is_none());
    }
}
