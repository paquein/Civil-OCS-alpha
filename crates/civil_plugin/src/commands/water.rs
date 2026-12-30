// SPDX-License-Identifier: GPL-3.0-or-later
//! Water (pressure) networks (U2), typed commands on a KIND=WATER pipe
//! network (made and laid out by `RD_PIPENET`):
//! - `RD_WATERDEMAND`: node demands, demand patterns and the scenario
//!   factors;
//! - `RD_WATERSOURCE`: reservoirs, tanks and pumps;
//! - `RD_WATERFIT`: fittings, valves and hydrants at a node, or at a
//!   distance along a pipe or a station of the network's alignment (the
//!   pipe is split there);
//! - `RD_WATERLOWER`: lower (or raise) a pipe over a range with bends at
//!   each end;
//! - `RD_WATERRUN`: the steady-state analysis (gradient method) of a
//!   scenario, its checks, reports and drawing.
//!
//! Every edit re-lays the pipes not locked, saves the network and redraws
//! it as the pipe network commands do. See
//! [`civil_engine::hydraulics::waternet`] and
//! [`civil_engine::hydraulics::water`].

use super::pipes::{num, positive, refresh, save_and_draw, take, which_net, Ground};
use super::*;
use civil_engine::hydraulics::pipenet::{self, PipeNetwork};
use civil_engine::hydraulics::water::{HeadLoss, PumpCurve};
use civil_engine::hydraulics::water_out;
use civil_engine::hydraulics::waternet::{self, Fitting, Lower, Pattern, RunOptions, Scenario, Source, WaterNode};

fn not_negative(k: &str, v: &str) -> Result<f64, String> {
    let x = num(k, v)?;
    if x >= 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs a number of 0 or more")) }
}

/// A water network by name (refused for gravity kinds).
fn water_net(p: &Project, rest: &str, command: &str) -> Result<(String, PipeNetwork), String> {
    let (real, net) = which_net(p, rest, command)?;
    if net.kind.gravity() {
        return Err(format!("'{real}' is a {} network: {command} works on water networks (RD_PIPENET <name> KIND=WATER)", net.kind.label()));
    }
    Ok((real, net))
}

/// Node `id` of `net` (its index), or why not.
fn node(net: &PipeNetwork, real: &str, id: &str) -> Result<usize, String> {
    net.struct_index(id).ok_or_else(|| format!("No node '{id}' in '{real}' ({})", net.structures.iter().map(|s| s.id.as_str()).take(20).collect::<Vec<_>>().join(", ")))
}

/// `a,b,c` node ids.
fn nodes(net: &PipeNetwork, real: &str, v: &str) -> Result<Vec<usize>, String> {
    v.split(',').filter(|s| !s.trim().is_empty()).map(|id| node(net, real, id.trim())).collect()
}

fn water_mut(net: &mut PipeNetwork, k: usize) -> &mut WaterNode {
    net.structures[k].water.get_or_insert_with(WaterNode::default)
}

/// Re-lay, save and redraw; the message tail.
fn finish(host: &mut dyn HostApi, p: &Project, real: &str, net: &mut PipeNetwork, undo: &str) -> Result<String, String> {
    let notes = refresh(p, net)?;
    for n in &notes {
        host.push_output(&format!("  {n}"));
    }
    save_and_draw(host, p, real, net, None, true, undo)
}

