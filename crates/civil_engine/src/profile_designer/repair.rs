// SPDX-License-Identifier: GPL-3.0-or-later
//! Profile Designer grade repair (`repair_grades` in the Python): enforces
//! the hard grade limits the fit and simplify passes can leave broken.

use super::design::{grade, ground_interp};
use super::input::*;

/// Every ground sample strictly inside (s0, s1) is within `tol` of the line
/// (s0, e0)–(s1, e1). Endpoints are excluded: a PVI may sit anywhere in its
/// own elevation band. False for an empty or reversed span.
pub(crate) fn tol_ok_span(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64, tol: f64) -> bool {
    if s1 <= s0 {
        return false;
    }
    let g = (e1 - e0) / (s1 - s0);
    ground
        .iter()
        .filter(|gp| s0 + 1e-9 < gp.station && gp.station < s1 - 1e-9)
        .all(|gp| (gp.elevation - (e0 + g * (gp.station - s0))).abs() <= tol + 1e-9)
}

/// Allowed elevation range for a PVI: ground ± tol, or CB target ± cb_tol
/// at a catch basin.
pub(crate) fn elev_band(pvi: &Pvi, ground_elev: f64, params: &DesignParams, cb_map: &CbMap) -> (f64, f64) {
    match cb_map.get(pvi.station) {
        Some(target) => (target - params.cb_tol, target + params.cb_tol),
        None => (ground_elev - params.tol, ground_elev + params.tol),
    }
}

/// Fixes the two hard grade limits at segment junctions.
///
/// 1. |grade| > max_grade: the movable PVI slides back along its incoming
///    line to the ground station where the outgoing segment best follows
///    the natural ground grade.
/// 2. |grade| < hard_min_grade: a movable endpoint's elevation is nudged
///    within its band to steepen the segment (min_grade first, then the
///    floor). Stations don't move here; catch basins are left to the tune
///    pass.
///
/// Start/end PVIs are never touched. Anything unfixable is warned.
///
/// This is the Python's pass as it stands: a too-steep segment with no
/// pull-back inside ±tol is left in and warned. `run_design` uses
/// [`repair_grades_relaxed`], which never leaves one.
pub fn repair_grades(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    repair_grades_impl(ground, pvis, params, cb_map, false)
}

/// [`repair_grades`] with the maximum grade as the hard limit it is
/// (priority 2, above ground deviation, priority 3). Not in the Python
/// (user, 2026-11-30: an 18.6 % segment in a design with an 8 % limit).
/// Where the Python gives up ("no pull-back position satisfies all
/// constraints", or the PVI is a locked anchor), the pull-back is done
/// again with the tolerance relaxed: both PVIs of the steep segment slide
/// along their own tangents to where the segment between them holds the
/// maximum grade with the least deviation from ground (`slide_relaxed`).
/// Whatever is still too steep after that has its PVI elevations moved the
/// least that holds the limit ([`clamp_max_grade`]). Each case is warned
/// with the deviation it took.
pub fn repair_grades_relaxed(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    repair_grades_impl(ground, pvis, params, cb_map, true)
}

/// Max |design − ground| over the samples in [s0, s1], ends included, and
/// at both ends themselves.
fn span_dev(ground: &[GroundPoint], s0: f64, e0: f64, s1: f64, e1: f64) -> f64 {
    let g = if s1 > s0 { (e1 - e0) / (s1 - s0) } else { 0.0 };
    let mut mx = (e0 - ground_interp(ground, s0)).abs().max((e1 - ground_interp(ground, s1)).abs());
    for gp in ground.iter().filter(|gp| s0 <= gp.station && gp.station <= s1) {
        mx = mx.max((gp.elevation - (e0 + g * (gp.station - s0))).abs());
    }
    mx
}

