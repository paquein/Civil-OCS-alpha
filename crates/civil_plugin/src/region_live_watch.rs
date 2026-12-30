// SPDX-License-Identifier: GPL-3.0-or-later
//! Highlight the composer's selected corridor region in the drawing (SPEC
//! F1.7, A12).
//!
//! The composer (`civil-editor --composer`) is its own process; while it
//! has a corridor open it keeps `<project>/.civil-live/corridor-region.json`
//! saying which region is selected (`civil_engine::region_live`). The
//! `civil-panels` worker checks that file about every 100 ms for the bound
//! drawing's project and keeps two entities on [`LAYER_CORR_LIVE`], both in
//! the region's colour and tagged `CIVIL` `RLIVE <corridor>`: a translucent
//! solid hatch over the region's footprint and a heavy closed polyline
//! round it. When the file goes (the corridor or the composer closed), or
//! its process is dead (the composer crashed), they are removed.
//!
//! The footprint is the corridor's real width: the corridor is built from
//! the project's files as a rebuild builds it (targets, daylight and all)
//! and the region runs along its outermost points
//! (`region_live::outline_built`). That build is kept per corridor until a
//! file of the project changes, so another region selected in the composer
//! is shown at once. A corridor that cannot be built is shown at the
//! constant width the live file carries.
//!
//! It works as the Section Viewer's cut line does
//! ([`crate::section_cut_watch`]): real entities written through the
//! worker's request sender, with no undo scope, updated in place while the
//! selection or the stations change. Every few seconds the layer is read
//! again, so a highlight an undo brought back or took away, one a crash
//! left, or one saved in the drawing is put right.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use civil_engine::alignment::Alignment;
use civil_engine::corridor::CorridorSection;
use civil_engine::region_live::{self, LiveRegion, Reach};
use ocs_plugin_api::host::codec::entities::LwPolyline;
use ocs_plugin_api::host::codec::types::{Color, Vector2};
use ocs_plugin_api::host::{EntityType, Handle, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::draw::{Tag, XDATA_APP};
use crate::history_watch::{add_layers, query_civil, request};
use crate::project::Project;

/// The composer's selected region, highlighted in plan.
pub const LAYER_CORR_LIVE: &str = "C-CORR-LIVE";
/// The layer's own colour (the highlight carries its region's).
pub const LIVE_COLOR: i16 = 4;
/// How wide the outline's line is, in metres.
pub const OUTLINE_WIDTH: f64 = 0.4;
/// How see-through the highlight's fill is, in percent (0 opaque, 100
/// invisible): well under the region tints' 75, so the selected region
/// stands out from its neighbours and the corridor still shows through.
pub const FILL_TRANSPARENCY: f64 = 45.0;
/// The tag kind of the highlight.
pub const KIND: &str = "RLIVE";

/// How often the layer is read again while a highlight is shown, and while
/// none is.
const SWEEP_LIVE: Duration = Duration::from_secs(2);
const SWEEP_IDLE: Duration = Duration::from_secs(5);
/// How often the project's files are checked for a change that makes a
/// kept build old.
const STAMP_EVERY: Duration = Duration::from_secs(1);

/// What the drawn highlight shows: the live file without its writer, and
/// which build of the corridor gave its width.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    corridor: String,
    alignment: String,
    start: f64,
    end: f64,
    left: f64,
    right: f64,
    color: [u8; 3],
    /// The stamp of the build the footprint follows; `None`: the constant
    /// width of the live file.
    built: Option<u64>,
}

/// One corridor as built: how far each section reaches, for the project
/// files as `stamp` saw them. `reach` is `None` when it cannot be built.
#[derive(Debug)]
struct Built {
    stamp: u64,
    checked: Instant,
    /// With the baseline the corridor was built along.
    reach: Option<(String, Arc<Vec<Reach>>)>,
}