/// `RD_WATERDEMAND <network> AT=<node>[,…] Q=<l/s> [PATTERN=<name>|-]
/// [FIRE=<l/s>]`, `… PATTERN=<name> FACTORS=<f>,…`, `… MAXDAY= PEAKHOUR=`,
/// `… LIST`, `… CLEAR`.
pub fn water_demand(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_WATERDEMAND")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let names = pipenet::network_names(&p.dir);
        let (rest, list) = split_flag(&rest, "LIST", names.iter().map(String::as_str));
        let (rest, clear) = split_flag(&rest, "CLEAR", names.iter().map(String::as_str));
        let (real, mut net) = water_net(&p, &rest, "RD_WATERDEMAND")?;
        if list {
            let w = waternet::setup(&net);
            host.push_output(&format!("  Factors: maximum day ×{}, peak hour ×{}.", w.max_day, w.peak_hour));
            for pt in &w.patterns {
                host.push_output(&format!("  Pattern {}: {}", pt.name, pt.factors.iter().map(|f| format!("{f}")).collect::<Vec<_>>().join(", ")));
            }
            let mut total = 0.0;
            for s in &net.structures {
                let Some(n) = &s.water else { continue };
                if n.demand != 0.0 || n.fire_flow > 0.0 {
                    total += n.demand;
                    host.push_output(&format!("  {}: {:.3} l/s{}{}", s.id, n.demand * 1000.0, if n.pattern.is_empty() { String::new() } else { format!(" × pattern {}", n.pattern) }, if n.fire_flow > 0.0 { format!(", fire flow {:.1} l/s", n.fire_flow * 1000.0) } else { String::new() }));
                }
            }
            host.push_info(&format!("Civil-OCS: demands of '{real}': {:.3} l/s in all (average day).", total * 1000.0));
            return Ok(());
        }
        let mut said = Vec::new();
        if clear {
            for s in &mut net.structures {
                if let Some(n) = &mut s.water {
                    n.demand = 0.0;
                    n.pattern.clear();
                }
            }
            said.push("every demand cleared".to_owned());
        }
        // Pattern definition: PATTERN= with FACTORS= and no AT=.
        if let Some(f) = take(&mut opts, "FACTORS") {
            let name = take(&mut opts, "PATTERN").ok_or("FACTORS= goes with PATTERN=<name> (the pattern it defines)")?.replace('_', " ");
            let factors: Vec<f64> = f.split(',').map(|x| not_negative("FACTORS", x)).collect::<Result<_, _>>()?;
            if factors.is_empty() {
                return Err("FACTORS= needs one multiplier or more".into());
            }
            let w = net.water.get_or_insert_with(Default::default);
            match w.patterns.iter_mut().find(|p| p.name.eq_ignore_ascii_case(&name)) {
                Some(pt) => pt.factors = factors,
                None => w.patterns.push(Pattern { name: name.clone(), factors }),
            }
            said.push(format!("pattern {name}"));
        }
        let mut at: Option<Vec<usize>> = None;
        for (k, v) in &opts {
            match k.as_str() {
                "AT" => at = Some(nodes(&net, &real, v)?),
                "Q" | "PATTERN" | "FIRE" => {
                    let ks = at.clone().ok_or_else(|| format!("{k}= follows AT=<node>[,<node>…]"))?;
                    for &n in &ks {
                        match k.as_str() {
                            "Q" => water_mut(&mut net, n).demand = num(k, v)? / 1000.0,
                            "FIRE" => water_mut(&mut net, n).fire_flow = not_negative(k, v)? / 1000.0,
                            _ => {
                                let name = if matches!(v.trim(), "-" | "none" | "off" | "") { String::new() } else { v.replace('_', " ") };
                                if !name.is_empty() && waternet::setup(&net).pattern(&name).is_none() {
                                    return Err(format!("No pattern '{name}': define it first with RD_WATERDEMAND {} PATTERN={name} FACTORS=<f>,…", real.replace(' ', "_")));
                                }
                                water_mut(&mut net, n).pattern = name;
                            }
                        }
                    }
                    said.push(format!("{} {k}={v}", ks.iter().map(|&n| net.structures[n].id.clone()).collect::<Vec<_>>().join(",")));
                }
                "MAXDAY" => {
                    net.water.get_or_insert_with(Default::default).max_day = positive(k, v)?;
                    said.push(format!("{k}={v}"));
                }
                "PEAKHOUR" => {
                    net.water.get_or_insert_with(Default::default).peak_hour = positive(k, v)?;
                    said.push(format!("{k}={v}"));
                }
                _ => return Err(format!("Unknown option '{k}' (AT= Q= PATTERN= FIRE=, PATTERN= FACTORS=, MAXDAY=, PEAKHOUR=, LIST, CLEAR)")),
            }
        }
        if said.is_empty() {
            return Err(format!("RD_WATERDEMAND {} AT=<node> Q=<l/s> [PATTERN=] [FIRE=<l/s>] | PATTERN=<name> FACTORS=<f>,… | MAXDAY= PEAKHOUR= | LIST | CLEAR", real.replace(' ', "_")));
        }
        let tail = finish(host, &p, &real, &mut net, "RD_WATERDEMAND")?;
        host.push_info(&format!("Civil-OCS: '{real}': {}; network {tail}.", said.join("; ")));
        Ok(())
    });
}