/// The relaxed pull-back for the too-steep segment `current[k]` →
/// `current[k + 1]`: its first PVI slides back along the incoming tangent
/// and its second forward along the outgoing one (ground samples and a
/// 0.25 m grid), and the pair whose segment holds the grade limits with
/// the least deviation from ground wins (least movement on a tie). No
/// tolerance test: this runs only when none can be met. A PVI that moves
/// stays `min_pvi_spacing` clear of the neighbour it slides toward, or
/// goes all the way and merges into it (the neighbour stays as it is), so
/// the repair leaves no pair of PVIs a few decimetres apart. Start, end
/// and catch basins stay put. Returns the PVIs that replace the two (2, 1
/// or none), the new segment's ends and the deviation.
fn slide_relaxed(ground: &[GroundPoint], current: &[Pvi], k: usize, params: &DesignParams, cb_map: &CbMap) -> Option<(Vec<Pvi>, (Pvi, Pvi), f64)> {
    const STEP: f64 = 0.25;
    let (p, b) = (current[k], current[k + 1]);
    let clear = params.min_pvi_spacing.max(0.1);
    // Candidate positions of one end as (PVI, merged into the neighbour):
    // itself, the neighbour `from`, and points on the tangent between.
    let side = |end: Pvi, from: Option<Pvi>| -> Vec<(Pvi, bool)> {
        let mut out = vec![(end, false)];
        let Some(o) = from.filter(|_| !cb_map.contains(end.station)) else { return out };
        out.push((o, true));
        let g = grade(&o, &end);
        let (lo, hi) = if o.station < end.station { (o.station + clear, end.station) } else { (end.station, o.station - clear) };
        let mut xs: Vec<f64> = ground.iter().map(|gp| gp.station).collect();
        let mut d = STEP;
        while d < (o.station - end.station).abs() && xs.len() < ground.len() + 2000 {
            xs.push(if o.station < end.station { end.station - d } else { end.station + d });
            d += STEP;
        }
        out.extend(
            xs.into_iter()
                .filter(|&x| lo <= x && x <= hi && x != end.station)
                .map(|x| (Pvi::new(x, end.elevation + g * (x - end.station), PviNote::GradeFixPulledBack), false)),
        );
        out
    };
    let xs = side(p, k.checked_sub(1).map(|i| current[i]));
    let ys = side(b, current.get(k + 2).copied());
    let mut best: Option<(f64, f64, (Pvi, bool), (Pvi, bool))> = None; // (deviation, movement, x, y)
    for &x in &xs {
        for &y in &ys {
            let g = grade(&x.0, &y.0);
            if g.abs() > params.max_grade + 1e-9 || g.abs() < params.hard_min_grade - 1e-9 {
                continue;
            }
            let dev = (span_dev(ground, x.0.station, x.0.elevation, y.0.station, y.0.elevation) * 1e4).round() / 1e4;
            let moved = (p.station - x.0.station) + (y.0.station - b.station);
            if best.is_none_or(|bst| (dev, moved) < (bst.0, bst.1)) {
                best = Some((dev, moved, x, y));
            }
        }
    }
    let (dev, _, x, y) = best?;
    let kept = [x, y].into_iter().filter(|c| !c.1).map(|c| c.0).collect();
    Some((kept, (x.0, y.0), dev))
}

