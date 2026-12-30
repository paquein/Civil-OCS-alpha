// SPDX-License-Identifier: GPL-3.0-or-later
//! Redraw the points after an outside save put them back.
//!
//! Points, point groups and description keys are in the version history
//! (`points.json`, `desckeys.json`). A point command draws its own change
//! and marks its save `drawn`; `RD_RESTORE` redraws the points itself and
//! says so here ([`command_drew`]). Any other save of those files (a
//! Restore from an editor window, which has no drawing) reaches the
//! drawing through the history watcher ([`crate::history_watch`]), which
//! calls [`run`] while a drawing of the project is bound:
//!
//! - the points are redrawn where they are drawn, in one undo group, on
//!   the layers of the points and keys as they are now, and erased from
//!   the layers they had before (read from the save's own copies,
//!   [`civil_engine::history::file_before`]);
//! - the alignments whose profile views project points are returned, so
//!   the watcher redraws those views where they are drawn;
//! - the surfaces built from points that changed are marked out of date.
//!   The watcher does not rebuild a surface: the mark shows in the drawing
//!   and Rebuild Out of Date takes it.
//!
//! Points not drawn here stay undrawn; nothing drawn means no undo step.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use civil_engine::history::{self, FileBefore};
use civil_engine::points::{CogoPoint, DescKey, PointStore};
use civil_engine::update::{self, Kind, Summary};
use ocs_plugin_api::host::{Handle, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::PluginRequest;

use crate::draw::{self, Tag};
use crate::history_watch::{add_layers, add_tagged, remove_entities, request};
use crate::project::Project;

/// The project files whose save calls for a point redraw.
const FILES: [&str; 2] = ["points.json", "desckeys.json"];

/// Saves whose points a command already redrew (`RD_RESTORE`), by id: the
/// watcher leaves those to the command. A command and the watcher take
/// turns, so the id is here before the watcher's poll reads the save.
static DRAWN_BY_COMMAND: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// A command redrew the points for save `id` itself.
pub(crate) fn command_drew(id: &str) {
    DRAWN_BY_COMMAND.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_owned());
}

/// Whether `save` wrote the points or the keys and no command drew that
/// yet: the watcher's poll asks once for each new save.
pub(crate) fn wanted(save: &history::SaveManifest) -> bool {
    if !save.files.iter().any(|f| FILES.contains(&f.path.as_str())) {
        return false;
    }
    !DRAWN_BY_COMMAND.lock().unwrap_or_else(|e| e.into_inner()).remove(&save.id)
}

/// What a run did.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    /// Point entities drawn here; `None` when the points are not drawn in
    /// this drawing.
    pub(crate) drawn: Option<usize>,
    /// Alignments whose profile views project points: the watcher redraws
    /// their drawn views.
    pub(crate) view_alignments: Vec<String>,
    /// Surfaces marked out of date.
    pub(crate) surfaces: Vec<String>,
}

/// What `rel` held before the oldest of `saves` that wrote it; `None` when
/// none of them did, or its copy cannot be read (the file as it is now
/// then stands in).
fn before<T: serde::de::DeserializeOwned + Default>(project: &Project, saves: &[String], rel: &str) -> Option<T> {
    let core = project.core();
    for id in saves {
        match history::file_before(&core, id, rel) {
            Ok(FileBefore::Untouched) => continue,
            Ok(FileBefore::Absent) => return Some(T::default()),
            Ok(FileBefore::Was(bytes)) => return serde_json::from_slice(&bytes).ok(),
            Err(_) => return None,
        }
    }
    None
}

