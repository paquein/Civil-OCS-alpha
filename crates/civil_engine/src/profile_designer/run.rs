// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole design run and its text outputs: `review_text` (the review
//! the command prints and writes) and `design_txt` (the Python's
//! `write_design_txt`).

use std::fmt::Write as _;

use super::*;
use crate::Result;

/// Existing back-of-walk profile for the BOW check: samples, curb rise
/// (0.16 standard curb and gutter, 0.075 rolled) and walk width (m).
#[derive(Debug, Clone)]
pub struct BowInput<'a> {
    pub pts: &'a [GroundPoint],
    pub curb_rise: f64,
    pub walk_width: f64,
}

/// One design tangent against the ground: where it is farthest above
/// (fill) and below (cut) it, over the ground samples it spans and its
/// own ends. 0 at the tangent's start when it is never above / below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TangentFit {
    pub from: f64,
    pub to: f64,
    pub grade_pct: f64,
    /// (m above ground, station).
    pub above: (f64, f64),
    /// (m below ground, station).
    pub below: (f64, f64),
}

/// Result of `run_design`.
#[derive(Debug, Clone)]
pub struct DesignRun {
    /// Final PVIs.
    pub pvis: Vec<Pvi>,
    /// Every stage's warnings, in order.
    pub warnings: Vec<String>,
    pub report: ValidationReport,
    /// BOW exceedances left after the check (station, excess); `None`
    /// when no BOW profile was given.
    pub bow_left: Option<Vec<(f64, f64)>>,
    /// Ground after merging catch basins (as designed against).
    pub ground: Vec<GroundPoint>,
    /// Catch basin stations with their rims: the given one, or the
    /// design's own where none was given (`free_rims`).
    pub cb_map: CbMap,
    /// Not used by the fit (always equal): the Python's simplify counts.
    pub simplify_counts: (usize, usize),
    /// (sample count, curb rise, walk width) of the BOW check, if run.
    pub bow_info: Option<(usize, f64, f64)>,
    /// Each tangent's distance above and below the ground.
    pub tangents: Vec<TangentFit>,
    /// Catch basin stations (as in `cb_map`) given with no rim elevation:
    /// the design set their rims.
    pub free_rims: Vec<f64>,
}

/// Each tangent of `pvis` against `ground` (see [`TangentFit`]).
pub fn tangent_fits(ground: &[GroundPoint], pvis: &[Pvi]) -> Vec<TangentFit> {
    pvis.windows(2)
        .map(|w| {
            let (a, b) = (&w[0], &w[1]);
            let length = b.station - a.station;
            let grade = if length != 0.0 { (b.elevation - a.elevation) / length } else { 0.0 };
            let mut fit = TangentFit { from: a.station, to: b.station, grade_pct: grade * 100.0, above: (0.0, a.station), below: (0.0, a.station) };
            let ends = [a.station, b.station].map(|s| GroundPoint { station: s, elevation: super::design::ground_interp(ground, s) });
            let inside = ground.iter().filter(|q| q.station > a.station && q.station < b.station);
            for q in ends.iter().chain(inside) {
                let d = a.elevation + grade * (q.station - a.station) - q.elevation;
                if d > fit.above.0 {
                    fit.above = (d, q.station);
                }
                if -d > fit.below.0 {
                    fit.below = (-d, q.station);
                }
            }
            fit
        })
        .collect()
}

/// Fill (m) above which the review suggests a catch basin.
const DEEP_FILL: f64 = 0.15;