/// Last resort for the maximum grade: with every station kept, moves PVI
/// elevations the least (the same ± allowance for all, found by
/// bisection; each PVI then as near its old elevation as the limit lets
/// it) so no segment is steeper than `max_grade`. Start, end and catch
/// basins don't move. Returns the PVIs unchanged with no warning when
/// nothing is too steep, and unchanged with a "MAX GRADE NOT MET" warning
/// when the fixed points alone are too steep for any design.
pub fn clamp_max_grade(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap) -> (Vec<Pvi>, Vec<String>) {
    let gmax = params.max_grade;
    let n = pvis.len();
    if n < 2 || !pvis.windows(2).any(|w| grade(&w[0], &w[1]).abs() > gmax + 1e-9) {
        return (pvis.to_vec(), Vec::new());
    }
    let fixed = |i: usize| i == 0 || i == n - 1 || cb_map.contains(pvis[i].station);
    // Elevations within ±delta of the old ones holding the limit, each as
    // near its old one as the funnel from both sides allows.
    let solve = |delta: f64| -> Option<Vec<f64>> {
        let mut iv = Vec::with_capacity(n);
        let (mut lo, mut hi) = (pvis[0].elevation, pvis[0].elevation);
        iv.push((lo, hi));
        for i in 1..n {
            let dx = pvis[i].station - pvis[i - 1].station;
            let d = if fixed(i) { 0.0 } else { delta };
            lo = (pvis[i].elevation - d).max(lo - gmax * dx);
            hi = (pvis[i].elevation + d).min(hi + gmax * dx);
            if lo > hi + 1e-12 {
                return None;
            }
            iv.push((lo, hi));
        }
        let mut out = vec![0.0; n];
        out[n - 1] = pvis[n - 1].elevation;
        for i in (0..n - 1).rev() {
            let dx = pvis[i + 1].station - pvis[i].station;
            let lo2 = iv[i].0.max(out[i + 1] - gmax * dx);
            let hi2 = iv[i].1.min(out[i + 1] + gmax * dx);
            if lo2 > hi2 + 1e-12 {
                return None;
            }
            out[i] = pvis[i].elevation.max(lo2).min(hi2.max(lo2));
        }
        Some(out)
    };
    let top = pvis.iter().map(|p| p.elevation).fold(f64::NEG_INFINITY, f64::max);
    let bottom = pvis.iter().map(|p| p.elevation).fold(f64::INFINITY, f64::min);
    let (mut lo, mut hi) = (0.0, top - bottom + 1.0);
    if solve(hi).is_none() {
        return (
            pvis.to_vec(),
            vec![format!(
                "MAX GRADE NOT MET: the fixed points (start, end, catch basins) are more than {:.1}% apart on their own, so no \
                 profile through them holds the maximum grade -- review manually.",
                gmax * 100.0
            )],
        );
    }
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if solve(mid).is_some() {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    // A hair inside the limit, so rounding can't leave a segment over it.
    let Some(elev) = solve(hi + 1e-6) else { return (pvis.to_vec(), Vec::new()) };
    let mut out = pvis.to_vec();
    let mut moved: Vec<String> = Vec::new();
    let mut worst: f64 = 0.0;
    for (p, &e) in out.iter_mut().zip(&elev) {
        if (e - p.elevation).abs() > 1e-6 {
            moved.push(format!("{:.2} ({:+.0}mm)", p.station, (e - p.elevation) * 1000.0));
            p.elevation = e;
            worst = worst.max((e - ground_interp(ground, p.station)).abs());
        }
    }
    let w = format!(
        "Grade limit: a segment was steeper than the {:.1}% maximum and no PVI position holds both limits. The tolerance \
         gave way, not the grade: PVI elevation(s) moved at sta {} -- now up to {:.0}mm from ground there. Review.",
        gmax * 100.0,
        moved.join(", "),
        worst * 1000.0
    );
    (out, vec![w])
}

fn repair_grades_impl(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams, cb_map: &CbMap, relax: bool) -> (Vec<Pvi>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut current = pvis.to_vec();
    // The Python's ground_elev_at dict: the last duplicate station wins.
    let ground_elev_at = |s: f64| ground.iter().rev().find(|gp| gp.station == s).map(|gp| gp.elevation);

    // --- Pass 1: max-grade violations -> slide the movable PVI's station ---
    // The relaxed pull-back for segment k, where the Python's has none.
    // Returns the index to go on from.
    let relaxed = |current: &mut Vec<Pvi>, warnings: &mut Vec<String>, k: usize| -> Option<usize> {
        if !relax {
            return None;
        }
        let (p, b) = (current[k], current[k + 1]);
        let (kept, (np, nb), dev) = slide_relaxed(ground, current, k, params, cb_map)?;
        warnings.push(format!(
            "Grade repair: sta {:.2}-{:.2} was {:.1}%, over the {:.1}% maximum, and no position holds it within +/-{:.0}mm of \
             ground. The tolerance gave way, not the grade: the segment now runs sta {:.2}-{:.2} at {:.2}%, up to {:.0}mm \
             from ground. Review.",
            p.station,
            b.station,
            grade(&p, &b) * 100.0,
            params.max_grade * 100.0,
            params.tol * 1000.0,
            np.station,
            nb.station,
            grade(&np, &nb) * 100.0,
            dev * 1000.0
        ));
        // The next segment to look at starts at the new segment's end.
        let next = if kept.first().is_some_and(|q| q.station == np.station) { k + 1 } else { k };
        current.splice(k..k + 2, kept);
        Some(next)
    };
    // The Python starts at 1: the first segment has no PVI to pull back.
    let mut k = if relax { 0 } else { 1 };
    while k + 1 < current.len() {
        let p = current[k];
        let b = current[k + 1];
        let g_out = grade(&p, &b);
        if g_out.abs() <= params.max_grade + 1e-9 {
            k += 1;
            continue;
        }
        if k == 0 {
            k = relaxed(&mut current, &mut warnings, k).unwrap_or(k + 1);
            continue;
        }
        if p.note.is_locked() || cb_map.contains(p.station) {
            if let Some(next) = relaxed(&mut current, &mut warnings, k) {
                k = next;
                continue;
            }
            warnings.push(format!(
                "Sta {:.2}-{:.2}: grade {:.1}% exceeds {:.1}% max but PVI at {:.2} is locked (anchor/CB) -- review manually.",
                p.station,
                b.station,
                g_out * 100.0,
                params.max_grade * 100.0,
                p.station
            ));
            k += 1;
            continue;
        }

        let a = current[k - 1];
        let g_in = grade(&a, &p);
        let mut best: Option<(f64, f64, f64, f64)> = None; // (score, station, elev, grade_out)
        for gp in ground {
            let x = gp.station;
            if !(a.station + 0.1 < x && x < p.station - 1e-9) {
                continue;
            }
            let e_x = a.elevation + g_in * (x - a.station);
            let g_new = (b.elevation - e_x) / (b.station - x);
            if g_new.abs() > params.max_grade + 1e-9 || g_new.abs() < params.hard_min_grade - 1e-9 {
                continue;
            }
            if !tol_ok_span(ground, x, e_x, b.station, b.elevation, params.tol) {
                continue;
            }
            if (e_x - gp.elevation).abs() > params.tol + 1e-9 {
                continue;
            }
            // How closely the new outgoing segment follows the ground grade
            // over the same stretch (the crest break lands where the ground
            // turns over).
            let g_ground = (b.elevation - gp.elevation) / (b.station - x);
            let score = (g_new - g_ground).abs();
            if best.is_none_or(|bst| score < bst.0) {
                best = Some((score, x, e_x, g_new));
            }
        }

        let Some((_, x, e_x, g_new)) = best else {
            if let Some(next) = relaxed(&mut current, &mut warnings, k) {
                k = next;
                continue;
            }
            warnings.push(format!(
                "Sta {:.2}-{:.2}: grade {:.1}% exceeds max and no pull-back position satisfies all constraints -- review manually.",
                p.station,
                b.station,
                g_out * 100.0
            ));
            k += 1;
            continue;
        };
        warnings.push(format!(
            "Grade repair: PVI at sta {:.2} created a {:.1}% segment; pulled back to sta {:.3} (elev {:.4}), outgoing grade now {:.2}%.",
            p.station,
            g_out * 100.0,
            x,
            e_x,
            g_new * 100.0
        ));
        current[k] = Pvi::new(x, e_x, PviNote::GradeFixPulledBack);
        k += 1;
    }

    if relax {
        // Whatever the slides could not reach (several steep segments in a
        // row, as at a curb step). The "review manually" lines above are
        // answered by the clamp's own line when it moved anything.
        let (ps, w) = clamp_max_grade(ground, &current, params, cb_map);
        if ps != current {
            warnings.retain(|x| !x.ends_with("-- review manually."));
            current = ps;
        }
        warnings.extend(w);
    }

    // --- Pass 2: hard-min-grade violations -> adjust a PVI elevation ---
    let mut warned_flat: Vec<(f64, f64)> = Vec::new();
    let n = current.len();
    for _ in 0..6 {
        // fixes can interact; iterate to stability
        let mut fixed_any = false;
        for k in 0..n.saturating_sub(1) {
            let (p, q) = (current[k], current[k + 1]);
            let g = grade(&p, &q);
            if g.abs() >= params.hard_min_grade - 1e-9 {
                continue;
            }
            let ds = q.station - p.station;
            // Flat (|g| < 1e-6) or rising: try up first; falling: down first.
            let sign_options: [f64; 2] = if g.abs() < 1e-6 || g > 0.0 { [1.0, -1.0] } else { [-1.0, 1.0] };
            let mut fixed = false;

            // Try moving the right endpoint, then the left (skip start/end).
            'which: for right in [true, false] {
                let idx = if right { k + 1 } else { k };
                if idx == 0 || idx == n - 1 {
                    continue;
                }
                let mv = current[idx];
                if cb_map.contains(mv.station) {
                    continue; // CB rims move only in riser rings (tune pass)
                }
                let Some(g_elev) = ground_elev_at(mv.station) else { continue };
                let (lo, hi) = elev_band(&mv, g_elev, params, cb_map);

                for target in [params.min_grade, params.hard_min_grade] {
                    for sign in sign_options {
                        let new_e = if right { p.elevation + sign * target * ds } else { q.elevation - sign * target * ds };
                        if !(lo - 1e-9 <= new_e && new_e <= hi + 1e-9) {
                            continue;
                        }
                        let cand = Pvi::new(mv.station, new_e, mv.note);
                        let mut trial = current.clone();
                        trial[idx] = cand;
                        // Check both segments touching the moved PVI.
                        let ok = [idx.checked_sub(1), Some(idx)].into_iter().flatten().filter(|&s| s + 1 < n).all(|s| {
                            let (sa, sb) = (trial[s], trial[s + 1]);
                            let gg = grade(&sa, &sb);
                            gg.abs() <= params.max_grade + 1e-9
                                && gg.abs() >= params.hard_min_grade - 1e-9
                                && tol_ok_span(ground, sa.station, sa.elevation, sb.station, sb.elevation, params.tol)
                        });
                        if !ok {
                            continue;
                        }
                        warnings.push(format!(
                            "Grade repair: segment {:.2}-{:.2} was {:.2}% (below {:.2}% floor); adjusted PVI at sta {:.2} \
                             elevation {:.4} -> {:.4} ({:+.0}mm), segment now {:.2}%.",
                            p.station,
                            q.station,
                            g * 100.0,
                            params.hard_min_grade * 100.0,
                            mv.station,
                            mv.elevation,
                            new_e,
                            (new_e - mv.elevation) * 1000.0,
                            sign * target * 100.0
                        ));
                        current[idx] = cand;
                        fixed = true;
                        fixed_any = true;
                        break 'which;
                    }
                }
            }

            if !fixed && !warned_flat.contains(&(p.station, q.station)) {
                warned_flat.push((p.station, q.station));
                warnings.push(format!(
                    "EXTREME CASE: segment {:.2}-{:.2} is {:.2}%, below the {:.2}% floor, and no elevation adjustment \
                     within tolerance can fix it. Left as-is -- review drainage here.",
                    p.station,
                    q.station,
                    g * 100.0,
                    params.hard_min_grade * 100.0
                ));
            }
        }
        if !fixed_any {
            break;
        }
    }
    (current, warnings)
}
