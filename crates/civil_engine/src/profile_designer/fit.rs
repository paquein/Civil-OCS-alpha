// SPDX-License-Identifier: GPL-3.0-or-later
//! The Profile Designer's method (user, 2026-12-01): the fewest, longest
//! tangents that drain, as close to the ground as that allows. Not in the
//! Python, whose greedy sleeve fit (`design`, `simplify`, `repair`, `tune`,
//! `flow`, `declutter`) followed every crest and low of rolling ground.
//!
//! The rules, hardest first:
//! 1. **No low point without a catch basin.** A sag (down then up) may sit
//!    only at a catch basin, and every catch basin is a sag. Nothing caps
//!    the fill this takes.
//! 2. **Grades** between the floor (`hard_min_grade`) and `max_grade`.
//! 3. **Ends on the ground**: the first and last PVI are the ground's.
//! 4. **Fewest PVIs, then closest to ground**: each PVI must pay for
//!    itself by taking `pvi_cost` off the squared distance from the ground
//!    summed along the road (m² · m). Break points sit anywhere, not only
//!    on ground samples.
//! 5. **Ground steps are bridged, not followed.** A short step steeper
//!    than the maximum grade (a bad survey point, a missing breakline) is
//!    crossed only by a tangent at least `step_bridge_length` long, so the
//!    design never ramps up it.
//!
//! How: a dynamic program over a grid of candidate PVIs (stations ×
//! elevations) finds the best chain of tangents under the rules, exactly
//! on that grid; then the chain's PVIs are slid and raised in ever smaller
//! steps (same rules, same order of crests and catch basins) until they
//! settle, and a PVI that no longer pays for itself is dropped.

use super::input::*;
use crate::{err, Result};

/// Slack on the grade limits so a result on a limit still passes the
/// validator's own comparison after rounding.
const GRADE_SLACK: f64 = 1e-7;
/// Candidate stations of the grid search (at most; also never closer than
/// [`MIN_STATION_STEP`]).
const GRID_STATIONS: f64 = 150.0;
const MIN_STATION_STEP: f64 = 1.0;
/// Elevation levels of the grid search across the band around ground.
const GRID_LEVELS: f64 = 40.0;
/// The refinement stops below these steps (m).
const FINE_STATION: f64 = 0.01;
const FINE_ELEVATION: f64 = 0.0002;

/// Ground as a polyline with running integrals, so the squared distance
/// between any tangent and the ground is a few multiplications. Stations
/// are measured from the first sample and elevations from `base`.
struct Model {
    x: Vec<f64>,
    y: Vec<f64>,
    p0: Vec<f64>,
    p1: Vec<f64>,
    p2: Vec<f64>,
    base: f64,
}

/// Ground at one station: elevation and the running integrals of g, s·g
/// and g² up to it.
#[derive(Debug, Clone, Copy)]
struct Mom {
    g: f64,
    m0: f64,
    m1: f64,
    m2: f64,
}

impl Model {
    fn new(ground: &[GroundPoint]) -> Model {
        let s0 = ground[0].station;
        let base = ground.iter().map(|g| g.elevation).sum::<f64>() / ground.len() as f64;
        let x: Vec<f64> = ground.iter().map(|g| g.station - s0).collect();
        let y: Vec<f64> = ground.iter().map(|g| g.elevation - base).collect();
        let (mut p0, mut p1, mut p2) = (vec![0.0], vec![0.0], vec![0.0]);
        for i in 0..x.len() - 1 {
            let m = Self::piece(x[i], y[i], x[i + 1], y[i + 1], x[i + 1]);
            p0.push(p0[i] + m.0);
            p1.push(p1[i] + m.1);
            p2.push(p2[i] + m.2);
        }
        Model { x, y, p0, p1, p2, base }
    }

