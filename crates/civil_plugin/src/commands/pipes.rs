// SPDX-License-Identifier: GPL-3.0-or-later
//! Gravity pipe networks (H4): `RD_PIPENET` makes, edits and lays out a
//! network (`hydraulics/pipes/<name>.json`) by a page dialog or typed
//! options; `RD_STRUCTADD`, `RD_PIPEADD`, `RD_PIPEDEL`, `RD_STRUCTEDIT`
//! and `RD_PIPEEDIT` edit its parts; `RD_PIPEFLOW` sets the inflows;
//! `RD_PIPERUN` analyses it (or sizes it first with `DESIGN`), saves the
//! results, writes the pipe, structure and violation reports, and redraws
//! the plan and the views. See [`civil_engine::hydraulics::pipenet`] and
//! [`civil_engine::hydraulics::pipecalc`].
//!
//! Every change re-lays the inverts of the pipes not locked by hand
//! (`RD_PIPEEDIT INV=`) by the network's rules, refreshes the rims that
//! follow the surface, saves the network and redraws its plan and the
//! profile views of its alignment.

use super::*;
use civil_engine::hydraulics::pipecalc::{self, NetResults};
use civil_engine::hydraulics::pipe_out;
use civil_engine::hydraulics::pipenet::{self, Draw3D, DropRule, LossMethod, NetKind, PipeNetwork, PipeShape, StructKind, Tailwater};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const NET_KEYS: &str = "KIND, CATALOG, 3D, SURF, FG, STEP, METHOD, EXTRACOVER, OFFZ, ALIGN, TW, MINCOVER, MAXCOVER, MINSLOPE, MAXSLOPE (%), VMIN, VMAX, DROP, SIZES (mm), MINDIA (mm), MAXLEN, MAXFILL (%), FREEBOARD, MATERIAL, STRUCTD, SUMP, K; layout EVERY, OFFSET, START, END, DIR, AT";

/// `KIND=` of a network.
pub(super) fn net_kind(v: &str) -> Result<NetKind, String> {
    NetKind::parse(v).ok_or_else(|| format!("KIND={v}: STORM, SANITARY or WATER"))
}

pub(super) fn num(k: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"))
}

pub(super) fn positive(k: &str, v: &str) -> Result<f64, String> {
    let x = num(k, v)?;
    if x > 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs a number above 0")) }
}

fn not_negative(k: &str, v: &str) -> Result<f64, String> {
    let x = num(k, v)?;
    if x >= 0.0 { Ok(x) } else { Err(format!("{k}={v}: needs a number of 0 or more")) }
}

/// `-`, `none` or `off` clears an option.
fn clears(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "-" | "none" | "off" | "")
}

fn yes(k: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" | "true" => Ok(true),
        "no" | "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

/// A diameter in millimetres (`D=450`).
fn mm(k: &str, v: &str) -> Result<f64, String> {
    Ok(positive(k, v)? / 1000.0)
}

/// `x,y;x,y;…`.
fn points(v: &str) -> Result<Vec<[f64; 2]>, String> {
    v.split(';').filter(|s| !s.trim().is_empty()).map(|s| xy_point("AT", s).map(|p| [p.e, p.n])).collect()
}

/// How a typed layout lays the network out.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Layout {
    pub(super) every: Option<f64>,
    pub(super) offset: f64,
    pub(super) start: Option<f64>,
    pub(super) end: Option<f64>,
    /// Flow towards lower stations.
    pub(super) back: bool,
    pub(super) at: Option<Vec<[f64; 2]>>,
    /// `OFFZ=`: the rim of structures that fall off the surface (they are
    /// refused without it).
    pub(super) off_z: Option<f64>,
}

/// Apply `RD_PIPENET`'s network options to `net`; what was set, and the
/// layout asked for.
pub(super) fn apply_net_options(net: &mut PipeNetwork, opts: &[(String, String)]) -> Result<(Vec<String>, Layout), String> {
    let mut said = Vec::new();
    let mut lay = Layout::default();
    // KIND= first: it resets the parts and rules the other options then
    // change (here from the shipped catalog; RD_PIPENET takes KIND= out
    // before and applies it with the project's catalog).
    for (k, v) in opts.iter().filter(|(k, _)| k == "KIND") {
        let kind = net_kind(v)?;
        if kind != net.kind {
            net.set_kind(kind, &civil_engine::hydraulics::catalog::Catalog::shipped());
        }
        said.push(format!("{k}={}", kind.word()));
    }
    for (k, v) in opts {
        let k = k.as_str();
        match k {
            "KIND" => continue,
            "3D" => net.draw3d = Draw3D::parse(v).ok_or_else(|| format!("3D={v}: CENTER, ALL or OFF"))?,
            "MINDIA" => net.rules.min_diameter = if clears(v) { 0.0 } else { mm(k, v)? },
            "SURF" => net.surface = if clears(v) { String::new() } else { v.replace('_', " ") },
            "ALIGN" => net.alignment = if clears(v) { String::new() } else { v.replace('_', " ") },
            "TW" => net.tailwater = Tailwater::parse(v).ok_or_else(|| format!("TW={v}: free, normal or a water surface elevation"))?,
            "MINCOVER" => net.rules.min_cover = not_negative(k, v)?,
            "MAXCOVER" => net.rules.max_cover = positive(k, v)?,
            "MINSLOPE" => net.rules.min_slope = not_negative(k, v)? / 100.0,
            "MAXSLOPE" => net.rules.max_slope = positive(k, v)? / 100.0,
            "VMIN" => net.rules.min_velocity = not_negative(k, v)?,
            "VMAX" => net.rules.max_velocity = positive(k, v)?,
            "DROP" => net.rules.drop = DropRule::parse(v).ok_or_else(|| format!("DROP={v}: crowns, inverts, <f>D (0.8D: match the 0.8·D levels) or a drop in metres"))?,
            "MAXLEN" => net.rules.max_length = positive(k, v)?,
            "MAXFILL" => {
                let f = positive(k, v)?;
                if f > 100.0 {
                    return Err(format!("MAXFILL={v}: a percentage up to 100"));
                }
                net.rules.max_fill = f / 100.0;
            }
            "FREEBOARD" => net.rules.freeboard = not_negative(k, v)?,
            "SIZES" => {
                let mut s: Vec<f64> = v.split(',').map(|x| mm(k, x)).collect::<Result<_, _>>()?;
                s.sort_by(f64::total_cmp);
                s.dedup();
                net.parts.sizes = s;
            }
            "MATERIAL" => {
                let m = net.parts.material(v).ok_or_else(|| format!("MATERIAL={v}: one of {}", net.parts.materials.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")))?;
                net.parts.default_material = m.name.clone();
            }
            "STRUCTD" => net.parts.structure_diameter = positive(k, v)?,
            "SUMP" => net.parts.sump = not_negative(k, v)?,
            "K" => net.parts.k = not_negative(k, v)?,
            "EVERY" => lay.every = Some(positive(k, v)?),
            "OFFSET" => lay.offset = num(k, v)?,
            "START" => lay.start = Some(parse_station(v)?),
            "END" => lay.end = Some(parse_station(v)?),
            "DIR" => {
                lay.back = match v.to_ascii_lowercase().as_str() {
                    "ahead" | "up" | "forward" => false,
                    "back" | "down" | "backward" => true,
                    _ => return Err(format!("DIR={v}: ahead (flow towards higher stations) or back")),
                }
            }
            "AT" => lay.at = Some(points(v)?),
            "OFFZ" => lay.off_z = Some(num(k, v)?),
            // Water networks (U2).
            "FG" | "STEP" | "METHOD" | "EXTRACOVER" => {
                if net.kind.gravity() {
                    return Err(format!("{k}= is for water networks (KIND=WATER)"));
                }
                let w = net.water.get_or_insert_with(Default::default);
                match k {
                    "FG" => w.finished = if clears(v) { String::new() } else { v.replace('_', " ") },
                    "STEP" => w.step = positive(k, v)?,
                    "EXTRACOVER" => w.extra_cover = not_negative(k, v)?,
                    _ => w.method = civil_engine::hydraulics::water::HeadLoss::parse(v).ok_or_else(|| format!("METHOD={v}: HW (Hazen-Williams) or DW (Darcy-Weisbach)"))?,
                }
            }
            _ => return Err(format!("Unknown option '{k}' ({NET_KEYS})")),
        }
        if !matches!(k, "EVERY" | "OFFSET" | "START" | "END" | "DIR" | "AT" | "OFFZ") {
            said.push(format!("{k}={v}"));
        }
    }
    if lay.every.is_some() && lay.at.is_some() {
        return Err("Give EVERY= (along the alignment) or AT= (points), not both".into());
    }
    if net.rules.min_slope > net.rules.max_slope || net.rules.min_cover > net.rules.max_cover || net.rules.min_velocity > net.rules.max_velocity {
        return Err("A minimum is above its maximum (cover, slope or velocity)".into());
    }
    Ok((said, lay))
}

/// The ground of the network's surface at (x, y), when it has one; a
/// water network's finished surface first where it has one (U2).
pub(super) struct Ground {
    surface: Option<civil_engine::surface::SurfaceData>,
    finished: Option<civil_engine::surface::SurfaceData>,
}

impl Ground {
    pub(super) fn of(p: &Project, net: &PipeNetwork) -> Result<Self, String> {
        let finished = match net.water.as_ref().map(|w| w.finished.trim()).filter(|f| !f.is_empty() && !net.kind.gravity()) {
            Some(f) => {
                let surfaces = p.core().surfaces();
                let names: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
                let i = civil_engine::names::find_named(&names, f).ok_or_else(|| format!("No finished surface '{f}' in the project ({})", names.join(", ")))?;
                surfaces.into_iter().nth(i)
            }
            None => None,
        };
        Ok(Ground { surface: pipenet::network_surface(&p.core(), net)?, finished })
    }
    /// The surface named in messages.
    fn name(&self) -> Option<String> {
        match (&self.finished, &self.surface) {
            (Some(f), Some(s)) => Some(format!("{} (else {})", f.name, s.name)),
            (Some(f), None) => Some(f.name.clone()),
            (None, Some(s)) => Some(s.name.clone()),
            _ => None,
        }
    }
    pub(super) fn with<T>(&self, f: impl FnOnce(&dyn Fn(f64, f64) -> Option<f64>) -> T) -> T {
        let eg = self.surface.as_ref().map(|s| civil_engine::surface::TinIndex::new(&s.tin));
        let fg = self.finished.as_ref().map(|s| civil_engine::surface::TinIndex::new(&s.tin));
        f(&|x, y| fg.as_ref().and_then(|i| i.elevation_at(Point::new(y, x))).or_else(|| eg.as_ref().and_then(|i| i.elevation_at(Point::new(y, x)))))
    }
}

/// Rims from the surface and inverts by the rules; notes for structures
/// off the surface.
pub(super) fn refresh(p: &Project, net: &mut PipeNetwork) -> Result<Vec<String>, String> {
    let g = Ground::of(p, net)?;
    let mut notes = Vec::new();
    if let Some(name) = g.name() {
        let surface = name;
        let off = g.with(|f| pipenet::rims_from_ground(net, f));
        if !off.is_empty() && off.len() == net.structures.len() {
            // Nothing to keep: a new layout's rims are 0 and every invert
            // would be laid a metre or more below sea level.
            return Err(format!(
                "None of the {} structures lies on surface '{}', so they have no rims: pick the surface that covers them (SURF=), or SURF=- and set each rim with RD_STRUCTEDIT <network> <structure> RIM=",
                off.len(),
                surface
            ));
        }
        // Placed off the surface and never given a rim (a new structure's
        // rim is 0): its rim would stay 0 and its inverts be laid from it.
        let bare: Vec<String> = off
            .iter()
            .filter_map(|id| net.structures.iter().find(|s| &s.id == id))
            .filter(|s| s.rim == 0.0)
            .map(|s| format!("{} ({:.3}, {:.3})", s.id, s.x, s.y))
            .collect();
        if !bare.is_empty() {
            return Err(format!(
                "{} {} off surface '{}' and would keep rim 0: {}. Extend the surface, give OFFZ=<rim elevation> for them (RD_PIPENET), or RIM= (RD_STRUCTADD, RD_STRUCTEDIT)",
                plural(bare.len(), "structure"),
                one_or(bare.len(), "lies", "lie"),
                surface,
                bare.join(", ")
            ));
        }
        if !off.is_empty() {
            let rims: Vec<String> = off.iter().filter_map(|id| net.structures.iter().find(|s| &s.id == id)).map(|s| format!("{} {:.3}", s.id, s.rim)).collect();
            notes.push(format!("Off surface '{}', rims kept (set them with RD_STRUCTEDIT RIM=): {}", surface, rims.join(", ")));
        }
    }
    g.with(|f| pipenet::lay_inverts(net, f))?;
    Ok(notes)
}

/// Erase and draw network `name`'s plan and 3D polylines (one tag, one
/// redraw path); the entity count.
pub(super) fn draw_plan(host: &mut dyn HostApi, p: &Project, name: &str, net: &PipeNetwork) -> usize {
    draw_plan_parts(host, p, name, net, true, true)
}

/// As [`draw_plan`], the plan and the 3D polylines chosen (what is not
/// chosen is left as drawn).
pub(super) fn draw_plan_parts(host: &mut dyn HostApi, p: &Project, name: &str, net: &PipeNetwork, plan: bool, three_d: bool) -> usize {
    let tag = Tag::bare(crate::pipedraw::TAG_KIND, name);
    let l3: Vec<&str> = crate::pipedraw::KIND_LAYERS.iter().map(|k| k[crate::pipedraw::Lay::ThreeD as usize]).collect();
    let flat: Vec<&str> = crate::pipedraw::PLAN_LAYERS.iter().copied().filter(|l| !l3.contains(l)).collect();
    let mut ents = Vec::new();
    if plan {
        draw::erase_tagged(host, &flat, &tag);
        let r = pipenet::load_results(&p.dir, name);
        ents.extend(crate::pipedraw::plan_entities(net, r.as_ref(), p.text_height()));
    }
    if three_d {
        draw::erase_tagged(host, &l3, &tag);
        ents.extend(crate::pipedraw::entities_3d(net));
    }
    draw::add_tagged(host, ents, &tag)
}

/// The alignments whose profile views show `net`: its own, and those its
/// pipes cross (drawn there as ellipses).
fn view_alignments(p: &Project, net: &PipeNetwork, old_alignment: Option<&str>) -> Vec<String> {
    let mut aligns: Vec<String> = Vec::new();
    let crossed = crate::pipedraw::crossed_alignments(p, net);
    for a in [Some(net.alignment.as_str()), old_alignment].into_iter().flatten().chain(crossed.iter().map(String::as_str)) {
        if !a.trim().is_empty() && !aligns.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            aligns.push(a.to_owned());
        }
    }
    aligns
}

/// Redraw the drawn section views of every alignment's groups.
pub(super) fn redraw_all_sections(host: &mut dyn HostApi, p: &Project) -> usize {
    let mut n = 0;
    for data in p.alignments() {
        let Some(name) = data.name.clone() else { continue };
        let Ok(a) = Alignment::new(&data) else { continue };
        for g in p.sample_groups(&name) {
            if draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&g.alignment, &g.name)) == 0 {
                continue;
            }
            match super::corridor::redraw_group(host, p, &a, &g, false, true) {
                Ok(()) => n += 1,
                Err(e) => host.push_output(&format!("  Section views of '{}/{}' not redrawn: {e}", g.alignment, g.name)),
            }
        }
    }
    n
}

