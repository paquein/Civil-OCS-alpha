// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer flow enforcement (`enforce_flow_to_cbs` and
//! `_is_noncb_sag` in the Python): water flow is priority 1, so design
//! low points may sit only at catch basins (the start and end tie into the
//! existing road and act as outlets). Every span between outlets must be
//! unimodal; one that ponds is rebuilt from the monotone-fit helpers in
//! `design` (`monotone_fit`, `prop_rising`).

use std::collections::HashMap;

use super::design::{grade, ground_interp, monotone_fit, prop_rising, seg_dev};
use super::input::*;
use super::tune::round4;

/// True if PVI `j` is a design low point (sag) that isn't at a catch basin.
pub(crate) fn is_noncb_sag(pvis: &[Pvi], j: usize, cb_map: &CbMap) -> bool {
    if j == 0 || j + 1 >= pvis.len() {
        return false;
    }
    let p = &pvis[j];
    if cb_map.contains(p.station) {
        return false;
    }
    grade(&pvis[j - 1], p) < -1e-9 && grade(p, &pvis[j + 1]) > 1e-9
}

/// Total order on floats for sorting: NaN last, -0.0 equal to 0.0 (Hunt 47).
/// A NaN compared `Equal` to everything scrambled the sort around it.
fn float_order(a: f64, b: f64) -> std::cmp::Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// Crest candidates `(deviation, -ground elevation, station, crest elevation)`,
/// closest to ground first; the station breaks a tie, not the input order.
fn closest_to_ground(x: &(f64, f64, f64, f64), y: &(f64, f64, f64, f64)) -> std::cmp::Ordering {
    float_order(x.0, y.0).then(float_order(x.1, y.1)).then(float_order(x.2, y.2))
}

/// The same candidates, highest ground first; the station breaks a tie.
fn highest_ground(x: &(f64, f64, f64, f64), y: &(f64, f64, f64, f64)) -> std::cmp::Ordering {
    float_order(x.1, y.1).then(float_order(x.2, y.2))
}

/// Python's `round(x, 3)`, for the skipped-span keys.
fn round3(x: f64) -> f64 {
    format!("{x:.3}").parse().unwrap_or(x)
}

/// `prop_rising` output as the Python's dict: station → (lo, hi).
fn windows(iv: Vec<(f64, f64, f64)>) -> HashMap<u64, (f64, f64)> {
    iv.into_iter().map(|(s, lo, hi)| (key(s), (lo, hi))).collect()
}

/// Exact-station key (−0.0 folded into 0.0, as dict keys compare).
fn key(s: f64) -> u64 {
    (s + 0.0).to_bits()
}

/// Ranking of a rebuilt span: (over the 55 mm target, rings used,
/// deviation to 0.1 mm, PVI count). Lower is better.
type Rank = (u8, i32, f64, usize);

/// Best rebuild found for one span.
struct Rebuild {
    rank: Rank,
    r0: i32,
    r1: i32,
    chain: Vec<Pvi>,
    dev: f64,
}

/// Rebuilds every span between consecutive outlets (start / catch basin /
/// end) that holds a design low point away from a catch basin. For each
/// riser ring pair at the span ends (25 mm steps, ±3 rings, fewest first)
/// it tries a monotone fit and single-crest shapes (crest at a ground
/// sample, each leg a monotone fit), first within `hard_tol`, then with the
/// corridor widened by 25 to 150 mm as a last resort. A span nothing can
/// drain gets its sags marked `PondingUnresolved` and a warning. At most
/// 10 passes, like the Python.
///
/// The Python also rewrites the note on the caller's PVI objects when a
/// sag stays unresolved; here only the returned list carries it.
pub fn enforce_flow_to_cbs(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    enforce_flow_impl(ground, pvis, params, cb_map, false)
}

