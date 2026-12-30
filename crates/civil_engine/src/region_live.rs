// SPDX-License-Identifier: GPL-3.0-or-later
//! The composer's selected corridor region, shared with the plugin (SPEC
//! F1.7, A12).
//!
//! The composer (`civil-editor --composer`) is its own process. While it
//! has a corridor open it keeps `<project>/.civil-live/corridor-region.json`
//! saying which region is selected: its corridor, baseline, stations, how
//! wide its section is each side, and its colour. The plugin polls that
//! file and outlines the region in the drawing (see the plugin's
//! `region_live_watch`). The file follows the composer's edits as they
//! stand, saved or not, so a typed station moves the outline at once. It is
//! written whole to a temporary name and renamed into place, and deleted
//! when the composer closes or has no corridor open. One left by a composer
//! that died is stale: its `pid` no longer runs, and it is ignored and
//! deleted (as `section_live` does for the Section Viewer's cut line).

use std::path::{Path, PathBuf};

use crate::alignment::{Alignment, Side};
use crate::section_live::{window_alive, LIVE_DIR};

/// The selected region's file in [`LIVE_DIR`].
pub const REGION_FILE: &str = "corridor-region.json";

/// The width each side when the region's section could not be placed.
pub const DEFAULT_HALF_WIDTH: f64 = 10.0;

/// One composer's selected region.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveRegion {
    pub corridor: String,
    /// The baseline alignment's stored name.
    pub alignment: String,
    /// The region's number, from 1.
    pub number: usize,
    pub assembly: String,
    /// Displayed stations.
    pub start: f64,
    pub end: f64,
    /// Metres left and right of the baseline its section reaches.
    pub left: f64,
    pub right: f64,
    /// Its colour ([`crate::region_color`]), as red, green, blue.
    pub color: [u8; 3],
    /// The composer's process; the file is stale once it is gone.
    pub pid: u32,
    /// When it was written, in milliseconds since the epoch.
    pub time_ms: u64,
}

/// `<project>/.civil-live/corridor-region.json`.
pub fn region_path(project_dir: &Path) -> PathBuf {
    project_dir.join(LIVE_DIR).join(REGION_FILE)
}

fn part_path(project_dir: &Path, pid: u32) -> PathBuf {
    project_dir.join(LIVE_DIR).join(format!("corridor-region-{pid}.tmp"))
}

/// Write `region` atomically: whole to a temporary file named after its
/// process, then renamed over the live file.
pub fn write_region(project_dir: &Path, region: &LiveRegion) -> Result<(), String> {
    let dir = project_dir.join(LIVE_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let text = serde_json::to_string(region).map_err(|e| e.to_string())?;
    let part = part_path(project_dir, region.pid);
    std::fs::write(&part, text).and_then(|()| crate::project::replace_file(&part, &region_path(project_dir))).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("Cannot write the live region: {e}")
    })
}

/// Delete the live file if process `pid` wrote it (another composer may
/// have taken it over since), and the live folder if that leaves it empty.
pub fn remove_region(project_dir: &Path, pid: u32) {
    let path = region_path(project_dir);
    if read(&path).is_none_or(|r| r.pid == pid) {
        let _ = std::fs::remove_file(&path);
    }
    let _ = std::fs::remove_file(part_path(project_dir, pid));
    // Only removes an empty folder.
    let _ = std::fs::remove_dir(project_dir.join(LIVE_DIR));
}

fn read(path: &Path) -> Option<LiveRegion> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The live region of the project in `project_dir`, if a composer whose
/// process `alive` says runs wrote it. A file with a dead process is stale
/// and deleted; one that cannot be read is ignored. Costs one failed open
/// when there is no file.
pub fn live_region_with(project_dir: &Path, alive: impl Fn(u32) -> bool) -> Option<LiveRegion> {
    let path = region_path(project_dir);
    if !path.exists() {
        return None;
    }
    match read(&path) {
        Some(r) if alive(r.pid) && [r.start, r.end, r.left, r.right].iter().all(|x| x.is_finite()) => Some(r),
        Some(r) if !alive(r.pid) => {
            let _ = std::fs::remove_file(&path);
            None
        }
        _ => None,
    }
}

/// [`live_region_with`] for windows that still run.
pub fn live_region(project_dir: &Path) -> Option<LiveRegion> {
    live_region_with(project_dir, window_alive)
}

/// The region's stretch in internal stations, held to the alignment: a
/// station typed or rounded a few millimetres past an end (the live file
/// carries displayed stations to the millimetre, the alignment ends where
/// its geometry does) still counts as that end. `None` when the region has
/// no length on the alignment.
fn span(a: &Alignment, start: f64, end: f64) -> Option<(f64, f64)> {
    let (lo, hi) = (a.station_to_internal(start.min(end)), a.station_to_internal(start.max(end)));
    let s0 = a.internal_start();
    let (lo, hi) = (lo.max(s0), hi.min(s0 + a.length));
    ((hi - lo).is_finite() && hi - lo >= 1e-6).then_some((lo, hi))
}