/// Save `net` as `name`, redraw its plan and the profile views of its
/// alignment (and `old_alignment`), with `sections` the section views
/// too. The message tail.
pub(super) fn save_and_draw(host: &mut dyn HostApi, p: &Project, name: &str, net: &PipeNetwork, old_alignment: Option<&str>, sections: bool, undo: &str) -> Result<String, String> {
    let path = pipenet::save_network(&p.dir, name, net)?;
    host.push_undo(&undo_cmd(undo));
    draw::ensure_layers(host);
    let n = draw_plan(host, p, name, net);
    let aligns = view_alignments(p, net, old_alignment);
    let pv = if aligns.is_empty() { 0 } else { super::profile::redraw_drawn_views(host, p, &aligns) };
    let sv = if sections { redraw_all_sections(host, p) } else { 0 };
    host.bump_geometry();
    host.set_dirty();
    let mut msg = format!("saved in {}; plan {n_entities}", path.display(), n_entities = plural(n, "entity"));
    if pv + sv > 0 {
        msg.push_str(&format!("; redrawn {}, {}", plural(pv, "profile view"), plural(sv, "section view group")));
    }
    for note in super::profile::network_out_of_view(host, p, name, net) {
        msg.push_str(&format!("; {note}"));
    }
    // Out of date by the inputs hash: RD_PIPERUN saves the network after
    // its results, which used to read as out of date at once.
    if pipenet::out_of_date(&p.core(), name) == Some(true) {
        msg.push_str(&name_the_buttons(if net.kind.gravity() { "; results now out of date (RD_PIPERUN)" } else { "; results now out of date (RD_WATERRUN)" }));
    }
    Ok(msg)
}

/// The network named by `rest` (spaces as `_`), or the project's only
/// one when `rest` is empty.
pub(super) fn which_net(p: &Project, rest: &str, command: &str) -> Result<(String, PipeNetwork), String> {
    let name = rest.trim().replace('_', " ");
    if name.is_empty() {
        let all = pipenet::network_names(&p.dir);
        return match all.len() {
            0 => Err(format!("No pipe networks yet: make one with RD_PIPENET. ({command} <network> …)")),
            1 => pipenet::load_network(&p.dir, &all[0]),
            _ => Err(format!("Name the network ({command} <network> …): {}", all.join(", "))),
        };
    }
    pipenet::load_network(&p.dir, &name)
}

