// SPDX-License-Identifier: GPL-3.0-only
//! The **Civil-OCS** tab of the host's quad (cursor) menu.
//!
//! Select a Civil object, open the cursor menu, and that object's verbs are
//! there: Edit Object, then the buttons of the object's contextual ribbon
//! tab (`civil_ribbon::CONTEXT_TABS`: its window and tools, the other
//! windows on its road, the next step), then Rebuild Out of Date. The same
//! labels, icons and commands as the ribbon, so the user learns one name
//! per action (docs/ux-findability.md, B1). With nothing of ours selected
//! the tab holds only Edit Object and Rebuild Out of Date.
//!
//! Every item is a `QuadActionDef::Command`: the host runs the command line
//! through its ordinary command path with the selection set to the quad's
//! target, and each of these commands goes on with the selected object
//! (`commands/context_hunt.rs` holds every one to it), so no callback is
//! needed.
//!
//! The host filters quad tabs by entity type only (`applies_to`), and a
//! Civil object is plain lines, arcs and text told apart by its `CIVIL` tag,
//! which the host does not read when it builds the menu. So the tab stays
//! universal (`applies_to: ["*"]`) and the **items** follow the selection
//! (workflow polish pass, batch 5): on a selection change a worker reads
//! the first selected entities' tags and, when the kind of object changed,
//! registers the panel again with that kind's items (a registration of the
//! same panel id by the same plugin replaces it). The reads and the
//! registration block on the host, so they never run on the runner thread
//! nor on the shared selection feed's (`notif`, `panels.rs` module docs).
//! A quad opened on a hovered object that is not selected shows the items
//! of the selection, or the short list: the plugin is not told what is
//! hovered.
//!
//! Registration cannot happen in `on_load`: the runner calls it before the
//! host knows this process by its plugin id, and the host refuses a quad
//! panel from a plugin that is "not a loaded, alive plugin" (and prints the
//! refusal). So the first try waits a moment off the load path, and the
//! first command registers if that has not gone through.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ocs_plugin_api::dialog::{QuadActionDef, QuadItemDef, QuadPanelDef};
use ocs_plugin_api::host::{Handle, HostApi, HostNotification, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
use ocs_plugin_api::ribbon::{IconKind, ModuleEvent, RibbonItem};

use crate::draw::{Tag, XDATA_APP};

/// The panel's raw id; the host shows it as `plugin:<plugin id>:civil_object`.
pub const PANEL_ID: &str = "civil_object";

macro_rules! icon {
    ($file:literal) => {
        include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/civil/", $file)).as_slice()
    };
}

/// One item: `(control id, label, command line, icon)`.
type Item = (String, &'static str, String, &'static [u8]);

/// The kind of object (a `civil_ribbon::CONTEXT_TABS` kind word) tag `tag`
/// names, if it has a contextual tab.
fn kind_of_tag(tag: &Tag) -> Option<&'static str> {
    civil_ribbon::CONTEXT_TABS.iter().map(|t| t.kind).find(|k| *k == tag.kind)
}

/// The items for a selected object of `kind`, in the order of the work:
/// Edit Object leads (it opens whatever is selected), the plain buttons of
/// the object's contextual tab follow in the tab's order, Rebuild Out of
/// Date closes. The tab's dropdowns (PIs, Regions, Manage…) stay on the
/// ribbon: a cursor menu is a short list, and nothing that deletes is one
/// click from the cursor. `None`: nothing of ours is selected.
pub fn items(kind: Option<&str>) -> Vec<Item> {
    let mut list: Vec<Item> = vec![("edit_object".into(), "Edit Object", "RD_EDIT".into(), icon!("object-edit.svg"))];
    if let Some(i) = kind.and_then(|k| civil_ribbon::CONTEXT_TABS.iter().position(|t| t.kind == k)) {
        for group in civil_ribbon::context_groups(i).iter().filter(|g| !g.title.starts_with("Manage")) {
            for item in &group.tools {
                let (RibbonItem::LargeTool(t) | RibbonItem::LabeledTool(t)) = item else { continue };
                let (ModuleEvent::Command(line), IconKind::Svg(svg)) = (&t.event, t.icon) else { continue };
                // The closing item rebuilds everything out of date.
                if line.starts_with("RD_REBUILD") {
                    continue;
                }
                list.push((t.id.to_ascii_lowercase(), t.label, line.clone(), svg));
            }
        }
    }
    list.push(("rebuild_out_of_date".into(), "Rebuild Out of Date", "RD_REBUILD".into(), icon!("rebuild-all.svg")));
    list
}