/// The closed ring through `knots` (internal station, metres left, metres
/// right; in station order): up the left edge and back down the right.
fn ring(a: &Alignment, knots: &[(f64, f64, f64)]) -> Option<Vec<[f64; 2]>> {
    let (mut l, mut r) = (Vec::with_capacity(knots.len()), Vec::with_capacity(knots.len()));
    for &(s, left, right) in knots {
        let (on, to_left) = [0.0, 1e-7, -1e-7].iter().find_map(|d| a.orthogonal_at_station(a.internal_to_station(s + d), Side::Left).ok())?;
        l.push([on.e + to_left.e * left, on.n + to_left.n * left]);
        r.push([on.e - to_left.e * right, on.n - to_left.n * right]);
    }
    r.reverse();
    l.extend(r);
    (l.len() >= 4 && l.iter().flatten().all(|v| v.is_finite())).then_some(l)
}

/// `knots` with points put in between so that none are more than `step`
/// apart along the alignment (a curve is followed closely), the widths
/// running straight from one knot to the next.
fn densify(knots: &[(f64, f64, f64)], step: f64) -> Vec<(f64, f64, f64)> {
    let mut out = Vec::with_capacity(knots.len() * 2);
    for w in knots.windows(2) {
        let (p, q) = (w[0], w[1]);
        out.push(p);
        let n = ((q.0 - p.0) / step).ceil() as usize;
        for k in 1..n {
            let t = k as f64 / n as f64;
            out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t, p.2 + (q.2 - p.2) * t));
        }
    }
    out.extend(knots.last());
    out
}

/// A region's footprint in plan (A12) at one width: the corridor's edge
/// `left` metres left of the baseline from `start` to `end`, then the
/// right edge back, as one closed ring of (easting, northing). `None` when
/// the stations are not on the alignment or the region has no length.
pub fn outline(a: &Alignment, start: f64, end: f64, left: f64, right: f64) -> Option<Vec<[f64; 2]>> {
    let (lo, hi) = span(a, start, end)?;
    // A point every 2 m or so follows a curve closely; never more than 400 a side.
    ring(a, &densify(&[(lo, left, right), (hi, left, right)], ((hi - lo) / 400.0).max(2.0)))
}

/// How far a built corridor section reaches: its internal station, and the
/// metres left and right of the baseline of its outermost points (daylight
/// and targets included).
pub type Reach = (f64, f64, f64);

