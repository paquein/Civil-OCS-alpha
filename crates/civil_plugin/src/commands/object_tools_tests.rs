//! `RD_MOVE`, `RD_ERASE` and `RD_OFFSET` on a temporary project through a
//! fake host: synthetic data only, nothing outside the test folders is read
//! or written, and no window opens.

use super::*;
use crate::commands::profiles_hunt::with_config;
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::profile::{ProfileData, Pvi, Source};
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
use std::sync::atomic::{AtomicU64, Ordering};

/// Each host is its own tab: `Tag::picked` remembers tags per tab, and the
/// tests' documents reuse the same small handles.
static NEXT_TAB: AtomicU64 = AtomicU64::new(0x0B7E_0000);

struct TestHost {
    tab: u64,
    doc: Document,
    records: HashMap<u64, ExtendedDataRecord>,
    selection: Vec<Handle>,
    undo: Vec<String>,
    infos: Vec<String>,
    errors: Vec<String>,
    started: Vec<Box<dyn InteractiveCommand>>,
}

impl TestHost {
    fn new() -> Self {
        Self {
            tab: NEXT_TAB.fetch_add(1, Ordering::Relaxed),
            doc: Document::new(),
            records: HashMap::new(),
            selection: Vec::new(),
            undo: Vec::new(),
            infos: Vec::new(),
            errors: Vec::new(),
            started: Vec::new(),
        }
    }

    /// The handles carrying a tag of `kind` named `name` (case ignored).
    fn tagged(&self, kind: &str, name: &str) -> Vec<Handle> {
        let mut out: Vec<Handle> = self
            .doc
            .entities()
            .map(|e| e.common().handle)
            .filter(|h| Tag::read(self, *h).is_some_and(|t| t.kind == kind && t.name.eq_ignore_ascii_case(name)))
            .collect();
        out.sort_by_key(|h| u64::from(*h));
        out
    }

    fn hex(&self, kind: &str, name: &str) -> String {
        let h = *self.tagged(kind, name).first().unwrap_or_else(|| panic!("nothing drawn for {kind} '{name}'"));
        format!("#{:X}", u64::from(h))
    }

    /// The least x of the entities tagged `kind`/`name`' lines and texts.
    fn min_xy(&self, kind: &str, name: &str) -> (f64, f64) {
        let (mut x, mut y) = (f64::INFINITY, f64::INFINITY);
        for h in self.tagged(kind, name) {
            let pts: Vec<(f64, f64)> = match self.doc.get_entity(h) {
                Some(EntityType::Line(l)) => vec![(l.start.x, l.start.y), (l.end.x, l.end.y)],
                Some(EntityType::LwPolyline(q)) => q.vertices.iter().map(|v| (v.location.x, v.location.y)).collect(),
                _ => vec![],
            };
            for (px, py) in pts {
                x = x.min(px);
                y = y.min(py);
            }
        }
        (x, y)
    }

    #[track_caller]
    fn ok(&self) {
        assert!(self.errors.is_empty(), "{:?}", self.errors);
    }

    #[track_caller]
    fn refused(&mut self, want: &str) {
        let e = self.errors.pop().unwrap_or_else(|| panic!("no error, wanted {want:?}"));
        assert!(e.contains(want), "{e:?} does not contain {want:?}");
        self.errors.clear();
    }
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn tab_id(&self) -> u64 {
        self.tab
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
    fn add_layer(&mut self, _config: LayerConfig) -> Option<Handle> {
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
    fn remove_entity(&mut self, handle: Handle) -> bool {
        self.records.remove(&u64::from(handle));
        self.doc.remove_entity(handle).is_some()
    }
    fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
        Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
    }
    fn selection(&self) -> Vec<Handle> {
        self.selection.clone()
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
        self.started.push(command);
    }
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
        Box::new(CadDocumentReader(&self.doc))
    }
}

fn reloaded(p: &Project) -> Project {
    Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
}