/// One warning per ground run steeper than the maximum grade
/// (`steep_runs`), saying where the design is against the ground on both
/// sides: a short step is bridged (user, 2026-12-01: a bad survey point
/// or a missing breakline, not road), a longer one is a hill the design
/// cannot follow.
fn bridged_steps(ground: &[GroundPoint], pvis: &[Pvi], params: &DesignParams) -> Vec<String> {
    steep_runs(ground, params)
        .iter()
        .map(|r| {
            let (a, b) = (r.a, r.b);
            let (dz, ds) = (b.elevation - a.elevation, b.station - a.station);
            let side = |q: GroundPoint| {
                let d = design_elev(pvis, q.station) - q.elevation;
                format!("{:.0}mm {} ground at sta {:.2}", d.abs() * 1000.0, if d >= 0.0 { "above" } else { "below" }, q.station)
            };
            let (head, why) = if r.step {
                ("Ground step bridged", "The design does not follow it (a bad survey point or a missing breakline?)")
            } else {
                ("Ground steeper than the maximum grade", "The design holds the maximum and leaves the ground")
            };
            format!(
                "{head}: sta {:.2}-{:.2} {} {:.0}mm over {:.2}m ({:.1}%), steeper than the {:.1}% maximum grade. {why}: it is {} and {}.",
                a.station,
                b.station,
                if dz > 0.0 { "climbs" } else { "drops" },
                dz.abs() * 1000.0,
                ds,
                (dz / ds).abs() * 100.0,
                params.max_grade * 100.0,
                side(a),
                side(b)
            )
        })
        .collect()
}

/// The ground the fit reads: `ground` without the samples that stand
/// alone off the line through their neighbours, by more than 5 cm and by
/// more than the maximum grade reaches on either side, the ground going
/// up to them and down again (or down and up). No road
/// can pass through such a point, so it is a bad survey point, not ground
/// (user, 2026-12-01); the ends and the catch basins always stay. One
/// warning per dropped sample. The review still measures the design
/// against the whole ground.
pub fn drop_isolated_points(ground: &[GroundPoint], params: &DesignParams, cb_map: &CbMap) -> (Vec<GroundPoint>, Vec<String>) {
    let mut out: Vec<GroundPoint> = Vec::with_capacity(ground.len());
    let mut warnings = Vec::new();
    for (i, &q) in ground.iter().enumerate() {
        let (Some(&a), Some(&b)) = (out.last(), ground.get(i + 1)) else {
            out.push(q);
            continue;
        };
        // How far the sample stands off the line through its neighbours,
        // and the grades that takes on each side.
        let (l_in, l_out) = (q.station - a.station, b.station - q.station);
        let off = if l_in + l_out > 1e-9 { q.elevation - (a.elevation + (b.elevation - a.elevation) * l_in / (l_in + l_out)) } else { 0.0 };
        let steep = |l: f64| l > 1e-9 && off.abs() / l > params.max_grade + 1e-9;
        // Up then down (or down then up): a step's corner goes one way only.
        let turns = (q.elevation - a.elevation) * (b.elevation - q.elevation) < 0.0;
        if i == 0 || cb_map.contains(q.station) || !turns || off.abs() <= 0.05 || !steep(l_in) || !steep(l_out) {
            out.push(q);
            continue;
        }
        warnings.push(format!(
            "Ground point ignored: sta {:.2} (elev {:.4}) stands {:.0}mm {} its neighbours, steeper than the {:.1}% maximum grade on both sides (a bad survey point?). The design is fitted without it.",
            q.station,
            q.elevation,
            off.abs() * 1000.0,
            if off > 0.0 { "above" } else { "below" },
            params.max_grade * 100.0
        ));
    }
    (out, warnings)
}

