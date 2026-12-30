//! The notification streams the host REPLACES by the manifest's
//! `api_version`, and the one place that turns the new ones back into what
//! this plugin's consumers were written for.
//!
//! The host picks, per plugin, which notification to send from the
//! `api_version` in `plugin.toml` (OCS `ocs_plugin_api`:
//! `process/manager.rs` `broadcast_selection_changed`, the app's
//! `plugin/v4_support.rs` `publish_document_delta`; the version notes are in
//! `manifest.rs`). Raising that number for one feature therefore swaps
//! streams the plugin already relies on, and a `match` that knows only the
//! old variant goes quiet without an error. Audited from API 13 to 33:
//!
//! | since | sent                     | INSTEAD OF                                | used by |
//! |---|---|---|---|
//! | 22 | `SelectionChangedDigest` | `SelectionChangedV4`, `SelectionChanged`  | panels (Civil Properties), objsel, grips, quad (cursor menu items) |
//! | 27 | `DocumentChangedDelta`   | `DocumentChangedRegions`                  | grips (re-declare, sample line follow) |
//!
//! Nothing else is replaced in that range. The other version gates only add
//! calls the plugin answers with the trait defaults (24 `on_undo_step`: the
//! document undo stays; 25 `tools`: none; 28 `input_kind`: a point; 31
//! `ribbon_tabs`: used) or new variants only it would send or be sent
//! (15 `QuadAction`, 29 `PanelSurfaceEvent`).
//!
//! A digest carries no handles (`tab_id`, `revision`, `count`), and
//! `on_notification` has no `HostApi`. The handles are read with
//! `PluginRequest::GetSelection` through the consumer's cached
//! [`PluginRequestSender`], which is pinned to its tab, so a digest for
//! another tab is never read. That request blocks until the host serves it,
//! so it runs on a worker thread, never on the runner (`panels.rs` module
//! docs: a blocking request there deadlocks with a dispatch for another
//! tab). The handles then go to the code the legacy variants feed.
//!
//! [`ROUTED`] and the guard tests below keep a later `api_version` bump from
//! dropping a stream again. The unit tests cannot see what a real host
//! sends, so `tools/check_notif_streams.py` checks that against OCS
//! `--serve`: with `CIVIL_NOTIF_TRACE=<file>` set, [`trace`] writes each
//! notification received and what it led to into that file (a panel's values
//! cannot be read back from the host).

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use ocs_plugin_api::host::{Handle, HostNotification, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

/// The host API version the table above was audited against (2026-12-29, v2026.53:
/// the streams gated after 33 are new kinds, MapTilesWanted 65, EntityActivated 53,
/// a v94 notice and PanelAction 98, none replacing one handled here). Raising
/// `plugin.toml`'s `api_version` past it fails the guard test until the
/// host's version notes are read again.
#[cfg(test)]
pub const AUDITED_API: u32 = 108;

/// One replaced stream: from `since`, the host sends `sent` and no longer
/// any of `legacy` to this plugin.
#[cfg(test)]
pub struct Routed {
    pub since: u32,
    pub sent: &'static str,
    pub legacy: &'static [&'static str],
}

#[cfg(test)]
pub const ROUTED: &[Routed] = &[
    Routed { since: 22, sent: "SelectionChangedDigest", legacy: &["SelectionChangedV4", "SelectionChanged"] },
    Routed { since: 27, sent: "DocumentChangedDelta", legacy: &["DocumentChangedRegions"] },
];

/// Who asked for a selection; one pending read each per tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Consumer {
    Panels,
    Grips,
    Select,
    /// The cursor menu's items (`quad.rs`).
    Quad,
}

type Deliver = Box<dyn FnOnce(&[Handle]) + Send>;

struct Job {
    who: Consumer,
    sender: Option<Arc<dyn PluginRequestSender>>,
    tab: u64,
    revision: u64,
    count: u64,
    seq: u64,
    generation: u64,
    deliver: Deliver,
}

#[derive(Default)]
struct State {
    jobs: Option<Sender<Job>>,
    /// Bumped when a document opens or a tab closes: reads asked before it
    /// are about another drawing and are not delivered.
    generation: u64,
    seq: u64,
    /// The newest request of each consumer and tab: an older one still
    /// queued is skipped (the newest read answers for it).
    latest: HashMap<(Consumer, u64), u64>,
    /// The last selection read, by tab and digest revision: the three
    /// consumers ask about the same digest, and one read serves them.
    cache: Option<(u64, u64, Vec<Handle>)>,
}

/// Reads the selection a digest announces and hands it on, in order.
pub struct SelectionFeed {
    state: Arc<Mutex<State>>,
    /// Run each read on the calling thread (unit tests of the consumers,
    /// whose fake senders never block). Nothing is cached then: tests share
    /// the process-wide feed and reuse tab ids and revisions.
    inline: bool,
}