/// [`enforce_flow_to_cbs`] for a span nothing can drain as a whole. Not in
/// the Python, which then leaves every sag of the span in, the ones the
/// greedy fit made on draining ground too (user, 2026-11-30: six "ponding"
/// sags on 264 m with no catch basin given, where one span is the whole
/// profile). Here such a span is split at a low point it must keep: from
/// the span's first outlet, the farthest of its sags that the same rebuild
/// can still reach with nothing ponding in between is kept as a low
/// point, marked `PondingUnresolved` and warned, and from then on it is
/// an outlet like a catch basin, so the rest of the span is rebuilt the
/// same way. What is left are the lows no re-grading within the 75 mm cap
/// drains to a neighbour (the existing ground's own low points); the sags
/// between them go. A span ending at a kept low is rebuilt within the cap
/// only: with no catch basin there, widening the corridor past the cap
/// would bury a real low under fill to save one line in the review.
///
/// A span the Python's search drains (cap flexed or not) comes out as the
/// Python makes it.
pub fn enforce_flow_split(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    enforce_flow_impl(ground, pvis, params, cb_map, true)
}

/// `current` with the span `b0..=b1` replaced by `best`, and the review
/// line for it.
fn apply_rebuild(current: &[Pvi], b0: usize, b1: usize, best: Rebuild, soft_cap_used: Option<f64>, params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, String) {
    let (p0, p1) = (current[b0], current[b1]);
    let removed: Vec<String> = current[b0 + 1..b1].iter().map(|p| format!("{:.2}", p.station)).collect();
    let mut next = current[..b0].to_vec();
    next.push(rimmed(p0, best.r0, params, cb_map));
    next.extend(best.chain);
    next.push(rimmed(p1, best.r1, params, cb_map));
    next.extend_from_slice(&current[b1 + 1..]);

    let mut msg = format!(
        "Flow fix: span {:.2}-{:.2} ponded away from any catch basin -- rebuilt with continuous drainage",
        p0.station, p1.station
    );
    for (p, r) in [(p0, best.r0), (p1, best.r1)] {
        if r != 0 {
            msg += &format!("; CB at {:.2} rim {r:+} ring(s) ({:+.0}mm)", p.station, f64::from(r) * params.cb_step * 1000.0);
        }
    }
    msg += &format!(
        "; max deviation {:.0}mm {}; replaced PVI(s) at {}.",
        best.dev * 1000.0,
        if best.rank.0 == 0 { "(within 55mm target)" } else { "(55-75mm zone used -- flow outranks deviation; review)" },
        removed.join(", ")
    );
    if let Some(cap) = soft_cap_used {
        msg += &format!(
            " NOTE: no drainable shape existed within the normal {:.0}mm cap -- deviation cap flexed to \
             {:.0}mm here because drainage (priority 1) outranks ground deviation (priority 3); \
             verify buildability at this span.",
            params.hard_tol * 1000.0,
            cap * 1000.0
        );
    }
    (next, msg)
}