/// `<l/s>:<m>[,…]` → points in m³/s and m.
fn curve_points(v: &str) -> Result<PumpCurve, String> {
    let pts = v
        .split(',')
        .filter(|s| !s.trim().is_empty())
        .map(|pair| {
            let (q, h) = pair.split_once(':').ok_or_else(|| format!("CURVE={v}: points as <l/s>:<m>, one design point or three"))?;
            Ok([num("CURVE", q)? / 1000.0, num("CURVE", h)?])
        })
        .collect::<Result<Vec<_>, String>>()?;
    let c = PumpCurve { points: pts };
    c.coeffs()?;
    Ok(c)
}

/// `RD_WATERSOURCE <network> AT=<node> RESERVOIR HEAD=<m>`, `… TANK
/// BASE=<m> LEVEL=<m> [MIN=] [MAX=] [D=]`, `… PUMP CURVE=<l/s>:<m>[,…]
/// [DOWN=<pipe>]`, `… NONE`.
pub fn water_source(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_WATERSOURCE")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let names = pipenet::network_names(&p.dir);
        let mut rest = rest;
        let mut what = None;
        for w in ["RESERVOIR", "TANK", "PUMP", "NONE"] {
            let (r, f) = split_flag(&rest, w, names.iter().map(String::as_str));
            if f {
                if what.is_some() {
                    return Err("Give one of RESERVOIR, TANK, PUMP or NONE".into());
                }
                what = Some(w);
                rest = r;
            }
        }
        let (real, mut net) = water_net(&p, &rest, "RD_WATERSOURCE")?;
        let usage = format!("RD_WATERSOURCE {} AT=<node> RESERVOIR HEAD=<m> | TANK BASE=<m> LEVEL=<m> [MIN=] [MAX=] [D=] | PUMP CURVE=<l/s>:<m>[,<l/s>:<m>,<l/s>:<m>] [DOWN=<pipe>] | NONE", real.replace(' ', "_"));
        let at = take(&mut opts, "AT").ok_or_else(|| usage.clone())?;
        let k = node(&net, &real, &at)?;
        let id = net.structures[k].id.clone();
        let mut get = |key: &str| take(&mut opts, key);
        let said = match what.ok_or_else(|| usage.clone())? {
            "RESERVOIR" => {
                let h = num("HEAD", &get("HEAD").ok_or("RESERVOIR needs HEAD=<total head, m>")?)?;
                water_mut(&mut net, k).source = Some(Source::Reservoir { head: h });
                format!("{id} is a reservoir at head {h:.2} m")
            }
            "TANK" => {
                let base = num("BASE", &get("BASE").ok_or("TANK needs BASE=<bottom elevation, m> and LEVEL=<water depth, m>")?)?;
                let level = not_negative("LEVEL", &get("LEVEL").ok_or("TANK needs LEVEL=<water depth above its base, m>")?)?;
                let min = get("MIN").map(|v| not_negative("MIN", &v)).transpose()?.unwrap_or(0.0);
                let max = get("MAX").map(|v| not_negative("MAX", &v)).transpose()?.unwrap_or(0.0);
                let diameter = get("D").map(|v| not_negative("D", &v)).transpose()?.unwrap_or(0.0);
                if max > min && !(min..=max).contains(&level) {
                    return Err(format!("LEVEL={level} is outside MIN={min} … MAX={max}"));
                }
                water_mut(&mut net, k).source = Some(Source::Tank { base, level, min, max, diameter });
                format!("{id} is a tank, water at {:.2} m", base + level)
            }
            "PUMP" => {
                let c = curve_points(&get("CURVE").ok_or("PUMP needs CURVE=<l/s>:<m> (a design point) or three points <l/s>:<m>,<l/s>:<m>,<l/s>:<m>")?)?;
                let down = get("DOWN");
                let n = water_mut(&mut net, k);
                n.fitting = Fitting::Pump { curve: c.clone() };
                n.auto = false;
                if let Some(d) = down {
                    n.pipe = d.replace('_', " ");
                }
                let [a, _, _] = c.coeffs()?;
                format!("{id} is a pump (shutoff head {a:.2} m){}", waternet::downstream_pipe(&net, k).map_or(String::new(), |i| format!(" discharging into {}", net.pipes[i].id)))
            }
            _ => {
                let n = water_mut(&mut net, k);
                n.source = None;
                if matches!(n.fitting, Fitting::Pump { .. }) {
                    n.fitting = Fitting::Junction;
                    n.auto = true;
                }
                format!("{id} is no longer a source or pump")
            }
        };
        if let Some((key, _)) = opts.first() {
            return Err(format!("Unknown option '{key}' ({usage})"));
        }
        let tail = finish(host, &p, &real, &mut net, "RD_WATERSOURCE")?;
        host.push_info(&format!("Civil-OCS: '{real}': {said}; network {tail}."));
        Ok(())
    });
}