/// The watcher's memory of the one highlight it keeps, for one binding.
#[derive(Debug, Default)]
pub(crate) struct RegionWatch {
    /// The hatch and the outline.
    drawn: Option<[Handle; 2]>,
    /// What they show; `None` makes the next tick write them again.
    shown: Option<Shown>,
    /// When the layer was last read; `None`: read it on the next tick.
    swept: Option<Instant>,
    /// The kept hatch and outline as this tick's layer read found them.
    seen: Option<[EntityType; 2]>,
    layer_added: bool,
    /// The binding (watch generation) the handles belong to.
    generation: Option<u64>,
    /// The corridors built so far, by lowercase name.
    built: HashMap<String, Built>,
    /// How many times a corridor was built (tests: the build is kept).
    #[cfg_attr(not(test), allow(dead_code))]
    builds: usize,
}

impl RegionWatch {
    /// Follow the panels' binding: a handle from another drawing or project
    /// means nothing here, so a new binding starts over with a read.
    pub(crate) fn follow(&mut self, generation: u64) {
        if self.generation != Some(generation) {
            *self = Self { generation: Some(generation), ..Self::default() };
        }
    }

    /// How many times a corridor was built from the project's files.
    #[cfg(test)]
    pub(crate) fn builds(&self) -> usize {
        self.builds
    }

    /// One poll: draw, reshape or remove the highlight so the drawing shows
    /// what the live file of the project in `project_dir` says. A project
    /// with no live file and no highlight drawn costs one file check (and a
    /// layer read every few seconds).
    pub(crate) fn tick(&mut self, sender: &dyn PluginRequestSender, project_dir: Option<&Path>, now: Instant) -> Result<(), String> {
        let Some(dir) = project_dir else {
            return Ok(());
        };
        let want = region_live::live_region(dir).and_then(|r| {
            let project = project_at(dir);
            // The composer keeps its file while the corridor is deleted or
            // renamed in OCS: a corridor the project no longer has is not
            // highlighted (one file check, as cheap as the live file's own).
            if !project.core().corridor_path(&r.corridor).exists() {
                return None;
            }
            let reach = self.reach(&project, &r.corridor, &r.alignment, now);
            wanted(&project, &r, reach)
        });
        let period = if want.is_some() || self.drawn.is_some() { SWEEP_LIVE } else { SWEEP_IDLE };
        self.seen = None;
        if self.swept.is_none_or(|t| now.saturating_duration_since(t) >= period) {
            self.sweep(sender)?;
            self.swept = Some(now);
        }
        let seen = self.seen.take();
        match (want, self.drawn) {
            (Some((shown, _)), Some(_)) if self.shown.as_ref() == Some(&shown) => Ok(()),
            // The layer was just read and holds exactly what is wanted
            // (nothing undid or changed the pair): nothing to write. A
            // shown highlight was rewritten at every read, two host
            // requests every two seconds for as long as it was shown, and
            // each one a drawing change every watcher then looked at.
            (Some((shown, entities)), Some(_)) if seen.as_ref().is_some_and(|seen| same_highlight(seen, &entities)) => {
                self.shown = Some(shown);
                Ok(())
            }
            (Some((shown, entities)), Some(handles)) => {
                let mut all = true;
                for (mut entity, handle) in entities.into_iter().zip(handles) {
                    entity.common_mut().handle = handle;
                    all &= matches!(request(sender, PluginRequest::UpdateEntity(entity))?, PluginResponse::Bool(true));
                }
                if all {
                    self.shown = Some(shown);
                } else {
                    // One is gone (an undo took it): start again; the read
                    // on the next tick removes what is left.
                    self.drawn = None;
                    self.shown = None;
                    self.swept = None;
                }
                Ok(())
            }
            (Some((shown, entities)), None) => self.add(sender, shown, entities),
            (None, Some(_)) => self.remove(sender),
            (None, None) => Ok(()),
        }
    }

