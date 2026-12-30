// SPDX-License-Identifier: GPL-3.0-or-later
//! In-drawing grips on the alignments drawn in the drawing (W13; host API
//! 14): a round grip per interior PI, a triangle radius grip per simple
//! circular curve, a square grip at each alignment end, and a triangle grip
//! at each spiral's tangent point.
//!
//! The shape says what a grip is, on every Civil object (OCS draws plugin
//! grips in one colour, with no label; `docs/ux-interaction.md`):
//! a CIRCLE is a corner you move freely (a PI); a SQUARE is where something
//! starts or stops (an alignment end, a corridor region boundary); a
//! TRIANGLE sets one value by sliding (a radius, a spiral length, a
//! corridor edge's offset: `edge_grips.rs`).
//!
//! What the host's plugin grip surface allows (`src/app/plugin_host.rs` and
//! `src/plugin/grip_points.rs` in the OpenCADStudio tree):
//!
//! - A loaded, alive plugin declares any number of grips with
//!   `HostApi::set_plugin_grips`. The batch REPLACES the plugin's previous
//!   set, is diffed by grip id, is display-session state only (never written
//!   into the drawing; it dies with the plugin process), and is capped at
//!   4096 grips per plugin and 16 384 per tab. Points are ABSOLUTE world
//!   points: the host never moves or follows them when the `anchor` entity
//!   moves. The anchor exists for ownership scoping and hit-test legibility
//!   only and must name a live entity. `axis` hard-constrains a drag;
//!   `shape` picks the marker.
//! - The host renders, hit-tests and drags the grips, with priority over
//!   click-through geometry, and streams `CustomGripEvent`s (Begin, Move,
//!   Settle, Cancel) to the declaring plugin only. Move frames are coalesced
//!   (the newest cursor point wins); Settle and Cancel are never dropped.
//!   The host interprets nothing and writes nothing: the settle callback is
//!   the plugin's only write window, and the plugin opens its own
//!   `push_undo` scope there. The response's `preview` wires are the only
//!   drag feedback (this slice returns the edited alignment's stroke); the
//!   API 14 descriptor/`live_entities` routes are not used.
//! - One drag at a time, tab-bound. Declarations belong to the tab of the
//!   declaring host session, and are pulled, not pushed: the plugin is
//!   expected to re-declare at its message boundaries. `on_notification`
//!   here receives no `HostApi`; the [`PluginRequestSender`] cached from the
//!   last host session reads the drawing and the project through the plugin
//!   IPC, so this slice re-declares on `DocumentChangedRegions` (only when
//!   the dirty region touches an alignment), on `DocumentOpened` (whose
//!   project is resolved again) and after `DocumentTabClosed` drops the
//!   cached sender, as well as after every command the plugin runs, after a
//!   settled drag, and on load. A drag whose declaration no longer matches
//!   the project or the drawing is refused, never guessed.
//! - The headless automation server (`OpenCADStudio --serve`) has no grip
//!   read or drag operation (`src/app/automation.rs`): checked against OCS
//!   2026.44, it answers `unknown op: grips` and `unknown op: grip_drag`.
//!   The GUI MCP automation's `grip_drag` op is the only way to drive a
//!   plugin grip (in a GUI session, by `plugin` and `grip_id`); this slice's
//!   grip behaviour is unit-tested.
//!
//! The slice: every interior PI of every alignment drawn in the drawing
//! carries a round grip, each simple circular curve (a radius with no
//! spirals and no second curve) a triangle one at its mid-arc point, on the
//! PI's bisector axis, each alignment end a square one, and each spiral a
//! triangle one at the point where it leaves (entry) or meets (exit) its
//! tangent. An alignment that doesn't round-trip is edited as it is, and a
//! local rebuild keeps its ends where they are, so such an alignment has no
//! end grips (a grip that could never move is not declared). Settling a
//! drag moves that PI, sets that radius, slides an end along its leg or sets
//! that spiral's length, through the engine path the alignment editor window
//! uses ([`EditSession`], with [`MoveRule::FollowLegs`] when the PI round
//! trip is not exact; a radius drag keeps the PI and both tangents, so a
//! radius whose tangents do not fit between the PIs is refused), saves
//! through the version history (`history::apply_drawn`: one entry marked
//! `drawn`, so the history watcher does not draw the alignment a second
//! time, and its Restore puts the PI, radius, end or spiral back; offset
//! alignments, surface profiles and corridors follow), and redraws the
//! alignment and its drawn profile views in one undo step. An alignment's PI
//! table is kept in step with the drag, as the PI tools keep it, so the next
//! drag is not blocked as an unapplied table; the tables of the offsets the
//! drag rebuilt are kept in step with it too. A spiral curve has no radius
//! grip; an end dragged past its neighbouring PI or into its curve, and a
//! spiral dragged outside its leg, are refused with the reason; and a grip
//! whose curve is no longer simple, or whose spiral is gone, when the drag
//! begins is refused with the reason. A PI table with changes not applied
//! yet blocks the drag, as it blocks `RD_PIMOVE`. Declarations are kept per
//! tab: each tab's grip set is its own, so a refresh in one tab never makes
//! another tab's grips undraggable.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use civil_engine::alignment::build::{self, MoveRule};
use civil_engine::edit_session::{round_trip, EditSession, Grip, GripValues, RebuildMode, RoundTrip};
use civil_engine::history;
use ocs_plugin_api::host::{
    CustomGripEvent, CustomGripPhase, CustomGripResponse, HostNotification, PluginGrip, PluginGripShape, PluginRequestError, PluginRequestSender,
};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use super::*;
use super::profile_grips::{self, ProfDeclared, ProfDrag};
use super::edge_grips::{self, EdgeDeclared, EdgeDrag};
use super::section_grips::{self, SectDeclared, SectDrag};
use super::region_grips::{self, RegionDeclared, RegionDrag};

/// The plugin's manifest id. The host ignores it over the plugin IPC (it
/// attaches the serving process's own id); an in-process host checks it.
pub(crate) const PLUGIN_ID: &str = "io.github.paquein.civil";


/// FNV-1a of `bytes`.
fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// What a grip edits.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// The alignment's start: dragging slides it along the first leg.
    Start,
    /// The PI's plan point: dragging moves the PI.
    Pi { pi: usize },
    /// The mid-arc point of the simple circular curve at the PI: dragging
    /// sets the radius (the PI and both tangents stay).
    Radius { pi: usize },
    /// Where the entry spiral at the PI leaves the incoming tangent:
    /// dragging along that leg sets the spiral's length.
    SpiralIn { pi: usize },
    /// Where the exit spiral at the PI meets the outgoing tangent: dragging
    /// along that leg sets the spiral's length.
    SpiralOut { pi: usize },
    /// The alignment's end: dragging slides it along the last leg.
    End,
}

impl Kind {
    /// The id's kind byte. The PI and radius values stay what earlier
    /// declarations used, so a grip keeps its id across this slice.
    fn tag(self) -> u64 {
        match self {
            Self::Pi { .. } => 0,
            Self::Radius { .. } => 1,
            Self::Start => 2,
            Self::SpiralIn { .. } => 3,
            Self::SpiralOut { .. } => 4,
            Self::End => 5,
        }
    }

    /// The PI the grip belongs to; the alignment's ends belong to none.
    fn index(self) -> Option<usize> {
        match self {
            Self::Start | Self::End => None,
            Self::Pi { pi } | Self::Radius { pi } | Self::SpiralIn { pi } | Self::SpiralOut { pi } => Some(pi),
        }
    }

    /// The id's PI byte (0 for the ends).
    fn id_index(self) -> u64 {
        self.index().unwrap_or(0) as u64
    }

    /// The engine's grip of the same meaning, for the shared edit session.
    fn engine(self) -> Grip {
        match self {
            Self::Start => Grip::Start,
            Self::Pi { pi } => Grip::Pi { index: pi },
            Self::Radius { pi } => Grip::Radius { index: pi },
            Self::SpiralIn { pi } => Grip::SpiralIn { index: pi },
            Self::SpiralOut { pi } => Grip::SpiralOut { index: pi },
            Self::End => Grip::End,
        }
    }

    /// What the grip changes, for refusals: "the PI", "the radius", "the
    /// entry spiral".
    fn what(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Pi { .. } => "PI",
            Self::Radius { .. } => "radius",
            Self::SpiralIn { .. } => "entry spiral",
            Self::SpiralOut { .. } => "exit spiral",
            Self::End => "end",
        }
    }

    /// The stale declaration's subject: what is not where the grip has it.
    fn stale_subject(self) -> String {
        match self {
            Self::Start => "the alignment's start".to_owned(),
            Self::Pi { pi } | Self::Radius { pi } => format!("PI {}", pi + 1),
            Self::SpiralIn { pi } => format!("the entry spiral at PI {}", pi + 1),
            Self::SpiralOut { pi } => format!("the exit spiral at PI {}", pi + 1),
            Self::End => "the alignment's end".to_owned(),
        }
    }

    /// The version history's label for a settled drag.
    fn label(self) -> &'static str {
        match self {
            Self::Start => "Move start",
            Self::Pi { .. } => "Move PI",
            Self::Radius { .. } => "Set radius",
            Self::SpiralIn { .. } => "Set entry spiral",
            Self::SpiralOut { .. } => "Set exit spiral",
            Self::End => "Move end",
        }
    }

    /// The undo group's name for a settled drag.
    /// The undo label's verb; the alignment's name follows it (D2).
    fn undo_verb(self) -> &'static str {
        match self {
            Self::Start => "Move alignment start",
            Self::Pi { .. } => "Move PI",
            Self::Radius { .. } => "Set curve radius",
            Self::SpiralIn { .. } => "Set entry spiral",
            Self::SpiralOut { .. } => "Set exit spiral",
            Self::End => "Move alignment end",
        }
    }

    /// What a settled drag did, for the notification. `landed` is where the
    /// engine put the grip: a start or end drag is projected onto its leg,
    /// so it can sit away from the pointer.
    fn done(self, values: &GripValues, landed: Point) -> String {
        match self {
            Self::Start => format!("moved the start to N {:.3} E {:.3}", landed.n, landed.e),
            Self::Pi { pi } => format!("moved PI {} to N {:.3} E {:.3}", pi + 1, landed.n, landed.e),
            Self::Radius { pi } => format!("set the radius at PI {} to {:.3} m", pi + 1, values.radius.unwrap_or_default()),
            Self::SpiralIn { pi } => format!("set the entry spiral at PI {} to {:.3} m", pi + 1, values.length.unwrap_or_default()),
            Self::SpiralOut { pi } => format!("set the exit spiral at PI {} to {:.3} m", pi + 1, values.length.unwrap_or_default()),
            Self::End => format!("moved the end to N {:.3} E {:.3}", landed.n, landed.e),
        }
    }
}

/// The grip id of `kind` on alignment `name`: stable across declarations, so
/// the host's diff keeps an unchanged grip free.
fn grip_id(name: &str, kind: Kind) -> u64 {
    let mut bytes = name.as_bytes().to_vec();
    bytes.push(0);
    bytes.extend_from_slice(&kind.tag().to_le_bytes());
    bytes.extend_from_slice(&kind.id_index().to_le_bytes());
    fnv(&bytes)
}

/// Whether the PI's curve is a simple circular curve: a radius, no spirals
/// and no second curve. Only those get a radius grip.
fn simple_circular(pi: &build::Pi) -> bool {
    pi.radius.is_some_and(|r| r > 0.0)
        && pi.spiral_in <= 0.0
        && pi.spiral_out <= 0.0
        && pi.spiral_in2 <= 0.0
        && pi.spiral_out2 <= 0.0
        && pi.radius2.is_none()
}

/// The PI table as one value: any change an edit can make (a point, radius,
/// spiral, second curve) changes it. Used to notice that a declaration no
/// longer matches the stored alignment.
fn fingerprint(pis: &[build::Pi]) -> u64 {
    fnv(format!("{pis:?}").as_bytes())
}

/// What a declared grip means, kept to check its drag.
#[derive(Clone)]
struct Declared {
    alignment: String,
    kind: Kind,
    anchor: Handle,
    /// The alignment's whole PI table when the grip was declared.
    fingerprint: u64,
}

/// The dirty region a document-changed notification carries: the touched
/// entity handles and (entity, app-name) record pairs.
type DirtyRegion<'a> = Option<(&'a [Handle], &'a [(Handle, String)])>;

/// The drag in progress.
struct ActiveDrag {
    declared: Declared,
    /// `None` when the drag was refused at Begin: Settle then writes nothing.
    session: Option<EditSession>,
    /// The engine's refusal was reported once, not on every coalesced move.
    noted: bool,
}

#[derive(Default)]
struct Inner {
    /// What the current declarations mean, per host tab. Each tab declares
    /// its own grip set (the host diffs per tab), so a refresh in one tab
    /// must not forget another tab's still-declared grips.
    declared: HashMap<u64, HashMap<u64, Declared>>,
    drag: Option<ActiveDrag>,
    /// F1.6: the corridor region grips declared in the same batch, per tab,
    /// and their drag.
    regions: HashMap<u64, HashMap<u64, RegionDeclared>>,
    region_drag: Option<RegionDrag>,
    /// The profile view grips (PVIs, vertical curves, the view's corner)
    /// declared in the same batch, per tab, and their drag.
    profiles: HashMap<u64, HashMap<u64, ProfDeclared>>,
    prof_drag: Option<ProfDrag>,
    /// The corridor edge grips declared in the same batch, per tab, and
    /// their drag.
    edges: HashMap<u64, HashMap<u64, EdgeDeclared>>,
    edge_drag: Option<EdgeDrag>,
    /// The sample line and section view grips of the selected groups,
    /// declared in the same batch, per tab, and their drag.
    sections: HashMap<u64, HashMap<u64, SectDeclared>>,
    section_drag: Option<SectDrag>,
    /// Per tab: the drawn corridors (lowercased) that had region tints at
    /// the last refresh, and, for those whose tints this watcher drew
    /// again after the Delete key took them, the handles it added. While
    /// those are the corridor's tints (or it has none), a second loss is
    /// the user's Undo of that redraw, or a second Delete, and is left.
    tinted: HashMap<u64, HashSet<String>>,
    tints_restored: HashMap<u64, HashMap<String, Vec<Handle>>>,
    /// Per tab: the out-of-step states of selected sample line groups that
    /// were already redrawn from the project
    /// ([`section_grips::OutOfStep::key`]). The same state seen again is
    /// the user undoing that redraw, and is left alone.
    section_followed: HashMap<u64, Vec<String>>,
    /// The selection of each tab, as the host last told it: only a selected
    /// corridor has edge grips. `selection_dirty`: it changed since the
    /// grips were declared.
    selection: HashMap<u64, Vec<Handle>>,
    selection_dirty: bool,
    /// The corridors that were selected when each tab's grips were last
    /// declared ([`corridor_set`]): a selection change that selects the
    /// same ones changes no grip and declares nothing. No entry: not known.
    edge_picked: HashMap<u64, Vec<String>>,
    /// The drawing changed (or a document opened) since the last refresh
    /// through the sender: that refresh is never skipped.
    doc_dirty: bool,
    /// Counts what may have changed the drawing: a change notification, a
    /// document opened, a command of ours. A [`DrawingRead`] made at
    /// another count is not used again.
    doc_gen: u64,
    /// Per tab: the drawing as the last refresh through the sender read
    /// it. While only the selection changes, the next refresh declares
    /// from it and asks the host for nothing but the selection's tags.
    reads: HashMap<u64, Arc<DrawingRead>>,
    /// The last declaration failure, so a persistent one is echoed once.
    last_error: Option<String>,
    /// The host request sender last handed out, pinned to `tab`, and the
    /// project it served. `on_notification` has no `HostApi`, so it
    /// re-declares through these (`PluginRequestSender`, the pull model's
    /// documented route at message boundaries).
    sender: Option<Arc<dyn PluginRequestSender>>,
    tab: Option<u64>,
    project: Option<Project>,
    /// Bumped whenever the sender, tab or project binding is replaced or
    /// dropped, so a refresh that read the binding earlier can tell it went
    /// stale (see [`Bound`]).
    bind_gen: u64,
    /// When the host last sent a grip event (Begin, Move, Settle, Cancel):
    /// a queued refresh waits while a drag is live ([`Inner::drag_live`]).
    grip_event: Option<std::time::Instant>,
}

impl Inner {
    /// A grip of ours is being dragged.
    fn dragging(&self) -> bool {
        self.drag.is_some() || self.region_drag.is_some() || self.prof_drag.is_some() || self.edge_drag.is_some() || self.section_drag.is_some()
    }

    /// A drag is in progress and the host is still sending its events (U7).
    /// The queued refresh waits for it to end: its requests (the drawing's
    /// layers read again, the whole grip set declared again) are served by
    /// the host on its UI thread in the middle of the drag's own round
    /// trips, and each one is a hitch under the cursor. A drag whose events
    /// stopped [`DRAG_HOLD`] ago holds nothing back: the host may have
    /// dropped it without a Cancel.
    fn drag_live(&self, now: std::time::Instant) -> bool {
        self.dragging() && self.grip_event.is_some_and(|t| now.saturating_duration_since(t) < DRAG_HOLD)
    }
}

/// How long after a drag's last event a queued refresh still waits for it
/// ([`Inner::drag_live`]).
const DRAG_HOLD: std::time::Duration = std::time::Duration::from_secs(2);

/// The drawn alignments' PI grips, their declarations and the live drag.
#[derive(Clone)]
pub struct PiGrips {
    inner: Arc<Mutex<Inner>>,
    /// Notifications waiting for the debounced refresh (see
    /// [`Self::on_notification`]).
    queue: Arc<Mutex<Queued>>,
}

/// Quiet time after the last change notification before the grips are
/// re-declared. A drawing command makes the host send one notification per
/// entity it changes; refreshing on each cost ~4 host requests apiece (about
/// 5 ms each), so the next command waited seconds behind them (lag-check.md).
const REFRESH_QUIET: std::time::Duration = std::time::Duration::from_millis(150);
/// How often a refresh held back by a drag looks whether it ended.
const DRAG_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// The first declaration after load ([`PiGrips::load`]): how long to wait
/// between tries, and how many (about 15 s in all) before leaving it to the
/// first command.
const BOOT_RETRY: std::time::Duration = std::time::Duration::from_millis(250);
const BOOT_TRIES: usize = 60;

type OwnedRegion = (Vec<Handle>, Vec<(Handle, String)>);

#[derive(Default)]
struct Queued {
    /// Per tab: `None` = refresh without a dirty region (a document opened),
    /// else every handle and record the notifications named.
    tabs: Vec<(u64, Option<OwnedRegion>)>,
    last: Option<std::time::Instant>,
    running: bool,
    /// The current refresh thread's number. Retiring bumps it: a thread
    /// whose number is old (it may be stuck in a request that never returns)
    /// exits at its next check and the next enqueue starts a fresh one.
    epoch: u64,
}

impl Default for PiGrips {
    fn default() -> Self {
        Self::new()
    }
}