fn enforce_flow_impl(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap, split: bool) -> (Vec<Pvi>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut current = pvis.to_vec();
    if current.len() < 3 {
        return (current, warnings);
    }

    let mut skipped: Vec<(f64, f64)> = Vec::new();
    // Stations of the low points kept (split mode): outlets from then on.
    let mut lows: Vec<f64> = Vec::new();
    // The Python's 10 passes; a split span takes more, one per kept low.
    let passes = if split { 10 + 2 * current.len() } else { 10 };
    for _guard in 0..passes {
        let n = current.len();
        let mut bidx = vec![0];
        bidx.extend((1..n - 1).filter(|&i| cb_map.contains(current[i].station) || lows.contains(&current[i].station)));
        bidx.push(n - 1);
        let target = bidx.windows(2).find_map(|w| {
            let (b0, b1) = (w[0], w[1]);
            let k = (round3(current[b0].station), round3(current[b1].station));
            if skipped.contains(&k) {
                return None;
            }
            (b0 + 1..b1).any(|i| is_noncb_sag(&current, i, cb_map)).then_some((b0, b1, k))
        });
        let Some((b0, b1, span_key)) = target else { break };

        let flex = !lows.contains(&current[b0].station) && !lows.contains(&current[b1].station);
        let sags: Vec<usize> = (b0 + 1..b1).filter(|&i| is_noncb_sag(&current, i, cb_map)).collect();
        match rebuild_span(ground, &current, b0, b1, params, cb_map, flex) {
            // A lone sag the full search could not drain is the Python's
            // case below, with its words.
            None if split && (!flex || sags.len() > 1) => {
                // The farthest sag the span from b0 reaches with nothing
                // ponding before it; the nearest one always does.
                let mut kept = (sags[0], None);
                for &c in sags[1..].iter().rev() {
                    if let Some((best, _)) = rebuild_span(ground, &current, b0, c, params, cb_map, false) {
                        kept = (c, Some(best));
                        break;
                    }
                }
                let (c, rebuild) = kept;
                let s = current[c].station;
                current[c].note = PviNote::PondingUnresolved;
                lows.push(s);
                warnings.push(format!(
                    "PONDING UNRESOLVED: design low point at sta {s:.2} has no catch basin, and no re-grading within the hard \
                     limits (>= {:.2}% grades, +/-{:.0}mm from ground) drains it to the next outlet -- the existing ground \
                     ponds here. Kept as a low point. Add/select a catch basin near sta {s:.2} or accept matching the \
                     existing low.",
                    params.hard_min_grade * 100.0,
                    params.hard_tol * 1000.0,
                ));
                if let Some(best) = rebuild {
                    let (next, msg) = apply_rebuild(&current, b0, c, best, None, params, cb_map);
                    current = next;
                    warnings.push(msg);
                }
            }
            None => {
                skipped.push(span_key);
                for i in b0 + 1..b1 {
                    if is_noncb_sag(&current, i, cb_map) {
                        current[i].note = PviNote::PondingUnresolved;
                        let s = current[i].station;
                        warnings.push(format!(
                            "PONDING UNRESOLVED: design low point at sta {s:.2} has no catch basin, \
                             and NO re-grading within the hard limits (>= {:.2}% grades, \
                             up to +/-{:.0}mm+150mm soft-flexed from ground, CB rings \
                             +/-{:.0}mm) can drain it -- the existing ground ponds here. \
                             Add/select a catch basin near sta {s:.2} or accept matching the \
                             existing low.",
                            params.hard_min_grade * 100.0,
                            params.hard_tol * 1000.0,
                            params.cb_tol * 1000.0,
                        ));
                    }
                }
            }
            Some((best, soft_cap_used)) => {
                let (next, msg) = apply_rebuild(&current, b0, b1, best, soft_cap_used, params, cb_map);
                current = next;
                warnings.push(msg);
            }
        }
    }
    (current, warnings)
}

/// `p` with its rim moved `r` rings from the catch basin's target rim
/// (unchanged when `r` is 0 or `p` isn't a catch basin).
fn rimmed(p: Pvi, r: i32, params: &DesignParams, cb_map: &CbMap) -> Pvi {
    match cb_map.get(p.station) {
        Some(rim) if r != 0 => Pvi::new(p.station, rim + f64::from(r) * params.cb_step, PviNote::CatchBasin),
        _ => p,
    }
}

/// A moved span end must keep the segment outside the span draining into
/// it (at least the grade floor, at most max grade, within hard_tol).
fn outside_ok(ground: &[GroundPoint], current: &[Pvi], idx: usize, b0: usize, b1: usize, newp: &Pvi, params: &DesignParams) -> bool {
    let seg_bad = |a: &Pvi, b: &Pvi| seg_dev(ground, a.station, a.elevation, b.station, b.elevation) > params.hard_tol + 1e-9;
    if idx == b0 && b0 > 0 {
        let a = &current[b0 - 1];
        let g = grade(a, newp);
        if g > -params.hard_min_grade + 1e-9 || g.abs() > params.max_grade + 1e-9 || seg_bad(a, newp) {
            return false;
        }
    }
    if idx == b1 && b1 + 1 < current.len() {
        let b = &current[b1 + 1];
        let g = grade(newp, b);
        if g < params.hard_min_grade - 1e-9 || g.abs() > params.max_grade + 1e-9 || seg_bad(newp, b) {
            return false;
        }
    }
    true
}

