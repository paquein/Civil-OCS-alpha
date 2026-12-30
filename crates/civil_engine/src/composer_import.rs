// SPDX-License-Identifier: GPL-3.0-only
//! The hand-off between the composer window and the plugin for "Import from
//! drawing" (Item 30, spike `docs/composer-import-spike.md`).
//!
//! The composer cannot start the plugin's pick (the host does not run plugin
//! commands from a scripted call), so it leaves a *request* file and waits.
//! The user runs `RD_COMPOSERPLINES` in OCS; when a live request exists the
//! command writes the picked lines to a *reply* file named after the
//! request's token, instead of opening a new composer. The composer finds
//! its reply, adds the lines to the open piece and deletes both files.
//!
//! Files live in one folder, [`import_dir`], so both programs find them with
//! no setting: `request-<pid>.json` (one per composer process) and
//! `reply-<token>.json` (the `--lines` file layout). A request whose process
//! has died is stale: it is ignored and deleted.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::view::{read_drawing_lines, PlanLine};

/// One composer's wait for lines.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Request {
    /// The composer process; the request is stale once it is gone.
    pub pid: u32,
    /// Names the reply file; unique per request.
    pub token: String,
    /// The open piece's name, for the panel notice.
    pub piece: String,
    /// When it was made (nanoseconds since the epoch): the newest live
    /// request is the one a reply goes to.
    pub started: u128,
}

/// `<config>/OpenCADStudio/civil-import/`, beside the composer's library
/// folder. `$XDG_CONFIG_HOME` wins over `$HOME`, as for the library.
pub fn import_dir() -> PathBuf {
    dir_in(std::env::var_os("XDG_CONFIG_HOME").as_deref(), std::env::var_os("HOME").as_deref())
}

/// [`import_dir`] from the two variables, for tests.
pub fn dir_in(config_home: Option<&std::ffi::OsStr>, home: Option<&std::ffi::OsStr>) -> PathBuf {
    let base = config_home
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::paths::config_fallback(home));
    base.join("OpenCADStudio").join("civil-import")
}

/// Whether a process is still running. Linux checks `/proc`; elsewhere a
/// request is assumed live (the composer deletes its own on exit).
pub fn process_alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(pid.to_string()).exists()
    } else {
        true
    }
}

fn request_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("request-{pid}.json"))
}

/// Where the reply for `token` is written.
pub fn reply_path(dir: &Path, token: &str) -> PathBuf {
    dir.join(format!("reply-{token}.json"))
}

/// Make a request for this process (replacing any it had) and return it.
pub fn write_request(dir: &Path, pid: u32, piece: &str) -> Result<Request, String> {
    let started = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let request = Request { pid, token: format!("{pid}-{started}"), piece: piece.to_owned(), started };
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make {}: {e}", dir.display()))?;
    let text = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    let path = request_path(dir, pid);
    let part = dir.join(format!("request-{pid}.tmp"));
    std::fs::write(&part, text)
        .and_then(|()| crate::project::replace_file(&part, &path))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(request)
}

/// Delete this process's request (Cancel, a closed piece, exit) and any
/// reply left for `token`.
pub fn clear(dir: &Path, request: &Request) {
    let _ = std::fs::remove_file(request_path(dir, request.pid));
    let _ = std::fs::remove_file(reply_path(dir, &request.token));
}

/// The newest request whose process is alive, with `alive` deciding. Stale
/// ones (dead process, unreadable file) are deleted as they are found.
pub fn live_request_with(dir: &Path, alive: impl Fn(u32) -> bool) -> Option<Request> {
    let mut best: Option<Request> = None;
    // Sorted, so two requests started in the same instant tie the same way.
    for path in crate::names::sorted_paths(dir) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(name.starts_with("request-") && name.ends_with(".json")) {
            continue;
        }
        let request = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Request>(&t).ok());
        match request {
            Some(r) if alive(r.pid) => {
                if best.as_ref().is_none_or(|b| r.started > b.started) {
                    best = Some(r);
                }
            }
            _ => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    best
}

/// [`live_request_with`] using [`process_alive`].
pub fn live_request(dir: &Path) -> Option<Request> {
    live_request_with(dir, process_alive)
}

/// Answer a request: write `lines` where the composer looks. Written whole
/// and renamed into place, so the composer never reads half a file.
pub fn write_reply(dir: &Path, request: &Request, lines: &[PlanLine]) -> Result<(), String> {
    #[derive(serde::Serialize)]
    struct File<'a> {
        lines: &'a [PlanLine],
    }
    let text = crate::finite::json(&File { lines }, false, &format!("the composer reply for {}", request.token))?;
    let path = reply_path(dir, &request.token);
    let part = dir.join(format!("reply-{}.tmp", request.token));
    std::fs::write(&part, text)
        .and_then(|()| crate::project::replace_file(&part, &path))
        .map_err(|e| format!("Cannot write the reply {}: {e}", path.display()))
}

