// SPDX-License-Identifier: GPL-3.0-or-later
//! Rational-method runoff for pipe networks (H5): `RD_PIPECATCH` puts
//! catchments on a network's structures (a closed polyline picked by its
//! handle, the `RD_CATCHMENT` catchment of a drop point on the network's
//! surface, or a typed area), `RD_IDF` keeps the project's IDF curves
//! (`hydraulics/idf.json`), and `RD_PIPEFLOW <network> RATIONAL RP=<years>`
//! switches the network's pipe flows to the storm sewer design table. See
//! [`civil_engine::hydraulics::rational`].

use super::pipes::{net_and_id, num, positive, take, which_net};
use super::*;
use civil_engine::hydraulics::pipenet::{self, PipeNetwork};
use civil_engine::hydraulics::rational::{self, Catchment, IdfCurve, IdfTable, RationalSetup};

/// `C=0.6`, or a composite `C=0.9@0.4,0.3@1.1` (C@ha pairs).
fn runoff_c(v: &str) -> Result<(f64, Vec<[f64; 2]>), String> {
    let bad = || format!("C={v}: a runoff coefficient (0 to 1), or C@ha pairs such as 0.9@0.4,0.3@1.1");
    if !v.contains('@') {
        let c = num("C", v)?;
        return if c > 0.0 && c <= 1.0 { Ok((c, Vec::new())) } else { Err(bad()) };
    }
    let mut parts = Vec::new();
    for part in v.split(',') {
        let (c, a) = part.split_once('@').ok_or_else(bad)?;
        let (c, a) = (num("C", c)?, num("C", a)?);
        if !(c > 0.0 && c <= 1.0 && a > 0.0) {
            return Err(bad());
        }
        parts.push([c, a]);
    }
    let c = Catchment::composite(&parts).ok_or_else(bad)?;
    Ok((c, parts))
}

/// A closed polyline's plan vertices (x, y), by its handle.
fn polyline_outline(host: &dyn HostApi, hex: &str) -> Result<Vec<[f64; 2]>, String> {
    let n = u64::from_str_radix(hex, 16).map_err(|_| format!("#{hex}: not a handle"))?;
    let e = host.document().get_entity(Handle::from(n)).ok_or_else(|| format!("#{hex}: no such entity in the drawing"))?;
    let pts: Vec<[f64; 2]> = match e {
        EntityType::LwPolyline(l) if l.is_closed => l.vertices.iter().map(|v| [v.location.x, v.location.y]).collect(),
        EntityType::Polyline2D(l) if l.is_closed() => l.vertices.iter().map(|v| [v.location.x, v.location.y]).collect(),
        EntityType::Polyline3D(l) if l.flags.closed => l.vertices.iter().map(|v| [v.position.x, v.position.y]).collect(),
        _ => return Err(format!("#{hex}: pick a closed polyline (the catchment outline)")),
    };
    if pts.len() < 3 || rational::outline_area(&pts) <= 0.0 {
        return Err(format!("#{hex}: the polyline encloses no area"));
    }
    Ok(pts)
}

/// Flow path for Kirpich from an outline: the farthest vertex from the
/// structure, and its fall to the rim on the surface (when the network has
/// one and the fall is positive).
fn flow_path(p: &Project, net: &PipeNetwork, s: usize, outline: &[[f64; 2]]) -> (Option<f64>, Option<f64>) {
    let st = &net.structures[s];
    let Some(far) = outline.iter().max_by(|a, b| (a[0] - st.x).hypot(a[1] - st.y).total_cmp(&(b[0] - st.x).hypot(b[1] - st.y))) else { return (None, None) };
    let l = (far[0] - st.x).hypot(far[1] - st.y);
    if l <= 0.0 {
        return (None, None);
    }
    let Ok(Some(surf)) = pipenet::network_surface(&p.core(), net) else { return (Some(l), None) };
    let idx = civil_engine::surface::TinIndex::new(&surf.tin);
    let z = |x: f64, y: f64| idx.elevation_at(Point::new(y, x));
    let low = z(st.x, st.y).unwrap_or(st.rim);
    match z(far[0], far[1]) {
        Some(top) if top > low => (Some(l), Some((top - low) / l)),
        _ => (Some(l), None),
    }
}

