// SPDX-License-Identifier: GPL-3.0-or-later
//! Superimposed profiles (Civil 3D's Superimpose Profile): another
//! alignment's profile carried square across onto this alignment.
//!
//! Road has no such command, so there are no golden values; the tests check
//! it against geometry worked out by hand.

use crate::alignment::{Alignment, Element};
use crate::profile::Profile;
use crate::{err, Point, Result};

/// Default spacing of the samples along the target alignment (metres).
pub const STEP: f64 = 5.0;

/// Gap edges are found to this distance along the target, and samples are
/// added until the polyline through them is this close to the source
/// elevations at the midpoints (metres).
const TOL: f64 = 1e-3;

/// How many times a step may be halved to meet `TOL`.
const MAX_DEPTH: u32 = 10;

/// Runs of (internal target station, elevation) for `src` (a profile of
/// `src_align`) superimposed on `target`. Each sample takes the source
/// elevation at the point of `src_align` square to it. Samples go at the
/// target's ends, every `step` metres, where the square point reaches each
/// source PVI, BVC, EVC and gap edge, and in between wherever the polyline
/// would miss the source by more than a millimetre (vertical or horizontal
/// curves). Samples with no square point (past the source alignment's ends)
/// or no source elevation (past the profile's ends or in its gaps) break the
/// runs; their edges are found to a millimetre.
pub fn superimpose(src_align: &Alignment, src: &Profile, target: &Alignment, step: f64) -> Result<Vec<Vec<(f64, f64)>>> {
    if step <= 0.0 {
        return err("The sample step must be positive");
    }
    let foot = |t: f64| target.point_at_internal(t).ok().and_then(|p| across(src_align, p));
    let sample = |t: f64| -> Sample {
        let f = foot(t);
        Sample { t, foot: f, z: f.and_then(|f| src.elevation_at(f)) }
    };
    let (t0, t1) = (target.internal_start(), target.internal_start() + target.length);
    let n = (target.length / step).floor() as usize;
    let mut base: Vec<f64> = (1..=n).map(|k| t0 + k as f64 * step).filter(|&s| s < t1 - 1e-6).collect();
    base.insert(0, t0);
    base.push(t1);

    // Source key stations: element ends (PVIs, BVCs, EVCs), curve PVIs and gap edges.
    let mut keys: Vec<f64> = Vec::new();
    for e in &src.elements {
        let (a, b) = e.range();
        keys.extend([a, b]);
        if let crate::profile::Element::Parabola { pvi, .. } = e {
            keys.push(pvi.0);
        }
    }
    keys.extend(src.gaps.iter().flatten());

    // 1. The steps, with the key stations solved for in between.
    let mut pts: Vec<Sample> = Vec::new();
    for &t in &base {
        let b = sample(t);
        if let Some((fa, fb)) = pts.last().and_then(|a| Some((a.foot?, b.foot?))) {
            let ta = pts.last().unwrap().t;
            let (lo, hi) = (fa.min(fb), fa.max(fb));
            let mut found: Vec<Sample> = keys
                .iter()
                .filter(|&&k| lo + 1e-9 < k && k < hi - 1e-9)
                .filter_map(|&k| solve(&foot, ta, t, fa, k).map(sample))
                .collect();
            found.sort_by(|x, y| x.t.total_cmp(&y.t));
            pts.extend(found);
        }
        pts.push(b);
    }
    pts.dedup_by(|x, y| (x.t - y.t).abs() < 1e-6);

    // 2. Runs of samples with elevations, their edges bisected.
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    for (i, p) in pts.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| &pts[j]);
        if let Some(q) = prev.filter(|q| q.z.is_some() != p.z.is_some()) {
            let (mut good, mut bad) = if q.z.is_some() { (q.t, p.t) } else { (p.t, q.t) };
            let mut zg = q.z.or(p.z).unwrap();
            while (bad - good).abs() > TOL {
                let m = 0.5 * (good + bad);
                match sample(m).z {
                    Some(zm) => (good, zg) = (m, zm),
                    None => bad = m,
                }
            }
            if q.z.is_some() {
                // The last good sample can sit exactly on the edge (the
                // source ends on a step sample), leaving `good` where it
                // started; keep the run's stations strictly increasing.
                let r = runs.last_mut().unwrap();
                if r.last().is_none_or(|l| good - l.0 > 1e-6) {
                    r.push((good, zg));
                }
            } else {
                runs.push(vec![(good, zg)]);
            }
        } else if p.z.is_some() && prev.is_none_or(|q| q.z.is_none()) {
            runs.push(Vec::new());
        }
        if let Some(z) = p.z {
            let r = runs.last_mut().unwrap();
            if r.last().is_none_or(|l| p.t - l.0 > 1e-6) {
                r.push((p.t, z));
            }
        }
    }
    runs.retain(|r| !r.is_empty());
    if runs.is_empty() {
        return err("The source profile doesn't reach any part of the target alignment");
    }

    // 3. Samples added where the polyline misses the source.
    for r in &mut runs {
        let mut out = vec![r[0]];
        for w in r.windows(2) {
            refine(&|t| sample(t).z, w[0], w[1], 0, &mut out);
        }
        *r = out;
    }
    Ok(runs)
}

