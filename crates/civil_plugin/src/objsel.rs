//! Whole-object selection (`RD_SELECTOBJECT`): while it is on, picking any
//! piece of a Civil object selects every entity of that object.
//!
//! A Civil object is plain entities carrying the same `CIVIL` tag (data
//! lives in the project folder, not the drawing), so "the object" is every
//! entity whose tag names it: an alignment's linework, labels, ticks and PI
//! marks; a profile view's grid, texts and the profile lines it drew; a
//! sample line group; a surface; a corridor. The project's points all share
//! one tag, so one point is told from the next by building its marker and
//! labels again from the project and matching them to what is drawn.
//!
//! A corridor is the exception (user, 2026-11-20): selected whole, the host
//! put a grip on every vertex of every feature line, section and label, and
//! the region grips were lost among thousands. A corridor drawn with its
//! regions is selected **by its region tints** instead: the solid hatches
//! on `C-CORR-RGN`, one per region, which cover its whole footprint. They
//! are associative, so the host shows one round grip at the middle of each
//! (`src/entities/hatch.rs`, `Grippable for Hatch`), and the plugin's
//! region grips show whatever is selected. The piece that was picked (a
//! feature line, a label, the composer's highlight) leaves the selection.
//! Every command that reads the selection finds the corridor by the tints'
//! `CIVIL` tag, which is the same tag every other piece carries. A corridor
//! drawn without regions has no tints and is selected whole, as before.
//!
//! The host reports a selection change with `SelectionChangedV4` and takes
//! a new one with `SetSelection`. The notification arrives in
//! `on_notification`, which has no [`HostApi`], and a blocking request on
//! the runner's thread can deadlock with a command dispatch (see
//! [`crate::panels`]), so the reads and the `SetSelection` run on a worker
//! thread through the tab's request sender.
//!
//! `SetSelection` makes the host send `SelectionChangedV4` again, with the
//! grown selection. Three things stop that from looping: the set this
//! module last sent is remembered and its echo is ignored; a selection that
//! already holds every entity of its objects grows to itself, so nothing is
//! sent; and a selection of two or more entities that is a subset of the
//! last one sent (the user took a piece out with Shift) is left alone.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};

use ocs_plugin_api::host::{EntityPage, EntityType, Handle, HostApi, HostNotification, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::draw::{self, Tag};
use crate::project::{Project, Settings};

/// The tag kind every drawn point carries.
pub(crate) const POINTS_KIND: &str = "POINTS";
/// The tag kind of a drawn corridor's entities.
const CORRIDOR_KIND: &str = "CORR";

/// A selection larger than this is not grown: reading it is one host
/// request, and a selection that size is already a window, not a pick.
const MAX_SELECTION: usize = 20_000;
/// At most this many different objects are completed in one selection.
const MAX_OBJECTS: usize = 32;
/// The size of the biggest entity among `entities` and `biggest`, measured
/// as [`draw::tagged_on_layers`] measures a page (every 8th and the last):
/// what [`draw::next_page_limit`] sizes the next page from, so that no page
/// outgrows the one message the host answers in.
pub(crate) fn biggest_entity(entities: &[EntityType], biggest: usize) -> usize {
    let n = entities.len();
    entities
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 8 == 0 || i + 1 == n)
        .map(|(_, e)| serde_json::to_vec(e).map_or(0, |b| b.len()))
        .fold(biggest, usize::max)
}

/// Which Civil object a tag belongs to. A profile's lines in a profile view
/// (`PROFILE`, owned by the view) are part of that view.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ObjectKey {
    pub kind: String,
    /// The object's name, lower case (tags match ignoring case).
    pub name: String,
}

impl ObjectKey {
    /// The object `tag` is a piece of. `None` for a point: all points share
    /// one tag, and which point it is comes from the entity's geometry.
    pub fn of(tag: &Tag) -> Option<Self> {
        if tag.kind == POINTS_KIND {
            return None;
        }
        Some(match (&tag.owner, tag.kind.as_str()) {
            (Some(view), "PROFILE") => Self { kind: "PVIEW".into(), name: view.to_lowercase() },
            _ => Self { kind: tag.kind.clone(), name: tag.name.to_lowercase() },
        })
    }

    /// Whether an entity tagged `tag` is a piece of this object.
    pub fn holds(&self, tag: &Tag) -> bool {
        Self::of(tag).as_ref() == Some(self)
    }

    /// The layer patterns the object's entities are on, for the host's
    /// query (`*` ends a name prefix). Empty: any layer. Reading only the
    /// object's own layer family keeps a pick on an alignment from paging
    /// through a drawn surface's triangles.
    pub fn layers(&self) -> &'static [&'static str] {
        match self.kind.as_str() {
            "ALIGN" => &["C-ALIGN*"],
            "PVIEW" | "PROFILE" => &["C-PROF*"],
            "SAMP" | "SVIEW" | "PSECT" => &["C-SECT*"],
            "SURF" => &["C-TOPO*", "C-SURF*"],
            "SUPERVIEW" => &["C-SUPER*"],
            "MASSHAUL" => &["C-MASS*"],
            "VFRAME" => &["C-VFRM*"],
            "GRAD" => &["C-GRAD*"],
            // A corridor's feature lines can be on any layer a code style
            // names, and the rest are small: read every tagged entity.
            _ => &[],
        }
    }
}

/// What tells two drawn entities apart for matching a point's marker and
/// labels: the variant, its defining coordinates and, for a text, its value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shape {
    kind: u8,
    coords: Vec<f64>,
    text: String,
}

impl Shape {
    /// `None` for an entity kind a point is never drawn with.
    pub fn of(e: &EntityType) -> Option<Self> {
        let (kind, coords, text) = match e {
            EntityType::Line(l) => (0, vec![l.start.x, l.start.y, l.end.x, l.end.y], String::new()),
            EntityType::Circle(c) => (1, vec![c.center.x, c.center.y, c.radius], String::new()),
            EntityType::Solid(s) => (2, vec![s.first_corner.x, s.first_corner.y, s.fourth_corner.x, s.fourth_corner.y], String::new()),
            EntityType::Text(t) => (3, vec![t.insertion_point.x, t.insertion_point.y], t.value.clone()),
            _ => return None,
        };
        Some(Self { kind, coords, text })
    }

