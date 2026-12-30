// SPDX-License-Identifier: GPL-3.0-or-later
//! The Sections window's side of the live cut line: it keeps
//! `<project>/.civil-live/section-cut.json` (see
//! `civil_engine::section_live`) saying where its cut line is, so the plugin
//! can show the same line in the drawing. Writes are throttled to one per
//! [`MIN_INTERVAL`]; a change held back is written once the interval is
//! over (the window asks for a repaint then). The file is deleted when the
//! writer is dropped, which is when the window closes.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use civil_engine::section_live::{self, SectionCut};

/// At most 20 writes a second.
pub const MIN_INTERVAL: Duration = Duration::from_millis(50);

/// Where the window's cut line is: alignment, station, left and right width.
#[derive(Debug, Clone, PartialEq)]
pub struct CutState {
    pub alignment: String,
    pub station: f64,
    pub left: f64,
    pub right: f64,
}

pub struct CutWriter {
    project_dir: PathBuf,
    pid: u32,
    /// What the file says now (`None`: there is no file of ours).
    written: Option<CutState>,
    last_write: Option<Instant>,
    /// Files written, for the tests.
    writes: usize,
}

impl CutWriter {
    pub fn new(project_dir: PathBuf) -> Self {
        Self { project_dir, pid: std::process::id(), written: None, last_write: None, writes: 0 }
    }

    /// Say the cut line is now `state` (`None`: there is none, as when no
    /// alignment loaded). Returns how long to wait before calling again when
    /// a change was held back by the throttle.
    pub fn publish(&mut self, now: Instant, state: Option<CutState>) -> Option<Duration> {
        if state == self.written {
            return None;
        }
        let Some(state) = state else {
            section_live::remove_cut(&self.project_dir, self.pid);
            self.written = None;
            return None;
        };
        if let Some(last) = self.last_write {
            let since = now.saturating_duration_since(last);
            if since < MIN_INTERVAL {
                return Some(MIN_INTERVAL - since);
            }
        }
        let cut = SectionCut {
            alignment: state.alignment.clone(),
            station: state.station,
            left: state.left,
            right: state.right,
            pid: self.pid,
            time_ms: section_live::now_ms(),
        };
        // A failed write (a read-only project) only loses the drawing's
        // line; the window works the same.
        if section_live::write_cut(&self.project_dir, &cut).is_ok() {
            self.writes += 1;
        }
        self.written = Some(state);
        self.last_write = Some(now);
        None
    }

    #[cfg(test)]
    pub fn writes(&self) -> usize {
        self.writes
    }
}

impl Drop for CutWriter {
    fn drop(&mut self) {
        if self.written.is_some() {
            section_live::remove_cut(&self.project_dir, self.pid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::section_live::{cut_path, live_cut_with};
    use civil_engine::test_support::TempDir;

    fn at(station: f64) -> Option<CutState> {
        Some(CutState { alignment: "Main".into(), station, left: 10.0, right: 15.0 })
    }

    #[test]
    fn writes_are_throttled_and_the_last_change_lands() {
        let dir = TempDir::new("cut-writer");
        let mut w = CutWriter::new(dir.path().to_path_buf());
        let t0 = Instant::now();
        assert_eq!(w.publish(t0, at(100.0)), None);
        assert_eq!(live_cut_with(dir.path(), |_| true).unwrap().station, 100.0);
        // A drag within the interval is held back and says how long to wait.
        let wait = w.publish(t0 + Duration::from_millis(10), at(101.0)).expect("held back");
        assert_eq!(wait, Duration::from_millis(40));
        assert_eq!(w.publish(t0 + Duration::from_millis(30), at(102.0)), Some(Duration::from_millis(20)));
        assert_eq!(w.writes(), 1);
        assert_eq!(live_cut_with(dir.path(), |_| true).unwrap().station, 100.0);
        // Once the interval is over the newest station is written.
        assert_eq!(w.publish(t0 + Duration::from_millis(50), at(102.0)), None);
        let cut = live_cut_with(dir.path(), |_| true).unwrap();
        assert_eq!((cut.station, cut.left, cut.right, cut.pid), (102.0, 10.0, 15.0, std::process::id()));
        // Nothing changed: no write.
        assert_eq!(w.publish(t0 + Duration::from_millis(500), at(102.0)), None);
        assert_eq!(w.writes(), 2);
        // 20 a second at most, over a long drag.
        let mut t = t0 + Duration::from_millis(500);
        for k in 0..200 {
            t += Duration::from_millis(5);
            w.publish(t, at(200.0 + f64::from(k)));
        }
        assert!(w.writes() <= 2 + 21, "{} writes in one second", w.writes());
    }

    #[test]
    fn a_width_change_is_written_too() {
        let dir = TempDir::new("cut-writer-width");
        let mut w = CutWriter::new(dir.path().to_path_buf());
        let t0 = Instant::now();
        w.publish(t0, at(100.0));
        w.publish(t0 + MIN_INTERVAL, Some(CutState { alignment: "Main".into(), station: 100.0, left: 3.0, right: 15.0 }));
        assert_eq!(live_cut_with(dir.path(), |_| true).unwrap().left, 3.0);
    }

    #[test]
    fn closing_the_window_removes_the_file() {
        let dir = TempDir::new("cut-writer-close");
        let mut w = CutWriter::new(dir.path().to_path_buf());
        w.publish(Instant::now(), at(100.0));
        assert!(cut_path(dir.path()).exists());
        drop(w);
        assert!(!cut_path(dir.path()).exists());
    }

    #[test]
    fn no_alignment_removes_the_file() {
        let dir = TempDir::new("cut-writer-none");
        let mut w = CutWriter::new(dir.path().to_path_buf());
        let t0 = Instant::now();
        w.publish(t0, at(100.0));
        assert_eq!(w.publish(t0 + Duration::from_millis(1), None), None);
        assert!(!cut_path(dir.path()).exists());
    }
}