/// The network and one part id from `<network words…> <id>`; `ID=`
/// names the part instead when given. A rest of one word that is not a
/// network is the id of the project's only network.
pub(super) fn net_and_id(p: &Project, rest: &str, id_opt: Option<&str>, command: &str) -> Result<(String, PipeNetwork, String), String> {
    if let Some(id) = id_opt {
        let (n, net) = which_net(p, rest, command)?;
        return Ok((n, net, id.to_owned()));
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let Some((id, head)) = words.split_last() else { return Err(format!("{command} <network> <id> …: name the part")) };
    let (n, net) = which_net(p, &head.join(" "), command)?;
    Ok((n, net, (*id).to_owned()))
}

pub(super) fn take(opts: &mut Vec<(String, String)>, key: &str) -> Option<String> {
    let i = opts.iter().position(|(k, _)| k == key)?;
    Some(opts.remove(i).1)
}

fn info_lines(p: &Project, name: &str, net: &PipeNetwork) -> Vec<String> {
    let r = &net.rules;
    let mut out = vec![
        format!(
            "Pipe network '{name}' ({}): {} structures, {} pipes; surface {}, profile alignment {}, tailwater {}; 3D {}.",
            net.kind.label(),
            net.structures.len(),
            net.pipes.len(),
            if net.surface.is_empty() { "none" } else { &net.surface },
            if net.alignment.is_empty() { "none" } else { &net.alignment },
            net.tailwater.label(),
            net.draw3d.word()
        ),
        format!(
            "  Rules: cover {}–{} m, slope {:.2}–{:.2}%, velocity {}–{} m/s, {}, max length {} m, max fill {:.0}%, freeboard {} m.",
            r.min_cover,
            r.max_cover,
            r.min_slope * 100.0,
            r.max_slope * 100.0,
            r.min_velocity,
            r.max_velocity,
            r.drop.label(),
            r.max_length,
            r.max_fill * 100.0,
            r.freeboard
        ),
        format!(
            "  Parts ({}): sizes {} mm; materials {}; default {}.",
            net.parts.name,
            net.parts.sizes.iter().map(|d| format!("{:.0}", d * 1000.0)).collect::<Vec<_>>().join(", "),
            net.parts.materials.iter().map(|m| format!("{} n {}", m.name, m.n)).collect::<Vec<_>>().join(", "),
            net.parts.default_material
        ),
    ];
    for s in &net.structures {
        out.push(format!(
            "  {} {} at {:.3}, {:.3}: rim {:.3}{}, size {:.2} m (wall {:.3}), sump {:.2} m, loss {}, Q {} m³/s{}",
            s.id,
            s.kind.label(),
            s.x,
            s.y,
            s.rim,
            if s.rim_auto { " (surface)" } else { "" },
            s.diameter,
            s.wall,
            s.sump,
            s.loss.label(),
            s.inflow,
            if s.population > 0.0 || s.units > 0.0 { format!(", population {}, units {}", s.population, s.units) } else { String::new() }
        ));
    }
    for (i, q) in net.pipes.iter().enumerate() {
        out.push(format!(
            "  {} {} → {}: {} (ID {:.1} OD {:.1} mm) {} n {}, L {:.2} m, inverts {:.3} / {:.3}{} ({:.2}%){}",
            q.id,
            q.from,
            q.to,
            q.size_label(),
            q.shape.rise() * 1000.0,
            q.outside_rise() * 1000.0,
            q.material,
            q.n,
            net.length(i),
            q.inv_start,
            q.inv_end,
            if q.locked { " locked" } else { "" },
            net.slope(i) * 100.0,
            if q.fixed_size { ", size fixed" } else { "" }
        ));
    }
    for c in &net.catchments {
        out.push(format!("  Catchment '{}' → {}: {:.4} ha, C {:.3}{}", c.name, c.structure, c.area, c.c, c.tc.map_or(String::new(), |t| format!(", Tc {t} min"))));
    }
    if let Some(r) = &net.rational {
        out.push(format!("  Flows: rational method, {}, inlet time {} min{}.", r.curve.text(), r.inlet_time, if r.source.is_empty() { String::new() } else { format!(" ({})", r.source) }));
    }
    if let Some(s) = &net.sanitary {
        out.push(format!("  Flows: sanitary loads, {}.", s.text()));
    }
    if !net.rules.min_slope_by_d.is_empty() || net.rules.min_diameter > 0.0 {
        out.push(format!(
            "  Least diameter {:.0} mm; least slope by diameter: {}.",
            net.rules.min_diameter * 1000.0,
            net.rules.min_slope_by_d.iter().map(|e| format!("{:.0} mm {:.2}%", e[0] * 1000.0, e[1] * 100.0)).collect::<Vec<_>>().join(", ")
        ));
    }
    if !net.kind.gravity() {
        let w = civil_engine::hydraulics::waternet::setup(net);
        out.push(format!(
            "  Water: {}, finished surface {}, samples every {} m, up to {} m deeper before a bend; demand ×{} max day, ×{} peak hour; pressure {}–{} m, velocity {}–{} m/s, fire residual {} m{}.",
            w.method.label(),
            if w.finished.is_empty() { "none" } else { &w.finished },
            w.step,
            w.extra_cover,
            w.max_day,
            w.peak_hour,
            w.min_pressure,
            w.max_pressure,
            w.min_velocity,
            w.max_velocity,
            w.fire_residual,
            if w.patterns.is_empty() { String::new() } else { format!("; patterns {}", w.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")) }
        ));
        for s in &net.structures {
            if let Some(n) = &s.water {
                let mut t = vec![n.fitting.label()];
                if n.fitting.is_valve() && !n.open {
                    t.push("CLOSED".into());
                }
                if n.demand != 0.0 {
                    t.push(format!("demand {:.3} l/s{}", n.demand * 1000.0, if n.pattern.is_empty() { String::new() } else { format!(" ({})", n.pattern) }));
                }
                if n.fire_flow > 0.0 {
                    t.push(format!("fire flow {:.1} l/s", n.fire_flow * 1000.0));
                }
                if let Some(src) = &n.source {
                    t.push(src.label());
                }
                out.push(format!("  {}: {}", s.id, t.join(", ")));
            }
        }
    }
    let run_cmd = if net.kind.gravity() { "RD_PIPERUN" } else { "RD_WATERRUN" };
    out.push(match pipenet::out_of_date(&p.core(), name) {
        None => format!("  Not computed yet: {run_cmd}."),
        Some(true) => format!("  Results OUT OF DATE (the surface or network changed): {run_cmd} again."),
        Some(false) => "  Results are current.".into(),
    });
    out
}

/// `RD_PIPENET CATALOG`: list the parts catalog (shipped plus the
/// project's `hydraulics/pipes/catalog.json`), writing that file from the
/// shipped one first when the project has none, to edit.
fn catalog_command(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    use civil_engine::hydraulics::catalog;
    let path = catalog::catalog_path(&p.dir);
    let wrote = if path.is_file() { None } else { Some(catalog::write_catalog_template(&p.dir)?) };
    let c = catalog::load_catalog(&p.dir)?;
    for m in &c.materials {
        let sizes: Vec<String> = m.sizes.iter().filter_map(|z| z.resolve().map(|(i, o, _)| format!("{:.0} ({:.1}/{:.1})", z.nominal, i * 1000.0, o * 1000.0))).collect();
        let kinds: Vec<&str> = m.kinds.iter().map(|k| k.word()).collect();
        host.push_output(&format!(
            "  {} [{}]: n {}, C {}, ε {} mm; nominal (ID/OD mm): {}",
            m.name,
            if kinds.is_empty() { "all".to_owned() } else { kinds.join(", ") },
            m.n,
            m.hazen_c.map_or("-".into(), |c| c.to_string()),
            m.roughness.map_or("-".into(), |e| e.to_string()),
            sizes.join(", ")
        ));
    }
    for s in &c.structures {
        host.push_output(&format!("  {}: {} {:.2} m inside, wall {:.3} m", s.name, s.kind.label(), s.inside, s.wall));
    }
    host.push_info(&say_the_buttons(&match wrote {
        Some(w) => format!("Civil-OCS: parts catalog written to {} (typical values: edit them to your suppliers'; to take them into a network, type RD_PIPENET <network> CATALOG).", w.display()),
        None => format!("Civil-OCS: parts catalog from {} over the shipped one (to take it into a network, type RD_PIPENET <network> CATALOG).", path.display()),
    }));
    Ok(())
}

/// `RD_PIPENET [name] [KIND=STORM|SANITARY|WATER] [options]`,
/// `RD_PIPENET LIST`, `RD_PIPENET CATALOG`, `RD_PIPENET <name>
/// INFO|DRAW|DELETE|CATALOG`. Bare, it opens [`PipeNetDialog`].
pub fn pipe_net(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(PipeNetDialog::new(&p))));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the network; RD_PIPENET takes no pick"));
        }
        let names = pipenet::network_names(&p.dir);
        if rest.eq_ignore_ascii_case("LIST") && opts.is_empty() {
            if names.is_empty() {
                host.push_info(&say_the_buttons("Civil-OCS: no pipe networks yet (RD_PIPENET makes them)."));
            }
            for n in &names {
                let status = match pipenet::out_of_date(&p.core(), n) {
                    None => "not computed",
                    Some(true) => "out of date",
                    Some(false) => "current",
                };
                host.push_output(&format!("  {n} ({status})"));
            }
            return Ok(());
        }
        if rest.eq_ignore_ascii_case("CATALOG") && opts.is_empty() {
            return catalog_command(host, &p);
        }
        let (rest, delete) = split_flag(&rest, "DELETE", names.iter().map(String::as_str));
        let (rest, info) = split_flag(&rest, "INFO", names.iter().map(String::as_str));
        let (rest, redraw) = split_flag(&rest, "DRAW", names.iter().map(String::as_str));
        let (rest, recatalog) = split_flag(&rest, "CATALOG", names.iter().map(String::as_str));
        let mut opts = opts;
        let kind = take(&mut opts, "KIND").map(|v| net_kind(&v)).transpose()?;
        let name = rest.replace('_', " ").trim().to_owned();
        if name.is_empty() {
            return Err("Name the network: RD_PIPENET <name> [SURF=] [ALIGN= EVERY=] [AT=x,y;…] …".into());
        }
        let existing = pipenet::find_network(&p.dir, &name);
        if delete || info || redraw {
            let (real, net) = pipenet::load_network(&p.dir, &name)?;
            if info {
                for l in info_lines(&p, &real, &net) {
                    host.push_output(&l);
                }
                host.push_info(&format!("Civil-OCS: pipe network '{real}'."));
                return Ok(());
            }
            if redraw {
                host.push_undo(&undo_cmd("RD_PIPENET"));
                draw::ensure_layers(host);
                let n = draw_plan(host, &p, &real, &net);
                let aligns = view_alignments(&p, &net, None);
                let pv = if aligns.is_empty() { 0 } else { super::profile::redraw_drawn_views(host, &p, &aligns) };
                let sv = redraw_all_sections(host, &p);
                host.bump_geometry();
                host.set_dirty();
                host.push_info(&format!("Civil-OCS: pipe network '{real}' drawn ({n_plan_entities}; {}, {} redrawn).", plural(pv, "profile view"), plural(sv, "section view group"), n_plan_entities = plural(n, "plan entity")));
                for note in super::profile::network_out_of_view(host, &p, &real, &net) {
                    host.push_output(&format!("  Of '{real}', {note}."));
                }
                return Ok(());
            }
            host.push_undo(&undo_cmd("RD_PIPENET"));
            let erased = draw::erase_tagged(host, &crate::pipedraw::PLAN_LAYERS, &Tag::bare(crate::pipedraw::TAG_KIND, &real));
            let aligns = view_alignments(&p, &net, None);
            let moved = pipenet::delete_network(&p.dir, &real)?;
            let pv = if aligns.is_empty() { 0 } else { super::profile::redraw_drawn_views(host, &p, &aligns) };
            redraw_all_sections(host, &p);
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("Civil-OCS: pipe network '{real}' moved to {} ({erased_plan_entities} erased, {} redrawn).", moved.display(), plural(pv, "profile view"), erased_plan_entities = plural(erased, "plan entity")));
            return Ok(());
        }
        let catalog = civil_engine::hydraulics::catalog::load_catalog(&p.dir)?;
        let mut kind_said = None;
        let (real, mut net) = match &existing {
            Some(r) => {
                let (real, mut net) = pipenet::load_network(&p.dir, r)?;
                if let Some(k) = kind.filter(|k| *k != net.kind) {
                    net.set_kind(k, &catalog);
                    kind_said = Some(format!("KIND={} (the catalog's {} parts and rules)", k.word(), k.label()));
                }
                (real, net)
            }
            None => {
                let n = pipenet::check_network_name(&name)?;
                let mut net = PipeNetwork::default();
                // Existing ground, else the first surface that is not a
                // grading or volume surface (SURF= overrides it below).
                if let Some(s) = pipenet::default_surface(&p.surfaces()) {
                    net.surface = s;
                }
                // The catalog's parts for its kind (storm unless KIND=).
                net.set_kind(kind.unwrap_or_default(), &catalog);
                if let Some(k) = kind {
                    kind_said = Some(format!("KIND={}", k.word()));
                }
                (n, net)
            }
        };
        if recatalog {
            // The catalog's parts again, keeping the sizes and default
            // material chosen (where the catalog still has it).
            let (sizes, mat) = (net.parts.sizes.clone(), net.parts.default_material.clone());
            net.parts = catalog.parts_for(net.kind);
            net.parts.sizes = sizes;
            if net.parts.material(&mat).is_some() {
                net.parts.default_material = mat;
            }
            net.reparts();
            kind_said.get_or_insert_with(|| "parts from the catalog again".to_owned());
        }
        let old_alignment = net.alignment.clone();
        let (mut said, lay) = apply_net_options(&mut net, &opts)?;
        if let Some(k) = kind_said {
            said.insert(0, k);
        }
        // Names as the project spells them.
        if !net.alignment.is_empty() {
            net.alignment = p.alignment(&net.alignment)?.name.unwrap_or_else(|| net.alignment.clone());
        }
        if let Some(s) = pipenet::network_surface(&p.core(), &net)? {
            net.surface = s.name;
        }
        let mut laid = String::new();
        let replaced = net.structures.len();
        if let Some(pts) = &lay.at {
            pipenet::layout_points(&mut net, pts)?;
            laid = format!("laid out at {} points", pts.len());
        } else if let Some(every) = lay.every {
            if net.alignment.is_empty() {
                return Err("EVERY= lays the network along an alignment: give ALIGN= too".into());
            }
            let a = load(host, &net.alignment)?;
            let (s0, s1) = (a.sta_start, a.sta_start + a.length);
            let (mut from, mut to) = (lay.start.unwrap_or(s0), lay.end.unwrap_or(s1));
            if from > to {
                std::mem::swap(&mut from, &mut to);
            }
            if from < s0 - 1e-6 || to > s1 + 1e-6 {
                return Err(format!("START/END outside the alignment ({} to {})", civil_engine::format::format_station(s0, 2), civil_engine::format::format_station(s1, 2)));
            }
            let stations = if lay.back { pipenet::spaced_stations(to, from, every)? } else { pipenet::spaced_stations(from, to, every)? };
            let pts = pipenet::alignment_points(&a, &stations, lay.offset)?;
            pipenet::layout_points(&mut net, &pts)?;
            laid = format!("laid out along '{}' every {every} m ({} structures, flowing {})", net.alignment, pts.len(), if lay.back { "back" } else { "ahead" });
            if every > net.rules.max_length {
                host.push_output(&format!("  The spacing {every} m is over the maximum pipe length {} m.", net.rules.max_length));
            }
        }
        if let Some(z) = lay.off_z {
            // Structures off the surface take this rim, as set by hand.
            let g = Ground::of(&p, &net)?;
            let off = g.with(|f| pipenet::rims_from_ground(&mut net, f));
            for s in net.structures.iter_mut().filter(|s| off.contains(&s.id)) {
                s.rim = z;
                s.rim_auto = false;
            }
        }
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, Some(&old_alignment), !laid.is_empty(), "RD_PIPENET")?;
        let mut msg = format!("Civil-OCS: pipe network '{real}' {}", if existing.is_some() { "updated" } else { "made" });
        if !laid.is_empty() {
            msg.push_str(&format!(", {laid}"));
            if replaced > 0 {
                msg.push_str(&format!(" (replacing {replaced} structures)"));
            }
        }
        if !said.is_empty() {
            msg.push_str(&format!("; set {}", said.join(" ")));
        }
        msg.push_str(&format!("; {tail}."));
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// Options of one structure (`RD_STRUCTADD`, `RD_STRUCTEDIT`); the
/// options left for the caller.
fn apply_struct_options(net: &mut PipeNetwork, k: usize, opts: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let mut left = Vec::new();
    let mut wall_set = false;
    for (key, v) in opts {
        let s = &mut net.structures[k];
        match key.as_str() {
            "KIND" => {
                let kind = StructKind::parse(v).ok_or_else(|| format!("KIND={v}: {}", STRUCT_KINDS))?;
                if kind.is_end() && !s.kind.is_end() {
                    s.loss = LossMethod::None;
                    s.diameter = 0.0;
                    s.sump = 0.0;
                }
                s.kind = kind;
            }
            "WALL" => {
                s.wall = not_negative(key, v)?;
                wall_set = true;
            }
            "POP" => s.population = not_negative(key, v)?,
            "UNITS" => s.units = not_negative(key, v)?,
            "RIM" => {
                if v.eq_ignore_ascii_case("auto") {
                    s.rim_auto = true;
                } else {
                    s.rim = num(key, v)?;
                    s.rim_auto = false;
                }
            }
            "SUMP" => s.sump = not_negative(key, v)?,
            "D" => s.diameter = not_negative(key, v)?,
            "K" => s.loss = if clears(v) { LossMethod::None } else { LossMethod::Standard { k: not_negative(key, v)? } },
            "Q" => s.inflow = not_negative(key, v)?,
            "AT" => {
                let pt = xy_point(key, v)?;
                s.x = pt.e;
                s.y = pt.n;
            }
            _ => left.push((key.clone(), v.clone())),
        }
    }
    if !wall_set && opts.iter().any(|(k, _)| k == "D" || k == "KIND") {
        // The catalog wall of its new size (0 when the catalog has none).
        let s = &net.structures[k];
        net.structures[k].wall = net.parts.structure_wall(s.kind, s.diameter);
    }
    Ok(left)
}