/// Best rebuild of the span `current[b0..=b1]`, first within `hard_tol`,
/// then with the widened last-resort corridors (the cap used is returned).
/// `flex` off stops at `hard_tol`.
fn rebuild_span(ground: &[GroundPoint], current: &[Pvi], b0: usize, b1: usize, params: &DesignParams, cb_map: &CbMap, flex: bool) -> Option<(Rebuild, Option<f64>)> {
    let (p0, p1) = (current[b0], current[b1]);
    let xs_span: Vec<GroundPoint> = ground.iter().filter(|gp| p0.station + 1e-6 < gp.station && gp.station < p1.station - 1e-6).copied().collect();
    let ring_opts = |p: &Pvi| -> &'static [i32] { if cb_map.contains(p.station) { &[0, -1, 1, -2, 2, -3, 3] } else { &[0] } };
    let mut ring_pairs: Vec<(i32, i32)> = ring_opts(&p0).iter().flat_map(|&r0| ring_opts(&p1).iter().map(move |&r1| (r0, r1))).collect();
    ring_pairs.sort_by_key(|&(r0, r1)| r0.abs() + r1.abs());

    let span = SpanSearch { ground, current, b0, b1, params, cb_map, xs_span: &xs_span, ring_pairs: &ring_pairs };
    if let Some(best) = span.try_with_cap(params.hard_tol) {
        return Some((best, None));
    }
    if !flex {
        return None;
    }
    // Flow outranks deviation: the 75 mm cap is soft, widen it to drain.
    [0.025, 0.05, 0.075, 0.10, 0.15].into_iter().find_map(|extra| {
        let cap = params.hard_tol + extra;
        span.try_with_cap(cap).map(|best| (best, Some(cap)))
    })
}

struct SpanSearch<'a> {
    ground: &'a [GroundPoint],
    current: &'a [Pvi],
    b0: usize,
    b1: usize,
    params: &'a DesignParams,
    cb_map: &'a CbMap,
    xs_span: &'a [GroundPoint],
    ring_pairs: &'a [(i32, i32)],
}