    /// Integrals of g, s·g and g² from `xa` to `x` on the ground piece
    /// (xa, ya)-(xb, yb).
    fn piece(xa: f64, ya: f64, xb: f64, yb: f64, x: f64) -> (f64, f64, f64) {
        let dx = xb - xa;
        if dx <= 0.0 {
            return (0.0, 0.0, 0.0);
        }
        let m = (yb - ya) / dx;
        let h = x - xa;
        (
            ya * h + m * h * h / 2.0,
            xa * ya * h + (xa * m + ya) * h * h / 2.0 + m * h * h * h / 3.0,
            ya * ya * h + ya * m * h * h + m * m * h * h * h / 3.0,
        )
    }

    fn length(&self) -> f64 {
        self.x[self.x.len() - 1]
    }

    fn at(&self, x: f64) -> Mom {
        let n = self.x.len();
        let x = x.clamp(0.0, self.length());
        let i = self.x.partition_point(|&v| v <= x).saturating_sub(1).min(n - 2);
        let (xa, ya, xb, yb) = (self.x[i], self.y[i], self.x[i + 1], self.y[i + 1]);
        let dx = xb - xa;
        let g = if dx > 0.0 { ya + (yb - ya) * (x - xa) / dx } else { yb };
        let m = Self::piece(xa, ya, xb, yb, x);
        Mom { g, m0: self.p0[i] + m.0, m1: self.p1[i] + m.1, m2: self.p2[i] + m.2 }
    }
}

/// Squared distance between the tangent (xa, za)-(xb, zb) and the ground,
/// summed along it (m² · m).
fn seg_cost(a: &Mom, xa: f64, za: f64, b: &Mom, xb: f64, zb: f64) -> f64 {
    let l = xb - xa;
    let d0 = b.m0 - a.m0;
    let d1 = (b.m1 - a.m1) - xa * d0;
    let slope = (zb - za) / l;
    (l * (za * za + za * zb + zb * zb) / 3.0 - 2.0 * (za * d0 + slope * d1) + (b.m2 - a.m2)).max(0.0)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Start,
    End,
    /// A catch basin; `Some` holds its rim target (it moves in ring steps
    /// around it), `None` a rim the design is free to set.
    Cb(Option<f64>),
    Free,
}

impl Kind {
    fn fixed_station(self) -> bool {
        self != Kind::Free
    }
}

/// A run of ground samples steeper than the maximum grade, all one way,
/// rising or falling more than 5 cm in all: from `a` to `b`. `step` when
/// it is short ([`STEP_MAX_RUN`]): a step no road follows, rather than a
/// hill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SteepRun {
    pub a: GroundPoint,
    pub b: GroundPoint,
    pub step: bool,
}

/// A steep run this long (m) at most is a step.
const STEP_MAX_RUN: f64 = 5.0;

/// The ground's runs steeper than `params.max_grade` (see [`SteepRun`]).
pub fn steep_runs(ground: &[GroundPoint], params: &DesignParams) -> Vec<SteepRun> {
    let steep = |i: usize| {
        let (a, b) = (ground[i], ground[i + 1]);
        let ds = b.station - a.station;
        ds > 1e-9 && ((b.elevation - a.elevation) / ds).abs() > params.max_grade + 1e-9
    };
    let mut out = Vec::new();
    let mut k = 0;
    while k + 1 < ground.len() {
        if !steep(k) {
            k += 1;
            continue;
        }
        let up = ground[k + 1].elevation > ground[k].elevation;
        let mut e = k + 1;
        while e + 1 < ground.len() && steep(e) && (ground[e + 1].elevation > ground[e].elevation) == up {
            e += 1;
        }
        let (a, b) = (ground[k], ground[e]);
        if (b.elevation - a.elevation).abs() > 0.05 {
            out.push(SteepRun { a, b, step: b.station - a.station <= STEP_MAX_RUN });
        }
        k = e;
    }
    out
}

/// The limits one search runs under (the ladder in [`fit_profile`] loosens
/// them only when nothing fits).
#[derive(Debug, Clone, Copy)]
struct Limits {
    gmin: f64,
    gmax: f64,
    min_len: f64,
    pvi_cost: f64,
    /// The shortest tangent that may cross a ground step (0: any).
    bridge: f64,
}