    /// The first point of the shape (drawing x, y).
    pub fn anchor(&self) -> (f64, f64) {
        (self.coords[0], self.coords[1])
    }

    /// The same entity, to a tenth of a millimetre.
    pub fn same(&self, other: &Shape) -> bool {
        self.kind == other.kind
            && self.text == other.text
            && self.coords.len() == other.coords.len()
            && self.coords.iter().zip(&other.coords).all(|(a, b)| (a - b).abs() <= 1e-4)
    }

    fn extend_box(&self, b: &mut [f64; 4]) {
        for xy in self.coords.chunks_exact(2) {
            b[0] = b[0].min(xy[0]);
            b[1] = b[1].min(xy[1]);
            b[2] = b[2].max(xy[0]);
            b[3] = b[3].max(xy[1]);
        }
    }
}

/// How many of the nearest points are built again to find a drawn entity's.
const POINT_CANDIDATES: usize = 12;

/// The number of the project point a drawn `POINTS` entity belongs to, with
/// the shapes that point draws: the nearest points to the entity are built
/// again as `RD_POINTDRAW` builds them and compared with it. `None` when no
/// point draws it (the drawing is older than the project's points).
pub(crate) fn point_of_shape(p: &Project, shape: &Shape) -> Option<(u32, Vec<Shape>)> {
    let store = p.points().ok()?;
    let drawer = crate::commands::PointDrawer::new(p, &store).ok()?;
    let (x, y) = shape.anchor();
    let mut near: Vec<(f64, &civil_engine::points::CogoPoint)> = store.points.iter().map(|q| ((q.easting - x).hypot(q.northing - y), q)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, q) in near.into_iter().take(POINT_CANDIDATES) {
        let Some(drawn) = drawer.entities(q) else { continue };
        let shapes: Vec<Shape> = drawn.iter().filter_map(Shape::of).collect();
        if shapes.iter().any(|s| s.same(shape)) {
            return Some((q.number, shapes));
        }
    }
    None
}


fn tag_of(e: &EntityType) -> Option<Tag> {
    e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record)
}

/// The `CIVIL`-tagged entities a query selects, page by page, each page
/// sized from the entities seen so far.
fn query(sender: &dyn PluginRequestSender, mut filter: serde_json::Value) -> Result<Vec<EntityType>, String> {
    let mut out = Vec::new();
    let mut offset = 0u64;
    let (mut limit, mut biggest) = (draw::next_page_limit(0, 0), 0usize);
    loop {
        filter["xdata_app"] = serde_json::json!(draw::XDATA_APP);
        filter["offset"] = serde_json::json!(offset);
        filter["limit"] = serde_json::json!(limit);
        match sender.request(PluginRequest::QueryEntities { query: filter.to_string() }).map_err(|e| e.to_string())? {
            PluginResponse::EntityPage(Ok(EntityPage { entities, next_offset, .. })) => {
                let empty = entities.is_empty();
                biggest = biggest_entity(&entities, biggest);
                limit = draw::next_page_limit(biggest, limit);
                out.extend(entities);
                match next_offset {
                    Some(next) if next > offset && !empty => offset = next,
                    _ => break,
                }
            }
            PluginResponse::EntityPage(Err(e)) => return Err(e),
            other => return Err(format!("unexpected answer reading the drawing: {other:?}")),
        }
    }
    Ok(out)
}

/// The `CIVIL` tags of the entities `handles` name: one read, of those
/// entities only.
pub(crate) fn tags_of(sender: &dyn PluginRequestSender, handles: &[Handle]) -> Result<Vec<Tag>, String> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    let hex: Vec<String> = handles.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
    Ok(query(sender, serde_json::json!({ "handles": hex }))?.iter().filter_map(tag_of).collect())
}

/// [`tags_of`] with each tag's entity: the selected entities that carry a
/// `CIVIL` tag.
pub(crate) fn tagged_of(sender: &dyn PluginRequestSender, handles: &[Handle]) -> Result<Vec<(Handle, Tag)>, String> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    let hex: Vec<String> = handles.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
    Ok(query(sender, serde_json::json!({ "handles": hex }))?.iter().filter_map(|e| Some((e.common().handle, tag_of(e)?))).collect())
}

/// Whether `e` is a region tint of a drawn corridor: a hatch on the
/// region layer (the boundary lines and bars there are not).
pub(crate) fn is_region_tint(e: &EntityType) -> bool {
    matches!(e, EntityType::Hatch(_)) && e.common().layer.eq_ignore_ascii_case(crate::corrstyle::LAYER_CORR_RGN)
}

/// The object a picked entity stands for: its tag's, and for the composer's
/// region highlight (which lies over the region and takes the click) the
/// corridor it highlights.
fn picked_key(tag: &Tag) -> Option<ObjectKey> {
    if tag.kind == crate::region_live_watch::KIND {
        return Some(ObjectKey { kind: CORRIDOR_KIND.into(), name: tag.name.to_lowercase() });
    }
    ObjectKey::of(tag)
}

/// Every entity of object `key` in the drawing, with whether it is a
/// region tint.
fn object_handles(sender: &dyn PluginRequestSender, key: &ObjectKey) -> Result<Vec<(Handle, bool)>, String> {
    let mut out = Vec::new();
    let mut read = |filter: serde_json::Value| -> Result<(), String> {
        for e in query(sender, filter)? {
            if tag_of(&e).is_some_and(|t| key.holds(&t)) {
                out.push((e.common().handle, is_region_tint(&e)));
            }
        }
        Ok(())
    };
    match key.layers() {
        [] => read(serde_json::json!({}))?,
        layers => {
            for layer in layers {
                read(serde_json::json!({ "layer": layer }))?;
            }
        }
    }
    Ok(out)
}

/// The region tints of corridor `key`: one read of the region layer.
fn corridor_tints(sender: &dyn PluginRequestSender, key: &ObjectKey) -> Result<Vec<Handle>, String> {
    let on_layer = query(sender, serde_json::json!({ "layer": crate::corrstyle::LAYER_CORR_RGN }))?;
    Ok(on_layer.iter().filter(|e| is_region_tint(e) && tag_of(e).is_some_and(|t| key.holds(&t))).map(|e| e.common().handle).collect())
}