/// A project with 'Main': 400 m east from (0, 0), drawn, with the design
/// profile 'FG' and the profile view 'V' drawn at (0, 1000).
fn road(tag: &str) -> (Project, TestHost) {
    let p = crate::project::tests::temp_project(tag);
    let mut host = TestHost::new();
    with_config(&p, || super::super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;400,0"));
    host.ok();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(400.0, 104.0)], ..Default::default() }).unwrap();
    let view = crate::pview::ProfileView::new("V", "Main", [0.0, 1000.0]);
    p.save_profile_views(std::slice::from_ref(&view)).unwrap();
    with_config(&p, || super::super::profile::draw_profile_view(&mut host, &p, &view)).unwrap();
    host.undo.clear();
    host.infos.clear();
    (p, host)
}

fn submitted(step: CommandStep) -> String {
    match step {
        CommandStep::Dispatch(line) => line,
        other => panic!("expected a Dispatch, got {other:?}"),
    }
}

// --- RD_MOVE ---

#[test]
fn a_profile_view_moves_its_corner_and_is_redrawn_there() {
    let (p, mut host) = road("objtool-move-view");
    let before = host.min_xy("PVIEW", "V");
    let old = host.tagged("PVIEW", "V");
    assert!(!old.is_empty() && !host.tagged("PROFILE", "FG").is_empty(), "the view and its profile line are drawn");
    // Picked by its profile line: the view moves, with no question.
    let line = host.hex("PROFILE", "FG");
    with_config(&p, || object_move(&mut host, &format!("{line} FROM=10:20 TO=110:70")));
    host.ok();
    assert_eq!(reloaded(&p).profile_views()[0].origin, [100.0, 1050.0], "the corner is saved in the project");
    let after = host.min_xy("PVIEW", "V");
    assert!((after.0 - before.0 - 100.0).abs() < 1e-6 && (after.1 - before.1 - 50.0).abs() < 1e-6, "{before:?} -> {after:?}");
    assert!(old.iter().all(|h| host.doc.get_entity(*h).is_none()), "the old drawing is replaced, not doubled");
    assert_eq!(host.tagged("PVIEW", "V").len(), old.len());
    assert_eq!(host.undo.first().map(String::as_str), Some("Move Object"), "one undo step, opened by the command");
    assert!(host.infos.last().unwrap().contains("moved profile view 'V'"), "{:?}", host.infos.last());

    // A zero move, a line with no destination, and a plain entity are refused.
    let grid = host.hex("PVIEW", "V");
    with_config(&p, || object_move(&mut host, &format!("{grid} FROM=1:1 TO=1:1")));
    host.refused("nothing moved");
    with_config(&p, || object_move(&mut host, &format!("{grid} FROM=1:1")));
    host.refused("Usage: RD_MOVE");
    let plain = host.add_entity(EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_points(
        ocs_plugin_api::host::codec::types::Vector3::new(0.0, 0.0, 0.0),
        ocs_plugin_api::host::codec::types::Vector3::new(1.0, 0.0, 0.0),
    )));
    with_config(&p, || object_move(&mut host, &format!("#{:X} FROM=0:0 TO=1:1", u64::from(plain))));
    host.refused("not an object drawn by Civil-OCS");
    assert_eq!(reloaded(&p).profile_views()[0].origin, [100.0, 1050.0], "no refusal moved anything");
}

fn point(number: u32, n: f64, e: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(50.0 + number as f64), desc: "EP".into(), layer: None }
}

/// The handle of point `number`'s elevation label.
fn point_label(host: &TestHost, number: u32) -> Handle {
    let want = format!("{:.3}", 50.0 + number as f64);
    host.doc
        .entities()
        .find(|e| matches!(e, EntityType::Text(t) if t.value == want))
        .map(|e| e.common().handle)
        .unwrap_or_else(|| panic!("point {number} has no elevation label"))
}

fn points_project(tag: &str) -> (Project, TestHost) {
    let p = crate::project::tests::temp_project(tag);
    let mut host = TestHost::new();
    let store = PointStore { points: vec![point(1, 10.0, 10.0), point(2, 10.0, 10.4), point(3, 80.0, 90.0)], ..Default::default() };
    p.save_points(&store).unwrap();
    super::super::points::draw_points(&mut host, &p, &store, &[]).unwrap();
    host.infos.clear();
    (p, host)
}