/// Whether the tangent from `xa` to `xb` crosses one of `steps` (model
/// stations, in order) without being `bridge` long.
fn ramps_a_step(steps: &[(f64, f64)], bridge: f64, xa: f64, xb: f64) -> bool {
    xb - xa < bridge - 1e-9 && steps.iter().any(|&(a, b)| a < xb - 1e-9 && b > xa + 1e-9)
}

/// One PVI of a chain, in model coordinates.
#[derive(Debug, Clone, Copy)]
struct Node {
    x: f64,
    z: f64,
    kind: Kind,
}

struct Cand {
    x: f64,
    kind: Kind,
    mom: Mom,
    levels: Vec<f64>,
}

/// Rim elevations a catch basin with target `t` may take: whole riser
/// rings either way, at most `cb_tol`.
fn ring_levels(t: f64, params: &DesignParams) -> Vec<f64> {
    let n = if params.cb_step > 0.0 { (params.cb_tol / params.cb_step).round_ties_even() as i32 } else { 0 };
    (-n..=n).map(|k| t + f64::from(k) * params.cb_step).collect()
}

/// The grid search. `cbs` are (x, rim target or None) strictly inside the
/// road, sorted; `band` is how far from ground a free PVI may be tried.
/// Returns the best chain, or `None` when the limits allow none on this
/// grid, and whether a PVI sits on the edge of the band (the band may be
/// holding the design back).
fn grid_search(m: &Model, cbs: &[(f64, Option<f64>)], steps: &[(f64, f64)], params: &DesignParams, lim: &Limits, band: f64) -> Option<(Vec<Node>, bool)> {
    let len = m.length();
    let step = (len / GRID_STATIONS).max(MIN_STATION_STEP);
    let hz = (2.0 * band / GRID_LEVELS).max(0.002);
    let grid_levels = |g: f64| -> Vec<f64> {
        let lo = ((g - band) / hz).ceil() as i64;
        let hi = ((g + band) / hz).floor() as i64;
        (lo..=hi).map(|k| k as f64 * hz).collect()
    };

    // Candidate stations: the ends, every catch basin, an even grid (grid
    // points crowding a fixed station are left out) and one point between
    // two fixed stations that the grid misses, so a crest fits there.
    let mut fixed: Vec<(f64, Kind)> = vec![(0.0, Kind::Start)];
    fixed.extend(cbs.iter().map(|&(x, t)| (x, Kind::Cb(t))));
    fixed.push((len, Kind::End));
    let mut cands: Vec<(f64, Kind)> = fixed.clone();
    let n_grid = (len / step).round().max(1.0) as usize;
    let mut free: Vec<f64> = (1..n_grid).map(|i| len * i as f64 / n_grid as f64).collect();
    free.retain(|&x| fixed.iter().all(|&(f, _)| (f - x).abs() >= 0.5 * step));
    for w in fixed.windows(2) {
        let (a, b) = (w[0].0, w[1].0);
        let inside = |x: f64| x > a && x < b;
        if !free.iter().any(|&x| inside(x)) {
            free.push((a + b) / 2.0);
        } else if free.iter().filter(|&&x| inside(x)).count() < 3 {
            free.extend([a + (b - a) / 4.0, a + 3.0 * (b - a) / 4.0]);
        }
    }
    cands.extend(free.into_iter().map(|x| (x, Kind::Free)));
    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    cands.dedup_by(|b, a| b.0 - a.0 < 1e-6 && !b.1.fixed_station());
    let cands: Vec<Cand> = cands
        .into_iter()
        .map(|(x, kind)| {
            let mom = m.at(x);
            let levels = match kind {
                Kind::Start | Kind::End => vec![mom.g],
                Kind::Cb(Some(t)) => ring_levels(t, params),
                Kind::Cb(None) | Kind::Free => grid_levels(mom.g),
            };
            Cand { x, kind, mom, levels }
        })
        .collect();

    // best[i][2j + d]: the cheapest chain ending at candidate i, level j,
    // arriving upward (d = 0) or downward (d = 1); from[..] its last step.
    let n = cands.len();
    let mut best: Vec<Vec<f64>> = cands.iter().map(|c| vec![f64::INFINITY; 2 * c.levels.len()]).collect();
    let mut from: Vec<Vec<(u32, u32)>> = cands.iter().map(|c| vec![(u32::MAX, 0); 2 * c.levels.len()]).collect();
    best[0][0] = 0.0;
    best[0][1] = 0.0;
    for i in 0..n - 1 {
        let ci = &cands[i];
        if best[i].iter().all(|c| !c.is_finite()) {
            if matches!(ci.kind, Kind::Cb(_)) {
                return None;
            }
            continue;
        }
        for k in i + 1..n {
            let ck = &cands[k];
            let l = ck.x - ci.x;
            let short = l < lim.min_len - 1e-9 && !(ci.kind.fixed_station() && ck.kind.fixed_station());
            if !short && l > 1e-6 && !ramps_a_step(steps, lim.bridge, ci.x, ck.x) {
                let d0 = ck.mom.m0 - ci.mom.m0;
                let d1 = (ck.mom.m1 - ci.mom.m1) - ci.x * d0;
                let d2 = ck.mom.m2 - ci.mom.m2;
                let add = if ck.kind == Kind::End { 0.0 } else { lim.pvi_cost };
                let (lo, hi) = (lim.gmin * l, lim.gmax * l);
                let (best_i, rest) = best.split_at_mut(k);
                let (best_i, best_k) = (&best_i[i], &mut rest[0]);
                for (j, &za) in ci.levels.iter().enumerate() {
                    let (up_in, down_in) = (best_i[2 * j], best_i[2 * j + 1]);
                    if !up_in.is_finite() && !down_in.is_finite() {
                        continue;
                    }
                    // Arrivals this node may leave upward / downward from.
                    // A sag (arrive down, leave up) only at a catch basin,
                    // which is always one; the start has no arrival.
                    let (for_up, for_down) = match ci.kind {
                        Kind::Free => ((up_in, 0u32), if up_in <= down_in { (up_in, 0) } else { (down_in, 1) }),
                        Kind::Cb(_) => ((down_in, 1), (f64::INFINITY, 0)),
                        _ => ((up_in, 0), (up_in, 0)),
                    };
                    for (li, &zb) in ck.levels.iter().enumerate() {
                        let dz = zb - za;
                        let rise = dz.abs();
                        if rise < lo || rise > hi {
                            continue;
                        }
                        let down = dz < 0.0;
                        if matches!(ck.kind, Kind::Cb(_)) && !down {
                            continue;
                        }
                        let (base, d_in) = if down { for_down } else { for_up };
                        if !base.is_finite() {
                            continue;
                        }
                        let slope = dz / l;
                        let seg = (l * (za * za + za * zb + zb * zb) / 3.0 - 2.0 * (za * d0 + slope * d1) + d2).max(0.0);
                        let total = base + seg + add;
                        let slot = 2 * li + usize::from(down);
                        if total < best_k[slot] {
                            best_k[slot] = total;
                            from[k][slot] = (i as u32, (2 * j) as u32 + d_in);
                        }
                    }
                }
            }
            if matches!(ck.kind, Kind::Cb(_)) {
                break;
            }
        }
    }
    let end = if best[n - 1][0] <= best[n - 1][1] { 0 } else { 1 };
    if !best[n - 1][end].is_finite() {
        return None;
    }
    let mut chain = Vec::new();
    let mut on_edge = false;
    let (mut i, mut slot) = (n - 1, end);
    loop {
        let c = &cands[i];
        let j = slot / 2;
        if matches!(c.kind, Kind::Free | Kind::Cb(None)) && (j == 0 || j + 1 == c.levels.len()) {
            on_edge = true;
        }
        chain.push(Node { x: c.x, z: c.levels[j], kind: c.kind });
        if i == 0 {
            break;
        }
        let (pi, ps) = from[i][slot];
        (i, slot) = (pi as usize, ps as usize);
    }
    chain.reverse();
    Some((chain, on_edge))
}

