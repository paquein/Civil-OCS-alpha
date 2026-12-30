// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey traverses (Civil 3D's Survey): `RD_TRAVERSE` (create from a field
//! book or course table CSV or typed courses; controls, backsight and
//! closure), `RD_TRAVADJUST` (Compass, Transit, Crandall or least squares,
//! with the angular balance), `RD_TRAVPOINTS` (the adjusted stations and
//! sideshots as COGO points), `RD_TRAVREPORT`, `RD_TRAVDRAW` (the lines on
//! `C-SURV-TRAV`, the setups on `C-SURV-SETUP`), `RD_TRAVLIST` and
//! `RD_TRAVDELETE`. The data is the project's (`survey/<name>.json`, see
//! `civil_engine::survey`).

use super::*;
use civil_engine::survey::adjust::{self, Method};
use civil_engine::survey::angles::{format_small, parse_angle};
use civil_engine::survey::{self as sv, fieldbook, AngleUnit, Control, HorizKind, Reference, Traverse};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::{LwPolyline, Text};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};

use crate::rptout::{self, Output};

pub const LAYER_SURV_TRAV: &str = "C-SURV-TRAV";
pub const LAYER_SURV_SETUP: &str = "C-SURV-SETUP";

fn tag(name: &str) -> Tag {
    Tag::bare("TRAV", name)
}

/// A typed name (`_` for spaces).
fn typed(v: &str) -> String {
    v.replace('_', " ").trim().to_owned()
}

fn yes_no(k: &str, v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" | "true" => Ok(true),
        "no" | "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

fn number(k: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"))
}

/// An azimuth text: an angle in the unit, or a quadrant bearing
/// (`N45-30-15E`).
fn azimuth_text(k: &str, v: &str, unit: AngleUnit) -> Result<f64, String> {
    parse_angle(v, unit)
        .or_else(|| civil_engine::parcel::bearing::parse(v))
        .map(civil_engine::survey::angles::norm)
        .ok_or_else(|| format!("{k}={v}: an azimuth ({}) or a bearing such as N45-30-15E", unit.token()))
}

/// `RD_TRAVERSE`'s typed arguments.
pub(super) struct TravArgs {
    pub(super) name: String,
    pub(super) from: Option<String>,
    pub(super) opts: Vec<(String, String)>,
}

impl TravArgs {
    fn get(&self, k: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(x, _)| x == k).map(|(_, v)| v.as_str())
    }
}

const TRAV_KEYS: &[&str] = &["COURSES", "CONTROL", "BS", "BSAZ", "CLOSE", "CLOSEBS", "CLOSEAZ", "UNIT", "KIND", "CR", "K", "SA", "SD", "DESC"];

pub(super) fn trav_args(args: &str) -> Result<TravArgs, String> {
    let (rest, mut from) = take_quoted_opt(args, "FROM");
    let (opts, hex, words) = split_args(&rest);
    if let Some(h) = hex {
        return Err(format!("#{h}: RD_TRAVERSE takes no pick"));
    }
    let mut out = Vec::new();
    for (k, v) in opts {
        if k == "FROM" {
            from = Some(v);
        } else if TRAV_KEYS.contains(&k.as_str()) {
            out.push((k, v));
        } else {
            return Err(format!("Unknown option '{k}' (FROM=, {})", TRAV_KEYS.iter().map(|k| format!("{k}=")).collect::<Vec<_>>().join(", ")));
        }
    }
    Ok(TravArgs { name: typed(&words), from, opts: out })
}

/// `CONTROL=name:x,y[,z];name:P<number>` (a COGO point). The typed
/// coordinates are x,y (easting first), as every typed point.
fn controls(v: &str, p: &Project) -> Result<Vec<Control>, String> {
    let mut out = Vec::new();
    let mut store = None;
    for item in v.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (name, rest) = item.split_once(':').ok_or_else(|| format!("CONTROL={item}: write name:x,y[,z] (easting first) or name:P<point number>"))?;
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("CONTROL={item}: the control needs a name"));
        }
        let rest = rest.trim();
        if let Some(num) = rest.strip_prefix(['P', 'p']).filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())) {
            let n: u32 = num.parse().map_err(|_| format!("CONTROL={item}: bad point number"))?;
            if store.is_none() {
                store = Some(p.points()?);
            }
            let pt = store.as_ref().expect("read").get(n).ok_or_else(|| format!("CONTROL={item}: there is no COGO point {n}"))?;
            out.push(Control { name: name.into(), n: pt.northing, e: pt.easting, z: pt.elevation, point: Some(n) });
            continue;
        }
        let v: Vec<f64> = rest.split(',').map(|x| number("CONTROL", x)).collect::<Result<_, _>>()?;
        if !(2..=3).contains(&v.len()) {
            return Err(format!("CONTROL={item}: write name:x,y[,z] (easting first)"));
        }
        out.push(Control { name: name.into(), n: v[1], e: v[0], z: v.get(2).copied(), point: None });
    }
    Ok(out)
}

/// `AZ[:target]` for BSAZ= and CLOSEAZ=.
fn az_ref(k: &str, v: &str, unit: AngleUnit, default_target: &str) -> Result<Reference, String> {
    let (az, target) = match v.split_once(':') {
        Some((a, t)) => (a, t.trim().to_owned()),
        None => (v, default_target.to_owned()),
    };
    Ok(Reference::Azimuth { az: azimuth_text(k, az, unit)?, name: target })
}