    /// How far corridor `name` reaches station by station, with the stamp
    /// of that build: kept until a file of the project changes (checked at
    /// most every [`STAMP_EVERY`]), so only the first look at a corridor
    /// and the first after an edit build it. `None` when it cannot be built,
    /// or was built along another baseline than `alignment` (the composer
    /// has another one picked and not saved: the stored corridor's widths
    /// are not that alignment's).
    fn reach(&mut self, project: &Project, name: &str, alignment: &str, now: Instant) -> Option<(Arc<Vec<Reach>>, u64)> {
        let key = name.to_lowercase();
        let fresh = self.built.get(&key).is_some_and(|b| now.saturating_duration_since(b.checked) < STAMP_EVERY);
        if !fresh {
            let stamp = project_stamp(&project.dir);
            match self.built.get_mut(&key) {
                Some(b) if b.stamp == stamp => b.checked = now,
                _ => {
                    let reach = built_reach_on(project, name).map(|(on, reach)| (on, Arc::new(reach)));
                    self.builds += 1;
                    self.built.insert(key.clone(), Built { stamp, checked: now, reach });
                }
            }
        }
        let b = self.built.get(&key)?;
        let (on, reach) = b.reach.as_ref()?;
        on.eq_ignore_ascii_case(alignment).then(|| (Arc::clone(reach), b.stamp))
    }

    /// Read the layer: keep the hatch and outline already known when both
    /// are there, else adopt the first pair found, and remove every other
    /// tagged highlight (a crash's, an undo's copy, half a pair). What is
    /// kept is rewritten on this tick, unless the read found it exactly as
    /// wanted ([`same_highlight`]).
    fn sweep(&mut self, sender: &dyn PluginRequestSender) -> Result<(), String> {
        let on_layer: Vec<EntityType> = query_civil(sender, LAYER_CORR_LIVE)?
            .into_iter()
            .filter(|e| e.common().extended_data.get_record(XDATA_APP).and_then(Tag::from_record).is_some_and(|t| t.kind == KIND))
            .collect();
        let found: Vec<(Handle, bool)> = on_layer.iter().map(|e| (e.common().handle, matches!(e, EntityType::Hatch(_)))).collect();
        let has = |h: Handle, hatch: bool| found.contains(&(h, hatch));
        let first = |hatch: bool| found.iter().find(|f| f.1 == hatch).map(|f| f.0);
        let keep = self.drawn.filter(|d| has(d[0], true) && has(d[1], false)).or_else(|| Some([first(true)?, first(false)?]));
        for (handle, _) in found.into_iter().filter(|f| keep.is_none_or(|k| !k.contains(&f.0))) {
            request(sender, PluginRequest::RemoveEntity { handle })?;
        }
        self.drawn = keep;
        self.shown = None;
        let entity = |h: Handle| on_layer.iter().find(|e| e.common().handle == h).cloned();
        self.seen = keep.and_then(|k| Some([entity(k[0])?, entity(k[1])?]));
        Ok(())
    }

    fn add(&mut self, sender: &dyn PluginRequestSender, shown: Shown, mut entities: [EntityType; 2]) -> Result<(), String> {
        if !self.layer_added {
            add_layers(sender, &[(LAYER_CORR_LIVE, LIVE_COLOR)])?;
            self.layer_added = true;
        }
        // Added bare, then tagged: the record write registers the `CIVIL`
        // app id in a drawing that has none yet.
        for e in &mut entities {
            e.common_mut().extended_data = Default::default();
        }
        let handles = match request(sender, PluginRequest::AddEntities(entities.to_vec()))? {
            PluginResponse::Handles(h) if h.len() == 2 => [h[0], h[1]],
            other => return Err(format!("Unexpected answer adding the region highlight: {other:?}")),
        };
        self.drawn = Some(handles);
        for handle in handles {
            request(sender, PluginRequest::WriteRecord { handle, record: Tag::bare(KIND, &shown.corridor).record() })?;
        }
        self.shown = Some(shown);
        Ok(())
    }

    fn remove(&mut self, sender: &dyn PluginRequestSender) -> Result<(), String> {
        let Some(handles) = self.drawn.take() else { return Ok(()) };
        self.shown = None;
        for handle in handles {
            request(sender, PluginRequest::RemoveEntity { handle })?;
        }
        Ok(())
    }
}