fn chain_cost(m: &Model, chain: &[Node]) -> f64 {
    chain.windows(2).map(|w| seg_cost(&m.at(w[0].x), w[0].x, w[0].z, &m.at(w[1].x), w[1].x, w[1].z)).sum()
}

/// One refinement pass: every PVI may move by up to one `ds` along the
/// road and two `dz` in elevation (a catch basin only in elevation, a
/// fixed rim only between its rings); the best combination that keeps the
/// rules and each tangent's direction is taken. Returns its cost.
fn refine_pass(m: &Model, steps: &[(f64, f64)], chain: &mut [Node], params: &DesignParams, lim: &Limits, ds: f64, dz: f64) -> f64 {
    let n = chain.len();
    let ups: Vec<bool> = chain.windows(2).map(|w| w[1].z > w[0].z).collect();
    // The shortest each tangent may get: the spacing, or what it is now
    // when a fixed station already forces it shorter.
    let min_lens: Vec<f64> = chain.windows(2).map(|w| (w[1].x - w[0].x).min(lim.min_len.max(MIN_STATION_STEP))).collect();
    let options: Vec<Vec<(f64, f64, Mom)>> = chain
        .iter()
        .map(|p| {
            let mut o = Vec::new();
            match p.kind {
                Kind::Start | Kind::End => o.push((p.x, p.z, m.at(p.x))),
                Kind::Cb(Some(t)) => {
                    let mom = m.at(p.x);
                    o.extend(ring_levels(t, params).into_iter().map(|z| (p.x, z, mom)));
                }
                Kind::Cb(None) => {
                    let mom = m.at(p.x);
                    o.extend((-2..=2).map(|b| (p.x, p.z + f64::from(b) * dz, mom)));
                }
                Kind::Free => {
                    for a in -1..=1 {
                        let x = p.x + f64::from(a) * ds;
                        if x <= 0.0 || x >= m.length() {
                            continue;
                        }
                        let mom = m.at(x);
                        o.extend((-2..=2).map(|b| (x, p.z + f64::from(b) * dz, mom)));
                    }
                }
            }
            o
        })
        .collect();
    let mut cost: Vec<Vec<f64>> = options.iter().map(|o| vec![f64::INFINITY; o.len()]).collect();
    let mut from: Vec<Vec<usize>> = options.iter().map(|o| vec![0; o.len()]).collect();
    cost[0].fill(0.0);
    for k in 1..n {
        for (b, &(xb, zb, ref mb)) in options[k].iter().enumerate() {
            for (a, &(xa, za, ref ma)) in options[k - 1].iter().enumerate() {
                let base = cost[k - 1][a];
                let l = xb - xa;
                if !base.is_finite() || l < min_lens[k - 1] - 1e-9 || ramps_a_step(steps, lim.bridge, xa, xb) {
                    continue;
                }
                let g = (zb - za) / l;
                if (g > 0.0) != ups[k - 1] || g.abs() < lim.gmin || g.abs() > lim.gmax {
                    continue;
                }
                let total = base + seg_cost(ma, xa, za, mb, xb, zb);
                if total < cost[k][b] {
                    cost[k][b] = total;
                    from[k][b] = a;
                }
            }
        }
    }
    let Some((mut b, &total)) = cost[n - 1].iter().enumerate().min_by(|x, y| x.1.total_cmp(y.1)) else {
        return f64::INFINITY;
    };
    if !total.is_finite() {
        return f64::INFINITY;
    }
    for k in (0..n).rev() {
        let (x, z, _) = options[k][b];
        chain[k].x = x;
        chain[k].z = z;
        b = from[k][b];
    }
    total
}