const STRUCT_KINDS: &str = "manhole, junction, grate, curb, outfall, headwall, cleanout, valve, fitting or hydrant";

/// `RD_STRUCTADD <network> AT=x,y [KIND=] [ID=] [RIM=] [D=] [SUMP=] [K=]
/// [Q=] [TO=<id>|FROM=<id>] [SIZE=<mm>]`; with no `AT=`, a pick.
pub fn struct_add(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_STRUCTADD")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: RD_STRUCTADD takes a point (AT=x,y), not an object"));
        }
        let (real, mut net) = which_net(&p, &rest, "RD_STRUCTADD")?;
        if !opts.iter().any(|(k, _)| k == "AT") {
            let pick = PickStructure::new(&net, &opts, line(&["RD_STRUCTADD", &real.replace(' ', "_"), &opts_text(&opts)]));
            host.start_interactive(crate::commands::polished(Box::new(pick)));
            return Ok(());
        }
        let id = take(&mut opts, "ID");
        let to = take(&mut opts, "TO");
        let from = take(&mut opts, "FROM");
        let size = take(&mut opts, "SIZE").map(|v| mm("SIZE", &v)).transpose()?;
        if to.is_some() && from.is_some() {
            return Err("TO= (the new structure drains to it) or FROM= (it drains into the new one), not both".into());
        }
        let kind = match opts.iter().find(|(k, _)| k == "KIND") {
            Some((_, v)) => StructKind::parse(v).ok_or_else(|| format!("KIND={v}: {STRUCT_KINDS}"))?,
            None => StructKind::Manhole,
        };
        let mut s = net.new_structure(kind, 0.0, 0.0);
        if let Some(id) = id {
            if net.struct_index(&id).is_some() {
                return Err(format!("The network already has a structure {id}"));
            }
            s.id = id;
        }
        net.structures.push(s);
        let k = net.structures.len() - 1;
        let left = apply_struct_options(&mut net, k, &opts)?;
        if let Some((key, _)) = left.first() {
            return Err(format!("Unknown option '{key}' (AT, KIND, ID, RIM, D, WALL, SUMP, K, Q, POP, UNITS, TO, FROM, SIZE)"));
        }
        let sid = net.structures[k].id.clone();
        let mut joined = String::new();
        for (a, b) in [(Some(sid.clone()), to.clone()), (from.clone(), Some(sid.clone()))] {
            let (Some(a), Some(b)) = (a, b) else { continue };
            let other = if a == sid { &b } else { &a };
            let oi = net.struct_index(other).ok_or_else(|| format!("No structure {other} in '{real}'"))?;
            let other_id = net.structures[oi].id.clone();
            let (a, b) = if a == sid { (sid.clone(), other_id) } else { (other_id, sid.clone()) };
            let mut pipe = net.new_pipe(&a, &b);
            if let Some(d) = size {
                net.size_pipe(&mut pipe, d);
            }
            joined = format!(", joined by {} from {a} to {b}", pipe.id);
            net.pipes.push(pipe);
        }
        net.check()?;
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, None, false, "RD_STRUCTADD")?;
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        host.push_info(&format!("Civil-OCS: {} {sid} added to '{real}'{joined}; {tail}.", net.structures[k].kind.label()));
        Ok(())
    });
}

/// `RD_STRUCTADD`'s point pick: one click, then the typed line with
/// `AT=`.
pub(super) struct PickStructure {
    line: String,
    /// What follows the cursor (ux-interaction break 3): the structure's
    /// outline at its true outside size (never smaller than a mark, so a
    /// fitting shows too), and the centre of the structure its `TO=` or
    /// `FROM=` pipe will join, when one is named and found.
    radius: f64,
    joins: Option<[f64; 2]>,
}

impl PickStructure {
    /// The largest outline the preview draws (m): far past any structure.
    const MAX_PREVIEW_RADIUS: f64 = 100.0;

    /// The pick for the typed `line` (everything but `AT=`), sized and
    /// linked from the options the click will run with. An option the
    /// command would refuse is not judged here: it refuses after the click.
    pub(super) fn new(net: &PipeNetwork, opts: &[(String, String)], line: String) -> Self {
        let get = |k: &str| opts.iter().rev().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        let kind = get("KIND").and_then(StructKind::parse).unwrap_or(StructKind::Manhole);
        let mut s = net.new_structure(kind, 0.0, 0.0);
        if let Some(d) = get("D").and_then(|v| v.parse::<f64>().ok()).filter(|d| d.is_finite() && *d >= 0.0) {
            s.diameter = d;
            s.wall = net.parts.structure_wall(kind, d);
        }
        let joins = get("TO").or(get("FROM")).and_then(|id| net.struct_index(id)).map(|i| [net.structures[i].x, net.structures[i].y]);
        // A size no structure has (a typo the command refuses after the
        // click, or one that overflows) is not sent to the host as a
        // circle: the mark alone follows the cursor.
        let radius = Some(s.outside() / 2.0).filter(|r| r.is_finite() && *r <= Self::MAX_PREVIEW_RADIUS).unwrap_or(0.0);
        Self { line, radius, joins }
    }

    /// The outline, the centre cross and the pipe to be, at `pt`.
    fn wires(&self, pt: [f64; 3]) -> Vec<PreviewWire> {
        use crate::station_pick::{mark_size, picked_marks, TICK};
        let r = self.radius.max(mark_size() / 2.0);
        let mut wires = vec![PreviewWire::Circle { center: [pt[0], pt[1], 0.0], radius: r, color: Some(TICK) }];
        wires.extend(picked_marks(&[pt], mark_size()));
        if let Some(j) = self.joins {
            wires.push(PreviewWire::Polyline { points: vec![[j[0], j[1], 0.0], [pt[0], pt[1], 0.0]], color: Some(TICK) });
        }
        wires
    }
}

impl InteractiveCommand for PickStructure {
    fn prompt(&self) -> String {
        "RD_STRUCTADD  Pick the structure's centre:".into()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("{} AT={},{}", self.line, pt[0], pt[1]))
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.wires(pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        CommandStep::Done
    }
}

/// `RD_PIPEADD <network> FROM=<id> TO=<id> [ID=] [D=<mm>] [MATERIAL=]
/// [N=] [SHAPE=box SPAN=<mm> RISE=<mm>]`.
pub fn pipe_add(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPEADD")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: RD_PIPEADD names its structures (FROM= TO=)"));
        }
        let (real, mut net) = which_net(&p, &rest, "RD_PIPEADD")?;
        let (Some(from), Some(to)) = (take(&mut opts, "FROM"), take(&mut opts, "TO")) else {
            return Err(format!("RD_PIPEADD {} FROM=<upstream structure> TO=<downstream structure> [D=<mm>]", real.replace(' ', "_")));
        };
        let fi = net.struct_index(&from).ok_or_else(|| format!("No structure {from} in '{real}'"))?;
        let ti = net.struct_index(&to).ok_or_else(|| format!("No structure {to} in '{real}'"))?;
        let mut pipe = net.new_pipe(&net.structures[fi].id.clone(), &net.structures[ti].id.clone());
        if let Some(id) = take(&mut opts, "ID") {
            if net.pipe_index(&id).is_some() {
                return Err(format!("The network already has a pipe {id}"));
            }
            pipe.id = id;
        }
        net.pipes.push(pipe);
        let i = net.pipes.len() - 1;
        apply_pipe_options(&mut net, i, &opts)?;
        net.check()?;
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, None, false, "RD_PIPEADD")?;
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        let q = &net.pipes[i];
        host.push_info(&format!("Civil-OCS: pipe {} ({}) from {} to {} added to '{real}', inverts {:.3} / {:.3}; {tail}.", q.id, q.shape.label(), q.from, q.to, q.inv_start, q.inv_end));
        Ok(())
    });
}

/// Options of one pipe (`RD_PIPEADD`, `RD_PIPEEDIT`).
fn apply_pipe_options(net: &mut PipeNetwork, i: usize, opts: &[(String, String)]) -> Result<(), String> {
    let mut shape_word: Option<String> = None;
    let (mut span, mut rise) = (None, None);
    for (k, v) in opts {
        match k.as_str() {
            "D" => {
                // A nominal size: the catalog part of the pipe's material
                // (its inside diameter and wall) when it has that size.
                let d = mm(k, v)?;
                let mut p = net.pipes[i].clone();
                net.size_pipe(&mut p, d);
                p.fixed_size = true;
                net.pipes[i] = p;
            }
            "SHAPE" => shape_word = Some(v.to_ascii_lowercase()),
            "SPAN" => span = Some(mm(k, v)?),
            "RISE" => rise = Some(mm(k, v)?),
            "MATERIAL" => {
                let m = net.parts.material(v).cloned().ok_or_else(|| format!("MATERIAL={v}: one of {}", net.parts.materials.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")))?;
                let mut p = net.pipes[i].clone();
                net.set_material(&mut p, &m);
                net.pipes[i] = p;
            }
            "WALL" => {
                // In mm, as D=.
                net.pipes[i].wall = Some(not_negative(k, v)? / 1000.0);
            }
            "N" => {
                let n = positive(k, v)?;
                if n >= 1.0 {
                    return Err(format!("N={v}: a Manning n under 1"));
                }
                net.pipes[i].n = n;
            }
            "INV" => {
                if v.eq_ignore_ascii_case("auto") {
                    net.pipes[i].locked = false;
                } else {
                    let (a, b) = v.split_once(',').ok_or_else(|| format!("INV={v}: upstream,downstream or auto"))?;
                    net.pipes[i].inv_start = num(k, a)?;
                    net.pipes[i].inv_end = num(k, b)?;
                    net.pipes[i].locked = true;
                    // Straight between the inverts given (a water pipe's
                    // profile is dropped).
                    net.pipes[i].profile.clear();
                }
            }
            "FIXED" => net.pipes[i].fixed_size = yes(k, v)?,
            _ => return Err(format!("Unknown option '{k}' (D, SHAPE, SPAN, RISE, MATERIAL, N, WALL, INV, FIXED)")),
        }
    }
    match shape_word.as_deref() {
        None if span.is_some() || rise.is_some() => {
            if let PipeShape::Box { span: s0, rise: r0 } = net.pipes[i].shape {
                net.pipes[i].shape = PipeShape::Box { span: span.unwrap_or(s0), rise: rise.unwrap_or(r0) };
            } else {
                return Err("SPAN= and RISE= are for SHAPE=box".into());
            }
        }
        None => {}
        Some("box") => {
            let (Some(s), Some(r)) = (span.or(match net.pipes[i].shape { PipeShape::Box { span, .. } => Some(span), _ => None }), rise.or(match net.pipes[i].shape { PipeShape::Box { rise, .. } => Some(rise), _ => None })) else {
                return Err("SHAPE=box needs SPAN= and RISE= (mm)".into());
            };
            net.pipes[i].shape = PipeShape::Box { span: s, rise: r };
            net.pipes[i].fixed_size = true;
            // A box has no catalog part (WALL= gives its wall).
            net.pipes[i].nominal = None;
            if !opts.iter().any(|(k, _)| k == "WALL") {
                net.pipes[i].wall = None;
            }
        }
        Some("circular" | "circle" | "round") => {
            if let PipeShape::Box { rise, .. } = net.pipes[i].shape {
                let mut p = net.pipes[i].clone();
                net.size_pipe(&mut p, rise);
                net.pipes[i] = p;
            }
        }
        Some(other) => return Err(format!("SHAPE={other}: circular or box")),
    }
    Ok(())
}

/// `RD_PIPEDEL <network> <pipe>[,<pipe>…]` or `RD_PIPEDEL <network>
/// STRUCT=<id>[,<id>…]` (a structure and its pipes).
pub fn pipe_del(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPEDEL")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let structs = take(&mut opts, "STRUCT");
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (STRUCT=)"));
        }
        let (real, mut net, ids) = match &structs {
            Some(s) => {
                let (r, n) = which_net(&p, &rest, "RD_PIPEDEL")?;
                (r, n, s.clone())
            }
            None => net_and_id(&p, &rest, None, "RD_PIPEDEL")?,
        };
        let mut gone = Vec::new();
        for id in ids.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if structs.is_some() {
                let k = net.struct_index(id).ok_or_else(|| format!("No structure {id} in '{real}'"))?;
                let pipes = net.remove_structure(k);
                gone.push(if pipes.is_empty() { id.to_owned() } else { format!("{id} (and {})", pipes.join(", ")) });
            } else {
                let i = net.pipe_index(id).ok_or_else(|| format!("No pipe {id} in '{real}'"))?;
                gone.push(net.pipes.remove(i).id);
            }
        }
        if gone.is_empty() {
            return Err("Name what to delete: RD_PIPEDEL <network> <pipe,…> or STRUCT=<id,…>".into());
        }
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, None, false, "RD_PIPEDEL")?;
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        host.push_info(&format!("Civil-OCS: deleted from '{real}': {}; {tail}.", gone.join(", ")));
        Ok(())
    });
}