/// The reply to `request`, if it has come, deleting the file. `Some(Err)`
/// is a reply that could not be read (also deleted).
pub fn take_reply(dir: &Path, request: &Request) -> Option<Result<Vec<PlanLine>, String>> {
    let path = reply_path(dir, &request.token);
    if !path.exists() {
        return None;
    }
    let lines = read_drawing_lines(&path);
    let _ = std::fs::remove_file(&path);
    Some(lines)
}

/// "Run this in OCS" (hunt of 2026-11-30, pattern 3: a job that needed a
/// second button pressed in OCS to finish). An editor window leaves a
/// one-shot *run* file naming a Civil command line; the plugin's worker
/// takes it and starts that command on the active drawing, so the user
/// only switches to OCS. One file per request, `run-<pid>-<nanos>.json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Run {
    pid: u32,
    line: String,
}

/// Whether `line` is one a window may ask OCS to run: a single Civil
/// command line (`RD_…`), nothing else.
pub fn runnable(line: &str) -> bool {
    let line = line.trim();
    line.starts_with("RD_") && !line.contains(['\n', '\r', ';']) && line.len() < 400
}

/// Ask OCS to run `line` (see [`Run`]). Refused when it is no Civil
/// command line.
pub fn write_run(dir: &Path, pid: u32, line: &str) -> Result<PathBuf, String> {
    if !runnable(line) {
        return Err(format!("'{line}' is not a Civil command line."));
    }
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make {}: {e}", dir.display()))?;
    let text = serde_json::to_string(&Run { pid, line: line.trim().to_owned() }).map_err(|e| e.to_string())?;
    let path = dir.join(format!("run-{pid}-{at}.json"));
    let part = dir.join(format!("run-{pid}-{at}.tmp"));
    std::fs::write(&part, text)
        .and_then(|()| crate::project::replace_file(&part, &path))
        .map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// How long a run request waits for OCS (review B). One left longer (OCS
/// not running, or with no drawing open) is dropped, never run late: a
/// command must not start by itself long after its button was pressed.
pub const RUN_TTL: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether the run file `name` (`run-<pid>-<nanos>.json`) was written
/// within [`RUN_TTL`] of `now` (nanoseconds since the epoch).
fn run_fresh(name: &str, now: u128) -> bool {
    let at = name.strip_suffix(".json").and_then(|n| n.rsplit('-').next()).and_then(|n| n.parse::<u128>().ok());
    at.is_some_and(|at| now.saturating_sub(at) <= RUN_TTL.as_nanos())
}

/// The command lines waiting to be run, oldest first, each taken once (its
/// file is deleted). One from a process that is gone, one that is no Civil
/// command line and one older than [`RUN_TTL`] are deleted and left out.
pub fn take_runs_with(dir: &Path, alive: impl Fn(u32) -> bool) -> Vec<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut out = Vec::new();
    for path in crate::names::sorted_paths(dir) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(name.starts_with("run-") && name.ends_with(".json")) {
            continue;
        }
        let run = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Run>(&t).ok());
        let _ = std::fs::remove_file(&path);
        if let Some(run) = run.filter(|r| alive(r.pid) && runnable(&r.line) && run_fresh(&name, now)) {
            out.push(run.line);
        }
    }
    out
}

