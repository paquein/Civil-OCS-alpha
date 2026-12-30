// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer simplify pass (`simplify_design` in the Python).

use super::design::{grade, within_tol};
use super::input::*;

/// Index of the ground sample at exactly `station` (the Python's
/// `station_to_idx` dict: the last duplicate wins).
fn station_idx(ground: &[GroundPoint], station: f64) -> Option<usize> {
    ground.iter().rposition(|gp| gp.station == station)
}

/// From each surviving PVI, connects straight to the farthest later PVI
/// whose line still holds `tol`, `max_grade` and the `hard_min_grade`
/// floor against the ground in between, dropping the whole run of
/// unlocked PVIs it skips (longest skip first, so a run of micro-PVIs
/// collapses even when no single removal works). Locked PVIs (start, end,
/// anchors, catch basins) are never dropped, though a skip may end on one.
/// A merged segment under `min_grade` (but above the floor) is kept and
/// warned: fewer PVIs wins. Repeats until nothing changes.
pub fn simplify_design(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams) -> (Vec<Pvi>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut current = pvis.to_vec();

    let mut changed = true;
    while changed {
        changed = false;
        let mut a = 0;
        while a + 1 < current.len() {
            let pa = current[a];
            let mut best_b = a + 1;

            if let Some(i) = station_idx(ground, pa.station) {
                let mut b = a + 2;
                while b < current.len() {
                    if current[b - 1].note.is_locked() {
                        break; // can't skip over a locked PVI
                    }
                    let pb = current[b];
                    let Some(j) = station_idx(ground, pb.station) else { break };
                    if pb.station == pa.station {
                        break;
                    }
                    let g = (pb.elevation - pa.elevation) / (pb.station - pa.station);
                    if g.abs() > params.max_grade + 1e-9 {
                        break;
                    }
                    if g.abs() < params.hard_min_grade - 1e-9 {
                        break; // never merge into a sub-floor grade
                    }
                    if !within_tol(ground, i, j, pa.station, pa.elevation, pb.station, pb.elevation, params.tol) {
                        break;
                    }
                    best_b = b;
                    b += 1;
                }
            }

            if best_b > a + 1 {
                let g = grade(&current[a], &current[best_b]);
                if g.abs() < params.min_grade - 1e-9 {
                    let dropped = &current[a + 1..best_b];
                    let stations: Vec<String> = dropped.iter().map(|p| format!("{:.2}", p.station)).collect();
                    warnings.push(format!(
                        "Simplify: dropped {} PVI(s) at sta {} -- merged segment {:.1}-{:.1} reads {:.2}% grade, \
                         below the {:.2}% target but above the {:.2}% floor. Kept for fewer PVIs.",
                        dropped.len(),
                        stations.join(", "),
                        current[a].station,
                        current[best_b].station,
                        g * 100.0,
                        params.min_grade * 100.0,
                        params.hard_min_grade * 100.0
                    ));
                }
                current.drain(a + 1..best_b);
                changed = true;
            }
            a += 1;
        }
    }
    (current, warnings)
}