/// Where `RD_WATERFIT` puts its fitting.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum FitAt {
    Node(String),
    /// A distance along a pipe.
    Along(String, f64),
    /// A station of the network's alignment.
    Station(f64),
}

/// `RD_WATERFIT`'s options: where, and the fitting's settings.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FitArgs {
    pub(super) at: FitAt,
    /// `None`: auto (from the pipes).
    pub(super) fitting: Option<Fitting>,
    pub(super) open: Option<bool>,
    pub(super) k: Option<Option<f64>>,
    pub(super) fire: Option<f64>,
    pub(super) down: Option<String>,
}

pub(super) fn parse_fit(opts: &[(String, String)]) -> Result<FitArgs, String> {
    let get = |k: &str| opts.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    for (k, _) in opts {
        if !matches!(k.as_str(), "AT" | "PIPE" | "STA" | "TYPE" | "OPEN" | "SETTING" | "ANGLE" | "K" | "FIRE" | "DOWN") {
            return Err(format!("Unknown option '{k}' (AT=<node> | PIPE=<id> STA=<m along> | STA=<station>; TYPE=, OPEN=, SETTING=, ANGLE=, K=, FIRE=, DOWN=)"));
        }
    }
    let at = match (get("AT"), get("PIPE"), get("STA")) {
        (Some(n), None, None) => FitAt::Node(n),
        (None, Some(p), Some(s)) => FitAt::Along(p, not_negative("STA", &s)?),
        (None, None, Some(s)) => FitAt::Station(parse_station(&s)?),
        _ => return Err("Say where: AT=<node>, or PIPE=<id> STA=<distance along it>, or STA=<station on the network's alignment>".into()),
    };
    let ty = get("TYPE").ok_or("TYPE= tee, cross, reducer, bend, cap, gate, butterfly, check, prv, hydrant, air, drain, junction or auto")?;
    let angle = get("ANGLE").map(|v| positive("ANGLE", &v)).transpose()?;
    let setting = get("SETTING").map(|v| positive("SETTING", &v)).transpose()?;
    let fitting = if ty.eq_ignore_ascii_case("auto") { None } else { Some(Fitting::parse(&ty, angle, setting)?) };
    let open = match get("OPEN").map(|v| v.to_ascii_lowercase()) {
        None => None,
        Some(v) => Some(match v.as_str() {
            "yes" | "open" | "1" | "on" | "true" => true,
            "no" | "closed" | "close" | "0" | "off" | "false" => false,
            _ => return Err(format!("OPEN={v}: yes or no")),
        }),
    };
    if open.is_some() && !fitting.as_ref().is_some_and(Fitting::is_valve) {
        return Err("OPEN= is for valves (gate, butterfly, check, prv)".into());
    }
    let k = match get("K") {
        None => None,
        Some(v) if matches!(v.as_str(), "-" | "none" | "auto") => Some(None),
        Some(v) => Some(Some(not_negative("K", &v)?)),
    };
    let fire = get("FIRE").map(|v| not_negative("FIRE", &v).map(|q| q / 1000.0)).transpose()?;
    Ok(FitArgs { at, fitting, open, k, fire, down: get("DOWN").map(|d| d.replace('_', " ")) })
}