#[test]
fn a_point_asks_first_then_moves_its_coordinates() {
    let (p, mut host) = points_project("objtool-move-point");
    let label = format!("#{:X}", u64::from(point_label(&host, 2)));
    // No YES on a typed line: the question is the refusal, and nothing moves.
    with_config(&p, || object_move(&mut host, &format!("{label} FROM=0:0 TO=3:4")));
    host.refused("Move point 2?");
    assert_eq!(reloaded(&p).points().unwrap().get(2).unwrap().easting, 10.4);
    with_config(&p, || object_move(&mut host, &format!("{label} FROM=0:0 TO=3:4 YES")));
    host.ok();
    let store = reloaded(&p).points().unwrap();
    let two = store.get(2).unwrap();
    assert!((two.easting - 13.4).abs() < 1e-9 && (two.northing - 14.0).abs() < 1e-9, "x is easting, y is northing: {two:?}");
    assert_eq!((store.get(1).unwrap().easting, store.get(3).unwrap().northing), (10.0, 80.0), "the point beside it stays");
    // Redrawn at once: its label is found at the new place and names point 2.
    let moved = point_label(&host, 2);
    let EntityType::Text(t) = host.doc.get_entity(moved).unwrap() else { panic!() };
    assert!(t.insertion_point.x > 13.4 && t.insertion_point.x < 15.0, "{:?}", t.insertion_point);

    // A locked point is refused before the question.
    let mut locked = store.clone();
    locked.locked = vec![2];
    p.save_points(&locked).unwrap();
    with_config(&p, || object_move(&mut host, &format!("#{:X} FROM=0:0 TO=1:1 YES", u64::from(moved))));
    host.refused("Point 2 is locked");
}

#[test]
fn an_alignment_asks_first_then_moves_with_what_follows_it() {
    let (p, mut host) = road("objtool-move-align");
    with_config(&p, || super::super::align_offset(&mut host, "5 Main"));
    host.ok();
    p.save_staoff_labels("Main", &[[3.0, 50.0]]).unwrap();
    let main = host.hex("ALIGN", "Main");
    with_config(&p, || object_move(&mut host, &format!("{main} FROM=0:0 TO=30:-20")));
    host.refused("Move alignment 'Main'?");
    assert!(reloaded(&p).alignment("Main").unwrap().coord_geom == p.alignment("Main").unwrap().coord_geom);
    let old_end = Alignment::new(&p.alignment("Main").unwrap()).unwrap().end();
    let old_offset_end = Alignment::new(&p.alignment("Main_offset_5").unwrap()).unwrap().end();

    host.undo.clear();
    let main = host.hex("ALIGN", "Main");
    with_config(&p, || object_move(&mut host, &format!("{main} FROM=0:0 TO=30:-20 YES")));
    host.ok();
    let q = reloaded(&p);
    let a = Alignment::new(&q.alignment("Main").unwrap()).unwrap();
    assert!((a.start.e - 30.0).abs() < 1e-9 && (a.start.n + 20.0).abs() < 1e-9, "{:?}", a.start);
    assert!((a.end().e - old_end.e - 30.0).abs() < 1e-9 && (a.end().n - old_end.n + 20.0).abs() < 1e-9);
    assert!((a.length - 400.0).abs() < 1e-9 && a.sta_start == 0.0, "its shape and stations stay");
    // The offset that follows it is rebuilt beside the new place.
    let off = Alignment::new(&q.alignment("Main_offset_5").unwrap()).unwrap();
    assert!((off.end().e - old_offset_end.e - 30.0).abs() < 1e-6 && (off.end().n - old_offset_end.n + 20.0).abs() < 1e-6, "{:?}", off.end());
    // Its station/offset label went with it, and the drawing shows the new place.
    assert_eq!(q.staoff_labels("Main"), vec![[-17.0, 80.0]]);
    let (x, y) = host.min_xy("ALIGN", "Main");
    assert!((x - 30.0).abs() < 1.0 && y < -15.0, "the linework is redrawn at the new place: {x}, {y}");
    assert_eq!(host.undo.first().map(String::as_str), Some("Move Object"));

    // An offset that follows its parent is not moved on its own.
    let off = host.hex("ALIGN", "Main_offset_5");
    with_config(&p, || object_move(&mut host, &format!("{off} FROM=0:0 TO=1:1 YES")));
    host.refused("follows 'Main'");
}