/// Redraw the points after `saves` (ids, oldest first) wrote the points or
/// the description keys from outside a command.
pub(crate) fn run(sender: &Arc<dyn PluginRequestSender>, project: &Project, saves: &[String]) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    if saves.is_empty() {
        return Ok(out);
    }
    let store = project.points().map_err(|e| format!("the points were not redrawn: {e}"))?;
    let keys = project.desc_keys();
    let old_store: PointStore = before(project, saves, FILES[0]).unwrap_or_else(|| store.clone());
    let old_keys: Vec<DescKey> = before(project, saves, FILES[1]).unwrap_or_else(|| keys.clone());

    // The layers the points were on and the ones they go on now.
    let mut layers = draw::point_layers_changed(&keys, &store.points, &old_store.points);
    for l in draw::point_layers(&old_keys, &old_store.points) {
        if !layers.iter().any(|x| x.eq_ignore_ascii_case(&l)) {
            layers.push(l);
        }
    }
    let layer_names: Vec<&str> = layers.iter().map(String::as_str).collect();
    let old: Vec<Handle> = crate::corridor_watch::tagged(sender.as_ref(), &layer_names, &Tag::points().kind)?.into_values().flatten().collect();
    // Drawn here, or drawn with every point hidden by its group style.
    let drawn = !old.is_empty() || old_store.all_hidden();

    for v in project.profile_views().iter().filter(|v| !v.points.is_empty()) {
        if !out.view_alignments.iter().any(|a| a.eq_ignore_ascii_case(&v.alignment)) {
            out.view_alignments.push(v.alignment.clone());
        }
    }

    if drawn {
        let drawer = crate::commands::PointDrawer::new(project, &store)?;
        let mut hidden = 0;
        let mut entities = Vec::new();
        for pt in &store.points {
            match drawer.entities(pt) {
                Some(e) => entities.extend(e),
                None => hidden += 1,
            }
        }
        request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: redraw points from version history".into() })?;
        let result = (|| -> Result<usize, String> {
            let mut pairs: Vec<(&str, i16)> = vec![(draw::LAYER_POINTS, 3), (draw::LAYER_POINTS_LBL, 7)];
            pairs.extend(layer_names[2..].iter().map(|l| (*l, 3)));
            add_layers(sender.as_ref(), &pairs)?;
            let _ = request(sender.as_ref(), PluginRequest::TableOperation { operation: draw::text_style_operation() });
            remove_entities(sender, &old)?;
            add_tagged(sender.as_ref(), entities, &Tag::points())
        })();
        let _ = request(sender.as_ref(), PluginRequest::EndUndoGroup);
        let _ = request(sender.as_ref(), PluginRequest::BumpGeometry);
        let _ = request(sender.as_ref(), PluginRequest::SetDirty);
        let n = result?;
        out.drawn = Some(n);
        let skipped = if hidden > 0 { format!(" ({hidden} not drawn by their group style)") } else { String::new() };
        let _ = request(
            sender.as_ref(),
            PluginRequest::PushInfo(format!("Civil-OCS: the points were put back in the project, so they were redrawn: {} points, {n_entities}{skipped}.", store.points.len(), n_entities = civil_engine::format::plural(n, "entity"))),
        );
    }

    // Every point that is not what it was, by number, and the surfaces
    // built from them.
    let was: HashMap<u32, &CogoPoint> = old_store.points.iter().map(|q| (q.number, q)).collect();
    let now: HashMap<u32, &CogoPoint> = store.points.iter().map(|q| (q.number, q)).collect();
    let mut numbers: Vec<u32> = was.iter().filter(|(n, q)| now.get(*n) != Some(*q)).map(|(n, _)| *n).collect();
    numbers.extend(now.keys().filter(|n| !was.contains_key(*n)));
    numbers.sort_unstable();
    let names = civil_engine::surface::surfaces_using(&old_store, &store, &numbers, &project.surfaces());
    if !names.is_empty() {
        let reason = "Points changed";
        let split = update::surfaces_after_points(&project.dir, &names, reason);
        let mut sum = Summary::default();
        for n in &split.rebuild {
            sum.out_of_date(Kind::Surface, n, reason);
        }
        for (n, why) in &split.waiting {
            sum.out_of_date(Kind::Surface, n, why);
        }
        crate::history_watch::push_output(sender.as_ref(), &format!("  {}", sum.line()));
        crate::history_watch::push_output(sender.as_ref(), &crate::commands::name_the_buttons("  Rebuild them with RD_REBUILD."));
        out.surfaces = names;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{EntityPage, EntityType, ExtendedDataRecord, PluginRequestError, XDataValue};
    use ocs_plugin_api::ipc::protocol::PluginResponse;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fake {
        log: Mutex<Vec<PluginRequest>>,
        entities: HashMap<String, Vec<EntityType>>,
        next_handle: AtomicU64,
    }

    impl Fake {
        fn new() -> Self {
            Self { log: Mutex::new(Vec::new()), entities: HashMap::new(), next_handle: AtomicU64::new(100) }
        }

        /// One drawn point marker on `layer`.
        fn with_point(mut self, handle: u64, layer: &str) -> Self {
            let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
            line.common.handle = Handle::new(handle);
            line.common.layer = layer.into();
            let tag = Tag::points();
            let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
            record.add_value(XDataValue::String(tag.kind.clone()));
            record.add_value(XDataValue::String(tag.name.clone()));
            line.common.extended_data.upsert_record(record);
            self.entities.entry(layer.into()).or_default().push(EntityType::Line(line));
            self
        }
    }

    impl PluginRequestSender for Fake {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = query["layer"].as_str().unwrap_or_default();
                    let entities = self.entities.get(layer).cloned().unwrap_or_default();
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(entities) => PluginResponse::Handles((0..entities.len()).map(|_| Handle::new(self.next_handle.fetch_add(1, Ordering::Relaxed))).collect()),
                PluginRequest::RemoveEntity { .. } => PluginResponse::Bool(true),
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    fn point(number: u32, layer: Option<&str>) -> CogoPoint {
        CogoPoint { number, name: None, northing: f64::from(number) * 10.0, easting: f64::from(number * number), elevation: Some(10.0), desc: "EP".into(), layer: layer.map(str::to_owned) }
    }

    /// A project with points 1 to 4 (3 on its own layer), then a point
    /// command's save (marked drawn) that deletes point 3.
    fn deleted_point_project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
        p.save_points(&PointStore { points: vec![point(1, None), point(2, None), point(3, Some("SURVEY")), point(4, None)], ..Default::default() }).unwrap();
        let after = PointStore { points: vec![point(1, None), point(2, None), point(4, None)], ..Default::default() };
        history::apply_files(&p.core(), &[p.dir.join("points.json")], "Points: Delete Points", || p.save_points(&after)).unwrap();
        p
    }

    fn added_layers(log: &[PluginRequest]) -> Vec<String> {
        log.iter()
            .filter_map(|r| match r {
                PluginRequest::AddEntities(es) => Some(es.iter().map(|e| e.common().layer.clone()).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// The editor window's Restore (the engine's restore with no command
    /// around it) of a point save: the watcher's poll names the save, and
    /// the points are redrawn in one undo group, the restored point on its
    /// own layer again.
    #[test]
    fn an_outside_restore_of_the_points_redraws_them_in_one_undo_group() {
        let p = deleted_point_project("pw-restore");
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        let delete = history::saves(&p.core())[0].id.clone();
        history::restore(&p.core(), &delete).unwrap();
        assert_eq!(p.points().unwrap().points.len(), 4, "the restore put point 3 back");
        assert!(w.poll(Some(&p.dir)).is_some(), "the restore is a new save");
        let saves = w.take_points();
        assert_eq!(saves.len(), 1, "the restore wrote points.json: {saves:?}");

        let fake = Arc::new(Fake::new().with_point(7, draw::LAYER_POINTS).with_point(8, draw::LAYER_POINTS));
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let out = run(&sender, &p, &saves).unwrap();
        assert!(out.drawn.is_some_and(|n| n > 0), "{out:?}");
        let log = fake.log.lock().unwrap();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
        let begin = pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("an undo group");
        let end = pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        for h in [7, 8] {
            let removed = pos(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(h))).expect("old marker removed");
            assert!(begin < removed && removed < end);
        }
        let add = pos(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the points drawn");
        assert!(begin < add && add < end);
        assert_eq!(log.iter().filter(|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).count(), 1, "one undo step");
        assert!(added_layers(&log).iter().any(|l| l == "SURVEY"), "point 3 is drawn on its layer again: {:?}", added_layers(&log));
        assert!(log.iter().any(|r| matches!(r, PluginRequest::AddLayer(c) if c.name == "SURVEY")), "and the layer is made");
    }

    /// Restoring the restore deletes point 3 again: its marker on its own
    /// layer is erased, although the points as they are now no longer name
    /// that layer (it comes from the save's copy of the points).
    #[test]
    fn the_layers_the_points_had_before_are_erased_too() {
        let p = deleted_point_project("pw-layers");
        let delete = history::saves(&p.core())[0].id.clone();
        let restore = history::restore(&p.core(), &delete).unwrap().save.id;
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        history::restore(&p.core(), &restore).unwrap();
        assert_eq!(p.points().unwrap().points.len(), 3);
        w.poll(Some(&p.dir));
        let saves = w.take_points();

        let fake = Arc::new(Fake::new().with_point(7, draw::LAYER_POINTS).with_point(9, "SURVEY"));
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        run(&sender, &p, &saves).unwrap();
        let log = fake.log.lock().unwrap();
        assert!(log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(9))), "the marker on SURVEY is erased");
        assert!(!added_layers(&log).iter().any(|l| l == "SURVEY"), "and nothing is drawn there");
    }

    /// Points that are not drawn in this drawing stay undrawn, and no undo
    /// step is made.
    #[test]
    fn points_not_drawn_here_stay_undrawn() {
        let p = deleted_point_project("pw-undrawn");
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        let delete = history::saves(&p.core())[0].id.clone();
        history::restore(&p.core(), &delete).unwrap();
        w.poll(Some(&p.dir));
        let fake = Arc::new(Fake::new());
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let out = run(&sender, &p, &w.take_points()).unwrap();
        assert_eq!(out.drawn, None);
        assert!(!fake.log.lock().unwrap().iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. } | PluginRequest::AddEntities(_))));
    }

    /// A point command's own save is marked drawn, and a restore that
    /// `RD_RESTORE` drew itself is left to it: the watcher asks for no
    /// second redraw.
    #[test]
    fn a_save_a_command_drew_asks_for_no_redraw() {
        let p = deleted_point_project("pw-command");
        let mut w = crate::history_watch::Watch::new();
        w.poll(Some(&p.dir));
        // A second command save, seen by the watcher: drawn, so not wanted.
        let after = PointStore { points: vec![point(1, None)], ..Default::default() };
        history::apply_files(&p.core(), &[p.dir.join("points.json")], "Points: Delete Points", || p.save_points(&after)).unwrap();
        w.poll(Some(&p.dir));
        assert!(w.take_points().is_empty(), "a command's save is drawn by the command");
        // RD_RESTORE's restore: not marked drawn, but the command said it drew it.
        let newest = history::saves(&p.core())[0].id.clone();
        let applied = history::restore(&p.core(), &newest).unwrap();
        command_drew(&applied.save.id);
        assert!(w.poll(Some(&p.dir)).is_some(), "the restore is still a new save for the rest of the drawing");
        assert!(w.take_points().is_empty(), "its points are the command's");
    }

    /// A surface built from the points that came back is marked out of
    /// date, and a view that projects points names its alignment.
    #[test]
    fn surfaces_built_from_the_points_are_marked_out_of_date() {
        let p = deleted_point_project("pw-surface");
        let store = p.points().unwrap();
        let definition = civil_engine::surface::Definition::Points { groups: vec!["*".into()], breaklines: Vec::new(), contours: Vec::new(), objects: Vec::new(), max_length: 500.0, max_angle: 180.0 };
        let (surface, ..) = civil_engine::surface::SurfaceData::build("Ground", definition, &store).unwrap();
        p.save_surface(&surface).unwrap();
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        let delete = history::saves(&p.core())[0].id.clone();
        history::restore(&p.core(), &delete).unwrap();
        w.poll(Some(&p.dir));
        let fake = Arc::new(Fake::new());
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let out = run(&sender, &p, &w.take_points()).unwrap();
        assert_eq!(out.surfaces, ["Ground"]);
        assert!(civil_engine::surface_state::out_of_date(&p.dir).iter().any(|s| s.name == "Ground"), "marked");
        let log = fake.log.lock().unwrap();
        assert!(log.iter().any(|r| matches!(r, PluginRequest::PushOutput(t) if t.contains("Ground"))), "and named on the command line");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::PushOutput(t) if t.contains("RD_REBUILD"))), "the hint names the button, not the command");
    }
}