/// `RD_STRUCTEDIT <network> <id> [RIM=<z>|auto] [SUMP=] [D=] [K=|none]
/// [KIND=] [AT=x,y] [Q=]`.
pub fn struct_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_STRUCTEDIT")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let id = take(&mut opts, "ID");
        let (real, mut net, id) = net_and_id(&p, &rest, id.as_deref(), "RD_STRUCTEDIT")?;
        let k = net.struct_index(&id).ok_or_else(|| format!("No structure {id} in '{real}' ({})", net.structures.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")))?;
        if opts.is_empty() {
            return Err(format!("RD_STRUCTEDIT {} {id} RIM=<z>|auto SUMP= D= K= KIND= AT=x,y Q=", real.replace(' ', "_")));
        }
        let left = apply_struct_options(&mut net, k, &opts)?;
        if let Some((key, _)) = left.first() {
            return Err(format!("Unknown option '{key}' (RIM, SUMP, D, WALL, K, KIND, AT, Q, POP, UNITS)"));
        }
        net.check()?;
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, None, false, "RD_STRUCTEDIT")?;
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        let s = &net.structures[k];
        host.push_info(&format!("Civil-OCS: structure {} of '{real}': {} rim {:.3}, size {:.2} m, sump {:.2} m, loss {}; {tail}.", s.id, s.kind.label(), s.rim, s.diameter, s.sump, s.loss.label()));
        Ok(())
    });
}

/// `RD_PIPEEDIT <network> <id> [D=<mm>] [SHAPE=] [SPAN=] [RISE=]
/// [INV=up,down|auto] [MATERIAL=] [N=] [FIXED=yes|no]`.
pub fn pipe_edit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPEEDIT")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let id = take(&mut opts, "ID");
        let (real, mut net, id) = net_and_id(&p, &rest, id.as_deref(), "RD_PIPEEDIT")?;
        let i = net.pipe_index(&id).ok_or_else(|| format!("No pipe {id} in '{real}' ({})", net.pipes.iter().map(|s| s.id.as_str()).collect::<Vec<_>>().join(", ")))?;
        if opts.is_empty() {
            return Err(format!("RD_PIPEEDIT {} {id} D=<mm> INV=up,down|auto MATERIAL= N= SHAPE= FIXED=", real.replace(' ', "_")));
        }
        apply_pipe_options(&mut net, i, &opts)?;
        net.check()?;
        let notes = refresh(&p, &mut net)?;
        let tail = save_and_draw(host, &p, &real, &net, None, false, "RD_PIPEEDIT")?;
        for n in notes {
            host.push_output(&format!("  {n}"));
        }
        let q = &net.pipes[i];
        host.push_info(&format!(
            "Civil-OCS: pipe {} of '{real}': {} {} n {}, inverts {:.3} / {:.3}{} ({:.2}%); {tail}.",
            q.id,
            q.shape.label(),
            q.material,
            q.n,
            q.inv_start,
            q.inv_end,
            if q.locked { " (locked)" } else { "" },
            net.slope(i) * 100.0
        ));
        Ok(())
    });
}

/// `RD_PIPEFLOW <network> STRUCT=<id> Q=<m³/s> [STRUCT= Q= …]`,
/// `RD_PIPEFLOW <network> LIST`, `RD_PIPEFLOW <network> CLEAR`,
/// `RD_PIPEFLOW <network> RATIONAL RP=<years> [TI=<min>]`,
/// `RD_PIPEFLOW <network> RATIONAL OFF`.
pub fn pipe_flow(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPEFLOW")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let (mut opts, _, rest) = split_args(args);
        let names = pipenet::network_names(&p.dir);
        let (rest, list) = split_flag(&rest, "LIST", names.iter().map(String::as_str));
        let (rest, clear) = split_flag(&rest, "CLEAR", names.iter().map(String::as_str));
        let (rest, off) = split_flag(&rest, "OFF", names.iter().map(String::as_str));
        let (rest, rational) = split_flag(&rest, "RATIONAL", names.iter().map(String::as_str));
        let (rest, sanitary) = split_flag(&rest, "SANITARY", names.iter().map(String::as_str));
        if off && !rational && !sanitary {
            return Err("OFF follows RATIONAL or SANITARY: RD_PIPEFLOW <network> RATIONAL OFF".into());
        }
        let (real, mut net) = which_net(&p, &rest, "RD_PIPEFLOW")?;
        if sanitary {
            return set_sanitary(host, &p, &real, net, &opts, off);
        }
        if rational {
            return super::runoff::set_rational(host, &p, &real, net, &mut opts, off);
        }
        if list {
            let (qp, _) = pipecalc::network_flows(&net)?;
            if let Some(r) = &net.rational {
                host.push_output(&format!("  Pipe flows from the rational method: {}, inlet time {} min (inflows below are base flows).", r.curve.text(), r.inlet_time));
            }
            for s in &net.structures {
                host.push_output(&format!("  {} {}: inflow {} m³/s", s.id, s.kind.label(), s.inflow));
            }
            for (q, v) in net.pipes.iter().zip(qp) {
                host.push_output(&format!("  {} carries {v:.4} m³/s", q.id));
            }
            host.push_info(&format!("Civil-OCS: flows of '{real}'."));
            return Ok(());
        }
        let mut set = Vec::new();
        if clear {
            for s in &mut net.structures {
                s.inflow = 0.0;
            }
            set.push("every inflow cleared".to_owned());
        }
        let mut current: Option<usize> = None;
        for (k, v) in &opts {
            match k.as_str() {
                "STRUCT" => current = Some(net.struct_index(v).ok_or_else(|| format!("No structure {v} in '{real}'"))?),
                "Q" => {
                    let s = current.take().ok_or("Q= follows STRUCT=<id>")?;
                    net.structures[s].inflow = not_negative(k, v)?;
                    set.push(format!("{} {} m³/s", net.structures[s].id, v));
                }
                _ => return Err(format!("Unknown option '{k}' (STRUCT= Q=, LIST, CLEAR)")),
            }
        }
        if current.is_some() {
            return Err("STRUCT= needs its Q= after it".into());
        }
        if set.is_empty() {
            return Err(format!("RD_PIPEFLOW {} STRUCT=<id> Q=<m³/s> [STRUCT= Q= …] | LIST | CLEAR", real.replace(' ', "_")));
        }
        pipenet::save_network(&p.dir, &real, &net)?;
        let (qp, _) = pipecalc::network_flows(&net)?;
        let out_q = net.structures.iter().enumerate().filter(|(k, _)| net.outlet(*k).is_none()).map(|(k, s)| (s.id.clone(), net.inlets(k).iter().map(|&i| qp[i]).sum::<f64>())).collect::<Vec<_>>();
        host.push_info(&format!(
            "Civil-OCS: inflows of '{real}': {}; at the outfalls {}{}.",
            set.join(", "),
            out_q.iter().map(|(s, q)| format!("{s} {q:.4} m³/s")).collect::<Vec<_>>().join(", "),
            name_the_buttons(if pipenet::load_results(&p.dir, &real).is_some() { "; results now out of date (RD_PIPERUN)" } else { "" })
        ));
        Ok(())
    });
}

/// What `RD_PIPEDRAW` draws.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct DrawWhat {
    pub(super) plan: bool,
    pub(super) three_d: bool,
    pub(super) profile: Option<String>,
    /// `PROFILE` with no view named: the profile views of the network's
    /// alignment and of every alignment its pipes cross (hunt 3: the help
    /// gave it, and `Storm1 PROFILE` read as a network of that name).
    pub(super) profiles: bool,
    pub(super) sections: bool,
    /// `3D=`: the 3D polylines to draw from now on.
    pub(super) mode: Option<Draw3D>,
}

impl DrawWhat {
    /// Nothing named: everything (plan, 3D, the views of its alignment and
    /// of those it crosses, the section views).
    pub(super) fn all(&self) -> bool {
        !self.plan && !self.three_d && self.profile.is_none() && !self.profiles && !self.sections
    }
}

/// `RD_PIPEDRAW`'s line: the networks (`*`: every one) and what to draw.
pub(super) fn parse_pipe_draw(args: &str, names: &[String]) -> Result<(Vec<String>, DrawWhat), String> {
    let (mut opts, hex, rest) = split_args(args);
    if let Some(h) = hex {
        return Err(format!("#{h}: name the network; RD_PIPEDRAW takes no pick"));
    }
    let mut w = DrawWhat { profile: take(&mut opts, "PROFILE").map(|v| v.replace('_', " ")), ..Default::default() };
    // `PROFILE=` with nothing after it is the word `PROFILE`.
    if w.profile.as_deref().is_some_and(|v| v.trim().is_empty()) {
        w.profile = None;
        w.profiles = true;
    }
    if let Some(v) = take(&mut opts, "3D") {
        w.mode = Some(Draw3D::parse(&v).ok_or_else(|| format!("3D={v}: CENTER, ALL or OFF"))?);
        w.three_d = true;
    }
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (RD_PIPEDRAW <network>|* [PLAN] [3D] [3D=CENTER|ALL|OFF] [PROFILE[=<view>]] [SECTIONS])"));
    }
    let mut words: Vec<String> = rest.split_whitespace().map(str::to_owned).collect();
    // Flags peel off the end, so a network named like one still reads.
    loop {
        let whole = words.join(" ");
        if names.iter().any(|n| n.eq_ignore_ascii_case(&whole) || n.eq_ignore_ascii_case(&whole.replace('_', " "))) {
            break;
        }
        match words.last().map(|s| s.to_ascii_uppercase()).as_deref() {
            Some("PLAN") => w.plan = true,
            Some("PROFILE") => w.profiles = true,
            Some("3D") => w.three_d = true,
            Some("SECTIONS") => w.sections = true,
            _ => break,
        }
        words.pop();
    }
    let name = words.join(" ").replace('_', " ");
    let targets = if name.trim() == "*" {
        if names.is_empty() {
            return Err("No pipe networks yet: make one with RD_PIPENET".into());
        }
        names.to_vec()
    } else if name.trim().is_empty() {
        match names.len() {
            0 => return Err("No pipe networks yet: make one with RD_PIPENET".into()),
            1 => names.to_vec(),
            _ => return Err(format!("Name the network, or * for every one (RD_PIPEDRAW <network>|* …): {}", names.join(", "))),
        }
    } else {
        vec![name.trim().to_owned()]
    };
    Ok((targets, w))
}