/// A region's footprint in plan as the corridor is built: its outermost
/// points station by station from `start` to `end` (displayed stations),
/// from `reach` (in station order; two sections at one station where
/// regions meet). Where an end falls between two sections the width runs
/// straight between them. `None` as [`outline`], or with no section to
/// read a width from.
pub fn outline_built(a: &Alignment, start: f64, end: f64, reach: &[Reach]) -> Option<Vec<[f64; 2]>> {
    const EPS: f64 = 1e-6;
    let (lo, hi) = span(a, start, end)?;
    // The width at an end: the section there (of two, the one on this
    // region's side), else between its neighbours, else the nearest.
    let at = |s: f64, inner_last: bool| -> Option<(f64, f64)> {
        let mut same = reach.iter().filter(|r| (r.0 - s).abs() < EPS);
        if let Some(r) = if inner_last { same.last() } else { same.next() } {
            return Some((r.1, r.2));
        }
        let before = reach.iter().rev().find(|r| r.0 < s);
        let after = reach.iter().find(|r| r.0 > s);
        match (before, after) {
            (Some(b), Some(n)) => {
                let t = (s - b.0) / (n.0 - b.0);
                Some((b.1 + (n.1 - b.1) * t, b.2 + (n.2 - b.2) * t))
            }
            (Some(x), None) | (None, Some(x)) => Some((x.1, x.2)),
            (None, None) => None,
        }
    };
    let (first, last) = (at(lo, true)?, at(hi, false)?);
    let mut knots = vec![(lo, first.0, first.1)];
    knots.extend(reach.iter().filter(|r| r.0 > lo + EPS && r.0 < hi - EPS).copied());
    knots.push((hi, last.0, last.1));
    if !knots.iter().all(|k| k.0.is_finite() && k.1.is_finite() && k.2.is_finite()) {
        return None;
    }
    ring(a, &densify(&knots, ((hi - lo) / 400.0).max(2.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::AlignmentData;
    use crate::test_support::TempDir;
    use crate::Point;

    fn region(pid: u32, start: f64) -> LiveRegion {
        LiveRegion { corridor: "Road".into(), alignment: "Main".into(), number: 2, assembly: "Basic".into(), start, end: start + 50.0, left: 5.0, right: 7.0, color: [1, 2, 3], pid, time_ms: 1 }
    }

    #[test]
    fn a_written_region_reads_back_and_a_dead_composer_s_is_deleted() {
        let dir = TempDir::new("live-region");
        write_region(dir.path(), &region(7, 100.0)).unwrap();
        assert_eq!(live_region_with(dir.path(), |_| true), Some(region(7, 100.0)));
        let names: Vec<_> = std::fs::read_dir(dir.path().join(LIVE_DIR)).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from(REGION_FILE)], "no temporary file left");
        assert_eq!(live_region_with(dir.path(), |pid| pid != 7), None);
        assert!(!region_path(dir.path()).exists());
    }

    #[test]
    fn removal_takes_only_the_composer_s_own_file_and_leaves_the_cut_line() {
        let dir = TempDir::new("live-region-remove");
        write_region(dir.path(), &region(8, 0.0)).unwrap();
        remove_region(dir.path(), 7);
        assert!(region_path(dir.path()).exists(), "another composer's file stays");
        // The Section Viewer's file shares the folder.
        let cut = crate::section_live::SectionCut { alignment: "Main".into(), station: 1.0, left: 1.0, right: 1.0, pid: 9, time_ms: 0 };
        crate::section_live::write_cut(dir.path(), &cut).unwrap();
        remove_region(dir.path(), 8);
        assert!(!region_path(dir.path()).exists());
        assert!(crate::section_live::cut_path(dir.path()).exists());
        std::fs::write(region_path(dir.path()), "{not json").unwrap();
        assert_eq!(live_region_with(dir.path(), |_| true), None, "a damaged file is no region");
    }

    #[test]
    fn the_outline_runs_up_the_left_edge_and_back_down_the_right() {
        // North from (N 0, E 0) for 200 m: left is west.
        let coord_geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap();
        let a = Alignment::new(&AlignmentData { name: Some("Main".into()), coord_geom, ..Default::default() }).unwrap();
        let ring = outline(&a, 40.0, 60.0, 5.0, 7.0).unwrap();
        assert_eq!(ring.len(), 22);
        let near = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6;
        assert!(near(ring[0], [-5.0, 40.0]) && near(ring[10], [-5.0, 60.0]), "{ring:?}");
        assert!(near(ring[11], [7.0, 60.0]) && near(ring[21], [7.0, 40.0]), "{ring:?}");
        // Given backwards it is the same stretch; with no length there is none.
        assert_eq!(outline(&a, 60.0, 40.0, 5.0, 7.0).unwrap().len(), 22);
        assert!(outline(&a, 40.0, 40.0, 5.0, 7.0).is_none());
    }

    /// The user's case: an alignment that starts at a high station, a live
    /// file whose stations are rounded a few millimetres past its ends, and
    /// a corridor a target widens.
    #[test]
    fn the_built_outline_follows_the_sections_and_rounded_ends_still_place() {
        let coord_geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(318.8134, 0.0), None)]).unwrap();
        let a = Alignment::new(&AlignmentData { name: Some("L101".into()), sta_start: Some(100_990.0071), coord_geom, ..Default::default() }).unwrap();
        // Rounded to the millimetre below the start and to the centimetre
        // past the end: both still on the alignment.
        let ring = outline(&a, 100_990.007, 101_308.83, 0.5, 3.75).unwrap();
        assert!((ring[0][0] + 0.5).abs() < 1e-9 && ring[0][1].abs() < 1e-6, "{:?}", ring[0]);
        let top = ring[ring.len() / 2 - 1];
        assert!((top[1] - 318.8134).abs() < 1e-6, "{top:?}");
        assert!(outline(&a, 99_000.0, 99_100.0, 1.0, 1.0).is_none(), "wholly off the alignment");

        // Sections every 10 m: 4 m left throughout, the right edge on a
        // target running out from 4 m to 10 m.
        let reach: Vec<Reach> = (0..=31).map(|k| (100_990.0071 + 10.0 * f64::from(k), 4.0, 4.0 + 6.0 * f64::from(k) / 31.0)).collect();
        let ring = outline_built(&a, 101_280.0, 101_308.82, &reach).unwrap();
        let half = ring.len() / 2;
        // North-running: left is west. The start falls between two sections.
        assert!(ring[..half].iter().all(|p| (p[0] + 4.0).abs() < 1e-9));
        let right_at_start = ring[ring.len() - 1];
        let want = 4.0 + 6.0 * (289.9929 / 310.0);
        assert!((right_at_start[0] - want).abs() < 1e-6 && (right_at_start[1] - 289.9929).abs() < 1e-6, "{right_at_start:?} {want}");
        assert!(ring[half][0] > 9.9, "the far end is the targeted width, not a preview's: {:?}", ring[half]);
        // Two sections at one station (regions meeting): each side its own.
        let meet = [(100_990.0071, 2.0, 2.0), (101_090.0071, 2.0, 2.0), (101_090.0071, 6.0, 6.0), (101_190.0071, 6.0, 6.0)];
        let first = outline_built(&a, 100_990.007, 101_090.0071, &meet).unwrap();
        assert!(first.iter().all(|p| (p[0].abs() - 2.0).abs() < 1e-9));
        let second = outline_built(&a, 101_090.0071, 101_190.0071, &meet).unwrap();
        assert!(second.iter().all(|p| (p[0].abs() - 6.0).abs() < 1e-9));
        assert!(outline_built(&a, 100_990.007, 101_090.0, &[]).is_none(), "no section, no width");
    }
}