// --- RD_ERASE ---

#[test]
fn erasing_an_alignment_names_and_takes_what_cannot_be_without_it() {
    let (p, mut host) = road("objtool-erase-align");
    p.save_sample_group(&civil_engine::section::SampleLines::new("SL", "Main")).unwrap();
    p.save_section_views(&[crate::sview::SectionViews::new("Main", "SL", [0.0, 3000.0])]).unwrap();
    let asked = question(&p, Op::Erase, &CivilObject::Alignment("Main".into())).unwrap().unwrap();
    for part in ["Delete alignment 'Main'", "profile 'FG'", "profile view 'V'", "sample lines 'SL'", "section views of 'SL'"] {
        assert!(asked.contains(part), "{asked:?} does not name {part:?}");
    }
    let main = host.hex("ALIGN", "Main");
    // Without YES a typed line deletes nothing.
    with_config(&p, || object_erase(&mut host, &main));
    host.refused("Add YES to the line to confirm");
    assert!(reloaded(&p).alignment("Main").is_ok() && !host.tagged("ALIGN", "Main").is_empty());

    with_config(&p, || object_erase(&mut host, &format!("{main} YES")));
    host.ok();
    let q = reloaded(&p);
    assert!(q.alignment("Main").is_err(), "the alignment is out of the project");
    assert!(p.dir.join("align/deleted/Main.json").is_file(), "and kept in align/deleted/");
    assert!(q.profiles("Main").is_empty() && p.dir.join("profile/Main/deleted").is_dir(), "its profile went to deleted/");
    assert!(q.profile_views().is_empty() && q.section_views().is_empty(), "its view layouts are gone");
    assert!(q.sample_groups("Main").is_empty() && p.dir.join("samplelines/Main/deleted/SL.json").is_file(), "its sample lines are kept in deleted/");
    for (kind, name) in [("ALIGN", "Main"), ("PVIEW", "V"), ("PROFILE", "FG")] {
        assert!(host.tagged(kind, name).is_empty(), "{kind} '{name}' is still drawn");
    }
    assert_eq!(host.undo.first().map(String::as_str), Some("Erase Object"));
}

#[test]
fn erasing_a_view_keeps_its_profiles_and_a_profile_line_deletes_the_profile() {
    let (p, mut host) = road("objtool-erase-view");
    // A second view of the same alignment, to erase by its grid.
    let w = crate::pview::ProfileView::new("W", "Main", [0.0, 2000.0]);
    p.save_profile_views(&[crate::pview::ProfileView::new("V", "Main", [0.0, 1000.0]), w.clone()]).unwrap();
    with_config(&p, || super::super::profile::draw_profile_view(&mut host, &p, &w)).unwrap();
    let grid = host.hex("PVIEW", "W");
    with_config(&p, || object_erase(&mut host, &format!("{grid} YES")));
    host.ok();
    let q = reloaded(&p);
    assert_eq!(q.profile_views().iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["V"]);
    assert_eq!(q.profiles("Main").len(), 1, "the profile stays");
    assert!(host.tagged("PVIEW", "W").is_empty() && !host.tagged("PVIEW", "V").is_empty());
    assert!(host.doc.entities().all(|e| Tag::read(&host, e.common().handle).is_none_or(|t| t.owner.as_deref() != Some("W"))), "W's profile lines went with it");

    // The profile's own line in V: the profile is deleted, the view stays and is redrawn without it.
    let asked = question(&p, Op::Erase, &CivilObject::Profile { view: "V".into(), alignment: "Main".into(), profile: "FG".into() }).unwrap().unwrap();
    assert!(asked.contains("Delete profile 'FG' of 'Main'") && asked.contains("V"), "{asked}");
    let line = host.hex("PROFILE", "FG");
    with_config(&p, || object_erase(&mut host, &format!("{line} YES")));
    host.ok();
    let q = reloaded(&p);
    assert!(q.profiles("Main").is_empty() && q.profile_views().len() == 1);
    assert!(host.tagged("PROFILE", "FG").is_empty() && !host.tagged("PVIEW", "V").is_empty());
}