/// The traverse `RD_TRAVERSE` makes or changes (not saved), with notes.
pub(super) fn build(p: &Project, a: &TravArgs) -> Result<(Traverse, bool, Vec<String>), String> {
    if a.name.is_empty() {
        return Err("Name the traverse: RD_TRAVERSE <name> FROM=<csv> | COURSES=… (or no arguments for the dialog)".into());
    }
    if a.name.contains(['/', '\\', '=', '#', ';']) {
        return Err(format!("'{}': a traverse name has no / \\ = # or ;", a.name));
    }
    let existing = sv::find(&p.dir, &a.name).ok();
    let new = existing.is_none();
    let mut t = existing.unwrap_or_else(|| Traverse::new(&a.name));
    let mut notes = Vec::new();
    if let Some(v) = a.get("UNIT") {
        t.options.unit = AngleUnit::parse(v).ok_or_else(|| format!("UNIT={v}: DMS, DEG or GON"))?;
    }
    let unit = t.options.unit;
    let kind = match a.get("KIND") {
        Some(v) => HorizKind::parse(v).ok_or_else(|| format!("KIND={v}: ANGLE, DEFLECTION or AZIMUTH"))?,
        None => HorizKind::AngleRight,
    };
    if let Some(v) = a.get("CR") {
        t.options.curvature = yes_no("CR", v)?;
    }
    if let Some(v) = a.get("K") {
        let k = number("K", v)?;
        if !(0.0..1.0).contains(&k) {
            return Err(format!("K={v}: a refraction coefficient from 0 to under 1 (0.13 usual)"));
        }
        t.options.k = k;
    }
    if let Some(v) = a.get("SA") {
        let s = number("SA", v)?;
        if s <= 0.0 {
            return Err(format!("SA={v}: the angle standard deviation in seconds, above 0"));
        }
        t.options.sigma_angle = s;
    }
    if let Some(v) = a.get("SD") {
        let (mm, ppm) = match v.split_once(',') {
            Some((m, q)) => (number("SD", m)?, number("SD", q)?),
            None => (number("SD", v)?, t.options.sigma_dist_ppm),
        };
        if mm < 0.0 || ppm < 0.0 || mm + ppm <= 0.0 {
            return Err(format!("SD={v}: millimetres[,ppm], 0 or more, not both 0"));
        }
        t.options.sigma_dist_mm = mm;
        t.options.sigma_dist_ppm = ppm;
    }
    if let Some(v) = a.get("DESC") {
        t.description = typed(v);
    }
    if let Some(v) = a.get("CONTROL") {
        for c in controls(v, p)? {
            t.set_control(c);
        }
    }
    let closing_target = match (a.get("CLOSEBS"), a.get("CLOSEAZ")) {
        (Some(b), _) if b != "-" => b.to_owned(),
        (_, Some(z)) if z != "-" => z.split_once(':').map_or("CLOSE".to_owned(), |(_, t)| t.trim().to_owned()),
        _ => "CLOSE".to_owned(),
    };
    let import = match (&a.from, a.get("COURSES")) {
        (Some(_), Some(_)) => return Err("Give FROM= or COURSES=, not both".into()),
        (Some(f), None) => {
            let path = if std::path::Path::new(f).is_absolute() { std::path::PathBuf::from(f) } else { p.dir.join(f) };
            let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
            Some(fieldbook::parse_csv(&text, unit, kind, &closing_target).map_err(|e| format!("{}: {e}", path.display()))?)
        }
        (None, Some(c)) => Some(fieldbook::parse_courses(c, unit, kind, &closing_target)?),
        (None, None) => None,
    };
    if let Some(im) = import {
        notes.extend(im.warnings.iter().take(20).cloned());
        if im.warnings.len() > 20 {
            notes.push(format!("… and {} more warnings", im.warnings.len() - 20));
        }
        notes.push(format!("{}: {}, {}", im.format, plural(im.setups.len(), "setup"), plural(im.setups.iter().map(|s| s.observations.len()).sum::<usize>(), "observation")));
        t.setups = im.setups;
        t.result = None;
        if a.get("CLOSE").is_none() {
            t.close_point = match im.end {
                Some(e) => Some(e),
                None => auto_close(&t),
            };
        }
    }
    if new && t.setups.is_empty() {
        return Err(format!("'{}' is new: give its observations with FROM=<csv> or COURSES=station,angle,distance;…", a.name));
    }
    if let Some(v) = a.get("CLOSE") {
        t.close_point = (v != "-").then(|| v.to_owned());
    }
    match (a.get("BS"), a.get("BSAZ")) {
        (Some(_), Some(_)) => return Err("Give BS= or BSAZ=, not both".into()),
        (Some(b), None) => t.backsight = Some(Reference::Point { name: b.to_owned() }),
        (None, Some(z)) => {
            let target = t.setups.first().map(|s| s.backsight.clone()).unwrap_or_default();
            t.backsight = Some(az_ref("BSAZ", z, unit, &target)?);
        }
        (None, None) => {
            if t.backsight.is_none() {
                if let Some(b) = t.setups.first().map(|s| s.backsight.clone()).filter(|b| t.control(b).is_some()) {
                    t.backsight = Some(Reference::Point { name: b });
                }
            }
        }
    }
    // The start's backsight is named on its setup too (a loop reads it).
    if let (Some(r), Some(s)) = (&t.backsight, t.setups.first_mut()) {
        if s.backsight.is_empty() && !r.name().is_empty() {
            s.backsight = r.name().to_owned();
        }
    }
    match (a.get("CLOSEBS"), a.get("CLOSEAZ")) {
        (Some(_), Some(_)) => return Err("Give CLOSEBS= or CLOSEAZ=, not both".into()),
        (Some("-"), None) | (None, Some("-")) => t.close_reference = None,
        (Some(b), None) => t.close_reference = Some(Reference::Point { name: b.to_owned() }),
        (None, Some(z)) => t.close_reference = Some(az_ref("CLOSEAZ", z, unit, "CLOSE")?),
        (None, None) => {}
    }
    if let Err(e) = t.check() {
        notes.push(format!("not ready to adjust: {e}"));
    }
    Ok((t, new, notes))
}

