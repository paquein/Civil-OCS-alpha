// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer catch basin tuning (`tune_catch_basins` and
//! `_side_options` in the Python): makes every catch basin a proper low
//! point by trying whole riser rings and reshaping the PVI on each side.

use super::design::{grade, ground_interp, seg_dev};
use super::input::*;

/// How one side of a catch basin sag is reshaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SideMode {
    /// Leave the neighbour PVI as is.
    Keep,
    /// Slide the neighbour along its far-side design line (the PVI that
    /// replaces it is carried with the option).
    Move,
    /// Remove the neighbour; the far PVI runs straight into the CB.
    Drop,
}

impl SideMode {
    fn as_str(self) -> &'static str {
        match self {
            SideMode::Keep => "keep",
            SideMode::Move => "move",
            SideMode::Drop => "drop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

/// A scored option: (cost, mode, replacement PVI for `Move`).
type SideOption = (f64, SideMode, Option<Pvi>);

/// Python's `max(a, b)`: `b` only if it is strictly greater.
fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's `round(x, 4)` as a dedupe key (exact decimal rounding, like
/// the Python; −0.0 and 0.0 compare equal as there).
pub(crate) fn round4(x: f64) -> f64 {
    format!("{x:.4}").parse().unwrap_or(x)
}

/// First option with the lowest cost (Python's `min(..., key=cost)`).
fn cheapest(opts: &[SideOption]) -> SideOption {
    let mut best = opts[0];
    for o in &opts[1..] {
        if o.0 < best.0 {
            best = *o;
        }
    }
    best
}

/// Options for reshaping one side of the catch basin at `current[k]`
/// (station `cb_s`, trial rim `cb_e`): keep, move (every ground sample
/// between the far PVI and the CB, plus the station where the far-side
/// line meets the ideal `cb_approach` line) and drop. Each is scored, 0
/// being ideal (approach ≤ cb_approach, deviation ≤ tol); infeasible ones
/// (water flowing away, grade outside floor/max, deviation over hard_tol)
/// are left out.
///
/// The Python divides by zero when the neighbour sits at the CB station;
/// PVI stations are distinct, so that never happens in practice.
fn side_options(
    current: &[Pvi],
    k: usize,
    side: Side,
    (cb_s, cb_e): (f64, f64),
    ground: &[GroundPoint],
    params: &DesignParams,
    cb_map: &CbMap,
) -> Vec<SideOption> {
    let mut opts = Vec::new();
    let (nb, far, sign_req) = match side {
        // Design must fall into the CB from the left...
        Side::Left => (current[k - 1], if k >= 2 { Some(current[k - 2]) } else { None }, -1.0),
        // ...and rise away from it to the right.
        Side::Right => (current[k + 1], current.get(k + 2).copied(), 1.0),
    };

    let seg_cost = |g_cb: f64, devmax: f64, end_dev: f64| -> Option<f64> {
        if devmax > params.hard_tol + 1e-9 || end_dev > params.hard_tol + 1e-9 {
            return None;
        }
        if g_cb.abs() < params.hard_min_grade - 1e-9 || g_cb.abs() > params.max_grade + 1e-9 {
            return None;
        }
        if sign_req * g_cb < 0.0 {
            return None; // water would flow away from the catch basin
        }
        let steep = py_max(0.0, g_cb.abs() - params.cb_approach) * 100.0;
        let devp = py_max(0.0, devmax - params.tol) * 50.0;
        let endp = py_max(0.0, end_dev - params.tol) * 50.0;
        Some(steep + devp + endp)
    };
    // Grade and deviation of the straight leg between `p` and the CB.
    let leg = |s: f64, e: f64| -> (f64, f64) {
        match side {
            Side::Left => ((cb_e - e) / (cb_s - s), seg_dev(ground, s, e, cb_s, cb_e)),
            Side::Right => ((e - cb_e) / (s - cb_s), seg_dev(ground, cb_s, cb_e, s, e)),
        }
    };

    // --- keep ---
    let (g_cb, dev) = leg(nb.station, nb.elevation);
    if let Some(c) = seg_cost(g_cb, dev, 0.0) {
        opts.push((c, SideMode::Keep, None));
    }

    let movable = !nb.note.is_locked() && !cb_map.contains(nb.station);
    let Some(far) = far else { return opts };
    if !movable {
        return opts;
    }
    let g1 = if far.station != nb.station { grade(&far, &nb) } else { 0.0 };

    // Candidate stations, between the far PVI and the CB with 0.5 m clear.
    let ca = params.cb_approach;
    let (lo, hi) = match side {
        Side::Left => (far.station, cb_s),
        Side::Right => (cb_s, far.station),
    };
    let mut cands = Vec::new();
    let (denom, x_num) = match side {
        Side::Left => (g1 + ca, cb_e + ca * cb_s - far.elevation + g1 * far.station),
        Side::Right => (g1 - ca, cb_e - ca * cb_s - far.elevation + g1 * far.station),
    };
    if denom.abs() > 1e-9 {
        cands.push(x_num / denom);
    }
    cands.extend(ground.iter().map(|gp| gp.station).filter(|&s| lo + 0.5 < s && s < hi - 0.5));

    let mut seen: Vec<f64> = Vec::new();
    for x in cands {
        let key = round4(x);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        if !(lo + 0.5 < x && x < hi - 0.5) {
            continue;
        }
        let e_x = far.elevation + g1 * (x - far.station);
        let end_dev = (e_x - ground_interp(ground, x)).abs();
        let (g_cb, dev_cb) = leg(x, e_x);
        let dev_far = match side {
            Side::Left => seg_dev(ground, far.station, far.elevation, x, e_x),
            Side::Right => seg_dev(ground, x, e_x, far.station, far.elevation),
        };
        if dev_far > params.hard_tol + 1e-9 {
            continue;
        }
        if let Some(c) = seg_cost(g_cb, dev_cb, end_dev) {
            opts.push((c, SideMode::Move, Some(Pvi::new(x, e_x, PviNote::SagTune))));
        }
    }

    // --- drop: the far PVI runs straight into the CB ---
    let (g_cb, dev) = leg(far.station, far.elevation);
    if let Some(c) = seg_cost(g_cb, dev, 0.0) {
        opts.push((c - 0.05, SideMode::Drop, None)); // small bonus: fewer PVIs
    }
    opts
}

/// Makes every catch basin a low point that water reaches from both sides.
///
/// Per CB (by station) it tries riser-ring elevation changes (whole
/// `cb_step` rings, at most ±`cb_tol`) and, for each, the cheapest keep /
/// move / drop option on each side. The cheapest total wins; each ring
/// costs 0.15 so the rim stays at its surveyed elevation unless a change
/// really helps. A CB that is not a PVI, or is the first or last one, is
/// skipped. Every change is reported; a CB with no feasible configuration
/// is warned and left alone.
pub fn tune_catch_basins(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut current = pvis.to_vec();
    let n_rings = (params.cb_tol / params.cb_step).round_ties_even() as i64;
    let mut deltas = vec![0.0];
    for r in 1..=n_rings {
        deltas.push(r as f64 * params.cb_step);
        deltas.push(-r as f64 * params.cb_step);
    }

    let mut stations = cb_map.stations();
    stations.sort_by(f64::total_cmp);
    for cb_s in stations {
        let Some(k) = current.iter().position(|p| (p.station - cb_s).abs() < 1e-6) else { continue };
        if k == 0 || k == current.len() - 1 {
            continue;
        }
        let target = cb_map.get(cb_s).unwrap_or_default();

        let mut best: Option<(f64, f64, SideOption, SideOption)> = None;
        for &d in &deltas {
            let cb_e = target + d;
            let lo = side_options(&current, k, Side::Left, (cb_s, cb_e), ground, params, cb_map);
            let ro = side_options(&current, k, Side::Right, (cb_s, cb_e), ground, params, cb_map);
            if lo.is_empty() || ro.is_empty() {
                continue;
            }
            let (lbest, rbest) = (cheapest(&lo), cheapest(&ro));
            let total = lbest.0 + rbest.0 + (d.abs() / params.cb_step) * 0.15;
            if best.is_none_or(|b| total < b.0 - 1e-9) {
                best = Some((total, d, lbest, rbest));
            }
        }

        let Some((_, d, (_, lmode, lp), (_, rmode, rp))) = best else {
            warnings.push(format!(
                "CB at sta {cb_s:.2}: no configuration makes it a proper low point within grade/tolerance limits -- review manually."
            ));
            continue;
        };

        // Right side first so the left indices stay valid.
        match rmode {
            SideMode::Move => current[k + 1] = rp.unwrap_or(current[k + 1]),
            SideMode::Drop => {
                current.remove(k + 1);
            }
            SideMode::Keep => {}
        }
        current[k] = Pvi::new(cb_s, target + d, PviNote::CatchBasin);
        match lmode {
            SideMode::Move => current[k - 1] = lp.unwrap_or(current[k - 1]),
            SideMode::Drop => {
                current.remove(k - 1);
            }
            SideMode::Keep => {}
        }

        if d.abs() > 1e-9 || lmode != SideMode::Keep || rmode != SideMode::Keep {
            let rings = (d.abs() / params.cb_step).round_ties_even() as i64;
            let ring_txt = if rings != 0 {
                format!("{}{rings} ring(s) = {:+.0}mm", if d > 0.0 { '+' } else { '-' }, d * 1000.0)
            } else {
                "no ring change".to_string()
            };
            warnings.push(format!(
                "CB tune at sta {cb_s:.3}: rim {target:.4} -> {:.4} ({ring_txt}); left approach: {}, right approach: {}.",
                target + d,
                lmode.as_str(),
                rmode.as_str()
            ));
        }
    }
    (current, warnings)
}