/// Slides and raises the chain's PVIs in ever smaller steps until they
/// settle. Returns the cost; infinite when the chain breaks the limits as
/// given (it is then left alone).
fn refine(m: &Model, steps: &[(f64, f64)], chain: &mut Vec<Node>, params: &DesignParams, lim: &Limits, mut ds: f64, mut dz: f64) -> f64 {
    let mut cost = f64::INFINITY;
    for _ in 0..400 {
        let mut trial = chain.clone();
        let c = refine_pass(m, steps, &mut trial, params, lim, ds, dz);
        if !c.is_finite() {
            return cost;
        }
        let gained = cost - c;
        if c < cost {
            *chain = trial;
            cost = c;
        }
        if !(gained > 1e-9 * (1.0 + c)) {
            if ds <= FINE_STATION && dz <= FINE_ELEVATION {
                break;
            }
            ds = (ds / 2.0).max(FINE_STATION / 2.0);
            dz = (dz / 2.0).max(FINE_ELEVATION / 2.0);
        }
    }
    cost
}

/// Drops, one at a time, a grade break (never a crest or a catch basin)
/// whose removal costs less than `pvi_cost` once the rest has settled.
fn prune(m: &Model, steps: &[(f64, f64)], chain: &mut Vec<Node>, params: &DesignParams, lim: &Limits, mut cost: f64) -> f64 {
    loop {
        let mut best: Option<(f64, Vec<Node>)> = None;
        for k in 1..chain.len().saturating_sub(1) {
            if chain[k].kind != Kind::Free {
                continue;
            }
            let (a, p, b) = (chain[k - 1], chain[k], chain[k + 1]);
            if (p.z > a.z) != (b.z > p.z) {
                continue;
            }
            let mut trial = chain.clone();
            trial.remove(k);
            let c = refine(m, steps, &mut trial, params, lim, 0.5, 0.01);
            if c - cost < lim.pvi_cost && best.as_ref().is_none_or(|(bc, _)| c < *bc) {
                best = Some((c, trial));
            }
        }
        match best {
            Some((c, trial)) => {
                *chain = trial;
                cost = c;
            }
            None => return cost,
        }
    }
}