#[test]
fn erasing_a_point_deletes_that_point_only() {
    let (p, mut host) = points_project("objtool-erase-point");
    let label = format!("#{:X}", u64::from(point_label(&host, 1)));
    with_config(&p, || object_erase(&mut host, &label));
    host.refused("Delete point 1 from the project?");
    with_config(&p, || object_erase(&mut host, &format!("{label} YES")));
    host.ok();
    let numbers: Vec<u32> = reloaded(&p).points().unwrap().points.iter().map(|q| q.number).collect();
    assert_eq!(numbers, [2, 3], "point 2, 0.4 m away, stays");
    assert!(p.dir.join("points/deleted.json").is_file(), "kept as RD_POINTDEL keeps it");
    assert!(host.doc.entities().all(|e| !matches!(e, EntityType::Text(t) if t.value == "51.000")), "its label is gone from the drawing");
}

// --- RD_OFFSET ---

#[test]
fn an_alignment_offset_is_a_new_alignment_with_a_default_name() {
    let (p, mut host) = road("objtool-offset-align");
    let main = host.hex("ALIGN", "Main");
    with_config(&p, || object_offset(&mut host, &format!("L3.5 {main}")));
    host.ok();
    let q = reloaded(&p);
    let off = q.alignment("Main - OFF 1").expect("named by default_name");
    let link = off.offset_of.clone().expect("it follows its parent");
    assert_eq!((link.parent.as_str(), link.offset), ("Main", -3.5));
    // Main runs east, so left is north: the offset lies 3.5 m north.
    let b = Alignment::new(&off).unwrap();
    assert!((b.start.n - 3.5).abs() < 1e-9 && b.start.e.abs() < 1e-9, "{:?}", b.start);
    assert!(!host.tagged("ALIGN", "Main - OFF 1").is_empty(), "drawn at once");
    assert_eq!(host.undo.last().map(String::as_str), Some("Offset Object"));

    // Through a point 6 m to the right (south): the next free number.
    with_config(&p, || object_offset(&mut host, &format!("{main} AT=200:-6")));
    host.ok();
    let two = reloaded(&p).alignment("Main - OFF 2").expect("the next number");
    assert_eq!(two.offset_of.unwrap().offset, 6.0);

    // A profile's DZ on an alignment, a point on the alignment, and a view's grid are refused.
    with_config(&p, || object_offset(&mut host, &format!("{main} DZ=1")));
    host.refused("DZ= is for a profile");
    with_config(&p, || object_offset(&mut host, &format!("{main} AT=200:0")));
    host.refused("not beside 'Main'");
    let grid = host.hex("PVIEW", "V");
    with_config(&p, || object_offset(&mut host, &format!("5 {grid}")));
    host.refused("Pick a profile's own line");
    assert_eq!(reloaded(&p).alignments().len(), 3, "no refusal made an alignment");
}

#[test]
fn a_profile_offset_is_a_new_profile_measured_in_the_view() {
    let (p, mut host) = road("objtool-offset-prof");
    let line = host.hex("PROFILE", "FG");
    // 5 drawing units up in a view drawn at ×10: 0.5 m.
    with_config(&p, || object_offset(&mut host, &format!("{line} FROM=100:1010 AT=180:1015")));
    host.ok();
    let q = reloaded(&p);
    let new = q.profiles("Main").into_iter().find(|f| f.name == "Main - FG 1").expect("named by default_name");
    let link = new.offset_of.clone().expect("it follows the picked profile");
    assert_eq!(link.parent, "FG");
    assert!((link.dz - 0.5).abs() < 1e-9, "{}", link.dz);
    assert!((new.pvis[0].elevation - 100.5).abs() < 1e-9 && (new.pvis[1].elevation - 104.5).abs() < 1e-9);
    // Typed DZ: the next free number, below the parent.
    let line = host.hex("PROFILE", "FG");
    with_config(&p, || object_offset(&mut host, &format!("DZ=-0.25 {line}")));
    host.ok();
    let two = reloaded(&p).profiles("Main").into_iter().find(|f| f.name == "Main - FG 2").expect("the next number");
    assert_eq!(two.offset_of.unwrap().dz, -0.25);
    // A distance, or two picks at the same height, are refused.
    with_config(&p, || object_offset(&mut host, &format!("5 {line}")));
    host.refused("A profile's offset is vertical");
    with_config(&p, || object_offset(&mut host, &format!("{line} FROM=100:1010 AT=180:1010")));
    host.refused("The offset is zero");
    // A typed offset with nothing picked asks for the object, and only that.
    with_config(&p, || object_offset(&mut host, "DZ=1"));
    host.ok();
    let mut pick = host.started.pop().expect("a pick");
    assert!(pick.needs_object_pick() && pick.prompt().contains("Select an alignment or a profile line"));
    assert_eq!(submitted(pick.on_object_pick(Handle::from(0x2Au64), [0.0; 3])), "RD_OFFSET DZ=1 #2A");
}