impl SpanSearch<'_> {
    /// One full search over ring pairs, monotone and single-crest shapes,
    /// every corridor bounded to `cap`.
    fn try_with_cap(&self, cap: f64) -> Option<Rebuild> {
        let (ground, params) = (self.ground, self.params);
        let mut best: Option<Rebuild> = None;
        for &(r0, r1) in self.ring_pairs {
            if let Some(b) = &best {
                if b.rank.0 == 0 && r0.abs() + r1.abs() > b.rank.1 {
                    break;
                }
            }
            let a = rimmed(self.current[self.b0], r0, params, self.cb_map);
            let b = rimmed(self.current[self.b1], r1, params, self.cb_map);
            // Only a rim change must keep the outside segment legal.
            if r0 != 0 && !outside_ok(ground, self.current, self.b0, self.b0, self.b1, &a, params) {
                continue;
            }
            if r1 != 0 && !outside_ok(ground, self.current, self.b1, self.b0, self.b1, &b, params) {
                continue;
            }

            let mut combos: Vec<(f64, Vec<Pvi>)> = Vec::new();
            if let Some((chain, dev)) = monotone_fit(ground, a.station, a.elevation, b.station, b.elevation, params, Some(cap)) {
                combos.push((dev, chain));
            }

            // Single crest: feasible windows propagated from both ends.
            let up = windows(prop_rising(self.xs_span, a.station, a.elevation, params, Some(cap)));
            let rev: Vec<GroundPoint> = self.xs_span.iter().rev().copied().collect();
            let down = windows(prop_rising(&rev, b.station, b.elevation, params, Some(cap)));
            // (deviation, −ground elevation, station, crest elevation)
            let mut cands: Vec<(f64, f64, f64, f64)> = Vec::new();
            for gp in self.xs_span {
                let (Some(iu), Some(idn)) = (up.get(&key(gp.station)), down.get(&key(gp.station))) else { continue };
                let lo = iu.0.max(idn.0);
                let hi = iu.1.min(idn.1);
                if lo > hi + 1e-9 {
                    continue;
                }
                let e = gp.elevation.max(lo).min(hi);
                cands.push(((e - gp.elevation).abs(), -gp.elevation, gp.station, e));
            }
            // Shortlist the six closest to ground plus the six highest
            // ground points, so the real topographic crest is always tried.
            let mut by_dev = cands.clone();
            by_dev.sort_by(closest_to_ground);
            let mut by_elev = cands;
            by_elev.sort_by(highest_ground);
            let mut shortlist: Vec<(f64, f64)> = Vec::new();
            for &(_, _, cs, ce) in by_dev.iter().take(6).chain(by_elev.iter().take(6)) {
                if !shortlist.iter().any(|&(s, _)| s == cs) {
                    shortlist.push((cs, ce));
                }
            }
            for (cs, ce) in shortlist {
                let Some((l, ldev)) = monotone_fit(ground, a.station, a.elevation, cs, ce, params, Some(cap)) else { continue };
                let Some((r, rdev)) = monotone_fit(ground, cs, ce, b.station, b.elevation, params, Some(cap)) else { continue };
                let dev = ldev.max(rdev).max((ce - ground_interp(ground, cs)).abs());
                let mut chain = l;
                chain.push(Pvi::new(cs, ce, PviNote::FlowFixCrest));
                chain.extend(r);
                combos.push((dev, chain));
            }

            let over = |dev: f64| u8::from(dev > params.tol + 1e-9);
            let mut pick: Option<(f64, Vec<Pvi>)> = None;
            for (dev, chain) in combos {
                let better = match &pick {
                    None => true,
                    Some((pd, pc)) => (over(dev), chain.len(), dev) < (over(*pd), pc.len(), *pd),
                };
                if better {
                    pick = Some((dev, chain));
                }
            }
            let Some((dev, chain)) = pick else { continue };
            let rank: Rank = (over(dev), r0.abs() + r1.abs(), round4(dev), chain.len());
            if best.as_ref().is_none_or(|b| rank < b.rank) {
                best = Some(Rebuild { rank, r0, r1, chain, dev });
            }
        }
        best
    }
}

#[cfg(test)]
mod float_order_hunt {
    use super::*;

    const NAN: f64 = f64::NAN;

    /// Hunt 47: a NaN candidate used to compare equal to all, so the sort
    /// left finite ones out of order around it.
    #[test]
    fn a_nan_candidate_goes_last_and_the_rest_stay_in_order() {
        let mut c = vec![(3.0, 0.0, 30.0, 0.0), (NAN, 0.0, 99.0, 0.0), (1.0, 0.0, 10.0, 0.0), (2.0, 0.0, 20.0, 0.0)];
        c.sort_by(closest_to_ground);
        let st: Vec<f64> = c.iter().map(|t| t.2).collect();
        assert_eq!(st, [10.0, 20.0, 30.0, 99.0]);
        let mut h = vec![(0.0, -3.0, 30.0, 0.0), (0.0, NAN, 99.0, 0.0), (0.0, -1.0, 10.0, 0.0), (0.0, -2.0, 20.0, 0.0)];
        h.sort_by(highest_ground);
        let st: Vec<f64> = h.iter().map(|t| t.2).collect();
        assert_eq!(st, [30.0, 20.0, 10.0, 99.0]);
    }

    /// Candidates tied on deviation and elevation come back by station,
    /// whatever order they were pushed in.
    #[test]
    fn ties_break_by_station() {
        let mut c = vec![(1.0, -5.0, 40.0, 0.0), (1.0, -5.0, 10.0, 0.0), (1.0, -5.0, 25.0, 0.0)];
        c.sort_by(closest_to_ground);
        assert_eq!(c.iter().map(|t| t.2).collect::<Vec<_>>(), [10.0, 25.0, 40.0]);
        c.reverse();
        c.sort_by(highest_ground);
        assert_eq!(c.iter().map(|t| t.2).collect::<Vec<_>>(), [10.0, 25.0, 40.0]);
    }
}
