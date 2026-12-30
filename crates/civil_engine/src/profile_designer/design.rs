// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer first pass: anchors and `design_profile` (greedy
//! sleeve fit with monotone / rolling fallbacks).

use super::input::*;
use crate::{err, Result};

/// Centered moving average over a station window, one value per sample.
/// Used only to locate anchors; the design fits the raw ground.
pub fn moving_average(ground: &[GroundPoint], window_m: f64) -> Vec<f64> {
    ground
        .iter()
        .map(|g| {
            let (lo, hi) = (g.station - window_m / 2.0, g.station + window_m / 2.0);
            let (mut sum, mut count) = (0.0, 0usize);
            for gp in ground.iter().filter(|gp| lo <= gp.station && gp.station <= hi) {
                sum += gp.elevation;
                count += 1;
            }
            if count > 0 { sum / count as f64 } else { g.elevation }
        })
        .collect()
}

/// Indices of significant high/low points (endpoints always included).
/// Extrema are found on the smoothed ground (plateaus carry the previous
/// direction), snapped to the raw extreme within half a window, then
/// filtered by prominence and spacing.
pub fn find_anchors(ground: &[GroundPoint], params: &DesignParams) -> Vec<usize> {
    let n = ground.len();
    if n < 3 {
        return (0..n).collect();
    }
    let smoothed = moving_average(ground, params.anchor_smoothing_window_m);
    let half_w = params.anchor_smoothing_window_m / 2.0;
    let mut raw = vec![0usize];
    let mut prev_dir = 0i8;
    for i in 1..n {
        let d = smoothed[i] - smoothed[i - 1];
        let cur_dir = if d > 1e-12 {
            1
        } else if d < -1e-12 {
            -1
        } else {
            0
        };
        if cur_dir == 0 {
            continue;
        }
        if prev_dir != 0 && cur_dir != prev_dir {
            let s_c = ground[i - 1].station;
            let window = (0..n).filter(|&k| s_c - half_w <= ground[k].station && ground[k].station <= s_c + half_w);
            // First best, like Python's max()/min().
            let mut best: Option<usize> = None;
            for k in window {
                let better = match best {
                    None => true,
                    Some(b) if prev_dir > 0 => ground[k].elevation > ground[b].elevation,
                    Some(b) => ground[k].elevation < ground[b].elevation,
                };
                if better {
                    best = Some(k);
                }
            }
            raw.push(best.expect("window holds i-1"));
        }
        prev_dir = cur_dir;
    }
    raw.push(n - 1);
    raw.sort_unstable();
    raw.dedup();

    let mut kept = vec![raw[0]];
    for &idx in &raw[1..raw.len() - 1] {
        let last = *kept.last().unwrap();
        let d_station = ground[idx].station - ground[last].station;
        let d_elev = (smoothed[idx] - smoothed[last]).abs();
        if d_station >= params.anchor_min_spacing && d_elev >= params.anchor_min_prominence {
            kept.push(idx);
        }
    }
    kept.push(raw[raw.len() - 1]);
    let mut out: Vec<usize> = Vec::with_capacity(kept.len());
    for i in kept {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

/// Every ground sample strictly between `i` and `j` is within `tol` of the
/// line (s0, e0)–(s1, e1).
#[allow(clippy::too_many_arguments)]
pub(crate) fn within_tol(ground: &[GroundPoint], i: usize, j: usize, s0: f64, e0: f64, s1: f64, e1: f64, tol: f64) -> bool {
    if s1 == s0 {
        return true;
    }
    let grade = (e1 - e0) / (s1 - s0);
    ground[i + 1..j.max(i + 1)].iter().all(|gp| (gp.elevation - (e0 + grade * (gp.station - s0))).abs() <= tol + 1e-9)
}

/// Fallback for ground too flat for one segment: a sawtooth of ±min-grade
/// legs hugging the tolerance band. Where neither direction holds even the
/// next sample, it snaps to that sample's ground elevation (never
/// extrapolates, so it can't drift away from the ground).
fn roll_through(ground: &[GroundPoint], i_start: usize, i_end: usize, params: &DesignParams) -> Vec<Pvi> {
    let mut out = Vec::new();
    let mut i = i_start;
    while i < i_end {
        let (s0, e0) = (ground[i].station, ground[i].elevation);
        let mut best: Option<(usize, f64)> = None; // (farthest j, sign)
        for sign in [1.0, -1.0] {
            let grade = sign * params.min_grade;
            let mut last_good = None;
            for j in i + 1..=i_end {
                let ok = ground[i + 1..=j]
                    .iter()
                    .all(|gp| (gp.elevation - (e0 + grade * (gp.station - s0))).abs() <= params.tol + 1e-9);
                if !ok {
                    break;
                }
                last_good = Some(j);
            }
            if let Some(lg) = last_good {
                if best.is_none_or(|(b, _)| lg > b) {
                    best = Some((lg, sign));
                }
            }
        }
        let Some((j, sign)) = best else {
            let j = i + 1;
            out.push(Pvi::new(ground[j].station, ground[j].elevation, PviNote::RollingGroundSnap));
            i = j;
            continue;
        };
        let s1 = ground[j].station;
        out.push(Pvi::new(s1, e0 + sign * params.min_grade * (s1 - s0), PviNote::RollingMinGrade));
        i = j;
    }
    out
}

pub(crate) fn grade(a: &Pvi, b: &Pvi) -> f64 {
    let ds = b.station - a.station;
    if ds != 0.0 { (b.elevation - a.elevation) / ds } else { 0.0 }
}

/// Existing ground elevation at any station (linear).
pub(crate) fn ground_interp(ground: &[GroundPoint], s: f64) -> f64 {
    let mut prev: Option<&GroundPoint> = None;
    for gp in ground {
        if gp.station <= s {
            prev = Some(gp);
        } else {
            let Some(p) = prev else { return gp.elevation };
            if gp.station == p.station {
                return gp.elevation;
            }
            let t = (s - p.station) / (gp.station - p.station);
            return p.elevation + t * (gp.elevation - p.elevation);
        }
    }
    prev.map_or(0.0, |p| p.elevation)
}

/// Max |design − ground| over samples strictly inside (s0, s1).
pub(crate) fn seg_dev(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64) -> f64 {
    if s1 <= s0 {
        return f64::INFINITY;
    }
    let g = (e1 - e0) / (s1 - s0);
    let mut mx = 0.0;
    for gp in ground {
        if s0 + 1e-9 < gp.station && gp.station < s1 - 1e-9 {
            let d = (gp.elevation - (e0 + g * (gp.station - s0))).abs();
            if d > mx {
                mx = d;
            }
        }
    }
    mx
}

/// Interval propagation for a rising profile leaving (s0, e0), a PVI
/// allowed at each sample: feasible (lo, hi) per station from the grade
/// limits and a ±corridor around ground. Stops at the first infeasible
/// station. An explicit `dev_cap` is trusted as is (may exceed hard_tol).
pub(crate) fn prop_rising(stations: &[GroundPoint], s0: f64, e0: f64, params: &DesignParams, dev_cap: Option<f64>) -> Vec<(f64, f64, f64)> {
    let (gmin, gmax) = (params.hard_min_grade, params.max_grade);
    let corr = dev_cap.unwrap_or(params.hard_tol);
    let mut res = Vec::new();
    let (mut prev_s, mut lo, mut hi) = (s0, e0, e0);
    for gp in stations {
        let dx = (gp.station - prev_s).abs();
        if dx < 1e-9 {
            continue;
        }
        let nlo = (gp.elevation - corr).max(lo + gmin * dx);
        let nhi = (gp.elevation + corr).min(hi + gmax * dx);
        if nlo > nhi + 1e-9 {
            break;
        }
        res.push((gp.station, nlo, nhi));
        (prev_s, lo, hi) = (gp.station, nlo, nhi);
    }
    res
}

fn interval_at(fwd: &[(f64, f64, f64)], s: f64) -> Option<(f64, f64)> {
    fwd.iter().find(|iv| iv.0 == s).map(|iv| (iv.1, iv.2))
}

/// Backward extraction of a rising chain through the propagated
/// intervals, each elevation as close to ground as the funnel allows.
fn extract_chain_rising(xs: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64, fwd: &[(f64, f64, f64)], params: &DesignParams) -> Option<Vec<Pvi>> {
    let (gmin, gmax) = (params.hard_min_grade, params.max_grade);
    let mut chain = Vec::with_capacity(xs.len());
    let (mut nxt_s, mut nxt_e) = (s1, e1);
    for gp in xs.iter().rev() {
        let (ilo, ihi) = interval_at(fwd, gp.station)?;
        let dx = nxt_s - gp.station;
        let lo2 = ilo.max(nxt_e - gmax * dx);
        let hi2 = ihi.min(nxt_e - gmin * dx);
        if lo2 > hi2 + 1e-9 {
            return None;
        }
        let e = gp.elevation.max(lo2).min(hi2);
        chain.push(Pvi::new(gp.station, e, PviNote::FlowFix));
        (nxt_s, nxt_e) = (gp.station, e);
    }
    let dx = nxt_s - s0;
    if dx > 1e-9 {
        let g = (nxt_e - e0) / dx;
        if g < gmin - 1e-9 || g > gmax + 1e-9 {
            return None;
        }
    }
    chain.reverse();
    Some(chain)
}

/// Rising monotone fit at one deviation cap. `ground` sorted ascending.
fn monotone_fit_rising(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64, params: &DesignParams, dev_cap: f64) -> Option<(Vec<Pvi>, f64)> {
    let (gmin, gmax) = (params.hard_min_grade, params.max_grade);
    let span = s1 - s0;
    if span <= 1e-6 {
        return None;
    }
    let d_tot = e1 - e0;
    if d_tot < gmin * span - 1e-9 || d_tot > gmax * span + 1e-9 {
        return None;
    }
    let xs: Vec<GroundPoint> = ground.iter().filter(|gp| s0 + 1e-6 < gp.station && gp.station < s1 - 1e-6).copied().collect();
    if xs.is_empty() {
        return merge_chain(ground, s0, e0, s1, e1, Vec::new(), params, dev_cap);
    }
    let fwd = prop_rising(&xs, s0, e0, params, Some(dev_cap));
    if fwd.len() != xs.len() {
        return None;
    }
    let last = xs[xs.len() - 1].station;
    let (lo, hi) = interval_at(&fwd, last)?;
    let dx = s1 - last;
    if !(lo + gmin * dx - 1e-9 <= e1 && e1 <= hi + gmax * dx + 1e-9) {
        return None;
    }
    let chain = extract_chain_rising(&xs, s0, e0, s1, e1, &fwd, params)?;
    merge_chain(ground, s0, e0, s1, e1, chain, params, dev_cap)
}

/// Monotone (no interior sag or crest) fit from (s0, e0) to (s1, e1),
/// direction from the end elevations. The corridor starts at `tol` and
/// widens in 5 mm steps to `hard_tol` (or `max_cap` when larger). Falling
/// legs are solved as rising ones on station-reflected ground. Returns the
/// intermediate PVIs and their max deviation.
pub(crate) fn monotone_fit(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64, params: &DesignParams, max_cap: Option<f64>) -> Option<(Vec<Pvi>, f64)> {
    let limit = max_cap.map_or(params.hard_tol, |m| m.max(params.hard_tol));
    let mut caps = vec![params.tol];
    let mut c = params.tol;
    while c < limit - 1e-9 {
        c = (c + 0.005).min(limit);
        caps.push(c);
    }
    if e1 > e0 {
        return caps.iter().find_map(|&cap| monotone_fit_rising(ground, s0, e0, s1, e1, params, cap));
    }
    let refl: Vec<GroundPoint> = ground.iter().rev().map(|gp| GroundPoint { station: -gp.station, elevation: gp.elevation }).collect();
    caps.iter().find_map(|&cap| {
        let (chain, dev) = monotone_fit_rising(&refl, -s1, e1, -s0, e0, params, cap)?;
        Some((chain.iter().rev().map(|p| Pvi::new(-p.station, p.elevation, p.note)).collect(), dev))
    })
}

/// Drops every chain PVI whose removal keeps grade direction, grade
/// limits and the corridor (a merge may not push deviation past `tol`
/// unless the replaced legs were already beyond it); then reports the max
/// deviation, or `None` if a leg breaks the cap.
///
/// `cap` is the corridor the chain was propagated in. Two things differ
/// from the Python here, on purpose (ponding_criteria_resolved.md,
/// "Micro-PVI clustering"; the user's aqq design, 2026-11-09):
/// - the deviation a merge may keep counts the removed PVI's own distance
///   from ground. `seg_dev` excludes a leg's end points, so the Python
///   compared a merged leg (which measures that station) against legs
///   that never did, and refused to drop a PVI sitting exactly on the
///   line through its neighbours whenever that PVI itself was the
///   farthest from ground: chains hugging the corridor edge stayed as a
///   PVI at every ground sample, all on one 0.35 % line;
/// - the legs are checked against `cap`, not `hard_tol`, when the caller
///   flexed the cap past it (the last-resort drainage search). Against
///   `hard_tol` only legs with no sample between their ends could pass,
///   so a flexed fit "succeeded" only as a PVI at every sample.
#[allow(clippy::too_many_arguments)]
fn merge_chain(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64, chain: Vec<Pvi>, params: &DesignParams, cap: f64) -> Option<(Vec<Pvi>, f64)> {
    let (gmin, gmax) = (params.hard_min_grade, params.max_grade);
    let hard = params.hard_tol.max(cap);
    let dirn = if e1 > e0 { 1.0 } else { -1.0 };
    let mut pts = Vec::with_capacity(chain.len() + 2);
    pts.push(Pvi::new(s0, e0, PviNote::FlowFix));
    pts.extend(chain);
    pts.push(Pvi::new(s1, e1, PviNote::FlowFix));

    let seg_ok = |a: &Pvi, b: &Pvi, limit: f64| {
        let g = grade(a, b);
        if dirn * g < gmin - 1e-9 || g.abs() > gmax + 1e-9 {
            return false;
        }
        seg_dev(ground, a.station, a.elevation, b.station, b.elevation) <= limit + 1e-9
    };

    let mut changed = true;
    while changed {
        changed = false;
        let mut k = 1;
        while k + 1 < pts.len() {
            let da = seg_dev(ground, pts[k - 1].station, pts[k - 1].elevation, pts[k].station, pts[k].elevation);
            let db = seg_dev(ground, pts[k].station, pts[k].elevation, pts[k + 1].station, pts[k + 1].elevation);
            let dk = (pts[k].elevation - ground_interp(ground, pts[k].station)).abs();
            let limit = params.tol.max(da).max(db).max(dk).min(hard);
            if seg_ok(&pts[k - 1], &pts[k + 1], limit) {
                pts.remove(k);
                changed = true;
            } else {
                k += 1;
            }
        }
    }

    let mut maxdev: f64 = 0.0;
    for w in pts.windows(2) {
        if !seg_ok(&w[0], &w[1], hard) {
            return None;
        }
        maxdev = maxdev.max(seg_dev(ground, w[0].station, w[0].elevation, w[1].station, w[1].elevation));
    }
    let inner = pts[1..pts.len() - 1].to_vec();
    for p in &inner {
        maxdev = maxdev.max((p.elevation - ground_interp(ground, p.station)).abs());
    }
    Some((inner, maxdev))
}

/// First pass: greedy forward-marching sleeve fit. From each PVI the line
/// is extended as far as possible while the ground between stays within
/// ±tol, |grade| within [min_grade, max_grade], and without passing a
/// natural high/low anchor or a forced station (catch basins). Where no
/// single segment works it tries, in order: one flat segment to the next
/// anchor (warned), a monotone fit widened toward the hard cap, then a
/// rolling sawtooth. Returns the PVIs and the warnings.
pub fn design_profile(ground: &[GroundPoint], params: &DesignParams, forced_stations: &[f64]) -> Result<(Vec<Pvi>, Vec<String>)> {
    let n = ground.len();
    if n < 2 {
        return err("Need at least 2 ground points");
    }
    let mut warnings = Vec::new();
    let mut is_anchor = vec![false; n];
    for a in find_anchors(ground, params) {
        is_anchor[a] = true;
    }
    for (idx, gp) in ground.iter().enumerate() {
        if forced_stations.contains(&gp.station) {
            is_anchor[idx] = true;
        }
    }
    let tol_mm = params.tol * 1000.0;
    let hard_mm = params.hard_tol * 1000.0;

    let mut pvis = vec![Pvi::new(ground[0].station, ground[0].elevation, PviNote::Start)];
    let mut i = 0;
    while i < n - 1 {
        let (s0, e0) = (ground[i].station, ground[i].elevation);
        let next_anchor = (i + 1..n).find(|&a| is_anchor[a]).unwrap_or(n - 1);

        let mut best_j = None;
        for j in i + 1..=next_anchor {
            let (s1, e1) = (ground[j].station, ground[j].elevation);
            if s1 == s0 {
                continue;
            }
            let g = (e1 - e0) / (s1 - s0);
            if g.abs() < params.min_grade - 1e-9 {
                continue; // too flat here; a steeper point further on may work
            }
            if g.abs() > params.max_grade + 1e-9 {
                break;
            }
            if within_tol(ground, i, j, s0, e0, s1, e1, params.tol) {
                best_j = Some(j);
            } else {
                break;
            }
        }

        let Some(best_j) = best_j else {
            let (s1, e1) = (ground[next_anchor].station, ground[next_anchor].elevation);
            let mut direct_ok = false;
            let mut g = 0.0;
            if s1 != s0 {
                g = (e1 - e0) / (s1 - s0);
                direct_ok = g.abs() <= params.max_grade + 1e-9 && within_tol(ground, i, next_anchor, s0, e0, s1, e1, params.tol);
            }
            let anchor_or = |other| if is_anchor[next_anchor] { PviNote::Anchor } else { other };

            if direct_ok {
                if g.abs() < params.min_grade - 1e-9 {
                    warnings.push(format!(
                        "Station {s0:.1}-{s1:.1}: grade {:.2}% is below the {:.2}% minimum -- kept as a single flat segment \
                         (fewer PVIs) instead of a rolling zigzag. Check drainage/positive flow here.",
                        g * 100.0,
                        params.min_grade * 100.0
                    ));
                }
                pvis.push(Pvi::new(s1, e1, anchor_or(PviNote::LowGrade)));
                i = next_anchor;
                continue;
            }

            // One single-direction line (corridor widened toward the hard
            // cap) beats a zigzag that manufactures a fake sag or crest.
            let mono = if s1 != s0 { monotone_fit(ground, s0, e0, s1, e1, params, None) } else { None };
            if let Some((chain, dev)) = mono {
                if dev > params.tol + 1e-9 {
                    warnings.push(format!(
                        "Station {s0:.1}-{s1:.1}: ground too irregular to hold +/-{tol_mm:.0}mm with a single segment. \
                         Used a single-direction line at {:.0}mm deviation (within the {hard_mm:.0}mm hard cap) instead \
                         of a rolling zigzag -- avoids manufacturing a fake interior high/low point. Review for buildability.",
                        dev * 1000.0
                    ));
                }
                pvis.extend(chain.into_iter().map(|p| Pvi { note: PviNote::TolWidened, ..p }));
                pvis.push(Pvi::new(s1, e1, anchor_or(PviNote::TolWidened)));
                i = next_anchor;
                continue;
            }

            let mut rolled = roll_through(ground, i, next_anchor, params);
            warnings.push(format!(
                "Station {s0:.1}-{s1:.1}: ground too irregular to hold +/-{tol_mm:.0}mm with a single segment, and no \
                 single-direction line fits within the {hard_mm:.0}mm hard cap either. Generated a rolling profile \
                 ({} extra PVI(s)) instead -- review for buildability.",
                rolled.len()
            ));
            for p in rolled.iter_mut().filter(|p| p.station == s1) {
                // The sawtooth reaches the anchor by extrapolating; snap to
                // its real ground elevation.
                p.elevation = e1;
                if is_anchor[next_anchor] {
                    p.note = PviNote::Anchor;
                }
            }
            pvis.extend(rolled);
            i = next_anchor;
            continue;
        };

        let note = match (best_j == n - 1, is_anchor[best_j]) {
            (true, true) => PviNote::AnchorEnd,
            (true, false) => PviNote::End,
            (false, true) => PviNote::Anchor,
            (false, false) => PviNote::TolGradeLimit,
        };
        pvis.push(Pvi::new(ground[best_j].station, ground[best_j].elevation, note));
        i = best_j;
    }
    Ok((pvis, warnings))
}