impl SelectionFeed {
    pub fn new(inline: bool) -> Self {
        Self { state: Arc::new(Mutex::new(State::default())), inline }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A digest for `tab`, which `sender` is pinned to: read the selection
    /// (nothing to read when `count` is 0) and call `deliver` with it.
    /// Without a sender only an empty selection can be delivered.
    pub fn submit(&self, who: Consumer, sender: Option<Arc<dyn PluginRequestSender>>, tab: u64, revision: u64, count: u64, deliver: Deliver) {
        let mut st = self.lock();
        st.seq += 1;
        let seq = st.seq;
        st.latest.insert((who, tab), seq);
        let job = Job { who, sender, tab, revision, count, seq, generation: st.generation, deliver };
        if self.inline {
            drop(st);
            run(&self.state, job, false);
            return;
        }
        let jobs = match &st.jobs {
            Some(jobs) => jobs.clone(),
            None => {
                let (jobs, work) = mpsc::channel::<Job>();
                let state = Arc::clone(&self.state);
                let _ = std::thread::Builder::new().name("civil-selection".into()).spawn(move || {
                    for job in work {
                        run(&state, job, true);
                    }
                });
                st.jobs = Some(jobs.clone());
                jobs
            }
        };
        if jobs.send(job).is_err() {
            st.jobs = None;
        }
    }

    /// A document opened in a tab, or a tab closed: what was asked before is
    /// about another drawing. A read in flight for a closed tab never
    /// returns (the host defers it for ever), so the worker is replaced
    /// rather than trusted, as the panels replace theirs.
    pub fn document_replaced(&self, closed: bool) {
        let mut st = self.lock();
        st.generation = st.generation.wrapping_add(1);
        st.cache = None;
        st.latest.clear();
        if closed {
            st.jobs = None;
        }
    }
}

fn run(state: &Mutex<State>, job: Job, cache: bool) {
    let current = |st: &State| st.generation == job.generation && st.latest.get(&(job.who, job.tab)) == Some(&job.seq);
    let cached = {
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        if !current(&st) {
            return;
        }
        st.cache.as_ref().filter(|(t, r, _)| cache && *t == job.tab && *r == job.revision).map(|(_, _, h)| h.clone())
    };
    let handles = match (job.count, cached) {
        (0, _) => Vec::new(),
        (_, Some(handles)) => handles,
        _ => {
            let Some(sender) = &job.sender else { return };
            let Ok(PluginResponse::Selection(handles)) = sender.request(PluginRequest::GetSelection) else { return };
            handles
        }
    };
    {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        if st.generation != job.generation {
            return;
        }
        if cache && job.count > 0 {
            st.cache = Some((job.tab, job.revision, handles.clone()));
        }
    }
    trace(|| format!("selection for {:?} tab {} revision {}: {:?}", job.who, job.tab, job.revision, handles.iter().map(|h| u64::from(*h)).collect::<Vec<_>>()));
    (job.deliver)(&handles);
}

/// One line into the file `CIVIL_NOTIF_TRACE` names; nothing without it.
pub fn trace(line: impl FnOnce() -> String) {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    let Some(path) = FILE.get_or_init(|| std::env::var_os("CIVIL_NOTIF_TRACE").map(Into::into)) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        // One write: lines from the runner and the workers do not mix.
        let _ = file.write_all(format!("{}\n", line()).as_bytes());
    }
}

fn feed() -> &'static SelectionFeed {
    static FEED: OnceLock<SelectionFeed> = OnceLock::new();
    FEED.get_or_init(|| SelectionFeed::new(cfg!(test)))
}

/// A `SelectionChangedDigest` a consumer takes for its own tab: `deliver`
/// gets the handles the legacy `SelectionChangedV4` would have carried.
pub fn selection(who: Consumer, sender: Option<Arc<dyn PluginRequestSender>>, tab: u64, revision: u64, count: u64, deliver: Deliver) {
    feed().submit(who, sender, tab, revision, count, deliver);
}

/// The plugin's `on_notification` calls this first with every notification.
pub fn observe(notification: &HostNotification) {
    trace(|| format!("notification {}", format!("{notification:?}").chars().take(300).collect::<String>()));
    match notification {
        HostNotification::DocumentOpened { .. } => feed().document_replaced(false),
        HostNotification::DocumentTabClosed { .. } => feed().document_replaced(true),
        _ => {}
    }
}