/// The closing point a field book implies: the start again (a loop), a
/// control the last setup sights, or the last setup itself when it is a
/// control.
fn auto_close(t: &Traverse) -> Option<String> {
    let first = t.setups.first()?;
    let last = t.setups.last()?;
    if t.setups.len() < 2 {
        return None;
    }
    if last.observations.iter().any(|o| o.target.eq_ignore_ascii_case(&first.station)) {
        return Some(first.station.clone());
    }
    let skip = |n: &str| n.eq_ignore_ascii_case(&first.backsight) || t.close_reference.as_ref().is_some_and(|r| r.name().eq_ignore_ascii_case(n));
    if let Some(o) = last.observations.iter().find(|o| t.control(&o.target).is_some() && !skip(&o.target)) {
        return Some(o.target.clone());
    }
    t.control(&last.station).is_some().then(|| last.station.clone())
}

/// One line describing traverse `t`.
fn summary(t: &Traverse) -> String {
    let (all, side) = t.counts();
    let state = match &t.result {
        Some(a) => format!("adjusted by the {} ({}, {})", a.method.label(), a.precision_text(), a.date),
        None => "not adjusted".into(),
    };
    format!("{}: {}, {} ({}), {}; {state}", t.name, plural(t.setups.len(), "setup"), plural(all, "observation"), plural(side, "sideshot"), plural(t.controls.len(), "control"))
}

// ── RD_TRAVERSE ─────────────────────────────────────────────────────────

/// `RD_TRAVERSE <name> [FROM=<csv>] [COURSES=st,angle,dist[,za];…]
/// [CONTROL=name:x,y[,z];name:P<n>] [BS=<control>|BSAZ=<az>[:<target>]]
/// [CLOSE=<station>|-] [CLOSEBS=<control>|CLOSEAZ=<az>[:<target>]|-]
/// [UNIT=DMS|DEG|GON] [KIND=ANGLE|DEFLECTION|AZIMUTH] [CR=yes|no] [K=]
/// [SA=<″>] [SD=<mm>[,<ppm>]] [DESC=]`: makes or changes a traverse (see
/// [`build`]); bare, [`TraverseDialog`] asks.
pub fn trav_cmd(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(TraverseDialog::new(&p))));
            return Ok(());
        }
        let a = trav_args(args)?;
        let (t, new, notes) = build(&p, &a)?;
        let path = sv::save(&p.dir, &t)?;
        for n in &notes {
            host.push_output(&format!("  {n}"));
        }
        // Hunt 3: this read `traverse T1: … 1 control(s); not adjusted made (…)`.
        host.push_info(&format!("Civil-OCS: traverse {}: {} ({}).", if new { "made" } else { "changed" }, summary(&t), path.display()));
        Ok(())
    });
}

// ── RD_TRAVADJUST ───────────────────────────────────────────────────────