/// Every drawn entity of the point that draws `shapes`: the tagged point
/// entities inside the shapes' box that match one of them.
fn point_handles(sender: &dyn PluginRequestSender, shapes: &[Shape]) -> Result<Vec<Handle>, String> {
    let mut b = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for s in shapes {
        s.extend_box(&mut b);
    }
    if !b.iter().all(|v| v.is_finite()) {
        return Ok(Vec::new());
    }
    // A text's box runs right of its insertion point; a margin of the box's
    // own size is plenty for the host's "boxes touch" test.
    let pad = (b[2] - b[0]).max(b[3] - b[1]).max(1e-3);
    let bounds = serde_json::json!([b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad]);
    let found = query(sender, serde_json::json!({ "bounds": bounds }))?;
    Ok(found
        .iter()
        .filter(|e| tag_of(e).is_some_and(|t| t.kind == POINTS_KIND))
        .filter(|e| Shape::of(e).is_some_and(|s| shapes.iter().any(|w| w.same(&s))))
        .map(|e| e.common().handle)
        .collect())
}

/// The selection `handles` made whole Civil objects: the handles as they
/// are, then the missing entities of every object one of them is a piece
/// of. A corridor drawn with its regions is the exception: it becomes its
/// region tints alone, and its other picked pieces leave the selection (see
/// the module notes). `None` when that changes nothing (no Civil object
/// picked, or each already selected as it should be). `project` is asked
/// for only when a point is picked.
pub(crate) fn expand(sender: &dyn PluginRequestSender, handles: &[Handle], project: &dyn Fn() -> Option<Project>) -> Result<Option<Vec<Handle>>, String> {
    if handles.is_empty() || handles.len() > MAX_SELECTION {
        return Ok(None);
    }
    let hex: Vec<String> = handles.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
    let picked = query(sender, serde_json::json!({ "handles": hex }))?;
    let mut keys: Vec<ObjectKey> = Vec::new();
    // Each picked piece of an object: its handle, its object in `keys`,
    // and whether it is a region tint.
    let mut pieces: Vec<(u64, usize, bool)> = Vec::new();
    let mut point_shapes: Vec<Shape> = Vec::new();
    for e in &picked {
        let Some(tag) = tag_of(e) else { continue };
        match picked_key(&tag) {
            Some(key) => {
                let at = match keys.iter().position(|k| *k == key) {
                    Some(at) => at,
                    None if keys.len() < MAX_OBJECTS => {
                        keys.push(key);
                        keys.len() - 1
                    }
                    None => continue,
                };
                pieces.push((u64::from(e.common().handle), at, is_region_tint(e)));
            }
            None => point_shapes.extend(Shape::of(e)),
        }
    }
    let mut have: HashSet<u64> = handles.iter().map(|h| u64::from(*h)).collect();
    let mut out = handles.to_vec();
    let mut drop: HashSet<u64> = HashSet::new();
    let mut add = |found: Vec<Handle>| {
        for h in found {
            if have.insert(u64::from(h)) {
                out.push(h);
            }
        }
    };
    for (at, key) in keys.iter().enumerate() {
        if key.kind == CORRIDOR_KIND {
            // Its tints are all on the region layer: read that alone. Only
            // a corridor drawn without them needs every tagged entity.
            let tints = corridor_tints(sender, key)?;
            if !tints.is_empty() {
                // Its tints stand for it; the pieces picked go.
                drop.extend(pieces.iter().filter(|p| p.1 == at && !p.2).map(|p| p.0));
                add(tints);
                continue;
            }
        }
        add(object_handles(sender, key)?.into_iter().map(|f| f.0).collect());
    }
    if !point_shapes.is_empty() {
        if let Some(p) = project() {
            // One build per point: a picked label and its marker name the
            // same point.
            let mut done: Vec<u32> = Vec::new();
            for shape in point_shapes.iter().take(MAX_OBJECTS) {
                let Some((number, shapes)) = point_of_shape(&p, shape) else { continue };
                if done.contains(&number) {
                    continue;
                }
                done.push(number);
                add(point_handles(sender, &shapes)?);
            }
        }
    }
    let grown = out.len() > handles.len();
    out.retain(|h| !drop.contains(&u64::from(*h)));
    Ok((grown || !drop.is_empty()).then_some(out))
}

/// What a selection change asks for.
#[derive(Debug, PartialEq, Eq)]
enum Decision {
    /// Nothing to do, and nothing to remember.
    Forget,
    /// The echo of the selection this module set: ignore it.
    Echo,
    /// The user took pieces out of what was set: leave it, and remember it.
    Shrunk,
    /// Grow it to whole objects.
    Grow,
}

fn decide(last: &BTreeSet<u64>, handles: &[Handle]) -> Decision {
    if handles.is_empty() {
        return Decision::Forget;
    }
    let now: BTreeSet<u64> = handles.iter().map(|h| u64::from(*h)).collect();
    if now == *last {
        Decision::Echo
    } else if now.len() > 1 && now.is_subset(last) {
        // One entity left of a larger set is a fresh click on a piece of
        // the same object (a host that replaces the selection on a click),
        // far more often than everything else taken out with Shift.
        Decision::Shrunk
    } else {
        Decision::Grow
    }
}

struct Job {
    generation: u64,
    handles: Vec<Handle>,
    sender: Arc<dyn PluginRequestSender>,
}

#[derive(Default)]
struct State {
    tab: Option<u64>,
    sender: Option<Arc<dyn PluginRequestSender>>,
    /// The selection last sent to the host (or what the user cut it to).
    last: BTreeSet<u64>,
    /// Counts selection changes: a job older than the latest is dropped.
    generation: u64,
    jobs: Option<Sender<Job>>,
}