/// [`take_runs_with`] using [`process_alive`].
pub fn take_runs(dir: &Path) -> Vec<String> {
    take_runs_with(dir, process_alive)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Point;

    fn line() -> PlanLine {
        PlanLine { points: vec![Point::new(0.0, 0.0), Point::new(1.0, 2.0)], closed: false, layer: None }
    }

    #[test]
    fn the_folder_follows_xdg_config_home_then_home() {
        assert_eq!(
            dir_in(Some("/x".as_ref()), Some("/h".as_ref())),
            PathBuf::from("/x/OpenCADStudio/civil-import")
        );
        assert_eq!(dir_in(None, Some("/h".as_ref())), PathBuf::from("/h/.config/OpenCADStudio/civil-import"));
    }

    #[test]
    fn a_reply_reaches_the_request_that_asked_and_is_taken_once() {
        let dir = crate::test_support::TempDir::new("composer-import");
        let request = write_request(dir.path(), 4242, "Lane").unwrap();
        assert_eq!(live_request_with(dir.path(), |_| true), Some(request.clone()));
        assert!(take_reply(dir.path(), &request).is_none());
        write_reply(dir.path(), &request, &[line()]).unwrap();
        let got = take_reply(dir.path(), &request).unwrap().unwrap();
        assert_eq!(got, vec![line()]);
        assert!(take_reply(dir.path(), &request).is_none());
    }

    #[test]
    fn a_stale_request_is_ignored_and_deleted() {
        let dir = crate::test_support::TempDir::new("composer-import");
        let request = write_request(dir.path(), 4243, "Lane").unwrap();
        assert_eq!(live_request_with(dir.path(), |_| false), None);
        assert!(!request_path(dir.path(), request.pid).exists());
    }

    #[test]
    fn the_newest_live_request_wins() {
        let dir = crate::test_support::TempDir::new("composer-import");
        let _old = write_request(dir.path(), 10, "A").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let new = write_request(dir.path(), 11, "B").unwrap();
        assert_eq!(live_request_with(dir.path(), |_| true), Some(new));
    }

    #[test]
    fn requests_started_together_tie_the_same_way_every_time() {
        let dir = crate::test_support::TempDir::new("composer-import");
        for pid in (0..30u32).map(|i| 100 + (i * 7) % 30) {
            let r = Request { pid, token: format!("t{pid}"), piece: "A".into(), started: 5 };
            std::fs::write(request_path(dir.path(), pid), serde_json::to_string(&r).unwrap()).unwrap();
        }
        // The first file name in sorted order wins a tie.
        assert_eq!(live_request_with(dir.path(), |_| true).unwrap().pid, 100);
    }

    #[test]
    fn clearing_removes_the_request_and_a_late_reply() {
        let dir = crate::test_support::TempDir::new("composer-import");
        let request = write_request(dir.path(), 12, "A").unwrap();
        write_reply(dir.path(), &request, &[line()]).unwrap();
        clear(dir.path(), &request);
        assert_eq!(live_request_with(dir.path(), |_| true), None);
        assert!(take_reply(dir.path(), &request).is_none());
    }

    #[test]
    fn a_missing_folder_has_no_request_and_a_bad_file_is_stale() {
        assert_eq!(live_request_with(Path::new("/nonexistent-civil-import"), |_| true), None);
        let dir = crate::test_support::TempDir::new("composer-import");
        std::fs::write(dir.path().join("request-9.json"), "not json").unwrap();
        assert_eq!(live_request_with(dir.path(), |_| true), None);
        assert!(!dir.path().join("request-9.json").exists());
    }

    /// A run request is taken once, in order; one that is no Civil command
    /// line, or from a process that is gone, is never run.
    #[test]
    fn a_run_request_is_taken_once_and_only_a_civil_command() {
        let dir = crate::test_support::TempDir::new("composer-run");
        assert!(take_runs_with(dir.path(), |_| true).is_empty());
        write_run(dir.path(), 7, " RD_ASSEMBLYINSERT Basic Road ").unwrap();
        assert!(write_run(dir.path(), 7, "ERASE ALL").is_err(), "only Civil commands");
        assert!(write_run(dir.path(), 7, "RD_A\nERASE").is_err(), "one line");
        assert_eq!(take_runs_with(dir.path(), |_| true), ["RD_ASSEMBLYINSERT Basic Road"]);
        assert!(take_runs_with(dir.path(), |_| true).is_empty(), "taken once");
        // A file written by hand with another command is dropped.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::fs::write(dir.path().join(format!("run-7-{now}.json")), r#"{"pid":7,"line":"QUIT"}"#).unwrap();
        // One that waited too long (OCS was not there) is never run late.
        let old = now - RUN_TTL.as_nanos() - 1_000_000_000;
        std::fs::write(dir.path().join(format!("run-7-{old}.json")), r#"{"pid":7,"line":"RD_IMAGERY"}"#).unwrap();
        assert!(take_runs_with(dir.path(), |_| true).is_empty(), "a stale request is dropped");
        write_run(dir.path(), 9, "RD_IMAGERY").unwrap();
        assert!(take_runs_with(dir.path(), |pid| pid != 9).is_empty(), "a dead window's request is not run");
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none(), "nothing is left behind");
        // A wait for lines is not a run, and stays.
        let request = write_request(dir.path(), 4242, "Lane").unwrap();
        assert!(take_runs_with(dir.path(), |_| true).is_empty());
        assert_eq!(live_request_with(dir.path(), |_| true), Some(request));
    }
}