/// `RD_PIPEDRAW <network>|* [PLAN] [3D] [3D=CENTER|ALL|OFF]
/// [PROFILE=<view>] [SECTIONS]`: redraw networks explicitly (U1). With
/// nothing named, everything: the plan, the 3D polylines, the drawn
/// profile views of its alignment and of the alignments its pipes cross,
/// and the drawn section views. One undo group.
pub fn pipe_draw(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        // A bare press of the button: its dialog (`forms.rs`).
        if args.trim().is_empty() && super::forms::bare(host, "RD_PIPEDRAW")? {
            return Ok(());
        }
        let p = project::current(host)?;
        let names = pipenet::network_names(&p.dir);
        let (targets, w) = parse_pipe_draw(args, &names)?;
        let all = w.all();
        let mut nets = Vec::new();
        for t in &targets {
            nets.push(pipenet::load_network(&p.dir, t)?);
        }
        let view = match &w.profile {
            Some(name) => Some(p.profile_views().into_iter().find(|v| v.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("No profile view '{name}' in the project"))?),
            None => None,
        };
        host.push_undo(&undo_cmd("RD_PIPEDRAW"));
        draw::ensure_layers(host);
        let mut count = 0;
        let mut aligns: Vec<String> = Vec::new();
        for (real, net) in &mut nets {
            if let Some(m) = w.mode.filter(|m| *m != net.draw3d) {
                net.draw3d = m;
                pipenet::save_network(&p.dir, real, net)?;
            }
            if all || w.plan || w.three_d {
                count += draw_plan_parts(host, &p, real, net, all || w.plan, all || w.three_d);
            }
            if all || w.profiles {
                for a in view_alignments(&p, net, None) {
                    if !aligns.iter().any(|x| x.eq_ignore_ascii_case(&a)) {
                        aligns.push(a);
                    }
                }
            }
        }
        let mut pv = if aligns.is_empty() { 0 } else { super::profile::redraw_drawn_views(host, &p, &aligns) };
        if let Some(v) = &view {
            pv += super::profile::redraw_view_list(host, &p, &[v]);
        }
        let sv = if all || w.sections { redraw_all_sections(host, &p) } else { 0 };
        host.bump_geometry();
        host.set_dirty();
        let names: Vec<&str> = nets.iter().map(|(n, _)| n.as_str()).collect();
        host.push_info(&format!("Civil-OCS: pipe {} {} drawn ({}; {}, {} redrawn).", one_or(names.len(), "network", "networks"), names.join(", "), plural(count, "plan and 3D entity"), plural(pv, "profile view"), plural(sv, "section view group")));
        if all || w.profiles {
            for (real, net) in &nets {
                for note in super::profile::network_out_of_view(host, &p, real, net) {
                    host.push_output(&format!("  Of '{real}', {note}."));
                }
            }
        }
        Ok(())
    });
}

/// `RD_PIPEFLOW <network> SANITARY [LPCD=] [RETURN=] [PEAK=HARMON|BABBITT|<f>]
/// [PEAKMAX=] [MINF=] [INFIL=<l/s/km>] [INFILA=<l/s/ha>]
/// [ILLICIT=<l/s/ha>|<pct>%] [DENSITY=<people/ha>] [UNITQ=<l/unit/day>]
/// [QMIN=<l/s>] [STRUCT=<id> [POP=] [UNITS=] …]`, `… SANITARY OFF`: the
/// network's flows from sanitary loads (U1). The first call starts from
/// [`civil_engine::hydraulics::sanitary::SanitarySetup`]'s defaults; later
/// ones change only what they name.
pub(super) fn sanitary_options(net: &mut PipeNetwork, opts: &[(String, String)]) -> Result<Vec<String>, String> {
    use civil_engine::hydraulics::sanitary::Peaking;
    let mut s = net.sanitary.clone().unwrap_or_default();
    let mut said = Vec::new();
    let mut current: Option<usize> = None;
    for (k, v) in opts {
        match k.as_str() {
            "LPCD" => s.lpcd = positive(k, v)?,
            "RETURN" => s.return_factor = not_negative(k, v)?,
            "PEAK" => s.peaking = Peaking::parse(v).ok_or_else(|| format!("PEAK={v}: HARMON, BABBITT or a factor of 1 or more"))?,
            "PEAKMAX" => s.peak_max = if clears(v) { None } else { Some(positive(k, v)?) },
            "MINF" => s.min_factor = not_negative(k, v)?,
            "INFIL" => s.infil_km = not_negative(k, v)?,
            "INFILA" => s.infil_ha = not_negative(k, v)?,
            "ILLICIT" => match v.trim().strip_suffix('%') {
                Some(pct) => s.illicit_share = not_negative(k, pct)? / 100.0,
                None => s.illicit_ha = not_negative(k, v)?,
            },
            "DENSITY" => s.density = not_negative(k, v)?,
            "UNITQ" => s.unit_flow = not_negative(k, v)?,
            "QMIN" => s.min_design = not_negative(k, v)?,
            "STRUCT" => {
                current = Some(net.struct_index(v).ok_or_else(|| format!("No structure {v} in the network"))?);
                continue;
            }
            "POP" | "UNITS" => {
                let i = current.ok_or_else(|| format!("{k}= follows STRUCT=<id>"))?;
                let x = not_negative(k, v)?;
                if k == "POP" { net.structures[i].population = x } else { net.structures[i].units = x }
                said.push(format!("{} {k}={v}", net.structures[i].id));
                continue;
            }
            _ => return Err(format!("Unknown option '{k}' (LPCD, RETURN, PEAK, PEAKMAX, MINF, INFIL, INFILA, ILLICIT, DENSITY, UNITQ, QMIN, STRUCT= POP= UNITS=)")),
        }
        said.push(format!("{k}={v}"));
    }
    if net.structures.iter().any(|x| x.units > 0.0) && s.unit_flow <= 0.0 {
        return Err("Units need their flow: UNITQ=<l/unit/day>".into());
    }
    s.check()?;
    net.sanitary = Some(s);
    // The sanitary loads replace any rational-method runoff.
    net.rational = None;
    Ok(said)
}

fn set_sanitary(host: &mut dyn HostApi, p: &Project, real: &str, mut net: PipeNetwork, opts: &[(String, String)], off: bool) -> Result<(), String> {
    if off {
        if !opts.is_empty() {
            return Err("SANITARY OFF takes no options".into());
        }
        net.sanitary = None;
        pipenet::save_network(&p.dir, real, &net)?;
        host.push_info(&format!("Civil-OCS: '{real}' flows are the structures' inflows again (sanitary loads kept on the structures)."));
        return Ok(());
    }
    if net.kind != NetKind::Sanitary {
        return Err(format!("'{real}' is a {} network: sanitary loads are for a SANITARY one (RD_PIPENET {} KIND=SANITARY)", net.kind.label(), real.replace(' ', "_")));
    }
    let said = sanitary_options(&mut net, opts)?;
    net.check()?;
    pipenet::save_network(&p.dir, real, &net)?;
    let rows = civil_engine::hydraulics::sanitary::sanitary_table(&net)?;
    for r in &rows {
        host.push_output(&format!(
            "  {} from {}: P {:.0}, Qavg {:.3} l/s × M {:.3} = Qpeak {:.3}; infiltration {:.3}, inflow {:.3}; Qdesign {:.3} l/s",
            r.pipe, r.structure, r.sum_population, r.q_avg, r.peak, r.q_peak, r.q_infil, r.q_illicit, r.q_design
        ));
    }
    host.push_info(&format!(
        "Civil-OCS: sanitary flows of '{real}': {}{}{}.",
        net.sanitary.as_ref().map(|s| s.text()).unwrap_or_default(),
        if said.is_empty() { String::new() } else { format!("; set {}", said.join(" ")) },
        name_the_buttons(if pipenet::load_results(&p.dir, real).is_some() { "; results now out of date (RD_PIPERUN)" } else { "" })
    ));
    Ok(())
}

/// `RD_PIPERUN [network] [DESIGN]`.
pub fn pipe_run(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the network; RD_PIPERUN takes no pick"));
        }
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' (RD_PIPERUN [network] [DESIGN])"));
        }
        let names = pipenet::network_names(&p.dir);
        let (rest, design) = split_flag(&rest, "DESIGN", names.iter().map(String::as_str));
        let mut rest = rest;
        if rest.trim().is_empty() && names.len() > 1 {
            // Hunt 4: the list holds the networks this computes. A water
            // network in it was refused on the command line after OK
            // (`compute it with RD_WATERRUN …`); it has its own button.
            let mut gravity: Vec<String> = names.iter().filter(|n| pipenet::load_network(&p.dir, n).is_ok_and(|(_, net)| net.kind.gravity())).cloned().collect();
            match gravity.len() {
                0 => return Err("The project's networks are water (pressure) networks: compute them with RD_WATERRUN.".into()),
                1 => rest = gravity.remove(0),
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(PickNetwork { names: gravity, design, closed: false })));
                    return Ok(());
                }
            }
        }
        let (real, mut net) = which_net(&p, &rest, "RD_PIPERUN")?;
        if !net.kind.gravity() {
            return Err(format!("'{real}' is a water (pressure) network: compute it with RD_WATERRUN {} [SCENARIO=AVG|PEAKHOUR|MAXDAY|FIRE HYDRANT=<node> FLOW=<l/s>]", real.replace(' ', "_")));
        }
        if net.pipes.is_empty() {
            return Err(format!("'{real}' has no pipes yet: lay it out with RD_PIPENET {} ALIGN= EVERY= or AT=", real.replace(' ', "_")));
        }
        let mut notes = refresh(&p, &mut net)?;
        if design {
            let g = Ground::of(&p, &net)?;
            notes.extend(g.with(|f| pipecalc::design(&mut net, f))?);
        }
        pipenet::save_network(&p.dir, &real, &net)?;
        let hash = pipenet::inputs_hash(&p.core(), &net);
        let mut r = pipecalc::analyse(&real, &net, &hash)?;
        r.design = design;
        r.warnings.extend(notes.iter().cloned());
        let path = pipenet::save_results(&p.dir, &real, &r)?;
        let written = write_reports(host, &p, &real, &net, &r, false);
        let tail = save_and_draw(host, &p, &real, &net, None, true, "RD_PIPERUN")?;
        for w in &r.warnings {
            host.push_output(&format!("  {w}"));
        }
        let surch = r.pipes.iter().filter(|q| q.surcharged).count();
        let flood = r.structures.iter().filter(|s| s.flags.iter().any(|f| f.starts_with("flooding"))).count();
        for v in r.violations.iter().take(30) {
            host.push_output(&format!("  {} {}: {}", v.object, v.id, v.text));
        }
        if r.violations.len() > 30 {
            host.push_output(&format!("  … and {} more (see the violations report)", r.violations.len() - 30));
        }
        let mut msg = format!(
            "Civil-OCS: pipe network '{real}' {} ({} pipes: {surch} surcharged; {} flooding; {}); results in {}",
            if design { "designed and analysed" } else { "analysed" },
            r.pipes.len(), plural(flood, "structure"),
            plural(r.violations.len(), "violation"),
            path.display()
        );
        if !written.is_empty() {
            msg.push_str(&format!(". Reports: {}", written.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")));
        }
        msg.push_str(&format!("; network {tail}."));
        host.push_info(&msg);
        Ok(())
    });
}