/// The quad panel as registered with the host while an object of `kind`
/// is selected.
pub fn panel(kind: Option<&str>) -> QuadPanelDef {
    items(kind).into_iter().fold(QuadPanelDef::new(PANEL_ID, "Civil-OCS").with_applies_to(vec!["*".to_string()]), |panel, (id, label, command, svg)| {
        panel.with_item(QuadItemDef { control_id: id, label: label.into(), icon: IconKind::Svg(svg).into(), action: QuadActionDef::Command(command) })
    })
}

/// How long after load the first registration waits, how long between
/// tries, and how many tries: the host prints each refusal, so these are
/// few and far apart (grips retry faster because theirs is silent).
const BOOT_WAIT: Duration = Duration::from_millis(1500);
const BOOT_RETRY: Duration = Duration::from_secs(3);
const BOOT_TRIES: usize = 4;

/// At most this many selected entities have their tag read per selection
/// change: a click selects one object, and whole-object selection grows it
/// to pieces of the same object.
const PROBES: usize = 8;

/// What the items follow: the drawing whose selection is read, and the
/// kind of object the registered panel is for.
#[derive(Default)]
struct Follow {
    tab: Option<u64>,
    sender: Option<Arc<dyn PluginRequestSender>>,
    jobs: Option<Sender<Job>>,
    /// Bumped when the drawing changes: a read asked before it is dropped.
    generation: u64,
    kind: Option<&'static str>,
}

/// A selection to read; the worker takes the newest.
struct Job {
    generation: u64,
    handles: Vec<Handle>,
    sender: Arc<dyn PluginRequestSender>,
}

/// Whether the host has taken the panel, and what its items follow.
#[derive(Default, Clone)]
pub struct QuadMenu {
    registered: Arc<AtomicBool>,
    /// A command already tried once: a refusal then is not the boot race,
    /// and trying again on every command would print it every time.
    tried_in_command: Arc<AtomicBool>,
    follow: Arc<Mutex<Follow>>,
}

fn taken(response: Result<PluginResponse, ocs_plugin_api::host::PluginRequestError>) -> bool {
    matches!(response, Ok(PluginResponse::QuadPanelsRegistered { ok, .. }) if !ok.is_empty() && ok.iter().all(|taken| *taken))
}

/// The kind of the first object with a contextual tab among `handles`,
/// read through `sender` (off the runner thread: each read blocks).
fn selected_kind(sender: &dyn PluginRequestSender, handles: &[Handle]) -> Option<&'static str> {
    handles.iter().take(PROBES).find_map(|&handle| {
        let Ok(PluginResponse::Record(Some(record))) = sender.request(PluginRequest::ReadRecord { handle, app_name: XDATA_APP.into() }) else { return None };
        kind_of_tag(&Tag::from_record(&record)?)
    })
}