impl PiGrips {
    pub fn new() -> Self {
        Self { inner: Arc::new(Mutex::new(Inner::default())), queue: Arc::new(Mutex::new(Queued::default())) }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Declare the grips of the drawing's alignments (an empty batch clears
    /// them). Called with a `HostApi` after every command this plugin runs,
    /// after a settled drag, and on load; the host request sender it caches
    /// lets [`Self::on_notification`] re-declare when the drawing changes
    /// with no command (an opened drawing, an Undo, a watcher redraw).
    pub fn refresh(&self, host: &mut dyn HostApi) {
        let project = project::current(host).ok();
        let sender = host.plugin_request_sender();
        let tab = host.tab_id();
        // A drag in progress keeps its corridor's edge grips whatever the
        // selection does meanwhile.
        let keep = self.lock().edge_drag.as_ref().map(|d| d.declared.corridor.clone());
        let selection = host.selection();
        let (grips, declared, regions, profiles, edges, sections) = match &project {
            Some(p) => all_declarations(host, p, &selection, keep.as_deref()),
            None => (Vec::new(), HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new()),
        };
        // As the refresh through the sender works it out.
        let picked = picked_set(&selection.iter().take(edge_grips::MAX_SELECTION).filter_map(|h| Tag::read(host, *h)).collect::<Vec<_>>());
        let mut inner = self.lock();
        inner.selection.insert(tab, selection);
        inner.selection_dirty = false;
        // A command ran: the drawing is read again before the next
        // declaration through the sender.
        inner.doc_gen = inner.doc_gen.wrapping_add(1);
        // Known only once the host has taken this batch.
        inner.edge_picked.remove(&tab);
        let mut retire = false;
        if let Some(sender) = sender {
            retire = inner.tab != Some(tab);
            inner.sender = Some(Arc::from(sender));
            inner.tab = Some(tab);
            inner.project = project;
            inner.bind_gen = inner.bind_gen.wrapping_add(1);
        }
        match host.set_plugin_grips(PLUGIN_ID, grips) {
            Ok(()) => {
                inner.declared.insert(tab, declared);
                inner.regions.insert(tab, regions);
                inner.profiles.insert(tab, profiles);
                inner.edges.insert(tab, edges);
                inner.sections.insert(tab, sections);
                inner.edge_picked.insert(tab, picked);
                inner.last_error = None;
            }
            Err(e) => {
                // Keep the previous declarations (the host kept them too).
                if inner.last_error.as_deref() != Some(e.as_str()) {
                    host.push_output(&format!("  PI grips not declared: {e}"));
                    inner.last_error = Some(e);
                }
            }
        }
        drop(inner);
        if retire {
            self.retire();
        }
    }

    /// On load: bind the host request sender, tab and project, but declare
    /// nothing yet (B2). The runner calls `on_load` before the host has
    /// served `GetManifest`, so the host still knows this process by an
    /// empty id and refuses grips with "plugin \"\" is not a loaded, alive
    /// plugin" (OCS v2026.45 `ocs_plugin_api` `process.rs` attaches the id
    /// only after on_load returns; `runner.rs` acks ChannelReady to the host
    /// after the first served request, and the plugin is never told). The
    /// first declaration is made off the load path instead, retried quietly
    /// until the host takes it; the first command's refresh, a document
    /// opened or a change notification declares as well, whichever is first.
    pub fn load(&self, host: &mut dyn HostApi) {
        let Some(sender) = host.plugin_request_sender() else { return };
        let project = project::current(host).ok();
        let tab = host.tab_id();
        {
            let mut inner = self.lock();
            inner.sender = Some(Arc::from(sender));
            inner.tab = Some(tab);
            inner.project = project;
            inner.bind_gen = inner.bind_gen.wrapping_add(1);
        }
        if cfg!(test) {
            Self::refresh_inner(&self.inner, tab, None);
            return;
        }
        let inner = Arc::clone(&self.inner);
        std::thread::spawn(move || {
            for _ in 0..BOOT_TRIES {
                std::thread::sleep(BOOT_RETRY);
                if Self::refresh_inner(&inner, tab, None) {
                    return;
                }
            }
        });
    }

    /// Stop trusting the refresh thread: it may be stuck in a request the
    /// host will never answer (its tab closed). Queued work is dropped (it
    /// belonged to the old binding) and the next enqueue starts a new thread.
    fn retire(&self) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.epoch = q.epoch.wrapping_add(1);
        q.running = false;
        q.tabs.clear();
    }

    /// Re-declare when the drawing this plugin is bound to changes without a
    /// command: a document opened in its tab, an Undo/Redo, or the history
    /// watcher's redraw. `on_notification` has no `HostApi`, so the cached
    /// [`PluginRequestSender`] reads the drawing and the project and sends
    /// the batch (the pull model's documented route). Best effort: a failure
    /// here leaves the previous declarations, and the next command or drag
    /// check repairs or refuses them.
    pub fn on_notification(&self, notification: &HostNotification) {
        match notification {
            HostNotification::DocumentChangedRegions { tab_id, entities, records, .. } => {
                self.touch();
                self.queue_refresh(*tab_id, Some((entities, records)));
            }
            // API 27 and later: sent INSTEAD OF the regions (see `notif`).
            HostNotification::DocumentChangedDelta { tab_id, added, modified, deleted, records, full_refresh_required, .. } => {
                if let Some((entities, records)) = crate::notif::delta_region(added, modified, deleted, records, *full_refresh_required) {
                    self.touch();
                    self.queue_refresh(*tab_id, Some((&entities, &records)));
                }
            }
            HostNotification::DocumentOpened { tab_id } => {
                self.touch();
                self.queue_refresh(*tab_id, None);
            }
            // API 22 and later: sent INSTEAD OF the handle lists (see
            // `notif`). The sender reads its own tab only; another tab's
            // selection is read when a command binds to it (`refresh`).
            HostNotification::SelectionChangedDigest { tab_id, revision, count } => {
                let (bound, sender) = {
                    let inner = self.lock();
                    (inner.tab, inner.sender.clone())
                };
                if bound != Some(*tab_id) {
                    return;
                }
                let (grips, tab) = (self.clone(), *tab_id);
                crate::notif::selection(crate::notif::Consumer::Grips, sender, tab, *revision, *count, Box::new(move |handles| grips.selection_changed(Some(tab), handles)));
            }
            HostNotification::SelectionChangedV4 { tab_id, handles } => self.selection_changed(Some(*tab_id), handles),
            HostNotification::SelectionChanged { handles } => self.selection_changed(None, handles),
            HostNotification::DocumentTabClosed { tab_id } => {
                let mut inner = self.lock();
                inner.declared.remove(tab_id);
                inner.regions.remove(tab_id);
                inner.profiles.remove(tab_id);
                inner.edges.remove(tab_id);
                inner.sections.remove(tab_id);
                inner.tinted.remove(tab_id);
                inner.tints_restored.remove(tab_id);
                inner.section_followed.remove(tab_id);
                inner.selection.remove(tab_id);
                inner.edge_picked.remove(tab_id);
                inner.reads.remove(tab_id);
                inner.doc_gen = inner.doc_gen.wrapping_add(1);
                let bound = inner.tab == Some(*tab_id);
                if bound {
                    inner.sender = None;
                    inner.tab = None;
                    inner.project = None;
                    inner.drag = None;
                    inner.region_drag = None;
                    inner.prof_drag = None;
                    // A drag left open would hold every later selection
                    // change back.
                    inner.edge_drag = None;
                    inner.bind_gen = inner.bind_gen.wrapping_add(1);
                }
                drop(inner);
                if bound {
                    self.retire();
                }
            }
            _ => {}
        }
    }

    /// This module is about to change the drawing through the sender: a
    /// [`DrawingRead`] made before is not used again.
    fn touched(cell: &Arc<Mutex<Inner>>) {
        let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
        inner.doc_gen = inner.doc_gen.wrapping_add(1);
    }

    /// The drawing changed (or another one opened): the next refresh is
    /// never skipped, and reads the drawing again.
    fn touch(&self) {
        let mut inner = self.lock();
        inner.doc_dirty = true;
        inner.doc_gen = inner.doc_gen.wrapping_add(1);
    }

    /// The selection of `tab` (the bound tab for a host that names none)
    /// is `handles` now: the edge grips are those of the selected corridors,
    /// so the grips are declared again. Not while a grip is being dragged:
    /// the drag keeps its grips, and its end declares them.
    fn selection_changed(&self, tab: Option<u64>, handles: &[Handle]) {
        let mut inner = self.lock();
        let Some(tab) = tab.or(inner.tab) else { return };
        if inner.selection.get(&tab).is_some_and(|s| s == handles) {
            return;
        }
        inner.selection.insert(tab, handles.to_vec());
        if inner.dragging() {
            return;
        }
        inner.selection_dirty = true;
        drop(inner);
        self.queue_refresh(tab, Some((&[], &[])));
    }

    /// Run the refresh once the notifications stop coming. In tests it runs
    /// at once.
    fn queue_refresh(&self, tab: u64, changed: DirtyRegion<'_>) {
        if cfg!(test) {
            Self::refresh_inner(&self.inner, tab, changed);
            return;
        }
        if let Some(epoch) = self.enqueue(tab, changed) {
            let inner = Arc::clone(&self.inner);
            let queue = Arc::clone(&self.queue);
            std::thread::spawn(move || Self::refresh_loop(&inner, &queue, epoch));
        }
    }