/// Runs the design on raw ground `ground`: spike filter, sanity check,
/// catch basin merge (when `cbs` is given), `drop_isolated_points`,
/// then `fit_profile` (the
/// fewest tangents that drain, see `fit`), the notes on bridged ground
/// steps, the optional BOW check and validate_design. A catch basin given
/// with no elevation has a rim the design sets; one given with an
/// elevation keeps it within `cb_tol` in ring steps.
pub fn run_design(ground: &[GroundPoint], cbs: Option<&[CatchBasin]>, bow: Option<BowInput>, params: &DesignParams) -> Result<DesignRun> {
    // Survey spikes (a sample under 1 cm from the last, over 1 cm off it)
    // are not ground: they go first, named in the review.
    let (ground, mut warnings) = drop_station_spikes(ground);
    // A jump between ground samples is a warning, not a refusal: it may be
    // a real feature such as a curb. The review shows it (user, #2226).
    warnings.extend(sanity_check_ground(&ground, 2.0));
    let (ground, mut cb_map) = match cbs {
        Some(cbs) => merge_catch_basins(&ground, cbs)?,
        None => (ground, CbMap::default()),
    };
    let ground = &ground[..];
    // The merge keys a catch basin by the ground sample within 5 mm of it.
    let free_rims: Vec<f64> = cbs
        .unwrap_or(&[])
        .iter()
        .filter(|cb| cb.elevation.is_none())
        .filter_map(|cb| cb_map.0.iter().map(|&(s, _)| s).filter(|s| (s - cb.station).abs() <= 0.005).min_by(|a, b| (a - cb.station).abs().total_cmp(&(b - cb.station).abs())))
        .collect();

    let (trend, spike_warnings) = drop_isolated_points(ground, params, &cb_map);
    warnings.extend(spike_warnings);
    let (mut pvis, fit_warnings) = fit_profile(&trend, params, &cb_map, &free_rims)?;
    warnings.extend(fit_warnings);
    // A rim the design set is that catch basin's rim from here on.
    for slot in &mut cb_map.0 {
        if free_rims.contains(&slot.0) {
            if let Some(p) = pvis.iter().find(|p| p.station == slot.0) {
                slot.1 = p.elevation;
            }
        }
    }
    warnings.extend(bridged_steps(&trend, &pvis, params));

    let mut bow_left = None;
    let mut bow_info = None;
    if let Some(b) = bow {
        bow_info = Some((b.pts.len(), b.curb_rise, b.walk_width));
        let (ps, w, left) = evaluate_bow(ground, &pvis, b.pts, params, &cb_map, b.curb_rise, b.walk_width);
        pvis = ps;
        warnings.extend(w);
        bow_left = Some(left);
    }

    let report = validate_design(ground, &pvis, params, &cb_map);
    let tangents = tangent_fits(ground, &pvis);
    // Deep fill is not a warning (user, 2026-12-01: fill whatever drainage
    // takes): the review lists it as information ([`fill_lines`]).
    Ok(DesignRun {
        simplify_counts: (pvis.len(), pvis.len()),
        pvis,
        warnings,
        report,
        bow_left,
        ground: ground.to_vec(),
        cb_map,
        bow_info,
        tangents,
        free_rims,
    })
}

/// Python `repr(float)` / `str(float)`: shortest round trip, always with
/// a decimal point or exponent ("1.5", "2.0", "1e-05").
fn py_float(v: f64) -> String {
    let s = format!("{v:?}");
    // Rust Debug writes "1e-5" where Python writes "1e-05".
    match s.split_once('e') {
        Some((m, e)) => {
            let (sign, digits) = e.strip_prefix('-').map_or(("+", e), |d| ("-", d));
            format!("{m}e{sign}{digits:0>2}")
        }
        None => s,
    }
}

/// Where the design is more than [`DEEP_FILL`] above the ground, one
/// place per tangent: `design is 708 mm above ground at sta 157.14`.
/// Information, not a fault: a low point needs a catch basin, so the
/// design stays above the ground's lows.
pub fn fill_lines(run: &DesignRun) -> Vec<String> {
    let mut lines: Vec<String> = run.tangents.iter().filter(|f| f.above.0 > DEEP_FILL).map(|f| format!("design is {:.0} mm above ground at sta {:.2}", f.above.0 * 1000.0, f.above.1)).collect();
    lines.dedup();
    lines
}