#[derive(Clone, Copy)]
struct Sample {
    t: f64,
    foot: Option<f64>,
    z: Option<f64>,
}

/// Target station between `ta` and `tb` whose square point on the source is
/// at source station `k` (bisection; the feet are taken as monotonic).
fn solve(foot: &dyn Fn(f64) -> Option<f64>, mut ta: f64, mut tb: f64, fa: f64, k: f64) -> Option<f64> {
    let up = fa < k; // the foot rises from ta towards k
    for _ in 0..60 {
        let m = 0.5 * (ta + tb);
        if (tb - ta).abs() < 1e-9 {
            return Some(m);
        }
        if (foot(m)? < k) == up {
            ta = m;
        } else {
            tb = m;
        }
    }
    Some(0.5 * (ta + tb))
}

/// Push the samples after `a` up to and including `b`, halving the step
/// while the midpoint is more than `TOL` off the chord.
fn refine(z: &dyn Fn(f64) -> Option<f64>, a: (f64, f64), b: (f64, f64), depth: u32, out: &mut Vec<(f64, f64)>) {
    let tm = 0.5 * (a.0 + b.0);
    if depth < MAX_DEPTH {
        if let Some(zm) = z(tm).filter(|zm| (zm - 0.5 * (a.1 + b.1)).abs() > TOL) {
            refine(z, a, (tm, zm), depth + 1, out);
            refine(z, (tm, zm), b, depth + 1, out);
            return;
        }
    }
    out.push(b);
}

/// Internal station of the point of `a` square to `p`. Outside a bend
/// with no curve, a point projects onto neither element; it takes the
/// joint's station then. `None` past the alignment's ends.
fn across(a: &Alignment, p: Point) -> Option<f64> {
    if let Some((sta, _)) = a.station_offset(p) {
        return Some(a.station_to_internal(sta));
    }
    let dir = |e: &Element, s: f64| -> Option<(f64, f64)> {
        let r = e.point_at((s + 1e-3).min(e.length())).ok()?;
        let l = e.point_at((s - 1e-3).max(0.0)).ok()?;
        let (dn, de) = (r.n - l.n, r.e - l.e);
        let h = dn.hypot(de);
        (h > 0.0).then(|| (dn / h, de / h))
    };
    a.elements
        .windows(2)
        .filter_map(|w| {
            let j = w[1].start();
            let (d0, d1) = (dir(&w[0], w[0].length())?, dir(&w[1], 0.0)?);
            let (vn, ve) = (p.n - j.n, p.e - j.e);
            (vn * d0.0 + ve * d0.1 >= 0.0 && vn * d1.0 + ve * d1.1 <= 0.0)
                .then(|| (vn.hypot(ve), a.station_to_internal(w[1].sta_start())))
        })
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|x| x.1)
}