    /// Merge a notification into the queue. The thread's epoch when the
    /// caller must start the refresh thread (none is running).
    fn enqueue(&self, tab: u64, changed: DirtyRegion<'_>) -> Option<u64> {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        match (q.tabs.iter_mut().find(|(t, _)| *t == tab), changed) {
            (Some((_, slot)), Some((e, r))) => {
                if let Some((qe, qr)) = slot {
                    qe.extend_from_slice(e);
                    qr.extend_from_slice(r);
                }
            }
            (Some((_, slot)), None) => *slot = None,
            (None, Some((e, r))) => q.tabs.push((tab, Some((e.to_vec(), r.to_vec())))),
            (None, None) => q.tabs.push((tab, None)),
        }
        q.last = Some(std::time::Instant::now());
        (!std::mem::replace(&mut q.running, true)).then_some(q.epoch)
    }

    /// The debounce thread: wait for a quiet gap, then refresh each queued
    /// tab once with everything it was told. Exits when nothing is queued.
    fn refresh_loop(inner: &Arc<Mutex<Inner>>, queue: &Mutex<Queued>, epoch: u64) {
        loop {
            // Not under a drag (U7): what is queued stays queued, and is
            // refreshed once when the drag ends. The two locks are never
            // held together.
            if inner.lock().unwrap_or_else(|e| e.into_inner()).drag_live(std::time::Instant::now()) {
                if queue.lock().unwrap_or_else(|e| e.into_inner()).epoch != epoch {
                    return;
                }
                std::thread::sleep(DRAG_POLL);
                continue;
            }
            let batch = {
                let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                if q.epoch != epoch {
                    return; // retired: a newer thread owns the queue
                }
                match q.last {
                    Some(t) if t.elapsed() < REFRESH_QUIET => {
                        let wait = REFRESH_QUIET - t.elapsed();
                        drop(q);
                        std::thread::sleep(wait);
                        continue;
                    }
                    _ => {}
                }
                if q.tabs.is_empty() {
                    q.running = false;
                    return;
                }
                std::mem::take(&mut q.tabs)
            };
            for (tab, region) in batch {
                if queue.lock().unwrap_or_else(|e| e.into_inner()).epoch != epoch {
                    return;
                }
                match &region {
                    Some((e, r)) => _ = Self::refresh_inner(inner, tab, Some((e.as_slice(), r.as_slice()))),
                    None => _ = Self::refresh_inner(inner, tab, None),
                }
            }
        }
    }

    /// [`Self::on_notification`]'s work. `changed`: the dirty region, when
    /// the notification carries one; `None` re-declares unconditionally (a
    /// document opened, whose project may be another one).
    fn refresh_inner(cell: &Arc<Mutex<Inner>>, tab: u64, changed: DirtyRegion<'_>) -> bool {
        // Snapshot the binding and let go of the lock: the requests below
        // block until the host serves them, and the host may be waiting on
        // the runner (a command in another tab), which needs this lock.
        let (sender, project, bind_gen, selection, keep, selection_dirty, doc_dirty, picked_before, doc_gen, kept) = {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            if inner.tab != Some(tab) {
                return true;
            }
            let Some(sender) = inner.sender.clone() else { return true };
            // No project yet: only a document-opened refresh can find one.
            if inner.project.is_none() && changed.is_some() {
                return true;
            }
            let selection = inner.selection.get(&tab).cloned().unwrap_or_default();
            let keep = inner.edge_drag.as_ref().map(|d| d.declared.corridor.clone());
            let picked_before = inner.edge_picked.get(&tab).cloned();
            let kept = inner.reads.get(&tab).filter(|r| r.doc_gen == inner.doc_gen).cloned();
            (sender, inner.project.clone(), inner.bind_gen, selection, keep, std::mem::take(&mut inner.selection_dirty), std::mem::take(&mut inner.doc_dirty), picked_before, inner.doc_gen, kept)
        };
        let bound = Bound { sender, cell: Arc::clone(cell), tab, bind_gen };
        // Which corridors are selected: one read of the selected entities
        // (`None`: it could not be read, so nothing is taken for known).
        let tagged = crate::objsel::tagged_of(&bound, &selection[..selection.len().min(edge_grips::MAX_SELECTION)]).ok();
        let picked = tagged.as_ref().map(|t| picked_set(&t.iter().map(|(_, tag)| tag.clone()).collect::<Vec<_>>()));
        // Only the selection changed, and it selects the same corridors as
        // the declared grips were made for: no grip changes. Without this
        // every click on anything read every corridor and alignment entity
        // of the drawing again.
        if selection_dirty && !doc_dirty && keep.is_none() && changed.is_some_and(|(e, r)| e.is_empty() && r.is_empty()) && picked.is_some() && picked == picked_before {
            return true;
        }
        let mut project = project;
        if changed.is_none() {
            if let Some(p) = project_via_sender(&bound) {
                project = Some(p);
            }
        }
        let Some(project) = project else { return true };
        if let Some((entities, records)) = changed {
            // A selection change is relevant by itself.
            if !selection_dirty && !relevant_change(&bound, entities, records) {
                return true;
            }
        }
        // Only the selection changed since the drawing was read (nothing
        // was drawn, erased or opened since, and no command ran): that read
        // stands, and the click costs the selection's tags and the
        // declaration, not a read of every alignment, corridor and profile
        // view layer (each a host request of about 100 ms).
        let selection_only = selection_dirty && !doc_dirty && changed.is_some_and(|(e, r)| e.is_empty() && r.is_empty());
        let read = match kept.filter(|r| selection_only && r.serves(&project)) {
            Some(read) => read,
            None => match DrawingRead::through(&bound, &project, doc_gen) {
                Ok(read) => {
                    let read = Arc::new(read);
                    let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
                    if inner.tab == Some(tab) && inner.bind_gen == bind_gen {
                        inner.reads.insert(tab, Arc::clone(&read));
                    }
                    read
                }
                Err(_) => return false,
            },
        };
        let (grips, declared, regions, profiles, edges, sections) = read.declarations(&project, &selection, keep.as_deref(), tagged.as_deref().unwrap_or_default());
        crate::notif::trace(|| format!("grips declared after {}: {}", if changed.is_some() { "a change" } else { "an open" }, grips.len()));
        let declared_ok = set_via_sender(&bound, grips).is_ok();
        // A selected sample line group has its grips declared: where the
        // drawing disagrees with the project (an Undo of a grip drag, with
        // the group still selected or selected again after it) it is
        // redrawn from the project below.
        let follow = (declared_ok && !sections.is_empty()).then(|| sections.clone());
        if declared_ok {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            if inner.tab == Some(tab) && inner.bind_gen == bind_gen {
                // Break 10: the drawing changed with no command of ours (the
                // Delete key, OCS's own ERASE on loose pieces, an Undo), and
                // an object that had grips has no drawing left while the
                // project still holds it. Say so, once: the grips kept until
                // now are the record of what was drawn.
                let erased = match changed {
                    Some(_) => erased_only(inner.declared.get(&tab), inner.regions.get(&tab), &declared, &regions, &project),
                    None => Vec::new(),
                };
                inner.declared.insert(tab, declared);
                inner.regions.insert(tab, regions);
                inner.profiles.insert(tab, profiles);
                inner.edges.insert(tab, edges);
                inner.sections.insert(tab, sections);
                match picked {
                    Some(picked) => _ = inner.edge_picked.insert(tab, picked),
                    None => _ = inner.edge_picked.remove(&tab),
                }
                inner.last_error = None;
                drop(inner);
                for line in erased {
                    let _ = bound.request(PluginRequest::PushInfo(line));
                }
                if doc_dirty || changed.is_none() {
                    let shared: Arc<dyn PluginRequestSender> = Arc::new(Bound { sender: Arc::clone(&bound.sender), cell: Arc::clone(cell), tab, bind_gen });
                    Self::follow_tints(cell, &shared, tab, &project, read.regions.clone());
                }
                if let Some(sections) = follow {
                    let shared: Arc<dyn PluginRequestSender> = Arc::new(Bound { sender: Arc::clone(&bound.sender), cell: Arc::clone(cell), tab, bind_gen });
                    Self::follow_sections(cell, &shared, tab, &project, &sections);
                }
            }
        }
        // The project a document-opened refresh resolved is stored below only
        // while the binding still stands.
        if changed.is_none() {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            if inner.tab == Some(tab) && inner.bind_gen == bind_gen {
                inner.project = Some(project);
            }
        }
        declared_ok
    }

    /// [`Self::follow_tints`] on tab `tab`, for a test that has a sender
    /// and no bound host.
    #[cfg(test)]
    pub(super) fn follow_tints_now(&self, sender: &Arc<dyn PluginRequestSender>, tab: u64, project: &Project) {
        Self::follow_tints(&self.inner, sender, tab, project, None);
    }

    /// User-choices A1: a selected corridor is its region tints, so the
    /// Delete key (which no plugin sees) erases the tints and leaves the
    /// corridor, which then selects whole, with a grip on every vertex. A
    /// corridor that had tints, has none now and still has its region
    /// boundaries gets them back at once, and is told once what deletes a
    /// corridor. Once per redraw of the corridor: when the tints this put
    /// back go too (Ctrl+Z of that, or Delete again), they stay gone until
    /// the corridor is next drawn.
    ///
    /// `layer`: the region layer as this refresh already read it with the
    /// corridor layers; `None` reads it here.
    fn follow_tints(cell: &Arc<Mutex<Inner>>, sender: &Arc<dyn PluginRequestSender>, tab: u64, project: &Project, layer: Option<edge_grips::RegionLayer>) {
        let layer = match layer {
            Some(layer) => layer,
            None => match edge_grips::region_layer(sender.as_ref()) {
                Ok(layer) => layer,
                Err(_) => return,
            },
        };
        let lost: Vec<String> = {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            // Tints that are not the ones put back here: the corridor was
            // drawn again since, and a later loss is a new one.
            let restored = inner.tints_restored.entry(tab).or_default();
            restored.retain(|name, ours| layer.tints.get(name).is_none_or(|now| now.iter().all(|h| ours.contains(h))));
            let held: HashSet<String> = restored.keys().cloned().collect();
            let before = inner.tinted.insert(tab, layer.tints.keys().cloned().collect()).unwrap_or_default();
            layer.lost(&before).into_iter().filter(|n| !held.contains(n)).collect()
        };
        if lost.is_empty() {
            return;
        }
        // A command of ours erases and draws in one go; look again after a
        // moment, so a refresh between the two puts nothing beside it.
        if !cfg!(test) {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let Ok(again) = edge_grips::region_layer(sender.as_ref()) else { return };
        let before: HashSet<String> = lost.iter().cloned().collect();
        let lost = again.lost(&before);
        // The drawing changes below: what was read of it is old.
        Self::touched(cell);
        let Ok(done) = edge_grips::restore_tints(sender, project, &lost) else { return };
        if done.is_empty() {
            return;
        }
        {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            for (name, handles) in &done {
                inner.tinted.entry(tab).or_default().insert(name.to_lowercase());
                inner.tints_restored.entry(tab).or_default().insert(name.to_lowercase(), handles.clone());
            }
        }
        for (name, _) in done {
            let _ = sender.request(PluginRequest::PushInfo(say_the_buttons(&format!(
                "Civil-OCS: the Delete key erased only the region tints of corridor '{name}' (a selected corridor is its tints), so they were drawn again. To delete the corridor, select it and run ERASE or RD_ERASE, which asks first."
            ))));
        }
    }

    /// User-choices B5: Ctrl+Z after a sample line or section view grip
    /// drag puts the drawing back and leaves the project at the dragged
    /// value, so the grips (declared from the project) sit off the drawn
    /// lines. A selected group whose drawing disagrees with the project is
    /// redrawn from it, once per state: the same state seen again is the
    /// user undoing that redraw, which is theirs to do. Not during a drag.
    fn follow_sections(cell: &Arc<Mutex<Inner>>, sender: &Arc<dyn PluginRequestSender>, tab: u64, project: &Project, sections: &HashMap<u64, SectDeclared>) {
        let Ok(stale) = section_grips::out_of_step(sender.as_ref(), project, sections) else { return };
        let fresh: Vec<section_grips::OutOfStep> = {
            let mut inner = cell.lock().unwrap_or_else(|e| e.into_inner());
            if inner.dragging() {
                return;
            }
            // Kept while the group is in step again: the next Ctrl+Z undoes
            // our redraw and shows this very state, and must not be fought.
            // A new project state has a new key; a new drag clears them.
            let seen = inner.section_followed.entry(tab).or_default();
            stale.into_iter().filter(|s| !seen.contains(&s.key)).collect()
        };
        if fresh.is_empty() {
            return;
        }
        // A command of ours saves the project first and redraws next. Look
        // again after a moment, so a refresh that ran between the two does
        // not redraw beside it.
        if !cfg!(test) {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        let Ok(again) = section_grips::out_of_step(sender.as_ref(), project, sections) else { return };
        let fresh: Vec<section_grips::OutOfStep> = fresh.into_iter().filter(|s| again.contains(s)).collect();
        if fresh.is_empty() {
            return;
        }
        cell.lock().unwrap_or_else(|e| e.into_inner()).section_followed.entry(tab).or_default().extend(fresh.iter().map(|s| s.key.clone()));
        // The drawing changes below: what was read of it is old.
        Self::touched(cell);
        if let Err(e) = section_grips::follow_project(sender, project, &fresh) {
            let _ = sender.request(PluginRequest::PushOutput(format!("  warning: the sample lines were not redrawn from the project: {e}")));
        }
    }

    /// One custom grip event from the host.
    pub fn on_event(&self, host: &mut dyn HostApi, event: CustomGripEvent) -> CustomGripResponse {
        self.lock().grip_event = Some(std::time::Instant::now());
        match event.phase {
            CustomGripPhase::Begin => self.begin(host, event),
            CustomGripPhase::Move => self.moving(host, event),
            CustomGripPhase::Settle => self.settle(host, event),
            CustomGripPhase::Cancel => {
                let mut inner = self.lock();
                inner.drag = None;
                inner.region_drag = None;
                inner.prof_drag = None;
                inner.section_drag = None;
                let edge = inner.edge_drag.take().is_some();
                drop(inner);
                // The selection may have changed under the drag.
                if edge {
                    self.refresh(host);
                }
                CustomGripResponse::default()
            }
        }
    }

    fn begin(&self, host: &mut dyn HostApi, event: CustomGripEvent) -> CustomGripResponse {
        let tab = host.tab_id();
        let edge = self.lock().edges.get(&tab).and_then(|m| m.get(&event.grip_id)).cloned();
        if let Some(decl) = edge {
            let drag = match edge_grips::begin(host, &decl) {
                Ok(drag) => Some(drag),
                Err(why) => {
                    host.push_error(&format!("Civil-OCS: {why}"));
                    None
                }
            };
            let refused = drag.is_none();
            {
                let mut inner = self.lock();
                inner.drag = None;
                inner.region_drag = None;
                inner.prof_drag = None;
                inner.section_drag = None;
                inner.edge_drag = drag;
            }
            // The refusal says "refreshed now": make it true at once.
            if refused {
                self.refresh(host);
            }
            return CustomGripResponse::default();
        }
        self.lock().edge_drag = None;
        let section = self.lock().sections.get(&tab).and_then(|m| m.get(&event.grip_id)).cloned();
        if let Some(decl) = section {
            let drag = match section_grips::begin(host, &decl) {
                Ok(drag) => Some(drag),
                Err(why) => {
                    host.push_error(&format!("Civil-OCS: {why}"));
                    None
                }
            };
            let refused = drag.is_none();
            {
                let mut inner = self.lock();
                inner.drag = None;
                inner.region_drag = None;
                inner.prof_drag = None;
                inner.section_drag = drag;
            }
            // The refusal says "refreshed now": make it true at once.
            if refused {
                self.refresh(host);
            }
            return CustomGripResponse::default();
        }
        self.lock().section_drag = None;
        let profile = self.lock().profiles.get(&tab).and_then(|m| m.get(&event.grip_id)).cloned();
        if let Some(decl) = profile {
            let drag = match profile_grips::begin(host, &decl) {
                Ok(drag) => Some(drag),
                Err(why) => {
                    host.push_error(&format!("Civil-OCS: {why}"));
                    None
                }
            };
            let refused = drag.is_none();
            {
                let mut inner = self.lock();
                inner.drag = None;
                inner.region_drag = None;
                inner.prof_drag = drag;
            }
            // The refusal says "refreshed now": make it true at once.
            if refused {
                self.refresh(host);
            }
            return CustomGripResponse::default();
        }
        self.lock().prof_drag = None;
        let region = self.lock().regions.get(&tab).and_then(|m| m.get(&event.grip_id)).cloned();
        if let Some(decl) = region {
            let drag = match region_grips::begin(host, &decl) {
                Ok(drag) => Some(drag),
                Err(why) => {
                    host.push_error(&format!("Civil-OCS: {why}"));
                    None
                }
            };
            let refused = drag.is_none();
            {
                let mut inner = self.lock();
                inner.drag = None;
                inner.region_drag = drag;
            }
            // The refusal says "refreshed now": make it true at once.
            if refused {
                self.refresh(host);
            }
            return CustomGripResponse::default();
        }
        self.lock().region_drag = None;
        let declared = self.lock().declared.get(&tab).and_then(|m| m.get(&event.grip_id)).cloned();
        let Some(declared) = declared else {
            host.push_error(&format!("Civil-OCS: {}", stale_grip("the drawing")));
            self.refresh(host);
            return CustomGripResponse::default();
        };
        let session = match current_session(host, &declared) {
            Ok(session) => Some(session),
            Err(why) => {
                host.push_error(&format!("Civil-OCS: {why}"));
                None
            }
        };
        self.lock().drag = Some(ActiveDrag { declared, session, noted: false });
        CustomGripResponse::default()
    }

    fn moving(&self, host: &mut dyn HostApi, event: CustomGripEvent) -> CustomGripResponse {
        let mut inner = self.lock();
        if let Some(drag) = inner.edge_drag.as_mut() {
            let (preview, note) = drag.moving(event.point);
            drop(inner);
            if let Some(e) = note {
                host.push_output(&format!("  Can't drop here: {e}"));
            }
            return CustomGripResponse { preview, ..CustomGripResponse::default() };
        }
        if let Some(drag) = inner.section_drag.as_mut() {
            let (preview, note) = drag.moving(event.point);
            drop(inner);
            if let Some(e) = note {
                host.push_output(&format!("  Can't drop here: {e}"));
            }
            return CustomGripResponse { preview, ..CustomGripResponse::default() };
        }
        if let Some(drag) = inner.prof_drag.as_mut() {
            let (preview, note) = drag.moving(event.point);
            drop(inner);
            if let Some(e) = note {
                host.push_output(&format!("  Can't drop here: {e}"));
            }
            return CustomGripResponse { preview, ..CustomGripResponse::default() };
        }
        if let Some(drag) = inner.region_drag.as_mut() {
            let (preview, note) = drag.moving(event.point);
            drop(inner);
            if let Some(e) = note {
                host.push_output(&format!("  Can't drop here: {e}"));
            }
            return CustomGripResponse { preview, ..CustomGripResponse::default() };
        }
        let Some(drag) = inner.drag.as_mut() else { return CustomGripResponse::default() };
        let Some(session) = drag.session.as_mut() else { return CustomGripResponse::default() };
        match session.drag(drag.declared.kind.engine(), plan_point(event.point)) {
            Ok(_) => preview(session.alignment()),
            Err(e) => {
                if !drag.noted {
                    host.push_output(&format!("  Can't drop here: {e}"));
                    drag.noted = true;
                }
                CustomGripResponse::default()
            }
        }
    }

    fn settle(&self, host: &mut dyn HostApi, event: CustomGripEvent) -> CustomGripResponse {
        let edge = self.lock().edge_drag.take();
        if let Some(drag) = edge {
            // One save (the corridor and its edge lines), one undo step.
            if let Err(e) = edge_grips::settle(host, &drag, event.point) {
                host.push_error(&format!("Civil-OCS: the edge of corridor '{}' was not moved: {e}", drag.declared.corridor));
            }
            // The rebuild drew the corridor again, which took its old
            // entities out of the selection: select it again, so its edge
            // grips stay for the next drag.
            edge_grips::reselect(host, &drag.declared.corridor);
            self.refresh(host);
            return CustomGripResponse::default();
        }
        let section = self.lock().section_drag.take();
        if let Some(drag) = section {
            // A new drag: what was redrawn from the project before it is
            // history (see `follow_sections`).
            self.lock().section_followed.clear();
            // The typed command does the edit: its checks, its save through
            // the version history, its one undo step, its message.
            match drag.settle(event.point) {
                Ok(Some(section_grips::Settle::SampleLines(line))) => super::sample_lines(host, &line),
                Ok(Some(section_grips::Settle::Move(line))) => super::object_move(host, &line),
                Ok(None) => {}
                Err(e) => host.push_error(&format!("Civil-OCS: sample line group '{}' was not changed: {e}", drag.declared.group)),
            }
            // The redraw replaced the selected entities: select the group
            // again, so its grips stay for the next drag.
            section_grips::reselect(host, &drag.declared);
            self.refresh(host);
            return CustomGripResponse::default();
        }
        let profile = self.lock().prof_drag.take();
        if let Some(drag) = profile {
            // The typed command does the edit: its checks, its one undo
            // step, its message.
            match drag.settle(event.point) {
                Ok(Some(profile_grips::Settle::PviMove(line))) => super::pvi_move(host, &line),
                Ok(Some(profile_grips::Settle::PviCurve(line))) => super::pvi_curve(host, &line),
                Ok(Some(profile_grips::Settle::Move(line))) => super::object_move(host, &line),
                Ok(None) => {}
                Err(e) => host.push_error(&format!("Civil-OCS: profile view '{}' was not changed: {e}", drag.declared.view)),
            }
            self.refresh(host);
            return CustomGripResponse::default();
        }
        let region = self.lock().region_drag.take();
        if let Some(drag) = region {
            match drag.settle_line(event.point) {
                Ok(Some(line)) => super::corr_region(host, &line),
                Ok(None) => {}
                Err(e) => host.push_error(&format!("Civil-OCS: the region boundary of '{}' was not moved: {e}", drag.declared.corridor)),
            }
            self.refresh(host);
            return CustomGripResponse::default();
        }
        let Some(mut drag) = self.lock().drag.take() else { return CustomGripResponse::default() };
        let Some(mut session) = drag.session.take() else { return CustomGripResponse::default() };
        let kind = drag.declared.kind;
        let to = plan_point(event.point);
        let values = match session.drag(kind.engine(), to) {
            Ok(values) => values,
            Err(e) => {
                host.push_error(&format!("Civil-OCS: the {} was not changed: {e}", kind.what()));
                self.refresh(host);
                return CustomGripResponse::default();
            }
        };
        // A drag that ended where it started writes nothing.
        if !session.commit_drag() {
            self.refresh(host);
            return CustomGripResponse::default();
        }
        // Where the engine put the grip: a start or end drag is projected
        // onto its leg, so this can sit away from the settle's point.
        let landed = session.grip_point(kind.engine()).unwrap_or(to);
        let data = match session.data() {
            Ok(data) => data,
            Err(e) => {
                host.push_error(&format!("Civil-OCS: the {} was not saved: {e}", kind.what()));
                return CustomGripResponse::default();
            }
        };
        let p = match project::current(host) {
            Ok(p) => p,
            Err(e) => {
                host.push_error(&format!("Civil-OCS: the {} was not saved: {e}", kind.what()));
                return CustomGripResponse::default();
            }
        };
        // The editor window's save, through the version history: the
        // alignment, its offsets, its surface profiles and the corridor
        // marks, recorded so the history's Restore can put the PI (or the
        // radius) back. The save is marked `drawn`: this callback redraws
        // the alignment itself, so the history watcher must not draw it
        // again in a second undo group.
        let recorded = match history::apply_drawn(&p.core(), &drag.declared.alignment, &data, kind.label()) {
            Ok(recorded) => recorded,
            Err(e) => {
                host.push_error(&format!("Civil-OCS: the {} was not saved: {e}", kind.what()));
                return CustomGripResponse::default();
            }
        };
        if !recorded.applied.resampled.is_empty() {
            host.push_output(&format!("  Re-sampled {}.", plural(recorded.applied.resampled.len(), "existing-ground profile")));
        }
        for s in &recorded.applied.skipped {
            host.push_output(&format!("  warning: profile '{}' not re-sampled: {}", s.name, s.reason));
        }
        // The PI table and the rebuilt offsets' tables are kept in step with
        // the save (`save_review::apply`), so the next drag on the alignment
        // or on an offset is not blocked as an unapplied table. The history
        // entry recorded them, so Restore puts the alignment, the offsets and
        // their tables back together.
        host.push_undo(&undo_label(kind.undo_verb(), &drag.declared.alignment));
        if let Err(e) = draw_alignment(host, &data) {
            host.push_output(&format!("  {}", e));
        }
        update_offsets(host, &p, &drag.declared.alignment);
        // What a drawn save leaves to the command: the profile views drawn
        // here of the alignment (or of an offset it rebuilt, or of an
        // alignment whose profiles were re-sampled) show moved stations.
        super::profile::redraw_drawn_views(host, &p, &recorded.save.alignments);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: alignment '{}': {}. Saved (RD_RESTORE LAST takes it back).",
            drag.declared.alignment,
            kind.done(&values, landed)
        )));
        self.refresh(host);
        CustomGripResponse::default()
    }
}

/// The binding a background refresh works under. Each request first checks
/// that the tab is still bound and the binding unchanged, and the lock is
/// never held across the request: a request in flight when its tab closes
/// never returns, so nothing else may wait behind it.
struct Bound {
    sender: Arc<dyn PluginRequestSender>,
    cell: Arc<Mutex<Inner>>,
    tab: u64,
    bind_gen: u64,
}

impl PluginRequestSender for Bound {
    fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
        {
            let inner = self.cell.lock().unwrap_or_else(|e| e.into_inner());
            if inner.tab != Some(self.tab) || inner.bind_gen != self.bind_gen {
                return Err(PluginRequestError("the tab is no longer bound".into()));
            }
        }
        self.sender.request(req)
    }
}

/// The grips of the drawing's alignments, and what each one means: one per
/// interior PI, anchored to one of that alignment's drawn entities (ownership
/// scoping only).
fn declarations(host: &mut dyn HostApi, p: &Project) -> (Vec<PluginGrip>, HashMap<u64, Declared>) {
    // One anchor per drawn alignment: its stored spelling and a drawn entity.
    // One query of the alignment layers (as the sender's read): a record
    // read per entity was a host request per entity, after every command.
    let mut anchors: HashMap<String, (String, Handle)> = HashMap::new();
    for (h, tag) in draw::tagged_on_family(host, ALIGN_FAMILY, &draw::ALIGN_LAYERS) {
        if tag.kind == "ALIGN" {
            anchors.entry(tag.name.to_lowercase()).or_insert((tag.name.clone(), h));
        }
    }
    // Name order, as [`DrawingRead::through`] has it: a HashMap walks in a
    // different order every run, and the grips would follow it.
    let mut anchors: Vec<(String, (String, Handle))> = anchors.into_iter().collect();
    anchors.sort_by(|a, b| a.0.cmp(&b.0));
    grips_for(p, anchors.into_iter().map(|(_, a)| a))
}

/// The alignments' grips and the corridors' region grips, in one batch (a
/// declaration replaces the plugin's whole set).
fn all_declarations(host: &mut dyn HostApi, p: &Project, selection: &[Handle], keep: Option<&str>) -> AllDeclared {
    let (mut grips, declared) = declarations(host, p);
    let mut corridors: HashMap<String, (String, Handle)> = HashMap::new();
    let mut lines = region_grips::BoundaryLines::new();
    if region_grips::grips_on() {
        let layers = crate::corrstyle::project_layers(p);
        let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
        // One query of the corridor layer family: a record read per
        // corridor entity was a host request each, after every command.
        for (h, tag) in draw::tagged_on_family(host, crate::corrstyle::CORR_FAMILY, &layers) {
            if tag.kind == "CORR" {
                corridors.entry(tag.name.to_lowercase()).or_insert((tag.name, h));
            }
        }
        // The drawn boundary lines, where the grips go.
        let mut handles = Vec::new();
        host.document_reader().for_each_entity(&mut |e| {
            if e.layer_name.eq_ignore_ascii_case(crate::corrstyle::LAYER_CORR_RGN) {
                handles.push(e.handle);
            }
        });
        if !handles.is_empty() {
            if let Ok(list) = host.entities_batch(&handles) {
                lines = region_grips::boundary_lines(list.iter().flatten());
            }
        }
    }
    let mut corridors: Vec<(String, (String, Handle))> = corridors.into_iter().collect();
    corridors.sort_by(|a, b| a.0.cmp(&b.0));
    let corridors: Vec<(String, Handle)> = corridors.into_iter().map(|(_, a)| a).collect();
    let (more, regions) = region_grips::grips_for(p, corridors.clone(), &lines);
    grips.extend(more);
    // The drawn profile views: one grid entity each. The grid is read in
    // one batch (a view's grid is hundreds of lines; a tag read apiece
    // would be a host round trip apiece).
    let mut handles = Vec::new();
    host.document_reader().for_each_entity(&mut |e| {
        if e.layer_name.eq_ignore_ascii_case(crate::pview::LAYER_PROF_GRID) {
            handles.push(e.handle);
        }
    });
    let mut views: HashMap<String, (String, Handle)> = HashMap::new();
    if !handles.is_empty() {
        if let Ok(list) = host.entities_batch(&handles) {
            for (h, e) in handles.iter().zip(&list) {
                let tag = e.as_ref().and_then(|e| e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record));
                // A test host keeps the records beside the entities.
                let tag = if cfg!(test) { tag.or_else(|| Tag::read(host, *h)) } else { tag };
                if let Some(tag) = tag.filter(|t| t.kind == "PVIEW") {
                    views.entry(tag.name.to_lowercase()).or_insert((tag.name, *h));
                }
            }
        }
    }
    let mut views: Vec<(String, (String, Handle))> = views.into_iter().collect();
    views.sort_by(|a, b| a.0.cmp(&b.0));
    let (more, profiles) = profile_grips::grips_for(p, views.into_iter().map(|(_, a)| a));
    grips.extend(more);
    // The edge grips last, with what the host's cap leaves: they are the
    // ones that can be thinned out.
    // Only the selected corridors' (and a dragged one's).
    let picked: Vec<String> = if edge_grips::grips_on() {
        selection.iter().take(edge_grips::MAX_SELECTION).filter_map(|h| Tag::read(host, *h)).filter(|t| t.kind == "CORR").map(|t| t.name.to_lowercase()).collect()
    } else {
        Vec::new()
    };
    let corridors = corridors.into_iter().filter(|(name, _)| picked.contains(&name.to_lowercase()) || keep.is_some_and(|k| k.eq_ignore_ascii_case(name)));
    let (more, edges) = edge_grips::grips_for(p, corridors, edge_grips::MAX_PLUGIN_GRIPS.saturating_sub(grips.len()));
    grips.extend(more);
    // The selected sample line groups and section views.
    let (lines, views) = section_grips::chosen(selection.iter().take(edge_grips::MAX_SELECTION).filter_map(|h| Some((*h, Tag::read(host, *h)?))));
    let (more, sections) = section_grips::grips_for(p, lines, views, edge_grips::MAX_PLUGIN_GRIPS.saturating_sub(grips.len()));
    grips.extend(more);
    (grips, declared, regions, profiles, edges, sections)
}