/// `RD_PIPECATCH <network> <structure> [#handle] [DROP=x,y] [AREA=<ha>]
/// C=<c>|<c@ha,…> [NAME=] [TC=<min>] [LEN=<m>] [SLOPE=<%>]`,
/// `RD_PIPECATCH <network> LIST`, `RD_PIPECATCH <network> DELETE=<name>[,…]`,
/// `RD_PIPECATCH <network> CLEAR`.
pub fn pipe_catch(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPECATCH")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, hex, rest) = split_args(args);
        let names = pipenet::network_names(&p.dir);
        let (rest, list) = split_flag(&rest, "LIST", names.iter().map(String::as_str));
        let (rest, clear) = split_flag(&rest, "CLEAR", names.iter().map(String::as_str));
        if list || clear || opts.iter().any(|(k, _)| k == "DELETE") || rest.trim().is_empty() {
            let (real, mut net) = which_net(&p, &rest, "RD_PIPECATCH")?;
            if let Some(del) = take(&mut opts, "DELETE") {
                let mut gone = Vec::new();
                for n in del.split(',').map(|n| n.replace('_', " ")) {
                    let i = net.catchments.iter().position(|c| c.name.eq_ignore_ascii_case(n.trim())).ok_or_else(|| format!("No catchment '{}' in '{real}'", n.trim()))?;
                    gone.push(net.catchments.remove(i).name);
                }
                pipenet::save_network(&p.dir, &real, &net)?;
                host.push_info(&format!("Civil-OCS: {} {} removed from '{real}'{}.", one_or(gone.len(), "catchment", "catchments"), gone.join(", "), stale_tail(&p, &real)));
                return Ok(());
            }
            if clear {
                let n = net.catchments.len();
                net.catchments.clear();
                pipenet::save_network(&p.dir, &real, &net)?;
                host.push_info(&format!("Civil-OCS: {} removed from '{real}'{}.", plural(n, "catchment"), stale_tail(&p, &real)));
                return Ok(());
            }
            let inlet = net.rational.as_ref().map_or(rational::INLET_TIME, |r| r.inlet_time);
            for c in &net.catchments {
                host.push_output(&format!(
                    "  {} → {}: {:.4} ha, C {:.3}{}, Tc {:.2} min{}",
                    c.name,
                    c.structure,
                    c.area,
                    c.c,
                    if c.parts.is_empty() { String::new() } else { format!(" (composite of {})", c.parts.iter().map(|q| format!("{}@{}", q[0], q[1])).collect::<Vec<_>>().join(", ")) },
                    c.time(inlet),
                    if c.source.is_empty() { String::new() } else { format!(", from {}", c.source) }
                ));
            }
            host.push_info(&format!("Civil-OCS: {} on '{real}'.", plural(net.catchments.len(), "catchment")));
            return Ok(());
        }
        let id_opt = take(&mut opts, "STRUCT");
        let (real, mut net, id) = net_and_id(&p, &rest, id_opt.as_deref(), "RD_PIPECATCH")?;
        let s = net.struct_index(&id).ok_or_else(|| format!("No structure {id} in '{real}'"))?;
        let sid = net.structures[s].id.clone();
        let mut c = Catchment { structure: sid.clone(), ..Default::default() };
        let mut cval = None;
        let mut area_typed = None;
        for (k, v) in &opts {
            match k.as_str() {
                "C" => cval = Some(runoff_c(v)?),
                "AREA" => area_typed = Some(positive(k, v)?),
                "NAME" => c.name = spaced_name(v)?,
                "TC" => {
                    let t = num(k, v)?;
                    if t < 0.0 {
                        return Err(format!("TC={v}: minutes, 0 or more"));
                    }
                    c.tc = Some(t);
                }
                "LEN" => c.flow_length = Some(positive(k, v)?),
                "SLOPE" => c.flow_slope = Some(positive(k, v)? / 100.0),
                "DROP" => {
                    // x,y, easting first, as every typed point.
                    let at = typed_point(k, v)?;
                    let (n, e) = (at.n, at.e);
                    let surf = pipenet::network_surface(&p.core(), &net)?.ok_or_else(|| format!("DROP= needs the network's surface; '{real}' has none (RD_PIPENET {} SURF=)", real.replace(' ', "_")))?;
                    let cat = civil_engine::surface::catchment(&surf.tin, at).map_err(|e| e.to_string())?;
                    let ring = cat.outlines.iter().max_by_key(|r| r.len()).ok_or_else(|| format!("DROP={v}: the drop ends at {} on '{}': no catchment there", cat.drop.stop, surf.name))?;
                    c.outline = ring.iter().map(|q| [q[1], q[0]]).collect();
                    c.area = cat.area / 10_000.0;
                    c.source = format!("RD_CATCHMENT drop at X {e} Y {n} on {}", surf.name);
                }
                _ => return Err(format!("Unknown option '{k}' (C, AREA, NAME, TC, LEN, SLOPE, DROP, STRUCT; a #handle for a closed polyline)")),
            }
        }
        if let Some(h) = &hex {
            c.outline = polyline_outline(host, h)?;
            c.area = rational::outline_area(&c.outline) / 10_000.0;
            c.source = format!("polyline #{h}");
        }
        let (cv, parts) = cval.ok_or("C=: give the runoff coefficient (or C@ha pairs for a composite)")?;
        c.c = cv;
        if let Some(a) = area_typed {
            c.area = a;
            if c.source.is_empty() {
                c.source = "typed".into();
            }
        }
        if c.area <= 0.0 {
            match parts.iter().map(|q| q[1]).sum::<f64>() {
                a if a > 0.0 && !parts.is_empty() => {
                    c.area = a;
                    c.source = "composite parts".into();
                }
                _ => return Err("Give the area: a closed polyline (#handle), DROP=<x>,<y> on the surface, AREA=<ha>, or C@ha pairs".into()),
            }
        }
        c.parts = parts;
        if c.tc.is_none() && !c.outline.is_empty() {
            let (l, sl) = flow_path(&p, &net, s, &c.outline);
            c.flow_length = c.flow_length.or(l);
            c.flow_slope = c.flow_slope.or(sl);
        }
        if c.name.is_empty() {
            c.name = (1..).map(|k| format!("{sid}-{k}")).find(|n| !net.catchments.iter().any(|x| x.name.eq_ignore_ascii_case(n))).expect("a free name");
        }
        let replaced = net.catchments.iter().position(|x| x.name.eq_ignore_ascii_case(&c.name));
        let inlet = net.rational.as_ref().map_or(rational::INLET_TIME, |r| r.inlet_time);
        let line = format!(
            "'{}' → {sid}: {:.4} ha, C {:.3}, Tc {:.2} min ({})",
            c.name,
            c.area,
            c.c,
            c.time(inlet),
            match (c.tc, c.flow_length, c.flow_slope) {
                (Some(_), _, _) => "set by hand".to_owned(),
                (None, Some(l), Some(s)) => format!("inlet time {inlet} + Kirpich over {l:.1} m at {:.2}%", s * 100.0),
                _ => format!("inlet time {inlet} min only: no flow path slope (LEN= SLOPE=)"),
            }
        );
        match replaced {
            Some(i) => net.catchments[i] = c,
            None => net.catchments.push(c),
        }
        pipenet::save_network(&p.dir, &real, &net)?;
        let how = if net.rational.is_some() { "" } else { "; switch the pipe flows to it with RD_PIPEFLOW <network> RATIONAL RP=<years>" };
        host.push_info(&format!("Civil-OCS: catchment {line} {} on '{real}'{how}{}.", if replaced.is_some() { "replaced" } else { "added" }, stale_tail(&p, &real)));
        Ok(())
    });
}