/// The nearest pipe of `net` to (x, y) within `tol` m and the distance
/// along it of the foot.
fn nearest_pipe(net: &PipeNetwork, x: f64, y: f64, tol: f64) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64, f64)> = None;
    for i in 0..net.pipes.len() {
        let Some((a, b)) = net.pipe_points(i) else { continue };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        if l2 < 1e-12 {
            continue;
        }
        let u = (((x - a[0]) * dx + (y - a[1]) * dy) / l2).clamp(0.0, 1.0);
        let d = (a[0] + dx * u - x).hypot(a[1] + dy * u - y);
        if d <= tol && best.is_none_or(|b| d < b.2) {
            best = Some((i, u * l2.sqrt(), d));
        }
    }
    best.map(|(i, s, _)| (i, s))
}

/// `RD_WATERFIT <network> AT=<node>|PIPE=<id> STA=<m>|STA=<station>
/// TYPE=<type>|auto [OPEN=yes|no] [SETTING=<m>] [ANGLE=] [K=] [FIRE=<l/s>]
/// [DOWN=<pipe>]`.
pub fn water_fit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_WATERFIT")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (opts, _, rest) = split_args(args);
        let (real, mut net) = water_net(&p, &rest, "RD_WATERFIT")?;
        let f = parse_fit(&opts)?;
        let mut split_note = String::new();
        let k = match &f.at {
            FitAt::Node(id) => node(&net, &real, id)?,
            FitAt::Along(pipe, s) => {
                let i = net.pipe_index(pipe).ok_or_else(|| format!("No pipe '{pipe}' in '{real}'"))?;
                let id = waternet::split_pipe(&mut net, i, *s)?;
                split_note = format!(" (pipe {} split at {s:.2} m)", net.pipes[i].id);
                node(&net, &real, &id)?
            }
            FitAt::Station(st) => {
                if net.alignment.trim().is_empty() {
                    return Err(format!("'{real}' has no alignment (RD_PIPENET {} ALIGN=<alignment>): give PIPE=<id> STA=<distance along it>, or AT=<node>", real.replace(' ', "_")));
                }
                let data = p.alignment(&net.alignment)?;
                let a = Alignment::new(&data).map_err(|e| e.to_string())?;
                let pt = pipenet::alignment_points(&a, &[a.station_to_internal(*st)], 0.0)?[0];
                let (i, s) = nearest_pipe(&net, pt[0], pt[1], 10.0).ok_or_else(|| format!("No pipe of '{real}' within 10 m of station {st} of {}", net.alignment))?;
                let len = net.length(i);
                // At (or next to) a node: the node itself.
                if s < 0.05 || s > len - 0.05 {
                    let (sa, sb) = net.ends(i).ok_or("a pipe names a missing node")?;
                    if s < 0.05 { sa } else { sb }
                } else {
                    let id = waternet::split_pipe(&mut net, i, s)?;
                    split_note = format!(" (pipe {} split at {s:.2} m along)", net.pipes[i].id);
                    node(&net, &real, &id)?
                }
            }
        };
        let id = net.structures[k].id.clone();
        {
            let n = water_mut(&mut net, k);
            match &f.fitting {
                Some(fit) => {
                    n.fitting = fit.clone();
                    n.auto = false;
                }
                None => n.auto = true,
            }
            if let Some(o) = f.open {
                n.open = o;
            }
            if let Some(kv) = f.k {
                n.k = kv;
            }
            if let Some(q) = f.fire {
                n.fire_flow = q;
            }
            if let Some(d) = &f.down {
                n.pipe = d.clone();
            }
        }
        if let Some(fit) = &f.fitting {
            net.structures[k].kind = fit.struct_kind();
        }
        net.check()?;
        let tail = finish(host, &p, &real, &mut net, "RD_WATERFIT")?;
        let n = net.structures[k].water.clone().unwrap_or_default();
        host.push_info(&format!(
            "Civil-OCS: '{real}' node {id}{split_note}: {}{}{}; network {tail}.",
            n.fitting.label(),
            if n.auto { " (from its pipes)" } else { "" },
            if n.fitting.is_valve() { if n.open { ", open" } else { ", CLOSED" } } else { "" }
        ));
        Ok(())
    });
}