/// The corridors (lower case, in order, once each) that have a piece among
/// the entities these tags are of: the ones a selection selects.
fn corridor_set(tags: impl Iterator<Item = Tag>) -> Vec<String> {
    let mut names: Vec<String> = tags.filter(|t| t.kind == "CORR").map(|t| t.name.to_lowercase()).collect();
    names.sort();
    names.dedup();
    names
}

/// What of a selection (its tags) decides which grips are declared: the
/// selected corridors (while the edge grips are on) and the selected
/// sample line and section view groups. Two selections with the same set
/// declare the same grips.
fn picked_set(tags: &[Tag]) -> Vec<String> {
    let mut set = match edge_grips::grips_on() {
        true => corridor_set(tags.iter().cloned()),
        false => Vec::new(),
    };
    set.extend(section_grips::selection_keys(tags));
    set
}

/// One declaration batch: the grips, and what the alignment, region and
/// profile view grips among them mean.
type AllDeclared = (Vec<PluginGrip>, HashMap<u64, Declared>, HashMap<u64, RegionDeclared>, HashMap<u64, ProfDeclared>, HashMap<u64, EdgeDeclared>, HashMap<u64, SectDeclared>);

/// The alignment layers, as one host layer query pattern.
const ALIGN_FAMILY: &str = "C-ALIGN*";

/// What a declaration needs from the drawing, read through the plugin
/// request sender: one host request for the alignment layers, one for the
/// corridor layer family (and one for each code's own layer outside it),
/// one for the profile view grids.
struct DrawingRead {
    /// [`Inner::doc_gen`] when the read started.
    doc_gen: u64,
    /// The project it was read for, and the corridor layers its styles
    /// named then (`None`: the region grips were off, so none was read).
    project: std::path::PathBuf,
    layers: Option<Vec<String>>,
    /// One anchor per drawn alignment (name, a drawn entity), by name.
    alignments: Vec<(String, Handle)>,
    /// Every drawn corridor's entities, by lowercased name.
    tagged: HashMap<String, Vec<Handle>>,
    /// The drawn region boundary lines.
    lines: region_grips::BoundaryLines,
    /// What the region layer holds of each corridor (`None`: not read).
    regions: Option<edge_grips::RegionLayer>,
    /// One anchor per drawn profile view, by name.
    views: Vec<(String, Handle)>,
}

impl DrawingRead {
    /// The corridor layers a read for `p` asks for now.
    fn layers_of(p: &Project) -> Option<Vec<String>> {
        region_grips::grips_on().then(|| crate::corrstyle::project_layers(p))
    }

    /// Whether this read is the one a declaration for `p` would make now.
    fn serves(&self, p: &Project) -> bool {
        self.project == p.dir && self.layers == Self::layers_of(p)
    }

    fn through(sender: &dyn PluginRequestSender, p: &Project, doc_gen: u64) -> Result<Self, String> {
        let mut alignments: Vec<(String, Handle)> = crate::corridor_watch::tagged_pattern(sender, ALIGN_FAMILY, &draw::ALIGN_LAYERS, "ALIGN")?
            .into_iter()
            .filter_map(|(name, handles)| handles.first().map(|h| (name, *h)))
            .collect();
        alignments.sort_by(|a, b| a.0.cmp(&b.0));
        let layers = Self::layers_of(p);
        let mut tagged: HashMap<String, Vec<Handle>> = HashMap::new();
        let mut lines = region_grips::BoundaryLines::new();
        let mut regions = None;
        if let Some(layers) = &layers {
            let names: Vec<&str> = layers.iter().map(String::as_str).collect();
            let entities = crate::corridor_watch::on_corridor_layers(sender, &names)?;
            regions = Some(edge_grips::region_layer_of(entities.iter().filter(|e| e.common().layer.eq_ignore_ascii_case(crate::corrstyle::LAYER_CORR_RGN))));
            for e in &entities {
                let c = e.common();
                if let Some(tag) = c.extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record).filter(|t| t.kind == "CORR") {
                    tagged.entry(tag.name.to_lowercase()).or_default().push(c.handle);
                }
            }
            lines = region_grips::boundary_lines(entities.iter());
        }
        let mut views: Vec<(String, Handle)> = crate::corridor_watch::tagged(sender, &[crate::pview::LAYER_PROF_GRID], "PVIEW")?.into_iter().filter_map(|(name, handles)| handles.first().map(|h| (name, *h))).collect();
        views.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Self { doc_gen, project: p.dir.clone(), layers, alignments, tagged, lines, regions, views })
    }

    /// [`all_declarations`] from this read: the grips are worked out from
    /// the project's files as they are now.
    fn declarations(&self, p: &Project, selection: &[Handle], keep: Option<&str>, tagged_selection: &[(Handle, Tag)]) -> AllDeclared {
        let (mut grips, declared) = grips_for(p, self.alignments.iter().cloned());
        let mut corridors: Vec<(String, Handle)> = Vec::new();
        let mut edge_anchors: Vec<(String, Handle)> = Vec::new();
        if self.layers.is_some() {
            edge_anchors = edge_grips::chosen(&self.tagged, selection, keep);
            corridors = self.tagged.iter().filter_map(|(name, handles)| handles.first().map(|h| (name.clone(), *h))).collect();
            corridors.sort_by(|a, b| a.0.cmp(&b.0));
        }
        let (more, regions) = region_grips::grips_for(p, corridors, &self.lines);
        grips.extend(more);
        let (more, profiles) = profile_grips::grips_for(p, self.views.iter().cloned());
        grips.extend(more);
        let (more, edges) = edge_grips::grips_for(p, edge_anchors, edge_grips::MAX_PLUGIN_GRIPS.saturating_sub(grips.len()));
        grips.extend(more);
        let (lines, views) = section_grips::chosen(tagged_selection.iter().cloned());
        let (more, sections) = section_grips::grips_for(p, lines, views, edge_grips::MAX_PLUGIN_GRIPS.saturating_sub(grips.len()));
        grips.extend(more);
        (grips, declared, regions, profiles, edges, sections)
    }
}

/// The shared core: each drawn alignment's ends, its interior PIs, one grip
/// each, a radius grip on each of their simple circular curves, and a
/// triangle grip at each spiral's tangent point.
fn grips_for(p: &Project, anchors: impl IntoIterator<Item = (String, Handle)>) -> (Vec<PluginGrip>, HashMap<u64, Declared>) {
    let mut grips = Vec::new();
    let mut declared = HashMap::new();
    for (name, anchor) in anchors {
        let Ok(data) = p.alignment_stored(&name) else { continue };
        let stored = data.name.clone().unwrap_or(name);
        let Ok(a) = Alignment::new(&data) else { continue };
        let Ok(pis) = build::to_pis(&a) else { continue };
        // Only grips the editor's session can drag are declared: a session
        // that can't open offers none, and a local session (an alignment
        // that doesn't round trip, edited as it is) keeps the alignment's
        // ends where they are, so it has no end grips.
        let Ok(session) = open_session(&data) else { continue };
        let ends = session.mode() == RebuildMode::Full;
        // The PIs a stored two-curve PI was split into: each half is a
        // simple curve, but the pair is one PI with two curves and gets no
        // radius grip (the help says so).
        let two_curve = build::two_curve_pis(&a).unwrap_or_default();
        let fp = fingerprint(&pis);
        let mut add = |kind: Kind, point: Point, axis: Option<[f64; 3]>, shape: PluginGripShape| {
            let id = grip_id(&stored, kind);
            grips.push(PluginGrip {
                grip_id: id,
                anchor: Some(anchor),
                point: [point.e, point.n, 0.0],
                axis,
                shape,
                xy_plane: false,
            });
            declared.insert(id, Declared { alignment: stored.clone(), kind, anchor, fingerprint: fp });
        };
        // The alignment's ends: the engine slides them along the first and
        // last legs.
        if ends {
            if let (Some(first), Some(last)) = (pis.first(), pis.last()) {
                add(Kind::Start, first.point, None, PluginGripShape::Square);
                add(Kind::End, last.point, None, PluginGripShape::Square);
            }
        }
        for (pi, q) in pis.iter().enumerate().take(pis.len().saturating_sub(1)).skip(1) {
            add(Kind::Pi { pi }, q.point, None, PluginGripShape::Circle);
            // A radius grip at the curve's mid-arc point. Its axis runs from
            // the PI through that point, so a drag changes the radius and
            // leaves the PI and both tangents where they are.
            if simple_circular(q) && !two_curve.get(pi).copied().unwrap_or(false) {
                if let Ok(mid) = session.grip_point(Grip::Radius { index: pi }) {
                    if let Some(axis) = bisector(q.point, mid) {
                        add(Kind::Radius { pi }, mid, Some(axis), PluginGripShape::Triangle);
                    }
                }
            }
            // A triangle at each existing spiral's tangent point. No axis:
            // the engine projects the drag onto the leg, as the editor does.
            for (kind, length) in [(Kind::SpiralIn { pi }, q.spiral_in), (Kind::SpiralOut { pi }, q.spiral_out)] {
                if length <= 0.0 {
                    continue;
                }
                let Ok(point) = session.grip_point(kind.engine()) else { continue };
                add(kind, point, None, PluginGripShape::Triangle);
            }
        }
    }
    (grips, declared)
}

/// The world direction from `pi` to the curve's mid-arc point: the PI's
/// bisector, along which the radius grip's drag is constrained.
fn bisector(pi: Point, mid: Point) -> Option<[f64; 3]> {
    let (dn, de) = (mid.n - pi.n, mid.e - pi.e);
    let length = dn.hypot(de);
    if length <= 1e-9 {
        return None;
    }
    Some([de / length, dn / length, 0.0])
}

/// Send a grip batch through the plugin request sender.
fn set_via_sender(sender: &dyn PluginRequestSender, grips: Vec<PluginGrip>) -> Result<(), String> {
    match sender.request(PluginRequest::SetPluginGrips { grips }) {
        Ok(PluginResponse::SetPluginGripsResult(result)) => result,
        Ok(PluginResponse::Error(e)) => Err(e),
        Ok(other) => Err(format!("unexpected answer declaring PI grips: {other:?}")),
        Err(e) => Err(e.to_string()),
    }
}

/// What to tell the user when alignments or corridors that were drawn (they
/// had grips: `before`) are not drawn any more (`after`) and the project
/// still has them: the drawing lost them, the project did not, and the next
/// redraw would bring them back unasked. One line each, with both ways out.
fn erased_only(
    before: Option<&HashMap<u64, Declared>>,
    before_regions: Option<&HashMap<u64, RegionDeclared>>,
    after: &HashMap<u64, Declared>,
    after_regions: &HashMap<u64, RegionDeclared>,
    p: &Project,
) -> Vec<String> {
    let names = |it: &mut dyn Iterator<Item = &String>| {
        let mut v: Vec<String> = it.cloned().collect();
        v.sort();
        v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        v
    };
    let mut out = Vec::new();
    let now = names(&mut after.values().map(|d| &d.alignment));
    for name in before.map(|m| names(&mut m.values().map(|d| &d.alignment))).unwrap_or_default() {
        if !now.iter().any(|n| n.eq_ignore_ascii_case(&name)) && p.alignment_stored(&name).is_ok() {
            out.push(say_the_buttons(&format!(
                "Civil-OCS: alignment '{name}' was erased from the drawing only; it is still in the project. RD_ALIGNDRAW draws it again; RD_ALIGNDELETE deletes it."
            )));
        }
    }
    let now = names(&mut after_regions.values().map(|d| &d.corridor));
    let corridors = p.corridors();
    for name in before_regions.map(|m| names(&mut m.values().map(|d| &d.corridor))).unwrap_or_default() {
        if !now.iter().any(|n| n.eq_ignore_ascii_case(&name)) && corridors.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
            out.push(say_the_buttons(&format!(
                "Civil-OCS: corridor '{name}' was erased from the drawing only; it is still in the project. To draw it again, type RD_REBUILD {}; RD_CORRDELETE deletes it.",
                name.replace(' ', "_")
            )));
        }
    }
    out
}

/// Whether a dirty region touches an alignment's drawing: one of its entities
/// changed, or its tag record did. An empty region means "too much changed /
/// unknown", so everything is walked.
fn relevant_change(sender: &dyn PluginRequestSender, entities: &[Handle], records: &[(Handle, String)]) -> bool {
    if entities.is_empty() && records.is_empty() {
        return true;
    }
    if records.iter().any(|(_, app)| app.eq_ignore_ascii_case(draw::XDATA_APP)) {
        return true;
    }
    if entities.is_empty() {
        return false;
    }
    let Ok(PluginResponse::GetEntitiesBatchResult(Ok(list))) = sender.request(PluginRequest::GetEntitiesBatch { handles: entities.to_vec() }) else {
        return true; // can't tell: refresh rather than miss a change
    };
    list.iter().any(|e| match e {
        // A deleted entity may have been an alignment's.
        None => true,
        Some(entity) => {
            let c = entity.common();
            let tag = c.extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record);
            // F1.6: a corridor's drawing carries its region grips.
            // B5: a sample line group's drawing carries its grips too (an
            // Undo that brings its old lines back).
            tag.as_ref().is_some_and(|t| matches!(t.kind.as_str(), "CORR" | "PVIEW" | "PROFILE" | "SAMP" | "SVIEW"))
                || draw::ALIGN_LAYERS.iter().any(|l| l.eq_ignore_ascii_case(&c.layer)) && tag.is_some_and(|t| t.kind == "ALIGN")
        }
    })
}

/// The project a document names, read through the plugin request sender: the
/// drawing's `CIVIL`/`PROJECT` XRecord, then the current project setting.
/// The drawing's link is authoritative (`project::resolve`): a link to a
/// missing project declares no grips rather than another project's.
fn project_via_sender(sender: &dyn PluginRequestSender) -> Option<Project> {
    project::current_via_sender(sender)
}

/// `[x, y, z]` world → a plan point.
fn plan_point(pt: [f64; 3]) -> Point {
    Point::new(pt[1], pt[0])
}

/// The alignment's plan line, for the drag preview.
fn preview(a: &Alignment) -> CustomGripResponse {
    let mut pts: Vec<[f64; 3]> = Vec::new();
    for e in &a.elements {
        for q in e.stroke(0.1) {
            let v = [q.e, q.n, 0.0];
            if pts.last() != Some(&v) {
                pts.push(v);
            }
        }
    }
    let preview = if pts.len() >= 2 { vec![PreviewWire::new(pts)] } else { Vec::new() };
    CustomGripResponse { preview, ..CustomGripResponse::default() }
}

/// Check that the declaration still matches the drawing and the stored
/// alignment, and open the editor's session on it. Every refusal says what is
/// out of date, so a stale drawing is never guessed at.
/// The one sentence for a grip that no longer matches what it was shown
/// for (ux-interaction break 7). The caller refreshes the grips at once,
/// so "refreshed now" is true when the user reads it.
pub(super) fn stale_grip(what: &str) -> String {
    format!("that grip was out of date ({what} changed since it was shown). It is refreshed now: drag it again.")
}

fn current_session(host: &mut dyn HostApi, decl: &Declared) -> Result<EditSession, String> {
    let name = &decl.alignment;
    match Tag::read(host, decl.anchor) {
        Some(tag) if tag.kind == "ALIGN" && tag.name.eq_ignore_ascii_case(name) => {}
        _ => {
            return Err(format!(
                "the drawing of '{name}' is out of date: the grip's drawn alignment is gone. Run RD_ALIGNREDRAW {name} first."
            ))
        }
    }
    let p = project::current(host).map_err(|e| format!("the grip cannot read the project: {e}"))?;
    let data = p
        .alignment_stored(name)
        .map_err(|_| format!("the drawing of '{name}' is out of date: the project has no alignment '{name}' any more"))?;
    let a = Alignment::new(&data).map_err(|e| format!("'{name}' doesn't build: {e}"))?;
    let pis = build::to_pis(&a).map_err(|e| format!("'{name}' can't be edited by its PIs: {e}"))?;
    let stale = decl.kind.index().is_some_and(|i| i >= pis.len()) || fingerprint(&pis) != decl.fingerprint;
    if stale {
        return Err(format!(
            "the drawing of '{name}' is out of date with the project: {} is not where the grip has it. Run RD_ALIGNREDRAW {name} first.",
            decl.kind.stale_subject()
        ));
    }
    // A radius grip only exists on a simple circular curve; anything else
    // (spirals, a second curve, a curve removed) is refused, never guessed.
    if let Kind::Radius { pi } = decl.kind {
        let q = &pis[pi];
        // The session's table splits a stored two-curve PI into two PIs, so
        // the pair shows as two simple curves: ask the stored alignment
        // which of its PIs it merges, as the help defines "two curves".
        let two_curve = build::two_curve_pis(&a).is_ok_and(|m| m.get(pi).copied().unwrap_or(false));
        let reason = if q.spiral_in > 0.0 || q.spiral_out > 0.0 || q.spiral_in2 > 0.0 || q.spiral_out2 > 0.0 {
            Some("its curve has spirals")
        } else if two_curve || q.radius2.is_some() {
            Some("its PI has two curves")
        } else if q.radius.is_none_or(|r| r <= 0.0) {
            Some("its curve has no radius any more")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(format!(
                "the radius grip at PI {} of '{name}' is gone: {reason}, and a radius grip needs a simple circular curve. Run RD_ALIGNREDRAW {name} first.",
                pi + 1
            ));
        }
    }
    // A spiral grip needs its spiral; one removed since the declaration is
    // refused, never guessed.
    if let Kind::SpiralIn { pi } | Kind::SpiralOut { pi } = decl.kind {
        let entry = matches!(decl.kind, Kind::SpiralIn { .. });
        let (what, length) = if entry { ("entry", pis[pi].spiral_in) } else { ("exit", pis[pi].spiral_out) };
        if length <= 0.0 {
            return Err(format!(
                "the {what} spiral grip at PI {} of '{name}' is gone: that PI has no {what} spiral any more. Run RD_ALIGNREDRAW {name} first.",
                pi + 1
            ));
        }
    }
    let table = p.pi_table_path(name);
    if table.exists() && pitable::read(&table).is_ok_and(|t| pitable::unchanged(&a, &t) == Some(false)) {
        return Err(format!(
            "the PI table of '{name}' has changes not applied yet. Apply them (RD_ALIGNREDRAW {name}) or delete {} first.",
            table.display()
        ));
    }
    open_session(&data).map_err(|e| format!("'{name}' can't be edited from its PIs: {e}"))
}