/// The toggle and the worker that completes selections.
#[derive(Clone)]
pub struct ObjectSelect {
    on: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

impl ObjectSelect {
    pub fn new() -> Self {
        Self { on: Arc::new(AtomicBool::new(false)), state: Arc::new(Mutex::new(State::default())) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// At plugin load: the saved toggle, and the first tab.
    pub fn load(&self, host: &mut dyn HostApi) {
        self.on.store(Settings::load().select_object, Ordering::Relaxed);
        self.bind(host);
    }

    pub fn enabled(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Follow the running command's tab and its request sender.
    pub fn bind(&self, host: &mut dyn HostApi) {
        let tab = host.tab_id();
        let sender: Option<Arc<dyn PluginRequestSender>> = host.plugin_request_sender().map(Arc::from);
        let mut st = self.lock();
        if st.tab != Some(tab) {
            // Another drawing: its handles are other entities, and a request
            // still in flight for the old tab may never return, so the old
            // worker is retired with its queue.
            st.last.clear();
            st.jobs = None;
            st.generation = st.generation.wrapping_add(1);
        }
        st.tab = Some(tab);
        st.sender = sender;
    }

    /// Turn the mode on or off without saving it (the command saves).
    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
        if !on {
            let mut st = self.lock();
            st.last.clear();
            st.generation = st.generation.wrapping_add(1);
        }
    }

    pub fn on_notification(&self, notification: &HostNotification) {
        match notification {
            HostNotification::SelectionChangedV4 { tab_id, handles } => {
                if self.lock().tab.is_some_and(|t| t != *tab_id) {
                    return;
                }
                self.selection_changed(handles);
            }
            // API 22 and later: sent INSTEAD OF the handle lists (see
            // `notif`); the handles are read off this thread.
            HostNotification::SelectionChangedDigest { tab_id, revision, count } => {
                let (tab, sender) = {
                    let st = self.lock();
                    (st.tab, st.sender.clone())
                };
                if tab.is_some_and(|t| t != *tab_id) || !self.enabled() {
                    return;
                }
                let select = self.clone();
                crate::notif::selection(crate::notif::Consumer::Select, sender, *tab_id, *revision, *count, Box::new(move |handles| select.selection_changed(handles)));
            }
            // The tab-less form is only safe when no tab is bound (as the
            // panels read it).
            HostNotification::SelectionChanged { handles } => {
                if self.lock().tab.is_none() {
                    self.selection_changed(handles);
                }
            }
            HostNotification::DocumentTabClosed { tab_id } | HostNotification::DocumentOpened { tab_id } => {
                let mut st = self.lock();
                if st.tab == Some(*tab_id) {
                    st.last.clear();
                    st.generation = st.generation.wrapping_add(1);
                    if matches!(notification, HostNotification::DocumentTabClosed { .. }) {
                        st.tab = None;
                        st.sender = None;
                        st.jobs = None;
                    }
                }
            }
            _ => {}
        }
    }

    fn selection_changed(&self, handles: &[Handle]) {
        if !self.enabled() {
            return;
        }
        let mut st = self.lock();
        match decide(&st.last, handles) {
            Decision::Forget => {
                st.last.clear();
                st.generation = st.generation.wrapping_add(1);
            }
            Decision::Echo => {}
            Decision::Shrunk => {
                st.last = handles.iter().map(|h| u64::from(*h)).collect();
                st.generation = st.generation.wrapping_add(1);
            }
            Decision::Grow => {
                let Some(sender) = st.sender.clone() else { return };
                st.generation = st.generation.wrapping_add(1);
                let job = Job { generation: st.generation, handles: handles.to_vec(), sender };
                let jobs = match &st.jobs {
                    Some(jobs) => jobs.clone(),
                    None => {
                        let jobs = spawn_worker(&self.state, &self.on);
                        st.jobs = Some(jobs.clone());
                        jobs
                    }
                };
                if jobs.send(job).is_err() {
                    st.jobs = None;
                }
            }
        }
    }
}

fn spawn_worker(state: &Arc<Mutex<State>>, on: &Arc<AtomicBool>) -> Sender<Job> {
    let (jobs, work) = mpsc::channel();
    let (state, on) = (Arc::clone(state), Arc::clone(on));
    let _ = std::thread::Builder::new().name("civil-select".into()).spawn(move || run_jobs(state, on, work));
    jobs
}

fn run_jobs(state: Arc<Mutex<State>>, on: Arc<AtomicBool>, work: Receiver<Job>) {
    while let Ok(mut job) = work.recv() {
        // Only the latest selection matters.
        while let Ok(newer) = work.try_recv() {
            job = newer;
        }
        let current = |job: &Job| on.load(Ordering::Relaxed) && state.lock().unwrap_or_else(|e| e.into_inner()).generation == job.generation;
        if !current(&job) {
            continue;
        }
        let sender = Arc::clone(&job.sender);
        let grown = expand(sender.as_ref(), &job.handles, &|| crate::project::current_via_sender(sender.as_ref()));
        let Ok(Some(handles)) = grown else { continue };
        {
            // Remembered before it is sent: the host's echo may arrive
            // before the request returns.
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if st.generation != job.generation || !on.load(Ordering::Relaxed) {
                continue;
            }
            st.last = handles.iter().map(|h| u64::from(*h)).collect();
        }
        let sent = sender.request(PluginRequest::SetSelection { handles });
        if !matches!(sent, Ok(PluginResponse::SelectionResult(Ok(())))) {
            // Refused (an entity went away meanwhile): nothing was set.
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            if st.generation == job.generation {
                st.last.clear();
            }
        }
    }
}

/// `RD_SELECTOBJECT [ON|OFF]`: turn whole-object selection on or off (bare:
/// the other way), and save it in this machine's settings.
pub fn command(select: &ObjectSelect, host: &mut dyn HostApi, args: &str) {
    let on = match args.trim().to_ascii_uppercase().as_str() {
        "" => !select.enabled(),
        "ON" | "1" | "YES" => true,
        "OFF" | "0" | "NO" => false,
        other => {
            host.push_error(&format!("Civil-OCS: RD_SELECTOBJECT {other}: use ON or OFF (bare switches it)."));
            return;
        }
    };
    select.set(on);
    let mut settings = Settings::load();
    settings.select_object = on;
    let saved = settings.save();
    host.push_info(&crate::commands::say_the_buttons(&format!(
        "Civil-OCS: whole-object selection is {}.{}",
        if on {
            "ON: picking any piece of a Civil object selects all of it, and MOVE, ERASE and OFFSET on it act on the project (RD_MOVE, RD_ERASE, RD_OFFSET)"
        } else {
            "OFF"
        },
        match saved {
            Ok(()) => String::new(),
            Err(e) => format!(" It could not be saved for the next session: {e}"),
        }
    )));
}

/// `RD_SELECTCIVIL`: grow the current selection, once, to the whole Civil
/// objects its pieces belong to (an alignment with its labels, a profile
/// view with its grid, a point with its labels...), whatever
/// `RD_SELECTOBJECT` is set to. For "select a piece, then make it the whole
/// object" without switching the ribbon toggle on and off (user, 2026-11-13).
pub fn select_civil(host: &mut dyn HostApi) {
    let handles = host.selection();
    if handles.is_empty() {
        host.push_error("Civil-OCS: RD_SELECTCIVIL: select a piece of a Civil object first, then run it.");
        return;
    }
    let Some(sender) = host.plugin_request_sender() else {
        host.push_error("Civil-OCS: RD_SELECTCIVIL: this Open CAD Studio cannot read the drawing for it.");
        return;
    };
    let grown = expand(sender.as_ref(), &handles, &|| crate::project::current_via_sender(sender.as_ref()));
    match grown {
        Ok(Some(all)) => {
            // A corridor is selected by its region tints alone, so the
            // selection can come out smaller than it went in.
            let said = match all.len().checked_sub(handles.len()) {
                Some(added) if added > 0 => format!("selected the whole Civil objects: {added_more_entities}.", added_more_entities = civil_engine::format::plural(added, "more entity")),
                _ => format!("selected the Civil objects: {} (a corridor by its region tints).", civil_engine::format::plural(all.len(), "entity")),
            };
            match host.set_selection(&all) {
                Ok(()) => host.push_info(&format!("Civil-OCS: {said}")),
                Err(e) => host.push_error(&format!("Civil-OCS: RD_SELECTCIVIL: the selection could not be set: {e}")),
            }
        }
        Ok(None) => host.push_info("Civil-OCS: nothing to add: the selection holds no Civil object, or all of each is already selected."),
        Err(e) => host.push_error(&format!("Civil-OCS: RD_SELECTCIVIL: {e}")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocs_plugin_api::host::codec::entities::{Line, Text};
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::PluginRequestError;

    /// A drawing behind a request sender: entities with their tags on them,
    /// the host's query filters this module uses, and the selections set.
    pub(crate) struct FakeDrawing {
        pub entities: Vec<EntityType>,
        pub selections: Mutex<Vec<Vec<u64>>>,
        pub queries: Mutex<Vec<serde_json::Value>>,
        /// What `GetSelection` answers (the API 22 digest path reads it).
        pub selected: Mutex<Vec<Handle>>,
    }

    impl FakeDrawing {
        pub fn new(entities: Vec<EntityType>) -> Self {
            Self { entities, selections: Mutex::new(Vec::new()), queries: Mutex::new(Vec::new()), selected: Mutex::new(Vec::new()) }
        }
    }

    fn wildcard(name: &str, pattern: &str) -> bool {
        match pattern.strip_suffix('*') {
            Some(prefix) => name.to_ascii_uppercase().starts_with(&prefix.to_ascii_uppercase()),
            None => name.eq_ignore_ascii_case(pattern),
        }
    }

    impl PluginRequestSender for FakeDrawing {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            Ok(match req {
                PluginRequest::QueryEntities { query } => {
                    let q: serde_json::Value = serde_json::from_str(&query).unwrap();
                    self.queries.lock().unwrap().push(q.clone());
                    let handles: Option<Vec<u64>> = q["handles"].as_array().map(|a| a.iter().map(|h| u64::from_str_radix(h.as_str().unwrap(), 16).unwrap()).collect());
                    let bounds: Option<Vec<f64>> = q["bounds"].as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap()).collect());
                    let all: Vec<&EntityType> = self
                        .entities
                        .iter()
                        .filter(|e| q["layer"].as_str().is_none_or(|l| wildcard(&e.common().layer, l)))
                        .filter(|e| handles.as_ref().is_none_or(|hs| hs.contains(&u64::from(e.common().handle))))
                        .filter(|e| e.common().extended_data.get_record(draw::XDATA_APP).is_some())
                        .filter(|e| {
                            bounds.as_ref().is_none_or(|b| {
                                // The entity's first point, as a box: enough for these tests.
                                Shape::of(e).is_some_and(|s| {
                                    let (x, y) = s.anchor();
                                    x >= b[0] && y >= b[1] && x <= b[2] && y <= b[3]
                                })
                            })
                        })
                        .collect();
                    let offset = q["offset"].as_u64().unwrap_or(0) as usize;
                    let limit = q["limit"].as_u64().unwrap_or(1000) as usize;
                    let count = all.len() as u64;
                    let entities: Vec<EntityType> = all.into_iter().skip(offset).take(limit).cloned().collect();
                    let end = (offset + entities.len()) as u64;
                    PluginResponse::EntityPage(Ok(EntityPage { entities, count, next_offset: (end < count).then_some(end) }))
                }
                PluginRequest::SetSelection { handles } => {
                    self.selections.lock().unwrap().push(handles.iter().map(|h| u64::from(*h)).collect());
                    PluginResponse::SelectionResult(Ok(()))
                }
                PluginRequest::GetSelection => PluginResponse::Selection(self.selected.lock().unwrap().clone()),
                _ => PluginResponse::Ok,
            })
        }
    }

    /// A tagged line on `layer` with handle `h`.
    pub(crate) fn tagged_line(h: u64, layer: &str, tag: Option<&Tag>) -> EntityType {
        let mut l = Line::from_points(Vector3::new(h as f64, 0.0, 0.0), Vector3::new(h as f64, 10.0, 0.0));
        l.common.handle = Handle::new(h);
        l.common.layer = layer.into();
        if let Some(tag) = tag {
            l.common.extended_data.upsert_record(tag.record());
        }
        EntityType::Line(l)
    }

    fn handles(list: &[u64]) -> Vec<Handle> {
        list.iter().map(|h| Handle::new(*h)).collect()
    }

    fn ids(list: &[Handle]) -> Vec<u64> {
        list.iter().map(|h| u64::from(*h)).collect()
    }

    fn drawing() -> FakeDrawing {
        let main = Tag::alignment("Main");
        let side = Tag::alignment("Side");
        FakeDrawing::new(vec![
            tagged_line(1, draw::LAYER_ALIGN, Some(&main)),
            tagged_line(2, draw::LAYER_ALIGN_LBL, Some(&main)),
            tagged_line(3, draw::LAYER_ALIGN_PI, Some(&Tag::alignment("MAIN"))),
            tagged_line(4, draw::LAYER_ALIGN, Some(&side)),
            tagged_line(5, "0", None),
            tagged_line(6, crate::pview::LAYER_PROF_GRID, Some(&Tag::profile_view("V1"))),
            tagged_line(7, crate::pview::LAYER_PROF_FG, Some(&Tag::profile("V1", "FG"))),
            tagged_line(8, crate::pview::LAYER_PROF_FG, Some(&Tag::profile("V2", "FG"))),
            tagged_line(9, crate::sview::LAYER_CORR_FEAT, Some(&Tag::corridor("Road"))),
            tagged_line(10, "V-CURB", Some(&Tag::corridor("Road"))),
        ])
    }

    fn no_project() -> Option<Project> {
        None
    }

    #[test]
    fn a_tag_names_its_object_and_a_profile_line_its_view() {
        let align = ObjectKey::of(&Tag::alignment("Main St")).unwrap();
        assert_eq!((align.kind.as_str(), align.name.as_str()), ("ALIGN", "main st"));
        assert!(align.holds(&Tag::alignment("MAIN ST")) && !align.holds(&Tag::alignment("Main")));
        assert!(!align.holds(&Tag::surface("Main St")), "the same name of another kind is another object");
        let view = ObjectKey::of(&Tag::profile("V1", "FG")).unwrap();
        assert_eq!(view, ObjectKey::of(&Tag::profile_view("v1")).unwrap(), "a profile's line is a piece of the view that drew it");
        assert!(view.holds(&Tag::profile("V1", "EG")) && !view.holds(&Tag::profile("V2", "FG")));
        assert!(ObjectKey::of(&Tag::points()).is_none(), "points are told apart by geometry");
        assert_eq!(align.layers(), ["C-ALIGN*"]);
        assert!(ObjectKey::of(&Tag::corridor("R")).unwrap().layers().is_empty(), "a corridor's styled layers are anywhere");
    }

    #[test]
    fn one_piece_grows_to_the_whole_object_and_nothing_else() {
        let d = drawing();
        // A label of Main: its line and PI mark join (the tag's case is ignored); Side does not.
        let got = expand(&d, &handles(&[2]), &no_project).unwrap().expect("grown");
        assert_eq!(ids(&got), [2, 1, 3], "the pick first, then the rest");
        let layers: Vec<String> = d.queries.lock().unwrap().iter().filter_map(|q| q["layer"].as_str().map(String::from)).collect();
        assert_eq!(layers, ["C-ALIGN*"], "only the alignment layers are read");
        // A profile line: the view's grid and its other lines, not view V2's.
        assert_eq!(ids(&expand(&d, &handles(&[7]), &no_project).unwrap().unwrap()), [7, 6]);
        // A corridor line on a styled layer is found on any layer.
        assert_eq!(ids(&expand(&d, &handles(&[10]), &no_project).unwrap().unwrap()), [10, 9]);
        // Two objects and a plain line: both complete, the plain line stays.
        let got = expand(&d, &handles(&[5, 4, 6]), &no_project).unwrap().unwrap();
        assert_eq!(ids(&got), [5, 4, 6, 7]);
    }

    #[test]
    fn a_whole_object_or_a_plain_entity_changes_nothing() {
        let d = drawing();
        assert_eq!(expand(&d, &handles(&[1, 2, 3]), &no_project).unwrap(), None, "already whole: no SetSelection, so no loop");
        assert_eq!(expand(&d, &handles(&[5]), &no_project).unwrap(), None, "not a Civil object");
        assert_eq!(expand(&d, &[], &no_project).unwrap(), None);
        assert_eq!(expand(&d, &handles(&[4]), &no_project).unwrap(), None, "an object of one entity");
    }

    #[test]
    fn the_echo_and_a_shift_deselect_are_left_alone() {
        let last: BTreeSet<u64> = [1, 2, 3].into_iter().collect();
        assert_eq!(decide(&last, &handles(&[3, 1, 2])), Decision::Echo, "the host echoes what was set, in any order");
        assert_eq!(decide(&last, &handles(&[1, 3])), Decision::Shrunk, "a piece taken out stays out");
        assert_eq!(decide(&last, &handles(&[1, 2, 3, 9])), Decision::Grow, "another pick added");
        assert_eq!(decide(&last, &[]), Decision::Forget);
        assert_eq!(decide(&BTreeSet::new(), &handles(&[1])), Decision::Grow);
        assert_eq!(decide(&last, &handles(&[2])), Decision::Grow, "one piece clicked again selects the whole object again");
    }

    /// A host that only names its tab and hands out the fake drawing.
    struct BindHost {
        doc: ocs_plugin_api::host::Document,
        tab: u64,
        drawing: Arc<FakeDrawing>,
    }

    struct Shared(Arc<FakeDrawing>);

    impl PluginRequestSender for Shared {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            self.0.request(req)
        }
    }