/// Whether the hatch and outline `seen` in the drawing are the ones
/// `wanted`: the same boundary, vertices, colour, transparency, width and
/// layer. Anything else (an Undo's older copy, a host that stores a field
/// another way) is not, and is written again.
fn same_highlight(seen: &[EntityType; 2], wanted: &[EntityType; 2]) -> bool {
    let same_look = |a: &EntityType, b: &EntityType| {
        let (a, b) = (a.common(), b.common());
        a.layer == b.layer && a.color == b.color && a.transparency == b.transparency
    };
    let fill = match (&seen[0], &wanted[0]) {
        (EntityType::Hatch(a), EntityType::Hatch(b)) => a.paths == b.paths && a.is_solid == b.is_solid && a.is_associative == b.is_associative,
        _ => false,
    };
    let outline = match (&seen[1], &wanted[1]) {
        (EntityType::LwPolyline(a), EntityType::LwPolyline(b)) => a.vertices == b.vertices && a.is_closed == b.is_closed && a.constant_width == b.constant_width,
        _ => false,
    };
    fill && outline && same_look(&seen[0], &wanted[0]) && same_look(&seen[1], &wanted[1])
}

fn project_at(dir: &Path) -> Project {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Project { name, dir: dir.to_path_buf() }
}

/// A number that changes when a file of the project in `dir` is written,
/// added or removed: every file's path, size and time, the live folder,
/// the version history and hidden folders left out (they change without
/// the corridor changing). Only file metadata is read.
pub(crate) fn project_stamp(dir: &Path) -> u64 {
    fn mix(h: &mut u64, bytes: &[u8]) {
        for &b in bytes.iter().chain(&[0xff]) {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn walk(dir: &Path, depth: usize, h: &mut u64) {
        let Ok(read) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = read.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name();
            let name = name.to_string_lossy();
            // Hidden entries are working files (the live folder, locks).
            if name.starts_with('.') {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                if depth < 6 && name != "history" {
                    mix(h, name.as_bytes());
                    walk(&e.path(), depth + 1, h);
                }
                continue;
            }
            mix(h, name.as_bytes());
            mix(h, &meta.len().to_le_bytes());
            let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
            mix(h, &time.to_le_bytes());
        }
    }
    let mut h = 0xcbf2_9ce4_8422_2325;
    walk(dir, 0, &mut h);
    h
}

/// How far each built section reaches: its internal station and the metres
/// left and right of the baseline of its outermost points. `None` with no
/// section that has a point.
pub(crate) fn reach_of(a: &Alignment, sections: &[CorridorSection]) -> Option<Vec<Reach>> {
    let reach: Vec<Reach> = sections
        .iter()
        .filter_map(|s| {
            let offsets = || s.placed.points.iter().map(|p| p.1).filter(|o| o.is_finite());
            let (min, max) = (offsets().min_by(f64::total_cmp)?, offsets().max_by(f64::total_cmp)?);
            let at = a.station_to_internal(s.station);
            at.is_finite().then_some((at, -min, max))
        })
        .collect();
    (!reach.is_empty()).then_some(reach)
}

/// Corridor `name` built from the project's files as a rebuild builds it
/// (targets and daylight included), as [`reach_of`]. `None` when the
/// corridor or one of its inputs cannot be read or built. Writes nothing.
#[cfg(test)]
pub(crate) fn built_reach(project: &Project, name: &str) -> Option<Vec<Reach>> {
    built_reach_on(project, name).map(|(_, reach)| reach)
}

/// [`built_reach`], with the baseline alignment the corridor is stored on.
fn built_reach_on(project: &Project, name: &str) -> Option<(String, Vec<Reach>)> {
    let c = project.corridors().into_iter().find(|c| c.name.eq_ignore_ascii_case(name))?;
    let a = Alignment::new(&project.alignment(&c.alignment).ok()?).ok()?;
    let sections = crate::commands::corridor_sections(project, &c).ok()?;
    Some((c.alignment, reach_of(&a, &sections)?))
}

/// The highlight for `region` (hatch, outline), with what it shows, if the
/// project has its baseline and the stations are on it: along `reach` (the
/// corridor as built, with its stamp) when there is one and it gives a
/// footprint, else at the live file's constant width.
fn wanted(project: &Project, region: &LiveRegion, reach: Option<(Arc<Vec<Reach>>, u64)>) -> Option<(Shown, [EntityType; 2])> {
    let alignment = Alignment::new(&project.alignment(&region.alignment).ok()?).ok()?;
    let built = reach.and_then(|(reach, stamp)| Some((region_live::outline_built(&alignment, region.start, region.end, &reach)?, stamp)));
    let (ring, built) = match built {
        Some((ring, stamp)) => (ring, Some(stamp)),
        None => (region_live::outline(&alignment, region.start, region.end, region.left, region.right)?, None),
    };
    let shown = Shown {
        corridor: region.corridor.clone(),
        alignment: region.alignment.clone(),
        start: region.start,
        end: region.end,
        left: region.left,
        right: region.right,
        color: region.color,
        built,
    };
    let entities = highlight_entities(&ring, &shown.corridor, shown.color)?;
    Some((shown, entities))
}

/// The tagged highlight over the closed `ring` (easting, northing) in
/// `color`: a solid hatch [`FILL_TRANSPARENCY`] percent see-through, and a
/// heavy closed polyline round it.
pub(crate) fn highlight_entities(ring: &[[f64; 2]], corridor: &str, color: [u8; 3]) -> Option<[EntityType; 2]> {
    let [r, g, b] = color;
    let color = Color::Rgb { r, g, b };
    let mut hatch = crate::corrstyle::solid_hatch(ring, LAYER_CORR_LIVE, color.clone(), FILL_TRANSPARENCY)?;
    hatch.common.extended_data.upsert_record(Tag::bare(KIND, corridor).record());
    let mut pl = LwPolyline::new();
    for p in ring {
        pl.add_point(Vector2::new(p[0], p[1]));
    }
    pl.is_closed = true;
    // Heavy: seen at once, whatever the lineweight display.
    pl.constant_width = OUTLINE_WIDTH;
    pl.common.layer = LAYER_CORR_LIVE.into();
    pl.common.color = color;
    pl.common.extended_data.upsert_record(Tag::bare(KIND, corridor).record());
    Some([EntityType::Hatch(Box::new(hatch)), EntityType::LwPolyline(pl)])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::region_live::{remove_region, write_region};
    use civil_engine::test_support::TempDir;
    use civil_engine::Point;
    use ocs_plugin_api::host::{EntityPage, PluginRequestError};

    /// A drawing behind a request sender: it keeps the entities, answers
    /// layer queries, adds, updates and removes, and logs every request.
    #[derive(Default)]
    pub(crate) struct Drawing {
        pub(crate) entities: Mutex<BTreeMap<u64, EntityType>>,
        next: Mutex<u64>,
        pub(crate) log: Mutex<Vec<PluginRequest>>,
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
        pub(crate) fn on_layer(&self) -> Vec<EntityType> {
            self.entities.lock().unwrap().values().filter(|e| e.common().layer == LAYER_CORR_LIVE).cloned().collect()
        }
        /// The outline's corners: first and last point of each edge.
        pub(crate) fn corners(&self) -> Vec<(f64, f64)> {
            let Some(p) = self.outline() else { return Vec::new() };
            assert!(p.is_closed);
            let v: Vec<(f64, f64)> = p.vertices.iter().map(|v| (v.location.x, v.location.y)).collect();
            let half = v.len() / 2;
            vec![v[0], v[half - 1], v[half], v[v.len() - 1]]
        }
        /// The highlight's fill, when there is exactly one.
        pub(crate) fn hatch(&self) -> Option<ocs_plugin_api::host::codec::entities::Hatch> {
            let mut all = self.on_layer().into_iter().filter_map(|e| match e {
                EntityType::Hatch(h) => Some(*h),
                _ => None,
            });
            all.next().filter(|_| all.next().is_none())
        }
        /// The highlight's outline, when there is exactly one.
        pub(crate) fn outline(&self) -> Option<LwPolyline> {
            let mut all = self.on_layer().into_iter().filter_map(|e| match e {
                EntityType::LwPolyline(p) => Some(p),
                _ => None,
            });
            all.next().filter(|_| all.next().is_none())
        }
        /// One hatch and one outline, and nothing else.
        pub(crate) fn shows_one(&self) -> bool {
            self.on_layer().len() == 2 && self.hatch().is_some() && self.outline().is_some()
        }
        pub(crate) fn no_undo(&self) {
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
        let dir = TempDir::new("region-watch");
        let p = Project { name: "P".into(), dir: dir.path().to_path_buf() };
        let coord_geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap();
        let data = AlignmentData { name: Some("Main".into()), coord_geom, ..Default::default() };
        std::fs::create_dir_all(dir.path().join("align")).unwrap();
        p.save_alignment(&data).unwrap();
        // The corridor the live file names ("Road") is in the project.
        let file = p.core().corridor_path("Road");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{}").unwrap();
        dir
    }

    fn region(start: f64, end: f64, color: [u8; 3], pid: u32) -> LiveRegion {
        LiveRegion { corridor: "Road".into(), alignment: "Main".into(), number: 1, assembly: "Basic".into(), start, end, left: 5.0, right: 7.0, color, pid, time_ms: 0 }
    }

    fn close(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p.0 - q.0).abs() < 1e-6 && (p.1 - q.1).abs() < 1e-6)
    }

    /// Review F1: the composer keeps writing its region while the corridor
    /// is deleted (or renamed) in OCS. The outline of a corridor the
    /// project no longer has goes; it comes back if the corridor does.
    #[test]
    fn the_outline_goes_when_its_corridor_leaves_the_project() {
        let dir = project();
        let d = Drawing::default();
        let mut w = RegionWatch::default();
        w.follow(1);
        let t0 = Instant::now();
        write_region(dir.path(), &region(40.0, 100.0, [46, 134, 222], std::process::id())).unwrap();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        assert!(d.shows_one());
        let p = Project { name: "P".into(), dir: dir.path().to_path_buf() };
        let file = p.core().corridor_path("Road");
        std::fs::remove_file(&file).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(100)).unwrap();
        assert!(d.on_layer().is_empty(), "deleted in OCS: no outline of it");
        std::fs::write(&file, "{}").unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(200)).unwrap();
        assert!(d.shows_one(), "restored: highlighted again");
        d.no_undo();
        remove_region(dir.path(), std::process::id());
    }

    #[test]
    fn the_outline_follows_the_live_file_and_goes_with_it() {
        let dir = project();
        let d = Drawing::default();
        let mut w = RegionWatch::default();
        w.follow(1);
        let t0 = Instant::now();
        let me = std::process::id();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        assert!(d.on_layer().is_empty(), "no file, no outline");

        write_region(dir.path(), &region(40.0, 100.0, [46, 134, 222], me)).unwrap();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        // North-running alignment: left is west (-x). Up the left edge,
        // back down the right.
        assert!(close(&d.corners(), &[(-5.0, 40.0), (-5.0, 100.0), (7.0, 100.0), (7.0, 40.0)]), "{:?}", d.corners());
        let ents = d.on_layer();
        assert!(d.shows_one());
        for e in &ents {
            assert_eq!(e.common().color, Color::Rgb { r: 46, g: 134, b: 222 }, "the region's colour");
            assert!(e.common().extended_data.get_record(XDATA_APP).and_then(Tag::from_record).is_some_and(|t| t.kind == KIND && t.name == "Road"));
        }
        // The fill is the outline's ring, solid and see-through (a percent
        // handed to the codec as its fraction: 45, not 0.45 and not gone).
        let fill = d.hatch().unwrap();
        assert!(fill.is_solid && fill.is_associative);
        assert_eq!(fill.common.transparency, ocs_plugin_api::host::codec::types::Transparency::from_percent(0.45));
        assert_ne!(fill.common.transparency, ocs_plugin_api::host::codec::types::Transparency::from_percent(1.0), "not invisible");
        assert_ne!(fill.common.transparency, ocs_plugin_api::host::codec::types::Transparency::from_percent(0.0), "not opaque");
        assert_eq!(d.outline().unwrap().constant_width, OUTLINE_WIDTH);
        let handles: Vec<Handle> = ents.iter().map(|e| e.common().handle).collect();

        // Another region selected (or a typed station): the same entity
        // takes the new shape and colour.
        write_region(dir.path(), &region(100.0, 150.0, [214, 112, 20], me)).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(100)).unwrap();
        assert!(close(&d.corners(), &[(-5.0, 100.0), (-5.0, 150.0), (7.0, 150.0), (7.0, 100.0)]), "{:?}", d.corners());
        let ents = d.on_layer();
        assert_eq!(ents.iter().map(|e| e.common().handle).collect::<Vec<_>>(), handles, "updated in place");
        for e in &ents {
            assert_eq!(e.common().color, Color::Rgb { r: 214, g: 112, b: 20 });
            assert!(e.common().extended_data.get_record(XDATA_APP).is_some(), "the tag stays on");
        }

        // Nothing changed: no request at all.
        let n = d.log.lock().unwrap().len();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(200)).unwrap();
        assert_eq!(d.log.lock().unwrap().len(), n);

        // The composer closed: the outline goes.
        remove_region(dir.path(), me);
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(300)).unwrap();
        assert!(d.on_layer().is_empty());
        d.no_undo();
    }

    #[test]
    fn a_dead_composer_is_ignored_and_its_leftover_outline_removed() {
        let dir = project();
        let d = Drawing::default();
        // An outline a crashed session left in the drawing.
        {
            let mut w = RegionWatch::default();
            write_region(dir.path(), &region(0.0, 50.0, [1, 2, 3], std::process::id())).unwrap();
            w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
            assert!(d.shows_one());
        }
        // Its composer is dead too.
        write_region(dir.path(), &region(50.0, 80.0, [1, 2, 3], u32::MAX - 1)).unwrap();
        let mut w = RegionWatch::default();
        w.follow(2);
        w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
        assert!(d.on_layer().is_empty(), "the first read removes the old outline");
        assert!(!region_live::region_path(dir.path()).exists(), "the stale file is deleted");
        d.no_undo();
    }

    #[test]
    fn a_baseline_the_project_lacks_or_no_project_draws_nothing() {
        let dir = project();
        let d = Drawing::default();
        let mut w = RegionWatch::default();
        let mut r = region(0.0, 50.0, [1, 2, 3], std::process::id());
        r.alignment = "Other".into();
        write_region(dir.path(), &r).unwrap();
        w.tick(&d, Some(dir.path()), Instant::now()).unwrap();
        assert!(d.on_layer().is_empty());
        let n = d.log.lock().unwrap().len();
        w.tick(&d, None, Instant::now()).unwrap();
        assert_eq!(d.log.lock().unwrap().len(), n);
        remove_region(dir.path(), std::process::id());
    }

    #[test]
    fn an_outline_an_undo_took_away_is_drawn_again_and_a_new_binding_starts_over() {
        let dir = project();
        let d = Drawing::default();
        let mut w = RegionWatch::default();
        let t0 = Instant::now();
        let me = std::process::id();
        write_region(dir.path(), &region(0.0, 50.0, [1, 2, 3], me)).unwrap();
        w.tick(&d, Some(dir.path()), t0).unwrap();
        d.entities.lock().unwrap().clear();
        write_region(dir.path(), &region(0.0, 60.0, [1, 2, 3], me)).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(100)).unwrap();
        w.tick(&d, Some(dir.path()), t0 + Duration::from_millis(200)).unwrap();
        assert!(close(&d.corners(), &[(-5.0, 0.0), (-5.0, 60.0), (7.0, 60.0), (7.0, 0.0)]), "{:?}", d.corners());
        assert!(d.shows_one());
        remove_region(dir.path(), me);

        let mut w = RegionWatch { drawn: Some([Handle::new(5), Handle::new(6)]), generation: Some(1), ..RegionWatch::default() };
        w.follow(1);
        assert!(w.drawn.is_some());
        w.follow(2);
        assert!(w.drawn.is_none() && w.swept.is_none());
    }
}