/// What a v27 `DocumentChangedDelta` means in the terms of the v13
/// `DocumentChangedRegions` the consumers were written for: the touched
/// entity handles and the touched records.
///
/// - `full_refresh_required`: the host cannot vouch for its lists. The empty
///   region says exactly that to the consumers ("unknown, walk everything").
/// - Nothing listed and no refresh required is an exact "nothing changed":
///   `None`, and nothing is refreshed. (An empty legacy region could not say
///   this; it always meant unknown.)
/// - Otherwise added, modified and deleted handles together. A deleted handle
///   stays in: its lookup fails, which the consumers read as "it may have
///   been ours".
pub fn delta_region(added: &[Handle], modified: &[Handle], deleted: &[Handle], records: &[(Handle, String)], full_refresh_required: bool) -> Option<(Vec<Handle>, Vec<(Handle, String)>)> {
    if full_refresh_required {
        return Some((Vec::new(), Vec::new()));
    }
    let mut entities: Vec<Handle> = added.iter().chain(modified).chain(deleted).copied().collect();
    entities.sort_by_key(|h| u64::from(*h));
    entities.dedup();
    if entities.is_empty() && records.is_empty() {
        return None;
    }
    Some((entities, records.to_vec()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocs_plugin_api::host::PluginRequestError;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A host whose selection is `handles`; counts the `GetSelection` reads.
    pub(crate) struct Selected {
        pub handles: Mutex<Vec<Handle>>,
        pub reads: AtomicUsize,
    }

    impl Selected {
        pub fn new(list: &[u64]) -> Self {
            Self { handles: Mutex::new(hs(list)), reads: AtomicUsize::new(0) }
        }
    }

    impl PluginRequestSender for Selected {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            Ok(match req {
                PluginRequest::GetSelection => {
                    self.reads.fetch_add(1, Ordering::SeqCst);
                    PluginResponse::Selection(self.handles.lock().unwrap().clone())
                }
                _ => PluginResponse::Ok,
            })
        }
    }

    fn hs(list: &[u64]) -> Vec<Handle> {
        list.iter().map(|h| Handle::new(*h)).collect()
    }

    type Got = Arc<Mutex<Vec<(Consumer, Vec<u64>)>>>;

    fn into(got: &Got, who: Consumer) -> Deliver {
        let got = Arc::clone(got);
        Box::new(move |h: &[Handle]| got.lock().unwrap().push((who, h.iter().map(|h| u64::from(*h)).collect())))
    }

    fn wait_for(done: impl Fn() -> bool) -> bool {
        for _ in 0..400 {
            if done() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_digest_is_answered_with_the_tabs_selection_off_the_calling_thread() {
        let feed = SelectionFeed::new(false);
        let host = Arc::new(Selected::new(&[4, 5]));
        let got: Got = Arc::default();
        let thread_of = Arc::new(Mutex::new(None));
        let (g, t) = (Arc::clone(&got), Arc::clone(&thread_of));
        feed.submit(
            Consumer::Panels,
            Some(host.clone()),
            7,
            1,
            2,
            Box::new(move |h| {
                *t.lock().unwrap() = Some(std::thread::current().id());
                g.lock().unwrap().push((Consumer::Panels, h.iter().map(|h| u64::from(*h)).collect()));
            }),
        );
        assert!(wait_for(|| got.lock().unwrap().len() == 1));
        assert_eq!(got.lock().unwrap()[0].1, [4, 5]);
        assert_ne!(thread_of.lock().unwrap().unwrap(), std::thread::current().id(), "the blocking read is not on the runner thread");
    }

    #[test]
    fn one_read_serves_every_consumer_of_the_same_digest_and_a_new_revision_reads_again() {
        let feed = SelectionFeed::new(false);
        let host = Arc::new(Selected::new(&[4]));
        let got: Got = Arc::default();
        for who in [Consumer::Panels, Consumer::Grips, Consumer::Select] {
            feed.submit(who, Some(host.clone()), 7, 3, 1, into(&got, who));
        }
        assert!(wait_for(|| got.lock().unwrap().len() == 3));
        assert_eq!(host.reads.load(Ordering::SeqCst), 1);
        assert!(got.lock().unwrap().iter().all(|(_, h)| h == &[4]));
        *host.handles.lock().unwrap() = hs(&[4, 9]);
        feed.submit(Consumer::Select, Some(host.clone()), 7, 4, 2, into(&got, Consumer::Select));
        assert!(wait_for(|| got.lock().unwrap().len() == 4));
        assert_eq!(got.lock().unwrap()[3].1, [4, 9]);
        assert_eq!(host.reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn an_empty_selection_needs_no_read_and_no_sender() {
        let feed = SelectionFeed::new(false);
        let got: Got = Arc::default();
        feed.submit(Consumer::Grips, None, 7, 5, 0, into(&got, Consumer::Grips));
        assert!(wait_for(|| got.lock().unwrap().len() == 1));
        assert!(got.lock().unwrap()[0].1.is_empty());
        // With something selected and no sender, nothing can be said.
        feed.submit(Consumer::Grips, None, 7, 6, 1, into(&got, Consumer::Grips));
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(got.lock().unwrap().len(), 1);
    }

    /// A read asked for the drawing a tab held before is not delivered into
    /// the one it holds now, and the feed still works after a close.
    #[test]
    fn a_read_asked_before_the_document_was_replaced_is_dropped() {
        struct Slow(Selected, Arc<Mutex<()>>);
        impl PluginRequestSender for Slow {
            fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
                let _held = self.1.lock().unwrap();
                self.0.request(req)
            }
        }
        let gate = Arc::new(Mutex::new(()));
        let host = Arc::new(Slow(Selected::new(&[4]), Arc::clone(&gate)));
        let feed = SelectionFeed::new(false);
        let got: Got = Arc::default();
        let held = gate.lock().unwrap();
        feed.submit(Consumer::Panels, Some(host.clone()), 7, 1, 1, into(&got, Consumer::Panels));
        std::thread::sleep(std::time::Duration::from_millis(30));
        feed.document_replaced(true);
        drop(held);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert!(got.lock().unwrap().is_empty(), "the old drawing's selection was dropped");
        feed.submit(Consumer::Panels, Some(host.clone()), 7, 1, 1, into(&got, Consumer::Panels));
        assert!(wait_for(|| got.lock().unwrap().len() == 1), "a new worker serves the next digest");
    }

    #[test]
    fn a_delta_maps_to_the_region_the_consumers_know() {
        let rec = vec![(Handle::new(9), "CIVIL".to_owned())];
        // Added, modified and deleted are all "touched", in handle order.
        assert_eq!(delta_region(&hs(&[5]), &hs(&[2, 5]), &hs(&[1]), &rec, false), Some((hs(&[1, 2, 5]), rec.clone())));
        // Records alone still count.
        assert_eq!(delta_region(&[], &[], &[], &rec, false), Some((Vec::new(), rec.clone())));
        // The host cannot vouch for its lists: the legacy "walk everything".
        assert_eq!(delta_region(&hs(&[5]), &[], &[], &rec, true), Some((Vec::new(), Vec::new())));
        // Exactly nothing changed.
        assert_eq!(delta_region(&[], &[], &[], &[], false), None);
    }

    fn sources() -> Vec<(std::path::PathBuf, String)> {
        fn collect(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, String)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") && path.file_name().is_some_and(|n| n != "notif.rs") {
                    out.push((path.clone(), std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        collect(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    /// Whether `text` has a `match` arm on `HostNotification::<variant>`.
    fn has_arm(text: &str, variant: &str) -> bool {
        let pattern = format!("HostNotification::{variant} ");
        text.lines().any(|l| l.contains(&pattern) && l.contains("=>") && !l.contains("on_notification(&"))
    }

    fn manifest_api() -> u32 {
        let toml = include_str!("../plugin.toml");
        let line = toml.lines().find(|l| l.trim_start().starts_with("api_version")).expect("plugin.toml has an api_version");
        line.split('=').nth(1).unwrap().trim().parse().expect("a number")
    }

    /// The regression this module exists for (api_version 13 → 33 silenced
    /// Civil Properties, whole-object selection and the grips' follow of the
    /// drawing): every file that handles a stream the host has replaced at
    /// the manifest's version must handle the replacement too.
    #[test]
    fn every_stream_the_manifest_version_replaces_is_handled_where_the_legacy_one_is() {
        let api = manifest_api();
        let files = sources();
        let mut handled = 0;
        for routed in ROUTED.iter().filter(|r| r.since <= api) {
            for (path, text) in &files {
                if routed.legacy.iter().any(|v| has_arm(text, v)) {
                    assert!(
                        has_arm(text, routed.sent),
                        "{} handles {:?} but not {}: at api_version {api} the host sends only {} (since {})",
                        path.display(),
                        routed.legacy,
                        routed.sent,
                        routed.sent,
                        routed.since
                    );
                    handled += 1;
                }
            }
        }
        // panels, objsel and grips follow the selection; grips the document.
        assert!(handled >= 4, "the scan found {handled} handlers: has the match style changed?");
    }

    /// A bump past the audited version must come with a new read of the
    /// host's version notes (`ocs_plugin_api` `manifest.rs`, and every
    /// `broadcast_for_api` caller): add what it replaces to [`ROUTED`], handle
    /// it, then raise [`AUDITED_API`].
    #[test]
    fn the_manifest_version_is_the_one_the_notification_streams_were_audited_for() {
        assert_eq!(crate::MANIFEST.api_version.major, manifest_api(), "plugin.toml and the built manifest agree");
        assert!(
            manifest_api() <= AUDITED_API,
            "plugin.toml api_version {} is past the audited {AUDITED_API}: check which notification streams the host now replaces (notif.rs module docs)",
            manifest_api()
        );
    }
}