fn stale_tail(p: &Project, real: &str) -> String {
    name_the_buttons(if pipenet::load_results(&p.dir, real).is_some() { "; results now out of date (RD_PIPERUN)" } else { "" })
}

/// `RD_PIPEFLOW <network> RATIONAL RP=<years> [TI=<min>]` (or `OFF`).
pub(super) fn set_rational(host: &mut dyn HostApi, p: &Project, real: &str, mut net: PipeNetwork, opts: &mut Vec<(String, String)>, off: bool) -> Result<(), String> {
    if off {
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (RATIONAL OFF takes none)"));
        }
        net.rational = None;
        pipenet::save_network(&p.dir, real, &net)?;
        host.push_info(&format!("Civil-OCS: '{real}' takes its flows from the structure inflows again{}.", stale_tail(p, real)));
        return Ok(());
    }
    let rp = match take(opts, "RP") {
        Some(v) => positive("RP", &v)?,
        None => net.rational.as_ref().map(|r| r.curve.return_period).ok_or("RATIONAL needs the return period: RP=<years>")?,
    };
    let ti = match take(opts, "TI") {
        Some(v) => {
            let t = num("TI", &v)?;
            if t < 0.0 {
                return Err(format!("TI={v}: minutes, 0 or more"));
            }
            t
        }
        None => net.rational.as_ref().map_or(rational::INLET_TIME, |r| r.inlet_time),
    };
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (RATIONAL RP=<years> TI=<min>)"));
    }
    let idf = rational::load_idf(&p.dir)?.ok_or("The project has no IDF curves (hydraulics/idf.json): RD_IDF SET RP= A= B= C=, or RD_IDF EXAMPLE for a labelled example")?;
    let curve = *idf.curve(rp).ok_or_else(|| format!("No IDF curve for {rp} years ({})", idf.curves.iter().map(|c| format!("{}", c.return_period)).collect::<Vec<_>>().join(", ")))?;
    net.rational = Some(RationalSetup { curve, inlet_time: ti, source: idf.source.clone() });
    let rows = rational::storm_table(&net)?;
    pipenet::save_network(&p.dir, real, &net)?;
    for r in &rows {
        host.push_output(&format!("  {} {}: ΣA {:.4} ha, ΣCA {:.4}, Tc {:.2} min, i {:.1} mm/h, Q {:.4} m³/s", r.structure, r.pipe, r.sum_area, r.sum_ca, r.tc, r.intensity, r.q));
    }
    if net.catchments.is_empty() {
        host.push_output(&name_the_buttons("  The network has no catchments yet (RD_PIPECATCH): the pipes carry the base inflows only."));
    }
    if idf.is_example() {
        host.push_output(&format!("  WARNING: {}", rational::EXAMPLE_SOURCE));
    }
    host.push_info(&format!("Civil-OCS: '{real}' pipe flows from the rational method, {}, inlet time {ti} min{}.", curve.text(), stale_tail(p, real)));
    Ok(())
}