fn adjust_args(args: &str) -> Result<(String, Method, bool), String> {
    let (opts, hex, rest) = split_args(args);
    if let Some(h) = hex {
        return Err(format!("#{h}: name the traverse"));
    }
    let (mut method, mut balance) = (Method::Compass, true);
    for (k, v) in opts {
        match k.as_str() {
            "METHOD" => method = Method::parse(&v).ok_or_else(|| format!("METHOD={v}: COMPASS, TRANSIT, CRANDALL or LSQ"))?,
            "ANGLES" => {
                balance = match v.to_ascii_uppercase().as_str() {
                    "BALANCE" | "YES" => true,
                    "NONE" | "NO" | "HOLD" => false,
                    _ => return Err(format!("ANGLES={v}: BALANCE or NONE")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (METHOD=, ANGLES=)")),
        }
    }
    Ok((typed(&rest), method, balance))
}

/// `RD_TRAVADJUST <name> [METHOD=COMPASS|TRANSIT|CRANDALL|LSQ]
/// [ANGLES=BALANCE|NONE]`: reduces and adjusts the traverse and keeps the
/// result in its file; bare, [`AdjustDialog`] asks.
pub fn trav_adjust(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let d = AdjustDialog::new(&p).ok_or("The project has no traverses (make one with RD_TRAVERSE).")?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (name, method, balance) = adjust_args(args)?;
        let mut t = sv::find(&p.dir, &name)?;
        let a = adjust::adjust(&t, method, balance)?;
        let u = t.options.unit;
        host.push_output(&format!(
            "  angular misclosure {}{}",
            a.angular.map_or("none (no closing azimuth)".into(), |w| format!("{} over {}", format_small(w, u), plural(a.angles, "angle"))),
            if a.balanced { ", balanced" } else { "" }
        ));
        match a.linear {
            Some(f) => host.push_output(&format!("  linear misclosure {f:.4} m (N {:+.4}, E {:+.4}) in {:.3} m: precision {}", a.f_n.unwrap_or(0.0), a.f_e.unwrap_or(0.0), a.length, a.precision_text())),
            None => host.push_output("  open traverse: no linear misclosure"),
        }
        if let Some(fz) = a.f_z {
            host.push_output(&format!("  elevation misclosure {fz:+.4} m, spread by distance"));
        }
        if let Some(s0) = a.sigma0 {
            host.push_output(&format!("  least squares: σ0 {s0:.3}, {} of freedom", plural(a.redundancy, "degree")));
        }
        for n in &a.notes {
            host.push_output(&format!("  {n}"));
        }
        let (method, prec, sides) = (a.method.label(), a.precision_text(), a.sideshots.len());
        t.result = Some(a);
        sv::save(&p.dir, &t)?;
        let again = if t.written.is_empty() { String::new() } else { " RD_TRAVPOINTS again to update its COGO points.".into() };
        host.push_info(&say_the_buttons(&format!("Civil-OCS: traverse '{}' adjusted by the {method} (precision {prec}; {}).{again}", t.name, plural(sides, "sideshot"))));
        Ok(())
    });
}

// ── RD_TRAVPOINTS ───────────────────────────────────────────────────────

/// `RD_TRAVPOINTS <name> [N=<first number>] [WHAT=ALL|STATIONS|SIDESHOTS]
/// [GROUP=<point group>] [DESC=<station description>]`: the adjusted
/// stations (not the controls) and the sideshots as COGO points numbered
/// from N=. A number already used by another point is refused; the points
/// this traverse wrote before are rewritten in place (unless locked, which
/// is refused) and any it no longer has are removed.
pub fn trav_points(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_TRAVPOINTS")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the traverse"));
        }
        let get = |k: &str| opts.iter().rev().find(|(x, _)| x == k).map(|(_, v)| v.clone());
        if let Some((k, _)) = opts.iter().find(|(k, _)| !["N", "WHAT", "GROUP", "DESC"].contains(&k.as_str())) {
            return Err(format!("Unknown option '{k}' (N=, WHAT=, GROUP=, DESC=)"));
        }
        let name = typed(&rest);
        if name.is_empty() {
            return Err("Name the traverse: RD_TRAVPOINTS <name> [N=<first number>]".into());
        }
        let mut t = sv::find(&p.dir, &name)?;
        let a = t.result.clone().ok_or_else(|| format!("'{}' is not adjusted yet: run RD_TRAVADJUST {} first", t.name, t.name.replace(' ', "_")))?;
        let (stations, sides) = match get("WHAT").map(|w| w.to_ascii_uppercase()).as_deref() {
            None | Some("ALL") => (true, true),
            Some("STATIONS") => (true, false),
            Some("SIDESHOTS") => (false, true),
            Some(w) => return Err(format!("WHAT={w}: ALL, STATIONS or SIDESHOTS")),
        };
        let sta_desc = get("DESC").map(|d| typed(&d)).unwrap_or_else(|| "TRAV".into());
        let mut store = p.points()?;
        let first = match get("N") {
            Some(v) => v.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("N={v}: a point number above 0"))?,
            None => t.written.iter().copied().min().unwrap_or_else(|| store.next_start()),
        };
        // The points: stations in order (once each, not the controls), then
        // the sideshots.
        let mut pts: Vec<civil_engine::points::CogoPoint> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if stations {
            for s in a.stations.iter().filter(|s| !s.control) {
                if seen.insert(s.name.to_lowercase()) {
                    pts.push(civil_engine::points::CogoPoint { number: 0, name: Some(s.name.clone()), northing: s.n, easting: s.e, elevation: s.z, desc: sta_desc.clone(), layer: None });
                }
            }
        }
        if sides {
            for s in &a.sideshots {
                pts.push(civil_engine::points::CogoPoint { number: 0, name: Some(s.target.clone()), northing: s.n, easting: s.e, elevation: s.z, desc: s.desc.clone(), layer: None });
            }
        }
        if pts.is_empty() {
            return Err(format!("'{}' has no {} to write", t.name, if stations && !sides { "stations other than controls" } else { "points" }));
        }
        let numbers: Vec<u32> = (0..pts.len() as u32).map(|k| first.checked_add(k).ok_or("N= is too large")).collect::<Result<_, _>>()?;
        for n in &numbers {
            if store.get(*n).is_some() {
                if store.is_locked(*n) {
                    return Err(format!("Point {n} is locked: unlock it (RD_POINTLOCK) or pick another N="));
                }
                if !t.written.contains(n) {
                    return Err(format!("Point {n} already exists (not from this traverse): pick another N= (the next free is {}) or delete it", store.next_start()));
                }
            }
        }
        let gone: Vec<u32> = t.written.iter().copied().filter(|n| !numbers.contains(n) && store.get(*n).is_some()).collect();
        if let Some(n) = gone.iter().find(|n| store.is_locked(**n)) {
            return Err(format!("Point {n} (written by this traverse before) is locked: unlock it or keep N= so it is rewritten"));
        }
        let before = store.clone();
        let mut fresh = Vec::new();
        for (mut pt, n) in pts.into_iter().zip(numbers.iter().copied()) {
            pt.number = n;
            match store.points.iter_mut().find(|q| q.number == n) {
                Some(q) => {
                    q.name = pt.name;
                    q.northing = pt.northing;
                    q.easting = pt.easting;
                    q.elevation = pt.elevation;
                    q.desc = pt.desc;
                }
                None => fresh.push(pt),
            }
        }
        store.delete(&gone);
        let (added, _) = store.add(fresh, get("GROUP").map(|g| typed(&g)).as_deref());
        if let Some(g) = get("GROUP").map(|g| typed(&g)) {
            if let Some(i) = store.stored_group_index(&g) {
                for n in &numbers {
                    if !store.groups[i].points.contains(n) {
                        store.groups[i].points.push(*n);
                    }
                }
            }
        }
        super::points::key_groups(host, &p, &mut store, &added);
        p.commit_points(&store)?;
        t.written = numbers.clone();
        sv::save(&p.dir, &t)?;
        host.push_undo(&undo_cmd("RD_TRAVPOINTS"));
        super::points::draw_points(host, &p, &store, &before.points)?;
        after_points(host, &p, &before, &store, &numbers, None);
        super::profile::refresh_point_views(host, &p, Some(&numbers), None);
        host.bump_geometry();
        host.set_dirty();
        let removed = if gone.is_empty() { String::new() } else { format!("; {} removed", plural(gone.len(), "old point")) };
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: traverse '{}': points {}–{} written ({} new, {} rewritten){removed}. Description keys and RD_FIGURES apply to them.",
            t.name,
            numbers[0],
            numbers[numbers.len() - 1],
            added.len(),
            numbers.len() - added.len()
        )));
        Ok(())
    });
}

// ── RD_TRAVREPORT ───────────────────────────────────────────────────────