/// The pipe, structure and violation reports of a run in `reports/`.
fn write_reports(host: &mut dyn HostApi, p: &Project, name: &str, net: &PipeNetwork, r: &NetResults, stale: bool) -> Vec<std::path::PathBuf> {
    let meta = crate::rptout::meta(p, None);
    let mut written = Vec::new();
    let mut reps = vec![(pipe_out::pipe_table(&meta, r, stale), "Pipes"), (pipe_out::structure_table(&meta, r, stale), "Structures"), (pipe_out::violations_table(&meta, r, stale), "PipeViolations")];
    if !r.sanitary.is_empty() {
        reps.push((pipe_out::sanitary_table(&meta, r, stale), "SanitarySewer"));
    }
    reps.push((pipe_out::quantity_table(&meta, name, net), "PipeQuantities"));
    if !r.storm.is_empty() {
        reps.push((pipe_out::storm_table(&meta, r, stale), "StormSewer"));
    }
    for (rep, suffix) in reps {
        let stem = format!("{}_{suffix}", project::file_stem(name));
        match crate::rptout::write(p, &stem, &rep, crate::rptout::Output::Both) {
            Ok(files) => written.extend(files.csv.into_iter().chain(files.html)),
            Err(e) => host.push_output(&format!("  Report not written: {e}")),
        }
    }
    written
}

/// Bare `RD_PIPERUN` with several networks: pick one.
struct PickNetwork {
    names: Vec<String>,
    design: bool,
    closed: bool,
}

impl InteractiveCommand for PickNetwork {
    fn prompt(&self) -> String {
        "RD_PIPERUN  Network to compute:".into()
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| {
            DialogDef::new("Compute a Pipe Network")
                .width(420.0)
                .with_control(DialogControl::Choice { id: "net".into(), label: "Network:".into(), options: self.names.clone(), default_index: 0 })
                .with_control(DialogControl::Checkbox { id: "design".into(), label: "Design: size the pipes and reset the inverts first".into(), default: self.design })
        })
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.closed = true;
        let DialogResponse::Submitted(values) = response else { return CommandStep::Done };
        let i = match values.get("net") {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => 0,
        };
        let design = matches!(values.get("design"), Some(DialogValue::Bool(true)));
        match self.names.get(i) {
            Some(n) => CommandStep::Dispatch(line(&["RD_PIPERUN", &n.replace(' ', "_"), if design { "DESIGN" } else { "" }])),
            None => CommandStep::Done,
        }
    }
}

// ── The dialog ──────────────────────────────────────────────────────────

pub(super) const PAGES: [&str; 3] = ["Network", "Rules and parts", "Layout"];
pub(super) const LAYOUTS: [&str; 3] = ["Keep the parts as they are", "Along the alignment", "Pick points in the drawing"];
const TAILWATERS: [&str; 3] = ["Free outfall", "Normal depth", "Known water surface"];
const DROPS: [&str; 4] = ["Match crowns", "Match inverts", "Fixed drop", "Match the f·D levels"];

/// `RD_PIPENET`'s page dialog: the network (new or saved), surface,
/// profile alignment, tailwater and parts list; the rules; the layout.
/// OK on the last page runs the typed `RD_PIPENET` line, or, to pick the
/// structures, closes the dialog and takes the clicks itself (Enter ends
/// them and runs the line with `AT=`).
pub(super) struct PipeNetDialog {
    pub(super) page: usize,
    pub(super) nets: Vec<String>,
    pub(super) alignments: Vec<String>,
    pub(super) surfaces: Vec<String>,
    /// 0: new; i: nets[i - 1].
    pub(super) pick: usize,
    pub(super) name: String,
    pub(super) net: PipeNetwork,
    /// The typed line's options so far.
    pub(super) opts: Vec<(String, String)>,
    /// Index into [`LAYOUTS`].
    pub(super) layout: usize,
    pub(super) layout_opts: Vec<(String, String)>,
    pub(super) run: bool,
    /// Picking structures (the dialog is closed).
    pub(super) picks: Option<Vec<[f64; 2]>>,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
    parts_from: Vec<(String, PipeNetwork)>,
    /// The project's parts catalog (a new network's parts).
    catalog: civil_engine::hydraulics::catalog::Catalog,
    /// What each page held when it was last answered (OK, a refusal or
    /// Back), by page: the page is shown again as typed. Hunt 4 (H): Back
    /// dropped what was typed on the page it left.
    kept: std::collections::HashMap<usize, std::collections::HashMap<String, DialogValue>>,
}

impl PipeNetDialog {
    pub(super) fn new(p: &Project) -> Self {
        let nets = pipenet::network_names(&p.dir);
        let alignments: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let all_surfaces = p.surfaces();
        let surfaces: Vec<String> = all_surfaces.iter().map(|s| s.name.clone()).collect();
        let parts_from = nets.iter().filter_map(|n| pipenet::load_network(&p.dir, n).ok()).collect();
        let name = (1..).map(|k| format!("Storm {k}")).find(|n| !nets.iter().any(|r| r.eq_ignore_ascii_case(n))).expect("a free name");
        let catalog = civil_engine::hydraulics::catalog::load_catalog(&p.dir).unwrap_or_else(|_| civil_engine::hydraulics::catalog::Catalog::shipped());
        let mut net = PipeNetwork::default();
        net.set_kind(NetKind::Storm, &catalog);
        if let Some(s) = pipenet::default_surface(&all_surfaces) {
            net.surface = s;
        }
        if let Some(a) = alignments.first() {
            net.alignment = a.clone();
        }
        Self { page: 1, nets, alignments, surfaces, pick: 0, name, net, opts: Vec::new(), layout: 0, layout_opts: Vec::new(), run: false, picks: None, error: None, closed: false, parts_from, catalog, kept: Default::default() }
    }

    fn text(id: &str, label: &str, default: String) -> DialogControl {
        DialogControl::Text { id: id.into(), label: label.into(), default }
    }