/// `RD_IDF [LIST]`, `RD_IDF SET RP=<years> A= B= C=`, `RD_IDF DELETE RP=`,
/// `RD_IDF EXAMPLE`, `RD_IDF SOURCE=<text>`, `RD_IDF EVAL RP= T=<min>`.
pub fn idf_cmd(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_IDF")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: RD_IDF takes no pick"));
        }
        let word = rest.trim().to_ascii_uppercase();
        let current = rational::load_idf(&p.dir)?;
        let src = take(&mut opts, "SOURCE").map(|s| s.replace('_', " "));
        let rp = take(&mut opts, "RP").map(|v| positive("RP", &v)).transpose()?;
        match word.as_str() {
            "" | "LIST" if src.is_none() => {
                if let Some((k, _)) = opts.first() {
                    return Err(format!("Unknown option '{k}' (RD_IDF LIST|SET|DELETE|EXAMPLE|EVAL)"));
                }
                match current {
                    None => host.push_info(&say_the_buttons("Civil-OCS: no IDF curves yet (hydraulics/idf.json). RD_IDF SET RP=<years> A= B= C= adds one (i = A/(t+B)^C, mm/h, t minutes); for a labelled example, type RD_IDF EXAMPLE.")),
                    Some(t) => {
                        for c in &t.curves {
                            host.push_output(&format!("  {}; i(10 min) {:.1} mm/h, i(60 min) {:.1} mm/h", c.text(), c.intensity(10.0), c.intensity(60.0)));
                        }
                        host.push_info(&format!("Civil-OCS: {}{}.", plural(t.curves.len(), "IDF curve"), if t.source.is_empty() { String::new() } else { format!(" ({})", t.source) }));
                    }
                }
                Ok(())
            }
            "EXAMPLE" => {
                if current.is_some() {
                    return Err("The project has IDF curves already; RD_IDF DELETE them first to write the example".into());
                }
                let path = rational::save_idf(&p.dir, &IdfTable::example())?;
                host.push_info(&format!("Civil-OCS: example IDF curves written to {}. {}", path.display(), rational::EXAMPLE_SOURCE));
                Ok(())
            }
            "EVAL" => {
                let t = take(&mut opts, "T").map(|v| num("T", &v)).transpose()?.ok_or("EVAL needs T=<minutes>")?;
                let table = current.ok_or("No IDF curves yet")?;
                let rp = rp.ok_or("EVAL needs RP=<years>")?;
                let c = table.curve(rp).ok_or_else(|| format!("No IDF curve for {rp} years"))?;
                host.push_info(&format!("Civil-OCS: i({t} min, {rp} yr) = {:.2} mm/h.", c.intensity(t)));
                Ok(())
            }
            "SET" | "DELETE" | "" | "LIST" => {
                let mut table = current.unwrap_or_default();
                let mut said = Vec::new();
                if word == "SET" {
                    let rp = rp.ok_or("SET needs RP=<years>")?;
                    let mut get = |k: &str| take(&mut opts, k).map(|v| num(k, &v)).transpose();
                    let (a, b, c) = (get("A")?, get("B")?, get("C")?);
                    let old = table.curve(rp).copied();
                    let curve = IdfCurve {
                        return_period: rp,
                        a: a.or(old.map(|o| o.a)).ok_or("SET needs A=")?,
                        b: b.or(old.map(|o| o.b)).ok_or("SET needs B=")?,
                        c: c.or(old.map(|o| o.c)).ok_or("SET needs C=")?,
                    };
                    table.set(curve)?;
                    if table.is_example() && src.is_none() {
                        table.source = "user curves (edited from the example)".into();
                    }
                    said.push(curve.text());
                } else if word == "DELETE" {
                    match rp {
                        Some(rp) => {
                            let n = table.curves.len();
                            table.curves.retain(|c| (c.return_period - rp).abs() > 1e-9);
                            if table.curves.len() == n {
                                return Err(format!("No IDF curve for {rp} years"));
                            }
                            said.push(format!("{rp} yr removed"));
                        }
                        None => {
                            said.push(format!("{} removed", plural(table.curves.len(), "curve")));
                            table.curves.clear();
                        }
                    }
                }
                if let Some((k, _)) = opts.first() {
                    return Err(format!("Unknown option '{k}' (RP, A, B, C, SOURCE, T)"));
                }
                if let Some(s) = src {
                    said.push(format!("source '{s}'"));
                    table.source = s;
                }
                if word == "DELETE" && table.curves.is_empty() {
                    let path = rational::idf_path(&p.dir);
                    let _ = civil_engine::history::remove_file(&path);
                    host.push_info(&format!("Civil-OCS: IDF curves: {}; {} removed.", said.join(", "), path.display()));
                    return Ok(());
                }
                let path = rational::save_idf(&p.dir, &table)?;
                host.push_info(&say_the_buttons(&format!("Civil-OCS: IDF curves: {} ({}). A network using them takes the change when you type RD_PIPEFLOW <network> RATIONAL.", said.join(", "), path.display())));
                Ok(())
            }
            _ => Err(format!("RD_IDF {word}: LIST, SET RP= A= B= C=, DELETE [RP=], EXAMPLE, EVAL RP= T=, or SOURCE=<text>")),
        }
    });
}