/// `RD_WATERLOWER`'s options.
pub(super) fn parse_lower(opts: &[(String, String)]) -> Result<(String, f64, f64, Lower, f64), String> {
    let get = |k: &str| opts.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
    for (k, _) in opts {
        if !matches!(k.as_str(), "PIPE" | "FROM" | "TO" | "DZ" | "ELEV" | "BENDS") {
            return Err(format!("Unknown option '{k}' (PIPE=<id> FROM=<m> TO=<m> DZ=<m>|ELEV=<m> [BENDS=11.25|22.5|45|90])"));
        }
    }
    let pipe = get("PIPE").ok_or("PIPE=<id> FROM=<m> TO=<m> DZ=<m>|ELEV=<m>: name the pipe")?;
    let from = num("FROM", &get("FROM").ok_or("FROM=<distance along the pipe, m>")?)?;
    let to = num("TO", &get("TO").ok_or("TO=<distance along the pipe, m>")?)?;
    let change = match (get("DZ"), get("ELEV")) {
        (Some(d), None) => Lower::By(num("DZ", &d)?),
        (None, Some(e)) => Lower::To(num("ELEV", &e)?),
        _ => return Err("Give DZ=<m> (negative lowers) or ELEV=<invert, m>, not both".into()),
    };
    let bends = get("BENDS").map(|v| positive("BENDS", &v)).transpose()?.unwrap_or(45.0);
    if !waternet::BENDS.iter().any(|b| (b - bends).abs() < 1e-9) {
        return Err(format!("BENDS={bends}: 11.25, 22.5, 45 or 90"));
    }
    Ok((pipe, from, to, change, bends))
}