/// The review: the rules used, the PVIs with why each is there, how far
/// above and below the ground the design goes and where (overall and per
/// tangent), the fill for information, the grade and drainage checks with
/// how many low points sit at catch basins, and the warnings. Every line
/// ends in "\n".
pub fn review_text(run: &DesignRun, params: &DesignParams) -> String {
    let mut t = String::new();
    let r = &run.report;
    let _ = writeln!(
        t,
        "Design parameters: min_grade={:.2}% (target), hard floor={:.2}%, max_grade={:.2}%, min PVI spacing={}m",
        params.min_grade * 100.0,
        params.hard_min_grade * 100.0,
        params.max_grade * 100.0,
        py_float(params.min_pvi_spacing)
    );
    let _ = writeln!(t, "Method: fewest tangents that drain, as close to the ground as that allows; low points only at catch basins; ends on the ground.");
    if let Some((n, curb_rise, walk_width)) = run.bow_info {
        let offset = curb_rise + 0.02 * walk_width;
        let _ = writeln!(
            t,
            "\nBack of walk check: {n} samples, BOW = design + {:.0}mm curb + 2% x {}m walk = design + {:.0}mm",
            curb_rise * 1000.0,
            py_float(walk_width),
            offset * 1000.0
        );
    }
    let _ = writeln!(t, "\nGenerated {} PVIs:", run.pvis.len());
    for p in &run.pvis {
        let _ = writeln!(t, "  sta {:9.2}   elev {:9.4}   [{}]", p.station, p.elevation, p.note.as_str());
    }

    let above = run.tangents.iter().map(|f| f.above).max_by(|a, b| a.0.total_cmp(&b.0)).filter(|a| a.0 > 0.0005);
    let below = run.tangents.iter().map(|f| f.below).max_by(|a, b| a.0.total_cmp(&b.0)).filter(|a| a.0 > 0.0005);
    let far = |v: Option<(f64, f64)>, word: &str| v.map_or(format!("never {word} ground"), |(d, s)| format!("up to {:.0}mm {word} ground at sta {s:.2}", d * 1000.0));
    let _ = writeln!(t, "\nDesign against ground: {} (fill); {} (cut).", far(above, "above"), far(below, "below"));
    let _ = writeln!(t, "Tangents (grade; farthest above and below ground, and where):");
    for f in &run.tangents {
        let side = |v: (f64, f64)| if v.0 > 0.0005 { format!("{:4.0}mm at sta {:8.2}", v.0 * 1000.0, v.1) } else { format!("{:>19}", "-") };
        let _ = writeln!(t, "  sta {:9.2} - {:9.2}   {:+7.2}%   above {}   below {}", f.from, f.to, f.grade_pct, side(f.above), side(f.below));
    }
    let fill = fill_lines(run);
    if !fill.is_empty() {
        let _ = writeln!(
            t,
            "Fill over {:.0} mm, for information (not a fault: a low point needs a catch basin, so the design stays above the ground's lows; a catch basin at a low lets it come down there):",
            DEEP_FILL * 1000.0
        );
        for line in &fill {
            let _ = writeln!(t, "  - {line}");
        }
    }

    let _ = writeln!(
        t,
        "\nBelow {:.2}% target (soft, review): {}",
        params.min_grade * 100.0,
        r.min_grade_violations.len()
    );
    let _ = writeln!(
        t,
        "Below {:.2}% FLOOR (should be zero): {}",
        params.hard_min_grade * 100.0,
        r.hard_min_violations.len()
    );
    let _ = writeln!(t, "Max-grade violations (hard limit -- should be zero): {}", r.max_grade_violations.len());
    let _ = writeln!(t, "Low points with no catch basin (should be zero): {}", r.ponding_points.len());
    for s in &r.ponding_points {
        let _ = writeln!(t, "  - design low point at sta {s:.2}");
    }
    let _ = writeln!(t, "Low points: {}", super::validate::low_points(&run.pvis, &run.cb_map).summary());
    if !run.cb_map.0.is_empty() {
        let _ = writeln!(t, "Catch basin violations (should be zero): {}", r.cb_violations.len());
        for (sta, msg) in &r.cb_violations {
            let _ = writeln!(t, "  - CB at sta {sta:.2}: {msg}");
        }
        for &(sta, rim) in &run.cb_map.0 {
            if run.free_rims.contains(&sta) {
                let d = rim - super::design::ground_interp(&run.ground, sta);
                let _ = writeln!(t, "  - CB at sta {sta:.2}: no rim given, set by the design at {rim:.4} ({:.0}mm {} ground)", d.abs() * 1000.0, if d >= 0.0 { "above" } else { "below" });
            }
        }
    }
    if !run.warnings.is_empty() {
        let _ = writeln!(t, "\n{} warning(s) -- review these:", run.warnings.len());
        for w in &run.warnings {
            let _ = writeln!(t, "  - {w}");
        }
    }
    t
}

/// `write_design_txt`: the annotated design file (header, then
/// "station elevation note" per PVI).
pub fn design_txt(pvis: &[Pvi]) -> String {
    let mut t = String::from("# station elevation note\n");
    for p in pvis {
        let _ = writeln!(t, "{:.3} {:.4} {}", p.station, p.elevation, p.note.as_str());
    }
    t
}