    /// Put a refused page's typed values back into its controls.
    fn refill(c: &mut DialogControl, kept: &std::collections::HashMap<String, DialogValue>) {
        match c {
            DialogControl::Text { id, default, .. } => {
                if let Some(DialogValue::Text(t)) = kept.get(id.as_str()) {
                    *default = t.clone();
                }
            }
            DialogControl::Choice { id, default_index, options, .. } => {
                if let Some(DialogValue::Choice { index, .. }) = kept.get(id.as_str()) {
                    if *index < options.len() {
                        *default_index = *index;
                    }
                }
            }
            // (Not the Back tick: it is the way off the page, not a value.)
            DialogControl::Checkbox { id, default, .. } if id != "back" => {
                if let Some(DialogValue::Bool(b)) = kept.get(id.as_str()) {
                    *default = *b;
                }
            }
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } => {
                for c in controls {
                    Self::refill(c, kept);
                }
            }
            _ => {}
        }
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Pipe Network").width(640.0).submit_label("Apply");
        d = d.with_control(DialogControl::InfoText { text: format!("Page {} of {}: {}.", self.page, PAGES.len(), PAGES[self.page - 1]), align_h: None });
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let n = &self.net;
        let d = match self.page {
            1 => {
                let mut nets = vec!["New network".to_owned()];
                nets.extend(self.nets.iter().cloned());
                let mut surfaces = vec!["None (rims as set)".to_owned()];
                surfaces.extend(self.surfaces.iter().cloned());
                let si = self.surfaces.iter().position(|s| s.eq_ignore_ascii_case(&n.surface)).map_or(0, |i| i + 1);
                let mut aligns = vec!["None".to_owned()];
                aligns.extend(self.alignments.iter().cloned());
                let ai = self.alignments.iter().position(|s| s.eq_ignore_ascii_case(&n.alignment)).map_or(0, |i| i + 1);
                let (ti, ws) = match n.tailwater {
                    Tailwater::Free => (0, String::new()),
                    Tailwater::Normal => (1, String::new()),
                    Tailwater::KnownWs { ws } => (2, ws.to_string()),
                };
                let mut parts = vec!["Keep (Standard for a new network)".to_owned()];
                parts.extend(self.parts_from.iter().map(|(n, _)| format!("Copy from '{n}'")));
                d.with_control(DialogControl::Choice { id: "net".into(), label: "Network:".into(), options: nets, default_index: self.pick })
                    .with_control(Self::text("name", "Name (a new network):", self.name.clone()))
                    .with_control(DialogControl::Choice {
                        id: "kind".into(),
                        label: "Kind (a change resets the parts and rules):".into(),
                        options: NetKind::ALL.iter().map(|k| k.label().to_owned()).collect(),
                        default_index: NetKind::ALL.iter().position(|k| *k == n.kind).unwrap_or(0),
                    })
                    .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface (rims, cover):".into(), options: surfaces, default_index: si })
                    .with_control(DialogControl::Choice { id: "align".into(), label: "Alignment (layout, profile views):".into(), options: aligns, default_index: ai })
                    .with_control(DialogControl::Choice { id: "tw".into(), label: "Tailwater at the outfalls:".into(), options: TAILWATERS.iter().map(|s| s.to_string()).collect(), default_index: ti })
                    .with_control(Self::text("ws", "Known water surface elevation (m):", ws))
                    .with_control(DialogControl::Choice { id: "parts".into(), label: "Parts list and rules:".into(), options: parts, default_index: 0 })
            }
            2 => {
                let r = &n.rules;
                let (di, drop) = match r.drop {
                    DropRule::MatchCrowns => (0, String::new()),
                    DropRule::MatchInverts => (1, String::new()),
                    DropRule::Fixed { drop } => (2, drop.to_string()),
                    DropRule::MatchFill { fill } => (3, fill.to_string()),
                };
                let mi = n.parts.materials.iter().position(|m| m.name.eq_ignore_ascii_case(&n.parts.default_material)).unwrap_or(0);
                d.with_control(DialogControl::row(vec![Self::text("mincover", "Cover min (m):", r.min_cover.to_string()), Self::text("maxcover", "max (m):", r.max_cover.to_string())]))
                    .with_control(DialogControl::row(vec![Self::text("minslope", "Slope min (%):", (r.min_slope * 100.0).to_string()), Self::text("maxslope", "max (%):", (r.max_slope * 100.0).to_string())]))
                    .with_control(DialogControl::row(vec![Self::text("vmin", "Velocity min (m/s):", r.min_velocity.to_string()), Self::text("vmax", "max (m/s):", r.max_velocity.to_string())]))
                    .with_control(DialogControl::row(vec![
                        DialogControl::Choice { id: "drop".into(), label: "Across a structure:".into(), options: DROPS.iter().map(|s| s.to_string()).collect(), default_index: di },
                        Self::text("dropm", "drop (m), or f for f·D:", drop),
                    ]))
                    .with_control(DialogControl::row(vec![Self::text("maxlen", "Max length (m):", r.max_length.to_string()), Self::text("maxfill", "Max fill (%):", (r.max_fill * 100.0).to_string()), Self::text("freeboard", "Freeboard (m):", r.freeboard.to_string())]))
                    .with_control(DialogControl::row(vec![
                        Self::text("sizes", "Standard nominal diameters (mm):", n.parts.sizes.iter().map(|d| format!("{:.0}", d * 1000.0)).collect::<Vec<_>>().join(",")),
                        Self::text("mindia", "Least (mm):", if r.min_diameter > 0.0 { format!("{:.0}", r.min_diameter * 1000.0) } else { String::new() }),
                    ]))
                    .with_control(DialogControl::row(vec![
                        DialogControl::Choice { id: "material".into(), label: "Material:".into(), options: n.parts.materials.iter().map(|m| format!("{} (n {})", m.name, m.n)).collect(), default_index: mi },
                        Self::text("structd", "Manhole size (m):", n.parts.structure_diameter.to_string()),
                        Self::text("sump", "Sump (m):", n.parts.sump.to_string()),
                        Self::text("k", "K:", n.parts.k.to_string()),
                    ]))
            }
            _ => d
                .with_control(DialogControl::Choice { id: "layout".into(), label: "Layout:".into(), options: LAYOUTS.iter().map(|s| s.to_string()).collect(), default_index: self.layout })
                .with_control(DialogControl::InfoText {
                    text: "Along the alignment: a structure every spacing (and at the end), joined in sequence, the last an outfall. Picking: click each structure from upstream to the outfall, then Enter. A layout replaces the network's parts.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::row(vec![Self::text("every", "Spacing (m):", "50".into()), Self::text("offset", "Offset (m, right +):", "0".into())]))
                .with_control(DialogControl::row(vec![Self::text("start", "From station (blank: start):", String::new()), Self::text("end", "To station (blank: end):", String::new())]))
                .with_control(DialogControl::Choice { id: "dir".into(), label: "Flow:".into(), options: vec!["Ahead (towards higher stations)".into(), "Back".into()], default_index: 0 })
                .with_control(DialogControl::Checkbox { id: "run".into(), label: name_the_buttons("Compute it after saving (RD_PIPERUN)"), default: self.run }),
        };
        // Hunt 4: the first page has no page before it; its tick showed the
        // same page again and said nothing.
        if self.page == 1 {
            return d;
        }
        d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false })
    }

    /// Take a page's values; `Ok(true)` when the last page is done.
    pub(super) fn take(&mut self, v: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        let text = |id: &str| match v.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(x)) => x.to_string(),
            _ => String::new(),
        };
        let choice = |id: &str| match v.get(id) {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => 0,
        };
        match self.page {
            1 => {
                self.pick = choice("net");
                let mut opts = Vec::new();
                if self.pick == 0 {
                    let n = pipenet::check_network_name(&text("name"))?;
                    if self.nets.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
                        return Err(format!("'{n}' already exists: pick it in the list to edit it"));
                    }
                    if n.split_whitespace().collect::<Vec<_>>().join(" ") != n || n.contains('_') {
                        return Err(format!("'{n}': single spaces between words and no _ (the typed line carries spaces as _)"));
                    }
                    self.name = n;
                    self.net = PipeNetwork::default();
                    self.net.set_kind(NetKind::Storm, &self.catalog);
                } else {
                    self.name = self.nets[self.pick - 1].clone();
                    self.net = self.parts_from.iter().find(|(n, _)| n == &self.name).map(|(_, m)| m.clone()).unwrap_or_default();
                }
                if v.contains_key("kind") {
                    let kind = NetKind::ALL[choice("kind").min(NetKind::ALL.len() - 1)];
                    if kind != self.net.kind {
                        self.net.set_kind(kind, &self.catalog);
                    }
                    opts.push(("KIND".to_owned(), kind.word().to_owned()));
                }
                let parts = choice("parts");
                if parts > 0 {
                    let (from_name, from) = &self.parts_from[parts - 1];
                    // Hunt 4: the line carries the copied rules and sizes as
                    // its options, and the material by name, read against the
                    // kind's own list. A water network's parts copied to a
                    // storm one sent `MATERIAL=Ductile_iron`, refused on the
                    // command line after the dialog had closed.
                    if let Some(m) = from.parts.materials.iter().find(|m| self.net.parts.material(&m.name).is_none()) {
                        return Err(format!("'{from_name}' is a {} network: its parts list has a material a {} network does not ({}). Copy from a network of the same kind", from.kind.label(), self.net.kind.label(), m.name));
                    }
                    self.net.parts = from.parts.clone();
                    self.net.rules = from.rules.clone();
                }
                let si = choice("surface");
                opts.push(("SURF".to_owned(), if si == 0 { "-".to_owned() } else { self.surfaces[si - 1].replace(' ', "_") }));
                let ai = choice("align");
                opts.push(("ALIGN".to_owned(), if ai == 0 { "-".to_owned() } else { self.alignments[ai - 1].replace(' ', "_") }));
                opts.push((
                    "TW".to_owned(),
                    match choice("tw") {
                        0 => "free".to_owned(),
                        1 => "normal".to_owned(),
                        _ => {
                            let ws = text("ws");
                            num("Known water surface", &ws)?;
                            ws
                        }
                    },
                ));
                let mut probe = self.net.clone();
                apply_net_options(&mut probe, &opts)?;
                self.net = probe;
                self.opts = opts;
                Ok(false)
            }
            2 => {
                let drop = match choice("drop") {
                    0 => "crowns".to_owned(),
                    1 => "inverts".to_owned(),
                    2 => text("dropm"),
                    _ => format!("{}D", { let t = text("dropm"); if t.is_empty() { "0.8".to_owned() } else { t } }),
                };
                // In the dialog's words (hunt 4): the typed line's refusal
                // of a blank or bad drop names its key (`DROP=: crowns, …`).
                if DropRule::parse(&drop).is_none() {
                    let typed = text("dropm");
                    return Err(match choice("drop") {
                        2 if typed.is_empty() => "Fixed drop: give the drop in metres".to_owned(),
                        2 => format!("Fixed drop: '{typed}' is not a drop in metres"),
                        _ => format!("Match the f·D levels: '{typed}' is not a share of the diameter, such as 0.8"),
                    });
                }
                let mat = self.net.parts.materials.get(choice("material")).map(|m| m.name.replace(' ', "_")).unwrap_or_default();
                let mut opts: Vec<(String, String)> = [("MINCOVER", "mincover"), ("MAXCOVER", "maxcover"), ("MINSLOPE", "minslope"), ("MAXSLOPE", "maxslope"), ("VMIN", "vmin"), ("VMAX", "vmax"), ("MAXLEN", "maxlen"), ("MAXFILL", "maxfill"), ("FREEBOARD", "freeboard"), ("SIZES", "sizes"), ("STRUCTD", "structd"), ("SUMP", "sump"), ("K", "k")]
                    .iter()
                    .map(|(k, id)| (k.to_string(), text(id).replace(' ', "")))
                    .collect();
                opts.push(("DROP".into(), drop));
                let mindia = text("mindia");
                // A blank clears a least diameter the network has; none: nothing typed.
                if !mindia.is_empty() {
                    opts.push(("MINDIA".into(), mindia));
                } else if self.net.rules.min_diameter > 0.0 {
                    opts.push(("MINDIA".into(), "-".into()));
                }
                if !mat.is_empty() {
                    opts.push(("MATERIAL".into(), mat));
                }
                let mut probe = self.net.clone();
                apply_net_options(&mut probe, &opts)?;
                self.net = probe;
                // Rules and parts copied from another network ride in the
                // line too, so page 2 always sends them.
                self.opts.retain(|(k, _)| matches!(k.as_str(), "KIND" | "SURF" | "ALIGN" | "TW"));
                self.opts.extend(opts);
                Ok(false)
            }
            _ => {
                self.layout = choice("layout");
                self.run = matches!(v.get("run"), Some(DialogValue::Bool(true)));
                let mut lay = Vec::new();
                if self.layout == 1 {
                    if self.net.alignment.is_empty() {
                        return Err("Laying out along the alignment needs an alignment (page 1)".into());
                    }
                    lay.push(("EVERY".to_owned(), text("every")));
                    let off = text("offset");
                    if !off.is_empty() {
                        lay.push(("OFFSET".to_owned(), off));
                    }
                    for (k, id) in [("START", "start"), ("END", "end")] {
                        let s = text(id);
                        if !s.is_empty() {
                            lay.push((k.to_owned(), s));
                        }
                    }
                    if choice("dir") == 1 {
                        lay.push(("DIR".to_owned(), "back".to_owned()));
                    }
                    let mut probe = self.net.clone();
                    apply_net_options(&mut probe, &lay)?;
                }
                if self.layout == 0 && self.pick == 0 {
                    // A new network with no layout: fine, parts come later.
                }
                self.layout_opts = lay;
                Ok(true)
            }
        }
    }

    /// The typed line the dialog runs (with `AT=` once picked).
    pub(super) fn lines(&self) -> String {
        let mut words = vec!["RD_PIPENET".to_owned(), self.name.replace(' ', "_")];
        words.extend(self.opts.iter().chain(&self.layout_opts).map(|(k, v)| format!("{k}={v}")));
        if let Some(pts) = &self.picks {
            words.push(format!("AT={}", pts.iter().map(|p| format!("{},{}", p[0], p[1])).collect::<Vec<_>>().join(";")));
        }
        let mut out = words.join(" ");
        if self.run {
            out.push_str(&format!("\nRD_PIPERUN {}", self.name.replace(' ', "_")));
        }
        out
    }
}

impl InteractiveCommand for PipeNetDialog {
    fn prompt(&self) -> String {
        match (&self.picks, &self.error) {
            (Some(p), _) => format!("RD_PIPENET  {}: pick structure {}{}, Enter to finish (the last is the outfall):", self.name, p.len() + 1, crate::station_pick::take_back_hint(p.len())),
            (None, Some(e)) => format!("RD_PIPENET  {e}. Fix the values:"),
            (None, None) => "RD_PIPENET  Pipe network:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if let Some(p) = &mut self.picks {
            // A click on the last structure's mark takes it back.
            if crate::station_pick::on_last_mark(p.last().map(|q| [q[0], q[1], 0.0]), pt) {
                p.pop();
            } else {
                p.push([pt[0], pt[1]]);
            }
        }
        CommandStep::NeedPoint
    }
    /// The run so far and on to the cursor (it is built at Enter), with a
    /// mark at each structure; the last one is red under the cursor: a
    /// click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let picks: Vec<[f64; 3]> = self.picks.iter().flatten().map(|p| [p[0], p[1], 0.0]).collect();
        let mut out = crate::station_pick::picked_chain(&picks, pt);
        out.extend(crate::station_pick::marks_with_take_back(&picks, pt));
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        match &self.picks {
            Some(p) if p.len() >= 2 => CommandStep::Dispatch(self.lines()),
            Some(_) => CommandStep::Done,
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| {
            let mut d = self.dialog();
            if let Some(kept) = self.kept.get(&self.page) {
                for row in &mut d.rows {
                    for c in &mut row.controls {
                        PipeNetDialog::refill(c, kept);
                    }
                }
            }
            d
        })
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        // The page as answered: shown so when it is come back to.
        let was = self.kept.insert(self.page, values.clone());
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.page = self.page.saturating_sub(1).max(1);
            self.error = None;
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(false) => {
                // Another network, kind or parts list on page 1: the rules
                // page is that network's, not what was typed for the other.
                let same = |id: &str| was.as_ref().is_none_or(|w| w.get(id) == values.get(id));
                if self.page == 1 && !["net", "name", "kind", "parts"].into_iter().all(same) {
                    self.kept.remove(&2);
                }
                self.page += 1;
                self.error = None;
                CommandStep::NeedPoint
            }
            Ok(true) => {
                self.closed = true;
                self.error = None;
                if self.layout == 2 {
                    // The dialog owns the pick: clicks, then Enter runs the line.
                    self.picks = Some(Vec::new());
                    CommandStep::NeedPoint
                } else {
                    CommandStep::Dispatch(self.lines())
                }
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
#[path = "pipes_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pipes_utility_tests.rs"]
mod utility_tests;