/// `RD_WATERLOWER <network> PIPE=<id> FROM=<m> TO=<m> DZ=<m>|ELEV=<m>
/// [BENDS=45]`.
pub fn water_lower(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_WATERLOWER")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (opts, _, rest) = split_args(args);
        let (real, mut net) = water_net(&p, &rest, "RD_WATERLOWER")?;
        let (pipe, from, to, change, bends) = parse_lower(&opts)?;
        let i = net.pipe_index(&pipe).ok_or_else(|| format!("No pipe '{pipe}' in '{real}'"))?;
        // Lay first so the change starts from the pipe as it is now.
        refresh(&p, &mut net)?;
        let g = Ground::of(&p, &net)?;
        let notes = g.with(|f| waternet::lower_pipe(&mut net, i, from, to, change, bends, f))?;
        for n in &notes {
            host.push_output(&format!("  {n}"));
        }
        let tail = finish(host, &p, &real, &mut net, "RD_WATERLOWER")?;
        let how = match change {
            Lower::By(d) => format!("{} by {:.2} m", if d < 0.0 { "lowered" } else { "raised" }, d.abs()),
            Lower::To(e) => format!("to invert {e:.2}"),
        };
        host.push_info(&say_the_buttons(&format!("Civil-OCS: '{real}' pipe {} {how} from {from:.2} to {to:.2} m along it with {bends}° bends (now locked: RD_PIPEEDIT {} {} INV=auto lays it again); network {tail}.", net.pipes[i].id, real.replace(' ', "_"), net.pipes[i].id)));
        Ok(())
    });
}

/// `RD_WATERRUN`'s options: the run and any setup changes (saved).
pub(super) fn parse_run(net: &mut PipeNetwork, opts: &[(String, String)]) -> Result<RunOptions, String> {
    let mut o = RunOptions::default();
    let (mut hydrant, mut flow) = (None, None);
    for (k, v) in opts {
        let w = net.water.get_or_insert_with(Default::default);
        match k.as_str() {
            "SCENARIO" => o.scenario = Scenario::parse(v).ok_or_else(|| format!("SCENARIO={v}: AVG, PEAKHOUR, MAXDAY or FIRE"))?,
            "HYDRANT" => hydrant = Some(v.replace('_', " ")),
            "FLOW" => flow = Some(positive(k, v)? / 1000.0),
            "HOUR" => o.hour = Some(v.trim().parse::<usize>().map_err(|_| format!("HOUR={v}: a whole number (the pattern's step)"))?),
            "METHOD" => w.method = HeadLoss::parse(v).ok_or_else(|| format!("METHOD={v}: HW or DW"))?,
            "PMIN" => w.min_pressure = not_negative(k, v)?,
            "PMAX" => w.max_pressure = positive(k, v)?,
            "VMIN" => w.min_velocity = not_negative(k, v)?,
            "VMAX" => w.max_velocity = positive(k, v)?,
            "RESIDUAL" => w.fire_residual = not_negative(k, v)?,
            "MAXDAY" => w.max_day = positive(k, v)?,
            "PEAKHOUR" => w.peak_hour = positive(k, v)?,
            _ => return Err(format!("Unknown option '{k}' (SCENARIO=AVG|PEAKHOUR|MAXDAY|FIRE, HYDRANT=, FLOW=<l/s>, HOUR=, METHOD=HW|DW, PMIN=, PMAX=, VMIN=, VMAX=, RESIDUAL=, MAXDAY=, PEAKHOUR=)")),
        }
    }
    match &mut o.scenario {
        Scenario::Fire { hydrant: h, flow: f } => {
            *h = hydrant.ok_or("SCENARIO=FIRE needs HYDRANT=<node>")?;
            *f = flow;
        }
        _ if hydrant.is_some() || flow.is_some() => return Err("HYDRANT= and FLOW= go with SCENARIO=FIRE".into()),
        _ => {}
    }
    net.water.as_ref().map_or(Ok(()), |w| w.check())?;
    Ok(o)
}

/// The water reports of a run in `reports/`.
fn write_reports(host: &mut dyn HostApi, p: &Project, name: &str, net: &PipeNetwork, r: &pipecalc::NetResults) -> Vec<std::path::PathBuf> {
    let meta = crate::rptout::meta(p, None);
    let mut written = Vec::new();
    let mut reps = vec![(water_out::node_table(&meta, r, false), "WaterNodes"), (water_out::link_table(&meta, r, false), "WaterLinks"), (water_out::fittings_table(&meta, name, net), "WaterFittings")];
    if r.water.as_ref().is_some_and(|w| w.fire.is_some()) {
        reps.push((water_out::fire_table(&meta, r, false), "FireFlow"));
    }
    reps.push((civil_engine::hydraulics::pipe_out::quantity_table(&meta, name, net), "PipeQuantities"));
    for (rep, suffix) in reps {
        let stem = format!("{}_{suffix}", project::file_stem(name));
        match crate::rptout::write(p, &stem, &rep, crate::rptout::Output::Both) {
            Ok(files) => written.extend(files.csv.into_iter().chain(files.html)),
            Err(e) => host.push_output(&format!("  Report not written: {e}")),
        }
    }
    written
}