/// The traverses a `name | *` argument means.
fn named_or_all(p: &Project, rest: &str, cmd: &str) -> Result<Vec<Traverse>, String> {
    let name = typed(rest);
    if name.is_empty() || name == "*" {
        let all = sv::all(&p.dir);
        if all.is_empty() {
            return Err("The project has no traverses (make one with RD_TRAVERSE).".into());
        }
        if name.is_empty() && all.len() > 1 {
            return Err(format!("Name the traverse ({cmd} <name> or *; traverses: {})", all.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
        return Ok(all);
    }
    Ok(vec![sv::find(&p.dir, &name)?])
}

/// `RD_TRAVREPORT <name>|* [OUT=both|csv|html]`: the observations, reduced
/// courses, adjustment, adjusted stations, least squares residuals and
/// sideshots reports in `reports/`.
pub fn trav_report(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the traverse"));
        }
        let mut out = Output::Both;
        for (k, v) in &opts {
            match k.as_str() {
                "OUT" => out = Output::parse(v)?,
                _ => return Err(format!("Unknown option '{k}' (OUT=)")),
            }
        }
        let mut written = Vec::new();
        let list = named_or_all(&p, &rest, "RD_TRAVREPORT")?;
        for t in &list {
            let stem = |s: &str| format!("{}_{s}", t.name);
            written.push(rptout::write(&p, &stem("TravObservations"), &sv::survey_out::observations(&p.name, t), out)?.text());
            match sv::reduce::reduce(t, t.result.as_ref().is_none_or(|a| a.balanced)) {
                Ok(r) => written.push(rptout::write(&p, &stem("TravCourses"), &sv::survey_out::courses(&p.name, t, &r), out)?.text()),
                Err(e) => host.push_output(&format!("  {}: no reduced courses ({e})", t.name)),
            }
            match &t.result {
                Some(a) => {
                    written.push(rptout::write(&p, &stem("TravAdjustment"), &sv::survey_out::adjustment(&p.name, t, a), out)?.text());
                    written.push(rptout::write(&p, &stem("TravStations"), &sv::survey_out::stations(&p.name, t, a), out)?.text());
                    written.push(rptout::write(&p, &stem("TravSideshots"), &sv::survey_out::sideshots(&p.name, t, a), out)?.text());
                    if a.method == Method::Lsq {
                        written.push(rptout::write(&p, &stem("TravResiduals"), &sv::survey_out::residuals(&p.name, t, a), out)?.text());
                    }
                }
                None => host.push_output(&name_the_buttons(&format!("  {}: not adjusted, so no adjustment report (RD_TRAVADJUST)", t.name))),
            }
        }
        for w in &written {
            host.push_output(&format!("  {w}"));
        }
        host.push_info(&format!("Civil-OCS: traverse reports of {} written ({}).", plural(list.len(), "traverse"), plural(written.len(), "file set")));
        Ok(())
    });
}

// ── RD_TRAVDRAW ─────────────────────────────────────────────────────────

/// The drawing of traverse `t`: its courses as one polyline on
/// `C-SURV-TRAV`, a triangle and the name at each station on
/// `C-SURV-SETUP`. From the adjustment, else the unadjusted coordinates
/// (`false` in the second value).
pub(crate) fn trav_entities(t: &Traverse, h: f64) -> Result<(Vec<EntityType>, bool), String> {
    let (a, adjusted) = match &t.result {
        Some(a) => (a.clone(), true),
        None => (adjust::adjust(t, Method::Compass, true)?, false),
    };
    let pts: Vec<(f64, f64)> = a.stations.iter().map(|s| if adjusted { (s.e, s.n) } else { (s.raw_e, s.raw_n) }).collect();
    let mut out = Vec::new();
    let mut pl = LwPolyline::new();
    for (x, y) in &pts {
        pl.add_point(Vector2::new(*x, *y));
    }
    pl.common.layer = LAYER_SURV_TRAV.into();
    out.push(EntityType::LwPolyline(pl));
    let mut seen = std::collections::HashSet::new();
    for (s, (x, y)) in a.stations.iter().zip(&pts) {
        if !seen.insert(s.name.to_lowercase()) {
            continue;
        }
        let r = h * 0.8;
        let mut tri = LwPolyline::new();
        for k in 0..3 {
            let ang = std::f64::consts::FRAC_PI_2 + k as f64 * std::f64::consts::TAU / 3.0;
            tri.add_point(Vector2::new(x + r * ang.cos(), y + r * ang.sin()));
        }
        tri.is_closed = true;
        tri.common.layer = LAYER_SURV_SETUP.into();
        out.push(EntityType::LwPolyline(tri));
        let mut txt = Text::with_value(s.name.clone(), Vector3::new(x + r * 1.2, y + r * 0.6, 0.0)).with_height(h);
        txt.common.layer = LAYER_SURV_SETUP.into();
        out.push(EntityType::Text(txt));
    }
    Ok((out, adjusted))
}

pub(super) fn draw_traverse(host: &mut dyn HostApi, p: &Project, t: &Traverse) -> Result<(usize, bool), String> {
    draw::ensure_layers(host);
    let tg = tag(&t.name);
    draw::erase_tagged(host, &[LAYER_SURV_TRAV, LAYER_SURV_SETUP], &tg);
    let (ents, adjusted) = trav_entities(t, p.label_set().text_height)?;
    Ok((draw::add_tagged(host, ents, &tg), adjusted))
}

/// `RD_TRAVDRAW <name>|*`: draws (or redraws) the traverse lines and
/// setups, from the adjusted coordinates when it is adjusted. One undo
/// group.
pub fn trav_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (RD_TRAVDRAW <name>|*)"));
        }
        if let Some(h) = hex {
            return Err(format!("#{h}: name the traverse"));
        }
        let list = named_or_all(&p, &rest, "RD_TRAVDRAW")?;
        host.push_undo(&undo_cmd("RD_TRAVDRAW"));
        let mut lines = Vec::new();
        for t in &list {
            let (n, adjusted) = draw_traverse(host, &p, t)?;
            lines.push(format!("{} ({n_entities}{})", t.name, if adjusted { "" } else { ", unadjusted" }, n_entities = plural(n, "entity")));
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: drew {} {} on {LAYER_SURV_TRAV} and {LAYER_SURV_SETUP}.", one_or(lines.len(), "traverse", "traverses"), lines.join(", ")));
        Ok(())
    });
}