impl QuadMenu {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Follow> {
        self.follow.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// On load: register off the load path, once the host knows this plugin.
    pub fn load(&self, host: &mut dyn HostApi) {
        if cfg!(test) {
            return;
        }
        self.bind(host);
        let Some(sender) = host.plugin_request_sender() else { return };
        let registered = Arc::clone(&self.registered);
        let follow = Arc::clone(&self.follow);
        std::thread::spawn(move || {
            std::thread::sleep(BOOT_WAIT);
            for _ in 0..BOOT_TRIES {
                if registered.load(Ordering::Relaxed) {
                    return;
                }
                let kind = follow.lock().unwrap_or_else(|e| e.into_inner()).kind;
                if taken(sender.request(PluginRequest::RegisterQuadPanels { panels: vec![panel(kind)] })) {
                    registered.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(BOOT_RETRY);
            }
        });
    }

    /// Follow the running command's drawing and its request sender.
    pub fn bind(&self, host: &mut dyn HostApi) {
        let tab = host.tab_id();
        let sender: Option<Arc<dyn PluginRequestSender>> = host.plugin_request_sender().map(Arc::from);
        let mut st = self.lock();
        if st.tab != Some(tab) {
            // Another drawing: a request still in flight for the old tab
            // may never return, so the old worker is retired with its queue.
            st.jobs = None;
            st.generation = st.generation.wrapping_add(1);
        }
        st.tab = Some(tab);
        st.sender = sender;
    }

    /// Before a command: register if the boot tries have not gone through
    /// (the host knows the plugin by now, since it is dispatching to it).
    pub fn ensure(&self, host: &mut dyn HostApi, plugin_id: &str) {
        self.ensure_with(|panels| host.register_quad_panels(plugin_id, panels));
    }

    fn ensure_with(&self, register: impl FnOnce(&[QuadPanelDef]) -> Vec<bool>) {
        if self.registered.load(Ordering::Relaxed) || self.tried_in_command.swap(true, Ordering::Relaxed) {
            return;
        }
        let kind = self.lock().kind;
        let ok = register(&[panel(kind)]);
        if !ok.is_empty() && ok.iter().all(|taken| *taken) {
            self.registered.store(true, Ordering::Relaxed);
        }
    }

    /// Selection changes in the bound drawing move the items to the kind
    /// of object selected.
    pub fn on_notification(&self, notification: &HostNotification) {
        match notification {
            HostNotification::SelectionChangedV4 { tab_id, handles } => {
                if self.lock().tab.is_none_or(|t| t == *tab_id) {
                    self.selection_changed(handles);
                }
            }
            // API 22 and later: sent INSTEAD OF the handle lists (see
            // `notif`); the handles are read off this thread.
            HostNotification::SelectionChangedDigest { tab_id, revision, count } => {
                let (tab, sender) = {
                    let st = self.lock();
                    (st.tab, st.sender.clone())
                };
                if tab.is_some_and(|t| t != *tab_id) {
                    return;
                }
                let quad = self.clone();
                crate::notif::selection(crate::notif::Consumer::Quad, sender, *tab_id, *revision, *count, Box::new(move |handles| quad.selection_changed(handles)));
            }
            // The tab-less form is only safe when no tab is bound.
            HostNotification::SelectionChanged { handles } => {
                if self.lock().tab.is_none() {
                    self.selection_changed(handles);
                }
            }
            HostNotification::DocumentTabClosed { tab_id } | HostNotification::DocumentOpened { tab_id } => {
                let mut st = self.lock();
                if st.tab == Some(*tab_id) {
                    st.generation = st.generation.wrapping_add(1);
                    if matches!(notification, HostNotification::DocumentTabClosed { .. }) {
                        // A request for a closed tab never returns.
                        st.tab = None;
                        st.sender = None;
                        st.jobs = None;
                    }
                }
            }
            _ => {}
        }
    }

    /// Queue a read of what is selected now. Only bookkeeping happens here
    /// (the runner thread, or the selection feed's): the reads block.
    fn selection_changed(&self, handles: &[Handle]) {
        let mut st = self.lock();
        let Some(sender) = st.sender.clone() else { return };
        let job = Job { generation: st.generation, handles: handles.iter().take(PROBES).copied().collect(), sender };
        let jobs = match &st.jobs {
            Some(jobs) => jobs.clone(),
            None => {
                let (jobs, work) = mpsc::channel();
                let (follow, registered) = (Arc::clone(&self.follow), Arc::clone(&self.registered));
                let _ = std::thread::Builder::new().name("civil-quad".into()).spawn(move || run_jobs(follow, registered, work));
                st.jobs = Some(jobs.clone());
                jobs
            }
        };
        if jobs.send(job).is_err() {
            st.jobs = None;
        }
    }
}

fn run_jobs(follow: Arc<Mutex<Follow>>, registered: Arc<AtomicBool>, work: Receiver<Job>) {
    let current = |job: &Job| follow.lock().unwrap_or_else(|e| e.into_inner()).generation == job.generation;
    while let Ok(mut job) = work.recv() {
        // Only the latest selection matters.
        while let Ok(newer) = work.try_recv() {
            job = newer;
        }
        if !current(&job) {
            continue;
        }
        let kind = selected_kind(job.sender.as_ref(), &job.handles);
        let shown = follow.lock().unwrap_or_else(|e| e.into_inner()).kind;
        if !current(&job) || (kind == shown && registered.load(Ordering::Relaxed)) {
            continue;
        }
        let ok = taken(job.sender.request(PluginRequest::RegisterQuadPanels { panels: vec![panel(kind)] }));
        crate::notif::trace(|| format!("quad items for {kind:?}: {}", if ok { "taken" } else { "refused" }));
        if ok {
            follow.lock().unwrap_or_else(|e| e.into_inner()).kind = kind;
            registered.store(true, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn pairs(p: &QuadPanelDef) -> Vec<(&str, &str)> {
        p.items
            .iter()
            .map(|i| match &i.action {
                QuadActionDef::Command(c) => (i.label.as_str(), c.as_str()),
                QuadActionDef::Callback => panic!("{}: every item runs a command", i.control_id),
            })
            .collect()
    }

    /// The items follow the kind of object selected: Edit Object, the
    /// plain buttons of that object's contextual tab under the ribbon's
    /// names, Rebuild Out of Date. Nothing of ours selected: the two that
    /// fit anything.
    #[test]
    fn the_quad_tab_offers_the_selected_objects_verbs() {
        let none = panel(None);
        assert_eq!((none.panel_id.as_str(), none.title.as_str()), (PANEL_ID, "Civil-OCS"));
        assert_eq!(none.applies_to, ["*"], "a Civil object is plain entities: the tab is universal");
        assert_eq!(pairs(&none), [("Edit Object", "RD_EDIT"), ("Rebuild Out of Date", "RD_REBUILD")]);
        assert_eq!(pairs(&panel(Some("SAMP"))), pairs(&none), "a kind with no contextual tab");

        assert_eq!(
            pairs(&panel(Some("ALIGN"))),
            [
                ("Edit Object", "RD_EDIT"),
                ("Edit Alignment", "RD_ALIGNWINDOW"),
                ("Design Speeds", "RD_ALIGNSPEED"),
                ("Design Check", "RD_ALIGNCHECK"),
                ("Alignment Labels", "RD_ALIGNLABELS"),
                ("Edit Profile", "RD_PROFWINDOW"),
                ("Edit Superelevation", "RD_SUPERWINDOW"),
                ("Edit Corridor", "RD_CORREDIT"),
                ("Section Viewer", "RD_SECTIONWINDOW"),
                ("Road Drainage", "RD_DRAINAGE"),
                ("Ground Profile from Surface", "RD_PROFILESURF"),
                ("Profile View", "RD_PROFILEVIEW"),
                ("Create Corridor", "RD_CORRIDOR"),
                ("Rebuild Out of Date", "RD_REBUILD"),
            ]
        );
        for tab in civil_ribbon::CONTEXT_TABS {
            let p = panel(Some(tab.kind));
            let got = pairs(&p);
            assert_eq!((got[0], got[got.len() - 1]), (("Edit Object", "RD_EDIT"), ("Rebuild Out of Date", "RD_REBUILD")), "{}", tab.title);
            // Each item between is a button of the tab, and none is in
            // its Manage group (nothing that deletes is on the cursor).
            let lines = tab.lines();
            let manage: Vec<&str> = tab.groups.iter().filter(|g| g.title.starts_with("Manage")).flat_map(|g| g.items.iter()).flat_map(|i| i.lines()).collect();
            for (label, line) in &got[1..got.len() - 1] {
                assert!(lines.contains(line) && !manage.contains(line), "{}: {label} ({line})", tab.title);
                assert_eq!(*label, civil_ribbon::place_of_line(line).unwrap().label, "{}: the ribbon's name", tab.title);
            }
            assert!(got.len() > 3, "{}: the tab's buttons are there", tab.title);
            assert_ne!(pairs(&panel(Some(tab.kind))), pairs(&none));
        }
    }

    /// The host's laws for a panel (`src/plugin/quad.rs`): ids non-empty and
    /// free of `:`, control ids unique, at most 64 items, icons within 8 KiB
    /// (a bigger one degrades to a glyph tile).
    #[test]
    fn the_panel_keeps_the_hosts_registration_laws() {
        for kind in std::iter::once(None).chain(civil_ribbon::CONTEXT_TABS.iter().map(|t| Some(t.kind))) {
            let p = panel(kind);
            assert!(!p.panel_id.is_empty() && !p.panel_id.contains(':'));
            assert!(p.items.len() <= 64);
            let ids: BTreeSet<&str> = p.items.iter().map(|i| i.control_id.as_str()).collect();
            assert_eq!(ids.len(), p.items.len(), "{kind:?}: control ids repeat");
            for (id, _, command, svg) in items(kind) {
                assert!(!id.is_empty() && !id.contains(':'), "{id}");
                assert!(svg.len() <= 8 * 1024, "{id}: icon over the host's 8 KiB budget");
                assert!(svg.starts_with(b"<svg"), "{id}: not an SVG");
                let verb = command.split_whitespace().next().unwrap();
                assert!(include_str!("lib.rs").contains(&format!("\"{verb}\" =>")), "{command} is not a command");
            }
            // Each item has its own picture.
            let icons: BTreeSet<&[u8]> = items(kind).into_iter().map(|(_, _, _, svg)| svg).collect();
            assert_eq!(icons.len(), items(kind).len(), "{kind:?}: two items share an icon");
        }
    }

    /// With a host that takes the panel, the first command registers it
    /// once; a refusal is not retried on every command.
    #[test]
    fn the_first_command_registers_once() {
        for take in [true, false] {
            let (menu, mut calls) = (QuadMenu::new(), 0);
            for _ in 0..2 {
                menu.ensure_with(|panels| {
                    assert_eq!(panels, [panel(None)]);
                    calls += 1;
                    vec![take; panels.len()]
                });
            }
            assert_eq!(calls, 1, "taken: once is enough; refused: the host prints it, do not repeat it");
            assert_eq!(menu.registered.load(Ordering::Relaxed), take);
        }
    }

    /// A host whose entities carry `tags` by handle; keeps the panels it
    /// was asked to register.
    struct Drawing {
        tags: Vec<(u64, Tag)>,
        registered: Mutex<Vec<QuadPanelDef>>,
        reads: Mutex<usize>,
    }

    impl PluginRequestSender for Drawing {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            Ok(match req {
                PluginRequest::ReadRecord { handle, .. } => {
                    *self.reads.lock().unwrap() += 1;
                    PluginResponse::Record(self.tags.iter().find(|(h, _)| *h == u64::from(handle)).map(|(_, t)| t.record()))
                }
                PluginRequest::RegisterQuadPanels { panels } => {
                    let ok = vec![true; panels.len()];
                    self.registered.lock().unwrap().extend(panels);
                    PluginResponse::QuadPanelsRegistered { ok, errors: Vec::new() }
                }
                _ => PluginResponse::Ok,
            })
        }
    }

    fn wait_for(done: impl Fn() -> bool) -> bool {
        for _ in 0..400 {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// The selection decides the items: an alignment selected registers
    /// the alignment's, a corridor the corridor's, nothing (or a plain
    /// line) the short list; the same kind again registers nothing; and
    /// the reads stop at a few entities however long the selection is.
    #[test]
    fn the_items_follow_the_selection() {
        let drawing = Arc::new(Drawing {
            tags: vec![(1, Tag::alignment("Main Road")), (2, Tag::alignment("Side Road")), (3, Tag::corridor("Main Corr")), (5, Tag::sample_lines("Main Road", "SL-1"))],
            registered: Mutex::new(Vec::new()),
            reads: Mutex::new(0),
        });
        let menu = QuadMenu::new();
        {
            let mut st = menu.lock();
            st.tab = Some(9);
            st.sender = Some(drawing.clone());
        }
        let registered = |n: usize| wait_for(|| drawing.registered.lock().unwrap().len() == n);
        let select = |list: &[u64]| menu.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 9, handles: list.iter().map(|h| Handle::new(*h)).collect() });

        select(&[1]);
        assert!(registered(1), "an alignment selected");
        assert_eq!(drawing.registered.lock().unwrap()[0], panel(Some("ALIGN")));
        assert_eq!(menu.lock().kind, Some("ALIGN"));

        // Another alignment: the same items, nothing to register. Then a
        // corridor (a plain line before it in the selection is passed over).
        select(&[2]);
        select(&[4, 3]);
        assert!(registered(2), "a corridor selected");
        assert_eq!(drawing.registered.lock().unwrap()[1], panel(Some("CORR")));

        // Another drawing's selection is not ours.
        menu.on_notification(&HostNotification::SelectionChangedV4 { tab_id: 7, handles: vec![Handle::new(1)] });
        // A kind with no contextual tab, then nothing: the short list, once.
        select(&[5]);
        assert!(registered(3));
        assert_eq!(drawing.registered.lock().unwrap()[2], panel(None));
        select(&[]);
        // A long selection is read only at its start.
        let before = *drawing.reads.lock().unwrap();
        let long: Vec<u64> = (100..400).collect();
        select(&long);
        assert!(wait_for(|| *drawing.reads.lock().unwrap() == before + PROBES), "{} reads", *drawing.reads.lock().unwrap() - before);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(drawing.registered.lock().unwrap().len(), 3, "nothing new to register");

        // The tab closed: nothing is asked of it again.
        menu.on_notification(&HostNotification::DocumentTabClosed { tab_id: 9 });
        select(&[1]);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(drawing.registered.lock().unwrap().len(), 3);
        assert!(menu.lock().sender.is_none());
    }
}