    impl HostApi for BindHost {
        fn tab_index(&self) -> usize {
            0
        }
        fn tab_id(&self) -> u64 {
            self.tab
        }
        fn plugin_request_sender(&self) -> Option<Box<dyn PluginRequestSender>> {
            Some(Box::new(Shared(Arc::clone(&self.drawing))))
        }
        fn document(&self) -> &ocs_plugin_api::host::Document {
            &self.doc
        }
        fn document_mut(&mut self) -> &mut ocs_plugin_api::host::Document {
            &mut self.doc
        }
        fn add_entity(&mut self, _entity: EntityType) -> Handle {
            Handle::default()
        }
        fn bump_geometry(&mut self) {}
        fn read_record(&self, _handle: Handle, _app_name: &str) -> Option<&ocs_plugin_api::host::ExtendedDataRecord> {
            None
        }
        fn write_record(&mut self, _handle: Handle, _record: ocs_plugin_api::host::ExtendedDataRecord) -> bool {
            false
        }
        fn remove_record(&mut self, _handle: Handle, _app_name: &str) -> bool {
            false
        }
        fn push_undo(&mut self, _label: &str) {}
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, _msg: &str) {}
        fn push_output(&mut self, _msg: &str) {}
        fn push_error(&mut self, _msg: &str) {}
        fn start_interactive(&mut self, _command: Box<dyn ocs_plugin_api::host::InteractiveCommand>) {}
        fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
            None
        }
        fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn ensure_plugin_state_any(&mut self, _plugin_id: &'static str, _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
            None
        }
        fn document_reader(&self) -> Box<dyn ocs_plugin_api::host::DocumentReader + '_> {
            Box::new(ocs_plugin_api::host::CadDocumentReader(&self.doc))
        }
    }

    fn wait_for(what: impl Fn() -> bool) -> bool {
        for _ in 0..400 {
            if what() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    /// The whole path: the notification, the worker, one `SetSelection`,
    /// and the host's echo of it starting nothing more.
    #[test]
    fn a_pick_sets_the_whole_object_once_and_its_echo_is_ignored() {
        a_pick_grows_once(false);
    }

    /// The same through the digest the host sends from API 22 INSTEAD OF
    /// the handle list (the 13 → 33 manifest bump silenced this).
    #[test]
    fn a_selection_digest_grows_the_pick_like_the_handle_list() {
        a_pick_grows_once(true);
    }

    fn a_pick_grows_once(digest: bool) {
        let d = Arc::new(drawing());
        let mut host = BindHost { doc: ocs_plugin_api::host::Document::new(), tab: 9, drawing: Arc::clone(&d) };
        let select = ObjectSelect::new();
        select.bind(&mut host);
        let revision = std::cell::Cell::new(0);
        let on_tab = |tab_id: u64, list: &[u64]| {
            if !digest {
                return HostNotification::SelectionChangedV4 { tab_id, handles: handles(list) };
            }
            // The handles are behind `GetSelection` on the bound tab only.
            if tab_id == 9 {
                *d.selected.lock().unwrap() = handles(list);
            }
            revision.set(revision.get() + 1);
            HostNotification::SelectionChangedDigest { tab_id, revision: revision.get(), count: list.len() as u64 }
        };
        let picked = |list: &[u64]| on_tab(9, list);

        // Off: nothing is read and nothing is set.
        select.on_notification(&picked(&[2]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert!(d.queries.lock().unwrap().is_empty() && d.selections.lock().unwrap().is_empty(), "off by default");

        select.set(true);
        select.on_notification(&picked(&[2]));
        assert!(wait_for(|| d.selections.lock().unwrap().len() == 1), "the worker set the selection");
        assert_eq!(d.selections.lock().unwrap()[0], [2, 1, 3]);
        // The host echoes the new selection: no read, no second set.
        let reads = d.queries.lock().unwrap().len();
        select.on_notification(&picked(&[2, 1, 3]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(d.queries.lock().unwrap().len(), reads, "the echo is not read again");
        assert_eq!(d.selections.lock().unwrap().len(), 1, "one SetSelection per pick");
        // Shift takes the PI mark out: left alone.
        select.on_notification(&picked(&[2, 1]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(d.selections.lock().unwrap().len(), 1, "a deselected piece is not put back");
        // Another drawing's selection is not ours.
        select.on_notification(&on_tab(7, &[4, 6]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(d.selections.lock().unwrap().len(), 1);
        // A new pick in this drawing grows again.
        select.on_notification(&picked(&[7]));
        assert!(wait_for(|| d.selections.lock().unwrap().len() == 2));
        assert_eq!(d.selections.lock().unwrap()[1], [7, 6]);
        // Off again: picks are left as they are.
        select.set(false);
        select.on_notification(&picked(&[9]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(d.selections.lock().unwrap().len(), 2);
    }

    /// A region tint of corridor `name`, as `corrstyle` draws it.
    fn tint(h: u64, name: &str) -> EntityType {
        let ring = [[0.0, 0.0], [10.0, 0.0], [10.0, 290.0], [0.0, 290.0]];
        let color = ocs_plugin_api::host::codec::types::Color::Rgb { r: 46, g: 134, b: 222 };
        let mut hatch = crate::corrstyle::solid_hatch(&ring, crate::corrstyle::LAYER_CORR_RGN, color, crate::corrstyle::REGION_TINT_TRANSPARENCY).unwrap();
        hatch.common.handle = Handle::new(h);
        hatch.common.extended_data.upsert_record(Tag::corridor(name).record());
        EntityType::Hatch(Box::new(hatch))
    }

    /// [`drawing`] with corridor Road drawn with two regions (tints 20 and
    /// 21, a boundary line 22), the composer's highlight over one of them
    /// (hatch 23, outline 24) and another corridor's tint (30).
    fn drawing_with_regions() -> FakeDrawing {
        let mut d = drawing();
        let live = Tag::bare(crate::region_live_watch::KIND, "Road");
        let [mut fill, mut edge] = crate::region_live_watch::highlight_entities(&[[0.0, 0.0], [10.0, 0.0], [10.0, 28.8], [0.0, 28.8]], "Road", [46, 134, 222]).unwrap();
        fill.common_mut().handle = Handle::new(23);
        edge.common_mut().handle = Handle::new(24);
        assert!(tag_of(&fill) == Some(live.clone()) && tag_of(&edge) == Some(live));
        d.entities.extend([tint(20, "Road"), tint(21, "ROAD"), tagged_line(22, crate::corrstyle::LAYER_CORR_RGN, Some(&Tag::corridor("Road"))), fill, edge, tint(30, "Other")]);
        d
    }

    /// User, 2026-11-20: a selected corridor was buried in host grips. Any
    /// piece of a corridor drawn with its regions selects its region tints
    /// and nothing else of it, and the piece picked leaves the selection.
    #[test]
    fn a_corridor_with_regions_is_selected_by_its_tints_alone() {
        let d = drawing_with_regions();
        let grow = |list: &[u64]| expand(&d, &handles(list), &no_project).unwrap().map(|h| ids(&h));
        assert_eq!(grow(&[9]), Some(vec![20, 21]), "a feature line: the tints, not the line");
        assert_eq!(grow(&[10]), Some(vec![20, 21]), "a line on a styled layer");
        assert_eq!(grow(&[22]), Some(vec![20, 21]), "a boundary line shares the tints' layer but is not one");
        assert_eq!(grow(&[20]), Some(vec![20, 21]), "one tint: all of them");
        assert_eq!(grow(&[23]), Some(vec![20, 21]), "the composer's highlight lies over the region: it is the corridor");
        assert_eq!(grow(&[24]), Some(vec![20, 21]));
        assert_eq!(grow(&[20, 21]), None, "already its tints: no SetSelection, so no loop");
        assert_eq!(grow(&[20, 21, 9]), Some(vec![20, 21]), "another piece clicked onto it goes again");
        // Other objects in the same selection are whole as ever, a plain
        // line stays, and the other corridor keeps to its own tint.
        assert_eq!(grow(&[5, 9, 2]), Some(vec![5, 2, 1, 3, 20, 21]));
        assert_eq!(grow(&[30]), None);
        // Picking still resolves to the corridor: every entity left carries
        // its tag, which is all the commands read (Civil Properties, Edit
        // Region, RD_CORREDIT, RD_ERASE, the cursor menu).
        let key = ObjectKey::of(&Tag::corridor("Road")).unwrap();
        for h in grow(&[9]).unwrap() {
            let e = d.entities.iter().find(|e| u64::from(e.common().handle) == h).unwrap();
            assert!(is_region_tint(e) && key.holds(&tag_of(e).unwrap()));
            // One grip each in OCS: associative (`Grippable for Hatch`).
            assert!(matches!(e, EntityType::Hatch(hatch) if hatch.is_associative && hatch.is_solid));
        }
        // A corridor drawn without regions has no tints: whole, as before.
        assert_eq!(expand(&drawing(), &handles(&[10]), &no_project).unwrap().map(|h| ids(&h)), Some(vec![10, 9]));
    }

    /// Review 2026-11-21: a corridor's tints are all on the region layer, so
    /// a pick on a corridor drawn with regions reads that layer and not
    /// every tagged entity of the drawing (a drawn surface's triangles, the
    /// corridor's own thousands of lines), on every click.
    #[test]
    fn a_pick_on_a_corridor_with_regions_reads_only_the_region_layer() {
        let d = drawing_with_regions();
        assert_eq!(expand(&d, &handles(&[9]), &no_project).unwrap().map(|h| ids(&h)), Some(vec![20, 21]));
        let queries = d.queries.lock().unwrap().clone();
        let whole: Vec<&serde_json::Value> = queries.iter().filter(|q| q.get("handles").is_none() && q.get("layer").is_none() && q.get("bounds").is_none()).collect();
        assert!(whole.is_empty(), "the whole drawing was read for one click: {whole:?}");
        assert!(queries.iter().any(|q| q["layer"].as_str() == Some(crate::corrstyle::LAYER_CORR_RGN)), "{queries:?}");
        // Without tints the corridor is selected whole, which needs them all.
        let d = drawing();
        assert_eq!(expand(&d, &handles(&[10]), &no_project).unwrap().map(|h| ids(&h)), Some(vec![10, 9]));
    }

    /// The whole path for a corridor: a click on a line sets the tints once,
    /// the echo starts nothing, and a click on another line sets them again.
    #[test]
    fn a_click_on_a_corridor_line_sets_its_tints_once() {
        let d = Arc::new(drawing_with_regions());
        let mut host = BindHost { doc: ocs_plugin_api::host::Document::new(), tab: 9, drawing: Arc::clone(&d) };
        let select = ObjectSelect::new();
        select.bind(&mut host);
        select.set(true);
        let picked = |list: &[u64]| HostNotification::SelectionChangedV4 { tab_id: 9, handles: handles(list) };
        select.on_notification(&picked(&[9]));
        assert!(wait_for(|| d.selections.lock().unwrap().len() == 1), "the worker set the selection");
        assert_eq!(d.selections.lock().unwrap()[0], [20, 21]);
        let reads = d.queries.lock().unwrap().len();
        select.on_notification(&picked(&[20, 21]));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(d.queries.lock().unwrap().len(), reads, "the echo is not read again");
        assert_eq!(d.selections.lock().unwrap().len(), 1, "one SetSelection per pick");
        select.on_notification(&picked(&[10]));
        assert!(wait_for(|| d.selections.lock().unwrap().len() == 2), "another line of it: its tints again");
        assert_eq!(d.selections.lock().unwrap()[1], [20, 21]);
    }

    /// One point's marker and labels are told from its neighbour's, and a
    /// pick on a label selects that point's marker and labels only.
    #[test]
    fn a_point_label_selects_that_points_marker_and_labels() {
        use civil_engine::points::{CogoPoint, PointStore};
        let p = crate::project::tests::temp_project("objsel-points");
        let pt = |number: u32, n: f64, e: f64| CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(100.0 + number as f64), desc: "EP".into(), layer: None };
        let store = PointStore { points: vec![pt(1, 0.0, 0.0), pt(2, 0.0, 0.5), pt(3, 50.0, 50.0)], ..Default::default() };
        p.save_points(&store).unwrap();
        let drawer = crate::commands::PointDrawer::new(&p, &store).unwrap();
        let mut entities = Vec::new();
        let mut of_point: Vec<(u32, Vec<u64>)> = Vec::new();
        let mut next = 100u64;
        for q in &store.points {
            let mut mine = Vec::new();
            for mut e in drawer.entities(q).unwrap() {
                e.common_mut().handle = Handle::new(next);
                e.common_mut().extended_data.upsert_record(Tag::points().record());
                mine.push(next);
                next += 1;
                entities.push(e);
            }
            of_point.push((q.number, mine));
        }
        // An untagged text at point 2 is not the point's.
        let mut stray = Text::with_value("EP", Vector3::new(0.5, 0.0, 0.0));
        stray.common.handle = Handle::new(999);
        entities.push(EntityType::Text(stray));
        let d = FakeDrawing::new(entities.clone());

        // Point 2's elevation label (its third entity: two marker lines, then the rows).
        let (_, two) = &of_point[1];
        let label = two[3];
        let EntityType::Text(t) = entities.iter().find(|e| u64::from(e.common().handle) == label).unwrap() else { panic!("a label") };
        assert_eq!(t.value, "102.000");
        assert_eq!(point_of_shape(&p, &Shape::of(&EntityType::Text(t.clone())).unwrap()).map(|(n, _)| n), Some(2), "half a metre from point 1, and still point 2");
        let got = expand(&d, &handles(&[label]), &|| Some(Project { name: p.name.clone(), dir: p.dir.clone() })).unwrap().expect("grown");
        let mut got = ids(&got);
        got.sort_unstable();
        assert_eq!(&got, two, "point 2's marker and labels, not point 1's beside it");
        // With no project to build the point from, the pick stays as it is.
        assert_eq!(expand(&d, &handles(&[label]), &no_project).unwrap(), None);
    }
}
