// SPDX-License-Identifier: GPL-3.0-or-later
//! The Sections window's live cut line, shared with the plugin.
//!
//! The Sections window (`civil-editor --sections`) is its own process. While
//! it is open it keeps `<project>/.civil-live/section-cut.json` saying which
//! alignment it cuts, at which station and how wide; the plugin polls that
//! file and shows the same cut line in the drawing (see the plugin's
//! `section_cut_watch`). The file is written whole to a temporary name and
//! renamed into place, so a reader never sees half of it, and deleted when
//! the window closes. One left by a window that died is stale: its `pid` no
//! longer runs, and it is ignored and deleted.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder in a project that holds files only live programs use.
pub const LIVE_DIR: &str = ".civil-live";
/// The cut line's file in [`LIVE_DIR`].
pub const CUT_FILE: &str = "section-cut.json";

/// One Sections window's cut line.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SectionCut {
    /// The alignment's stored name.
    pub alignment: String,
    /// The displayed station.
    pub station: f64,
    /// Metres left of the alignment.
    pub left: f64,
    /// Metres right of the alignment.
    pub right: f64,
    /// The window's process; the file is stale once it is gone.
    pub pid: u32,
    /// When it was written, in milliseconds since the epoch.
    pub time_ms: u64,
}

/// `<project>/.civil-live/section-cut.json`.
pub fn cut_path(project_dir: &Path) -> PathBuf {
    project_dir.join(LIVE_DIR).join(CUT_FILE)
}

/// Milliseconds since the epoch, for [`SectionCut::time_ms`].
pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Write `cut` atomically: whole to a temporary file named after its
/// process, then renamed over the live file.
pub fn write_cut(project_dir: &Path, cut: &SectionCut) -> Result<(), String> {
    let dir = project_dir.join(LIVE_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let text = serde_json::to_string(cut).map_err(|e| e.to_string())?;
    let part = dir.join(format!("section-cut-{}.tmp", cut.pid));
    std::fs::write(&part, text)
        .and_then(|()| crate::project::replace_file(&part, &cut_path(project_dir)))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Cannot write the live cut line: {e}")
        })
}

/// Delete the live file if process `pid` wrote it (another window may have
/// taken it over since), and the live folder if that leaves it empty.
pub fn remove_cut(project_dir: &Path, pid: u32) {
    let path = cut_path(project_dir);
    let mine = read_cut(&path).is_none_or(|c| c.pid == pid);
    if mine {
        let _ = std::fs::remove_file(&path);
    }
    let _ = std::fs::remove_file(project_dir.join(LIVE_DIR).join(format!("section-cut-{pid}.tmp")));
    // Only removes an empty folder.
    let _ = std::fs::remove_dir(project_dir.join(LIVE_DIR));
}

fn read_cut(path: &Path) -> Option<SectionCut> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// The live cut line of the project in `project_dir`, if a window whose
/// process `alive` says runs wrote it. A file with a dead process, or one
/// that cannot be read, is stale and deleted. Costs one failed open when
/// there is no file.
pub fn live_cut_with(project_dir: &Path, alive: impl Fn(u32) -> bool) -> Option<SectionCut> {
    let path = cut_path(project_dir);
    if !path.exists() {
        return None;
    }
    match read_cut(&path) {
        Some(c) if alive(c.pid) && [c.station, c.left, c.right].iter().all(|x| x.is_finite()) => Some(c),
        Some(c) if !alive(c.pid) => {
            let _ = std::fs::remove_file(&path);
            None
        }
        // Unreadable: a write from a program that does not rename, or a
        // damaged file. Ignored, not deleted, in case it is being replaced.
        _ => None,
    }
}

/// [`live_cut_with`] using [`window_alive`].
pub fn live_cut(project_dir: &Path) -> Option<SectionCut> {
    live_cut_with(project_dir, window_alive)
}

/// Whether process `pid` still runs. A window that crashed stays a zombie
/// until the program that started it reaps it (the plugin starts it
/// detached and never does), so on Linux a zombie counts as gone; elsewhere
/// [`crate::composer_import::process_alive`] decides.
pub fn window_alive(pid: u32) -> bool {
    if !cfg!(target_os = "linux") {
        return crate::composer_import::process_alive(pid);
    }
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    // `pid (name) S ...`: the state follows the last ')'.
    let state = stat.rsplit_once(')').and_then(|(_, rest)| rest.trim_start().chars().next());
    !matches!(state, Some('Z' | 'X') | None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn cut(pid: u32, station: f64) -> SectionCut {
        SectionCut { alignment: "Main".into(), station, left: 10.0, right: 12.0, pid, time_ms: 1 }
    }

    #[test]
    fn a_written_cut_reads_back_and_leaves_no_temporary_file() {
        let dir = TempDir::new("live-cut");
        write_cut(dir.path(), &cut(7, 1234.5)).unwrap();
        assert_eq!(live_cut_with(dir.path(), |_| true), Some(cut(7, 1234.5)));
        let names: Vec<_> = std::fs::read_dir(dir.path().join(LIVE_DIR)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from(CUT_FILE)]);
        // A second write replaces it.
        write_cut(dir.path(), &cut(7, 1300.0)).unwrap();
        assert_eq!(live_cut_with(dir.path(), |_| true).unwrap().station, 1300.0);
    }

    #[test]
    fn a_dead_window_s_cut_is_ignored_and_deleted() {
        let dir = TempDir::new("live-cut-dead");
        write_cut(dir.path(), &cut(7, 10.0)).unwrap();
        assert_eq!(live_cut_with(dir.path(), |pid| pid != 7), None);
        assert!(!cut_path(dir.path()).exists());
    }

    #[test]
    fn removal_takes_only_the_window_s_own_file() {
        let dir = TempDir::new("live-cut-remove");
        write_cut(dir.path(), &cut(8, 10.0)).unwrap();
        remove_cut(dir.path(), 7);
        assert!(cut_path(dir.path()).exists(), "another window's file stays");
        remove_cut(dir.path(), 8);
        assert!(!cut_path(dir.path()).exists());
        assert!(!dir.path().join(LIVE_DIR).exists(), "the empty folder goes too");
        assert_eq!(live_cut(dir.path()), None, "no file, no cut");
    }

    #[test]
    fn this_process_is_alive_and_a_reaped_or_zombie_child_is_not() {
        assert!(window_alive(std::process::id()));
        if cfg!(target_os = "linux") {
            let mut child = std::process::Command::new("true").spawn().unwrap();
            let pid = child.id();
            // Not reaped yet: a zombie once it exits.
            let start = std::time::Instant::now();
            while window_alive(pid) && start.elapsed() < std::time::Duration::from_secs(5) {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(!window_alive(pid), "an exited, unreaped child is a zombie: gone");
            child.wait().unwrap();
            assert!(!window_alive(pid), "a reaped one is gone");
        }
    }

    #[test]
    fn a_damaged_file_is_no_cut() {
        let dir = TempDir::new("live-cut-bad");
        std::fs::create_dir_all(dir.path().join(LIVE_DIR)).unwrap();
        std::fs::write(cut_path(dir.path()), "{not json").unwrap();
        assert_eq!(live_cut_with(dir.path(), |_| true), None);
    }
}