// ── RD_TRAVLIST / RD_TRAVDELETE ─────────────────────────────────────────

/// `RD_TRAVLIST`: each traverse with its setups, observations, closure and
/// the points it wrote.
pub fn trav_list(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if !args.trim().is_empty() {
            return Err("RD_TRAVLIST takes no arguments".into());
        }
        let all = sv::all(&p.dir);
        if all.is_empty() {
            host.push_info(&say_the_buttons(&format!("Civil-OCS: project '{}' has no traverses. Make one with RD_TRAVERSE.", p.name)));
            return Ok(());
        }
        for t in &all {
            host.push_output(&format!("  {}", summary(t)));
            if !t.written.is_empty() {
                host.push_output(&format!("    COGO points {}–{}", t.written.iter().min().unwrap_or(&0), t.written.iter().max().unwrap_or(&0)));
            }
        }
        host.push_info(&format!("Civil-OCS: {} in project '{}'.", plural(all.len(), "traverse"), p.name));
        Ok(())
    });
}

/// `RD_TRAVDELETE <name>`: erases the traverse's drawing and moves its file
/// to `survey/deleted/`. COGO points it wrote stay.
pub fn trav_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_TRAVDELETE")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (opts, _, rest) = split_args(args);
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (RD_TRAVDELETE <name>)"));
        }
        let name = typed(&rest);
        if name.is_empty() {
            return Err("Name the traverse: RD_TRAVDELETE <name>".into());
        }
        let t = sv::find(&p.dir, &name)?;
        host.push_undo(&undo_cmd("RD_TRAVDELETE"));
        let n = draw::erase_tagged(host, &[LAYER_SURV_TRAV, LAYER_SURV_SETUP], &tag(&t.name));
        sv::delete(&p.dir, &t.name)?;
        host.bump_geometry();
        host.set_dirty();
        let pts = if t.written.is_empty() { String::new() } else { format!("; its {} {}", plural(t.written.len(), "COGO point"), one_or(t.written.len(), "stays", "stay")) };
        host.push_info(&format!("Civil-OCS: traverse '{}' deleted ({n_drawn_entities} erased){pts}.", t.name, n_drawn_entities = plural(n, "drawn entity")));
        Ok(())
    });
}

// ── Dialogs ─────────────────────────────────────────────────────────────

type Values = std::collections::HashMap<String, DialogValue>;

fn d_text(v: &Values, id: &str) -> String {
    match v.get(id) {
        Some(DialogValue::Text(t)) => t.trim().to_owned(),
        Some(DialogValue::Number(x)) => x.to_string(),
        _ => String::new(),
    }
}

fn d_choice(v: &Values, id: &str, len: usize, old: usize) -> usize {
    match v.get(id) {
        Some(DialogValue::Choice { index, .. }) if *index < len => *index,
        _ => old,
    }
}

fn d_tick(v: &Values, id: &str) -> bool {
    matches!(v.get(id), Some(DialogValue::Bool(true)))
}

fn tx(id: &str, label: &str, default: &str) -> DialogControl {
    DialogControl::Text { id: id.into(), label: label.into(), default: default.into() }
}

fn info(text: String) -> DialogControl {
    DialogControl::InfoText { text, align_h: None }
}

/// One word the typed line carries: no spaces, `=` or `#`.
fn word(what: &str, v: &str) -> Result<String, String> {
    if v.split_whitespace().count() > 1 || v.contains(['=', '#']) {
        return Err(format!("{what} '{v}': one value, no spaces, = or #"));
    }
    Ok(v.to_owned())
}

pub(super) const SOURCES: [&str; 3] = ["Keep its observations", "Import a CSV file (field book or course table)", "Type the courses"];

/// `RD_TRAVERSE`'s page dialog. Page 1: the traverse (new or saved), where
/// the observations come from, the angle unit and reading. Page 2: the
/// controls, the start's backsight, the closure, curvature and refraction
/// and the least squares standard deviations. OK builds the typed line,
/// builds the traverse from it as the command would (not saved) and
/// dispatches it; a problem reopens the page with the message.
pub(super) struct TraverseDialog {
    project: Project,
    pub(super) names: Vec<String>,
    pub(super) page: usize,
    /// 0 new; i: names[i - 1].
    pub(super) pick: usize,
    pub(super) name: String,
    pub(super) source: usize,
    pub(super) file: String,
    pub(super) courses: String,
    pub(super) unit: usize,
    pub(super) kind: usize,
    pub(super) controls: String,
    pub(super) bs: String,
    pub(super) bsaz: String,
    pub(super) close: String,
    pub(super) closebs: String,
    pub(super) closeaz: String,
    pub(super) cr: bool,
    pub(super) k: String,
    pub(super) sa: String,
    pub(super) sd: String,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
}

impl TraverseDialog {
    pub(super) fn new(p: &Project) -> Self {
        let names = sv::names(&p.dir);
        let name = (1..).map(|k| format!("Traverse {k}")).find(|n| !names.iter().any(|x| x.eq_ignore_ascii_case(n))).expect("a free name");
        Self {
            project: p.clone(),
            names,
            page: 1,
            pick: 0,
            name,
            source: 1,
            file: String::new(),
            courses: String::new(),
            unit: 0,
            kind: 0,
            controls: String::new(),
            bs: String::new(),
            bsaz: String::new(),
            close: String::new(),
            closebs: String::new(),
            closeaz: String::new(),
            cr: false,
            k: "0.13".into(),
            sa: "5".into(),
            sd: "5,5".into(),
            error: None,
            closed: false,
        }
    }