use civil_engine::hydraulics::pipecalc;

/// `RD_WATERRUN <network> [SCENARIO=AVG|PEAKHOUR|MAXDAY|FIRE HYDRANT=<id>
/// [FLOW=<l/s>]] [HOUR=] [METHOD=] [PMIN= PMAX= VMIN= VMAX= RESIDUAL=]`.
pub fn water_run(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_WATERRUN")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the network; RD_WATERRUN takes no pick"));
        }
        let (real, mut net) = water_net(&p, &rest, "RD_WATERRUN")?;
        if net.pipes.is_empty() {
            return Err(format!("'{real}' has no pipes yet: lay it out with RD_PIPENET {} ALIGN= EVERY= or AT=", real.replace(' ', "_")));
        }
        let o = parse_run(&mut net, &opts)?;
        let notes = refresh(&p, &mut net)?;
        pipenet::save_network(&p.dir, &real, &net)?;
        let w = waternet::run(&net, &o)?;
        let hash = pipenet::inputs_hash(&p.core(), &net);
        let mut r = waternet::to_net_results(&real, &net, w, &hash);
        r.warnings.extend(notes.iter().cloned());
        let path = pipenet::save_results(&p.dir, &real, &r)?;
        let written = write_reports(host, &p, &real, &net, &r);
        let tail = save_and_draw(host, &p, &real, &net, None, true, "RD_WATERRUN")?;
        let w = r.water.clone().unwrap_or_default();
        for t in &r.warnings {
            host.push_output(&format!("  {t}"));
        }
        for v in r.violations.iter().take(30) {
            host.push_output(&format!("  {} {}: {}", if v.object == "pipe" { "link" } else { "node" }, v.id, v.text));
        }
        if r.violations.len() > 30 {
            host.push_output(&format!("  … and {} more (see the reports)", r.violations.len() - 30));
        }
        if let Some(f) = &w.fire {
            host.push_output(&format!(
                "  Fire flow {:.1} l/s at {}: residual {} m (required {:.1} m) {}; lowest pressure {} at {}.",
                f.flow * 1000.0,
                f.hydrant,
                f.residual.map_or("?".into(), |x| format!("{x:.2}")),
                f.required,
                if f.ok { "OK" } else { "FAILS" },
                f.lowest_pressure.map_or("?".into(), |x| format!("{x:.2} m")),
                f.lowest_node
            ));
        }
        let (pmin, pmax) = w.nodes.iter().filter(|n| n.source.is_empty()).filter_map(|n| n.pressure).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
        let mut msg = format!(
            "Civil-OCS: water network '{real}' {} ({}; {} nodes, {} links, demand {:.2} l/s, pressure {:.1}–{:.1} m; {}); results in {}",
            if w.converged { "solved" } else { "NOT CONVERGED" },
            w.scenario,
            w.nodes.len(),
            w.links.len(),
            w.total_demand * 1000.0,
            pmin,
            pmax,
            plural(r.violations.len(), "flag"),
            path.display()
        );
        if !written.is_empty() {
            msg.push_str(&format!(". Reports: {}", written.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")));
        }
        msg.push_str(&format!("; network {tail}."));
        if w.converged {
            host.push_info(&msg);
        } else {
            host.push_error(&msg);
        }
        Ok(())
    });
}

#[cfg(test)]
#[path = "water_tests.rs"]
mod tests;
