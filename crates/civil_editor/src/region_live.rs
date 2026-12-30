// SPDX-License-Identifier: GPL-3.0-or-later
//! The composer's side of the live region link (SPEC F1.7): while a
//! corridor is open it keeps `<project>/.civil-live/corridor-region.json`
//! (see `civil_engine::region_live`) saying which region is selected, so
//! the plugin can outline it in the drawing. Writes are throttled to one
//! per [`MIN_INTERVAL`]; a change held back is written once the interval is
//! over (the window asks for a repaint then). The file is deleted when the
//! corridor is closed and when the writer is dropped, which is when the
//! composer closes.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use civil_engine::region_live::{self, LiveRegion};

/// At most 20 writes a second.
pub const MIN_INTERVAL: Duration = Duration::from_millis(50);

/// The selected region as the drawing shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct RegionState {
    pub corridor: String,
    pub alignment: String,
    pub number: usize,
    pub assembly: String,
    pub start: f64,
    pub end: f64,
    pub left: f64,
    pub right: f64,
    pub color: [u8; 3],
}

#[derive(Default)]
pub struct RegionWriter {
    /// The project the file is in, and what it says now.
    written: Option<(PathBuf, RegionState)>,
    last_write: Option<Instant>,
    /// Files written, for the tests.
    writes: usize,
}

impl RegionWriter {
    /// Say the selected region is now `state` in the project at `dir`
    /// (`None`: no corridor is open). Returns how long to wait before
    /// calling again when a change was held back by the throttle.
    pub fn publish(&mut self, now: Instant, state: Option<(&Path, RegionState)>) -> Option<Duration> {
        let pid = std::process::id();
        let Some((dir, state)) = state else {
            if let Some((dir, _)) = self.written.take() {
                region_live::remove_region(&dir, pid);
            }
            return None;
        };
        if self.written.as_ref().is_some_and(|(d, s)| d == dir && *s == state) {
            return None;
        }
        if let Some(last) = self.last_write {
            let since = now.saturating_duration_since(last);
            if since < MIN_INTERVAL {
                return Some(MIN_INTERVAL - since);
            }
        }
        // Another project's file is not ours to leave behind.
        if let Some((old, _)) = self.written.take().filter(|(d, _)| d != dir) {
            region_live::remove_region(&old, pid);
        }
        let live = LiveRegion {
            corridor: state.corridor.clone(),
            alignment: state.alignment.clone(),
            number: state.number,
            assembly: state.assembly.clone(),
            start: state.start,
            end: state.end,
            left: state.left,
            right: state.right,
            color: state.color,
            pid,
            time_ms: civil_engine::section_live::now_ms(),
        };
        // A failed write (a read-only project) only loses the drawing's
        // outline; the composer works the same.
        if region_live::write_region(dir, &live).is_ok() {
            self.writes += 1;
        }
        self.written = Some((dir.to_path_buf(), state));
        self.last_write = Some(now);
        None
    }

    #[cfg(test)]
    pub fn writes(&self) -> usize {
        self.writes
    }
}

impl Drop for RegionWriter {
    fn drop(&mut self) {
        if let Some((dir, _)) = self.written.take() {
            region_live::remove_region(&dir, std::process::id());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::region_live::{live_region_with, region_path};
    use civil_engine::test_support::TempDir;

    fn at(start: f64) -> RegionState {
        RegionState { corridor: "Road".into(), alignment: "Main".into(), number: 1, assembly: "Basic".into(), start, end: start + 40.0, left: 5.0, right: 5.0, color: [9, 9, 9] }
    }

    #[test]
    fn writes_are_throttled_and_the_last_change_lands() {
        let dir = TempDir::new("region-writer");
        let mut w = RegionWriter::default();
        let t0 = Instant::now();
        assert_eq!(w.publish(t0, Some((dir.path(), at(0.0)))), None);
        assert_eq!(live_region_with(dir.path(), |_| true).unwrap().start, 0.0);
        assert_eq!(w.publish(t0 + Duration::from_millis(10), Some((dir.path(), at(10.0)))), Some(Duration::from_millis(40)));
        assert_eq!(w.writes(), 1);
        assert_eq!(w.publish(t0 + Duration::from_millis(50), Some((dir.path(), at(10.0)))), None);
        let r = live_region_with(dir.path(), |_| true).unwrap();
        assert_eq!((r.start, r.end, r.pid, r.color), (10.0, 50.0, std::process::id(), [9, 9, 9]));
        // Nothing changed: no write.
        assert_eq!(w.publish(t0 + Duration::from_secs(1), Some((dir.path(), at(10.0)))), None);
        assert_eq!(w.writes(), 2);
    }

    #[test]
    fn closing_the_corridor_or_the_composer_removes_the_file() {
        let dir = TempDir::new("region-writer-close");
        let mut w = RegionWriter::default();
        let t0 = Instant::now();
        w.publish(t0, Some((dir.path(), at(0.0))));
        assert!(region_path(dir.path()).exists());
        // No corridor open: gone at once, throttle or not.
        assert_eq!(w.publish(t0 + Duration::from_millis(1), None), None);
        assert!(!region_path(dir.path()).exists());
        w.publish(t0 + Duration::from_secs(1), Some((dir.path(), at(0.0))));
        assert!(region_path(dir.path()).exists());
        drop(w);
        assert!(!region_path(dir.path()).exists());
    }
}