    /// Fill page 2 from saved traverse `t`.
    fn load(&mut self, t: &Traverse) {
        let u = t.options.unit;
        self.unit = AngleUnit::ALL.iter().position(|x| *x == u).unwrap_or(0);
        self.controls = t
            .controls
            .iter()
            .map(|c| match c.point {
                Some(n) => format!("{}:P{n}", c.name),
                None => format!("{}:{},{}{}", c.name, c.e, c.n, c.z.map(|z| format!(",{z}")).unwrap_or_default()),
            })
            .collect::<Vec<_>>()
            .join(";");
        let az = |a: f64| format!("{:.6}", a.to_degrees() / if u == AngleUnit::Gon { 0.9 } else { 1.0 });
        let az_text = |a: f64| if u == AngleUnit::Dms { civil_engine::parcel::bearing::azimuth_text(a).replace(['°', '\''], "-").replace('"', "") } else { az(a) };
        (self.bs, self.bsaz) = match &t.backsight {
            Some(Reference::Point { name }) => (name.clone(), String::new()),
            Some(Reference::Azimuth { az, name }) => (String::new(), format!("{}{}", az_text(*az), if name.is_empty() { String::new() } else { format!(":{name}") })),
            None => (String::new(), String::new()),
        };
        self.close = t.close_point.clone().unwrap_or_default();
        (self.closebs, self.closeaz) = match &t.close_reference {
            Some(Reference::Point { name }) => (name.clone(), String::new()),
            Some(Reference::Azimuth { az, name }) => (String::new(), format!("{}:{name}", az_text(*az))),
            None => (String::new(), String::new()),
        };
        self.cr = t.options.curvature;
        self.k = t.options.k.to_string();
        self.sa = t.options.sigma_angle.to_string();
        self.sd = format!("{},{}", t.options.sigma_dist_mm, t.options.sigma_dist_ppm);
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Create Traverse").width(640.0);
        d = d.with_control(info(format!("Page {} of 2: {}.", self.page, if self.page == 1 { "traverse and observations" } else { "controls and closure" })));
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        if self.page == 1 {
            let mut names = vec!["New traverse".to_owned()];
            names.extend(self.names.iter().cloned());
            d.with_control(DialogControl::Choice { id: "trav".into(), label: "Traverse:".into(), options: names, default_index: self.pick })
                .with_control(tx("name", "Name (a new traverse):", &self.name))
                .with_control(DialogControl::Choice { id: "source".into(), label: "Observations:".into(), options: SOURCES.iter().map(|s| s.to_string()).collect(), default_index: self.source })
                .with_control(tx("file", "CSV file (in the project folder, or a full path):", &self.file))
                .with_control(info("Field book columns: setup, bs, fs, ha, za, sd, hi, ht, desc. Course table: station, angle, distance [, za, hi, ht, desc]. Typed courses: station,angle,distance;… ending with the end station.".into()))
                .with_control(tx("courses", "Courses:", &self.courses))
                .with_control(DialogControl::Choice { id: "unit".into(), label: "Angles:".into(), options: AngleUnit::ALL.iter().map(|u| u.label().to_owned()).collect(), default_index: self.unit })
                .with_control(DialogControl::Choice { id: "kind".into(), label: "Horizontal readings:".into(), options: HorizKind::ALL.iter().map(|k| k.label().to_owned()).collect(), default_index: self.kind })
                .submit_label("Next")
        } else {
            d.with_control(info("Controls: name:x,y[,z] (easting first) or name:P<COGO point number>, separated by ;".into()))
                .with_control(tx("controls", "Controls:", &self.controls))
                .with_control(DialogControl::row(vec![tx("bs", "Start backsight control:", &self.bs), tx("bsaz", "or its azimuth[:target]:", &self.bsaz)]))
                .with_control(tx("close", "Closing point (blank: as read; - for none):", &self.close))
                .with_control(DialogControl::row(vec![tx("closebs", "Closing backsight control:", &self.closebs), tx("closeaz", "or azimuth[:target]:", &self.closeaz)]))
                .with_control(DialogControl::Checkbox { id: "cr".into(), label: "Curvature and refraction on the height differences".into(), default: self.cr })
                .with_control(DialogControl::row(vec![tx("k", "k:", &self.k), tx("sa", "σ angle (\"):", &self.sa), tx("sd", "σ distance (mm,ppm):", &self.sd)]))
                .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to page 1 instead".into(), default: false })
                .submit_label("Save")
        }
    }

    pub(super) fn line(&self) -> Result<String, String> {
        let name = if self.pick == 0 { self.name.clone() } else { self.names[self.pick - 1].clone() };
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != name || name.contains(['_', '=', '#']) || name.is_empty() {
            return Err(format!("'{name}': a name the typed line carries (single spaces, no _, = or #)"));
        }
        let mut w = vec!["RD_TRAVERSE".to_owned(), name.replace(' ', "_")];
        match self.source {
            1 => {
                if self.file.is_empty() {
                    return Err("Give the CSV file".into());
                }
                if self.file.contains('"') {
                    return Err("The file name has a \"".into());
                }
                w.push(format!("FROM=\"{}\"", self.file));
            }
            2 => {
                if self.courses.is_empty() {
                    return Err("Type the courses".into());
                }
                w.push(format!("COURSES={}", word("Courses", &self.courses.replace(' ', ""))?));
            }
            _ => {}
        }
        w.push(format!("UNIT={}", AngleUnit::ALL[self.unit].token()));
        w.push(format!("KIND={}", HorizKind::ALL[self.kind].token()));
        if self.page == 2 {
            for (k, what, v) in [
                ("CONTROL", "Controls", &self.controls),
                ("BS", "Backsight", &self.bs),
                ("BSAZ", "Backsight azimuth", &self.bsaz),
                ("CLOSE", "Closing point", &self.close),
                ("CLOSEBS", "Closing backsight", &self.closebs),
                ("CLOSEAZ", "Closing azimuth", &self.closeaz),
                ("K", "k", &self.k),
                ("SA", "σ angle", &self.sa),
                ("SD", "σ distance", &self.sd),
            ] {
                if !v.is_empty() {
                    w.push(format!("{k}={}", word(what, &v.replace(' ', ""))?));
                }
            }
            w.push(format!("CR={}", if self.cr { "yes" } else { "no" }));
        }
        Ok(w.join(" "))
    }