/// The editor window's opening: the full rebuild when the round trip is
/// exact, otherwise edit-as-is with the moved PI's curve turning onto its new
/// legs. The declarations use the same session, so a declared radius grip
/// sits exactly where its drag computes it.
fn open_session(data: &AlignmentData) -> Result<EditSession, String> {
    match round_trip(data) {
        RoundTrip::Exact => EditSession::open(data),
        _ => EditSession::open_around_with(data, MoveRule::FollowLegs),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn many_notifications_queue_one_refresh_per_tab() {
        let g = PiGrips::new();
        let h = |n| Handle::new(n);
        assert!(g.enqueue(0, Some((&[h(1)], &[]))).is_some(), "the first starts the thread");
        for n in 2..300 {
            assert!(g.enqueue(0, Some((&[h(n)], &[(h(n), "CIVIL".into())]))).is_none(), "later ones join it");
        }
        assert!(g.enqueue(1, None).is_none());
        let q = g.queue.lock().unwrap();
        assert_eq!(q.tabs.len(), 2, "one entry per tab");
        let (_, region) = &q.tabs[0];
        let (e, r) = region.as_ref().unwrap();
        assert_eq!((e.len(), r.len()), (299, 298), "nothing a notification named is lost");
        drop(q);
        // A document-opened refresh swallows the region ones: it re-declares anyway.
        g.enqueue(0, None);
        assert!(g.queue.lock().unwrap().tabs[0].1.is_none());
    }

    /// A sender whose requests never return until released, as a request in
    /// flight when its tab closes.
    struct Stuck {
        entered: Arc<std::sync::atomic::AtomicBool>,
        release: Arc<std::sync::atomic::AtomicBool>,
    }

    impl PluginRequestSender for Stuck {
        fn request(&self, _req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            use std::sync::atomic::Ordering::SeqCst;
            self.entered.store(true, SeqCst);
            while !self.release.load(SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(PluginRequestError("released".into()))
        }
    }

    #[test]
    fn a_stuck_request_holds_no_lock_and_a_closed_tab_gets_a_new_refresh() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        let g = PiGrips::new();
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        {
            let mut inner = g.lock();
            inner.sender = Some(Arc::new(Stuck { entered: entered.clone(), release: release.clone() }));
            inner.tab = Some(1);
            inner.project = Some(Project { name: "P".into(), dir: std::env::temp_dir() });
        }
        let epoch = g.enqueue(1, None).expect("starts the thread");
        let (inner, queue) = (Arc::clone(&g.inner), Arc::clone(&g.queue));
        let worker = std::thread::spawn(move || PiGrips::refresh_loop(&inner, &queue, epoch));
        let t0 = std::time::Instant::now();
        while !entered.load(SeqCst) {
            assert!(t0.elapsed() < std::time::Duration::from_secs(10), "the refresh never reached its request");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // A request is stuck: neither a command's refresh nor an event may wait.
        assert!(g.inner.try_lock().is_ok(), "the lock is free while a request is stuck");
        assert!(g.enqueue(1, None).is_none(), "the stuck thread still owns the queue");
        g.on_notification(&HostNotification::DocumentTabClosed { tab_id: 1 });
        assert!(g.enqueue(2, None).is_some(), "after the close a new refresh thread starts");
        release.store(true, SeqCst);
        worker.join().unwrap();
        assert!(g.lock().declared.is_empty(), "the retired refresh stored nothing");
    }

    /// A sender that refuses every request and counts them.
    struct Counting(Arc<std::sync::atomic::AtomicUsize>);

    impl PluginRequestSender for Counting {
        fn request(&self, _req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(PluginRequestError("counted".into()))
        }
    }

    /// U7: the host serves a refresh's requests on its UI thread between
    /// the drag's own round trips, so a refresh queued under a drag waits
    /// for the drag to end, and then runs once.
    #[test]
    fn a_queued_refresh_waits_for_the_drag_to_end() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let g = PiGrips::new();
        let asked = Arc::new(AtomicUsize::new(0));
        {
            let mut inner = g.lock();
            inner.sender = Some(Arc::new(Counting(asked.clone())));
            inner.tab = Some(1);
            inner.project = Some(Project { name: "P".into(), dir: std::env::temp_dir() });
            let declared = Declared { alignment: "A".into(), kind: Kind::Pi { pi: 1 }, anchor: Handle::new(1), fingerprint: 0 };
            inner.drag = Some(ActiveDrag { declared, session: None, noted: false });
            inner.grip_event = Some(std::time::Instant::now());
        }
        let epoch = g.enqueue(1, None).expect("starts the thread");
        let (inner, queue) = (Arc::clone(&g.inner), Arc::clone(&g.queue));
        let worker = std::thread::spawn(move || PiGrips::refresh_loop(&inner, &queue, epoch));
        // Well past the quiet wait, with the drag's events still coming.
        for _ in 0..8 {
            std::thread::sleep(REFRESH_QUIET / 3);
            g.lock().grip_event = Some(std::time::Instant::now());
        }
        assert_eq!(asked.load(SeqCst), 0, "nothing is asked of the host under a drag");
        assert_eq!(g.queue.lock().unwrap().tabs.len(), 1, "and the refresh is still queued");
        g.lock().drag = None;
        worker.join().unwrap();
        assert!(asked.load(SeqCst) > 0, "the drag ended: the refresh ran");
        assert!(!g.queue.lock().unwrap().running);
    }

    /// A drag the host dropped without a Cancel (its events stopped) holds
    /// no refresh back for ever.
    #[test]
    fn a_drag_with_no_events_stops_holding_the_refresh() {
        let mut inner = Inner::default();
        let now = std::time::Instant::now();
        assert!(!inner.drag_live(now), "no drag");
        let declared = Declared { alignment: "A".into(), kind: Kind::Pi { pi: 1 }, anchor: Handle::new(1), fingerprint: 0 };
        inner.drag = Some(ActiveDrag { declared, session: None, noted: false });
        assert!(!inner.drag_live(now), "a drag no event was seen for");
        inner.grip_event = Some(now);
        assert!(inner.drag_live(now + DRAG_HOLD / 2));
        assert!(!inner.drag_live(now + DRAG_HOLD), "its events stopped");
        inner.drag = None;
        assert!(!inner.drag_live(now), "ended");
    }

    use super::*;

    /// The verbs of the undo labels (`Move PI – <alignment>`).
    fn undo_verbs(undos: &[String]) -> Vec<&str> {
        undos.iter().map(|u| u.split(" – ").next().unwrap_or(u)).collect()
    }
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, EntityPage, ExtendedDataRecord, LayerConfig, XDataValue, XRecordEntry, XRecordValue};
    use std::collections::HashMap;
    use std::sync::Arc;

    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        errors: Vec<String>,
        undos: Vec<String>,
        grips: Vec<PluginGrip>,
        /// The tab this host session serves (a drawing of its own).
        tab: usize,
        /// A plugin request sender for the notification path, when the test
        /// installs one.
        sender: Option<Fake>,
        /// The host's answer to a grip declaration made through this
        /// session, when it refuses one (a host that has not registered the
        /// plugin's id yet, at load).
        refuse: Option<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self {
                doc: Document::new(),
                layers: Vec::new(),
                records: Default::default(),
                output: Vec::new(),
                errors: Vec::new(),
                undos: Vec::new(),
                grips: Vec::new(),
                tab: 0,
                sender: None,
                refuse: None,
            }
        }

        /// A host session serving tab `tab`.
        fn with_tab(tab: usize) -> Self {
            Self { tab, ..Self::new() }
        }
    }

    impl HostApi for TestHost {
        fn tab_index(&self) -> usize {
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
        fn remove_entity(&mut self, handle: Handle) -> bool {
            // A real host drops the entity's XDATA with it.
            self.records.remove(&u64::from(handle));
            self.doc.remove_entity(handle).is_some()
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
        fn plugin_request_sender(&self) -> Option<Box<dyn PluginRequestSender>> {
            self.sender.clone().map(|f| Box::new(f) as Box<dyn PluginRequestSender>)
        }
        fn set_plugin_grips(&mut self, plugin_id: &str, grips: Vec<PluginGrip>) -> Result<(), String> {
            if plugin_id != PLUGIN_ID {
                return Err(format!("plugin {plugin_id:?} is not the civil plugin"));
            }
            if let Some(e) = &self.refuse {
                return Err(e.clone());
            }
            for grip in &grips {
                if let Some(anchor) = grip.anchor {
                    if self.doc.get_entity(anchor).is_none() {
                        return Err(format!("grip {} anchors entity {anchor:?}, which does not exist", grip.grip_id));
                    }
                }
            }
            self.grips = grips;
            Ok(())
        }
        fn push_undo(&mut self, label: &str) {
            self.undos.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.into());
        }
        fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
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

    /// A plugin request sender that records every request and answers the
    /// ones the notification path makes: layer queries, batched entity
    /// reads, the drawing's project XRecord and the grip declaration.
    #[derive(Clone)]
    struct Fake {
        state: Arc<FakeState>,
    }

    #[derive(Default)]
    struct FakeState {
        log: Mutex<Vec<PluginRequest>>,
        by_layer: Mutex<HashMap<String, Vec<EntityType>>>,
        batch: Mutex<HashMap<u64, EntityType>>,
        /// The project name in the drawing's `CIVIL`/`PROJECT` XRecord.
        project: Mutex<Option<String>>,
        /// What `GetSelection` answers (the API 22 digest path reads it).
        selected: Mutex<Vec<Handle>>,
        /// The last digest revision sent by [`Fake::selection_note`].
        revision: Mutex<u64>,
    }

    impl Fake {
        fn new() -> Self {
            Self { state: Arc::new(FakeState::default()) }
        }

        /// "The selection of tab 0 is `list` now", as the host says it to a
        /// plugin below API 22 (the handle list) or, `digest`, from API 22
        /// (a digest sent INSTEAD; the handles are behind `GetSelection`).
        fn selection_note(&self, digest: bool, list: &[u64]) -> HostNotification {
            let handles: Vec<Handle> = list.iter().map(|h| Handle::new(*h)).collect();
            if !digest {
                return HostNotification::SelectionChangedV4 { tab_id: 0, handles };
            }
            *self.state.selected.lock().unwrap_or_else(|e| e.into_inner()) = handles;
            let mut revision = self.state.revision.lock().unwrap_or_else(|e| e.into_inner());
            *revision += 1;
            HostNotification::SelectionChangedDigest { tab_id: 0, revision: *revision, count: list.len() as u64 }
        }

        /// The drawing: entities per layer, also what a batched read answers.
        fn drawing(&self, entities: Vec<EntityType>) {
            let mut by_layer: HashMap<String, Vec<EntityType>> = HashMap::new();
            let mut batch = HashMap::new();
            for entity in entities {
                let c = entity.common();
                batch.insert(u64::from(c.handle), entity.clone());
                by_layer.entry(c.layer.to_lowercase()).or_default().push(entity);
            }
            *self.state.by_layer.lock().unwrap_or_else(|e| e.into_inner()) = by_layer;
            *self.state.batch.lock().unwrap_or_else(|e| e.into_inner()) = batch;
        }

        /// The declarations received, in order.
        fn declarations(&self) -> Vec<Vec<PluginGrip>> {
            self.state
                .log
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .filter_map(|req| match req {
                    PluginRequest::SetPluginGrips { grips } => Some(grips.clone()),
                    _ => None,
                })
                .collect()
        }
    }

    impl PluginRequestSender for Fake {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let state = &self.state;
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap_or_default();
                    let layer = query["layer"].as_str().unwrap_or_default().to_lowercase();
                    let by_layer = state.by_layer.lock().unwrap_or_else(|e| e.into_inner());
                    // A trailing '*' matches a layer-name prefix, as the host does.
                    let entities: Vec<EntityType> = match (query["handles"].as_array(), layer.strip_suffix('*')) {
                        // By handle (hex), the tagged ones: the selection's read.
                        (Some(list), _) => {
                            let batch = state.batch.lock().unwrap_or_else(|e| e.into_inner());
                            list.iter()
                                .filter_map(|h| batch.get(&u64::from_str_radix(h.as_str()?, 16).ok()?).cloned())
                                .filter(|e| e.common().extended_data.get_record(draw::XDATA_APP).is_some())
                                .collect()
                        }
                        (None, Some(prefix)) => by_layer.iter().filter(|(k, _)| k.starts_with(prefix)).flat_map(|(_, v)| v.clone()).collect(),
                        (None, None) => by_layer.get(&layer).cloned().unwrap_or_default(),
                    };
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::GetEntitiesBatch { handles } => {
                    let batch = state.batch.lock().unwrap_or_else(|e| e.into_inner());
                    PluginResponse::GetEntitiesBatchResult(Ok(handles.iter().map(|h| batch.get(&u64::from(*h)).cloned()).collect()))
                }
                PluginRequest::ReadXRecord { .. } => {
                    let entries = state
                        .project
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|name| vec![XRecordEntry::new(1, XRecordValue::String(name.clone()))])
                        .unwrap_or_default();
                    PluginResponse::XRecordEntries(Ok(entries))
                }
                PluginRequest::SetPluginGrips { .. } => PluginResponse::SetPluginGripsResult(Ok(())),
                PluginRequest::GetSelection => PluginResponse::Selection(state.selected.lock().unwrap_or_else(|e| e.into_inner()).clone()),
                // The drawing follows adds and removes, as the host's does.
                PluginRequest::AddEntities(entities) => {
                    let mut batch = state.batch.lock().unwrap_or_else(|e| e.into_inner());
                    let mut by_layer = state.by_layer.lock().unwrap_or_else(|e| e.into_inner());
                    let mut next = batch.keys().copied().max().unwrap_or(0).max(50_000);
                    let mut handles = Vec::new();
                    for entity in entities {
                        next += 1;
                        let mut entity = entity.clone();
                        entity.common_mut().handle = Handle::new(next);
                        handles.push(Handle::new(next));
                        by_layer.entry(entity.common().layer.to_lowercase()).or_default().push(entity.clone());
                        batch.insert(next, entity);
                    }
                    PluginResponse::Handles(handles)
                }
                PluginRequest::RemoveEntity { handle } => {
                    state.batch.lock().unwrap_or_else(|e| e.into_inner()).remove(&u64::from(*handle));
                    for list in state.by_layer.lock().unwrap_or_else(|e| e.into_inner()).values_mut() {
                        list.retain(|e| e.common().handle != *handle);
                    }
                    PluginResponse::Ok
                }
                _ => PluginResponse::Ok,
            };
            state.log.lock().unwrap_or_else(|e| e.into_inner()).push(req);
            Ok(response)
        }
    }

    /// A line on `layer` carrying a CIVIL tag, as the drawing keeps them.
    /// User-choices B5: Ctrl+Z after a sample line grip drag puts the old
    /// lines back while the project keeps the dragged width. The selected
    /// group is then redrawn from the project, in one undo group, selected
    /// again and told once; a group that is not selected, or in step, is
    /// left alone, and so is the same state seen again (the user undoing
    /// that redraw), until the project changes.
    #[test]
    fn an_undone_sample_line_drag_is_redrawn_from_the_project_once() {
        let (p, data) = project("gripfollow");
        let mut g = civil_engine::section::SampleLines::new("SL", "A");
        (g.inc_tangent, g.inc_curve, g.inc_spiral, g.at_geometry) = (500.0, 500.0, 500.0, false);
        (g.left, g.right) = (10.0, 15.0);
        p.save_sample_group(&g).unwrap();
        let a = Alignment::new(&data).unwrap();
        // The drawing with the lines `left` metres to the left.
        let drawn_at = |left: f64| -> Vec<EntityType> {
            let mut old = g.clone();
            old.left = left;
            let tag = Tag::sample_lines("A", "SL").record();
            crate::sview::plan_entities(&old.lines(&a).unwrap(), draw::StationFormat::default(), 2.0, &[])
                .into_iter()
                .enumerate()
                .map(|(i, mut e)| {
                    e.common_mut().handle = Handle::new(2000 + i as u64);
                    e.common_mut().extended_data.upsert_record(tag.clone());
                    e
                })
                .collect()
        };
        let mut host = TestHost::new();
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        fake.drawing(drawn_at(6.0));
        let grips = PiGrips::new();
        with_config(&p, || grips.refresh(&mut host));
        let changed = || grips.on_notification(&HostNotification::DocumentChangedRegions { tab_id: 0, version: 1, entities: Vec::new(), records: Vec::new() });
        let select = |handles: Vec<Handle>| grips.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 0, handles });
        let log = || fake.state.log.lock().unwrap_or_else(|e| e.into_inner());
        let redraws = || log().iter().filter(|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).count();
        // How far left of the alignment each drawn sample line reaches.
        let lefts = || -> Vec<f64> {
            let by_layer = fake.state.by_layer.lock().unwrap_or_else(|e| e.into_inner());
            by_layer
                .get(&crate::sview::LAYER_SECT_SAMP.to_lowercase())
                .into_iter()
                .flatten()
                .filter_map(|e| match e {
                    EntityType::LwPolyline(pl) => Some((pl.vertices[0].location.x - pl.vertices[1].location.x).hypot(pl.vertices[0].location.y - pl.vertices[1].location.y)),
                    _ => None,
                })
                .collect()
        };
        changed();
        assert_eq!(redraws(), 0, "not selected: no grips, so nothing is compared");
        select(vec![Handle::new(2000)]);
        assert_eq!(redraws(), 1, "selected: its grips are declared, and the drawing disagrees");
        changed();
        assert_eq!(redraws(), 1, "once");
        assert!(!lefts().is_empty() && lefts().iter().all(|l| (l - 10.0).abs() < 1e-6), "drawn where the project has them: {:?}", lefts());
        let requests = log();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| requests.iter().position(f);
        let (begin, add, end) = (pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).unwrap(), pos(&|r| matches!(r, PluginRequest::AddEntities(_))).unwrap(), pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).unwrap());
        assert!(begin < add && add < end, "one undo group around the redraw");
        assert!(requests.iter().any(|r| matches!(r, PluginRequest::PushInfo(m) if m.contains("'SL' was redrawn from the project") && m.contains("Take Back Last Save takes the project back too") && !m.contains("RD_"))), "told, with the way to take the project back");
        let selected = requests.iter().find_map(|r| match r {
            PluginRequest::SetSelection { handles } => Some(handles.clone()),
            _ => None,
        });
        let selected = selected.expect("the redrawn lines are selected again, so the grips stay");
        drop(requests);
        select(selected);
        changed();
        assert_eq!(redraws(), 1, "in step: nothing more");
        // Ctrl+Z again undoes that redraw: the same state, left alone.
        fake.drawing(drawn_at(6.0));
        changed();
        select(vec![Handle::new(2000)]);
        changed();
        assert_eq!(redraws(), 1, "the user's Undo of the redraw is not fought");
        // The project changes: a new state, followed again.
        g.left = 12.0;
        p.save_sample_group(&g).unwrap();
        changed();
        assert_eq!(redraws(), 2);
        assert!(lefts().iter().all(|l| (l - 12.0).abs() < 1e-6), "{:?}", lefts());
    }

    fn tagged_line(handle: u64, layer: &str, tag: (&str, &str)) -> EntityType {
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        line.common.handle = Handle::new(handle);
        line.common.layer = layer.into();
        let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
        record.add_value(XDataValue::String(tag.0.into()));
        record.add_value(XDataValue::String(tag.1.into()));
        line.common.extended_data.upsert_record(record);
        EntityType::Line(line)
    }

    /// Point the plugin's settings at `p` for the duration of `f`.
    fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-config-grips");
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

    /// A chain of 500 m, then a bend to the north-east, then 500 m east:
    /// two interior PIs, both with R 400 curves. Built from PIs, so the round
    /// trip is exact and the editor's full rebuild is the path.
    fn pis() -> Vec<Pi> {
        vec![
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(500.0, 0.0), Some(400.0)),
            Pi::new(Point::new(800.0, 300.0), Some(400.0)),
            Pi::new(Point::new(1300.0, 300.0), None),
        ]
    }

    fn project(tag: &str) -> (Project, AlignmentData) {
        let p = crate::project::tests::temp_project(tag);
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis()).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        (p, data)
    }

    /// The project as a fresh open reads it back.
    fn reloaded(p: &Project) -> Project {
        Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
    }

    /// The stored alignment's PI table, as a fresh open reads it.
    fn saved_pis(p: &Project) -> Vec<Pi> {
        let data = reloaded(p).alignment_stored("A").unwrap();
        build::to_pis(&Alignment::new(&data).unwrap()).unwrap()
    }

    fn event(grip: &PluginGrip, phase: CustomGripPhase, to: Point) -> CustomGripEvent {
        CustomGripEvent { grip_id: grip.grip_id, phase, point: [to.e, to.n, 0.0], anchor: grip.anchor }
    }

    /// A grip's plan point, as a drag would carry it.
    fn at(grip: &PluginGrip) -> Point {
        Point::new(grip.point[1], grip.point[0])
    }

    /// The declared grip of `kind` on alignment `name`.
    fn declared_grip(host: &TestHost, name: &str, kind: Kind) -> PluginGrip {
        let id = grip_id(name, kind);
        host.grips.iter().find(|g| g.grip_id == id).cloned().unwrap_or_else(|| panic!("no {kind:?} grip on '{name}': {:?}", host.grips))
    }

    fn close(p: [f64; 3], q: [f64; 3]) {
        assert!(
            (p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9 && (p[2] - q[2]).abs() < 1e-9,
            "{p:?} vs {q:?}"
        );
    }

    #[test]
    fn grips_are_declared_in_alignment_name_order_every_run() {
        let (p, data) = project("gripordermem");
        let names = ["B", "C", "D", "E", "F", "G"];
        let mut all = vec![data];
        for n in names {
            let mut d = all[0].clone();
            d.name = Some(n.into());
            p.save_alignment(&d).unwrap();
            all.push(d);
        }
        let mut host = TestHost::new();
        with_config(&p, || {
            // Drawn in reverse, so neither draw order nor name order is a hash by luck.
            for d in all.iter().rev() {
                draw_alignment_with(&mut host, Some(&p), d).unwrap();
            }
        });
        let want: Vec<u64> = ["A", "B", "C", "D", "E", "F", "G"].iter().map(|n| grip_id(n, Kind::Start)).collect();
        for run in 0..6 {
            let (grips, _) = declarations(&mut host, &p);
            let got: Vec<u64> = grips.iter().map(|g| g.grip_id).filter(|id| want.contains(id)).collect();
            assert_eq!(got, want, "run {run}: the end grips follow the alignment names");
        }
    }

    #[test]
    fn each_drawn_alignment_gets_a_grip_per_interior_pi() {
        let (p, data) = project("gripsingle");
        let mut host = TestHost::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            PiGrips::new().refresh(&mut host);
        });
        // Two interior PIs, both with a simple circular curve (a round PI
        // grip and a square radius grip each), plus a square grip at each
        // alignment end.
        assert_eq!(host.grips.len(), 6, "two PIs with simple circular curves and two ends: {:?}", host.grips);
        let pi_grips: Vec<_> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Circle).collect();
        let radius_grips: Vec<_> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Triangle && g.axis.is_some()).collect();
        let end_grips: Vec<_> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Square && g.axis.is_none()).collect();
        assert_eq!(pi_grips.len(), 2, "one PI grip per interior PI");
        assert_eq!(radius_grips.len(), 2, "one radius grip per simple circular curve");
        assert_eq!(end_grips.len(), 2, "one grip per alignment end");
        // The PI grips are the PIs' plan positions, in world [x, y, z].
        close(pi_grips[0].point, [0.0, 500.0, 0.0]);
        close(pi_grips[1].point, [300.0, 800.0, 0.0]);
        // The end grips sit at the alignment's first and last PI.
        close(declared_grip(&host, "A", Kind::Start).point, [0.0, 0.0, 0.0]);
        close(declared_grip(&host, "A", Kind::End).point, [300.0, 1300.0, 0.0]);
        // Each radius grip drags along its PI's bisector.
        for g in &radius_grips {
            assert!(g.axis.is_some(), "a radius grip has a drag axis: {g:?}");
        }
        for g in &host.grips {
            let anchor = g.anchor.expect("anchored");
            let tag = Tag::read(&host, anchor).expect("the anchor is tagged");
            assert_eq!((tag.kind.as_str(), tag.name.as_str()), ("ALIGN", "A"));
        }
        // A drawing with no alignment of its own declares nothing.
        host.doc = Document::new();
        host.records.clear();
        with_config(&p, || PiGrips::new().refresh(&mut host));
        assert!(host.grips.is_empty(), "no drawn alignment, no grips");
    }

    #[test]
    fn a_settled_drag_moves_the_pi_saves_and_redraws() {
        let (p, data) = project("gripdrag");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        let old = at(&g);
        let new = Point::new(550.0, 50.0);
        with_config(&p, || {
            // Begin, a move, then the settle: the PI lands where the settle
            // says, and its curve follows the new legs.
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, old));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Move, new));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, new));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Move PI"], "one undo step");
        let pis = saved_pis(&p);
        assert!((pis[1].point.n - 550.0).abs() < 1e-6 && (pis[1].point.e - 50.0).abs() < 1e-6, "{:?}", pis[1].point);
        // The other PIs did not move, and the curve is still there.
        assert!((pis[2].point.n - 800.0).abs() < 1e-6 && (pis[2].point.e - 300.0).abs() < 1e-6);
        assert_eq!(pis[1].radius, Some(400.0));
        // The declarations followed: the grip is now at the PI's new place.
        let moved = host.grips.iter().find(|q| q.grip_id == g.grip_id).expect("the grip is still declared");
        close(moved.point, [50.0, 550.0, 0.0]);
        assert!(host.output.iter().any(|o| o.contains("moved PI 2")), "{:?}", host.output);
        // The save is a version-history entry the editor window's Restore
        // list can put back, marked drawn (this callback redrew the
        // alignment itself, so the watcher must not draw it again).
        let saves = history::saves(&p.core());
        let entry = saves.iter().find(|s| s.label == "Move PI").unwrap_or_else(|| panic!("no Move PI entry: {saves:?}"));
        assert!(entry.drawn, "the entry is marked drawn");
        assert!(entry.alignments.iter().any(|a| a == "A"), "{:?}", entry.alignments);
        history::restore(&p.core(), &entry.id).unwrap();
        let back = saved_pis(&p);
        assert!((back[1].point.n - 500.0).abs() < 1e-6 && back[1].point.e.abs() < 1e-6, "Restore puts the PI back: {:?}", back[1].point);
    }

    #[test]
    fn a_drag_that_changes_nothing_writes_nothing() {
        let (p, data) = project("griprest");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
            let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
            let here = at(&g);
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, here));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, here));
        });
        assert!(host.undos.is_empty(), "no undo for a drag that ended where it started");
        assert!(host.errors.is_empty());
    }

    #[test]
    fn a_stale_drawing_is_refused_not_guessed() {
        let (p, data) = project("gripstale");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        // The project changes behind the declarations (say, the editor window
        // saved PI 2 elsewhere): the drawing was not redrawn with it.
        let mut session = EditSession::open(&data).unwrap();
        session.move_pi(1, Point::new(505.0, 5.0)).unwrap();
        let changed = session.data().unwrap();
        p.save_alignment(&changed).unwrap();
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, at(&g)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, Point::new(700.0, 200.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert!(host.undos.is_empty(), "a refused drag writes nothing");
        let pis = saved_pis(&p);
        assert!((pis[1].point.n - 505.0).abs() < 1e-6 && (pis[1].point.e - 5.0).abs() < 1e-6, "the project keeps its own edit");
    }

    #[test]
    fn a_gone_anchor_is_refused() {
        let (p, data) = project("gripanchor");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        let anchor = g.anchor.expect("anchored");
        host.remove_entity(anchor);
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, Point::new(500.0, 0.0)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, Point::new(700.0, 200.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert!(host.undos.is_empty());
    }

    /// B2: at load the host has not registered the plugin's id yet and
    /// refuses grips ("plugin \"\" is not a loaded, alive plugin"). Load
    /// declares nothing through that session and prints nothing; the
    /// declaration goes through the sender off the load path (at once in
    /// tests; retried on a thread in the plugin).
    #[test]
    fn load_says_nothing_and_declares_through_the_sender() {
        let (p, data) = project("gripload");
        let mut host = TestHost::new();
        host.refuse = Some("plugin \"\" is not a loaded, alive plugin; custom grips must be declared by their owner".into());
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        fake.drawing(vec![tagged_line(1000, draw::LAYER_ALIGN, ("ALIGN", "A"))]);
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            host.output.clear();
            grips.load(&mut host);
        });
        assert!(host.output.is_empty() && host.errors.is_empty(), "{:?} {:?}", host.output, host.errors);
        assert!(host.grips.is_empty(), "nothing declared through the load session");
        let got = fake.declarations();
        assert_eq!(got.len(), 1, "one declaration via the sender");
        assert_eq!(got[0].len(), 6, "{:?}", got[0]);
        // The binding stands: a later change re-declares as before.
        grips.on_notification(&HostNotification::DocumentChangedRegions { tab_id: 0, version: 1, entities: vec![Handle::new(1000)], records: Vec::new() });
        assert_eq!(fake.declarations().len(), 2);
        // With no sender (an old host) load does nothing at all.
        let mut bare = TestHost::new();
        PiGrips::new().load(&mut bare);
        assert!(bare.output.is_empty() && bare.grips.is_empty());
    }

    /// Break 10: the Delete key (or anything that is not one of our
    /// commands) erases a drawn alignment's entities. The project still
    /// has it, so the watcher says so once, with how to draw it again and
    /// how to really delete it.
    #[test]
    fn an_alignment_erased_from_the_drawing_only_is_told() {
        let (p, data) = project("griperased");
        let mut host = TestHost::new();
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        fake.drawing(vec![tagged_line(1000, draw::LAYER_ALIGN, ("ALIGN", "A"))]);
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let told = |fake: &Fake| -> Vec<String> {
            let log = fake.state.log.lock().unwrap_or_else(|e| e.into_inner());
            log.iter().filter_map(|r| if let PluginRequest::PushInfo(t) = r { Some(t.clone()) } else { None }).collect()
        };
        let changed = |v: u64| HostNotification::DocumentChangedRegions { tab_id: 0, version: v, entities: vec![Handle::new(1000)], records: Vec::new() };
        // A change that leaves it drawn says nothing.
        with_config(&p, || grips.on_notification(&changed(1)));
        assert!(told(&fake).is_empty(), "{:?}", told(&fake));
        // Its entities are gone, the project still has it.
        fake.drawing(Vec::new());
        with_config(&p, || grips.on_notification(&changed(2)));
        let said = told(&fake);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("Civil-OCS: alignment 'A' was erased from the drawing only; it is still in the project. ") && !said[0].contains("RD_"), "{said:?}");
        assert!(said[0].contains("› Draw Alignments draws it again; ") && said[0].ends_with(" deletes it."), "{said:?}");
        // Told once: the next change has nothing drawn to miss.
        with_config(&p, || grips.on_notification(&changed(3)));
        assert_eq!(told(&fake).len(), 1);
        // Deleted from the project too (RD_ALIGNDELETE): nothing to tell.
        assert!(erased_only(Some(&HashMap::from([(1, Declared { alignment: "Gone".into(), kind: Kind::Start, anchor: Handle::new(1), fingerprint: 0 })])), None, &HashMap::new(), &HashMap::new(), &p).is_empty());
    }

    #[test]
    fn a_drawing_change_redeclares_the_grips_through_the_sender() {
        let (p, data) = project("gripnotify");
        let mut host = TestHost::new();
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        let mut plain = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        plain.common.handle = Handle::new(1001);
        plain.common.layer = "0".into();
        fake.drawing(vec![
            tagged_line(1000, draw::LAYER_ALIGN, ("ALIGN", "A")),
            // An untagged line on another layer: a change to it is no grip's.
            EntityType::Line(plain),
        ]);
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // The refresh declares through the HostApi it was handed, and caches
        // the sender for the boundaries that have none.
        assert!(fake.declarations().is_empty(), "refresh declared through the host");
        assert_eq!(host.grips.len(), 6, "two PIs, their curves and the two ends");
        // A changed alignment entity in this tab re-declares through the
        // sender: the Fake's anchor, the project's two interior PIs, their
        // two radius grips and the two ends.
        grips.on_notification(&HostNotification::DocumentChangedRegions {
            tab_id: 0,
            version: 1,
            entities: vec![Handle::new(1000)],
            records: Vec::new(),
        });
        let got = fake.declarations();
        assert_eq!(got.len(), 1, "one declaration via the sender");
        assert_eq!(got[0].len(), 6, "{:?}", got[0]);
        assert!(got[0].iter().all(|g| g.anchor == Some(Handle::new(1000))));
        // Another tab's change, and one that touches no alignment, do not.
        grips.on_notification(&HostNotification::DocumentChangedRegions {
            tab_id: 9,
            version: 2,
            entities: vec![Handle::new(1000)],
            records: Vec::new(),
        });
        assert_eq!(fake.declarations().len(), 1, "another tab's change does not re-declare");
        grips.on_notification(&HostNotification::DocumentChangedRegions {
            tab_id: 0,
            version: 3,
            entities: vec![Handle::new(1001)],
            records: Vec::new(),
        });
        assert_eq!(fake.declarations().len(), 1, "a change to no alignment does not re-declare");
        // A document opened in the tab re-resolves its project and declares.
        grips.on_notification(&HostNotification::DocumentOpened { tab_id: 0 });
        assert_eq!(fake.declarations().len(), 2);
        // A closed tab drops the cached sender: nothing more is declared.
        grips.on_notification(&HostNotification::DocumentTabClosed { tab_id: 0 });
        grips.on_notification(&HostNotification::DocumentOpened { tab_id: 0 });
        assert_eq!(fake.declarations().len(), 2);
    }

    /// "The drawing of tab 0 changed", as the host says it below API 27
    /// (regions; an empty one means unknown) or, `delta`, from API 27 (sent
    /// INSTEAD; unknown is `full_refresh_required`).
    fn change_note(delta: bool, added: &[u64]) -> HostNotification {
        let handles: Vec<Handle> = added.iter().map(|h| Handle::new(*h)).collect();
        if delta {
            HostNotification::DocumentChangedDelta { tab_id: 0, version: 1, added: handles, modified: Vec::new(), deleted: Vec::new(), records: Vec::new(), snapshot: None, full_refresh_required: added.is_empty() }
        } else {
            HostNotification::DocumentChangedRegions { tab_id: 0, version: 1, entities: handles, records: Vec::new() }
        }
    }

    /// Review 2026-11-21: every selection change re-declared every grip
    /// (a read of every corridor and alignment entity of the drawing, on
    /// each click on anything). Only a change in which corridors are
    /// selected changes the edge grips; a drawing change is never skipped.
    #[test]
    fn a_selection_change_redeclares_only_when_the_selected_corridors_change() {
        selection_redeclares(false);
    }

    /// The same through the streams the host sends from API 22 and 27
    /// INSTEAD OF the ones above (the 13 → 33 manifest bump silenced these).
    #[test]
    fn a_selection_digest_and_a_document_delta_redeclare_like_the_legacy_streams() {
        selection_redeclares(true);
    }

    fn selection_redeclares(new_streams: bool) {
        let (p, data) = project(if new_streams { "gripselectnew" } else { "gripselect" });
        let mut host = TestHost::new();
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        let mut plain = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        plain.common.handle = Handle::new(1001);
        plain.common.layer = "0".into();
        fake.drawing(vec![
            tagged_line(1000, draw::LAYER_ALIGN, ("ALIGN", "A")),
            EntityType::Line(plain),
            tagged_line(1002, crate::sview::LAYER_CORR_FEAT, ("CORR", "Road")),
            tagged_line(1003, crate::sview::LAYER_CORR_FEAT, ("CORR", "ROAD")),
            tagged_line(1004, crate::sview::LAYER_CORR_FEAT, ("CORR", "Other")),
        ]);
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let select = |list: &[u64]| grips.on_notification(&fake.selection_note(new_streams, list));
        let declared = || fake.declarations().len();
        select(&[1001]);
        assert_eq!(declared(), 0, "a plain line: no corridor is selected, as before");
        select(&[1000, 1001]);
        select(&[]);
        assert_eq!(declared(), 0, "an alignment, then nothing: still no corridor");
        select(&[1002]);
        assert_eq!(declared(), 1, "a corridor selected: its edge grips are declared");
        select(&[1002, 1001]);
        select(&[1003]);
        assert_eq!(declared(), 1, "the same corridor, by other pieces: nothing new");
        select(&[1003, 1004]);
        assert_eq!(declared(), 2, "a second corridor");
        select(&[]);
        assert_eq!(declared(), 3, "deselected: its edge grips go");
        // A drawing change is never skipped, whatever the selection.
        grips.on_notification(&change_note(new_streams, &[]));
        assert_eq!(declared(), 4);
        select(&[1001]);
        assert_eq!(declared(), 4);
        if new_streams {
            // A delta that lists nothing and asks for no refresh says exactly
            // "nothing changed" (an empty region could not): nothing is read.
            let before = fake.state.log.lock().unwrap_or_else(|e| e.into_inner()).len();
            grips.on_notification(&HostNotification::DocumentChangedDelta { tab_id: 0, version: 2, added: Vec::new(), modified: Vec::new(), deleted: Vec::new(), records: Vec::new(), snapshot: None, full_refresh_required: false });
            assert_eq!(fake.state.log.lock().unwrap_or_else(|e| e.into_inner()).len(), before);
            // Another tab's digest is not read through this tab's sender.
            grips.on_notification(&HostNotification::SelectionChangedDigest { tab_id: 5, revision: 1, count: 1 });
            assert_eq!(fake.state.log.lock().unwrap_or_else(|e| e.into_inner()).len(), before);
        }
    }

    /// Night job 3 (`docs/perf-large-corridor.md`): what a refresh read of
    /// the drawing is kept while only the selection changes, so a click
    /// that selects another corridor asks the host for the selection's
    /// tags and the declaration, not for every layer again. A drawing
    /// change, or a command of ours, makes the next declaration read it.
    #[test]
    fn the_drawing_is_read_again_only_after_it_changed() {
        read_again_only_after_a_change(false);
    }

    /// The same through the API 22 digest and the API 27 delta.
    #[test]
    fn the_drawing_is_read_again_only_after_a_delta_says_it_changed() {
        read_again_only_after_a_change(true);
    }

    fn read_again_only_after_a_change(new_streams: bool) {
        let (p, data) = project(if new_streams { "gripkeptnew" } else { "gripkept" });
        let mut host = TestHost::new();
        let fake = Fake::new();
        host.sender = Some(fake.clone());
        *fake.state.project.lock().unwrap_or_else(|e| e.into_inner()) = Some("P".into());
        let drawn = |more: &[u64]| {
            let mut all = vec![
                tagged_line(1000, draw::LAYER_ALIGN, ("ALIGN", "A")),
                tagged_line(1002, crate::sview::LAYER_CORR_FEAT, ("CORR", "Road")),
                tagged_line(1004, crate::sview::LAYER_CORR_FEAT, ("CORR", "Other")),
            ];
            all.extend(more.iter().map(|h| tagged_line(*h, crate::sview::LAYER_CORR_FEAT, ("CORR", "New"))));
            all
        };
        fake.drawing(drawn(&[]));
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let select = |list: &[u64]| grips.on_notification(&fake.selection_note(new_streams, list));
        let declared = || fake.declarations().len();
        // The layer reads: every query that is not the selection's own.
        let reads = || fake.state.log.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|r| matches!(r, PluginRequest::QueryEntities { query } if !query.contains("handles"))).count();

        select(&[1002]);
        let first = reads();
        assert_eq!(declared(), 1);
        // The alignment layers, the corridor layer family, the profile grids.
        assert_eq!(first, 3, "one query per layer family");
        select(&[1004]);
        select(&[]);
        select(&[1002, 1004]);
        assert_eq!(declared(), 4, "each of them declared");
        assert_eq!(reads(), first, "and none read the drawing again");

        // A corridor is drawn: the host says so, and the drawing is read.
        fake.drawing(drawn(&[1005]));
        grips.on_notification(&change_note(new_streams, &[1005]));
        let second = reads();
        assert_eq!(second, first + 3, "read once more");
        assert_eq!(declared(), 5);
        select(&[1005]);
        assert_eq!(declared(), 6, "the new corridor is known: it is the selected one now");
        assert_eq!(reads(), second);

        // A command of ours: its own declaration, then a read at the next click.
        with_config(&p, || grips.refresh(&mut host));
        select(&[1002]);
        assert_eq!(reads(), second + 3, "after a command the drawing is read again");
        select(&[1004]);
        assert_eq!(reads(), second + 3);
    }

    #[test]
    fn an_unapplied_pi_table_blocks_the_drag() {
        let (p, data) = project("griptable");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // A PI table written from another geometry has changes not applied.
        let mut other = EditSession::open(&data).unwrap();
        other.move_pi(2, Point::new(900.0, 400.0)).unwrap();
        let other_data = other.data().unwrap();
        let other_a = Alignment::new(&other_data).unwrap();
        let table = p.pi_table_path("A");
        pitable::write(&table, &build::to_pi_table_with_stations(&other_a).unwrap()).unwrap();
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, Point::new(500.0, 0.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("PI table")), "{:?}", host.errors);
    }

    /// The square radius grip on PI 2 (1-based) of the test chain.
    fn radius_grip(host: &TestHost) -> PluginGrip {
        host.grips
            .iter()
            .find(|g| g.shape == PluginGripShape::Triangle && (g.point[0] - 30.448).abs() < 0.01 && (g.point[1] - 487.388).abs() < 0.01)
            .cloned()
            .unwrap_or_else(|| panic!("no radius grip at PI 2's arc midpoint: {:?}", host.grips))
    }

    #[test]
    fn a_radius_grip_sits_on_the_arc_and_sets_the_radius() {
        let (p, data) = project("gripradius");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = radius_grip(&host);
        // Hand values for PI 2 at N 500 E 0 with R 400 and a 45° deflection:
        // the external distance is E = R (sec(Δ/2) − 1) = 400 (1/cos 22.5° −
        // 1) = 32.95688 m along the bisector u = unit(d_out − d_in) =
        // (−0.3826834, 0.9238795) in (n, e), so the mid-arc point is
        // N 487.387948 E 30.448187.
        let e = 400.0 * (1.0 / (22.5f64).to_radians().cos() - 1.0);
        let (u_n, u_e) = (-0.382_683_432_365_089_7, 0.923_879_532_511_286_7);
        let mid = Point::new(500.0 + e * u_n, e * u_e);
        close(g.point, [mid.e, mid.n, 0.0]);
        close(g.axis.expect("the radius grip has an axis"), [u_e, u_n, 0.0]);
        // Drag to 1.5 times the arc midpoint's distance from the PI: the
        // radius becomes 600 m, the tangents' fit allows it (600 tan 22.5° =
        // 248.5 m leaves room on the 424.3 m leg for PI 3's 165.7 m).
        let target = Point::new(500.0 + 1.5 * e * u_n, 1.5 * e * u_e);
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, mid));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, target));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Set curve radius"], "one undo step");
        let pis = saved_pis(&p);
        assert!((pis[1].radius.unwrap() - 600.0).abs() < 1e-6, "{:?}", pis[1].radius);
        // The PI stays put, the other PIs keep their radius.
        assert!((pis[1].point.n - 500.0).abs() < 1e-6 && pis[1].point.e.abs() < 1e-6, "the PI stays: {:?}", pis[1].point);
        assert!((pis[2].radius.unwrap() - 400.0).abs() < 1e-6);
        // The declaration followed: the new radius grip sits at the drag
        // point (the radius grip tracks the pointer exactly on a circular
        // curve).
        let moved = host.grips.iter().find(|q| q.grip_id == g.grip_id).expect("the grip is still declared");
        close(moved.point, [target.e, target.n, 0.0]);
        assert!(host.output.iter().any(|o| o.contains("set the radius at PI 2 to 600.000")), "{:?}", host.output);
        // The version-history entry, marked drawn; its Restore puts the
        // radius back.
        let saves = history::saves(&p.core());
        let entry = saves.iter().find(|s| s.label == "Set radius").unwrap_or_else(|| panic!("no Set radius entry: {saves:?}"));
        assert!(entry.drawn, "the entry is marked drawn");
        assert!(entry.alignments.iter().any(|a| a == "A"), "{:?}", entry.alignments);
        history::restore(&p.core(), &entry.id).unwrap();
        let back = saved_pis(&p);
        assert!((back[1].radius.unwrap() - 400.0).abs() < 1e-6, "Restore puts the radius back: {:?}", back[1].radius);
    }

    #[test]
    fn a_radius_that_does_not_fit_its_tangents_is_refused() {
        let (p, data) = project("gripradiusfit");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = radius_grip(&host);
        let e = 400.0 * (1.0 / (22.5f64).to_radians().cos() - 1.0);
        let (u_n, u_e) = (-0.382_683_432_365_089_7, 0.923_879_532_511_286_7);
        // Twice the distance from the PI: R 800 needs 331.4 m of tangent on
        // the 424.3 m leg to PI 3, whose own curve needs 165.7 m: it does not
        // fit.
        let too_far = Point::new(500.0 + 2.0 * e * u_n, 2.0 * e * u_e);
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, Point::new(500.0 + e * u_n, e * u_e)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Move, too_far));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, too_far));
        });
        assert!(
            host.errors.iter().any(|e| e.contains("the radius was not changed") && e.contains("too large")),
            "{:?}",
            host.errors
        );
        assert!(host.undos.is_empty(), "a refused radius writes nothing");
        assert!(history::saves(&p.core()).is_empty(), "no history entry");
        let pis = saved_pis(&p);
        assert_eq!(pis[1].radius, Some(400.0), "the radius is unchanged");
    }

    #[test]
    fn a_spiral_curve_gets_no_radius_grip_and_a_forged_one_is_refused() {
        let p = crate::project::tests::temp_project("gripspiral");
        let mut spiral = pis();
        spiral[1].spiral_in = 30.0;
        spiral[1].spiral_out = 30.0;
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&spiral).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // Only PI 3's plain circular curve has a radius grip.
        {
            let inner = grips.lock();
            assert!(
                !inner.declared.values().flat_map(|m| m.values()).any(|d| d.kind == Kind::Radius { pi: 1 }),
                "a spiral curve gets no radius grip"
            );
            assert!(
                inner.declared.values().flat_map(|m| m.values()).any(|d| d.kind == Kind::Radius { pi: 2 }),
                "the plain curve still does"
            );
        }
        // A radius grip declared against the spiral anyway (say, a stale
        // declaration) is refused when the drag begins, with the reason.
        let anchor = host.grips.iter().find(|g| g.shape == PluginGripShape::Circle).unwrap().anchor.unwrap();
        let stored = reloaded(&p).alignment_stored("A").unwrap();
        let fp = fingerprint(&build::to_pis(&Alignment::new(&stored).unwrap()).unwrap());
        let id = grip_id("A", Kind::Radius { pi: 1 });
        grips
            .lock()
            .declared
            .entry(host.tab_id())
            .or_default()
            .insert(id, Declared { alignment: "A".into(), kind: Kind::Radius { pi: 1 }, anchor, fingerprint: fp });
        let g = PluginGrip { grip_id: id, anchor: Some(anchor), point: [0.0, 500.0, 0.0], axis: None, shape: PluginGripShape::Square, xy_plane: false };
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, Point::new(500.0, 0.0)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, Point::new(600.0, 0.0)));
        });
        assert!(
            host.errors.iter().any(|e| e.contains("spirals") && e.contains("simple circular curve")),
            "{:?}",
            host.errors
        );
        assert!(host.undos.is_empty(), "a refused radius writes nothing");
        assert!(history::saves(&p.core()).is_empty());
    }

    #[test]
    fn a_stale_radius_grip_is_refused_not_guessed() {
        let (p, data) = project("gripradiusstale");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = radius_grip(&host);
        // The project's radius changes behind the declarations.
        let mut session = EditSession::open(&data).unwrap();
        session.set_radius(1, Some(450.0)).unwrap();
        p.save_alignment(&session.data().unwrap()).unwrap();
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, at(&g)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, Point::new(600.0, 55.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert!(host.undos.is_empty(), "a refused drag writes nothing");
        assert!((saved_pis(&p)[1].radius.unwrap() - 450.0).abs() < 1e-6, "the project keeps its own radius");
    }

    /// The test chain with 30 m spirals at PI 2 (the first bend).
    fn spiral_project(tag: &str) -> (Project, AlignmentData, Vec<Pi>) {
        let p = crate::project::tests::temp_project(tag);
        let mut spiral = pis();
        spiral[1].spiral_in = 30.0;
        spiral[1].spiral_out = 30.0;
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&spiral).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        (p, data, spiral)
    }

    #[test]
    fn the_alignment_ends_get_grips_and_drag_their_tangents() {
        let (p, data) = project("gripends");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let start = declared_grip(&host, "A", Kind::Start);
        close(start.point, [0.0, 0.0, 0.0]);
        let end = declared_grip(&host, "A", Kind::End);
        close(end.point, [300.0, 1300.0, 0.0]);
        assert!(start.axis.is_none() && end.axis.is_none(), "an end slides along its leg, so it has no axis");
        // The start slides 100 m along the first leg (north); the PIs stay.
        let target = Point::new(100.0, 0.0);
        with_config(&p, || {
            grips.on_event(&mut host, event(&start, CustomGripPhase::Begin, at(&start)));
            grips.on_event(&mut host, event(&start, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&start, CustomGripPhase::Settle, target));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Move alignment start"], "one undo step");
        let pis = saved_pis(&p);
        assert!((pis[0].point.n - 100.0).abs() < 1e-6 && pis[0].point.e.abs() < 1e-6, "the start moved: {:?}", pis[0].point);
        assert!((pis[1].point.n - 500.0).abs() < 1e-6 && pis[1].point.e.abs() < 1e-6, "PI 2 stays");
        let moved = declared_grip(&host, "A", Kind::Start);
        close(moved.point, [0.0, 100.0, 0.0]);
        assert!(host.output.iter().any(|o| o.contains("moved the start to N 100.000 E 0.000")), "{:?}", host.output);
        // The end slides 50 m on along the last leg (north); the PIs stay.
        let end = declared_grip(&host, "A", Kind::End);
        let target = Point::new(1350.0, 300.0);
        with_config(&p, || {
            grips.on_event(&mut host, event(&end, CustomGripPhase::Begin, at(&end)));
            grips.on_event(&mut host, event(&end, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&end, CustomGripPhase::Settle, target));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Move alignment start", "Move alignment end"], "one undo step each");
        let pis = saved_pis(&p);
        assert!((pis[3].point.n - 1350.0).abs() < 1e-6 && (pis[3].point.e - 300.0).abs() < 1e-6, "the end moved: {:?}", pis[3].point);
        assert!((pis[2].point.n - 800.0).abs() < 1e-6 && (pis[2].point.e - 300.0).abs() < 1e-6, "PI 3 stays");
        assert!(host.output.iter().any(|o| o.contains("moved the end to N 1350.000 E 300.000")), "{:?}", host.output);
        // Both saves are version-history entries, marked drawn; restoring
        // the end's puts the end back and keeps the start's move.
        let saves = history::saves(&p.core());
        for label in ["Move start", "Move end"] {
            let entry = saves.iter().find(|s| s.label == label).unwrap_or_else(|| panic!("no {label} entry: {saves:?}"));
            assert!(entry.drawn, "the {label} entry is marked drawn");
            assert!(entry.alignments.iter().any(|a| a == "A"), "{:?}", entry.alignments);
        }
        let end_entry = saves.iter().find(|s| s.label == "Move end").expect("the end save");
        history::restore(&p.core(), &end_entry.id).unwrap();
        let back = saved_pis(&p);
        assert!((back[3].point.n - 1300.0).abs() < 1e-6, "Restore puts the end back: {:?}", back[3].point);
        assert!((back[0].point.n - 100.0).abs() < 1e-6, "the start's move stays: {:?}", back[0].point);
    }

    #[test]
    fn an_end_drag_that_does_not_fit_is_refused() {
        let (p, data) = project("gripendfit");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // The start cannot sit on its neighbouring PI.
        let start = declared_grip(&host, "A", Kind::Start);
        let before = saved_pis(&p);
        let target = before[1].point;
        with_config(&p, || {
            grips.on_event(&mut host, event(&start, CustomGripPhase::Begin, at(&start)));
            grips.on_event(&mut host, event(&start, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&start, CustomGripPhase::Settle, target));
        });
        assert!(
            host.errors.iter().any(|e| e.contains("the start was not changed") && e.contains("cannot sit on PI 2")),
            "{:?}",
            host.errors
        );
        // The end cannot sit on its neighbouring PI.
        let end = declared_grip(&host, "A", Kind::End);
        let target = before[before.len() - 2].point;
        with_config(&p, || {
            grips.on_event(&mut host, event(&end, CustomGripPhase::Begin, at(&end)));
            grips.on_event(&mut host, event(&end, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&end, CustomGripPhase::Settle, target));
        });
        assert!(
            host.errors.iter().any(|e| e.contains("the end was not changed") && e.contains("cannot sit on PI 3")),
            "{:?}",
            host.errors
        );
        assert!(host.undos.is_empty(), "a refused end writes nothing");
        assert!(history::saves(&p.core()).is_empty(), "no history entry");
        let pis = saved_pis(&p);
        assert!(pis[0].point.n.abs() < 1e-6 && (pis[3].point.e - 300.0).abs() < 1e-6, "the ends are unchanged");
    }

    #[test]
    fn a_stale_end_grip_is_refused_not_guessed() {
        let (p, data) = project("gripendstale");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let start = declared_grip(&host, "A", Kind::Start);
        // The project changes behind the declarations (say, the editor window
        // moved the start): the drawing was not redrawn with it.
        let mut session = EditSession::open(&data).unwrap();
        session.drag(Grip::Start, Point::new(-20.0, 0.0)).unwrap();
        assert!(session.commit_drag());
        p.save_alignment(&session.data().unwrap()).unwrap();
        with_config(&p, || {
            grips.on_event(&mut host, event(&start, CustomGripPhase::Begin, at(&start)));
            grips.on_event(&mut host, event(&start, CustomGripPhase::Settle, Point::new(0.0, 50.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert!(host.undos.is_empty(), "a refused drag writes nothing");
        assert!((saved_pis(&p)[0].point.n + 20.0).abs() < 1e-6, "the project keeps its own start");
    }

    #[test]
    fn spiral_grips_set_the_spiral_lengths() {
        let (p, data, spiral_pis) = spiral_project("gripspiraldrag");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // The triangle grips sit at the spiral tangent points, where the
        // engine puts them: on the leg, between the PI and its neighbour.
        let pi = spiral_pis[1].point;
        let entry = declared_grip(&host, "A", Kind::SpiralIn { pi: 1 });
        assert_eq!(entry.shape, PluginGripShape::Triangle);
        let entry_point = at(&entry);
        assert!(entry_point.distance(pi) < pi.distance(spiral_pis[0].point), "the entry grip is on the PI 1 leg: {entry_point:?}");
        assert!(
            (entry_point.distance(pi) + entry_point.distance(spiral_pis[0].point) - pi.distance(spiral_pis[0].point)).abs() < 1e-9,
            "the entry grip is between PI 2 and PI 1: {entry_point:?}"
        );
        let exit = declared_grip(&host, "A", Kind::SpiralOut { pi: 1 });
        assert_eq!(exit.shape, PluginGripShape::Triangle);
        let exit_point = at(&exit);
        assert!(
            (exit_point.distance(pi) + exit_point.distance(spiral_pis[2].point) - pi.distance(spiral_pis[2].point)).abs() < 1e-9,
            "the exit grip is between PI 2 and PI 3: {exit_point:?}"
        );
        assert!(entry.axis.is_none() && exit.axis.is_none(), "a spiral grip slides along its leg, so it has no axis");
        // The entry grip 20 m further from the PI lengthens the spiral.
        let away = Point::new(entry_point.n - pi.n, entry_point.e - pi.e);
        let length = away.n.hypot(away.e);
        let target = Point::new(entry_point.n + 20.0 * away.n / length, entry_point.e + 20.0 * away.e / length);
        with_config(&p, || {
            grips.on_event(&mut host, event(&entry, CustomGripPhase::Begin, at(&entry)));
            grips.on_event(&mut host, event(&entry, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&entry, CustomGripPhase::Settle, target));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Set entry spiral"], "one undo step");
        let after = saved_pis(&p);
        assert!(after[1].spiral_in > 30.0 + 1e-6, "the entry spiral grew: {:?}", after[1].spiral_in);
        assert_eq!(after[1].spiral_out, 30.0, "the exit spiral stays");
        assert!((after[1].radius.unwrap() - 400.0).abs() < 1e-6, "the radius stays: {:?}", after[1].radius);
        let moved = declared_grip(&host, "A", Kind::SpiralIn { pi: 1 });
        assert!(at(&moved).distance(target) < 1e-6, "the grip follows the drag: {:?}", at(&moved));
        assert!(host.output.iter().any(|o| o.contains("set the entry spiral at PI 2")), "{:?}", host.output);
        // The exit grip works the same way.
        let away = Point::new(exit_point.n - pi.n, exit_point.e - pi.e);
        let length = away.n.hypot(away.e);
        let target = Point::new(exit_point.n + 20.0 * away.n / length, exit_point.e + 20.0 * away.e / length);
        with_config(&p, || {
            grips.on_event(&mut host, event(&exit, CustomGripPhase::Begin, at(&exit)));
            grips.on_event(&mut host, event(&exit, CustomGripPhase::Move, target));
            grips.on_event(&mut host, event(&exit, CustomGripPhase::Settle, target));
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Set entry spiral", "Set exit spiral"], "one undo step each");
        let after = saved_pis(&p);
        assert!(after[1].spiral_out > 30.0 + 1e-6, "the exit spiral grew: {:?}", after[1].spiral_out);
        // Both saves are version-history entries, marked drawn; restoring
        // the entry's puts both spirals back.
        let saves = history::saves(&p.core());
        for label in ["Set entry spiral", "Set exit spiral"] {
            let entry = saves.iter().find(|s| s.label == label).unwrap_or_else(|| panic!("no {label} entry: {saves:?}"));
            assert!(entry.drawn, "the {label} entry is marked drawn");
            assert!(entry.alignments.iter().any(|a| a == "A"), "{:?}", entry.alignments);
        }
        let entry_save = saves.iter().find(|s| s.label == "Set entry spiral").expect("the entry save");
        history::restore(&p.core(), &entry_save.id).unwrap();
        let back = saved_pis(&p);
        assert!((back[1].spiral_in - 30.0).abs() < 1e-6 && (back[1].spiral_out - 30.0).abs() < 1e-6, "Restore puts the spirals back: {:?}", back[1]);
    }

    #[test]
    fn a_spiral_grip_without_its_spiral_is_refused() {
        // The plain chain has no spirals, so no spiral grips are declared;
        // one declared anyway (say, a stale declaration) is refused when the
        // drag begins, with the reason.
        let (p, data) = project("gripspiralgone");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let anchor = declared_grip(&host, "A", Kind::Pi { pi: 1 }).anchor.expect("anchored");
        let stored = reloaded(&p).alignment_stored("A").unwrap();
        let fp = fingerprint(&build::to_pis(&Alignment::new(&stored).unwrap()).unwrap());
        let id = grip_id("A", Kind::SpiralIn { pi: 1 });
        grips
            .lock()
            .declared
            .entry(host.tab_id())
            .or_default()
            .insert(id, Declared { alignment: "A".into(), kind: Kind::SpiralIn { pi: 1 }, anchor, fingerprint: fp });
        let g = PluginGrip { grip_id: id, anchor: Some(anchor), point: [0.0, 500.0, 0.0], axis: None, shape: PluginGripShape::Triangle, xy_plane: false };
        with_config(&p, || {
            grips.on_event(&mut host, event(&g, CustomGripPhase::Begin, Point::new(500.0, 0.0)));
            grips.on_event(&mut host, event(&g, CustomGripPhase::Settle, Point::new(600.0, 0.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("no entry spiral")), "{:?}", host.errors);
        assert!(host.undos.is_empty(), "a refused spiral writes nothing");
        assert!(history::saves(&p.core()).is_empty());
    }

    #[test]
    fn a_stale_spiral_grip_is_refused_not_guessed() {
        let (p, data, _) = spiral_project("gripspiralstale");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let entry = declared_grip(&host, "A", Kind::SpiralIn { pi: 1 });
        // The project's spiral changes behind the declarations.
        let mut session = EditSession::open(&data).unwrap();
        session.set_spiral(1, 40.0, 30.0).unwrap();
        p.save_alignment(&session.data().unwrap()).unwrap();
        with_config(&p, || {
            grips.on_event(&mut host, event(&entry, CustomGripPhase::Begin, at(&entry)));
            grips.on_event(&mut host, event(&entry, CustomGripPhase::Settle, Point::new(600.0, 0.0)));
        });
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert!(host.undos.is_empty(), "a refused drag writes nothing");
        assert!((saved_pis(&p)[1].spiral_in - 40.0).abs() < 1e-6, "the project keeps its own spiral");
    }
    /// Drag `grip` through Begin, a Move and the Settle that writes.
    fn drag(grips: &PiGrips, host: &mut TestHost, grip: &PluginGrip, to: Point) {
        grips.on_event(host, event(grip, CustomGripPhase::Begin, at(grip)));
        grips.on_event(host, event(grip, CustomGripPhase::Move, to));
        grips.on_event(host, event(grip, CustomGripPhase::Settle, to));
    }

    fn saved_pis_named(p: &Project, name: &str) -> Vec<Pi> {
        let data = reloaded(p).alignment_stored(name).unwrap();
        build::to_pis(&Alignment::new(&data).unwrap()).unwrap()
    }

    /// Two tabs of one project, each showing a drawing of its own. Tab 2's
    /// refresh must not erase tab 1's declarations: each host still
    /// declares its own grips.
    #[test]
    fn two_tabs_of_one_project_keep_their_own_declarations() {
        let (p, data) = project("griptabs");
        let b = AlignmentData {
            name: Some("B".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[
                Pi::new(Point::new(0.0, 0.0), None),
                Pi::new(Point::new(400.0, 0.0), Some(300.0)),
                Pi::new(Point::new(400.0, 400.0), None),
            ])
            .unwrap(),
            ..Default::default()
        };
        p.save_alignment(&b).unwrap();
        let grips = PiGrips::new();
        let mut tab1 = TestHost::with_tab(1);
        let mut tab2 = TestHost::with_tab(2);
        with_config(&p, || {
            draw_alignment_with(&mut tab1, Some(&p), &data).unwrap();
            draw_alignment_with(&mut tab2, Some(&p), &b).unwrap();
            grips.refresh(&mut tab1);
            grips.refresh(&mut tab2);
        });
        // Both hosts still declare their own grips; a drag in tab 1 acts on A
        // even though tab 2's refresh came last.
        let g = declared_grip(&tab1, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut tab1, &g, Point::new(550.0, 50.0)));
        assert!(tab1.errors.is_empty(), "{:?}", tab1.errors);
        assert_eq!(undo_verbs(&tab1.undos), ["Move PI"]);
        let pis = saved_pis_named(&p, "A");
        assert!((pis[1].point.n - 550.0).abs() < 1e-6 && (pis[1].point.e - 50.0).abs() < 1e-6, "{:?}", pis[1].point);
        let bp = saved_pis_named(&p, "B");
        assert!(bp[1].point.distance(Point::new(400.0, 0.0)) < 1e-6, "B is untouched: {:?}", bp[1].point);
    }

    /// A stored PI table is the alignment's own; a settled drag must leave
    /// it that way, or the next drag is blocked as an unapplied table (and
    /// Restore must put both back).
    #[test]
    fn a_drag_keeps_an_existing_pi_table_in_step() {
        let (p, data) = project("griptable");
        let a = Alignment::new(&data).unwrap();
        pitable::write(&p.pi_table_path("A"), &build::to_pi_table_with_stations(&a).unwrap()).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(550.0, 50.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        // The table still describes the saved alignment: the next drag is
        // not blocked.
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(560.0, 40.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let pis = saved_pis(&p);
        assert!((pis[1].point.n - 560.0).abs() < 1e-6 && (pis[1].point.e - 40.0).abs() < 1e-6, "{:?}", pis[1].point);
        let stored = Alignment::new(&p.alignment_stored("A").unwrap()).unwrap();
        let table = pitable::read(&p.pi_table_path("A")).unwrap();
        assert_eq!(pitable::unchanged(&stored, &table), Some(true), "the table is the saved alignment's own");
        // Restore puts the alignment and its table back together.
        let saves = history::saves(&p.core());
        let entry = saves.iter().find(|s| s.label == "Move PI").unwrap_or_else(|| panic!("no Move PI entry: {saves:?}"));
        history::restore(&p.core(), &entry.id).unwrap();
        let back = Alignment::new(&p.alignment_stored("A").unwrap()).unwrap();
        let table = pitable::read(&p.pi_table_path("A")).unwrap();
        assert_eq!(pitable::unchanged(&back, &table), Some(true), "Restore puts the table back with the alignment");
    }

    /// The offset that follows a dragged alignment is rebuilt with it; its
    /// own PI table must be kept in step too, or the next drag on the offset
    /// is blocked as an unapplied table. Restore puts the alignment, the
    /// offset and both tables back.
    #[test]
    fn a_drag_keeps_a_following_offsets_pi_table_in_step() {
        use civil_engine::alignment::OffsetOf;
        let (p, data) = project("gripofftable");
        let a = Alignment::new(&data).unwrap();
        let mut off = AlignmentData {
            name: Some("Off".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[Pi::new(Point::new(10.0, 0.0), None), Pi::new(Point::new(900.0, 0.0), None)]).unwrap(),
            offset_of: Some(OffsetOf { parent: "A".into(), offset: 10.0, ..Default::default() }),
            ..Default::default()
        };
        off.coord_geom = civil_engine::alignment::build::offset_of(&a, off.offset_of.as_ref().unwrap()).unwrap();
        p.save_alignment(&off).unwrap();
        let off_a = Alignment::new(&off).unwrap();
        // Both have a table of their own, as RD_ALIGNEDIT leaves one.
        pitable::write(&p.pi_table_path("A"), &build::to_pi_table_with_stations(&a).unwrap()).unwrap();
        pitable::write(&p.pi_table_path("Off"), &build::to_pi_table_with_stations(&off_a).unwrap()).unwrap();
        let read = |n: &str| (std::fs::read(p.core().alignment_path(n)).unwrap(), std::fs::read(p.pi_table_path(n)).unwrap());
        let before_a = read("A");
        let before_off = read("Off");

        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        // Move the parent's first PI: the offset follows it and is drawn.
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(550.0, 50.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let parent_save = history::saves(&p.core()).into_iter().next().expect("a history entry").id;
        // The offset's table is the rebuilt offset's own, so a drag on the
        // offset itself is not blocked as an unapplied table.
        let off_now = Alignment::new(&p.alignment_stored("Off").unwrap()).unwrap();
        let table = pitable::read(&p.pi_table_path("Off")).unwrap();
        assert_eq!(pitable::unchanged(&off_now, &table), Some(true), "the offset's table follows its rebuild");
        let g = declared_grip(&host, "Off", Kind::Pi { pi: 1 });
        let from = at(&g);
        let to = Point::new(from.n + 20.0, from.e + 20.0);
        with_config(&p, || drag(&grips, &mut host, &g, to));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!((saved_pis_named(&p, "Off")[1].point.n - to.n).abs() < 1e-6, "the offset's PI moved");
        // Restore the parent drag: the alignment, the offset and both tables.
        history::restore(&p.core(), &parent_save).unwrap();
        assert_eq!(read("A"), before_a, "the alignment and its table are back");
        assert_eq!(read("Off"), before_off, "the offset and its table are back");
    }

    /// The offset's table has changes not applied yet, so it is the user's:
    /// the parent drag rebuilds the offset but leaves its table as it is,
    /// and says so by name.
    #[test]
    fn a_drag_leaves_a_following_offsets_edited_pi_table_alone() {
        use civil_engine::alignment::OffsetOf;
        let (p, data) = project("gripofftableedit");
        let a = Alignment::new(&data).unwrap();
        let mut off = AlignmentData {
            name: Some("Off".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[Pi::new(Point::new(10.0, 0.0), None), Pi::new(Point::new(900.0, 0.0), None)]).unwrap(),
            offset_of: Some(OffsetOf { parent: "A".into(), offset: 10.0, ..Default::default() }),
            ..Default::default()
        };
        off.coord_geom = civil_engine::alignment::build::offset_of(&a, off.offset_of.as_ref().unwrap()).unwrap();
        p.save_alignment(&off).unwrap();
        // Its own table, then one PI edited in it (RD_ALIGNEDIT, then a
        // spreadsheet), so it no longer matches the offset.
        let off_a = Alignment::new(&off).unwrap();
        let mut rows = build::to_pi_table_with_stations(&off_a).unwrap();
        rows[1].0.point.n += 4.0;
        pitable::write(&p.pi_table_path("Off"), &rows).unwrap();
        let before_off = std::fs::read(p.pi_table_path("Off")).unwrap();

        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(550.0, 50.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(std::fs::read(p.pi_table_path("Off")).unwrap(), before_off, "the edited table was overwritten");
        assert!(
            host.output.iter().any(|l| l.contains("'Off'") && l.contains("changes not applied yet")),
            "{:?}",
            host.output
        );
    }

    /// A two-curve PI (a stored `radius2` row) is split into two PIs by
    /// `to_pis`; each half is a simple curve, but the help says a two-curve
    /// PI gets no radius grip, so neither half may declare one. The round PI
    /// grips and the simple curve after it keep working.
    #[test]
    fn a_two_curve_pi_gets_no_radius_grip() {
        let p = crate::project::tests::temp_project("griptwocurve");
        let data = AlignmentData {
            name: Some("A".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[
                Pi::new(Point::new(0.0, 0.0), None),
                Pi { point: Point::new(0.0, 200.0), radius: Some(100.0), radius2: Some(60.0), turn1: 30f64.to_radians(), ..Default::default() },
                Pi::new(Point::new(200.0, 400.0), Some(80.0)),
                Pi::new(Point::new(400.0, 400.0), None),
            ])
            .unwrap(),
            ..Default::default()
        };
        p.save_alignment(&data).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let radius: Vec<_> = host.grips.iter().filter(|g| g.axis.is_some()).collect();
        let pi: Vec<_> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Circle).collect();
        assert_eq!(pi.len(), 3, "the two split halves and the simple curve: {:?}", host.grips);
        assert_eq!(radius.len(), 1, "only the simple curve gets a radius grip: {:?}", radius);
        // The simple curve's radius grip sets that curve's radius and leaves
        // the two-curve PI alone.
        let simple = Kind::Radius { pi: 3 };
        let g = declared_grip(&host, "A", simple);
        let pi_pt = saved_pis(&p)[3].point;
        let here = at(&g);
        let to = pi_pt.polar(pi_pt.angle_to(here), pi_pt.distance(here) * 1.5);
        with_config(&p, || drag(&grips, &mut host, &g, to));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let pis = saved_pis(&p);
        assert!((pis[3].radius.unwrap() - 120.0).abs() < 1e-6, "{:?}", pis[3].radius);
        assert!(pis[1].radius2.is_none() && pis[2].radius2.is_none(), "the halves stay split curves");
        assert!((pis[1].radius.unwrap() - 100.0).abs() < 1e-6 && (pis[2].radius.unwrap() - 60.0).abs() < 1e-6);
    }

    /// An alignment that doesn't round-trip is edited as it is; the engine's
    /// local rebuild keeps its ends, so the drawing declares no end grips
    /// (they could never move). The PI and radius grips stay.
    #[test]
    fn a_non_round_trip_alignment_gets_no_end_grips() {
        let p = crate::project::tests::temp_project("gripkinked");
        let mut data = AlignmentData {
            name: Some("A".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[
                Pi::new(Point::new(0.0, 0.0), None),
                Pi::new(Point::new(0.0, 100.0), Some(50.0)),
                Pi::new(Point::new(100.0, 100.0), None),
            ])
            .unwrap(),
            ..Default::default()
        };
        if let civil_engine::alignment::ElementData::Line(l) = &mut data.coord_geom[0] {
            l.end = Point::new(l.end.n + 0.5, l.end.e);
        }
        assert!(matches!(round_trip(&data), RoundTrip::Changes(_)), "the test data is kinked");
        p.save_alignment(&data).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        assert!(
            host.grips.iter().all(|g| g.axis.is_some() || g.shape == PluginGripShape::Circle),
            "no square end grips: {:?}",
            host.grips
        );
        assert_eq!(host.grips.iter().filter(|g| g.shape == PluginGripShape::Circle).count(), 1);
        assert_eq!(host.grips.iter().filter(|g| g.axis.is_some()).count(), 1);
    }

    /// After a version-history Restore the drawing is momentarily behind the
    /// project; the old declaration is refused, and the redraw's refresh
    /// lets the next drag work on the restored alignment.
    #[test]
    fn a_drag_after_a_restore_waits_for_the_refresh() {
        let (p, data) = project("griprestore");
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(550.0, 50.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let entry = history::saves(&p.core()).into_iter().find(|s| s.label == "Move PI").expect("the drag was recorded");
        history::restore(&p.core(), &entry.id).unwrap();
        // The drawing still shows the moved PI; the restored project does
        // not match the declaration, so a drag is refused, not guessed.
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        let before = host.undos.len();
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(700.0, 200.0)));
        assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
        assert_eq!(host.undos.len(), before, "a refused drag writes nothing");
        assert!((saved_pis(&p)[1].point.n - 500.0).abs() < 1e-6, "Restore put the PI back");
        // The redraw's re-declaration (refresh) reads the restored project;
        // the drag then moves the restored PI.
        host.errors.clear();
        with_config(&p, || grips.refresh(&mut host));
        let g = declared_grip(&host, "A", Kind::Pi { pi: 1 });
        close(g.point, [0.0, 500.0, 0.0]);
        with_config(&p, || drag(&grips, &mut host, &g, Point::new(550.0, 50.0)));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!((saved_pis(&p)[1].point.n - 550.0).abs() < 1e-6);
    }

    /// An end drag through the plugin saves the project and rebuilds the
    /// offset that follows it in one undo step.
    #[test]
    fn an_end_drag_rebuilds_a_following_offset() {
        use civil_engine::alignment::OffsetOf;
        let (p, data) = project("gripendoff");
        let a = Alignment::new(&data).unwrap();
        let mut off = AlignmentData {
            name: Some("Off".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[Pi::new(Point::new(10.0, 0.0), None), Pi::new(Point::new(900.0, 0.0), None)]).unwrap(),
            offset_of: Some(OffsetOf { parent: "A".into(), offset: 10.0, ..Default::default() }),
            ..Default::default()
        };
        off.coord_geom = civil_engine::alignment::build::offset_of(&a, off.offset_of.as_ref().unwrap()).unwrap();
        p.save_alignment(&off).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::End);
        let end = at(&g);
        let start = Point::new(0.0, 0.0);
        let dir = start.angle_to(end);
        let to = start.polar(dir, start.distance(end) - 100.0);
        with_config(&p, || drag(&grips, &mut host, &g, to));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Move alignment end"]);
        let main = Alignment::new(&p.alignment_stored("A").unwrap()).unwrap();
        let child = Alignment::new(&p.alignment_stored("Off").unwrap()).unwrap();
        // The end moves freely, so check the offset's end sits 10 m off the main end.
        assert!((child.end().distance(main.end()) - 10.0).abs() < 1e-3, "the offset follows: {:?} vs {:?}", child.end(), main.end());
        assert!(host.output.iter().any(|o| o.contains("follows")), "{:?}", host.output);
    }

    /// A start drag on a station-equationed alignment holds the start
    /// station: the saved file keeps `staStart` and the equation, and every
    /// station past the moved start shifts with the geometry.
    #[test]
    fn a_start_drag_holds_the_start_station_and_the_equation() {
        use civil_engine::alignment::data::StaEquationData;
        let p = crate::project::tests::temp_project("gripstarteq");
        let data = AlignmentData {
            name: Some("A".into()),
            sta_start: Some(1000.0),
            sta_equations: vec![StaEquationData { sta_back: 1050.0, sta_ahead: 1150.0, sta_internal: None, desc: None }],
            coord_geom: from_pis(&pis()).unwrap(),
            ..Default::default()
        };
        p.save_alignment(&data).unwrap();
        let before = Alignment::new(&data).unwrap();
        let mut host = TestHost::new();
        let grips = PiGrips::new();
        with_config(&p, || {
            draw_alignment_with(&mut host, Some(&p), &data).unwrap();
            grips.refresh(&mut host);
        });
        let g = declared_grip(&host, "A", Kind::Start);
        // 20 m back along the first leg (the first leg runs north).
        let to = Point::new(-20.0, 0.0);
        with_config(&p, || drag(&grips, &mut host, &g, to));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(undo_verbs(&host.undos), ["Move alignment start"]);
        let stored = p.alignment_stored("A").unwrap();
        assert_eq!(stored.sta_start, Some(1000.0), "the start station is held");
        assert_eq!(stored.sta_equations.len(), 1, "the equation stays");
        assert!((stored.sta_equations[0].sta_back - 1050.0).abs() < 1e-9 && (stored.sta_equations[0].sta_ahead - 1150.0).abs() < 1e-9);
        let a = Alignment::new(&stored).unwrap();
        assert!((a.length - (before.length + 20.0)).abs() < 1e-6, "the alignment grew 20 m: {} vs {}", a.length, before.length);
        assert!((a.sta_end() - (before.sta_end() + 20.0)).abs() < 1e-6, "the end station followed: {} vs {}", a.sta_end(), before.sta_end());
        assert!(a.elements[0].start().distance(to) < 1e-6, "the start moved: {:?}", a.elements[0].start());
        // Restore puts the start and the stationing back.
        let entry = history::saves(&p.core()).into_iter().find(|s| s.label == "Move start").unwrap();
        history::restore(&p.core(), &entry.id).unwrap();
        let back = Alignment::new(&p.alignment_stored("A").unwrap()).unwrap();
        assert!((back.length - before.length).abs() < 1e-6 && back.sta_start == 1000.0, "Restore puts the start back");
    }

}