// --- The interactive ---

#[test]
fn the_pick_the_points_and_the_question_end_in_one_typed_line() {
    let (p, mut host) = road("objtool-interactive");
    // Bare, with nothing selected: the drawing's tags go with the command.
    with_config(&p, || object_move(&mut host, ""));
    host.ok();
    let mut tool = host.started.pop().expect("an interactive");
    assert!(tool.needs_object_pick() && tool.prompt().contains("Select a Civil object"), "{}", tool.prompt());
    assert!(matches!(tool.on_enter(), CommandStep::Cancel), "Enter with nothing picked ends it");

    with_config(&p, || object_move(&mut host, ""));
    let mut tool = host.started.pop().unwrap();
    // A plain entity is not taken: the prompt says why and still asks.
    assert!(matches!(tool.on_object_pick(Handle::from(0xFFFFu64), [0.0; 3]), CommandStep::NeedPoint));
    assert!(tool.needs_object_pick() && tool.prompt().contains("not an object drawn by Civil-OCS"), "{}", tool.prompt());
    // The alignment: base point, destination, then the question.
    let main = host.tagged("ALIGN", "Main")[0];
    assert!(matches!(tool.on_object_pick(main, [5.0, 0.0, 0.0]), CommandStep::NeedPoint));
    assert!(!tool.needs_object_pick() && tool.prompt().contains("alignment 'Main': pick the base point"), "{}", tool.prompt());
    assert!(matches!(tool.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
    assert!(tool.prompt().contains("pick the destination"));
    assert_eq!(tool.on_cursor_move([4.0, 6.0, 0.0]).len(), 1, "a rubber band from the base point");
    assert!(matches!(tool.on_point([4.0, 6.0, 0.0]), CommandStep::NeedPoint), "an alignment asks before it moves");
    let asked = tool.prompt();
    assert!(asked.contains("Move alignment 'Main'?") && asked.contains("profile 'FG'") && asked.ends_with("Enter = Yes, Esc = No:"), "{asked}");
    assert!(matches!(tool.on_point([9.0, 9.0, 0.0]), CommandStep::NeedPoint), "a click is not an answer");
    assert_eq!(submitted(tool.on_enter()), format!("RD_MOVE #{:X} FROM=1:2 TO=4:6 YES", u64::from(main)));

    // A profile view has no question: the destination dispatches.
    with_config(&p, || object_move(&mut host, ""));
    let mut tool = host.started.pop().unwrap();
    let grid = host.tagged("PVIEW", "V")[0];
    tool.on_object_pick(grid, [0.0; 3]);
    tool.on_point([0.0, 0.0, 0.0]);
    assert_eq!(submitted(tool.on_point([10.0, -5.0, 0.0])), format!("RD_MOVE #{:X} FROM=0:0 TO=10:-5 YES", u64::from(grid)));

    // Erase: the pick, then the question naming what goes.
    with_config(&p, || object_erase(&mut host, ""));
    let mut tool = host.started.pop().unwrap();
    tool.on_object_pick(main, [0.0; 3]);
    assert!(tool.prompt().contains("Delete alignment 'Main' from the project?") && tool.prompt().contains("profile view 'V'"), "{}", tool.prompt());
    assert_eq!(submitted(tool.on_enter()), format!("RD_ERASE #{:X} YES", u64::from(main)));

    // Offset: the pick point is where a profile's offset is measured from.
    with_config(&p, || object_offset(&mut host, ""));
    let mut tool = host.started.pop().unwrap();
    assert!(tool.prompt().contains("Select an alignment or a profile line"));
    tool.on_object_pick(grid, [0.0; 3]);
    assert!(tool.needs_object_pick() && tool.prompt().contains("Pick a profile's own line"), "the grid is refused: {}", tool.prompt());
    let line = host.tagged("PROFILE", "FG")[0];
    tool.on_object_pick(line, [100.0, 1010.0, 0.0]);
    assert!(tool.prompt().contains("pick a point the new one goes through"), "{}", tool.prompt());
    assert_eq!(submitted(tool.on_point([150.0, 1015.0, 0.0])), format!("RD_OFFSET #{:X} FROM=100:1010 AT=150:1015", u64::from(line)));
}

#[test]
fn a_selected_object_is_used_and_takes_over_the_hosts_verbs() {
    let (p, mut host) = road("objtool-selected");
    // The whole view selected (as whole-object selection leaves it).
    let mut view = host.tagged("PVIEW", "V");
    view.extend(host.tagged("PROFILE", "FG"));
    host.selection = view.clone();
    assert_eq!(with_config(&p, || object_verb(&mut host, "MOVE")), Some("RD_MOVE"));
    assert_eq!(with_config(&p, || object_verb(&mut host, "_ERASE")), Some("RD_ERASE"));
    assert_eq!(with_config(&p, || object_verb(&mut host, "OFFSET")), None, "a view can't be offset: the host's OFFSET stays");
    assert_eq!(with_config(&p, || object_verb(&mut host, "LINE")), None);
    // Bare RD_MOVE goes straight to the base point, with no pick.
    with_config(&p, || object_move(&mut host, ""));
    host.ok();
    let tool = host.started.pop().unwrap();
    assert!(!tool.needs_object_pick() && tool.prompt().contains("profile view 'V': pick the base point"), "{}", tool.prompt());

    // The alignment alone: OFFSET is ours too.
    host.selection = host.tagged("ALIGN", "Main");
    assert_eq!(with_config(&p, || object_verb(&mut host, "OFFSET")), Some("RD_OFFSET"));
    with_config(&p, || object_erase(&mut host, ""));
    let mut tool = host.started.pop().unwrap();
    assert!(tool.prompt().contains("Delete alignment 'Main'") && !tool.needs_object_pick(), "{}", tool.prompt());
    assert_eq!(submitted(tool.on_enter()), format!("RD_ERASE #{:X} YES", u64::from(host.selection[0])));

    // Two objects, a plain entity among them, or nothing: the host keeps its own commands.
    let mut mixed = host.tagged("ALIGN", "Main");
    mixed.push(view[0]);
    host.selection = mixed;
    assert_eq!(with_config(&p, || object_verb(&mut host, "ERASE")), None);
    let plain = host.add_entity(EntityType::Line(ocs_plugin_api::host::codec::entities::Line::from_points(
        ocs_plugin_api::host::codec::types::Vector3::new(0.0, 0.0, 0.0),
        ocs_plugin_api::host::codec::types::Vector3::new(1.0, 0.0, 0.0),
    )));
    host.selection = vec![host.tagged("ALIGN", "Main")[0], plain];
    assert_eq!(with_config(&p, || object_verb(&mut host, "ERASE")), None);
    host.selection.clear();
    assert_eq!(with_config(&p, || object_verb(&mut host, "MOVE")), None);
    // A refusal known at the start is said at once, with no prompt opened.
    host.selection = host.tagged("ALIGN", "Main");
    p.save_corridor(&civil_engine::corridor::CorridorData {
        name: "Road".into(),
        alignment: "Main".into(),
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
    with_config(&p, || object_erase(&mut host, ""));
    host.refused("used by corridor Road");
    assert!(host.started.is_empty());
}

#[test]
fn a_large_selection_is_read_at_both_ends_and_evenly_between() {
    let all: Vec<Handle> = (1..=5000u64).map(Handle::from).collect();
    let read = sampled(&all);
    assert_eq!(read.len(), SELECTION_SAMPLE);
    assert_eq!((u64::from(read[0]), u64::from(*read.last().unwrap())), (1, 5000));
    assert!(read.windows(2).all(|w| u64::from(w[0]) < u64::from(w[1])), "no handle twice");
    assert_eq!(sampled(&all[..40]).len(), 40, "a small selection is read whole");
}

#[test]
fn points_selected_together_are_one_object_only_when_they_are_one_point() {
    let (p, mut host) = points_project("objtool-selected-points");
    let one = point_label(&host, 1);
    let two = point_label(&host, 2);
    host.selection = vec![one];
    assert_eq!(with_config(&p, || object_verb(&mut host, "ERASE")), Some("RD_ERASE"));
    with_config(&p, || object_erase(&mut host, ""));
    let tool = host.started.pop().unwrap();
    assert!(tool.prompt().contains("Delete point 1 from the project?"), "{}", tool.prompt());
    host.selection = vec![one, two];
    assert_eq!(with_config(&p, || object_verb(&mut host, "ERASE")), None, "two points are not one object");
}

#[test]
fn the_toggle_switches_and_is_saved_per_machine() {
    let p = crate::project::tests::temp_project("objtool-toggle");
    let mut host = TestHost::new();
    let select = objsel::ObjectSelect::new();
    with_config(&p, || {
        assert!(!select.enabled() && !Settings::load().select_object, "off until asked for");
        objsel::command(&select, &mut host, "");
        assert!(select.enabled() && Settings::load().select_object, "bare switches it on and saves it");
        assert!(host.infos.last().unwrap().contains("is ON"));
        assert_eq!(Settings::load().current_project.as_deref(), Some("P"), "the rest of the settings stay");
        objsel::command(&select, &mut host, "on");
        assert!(select.enabled());
        objsel::command(&select, &mut host, "OFF");
        assert!(!select.enabled() && !Settings::load().select_object);
        objsel::command(&select, &mut host, "maybe");
        assert!(host.errors.pop().unwrap().contains("use ON or OFF") && !select.enabled());
        // A new session reads it back.
        objsel::command(&select, &mut host, "ON");
        let next = objsel::ObjectSelect::new();
        next.load(&mut host);
        assert!(next.enabled());
    });
}

/// `RD_EDIT`: one verb opens each object's own editor; a dialog editor is
/// never asked for after a pick, and an object with no one editor says
/// where its tools are.
#[test]
fn edit_opens_each_objects_own_editor() {
    let (p, mut host) = road("objtool-edit");
    let ed = |obj: CivilObject, picked: bool| editor_of(&p, &obj, picked);
    assert_eq!(ed(CivilObject::Alignment("Main".into()), true), Ok(("RD_ALIGNWINDOW", "Main".into())));
    assert_eq!(ed(CivilObject::ProfileView("V".into()), true), Ok(("RD_PROFWINDOW", "Main".into())), "a view opens its alignment's profile");
    assert_eq!(ed(CivilObject::Corridor("Road".into()), false), Ok(("RD_CORREDIT", "Road".into())));
    let group = CivilObject::SampleLines { alignment: "Main".into(), group: "SL".into() };
    assert_eq!(ed(group.clone(), false), Ok(("RD_SLEDIT", "Main/SL".into())), "selected: the settings dialog");
    assert_eq!(ed(group, true), Ok(("RD_SECTIONWINDOW", "Main".into())), "picked: a window, since no dialog may follow a pick");
    assert_eq!(ed(CivilObject::SectionViews { alignment: "Main".into(), group: "SL".into() }, false), Ok(("RD_SECTIONWINDOW", "Main".into())));
    assert!(ed(CivilObject::Surface("EG".into()), false).unwrap_err().contains("RD_SURFSTYLE"));
    // Bare with nothing selected: it asks for the object.
    with_config(&p, || object_edit(&mut host, ""));
    host.ok();
    assert_eq!(host.started.last().unwrap().prompt(), "RD_EDIT  Edit Object \u{2013} Select the Civil object to edit:");
    with_config(&p, || object_edit(&mut host, "FAST=yes"));
    host.refused("takes no options");
}