    /// Take a page; `Ok(None)` next page, `Ok(Some)` the line.
    pub(super) fn take(&mut self, v: &Values) -> Result<Option<String>, String> {
        if self.page == 1 {
            self.pick = d_choice(v, "trav", self.names.len() + 1, self.pick);
            self.name = d_text(v, "name");
            self.source = d_choice(v, "source", SOURCES.len(), self.source);
            self.file = d_text(v, "file");
            self.courses = d_text(v, "courses");
            self.unit = d_choice(v, "unit", AngleUnit::ALL.len(), self.unit);
            self.kind = d_choice(v, "kind", HorizKind::ALL.len(), self.kind);
            if self.pick == 0 {
                if self.names.iter().any(|n| n.eq_ignore_ascii_case(&self.name)) {
                    return Err(format!("'{}' already exists: pick it in the list", self.name));
                }
                if self.source == 0 {
                    return Err("A new traverse needs its observations: import a file or type the courses".into());
                }
            } else if let Ok(t) = sv::find(&self.project.dir, &self.names[self.pick - 1]) {
                let unit = self.unit;
                self.load(&t);
                self.unit = unit;
            }
            // The observations are read now, so a bad file says so here.
            let a = trav_args(self.line()?.strip_prefix("RD_TRAVERSE").unwrap_or_default())?;
            let (t, _, _) = build(&self.project, &a)?;
            if self.pick == 0 {
                // Page 2 starts from what the file implies.
                let unit = self.unit;
                self.load(&t);
                self.unit = unit;
            }
            self.page = 2;
            return Ok(None);
        }
        self.controls = d_text(v, "controls");
        self.bs = d_text(v, "bs");
        self.bsaz = d_text(v, "bsaz");
        self.close = d_text(v, "close");
        self.closebs = d_text(v, "closebs");
        self.closeaz = d_text(v, "closeaz");
        self.cr = d_tick(v, "cr");
        self.k = d_text(v, "k");
        self.sa = d_text(v, "sa");
        self.sd = d_text(v, "sd");
        if !self.bs.is_empty() && !self.bsaz.is_empty() {
            return Err("Give the backsight control or its azimuth, not both".into());
        }
        if !self.closebs.is_empty() && !self.closeaz.is_empty() {
            return Err("Give the closing backsight control or its azimuth, not both".into());
        }
        let line = self.line()?;
        let a = trav_args(line.strip_prefix("RD_TRAVERSE").unwrap_or_default())?;
        let (t, _, _) = build(&self.project, &a)?;
        t.check()?;
        sv::reduce::reduce(&t, true)?;
        Ok(Some(line))
    }
}

impl InteractiveCommand for TraverseDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_TRAVERSE  {e}. Fix the values:"),
            None => "RD_TRAVERSE  Traverse:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        if self.page == 2 && d_tick(&values, "back") {
            self.page = 1;
            self.error = None;
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Ok(None) => {
                self.error = None;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// `RD_TRAVADJUST`'s dialog: the traverse, the method and the angular
/// balance. OK adjusts as a trial and dispatches the typed line; a refusal
/// reopens it with the message.
pub(super) struct AdjustDialog {
    list: Vec<Traverse>,
    pub(super) pick: usize,
    pub(super) method: usize,
    pub(super) balance: bool,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
}

impl AdjustDialog {
    pub(super) fn new(p: &Project) -> Option<Self> {
        let list = sv::all(&p.dir);
        let method = list.first().and_then(|t| t.result.as_ref()).map_or(0, |a| Method::ALL.iter().position(|m| *m == a.method).unwrap_or(0));
        (!list.is_empty()).then(|| Self { list, pick: 0, method, balance: true, error: None, closed: false })
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Adjust Traverse").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        d.with_control(DialogControl::Choice { id: "trav".into(), label: "Traverse:".into(), options: self.list.iter().map(summary).collect(), default_index: self.pick })
            .with_control(DialogControl::Choice { id: "method".into(), label: "Method:".into(), options: Method::ALL.iter().map(|m| m.label().to_owned()).collect(), default_index: self.method })
            .with_control(DialogControl::Checkbox { id: "balance".into(), label: "Balance the angles first (equal parts per angle)".into(), default: self.balance })
            .submit_label("Adjust")
    }

    pub(super) fn take(&mut self, v: &Values) -> Result<String, String> {
        self.pick = d_choice(v, "trav", self.list.len(), self.pick);
        self.method = d_choice(v, "method", Method::ALL.len(), self.method);
        self.balance = d_tick(v, "balance");
        let t = &self.list[self.pick];
        let name = t.name.replace(' ', "_");
        if t.name.contains('_') || t.name.split_whitespace().collect::<Vec<_>>().join(" ") != t.name {
            return Err(format!("'{}': the typed line can't carry this name (rename the file's traverse)", t.name));
        }
        let m = Method::ALL[self.method];
        adjust::adjust(t, m, self.balance)?;
        Ok(format!("RD_TRAVADJUST {name} METHOD={} ANGLES={}", m.token(), if self.balance { "BALANCE" } else { "NONE" }))
    }
}

impl InteractiveCommand for AdjustDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_TRAVADJUST  {e}. Fix the values:"),
            None => "RD_TRAVADJUST  Adjust traverse:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
#[path = "survey_tests.rs"]
mod tests;