/// How deep the ground's lows sit below what a profile with no sag
/// between two outlets can reach: the first guess for the search band.
fn fill_estimate(m: &Model, cbs: &[(f64, Option<f64>)]) -> f64 {
    let mut cuts: Vec<f64> = vec![0.0];
    cuts.extend(cbs.iter().map(|c| c.0));
    cuts.push(m.length());
    let mut worst = 0.0f64;
    for w in cuts.windows(2) {
        let idx: Vec<usize> = (0..m.x.len()).filter(|&i| m.x[i] >= w[0] && m.x[i] <= w[1]).collect();
        let mut pre = f64::NEG_INFINITY;
        let fwd: Vec<f64> = idx
            .iter()
            .map(|&i| {
                pre = pre.max(m.y[i]);
                pre
            })
            .collect();
        let mut suf = f64::NEG_INFINITY;
        for (n, &i) in idx.iter().enumerate().rev() {
            suf = suf.max(m.y[i]);
            worst = worst.max(fwd[n].min(suf) - m.y[i]);
        }
    }
    worst
}

/// Designs the profile for `ground` (at least two samples, stations
/// never going backwards) by the rules in the module text. `cb_map` holds the catch
/// basins as merged into the ground; a station in `free_rims` has a rim
/// the design sets, the others keep theirs within `cb_tol` in ring steps.
/// Returns the PVIs and the warnings.
pub fn fit_profile(ground: &[GroundPoint], params: &DesignParams, cb_map: &CbMap, free_rims: &[f64]) -> Result<(Vec<Pvi>, Vec<String>)> {
    if ground.len() < 2 {
        return err("Need at least 2 ground points");
    }
    let (s0, s1) = (ground[0].station, ground[ground.len() - 1].station);
    if !(s1 - s0 > 1e-6) || ground.iter().any(|g| !g.station.is_finite() || !g.elevation.is_finite()) {
        return err("The ground profile has no length or holds a value that is not a number");
    }
    if ground.windows(2).any(|w| w[1].station < w[0].station) {
        return err("The ground profile's stations go backwards");
    }
    let m = Model::new(ground);
    let mut warnings = Vec::new();

    // Catch basins strictly inside the road, in station order. One on an
    // end needs nothing: an end is always an outlet.
    let mut cbs: Vec<(f64, Option<f64>, f64)> = cb_map
        .0
        .iter()
        .filter(|&&(s, _)| s - s0 > 1e-3 && s1 - s > 1e-3)
        .map(|&(s, e)| (s - s0, if free_rims.contains(&s) { None } else { Some(e - m.base) }, s))
        .collect();
    cbs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let all: Vec<(f64, Option<f64>)> = cbs.iter().map(|c| (c.0, c.1)).collect();
    let freed: Vec<(f64, Option<f64>)> = cbs.iter().map(|c| (c.0, None)).collect();

    let strict = Limits {
        gmin: params.hard_min_grade + GRADE_SLACK,
        gmax: params.max_grade - GRADE_SLACK,
        min_len: params.min_pvi_spacing.max(0.0),
        pvi_cost: params.pvi_cost.max(0.0),
        bridge: params.step_bridge_length.max(0.0),
    };
    let steps: Vec<(f64, f64)> = steep_runs(ground, params).iter().filter(|r| r.step).map(|r| (r.a.station - s0, r.b.station - s0)).collect();
    // What gives way, in order, when nothing fits: the PVI spacing, the
    // long tangent over a ground step, both, the catch basin rims, then
    // (ground no legal line can join end to end, such as a cliff) the
    // maximum grade and last the grade floor.
    const CLOSE: &str = "PVIs closer than the minimum spacing were needed to keep the grades and drain to the catch basins.";
    const RAMP: &str = "A ground step could not be crossed by a long tangent within the other rules: the design ramps across it. Check the ground there.";
    const RIMS: &str = "The catch basin rims could not all be held within their ring limit with legal grades between them: the rims were set by the design. Check the catch basin violations.";
    const STEEP: &str = "No profile joins this ground's two ends within the maximum grade: the maximum grade was let go. Check the ground profile.";
    const FLAT: &str = "No profile joins this ground's two ends within the grade limits: the grade limits were let go. Check the ground profile.";
    let loose = Limits { min_len: 0.0, bridge: 0.0, ..strict };
    let ladder: [(Limits, &[(f64, Option<f64>)], &[&str]); 7] = [
        (strict, &all, &[]),
        (Limits { min_len: 0.0, ..strict }, &all, &[CLOSE]),
        (Limits { bridge: 0.0, ..strict }, &all, &[RAMP]),
        (loose, &all, &[CLOSE, RAMP]),
        (loose, &freed, &[RIMS]),
        (Limits { gmax: f64::INFINITY, ..loose }, &freed, &[STEEP]),
        (Limits { gmax: f64::INFINITY, gmin: 0.0, ..loose }, &freed, &[FLAT]),
    ];

    // Ends that no line within the maximum grade joins: straight to the
    // rungs that let it go.
    let ends_rise = (m.y[m.y.len() - 1] - m.y[0]).abs();
    let cliff = ends_rise > strict.gmax * m.length();
    let mut found = None;
    for (lim, cb_set, notes) in ladder {
        if cliff && lim.gmax.is_finite() {
            continue;
        }
        // A wider band is tried while a PVI sits on its edge (the band
        // may be holding the design back), and twice when nothing fits
        // (the band may be the reason).
        let mut band = (1.2 * fill_estimate(&m, cb_set) + 0.15).max(0.2);
        let mut hit = None;
        for attempt in 0..6 {
            match grid_search(&m, cb_set, &steps, params, &lim, band) {
                Some((chain, on_edge)) => {
                    hit = Some((chain, band));
                    if !on_edge {
                        break;
                    }
                }
                None if hit.is_some() || attempt >= 2 => break,
                None => {}
            }
            band *= 2.0;
        }
        if let Some((chain, band)) = hit {
            warnings.extend(notes.iter().map(|n| n.to_string()));
            found = Some((chain, lim, band));
            break;
        }
    }
    let Some((mut chain, lim, band)) = found else {
        // Nothing at all (not reachable with finite ground): the straight
        // line between the ends, said plainly.
        warnings.push("No design was found for this ground: the profile is the straight line between its ends. Check the ground profile.".to_string());
        let last = ground[ground.len() - 1];
        return Ok((vec![Pvi::new(s0, ground[0].elevation, PviNote::Start), Pvi::new(s1, last.elevation, PviNote::End)], warnings));
    };

    let step = (m.length() / GRID_STATIONS).max(MIN_STATION_STEP);
    let cost = refine(&m, &steps, &mut chain, params, &lim, step / 2.0, band / GRID_LEVELS);
    if cost.is_finite() {
        prune(&m, &steps, &mut chain, params, &lim, cost);
    } else {
        debug_assert!(chain_cost(&m, &chain).is_finite());
    }

    let n = chain.len();
    let pvis = chain
        .iter()
        .enumerate()
        .map(|(k, p)| match p.kind {
            // The ends are the ground's own samples, to the last bit.
            Kind::Start => Pvi::new(s0, ground[0].elevation, PviNote::Start),
            Kind::End => Pvi::new(s1, ground[ground.len() - 1].elevation, PviNote::End),
            Kind::Cb(_) => {
                let sta = cbs.iter().find(|c| c.0 == p.x).map_or(p.x + s0, |c| c.2);
                Pvi::new(sta, p.z + m.base, PviNote::CatchBasin)
            }
            Kind::Free => {
                let crest = k > 0 && k + 1 < n && chain[k].z > chain[k - 1].z && chain[k + 1].z < chain[k].z;
                Pvi::new(p.x + s0, p.z + m.base, if crest { PviNote::Crest } else { PviNote::GradeBreak })
            }
        })
        .collect();
    Ok((pvis, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(station: f64, elevation: f64) -> GroundPoint {
        GroundPoint { station, elevation }
    }

    /// The running integrals give the same squared distance as a fine
    /// numeric sum.
    #[test]
    fn segment_cost_matches_a_numeric_sum() {
        let ground = [g(10.0, 100.0), g(14.0, 100.3), g(14.0, 100.1), g(30.0, 99.7), g(55.0, 100.9)];
        let m = Model::new(&ground);
        let (xa, za, xb, zb) = (2.5, 0.31, 41.0, -0.2);
        let exact = seg_cost(&m.at(xa), xa, za, &m.at(xb), xb, zb);
        let steps = 200_000;
        let h = (xb - xa) / f64::from(steps);
        let sum: f64 = (0..steps)
            .map(|i| {
                let x = xa + (f64::from(i) + 0.5) * h;
                let d = za + (zb - za) * (x - xa) / (xb - xa) - m.at(x).g;
                d * d * h
            })
            .sum();
        // The ground steps at one station, which the numeric sum smears.
        assert!((exact - sum).abs() < 1e-4, "{exact} vs {sum}");
    }

    /// Straight ground at a legal grade is two PVIs on it.
    #[test]
    fn straight_ground_is_one_tangent() {
        let ground: Vec<_> = (0..=20).map(|i| g(5.0 * f64::from(i), 100.0 + 0.01 * 5.0 * f64::from(i))).collect();
        let (pvis, warnings) = fit_profile(&ground, &DesignParams::default(), &CbMap::default(), &[]).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(pvis.len(), 2, "{pvis:?}");
        assert_eq!((pvis[0].station, pvis[0].elevation, pvis[1].station, pvis[1].elevation), (0.0, 100.0, 100.0, 101.0));
    }
}
