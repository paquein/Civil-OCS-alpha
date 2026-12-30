// SPDX-License-Identifier: GPL-3.0-or-later
//! HEC-RAS-style steady water surface profiles (H3): `RD_RIVER` makes or
//! edits a river model (`hydraulics/rivers/<name>.json`) by a page dialog
//! or typed options, and `RD_RIVERRUN` computes it, saves the results
//! (`<name>.results.json`), writes the profile output and cross section
//! tables to `reports/`, redraws the alignment's drawn profile views and
//! the group's drawn section views with the water lines, and draws the
//! floodplain in plan. See [`civil_engine::hydraulics::river`].

use super::*;
use civil_engine::hydraulics::culvert::InletType;
use civil_engine::hydraulics::pipenet::PipeShape;
use civil_engine::hydraulics::river::{self, Bc, FlowChange, FlowProfile, RiverCulvert, RiverModel, RiverRegime, RiverStructure, RoadCrest, Stationing, StructureKind, XsSetting};
use civil_engine::hydraulics::weir::WeirKind;
use civil_engine::hydraulics::river_out;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const KEYS: &str = "ALIGN, GROUP, SURF, STATIONING, REGIME, N, CC, CE, UP, DOWN, FLOW, QCHANGE, PFUP, PFDOWN, FLOODSTEP, LABELS, and per cross section XS= then BANKS, N, NCHANGES, LENGTHS, CC, CE, INEFFL, INEFFR, LEVEEL, LEVEER, CLEAR=yes";

fn num(k: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"))
}

fn nums<const N: usize>(k: &str, v: &str) -> Result<[f64; N], String> {
    let parts: Vec<&str> = v.split(',').collect();
    if parts.len() != N {
        return Err(format!("{k}={v}: needs {N} numbers separated by commas"));
    }
    let mut out = [0.0; N];
    for (o, p) in out.iter_mut().zip(parts) {
        *o = num(k, p)?;
    }
    Ok(out)
}

/// `-`, `none` or `off` clears an option.
fn clears(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "-" | "none" | "off" | "")
}

fn coefficient(k: &str, v: &str) -> Result<f64, String> {
    let c = num(k, v)?;
    if (0.0..=1.0).contains(&c) { Ok(c) } else { Err(format!("{k}={v}: a coefficient from 0 to 1")) }
}

fn n_values(k: &str, v: &str) -> Result<[f64; 3], String> {
    let n: [f64; 3] = nums(k, v)?;
    if n.iter().all(|x| *x > 0.0 && *x < 1.0) { Ok(n) } else { Err(format!("{k}={v}: Manning n between 0 and 1")) }
}

/// `offset,elevation` or `-`.
fn limit(k: &str, v: &str) -> Result<Option<[f64; 2]>, String> {
    if clears(v) {
        return Ok(None);
    }
    nums::<2>(k, v).map(Some)
}

fn yes(k: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "yes" | "on" | "1" | "true" => Ok(true),
        "no" | "off" | "0" | "false" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

fn profile_mut<'a>(m: &'a mut RiverModel, name: &str) -> Result<&'a mut FlowProfile, String> {
    let n = name.replace('_', " ");
    let names: Vec<&str> = m.profiles.iter().map(|p| p.name.as_str()).collect();
    let i = find_named(&names, &n).ok_or_else(|| format!("No flow profile '{n}' ({})", names.join(", ")))?;
    Ok(&mut m.profiles[i])
}

/// Apply typed options to `m` in order: model options until the first
/// `XS=`, then each `XS=<station>` takes the cross section options after
/// it. Returns a line per change.
pub(super) fn apply_options(m: &mut RiverModel, opts: &[(String, String)]) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    let mut xs: Option<f64> = None;
    for (k, v) in opts {
        let k = k.as_str();
        if k == "XS" {
            let s = parse_station(v)?;
            xs = Some(s);
            m.setting_mut(s);
            continue;
        }
        if let Some(s) = xs {
            let set = m.setting_mut(s);
            let at = civil_engine::format::format_station(s, 2);
            match k {
                "BANKS" => {
                    set.banks = if clears(v) { None } else { Some(nums::<2>(k, v)?) };
                    said.push(format!("{at}: banks {}", set.banks.map_or("guessed".into(), |b| format!("{}, {}", b[0], b[1]))));
                }
                "N" => {
                    set.n = if clears(v) { None } else { Some(n_values(k, v)?) };
                    said.push(format!("{at}: n {}", set.n.map_or("the model's".into(), |n| format!("{}, {}, {}", n[0], n[1], n[2]))));
                }
                "NCHANGES" => {
                    set.n_changes = if clears(v) { Vec::new() } else { n_changes(k, v)? };
                    said.push(format!("{at}: {} n change points", set.n_changes.len()));
                }
                "LENGTHS" => {
                    set.lengths = if clears(v) { None } else { Some(nums::<3>(k, v)?) };
                    if set.lengths.is_some_and(|l| l.iter().any(|x| *x < 0.0)) {
                        return Err(format!("LENGTHS={v}: 0 or more"));
                    }
                    said.push(format!("{at}: reach lengths {}", set.lengths.map_or("along the centreline".into(), |l| format!("{}, {}, {}", l[0], l[1], l[2]))));
                }
                "CC" => set.contraction = if clears(v) { None } else { Some(coefficient(k, v)?) },
                "CE" => set.expansion = if clears(v) { None } else { Some(coefficient(k, v)?) },
                "INEFFL" => set.ineffective[0] = limit(k, v)?,
                "INEFFR" => set.ineffective[1] = limit(k, v)?,
                "LEVEEL" => set.levees[0] = limit(k, v)?,
                "LEVEER" => set.levees[1] = limit(k, v)?,
                "CLEAR" => {
                    *set = XsSetting::at(s);
                    said.push(format!("{at}: back to the model's settings"));
                }
                _ => return Err(format!("Unknown cross section option '{k}' ({KEYS})")),
            }
            if matches!(k, "CC" | "CE" | "INEFFL" | "INEFFR" | "LEVEEL" | "LEVEER") {
                said.push(format!("{at}: {k}={v}"));
            }
            continue;
        }
        match k {
            "ALIGN" => m.alignment = v.replace('_', " "),
            "GROUP" => m.group = v.replace('_', " "),
            "SURF" => m.surface = v.replace('_', " "),
            "STATIONING" => m.stationing = Stationing::parse(v)?,
            "REGIME" => m.regime = RiverRegime::parse(v)?,
            "N" => m.n = n_values(k, v)?,
            "CC" => m.contraction = coefficient(k, v)?,
            "CE" => m.expansion = coefficient(k, v)?,
            "UP" => m.upstream = Bc::parse(v)?,
            "DOWN" => m.downstream = Bc::parse(v)?,
            "FLOW" => {
                // name:q,name:q — replaces the profiles (their flow
                // changes and own boundaries are kept by name).
                let old = std::mem::take(&mut m.profiles);
                for part in v.split(',') {
                    let (n, q) = part.rsplit_once(':').ok_or_else(|| format!("FLOW={v}: write name:Q,name:Q (for example 2yr:40,100yr:150)"))?;
                    let n = n.replace('_', " ").trim().to_owned();
                    let q = num("FLOW", q)?;
                    if n.is_empty() || q <= 0.0 {
                        return Err(format!("FLOW={v}: each profile needs a name and a discharge above 0"));
                    }
                    let mut pf = old.iter().find(|p| p.name.eq_ignore_ascii_case(&n)).cloned().unwrap_or_else(|| FlowProfile::new(&n, q));
                    pf.name = n;
                    pf.q = q;
                    m.profiles.push(pf);
                }
                said.push(plural(m.profiles.len(), "flow profile"));
            }
            "QCHANGE" => {
                // profile:station:q, or profile:- to clear its changes.
                let mut it = v.split(':');
                let pn = it.next().unwrap_or_default();
                let rest: Vec<&str> = it.collect();
                let pf = profile_mut(m, pn)?;
                match rest.as_slice() {
                    [c] if clears(c) => pf.changes.clear(),
                    [s, q] => {
                        let (s, q) = (parse_station(s)?, num("QCHANGE", q)?);
                        if q <= 0.0 {
                            return Err(format!("QCHANGE={v}: a discharge above 0"));
                        }
                        pf.changes.retain(|c| (c.station - s).abs() > 1e-3);
                        pf.changes.push(FlowChange { station: s, q });
                        pf.changes.sort_by(|a, b| a.station.total_cmp(&b.station));
                    }
                    _ => return Err(format!("QCHANGE={v}: write profile:station:Q (or profile:- to clear)")),
                }
            }
            "PFUP" | "PFDOWN" => {
                let (pn, b) = v.split_once(',').ok_or_else(|| format!("{k}={v}: write profile,boundary (for example 100yr,WS:101.2)"))?;
                let b = if clears(b) { None } else { Some(Bc::parse(b)?) };
                let pf = profile_mut(m, pn)?;
                if k == "PFUP" {
                    pf.upstream = b;
                } else {
                    pf.downstream = b;
                }
            }
            "FLOODSTEP" => {
                let s = num(k, v)?;
                if s <= 0.0 {
                    return Err(format!("FLOODSTEP={v}: above 0"));
                }
                m.flood_step = s;
            }
            "LABELS" => m.flood_labels = yes(k, v)?,
            _ => return Err(format!("Unknown option '{k}' ({KEYS})")),
        }
        if !matches!(k, "FLOW") {
            said.push(format!("{k}={v}"));
        }
    }
    m.tidy();
    Ok(said)
}

/// The project's only alignment / group / surface, for a new model.
fn only<T: Clone>(v: &[T]) -> Option<T> {
    (v.len() == 1).then(|| v[0].clone())
}

/// What `RD_RIVER <name> INFO` prints.
fn info_lines(p: &Project, name: &str, m: &RiverModel) -> Vec<String> {
    let mut out = vec![
        format!("River '{name}': alignment '{}' (stations grow {}), sample lines '{}', surface '{}', {} regime.", m.alignment, m.stationing.label(), m.group, m.surface, m.regime.label()),
        format!("  n {} / {} / {}, contraction {}, expansion {}; upstream {}, downstream {}.", m.n[0], m.n[1], m.n[2], m.contraction, m.expansion, m.upstream.label(), m.downstream.label()),
    ];
    for pf in &m.profiles {
        let mut l = format!("  Profile '{}': Q {} m³/s", pf.name, pf.q);
        for c in &pf.changes {
            l.push_str(&format!(", {} m³/s from {}", c.q, civil_engine::format::format_station(c.station, 2)));
        }
        if let Some(b) = &pf.upstream {
            l.push_str(&format!("; upstream {}", b.label()));
        }
        if let Some(b) = &pf.downstream {
            l.push_str(&format!("; downstream {}", b.label()));
        }
        out.push(l);
    }
    for st in &m.structures {
        out.push(format!("  {} '{}' at {}: {} ({})", st.kind_label(), st.name, civil_engine::format::format_station(st.station, 2), st.text(), structure_options(st)));
    }
    match river::river_data(&p.core(), m).and_then(|d| river::build_sections(m, &d)) {
        Ok((xs, warn)) => {
            out.push(format!("  {} cross sections:", xs.len()));
            for x in &xs {
                out.push(format!(
                    "    {}  banks {:.2}, {:.2}{}",
                    civil_engine::format::format_station(x.station, 2),
                    x.banks[0],
                    x.banks[1],
                    if x.banks_guessed { " (guessed)" } else { "" }
                ));
            }
            out.extend(warn.into_iter().map(|w| format!("  {w}")));
        }
        Err(e) => out.push(format!("  The cross sections cannot be built: {e}")),
    }
    out.push(match river::out_of_date(&p.core(), name) {
        None => say_the_buttons("  Not computed yet: RD_RIVERRUN."),
        Some(true) => say_the_buttons("  Results OUT OF DATE (the surface, sample lines, alignment or model changed): RD_RIVERRUN again."),
        Some(false) => "  Results are current.".into(),
    });
    out
}

/// `RD_RIVER [name] [options]`, `RD_RIVER <name> INFO|DELETE`,
/// `RD_RIVER LIST`. Bare, it opens [`RiverDialog`].
pub fn river_cmd(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(RiverDialog::new(&p)?)));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the river; RD_RIVER takes no pick"));
        }
        let names = river::river_names(&p.dir);
        if rest.eq_ignore_ascii_case("LIST") && opts.is_empty() {
            if names.is_empty() {
                host.push_info(&say_the_buttons("Civil-OCS: no river models yet (RD_RIVER makes them)."));
            }
            for n in &names {
                let status = match river::out_of_date(&p.core(), n) {
                    None => "not computed",
                    Some(true) => "out of date",
                    Some(false) => "current",
                };
                host.push_output(&format!("  {n} ({status})"));
            }
            return Ok(());
        }
        if let Some((rn, culvert, add)) = structure_words(&rest) {
            return structure_cmd(host, &p, &rn, culvert, add, &opts);
        }
        let (rest, delete) = split_flag(&rest, "DELETE", names.iter().map(String::as_str));
        let (rest, info) = split_flag(&rest, "INFO", names.iter().map(String::as_str));
        let name = rest.replace('_', " ").trim().to_owned();
        let name = river::find_river(&p.dir, &name).unwrap_or(name);
        if name.is_empty() {
            return Err("Name the river: RD_RIVER <name> ALIGN= GROUP= SURF= FLOW=...".into());
        }
        if delete {
            let real = river::find_river(&p.dir, &name).ok_or_else(|| format!("No river model '{name}'"))?;
            host.push_undo(&undo_cmd("RD_RIVER"));
            let erased = draw::erase_tagged(host, &crate::rivdraw::FLOOD_LAYERS, &Tag::bare(crate::rivdraw::TAG_KIND, &real));
            let al = river::load_results(&p.dir, &real).map(|r| r.alignment);
            let moved = river::delete_river(&p.dir, &real)?;
            let mut msg = format!("Civil-OCS: river '{real}' moved to {}", moved.display());
            if erased > 0 {
                msg.push_str(&format!(" ({erased_floodplain_entities} erased)", erased_floodplain_entities = plural(erased, "floodplain entity")));
            }
            if let Some(a) = al {
                let n = super::profile::redraw_drawn_views(host, &p, std::slice::from_ref(&a));
                redraw_sections(host, &p, &a);
                if n > 0 {
                    msg.push_str(&format!("; {} redrawn", plural(n, "profile view")));
                }
            }
            host.bump_geometry();
            host.set_dirty();
            host.push_info(&format!("{msg}."));
            return Ok(());
        }
        let existing = river::find_river(&p.dir, &name);
        if info {
            let (real, m) = river::load_river(&p.dir, &name)?;
            for l in info_lines(&p, &real, &m) {
                host.push_output(&l);
            }
            host.push_info(&format!("Civil-OCS: river '{real}'."));
            return Ok(());
        }
        let mut m = match &existing {
            Some(real) => river::load_river(&p.dir, real)?.1,
            None => {
                let mut m = RiverModel::default();
                if let Some(a) = only(&p.alignments()).and_then(|a| a.name) {
                    m.alignment = a;
                }
                if let Some(s) = only(&p.surfaces().into_iter().map(|s| s.name).collect::<Vec<_>>()) {
                    m.surface = s;
                }
                m
            }
        };
        let said = apply_options(&mut m, &opts)?;
        if m.group.is_empty() && !m.alignment.is_empty() {
            if let Some(g) = only(&p.sample_groups(&m.alignment)) {
                m.group = g.name;
            }
        }
        // Names as the project spells them; refuse what is not there.
        let d = river::river_data(&p.core(), &m)?;
        m.alignment = d.alignment_name.clone();
        m.group = d.group.name.clone();
        m.surface = d.surface.name.clone();
        let (xs, warnings) = river::build_sections(&m, &d)?;
        let real = existing.clone().unwrap_or_else(|| name.clone());
        let path = river::save_river(&p.dir, &real, &m)?;
        let mut msg = format!(
            "Civil-OCS: river '{real}' {} ({} cross sections, {}) in {}.",
            if existing.is_some() { "updated" } else { "made" },
            xs.len(),
            plural(m.profiles.len(), "flow profile"),
            path.display()
        );
        if !said.is_empty() {
            msg.push_str(&format!(" Set: {}.", said.join("; ")));
        }
        if river::load_results(&p.dir, &real).is_some() {
            msg.push_str(" Its results are now out of date: RD_RIVERRUN.");
        } else {
            msg.push_str(&format!(" Compute it with RD_RIVERRUN {}.", real.replace(' ', "_")));
        }
        for w in warnings {
            host.push_output(&format!("  {w}"));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// Redraw the drawn section views of every group of `alignment`.
fn redraw_sections(host: &mut dyn HostApi, p: &Project, alignment: &str) -> usize {
    let Ok(data) = p.alignment(alignment) else { return 0 };
    let Ok(a) = Alignment::new(&data) else { return 0 };
    let mut n = 0;
    for g in p.sample_groups(alignment) {
        if draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&g.alignment, &g.name)) == 0 {
            continue;
        }
        match super::corridor::redraw_group(host, p, &a, &g, false, true) {
            Ok(()) => n += 1,
            Err(e) => host.push_output(&format!("  Section views of '{}/{}' not redrawn: {e}", g.alignment, g.name)),
        }
    }
    n
}

/// The floodplain entities of a run.
pub(super) fn flood_of(p: &Project, m: &RiverModel, d: &river::RiverData, r: &river::RiverResults) -> Vec<EntityType> {
    let cuts: Vec<(usize, Vec<river::FloodCut>)> = r.profiles.iter().enumerate().map(|(k, pf)| (k, river::profile_floodplain(m, d, pf))).collect();
    let mut labels = Vec::new();
    if m.flood_labels {
        for pf in &r.profiles {
            for x in &pf.xs {
                if let Ok((c, _)) = d.alignment.orthogonal_at_station(x.station, civil_engine::alignment::Side::Left) {
                    labels.push((format!("{} {:.2}", pf.name, x.ws), x.station, [c.e, c.n]));
                }
            }
        }
    }
    crate::rivdraw::flood_entities(&cuts, &labels, p.text_height())
}

/// `RD_RIVERRUN [name] [FLOOD=yes|no]`.
pub fn river_run(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, hex, rest) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("#{h}: name the river; RD_RIVERRUN takes no pick"));
        }
        let mut flood = true;
        for (k, v) in &opts {
            match k.as_str() {
                "FLOOD" => flood = yes(k, v)?,
                _ => return Err(format!("Unknown option '{k}' (FLOOD=yes|no)")),
            }
        }
        let names = river::river_names(&p.dir);
        let name = if rest.trim().is_empty() {
            match names.len() {
                0 => return Err("No river models yet: make one with RD_RIVER.".into()),
                1 => names[0].clone(),
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(PickRiver { names, closed: false })));
                    return Ok(());
                }
            }
        } else {
            rest.trim().to_owned()
        };
        let (real, m) = river::load_river(&p.dir, &name)?;
        let d = river::river_data(&p.core(), &m)?;
        let r = river::run(&real, &m, &d)?;
        let path = river::save_results(&p.dir, &real, &r)?;
        // Reports.
        let meta = crate::rptout::meta(&p, Some(&r.alignment));
        let mut written = Vec::new();
        let mut reps = vec![(river_out::profile_table(&meta, &real, &m, &r, false), "RiverProfile"), (river_out::xs_table(&meta, &real, &m, &r, false), "RiverXS")];
        if !m.structures.is_empty() {
            reps.push((river_out::structure_table(&meta, &real, &m, &r, false), "RiverStructures"));
        }
        for (rep, suffix) in reps {
            let stem = format!("{}_{suffix}", project::file_stem(&real));
            match crate::rptout::write(&p, &stem, &rep, crate::rptout::Output::Both) {
                Ok(files) => written.extend(files.csv.into_iter().chain(files.html)),
                Err(e) => host.push_output(&format!("  Report not written: {e}")),
            }
        }
        host.push_undo(&undo_cmd("RD_RIVERRUN"));
        draw::ensure_layers(host);
        let tag = Tag::bare(crate::rivdraw::TAG_KIND, &real);
        let erased = draw::erase_tagged(host, &crate::rivdraw::FLOOD_LAYERS, &tag);
        let flood_n = if flood { draw::add_tagged(host, flood_of(&p, &m, &d, &r), &tag) } else { 0 };
        let pv = super::profile::redraw_drawn_views(host, &p, std::slice::from_ref(&r.alignment));
        let sv = redraw_sections(host, &p, &r.alignment);
        host.bump_geometry();
        host.set_dirty();
        for pf in &r.profiles {
            match (&pf.error, pf.xs.first(), pf.xs.last()) {
                (Some(e), _, _) => host.push_output(&format!("  {}: not computed ({e})", pf.name)),
                (None, Some(a), Some(b)) => host.push_output(&format!(
                    "  {}: WS {:.3} m at {} to {:.3} m at {}{}",
                    pf.name,
                    a.ws,
                    civil_engine::format::format_station(a.station, 2),
                    b.ws,
                    civil_engine::format::format_station(b.station, 2),
                    if pf.jumps.is_empty() { String::new() } else { format!(", {}", plural(pf.jumps.len(), "hydraulic jump")) }
                )),
                _ => {}
            }
            for s in &pf.structures {
                host.push_output(&format!(
                    "  {}: {} '{}' Q {:.3} m³/s{}, headwater EG {:.3} m (WS {:.3}), tailwater {:.3} m, {} control",
                    pf.name,
                    s.kind,
                    s.name,
                    s.q_structure,
                    if s.q_road > 0.0 { format!(" + {:.3} over the road", s.q_road) } else { String::new() },
                    s.hw,
                    s.ws_up,
                    s.tw,
                    s.control
                ));
            }
            let warned = pf.xs.iter().filter(|x| !x.warnings.is_empty()).count();
            if warned > 0 {
                host.push_output(&format!("  {}: {} with warnings (see the cross section table)", pf.name, plural(warned, "cross section")));
            }
        }
        for w in &r.warnings {
            host.push_output(&format!("  {w}"));
        }
        // Hunt 3: a run whose only profile failed (`Q10: not computed
        // (…)` above) still read `computed (1 profile(s))`.
        let failed = r.profiles.iter().filter(|pf| pf.error.is_some()).count();
        let how = if failed == 0 { plural(r.profiles.len(), "profile") } else { format!("{} of {} computed; see above", r.profiles.len() - failed, plural(r.profiles.len(), "profile")) };
        let mut msg = format!("Civil-OCS: river '{real}' {} ({how}); results in {}.", if failed == r.profiles.len() && failed > 0 { "not computed" } else { "computed" }, path.display());
        if !written.is_empty() {
            msg.push_str(&format!(" Reports: {}.", written.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")));
        }
        if flood {
            msg.push_str(&format!(" Floodplain: {flood_n_entities} on {}{}.", crate::rivdraw::LAYER_HYDR_FLOOD, if erased > 0 { format!(", replacing {erased}") } else { String::new() }, flood_n_entities = plural(flood_n, "entity")));
        }
        if pv + sv > 0 {
            msg.push_str(&format!(" Redrawn: {}, {}.", plural(pv, "profile view"), plural(sv, "section view group")));
        }
        host.push_info(&msg);
        Ok(())
    });
}

/// Bare `RD_RIVERRUN` with several rivers: pick one.
struct PickRiver {
    names: Vec<String>,
    closed: bool,
}

impl InteractiveCommand for PickRiver {
    fn prompt(&self) -> String {
        "RD_RIVERRUN  River to compute:".into()
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| {
            DialogDef::new("Compute a River").width(420.0).with_control(DialogControl::Choice { id: "river".into(), label: "River:".into(), options: self.names.clone(), default_index: 0 })
        })
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.closed = true;
        let DialogResponse::Submitted(values) = response else { return CommandStep::Done };
        let i = match values.get("river") {
            Some(DialogValue::Choice { index, .. }) => *index,
            _ => 0,
        };
        match self.names.get(i) {
            Some(n) => CommandStep::Dispatch(format!("RD_RIVERRUN {}", n.replace(' ', "_"))),
            None => CommandStep::Done,
        }
    }
}


/// The n change points of a cross section, typed `offset:n,offset:n`
/// (`NCHANGES=`, and the dialog's column): from each offset on, that n.
fn n_changes(k: &str, v: &str) -> Result<Vec<[f64; 2]>, String> {
    v.split(',')
        .map(|p| {
            let (o, n) = p.split_once(':').ok_or_else(|| format!("{k}={v}: write offset:n,offset:n"))?;
            let (o, n) = (num(k, o)?, num(k, n)?);
            if n > 0.0 && n < 1.0 { Ok([o, n]) } else { Err(format!("{k}={v}: n between 0 and 1")) }
        })
        .collect()
}

// ── Culverts and weirs (H5) ─────────────────────────────────────────────

/// The columns of the dialog's Culverts table after Name and Station:
/// (heading, the typed option it fills). Hunt 4 (answer C): one Options
/// cell took them as typed `KEY=value` words, listed in a help line.
const CULVERT_COLUMNS: [(&str, &str); 13] = [
    ("Diameter (mm)", "D"),
    ("Box span (mm)", "SPAN"),
    ("Box rise (mm)", "RISE"),
    ("Barrels", "BARRELS"),
    ("Length (m)", "LEN"),
    ("Invert up", "INVUP"),
    ("Invert down", "INVDOWN"),
    ("n", "N"),
    ("Ke", "KE"),
    ("Inlet", "INLET"),
    ("Road crest (m)", "CREST"),
    ("Road weir length (m)", "WEIRLEN"),
    ("Road weir C", "CW"),
];

/// The columns of the dialog's Weirs table after Name and Station.
const WEIR_COLUMNS: [(&str, &str); 6] = [("Crest (m)", "CREST"), ("Length (m)", "LEN"), ("Type", "TYPE"), ("C", "C"), ("Height P (m)", "P"), ("End contractions", "ENDS")];

/// A structure as a row of its table: name, station, then a cell per
/// column (blank where the structure leaves the option at its default).
fn structure_row(st: &RiverStructure, columns: &[(&str, &str)]) -> Vec<String> {
    let (opts, _, _) = split_args(&structure_options(st));
    let get = |key: &str| opts.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let inv = get("INV").and_then(|v| v.split_once(',').map(|(a, b)| (a.to_owned(), b.to_owned())));
    let mut row = vec![st.name.clone(), civil_engine::format::format_station(st.station, 2)];
    row.extend(columns.iter().map(|(_, key)| match *key {
        "INVUP" => inv.as_ref().map(|i| i.0.clone()).unwrap_or_default(),
        "INVDOWN" => inv.as_ref().map(|i| i.1.clone()).unwrap_or_default(),
        key => get(key).unwrap_or_default(),
    }));
    row
}

/// A row of a structures table as the options `add_structure` reads, or
/// why it can't be one (a cell with a space, one invert without the other).
fn row_options(row: &[String], columns: &[(&str, &str)]) -> Result<Vec<(String, String)>, String> {
    let cell = |i: usize| row.get(i).map(|s| s.trim().to_owned()).unwrap_or_default();
    let (name, station) = (cell(0), cell(1));
    let said = if name.is_empty() { "a row".to_owned() } else { format!("'{name}'") };
    let mut o: Vec<(String, String)> = Vec::new();
    if !station.is_empty() {
        o.push(("STA".into(), station));
    }
    if !name.is_empty() {
        o.push(("NAME".into(), name.replace(' ', "_")));
    }
    let (mut up, mut down) = (String::new(), String::new());
    for (k, (heading, key)) in columns.iter().enumerate() {
        let v = cell(k + 2);
        if v.is_empty() {
            continue;
        }
        if v.contains(char::is_whitespace) {
            return Err(format!("{said}: {heading} '{v}': one value, with no spaces"));
        }
        match *key {
            "INVUP" => up = v,
            "INVDOWN" => down = v,
            key => o.push((key.to_owned(), v)),
        }
    }
    match (up.is_empty(), down.is_empty()) {
        (true, true) => {}
        (false, false) => o.push(("INV".into(), format!("{up},{down}"))),
        _ => return Err(format!("{said}: give both inverts, or neither (the bed at the sections on each side)")),
    }
    Ok(o)
}

/// A refusal of `add_structure` in the tables' headings.
fn headings_refusal(e: &str, culvert: bool) -> String {
    let mut words: Vec<(&str, &str)> = vec![("STA", "Station"), ("NAME", "Name"), ("INV", "Inverts")];
    let columns: &[(&str, &str)] = if culvert { &CULVERT_COLUMNS } else { &WEIR_COLUMNS };
    words.extend(columns.iter().map(|(heading, key)| (*key, *heading)));
    super::common::plain_words(e, &words)
}

const CULVERT_KEYS: &str = "STA, NAME, D (mm) or SPAN and RISE (mm), BARRELS, LEN, INV=up,down, N, KE, INLET, CREST, WEIRLEN, CW";
const WEIR_KEYS: &str = "STA, NAME, CREST, LEN, TYPE=broad|rehbock|francis, C, P, ENDS";

fn mm(k: &str, v: &str) -> Result<f64, String> {
    let x = num(k, v)?;
    if x > 0.0 { Ok(x / 1000.0) } else { Err(format!("{k}={v}: millimetres above 0")) }
}

fn positive(k: &str, v: &str) -> Result<f64, String> {
    let x = num(k, v)?;
    if x > 0.0 { Ok(x) } else { Err(format!("{k}={v}: above 0")) }
}

/// The typed options that make `st` again (the dialog's Options cell).
pub(super) fn structure_options(st: &RiverStructure) -> String {
    let mut o: Vec<String> = Vec::new();
    match &st.kind {
        StructureKind::Culvert(c) => {
            match c.shape {
                PipeShape::Circular { d } => o.push(format!("D={}", d * 1000.0)),
                PipeShape::Box { span, rise } => o.push(format!("SPAN={} RISE={}", span * 1000.0, rise * 1000.0)),
            }
            if c.barrels != 1 {
                o.push(format!("BARRELS={}", c.barrels));
            }
            if let Some(l) = c.length {
                o.push(format!("LEN={l}"));
            }
            if let Some(i) = c.inv {
                o.push(format!("INV={},{}", i[0], i[1]));
            }
            o.push(format!("N={}", c.n));
            if let Some(k) = c.ke {
                o.push(format!("KE={k}"));
            }
            o.push(format!("INLET={}", c.inlet.word()));
            if let Some(r) = &c.road {
                o.push(format!("CREST={}", r.crest));
                if let Some(l) = r.length {
                    o.push(format!("WEIRLEN={l}"));
                }
                o.push(format!("CW={}", r.c));
            }
        }
        StructureKind::Weir(w) => {
            o.push(format!("CREST={} LEN={} TYPE={}", w.crest, w.length, w.kind.word()));
            if let Some(c) = w.c {
                o.push(format!("C={c}"));
            }
            if let Some(p) = w.height {
                o.push(format!("P={p}"));
            }
            if w.contractions > 0 {
                o.push(format!("ENDS={}", w.contractions));
            }
        }
    }
    o.join(" ")
}

/// `CULVERT ADD` / `WEIR ADD` options on `m`: a new structure, or the one
/// named by `NAME=` changed. The line saying what was done.
pub(super) fn add_structure(m: &mut RiverModel, culvert: bool, opts: &[(String, String)]) -> Result<String, String> {
    let name = opts.iter().find(|(k, _)| k == "NAME").map(|(_, v)| spaced_name(v)).transpose()?;
    let existing = name.as_ref().and_then(|n| m.structures.iter().position(|s| s.name.eq_ignore_ascii_case(n)));
    let word = if culvert { "Culvert" } else { "Weir" };
    let mut st = match existing {
        Some(i) => {
            let s = m.structures[i].clone();
            if matches!(s.kind, StructureKind::Culvert(_)) != culvert {
                return Err(format!("'{}' is a {}: delete it first to make it a {}", s.name, s.kind_label().to_lowercase(), word.to_lowercase()));
            }
            s
        }
        None => {
            let name = name.clone().unwrap_or_else(|| (1..).map(|k| format!("{word} {k}")).find(|n| !m.structures.iter().any(|s| s.name.eq_ignore_ascii_case(n))).expect("a free name"));
            let kind = if culvert {
                StructureKind::Culvert(RiverCulvert::new(PipeShape::Circular { d: 0.0 }))
            } else {
                StructureKind::Weir(civil_engine::hydraulics::weir::Weir { kind: WeirKind::Broad, crest: f64::NAN, length: 0.0, c: None, height: None, contractions: 0 })
            };
            RiverStructure { name, station: f64::NAN, kind }
        }
    };
    let (mut span, mut rise) = (None, None);
    for (k, v) in opts {
        let k = k.as_str();
        match (k, &mut st.kind) {
            ("NAME", _) => {}
            ("STA", _) => st.station = parse_station(v)?,
            ("D", StructureKind::Culvert(c)) => c.shape = PipeShape::Circular { d: mm(k, v)? },
            ("SPAN", StructureKind::Culvert(_)) => span = Some(mm(k, v)?),
            ("RISE", StructureKind::Culvert(_)) => rise = Some(mm(k, v)?),
            ("BARRELS", StructureKind::Culvert(c)) => {
                c.barrels = v.trim().parse::<u32>().ok().filter(|b| (1..=50).contains(b)).ok_or_else(|| format!("BARRELS={v}: a whole number from 1 to 50"))?;
            }
            ("LEN", StructureKind::Culvert(c)) => c.length = if clears(v) { None } else { Some(positive(k, v)?) },
            ("INV", StructureKind::Culvert(c)) => c.inv = if clears(v) { None } else { Some(nums::<2>(k, v)?) },
            ("N", StructureKind::Culvert(c)) => {
                let n = num(k, v)?;
                if !(n > 0.0 && n < 1.0) {
                    return Err(format!("N={v}: between 0 and 1"));
                }
                c.n = n;
            }
            ("KE", StructureKind::Culvert(c)) => {
                c.ke = if clears(v) {
                    None
                } else {
                    let x = num(k, v)?;
                    if x < 0.0 {
                        return Err(format!("KE={v}: 0 or more"));
                    }
                    Some(x)
                }
            }
            ("INLET", StructureKind::Culvert(c)) => {
                c.inlet = InletType::parse(v).ok_or_else(|| format!("INLET={v}: one of {}", InletType::ALL.iter().map(|t| t.word()).collect::<Vec<_>>().join(", ")))?;
            }
            ("CREST", StructureKind::Culvert(c)) => {
                c.road = if clears(v) {
                    None
                } else {
                    let z = num(k, v)?;
                    Some(match c.road {
                        Some(r) => RoadCrest { crest: z, ..r },
                        None => RoadCrest { crest: z, length: None, c: civil_engine::hydraulics::culvert::C_ROAD },
                    })
                }
            }
            ("WEIRLEN", StructureKind::Culvert(c)) => {
                let r = c.road.as_mut().ok_or("WEIRLEN= follows CREST= (the road over the culvert)")?;
                r.length = if clears(v) { None } else { Some(positive(k, v)?) };
            }
            ("CW", StructureKind::Culvert(c)) => {
                let r = c.road.as_mut().ok_or("CW= follows CREST= (the road over the culvert)")?;
                r.c = positive(k, v)?;
            }
            ("CREST", StructureKind::Weir(w)) => w.crest = num(k, v)?,
            ("LEN", StructureKind::Weir(w)) => w.length = positive(k, v)?,
            ("TYPE", StructureKind::Weir(w)) => w.kind = WeirKind::parse(v).ok_or_else(|| format!("TYPE={v}: broad, rehbock or francis"))?,
            ("C", StructureKind::Weir(w)) => w.c = if clears(v) { None } else { Some(positive(k, v)?) },
            ("P", StructureKind::Weir(w)) => w.height = if clears(v) { None } else { Some(positive(k, v)?) },
            ("ENDS", StructureKind::Weir(w)) => w.contractions = v.trim().parse::<u32>().ok().filter(|e| *e <= 2).ok_or_else(|| format!("ENDS={v}: 0, 1 or 2"))?,
            _ => return Err(format!("Unknown {} option '{k}' ({})", word.to_lowercase(), if culvert { CULVERT_KEYS } else { WEIR_KEYS })),
        }
    }
    if let StructureKind::Culvert(c) = &mut st.kind {
        if span.is_some() || rise.is_some() {
            let (s0, r0) = match c.shape {
                PipeShape::Box { span, rise } => (Some(span), Some(rise)),
                _ => (None, None),
            };
            c.shape = PipeShape::Box { span: span.or(s0).ok_or("a box culvert needs SPAN= and RISE=")?, rise: rise.or(r0).ok_or("a box culvert needs SPAN= and RISE=")? };
        }
        if !c.shape.valid() {
            return Err("the culvert needs its size: D=<mm>, or SPAN=<mm> RISE=<mm> for a box".into());
        }
    }
    if let StructureKind::Weir(w) = &st.kind {
        if !w.crest.is_finite() || w.length <= 0.0 {
            return Err("the weir needs CREST=<elevation> and LEN=<m>".into());
        }
    }
    if !st.station.is_finite() {
        return Err(format!("the {} needs its station: STA=<station>", word.to_lowercase()));
    }
    st.check()?;
    let line = format!("{word} '{}' at {}: {}", st.name, civil_engine::format::format_station(st.station, 2), st.text());
    match existing {
        Some(i) => m.structures[i] = st,
        None => m.structures.push(st),
    }
    m.structures.sort_by(|a, b| a.station.total_cmp(&b.station));
    Ok(line)
}

/// `RD_RIVER <name> CULVERT|WEIR ADD|DELETE …`: the structure words, when
/// the line has them: (river words, culvert?, add?).
fn structure_words(rest: &str) -> Option<(String, bool, bool)> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let n = words.len();
    if n < 2 {
        return None;
    }
    let (what, act) = (words[n - 2].to_ascii_uppercase(), words[n - 1].to_ascii_uppercase());
    let culvert = match what.as_str() {
        "CULVERT" => true,
        "WEIR" => false,
        _ => return None,
    };
    let add = match act.as_str() {
        "ADD" => true,
        "DELETE" => false,
        _ => return None,
    };
    Some((words[..n - 2].join(" "), culvert, add))
}

/// The structure part of `RD_RIVER`.
fn structure_cmd(host: &mut dyn HostApi, p: &Project, river_name: &str, culvert: bool, add: bool, opts: &[(String, String)]) -> Result<(), String> {
    let name = river_name.replace('_', " ");
    let (real, mut m) = river::load_river(&p.dir, name.trim())?;
    let line = if add {
        let line = add_structure(&mut m, culvert, opts)?;
        // The station must fall between two of the river's sections.
        let d = river::river_data(&p.core(), &m)?;
        let (xs, _) = river::build_sections(&m, &d)?;
        river::place_structures(&m, &xs)?;
        line
    } else {
        let n = opts.iter().find(|(k, _)| k == "NAME").map(|(_, v)| spaced_name(v)).transpose()?.ok_or("DELETE needs NAME=<structure>")?;
        if let Some((k, _)) = opts.iter().find(|(k, _)| k != "NAME") {
            return Err(format!("Unknown option '{k}' (DELETE takes NAME=)"));
        }
        let i = m.structures.iter().position(|s| s.name.eq_ignore_ascii_case(&n)).ok_or_else(|| format!("No culvert or weir '{n}' in '{real}' ({})", m.structures.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))?;
        let s = m.structures.remove(i);
        format!("{} '{}' deleted", s.kind_label(), s.name)
    };
    river::save_river(&p.dir, &real, &m)?;
    let tail = if river::load_results(&p.dir, &real).is_some() { " Its results are now out of date: RD_RIVERRUN." } else { "" };
    host.push_info(&format!("Civil-OCS: river '{real}': {line}.{tail}"));
    Ok(())
}

// ── The dialog ──────────────────────────────────────────────────────────

/// The pages of [`RiverDialog`].
pub(super) const PAGES: [&str; 6] = ["River", "Flows and boundaries", "Banks and Manning n", "Reach lengths and coefficients", "Ineffective areas and levees", "Culverts and weirs"];

/// `RD_RIVER`'s page dialog: page 1 the river (new or saved), alignment
/// and surface; page 2 the sample line group, stationing, regime, flows,
/// flow changes and boundaries; then a table page per setting group (one
/// row per cross section; a blank cell takes the default). OK on the last
/// page saves the model; it never picks.
pub(super) struct RiverDialog {
    pub(super) page: usize,
    project: Project,
    pub(super) rivers: Vec<String>,
    pub(super) alignments: Vec<String>,
    pub(super) surfaces: Vec<String>,
    /// 0: new; i: rivers[i - 1].
    pub(super) pick: usize,
    pub(super) name: String,
    pub(super) model: RiverModel,
    /// The cross section stations of the model's group.
    pub(super) stations: Vec<f64>,
    pub(super) run: bool,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
    /// The text boxes as last typed, shown again when a page is refused.
    typed: std::collections::HashMap<String, String>,
}

fn opt_text(v: Option<f64>) -> String {
    v.map_or(String::new(), |x| format!("{x}"))
}

fn cell_num(row: &[String], i: usize, what: &str) -> Result<Option<f64>, String> {
    let t = row.get(i).map(|s| s.trim()).unwrap_or("");
    if t.is_empty() {
        return Ok(None);
    }
    t.parse::<f64>().ok().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("{what}: '{t}' is not a number"))
}

impl RiverDialog {
    pub(super) fn new(p: &Project) -> Result<Self, String> {
        let alignments: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        if alignments.is_empty() {
            return Err("A river model needs an alignment (the river centreline) with sample lines (RD_SAMPLELINES) and a surface.".into());
        }
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        if surfaces.is_empty() {
            return Err("A river model needs a surface (RD_SURFCREATE).".into());
        }
        let rivers = river::river_names(&p.dir);
        let mut model = RiverModel { alignment: alignments[0].clone(), surface: surfaces[0].clone(), ..Default::default() };
        model.profiles = vec![FlowProfile::new("PF 1", 10.0)];
        let name = (1..).map(|k| format!("River {k}")).find(|n| !rivers.iter().any(|r| r.eq_ignore_ascii_case(n))).expect("a free name");
        Ok(Self { page: 1, project: p.clone(), rivers, alignments, surfaces, pick: 0, name, model, stations: Vec::new(), run: false, error: None, closed: false, typed: Default::default() })
    }

    fn groups(&self) -> Vec<String> {
        self.project.sample_groups(&self.model.alignment).into_iter().map(|g| g.name).collect()
    }

    fn load_stations(&mut self) {
        let p = &self.project;
        self.stations = p
            .alignment(&self.model.alignment)
            .ok()
            .and_then(|d| Alignment::new(&d).ok())
            .and_then(|a| p.sample_groups(&self.model.alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&self.model.group)).and_then(|g| g.stations(&a).ok()))
            .unwrap_or_default();
        if self.model.stationing == Stationing::Upstream {
            self.stations.reverse();
        }
    }

    fn head(&self) -> DialogDef {
        let mut d = DialogDef::new("River Model (HEC-RAS Style)").width(720.0).submit_label("Apply");
        d = d.with_control(DialogControl::InfoText { text: format!("Page {} of {}: {}.", self.page, PAGES.len(), PAGES[self.page - 1]), align_h: None });
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d
    }

    fn back(d: DialogDef) -> DialogDef {
        d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false })
    }

    /// A text box's default: as typed when the page was refused.
    fn shown(&self, id: &str, default: String) -> String {
        match (&self.error, self.typed.get(id)) {
            (Some(_), Some(t)) => t.clone(),
            _ => default,
        }
    }

    fn row_of(&self, s: f64) -> XsSetting {
        self.model.setting(s).cloned().unwrap_or_else(|| XsSetting::at(s))
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = self.head();
        let sta = |s: f64| civil_engine::format::format_station(s, 2);
        let m = &self.model;
        match self.page {
            1 => {
                let mut rivers = vec!["New river".to_owned()];
                rivers.extend(self.rivers.iter().cloned());
                let ai = self.alignments.iter().position(|a| a.eq_ignore_ascii_case(&m.alignment)).unwrap_or(0);
                let si = self.surfaces.iter().position(|a| a.eq_ignore_ascii_case(&m.surface)).unwrap_or(0);
                d = d
                    .with_control(DialogControl::InfoText { text: "One reach on an alignment (the river centreline); its cross sections are a sample line group's lines cut on a surface. Choosing a saved river loads it on the next page.".into(), align_h: None })
                    .with_control(DialogControl::Choice { id: "river".into(), label: "River:".into(), options: rivers, default_index: self.pick })
                    .with_control(DialogControl::Text { id: "name".into(), label: "Name (a new river):".into(), default: self.shown("name", self.name.clone()) })
                    .with_control(DialogControl::Choice { id: "align".into(), label: "Alignment:".into(), options: self.alignments.clone(), default_index: ai })
                    .with_control(DialogControl::Choice { id: "surf".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: si });
            }
            2 => {
                let groups = self.groups();
                let gi = groups.iter().position(|g| g.eq_ignore_ascii_case(&m.group)).unwrap_or(0);
                let flows: Vec<Vec<String>> = m
                    .profiles
                    .iter()
                    .map(|p| vec![p.name.clone(), format!("{}", p.q), p.upstream.map(|b| b.text()).unwrap_or_default(), p.downstream.map(|b| b.text()).unwrap_or_default()])
                    .collect();
                let changes: Vec<Vec<String>> = m.profiles.iter().flat_map(|p| p.changes.iter().map(|c| vec![p.name.clone(), sta(c.station), format!("{}", c.q)])).collect();
                if groups.is_empty() {
                    d = d.with_control(DialogControl::InfoText { text: format!("'{}' has no sample line groups: make one with RD_SAMPLELINES, then come back.", m.alignment), align_h: None });
                } else {
                    d = d.with_control(DialogControl::Choice { id: "group".into(), label: "Sample line group:".into(), options: groups, default_index: gi });
                }
                d = d
                    .with_control(DialogControl::Choice { id: "stationing".into(), label: "Alignment stations grow:".into(), options: vec!["downstream".into(), "upstream (HEC-RAS river stations)".into()], default_index: (m.stationing == Stationing::Upstream) as usize })
                    .with_control(DialogControl::Choice { id: "regime".into(), label: "Flow regime:".into(), options: RiverRegime::ALL.iter().map(|r| r.label().to_owned()).collect(), default_index: RiverRegime::ALL.iter().position(|r| *r == m.regime).unwrap_or(0) })
                    .with_control(DialogControl::Table { id: "flows".into(), label: Some("Flow profiles (boundaries blank: the model's)".into()), headers: ["Profile", "Q (m³/s)", "Upstream boundary", "Downstream boundary"].map(String::from).to_vec(), rows: flows, allow_add: true, allow_delete: true })
                    .with_control(DialogControl::Table { id: "changes".into(), label: Some("Flow change points (Q from the station downstream)".into()), headers: ["Profile", "Station", "Q (m³/s)"].map(String::from).to_vec(), rows: changes, allow_add: true, allow_delete: true })
                    .with_control(DialogControl::Text { id: "up".into(), label: "Upstream boundary (supercritical, mixed):".into(), default: self.shown("up", m.upstream.text()) })
                    .with_control(DialogControl::Text { id: "down".into(), label: "Downstream boundary (subcritical, mixed):".into(), default: self.shown("down", m.downstream.text()) })
                    .with_control(DialogControl::InfoText { text: "Boundaries: WS:<elevation>, NORMAL (bed slope), NORMAL:<slope> or CRITICAL.".into(), align_h: None })
                    .with_control(DialogControl::Text { id: "flood".into(), label: "Floodplain step along the alignment (m):".into(), default: self.shown("flood", format!("{}", m.flood_step)) })
                    .with_control(DialogControl::Checkbox { id: "labels".into(), label: "Label the floodplain with WS elevations".into(), default: m.flood_labels });
                d = Self::back(d);
            }
            3 => {
                let rows: Vec<Vec<String>> = self
                    .stations
                    .iter()
                    .map(|&s| {
                        let x = self.row_of(s);
                        let b = x.banks;
                        let n = x.n;
                        let changes = x.n_changes.iter().map(|c| format!("{}:{}", c[0], c[1])).collect::<Vec<_>>().join(",");
                        vec![sta(s), opt_text(b.map(|b| b[0])), opt_text(b.map(|b| b[1])), opt_text(n.map(|n| n[0])), opt_text(n.map(|n| n[1])), opt_text(n.map(|n| n[2])), changes]
                    })
                    .collect();
                d = d
                    .with_control(DialogControl::Text { id: "n".into(), label: "Default n (LOB, channel, ROB):".into(), default: self.shown("n", format!("{},{},{}", m.n[0], m.n[1], m.n[2])) })
                    .with_control(DialogControl::InfoText { text: "Banks are sample line offsets (negative: left of the alignment); blank banks are guessed from the lowest point, blank n takes the default. The last column is for a section whose roughness changes across it more than three times: from each offset on, that n, written offset:n with commas between (-12:0.08,-3:0.035,4:0.06); blank: the three n.".into(), align_h: None })
                    .with_control(DialogControl::Table { id: "banks".into(), label: Some("Cross sections".into()), headers: ["Station", "Bank 1 (m)", "Bank 2 (m)", "n LOB", "n Channel", "n ROB", "n change points (offset:n, …)"].map(String::from).to_vec(), rows, allow_add: false, allow_delete: false });
                d = Self::back(d);
            }
            4 => {
                let rows: Vec<Vec<String>> = self
                    .stations
                    .iter()
                    .map(|&s| {
                        let x = self.row_of(s);
                        let l = x.lengths;
                        vec![sta(s), opt_text(l.map(|l| l[0])), opt_text(l.map(|l| l[1])), opt_text(l.map(|l| l[2])), opt_text(x.contraction), opt_text(x.expansion)]
                    })
                    .collect();
                d = d
                    .with_control(DialogControl::Text { id: "cc".into(), label: "Default contraction coefficient:".into(), default: self.shown("cc", format!("{}", m.contraction)) })
                    .with_control(DialogControl::Text { id: "ce".into(), label: "Default expansion coefficient:".into(), default: self.shown("ce", format!("{}", m.expansion)) })
                    .with_control(DialogControl::InfoText { text: "Reach lengths to the next section downstream; blank: along the centreline. Coefficients blank: the defaults (HEC-RAS 0.1 / 0.3; 0.3 / 0.5 at structures).".into(), align_h: None })
                    .with_control(DialogControl::Table { id: "lengths".into(), label: Some("Cross sections".into()), headers: ["Station", "L LOB (m)", "L Channel (m)", "L ROB (m)", "Contraction", "Expansion"].map(String::from).to_vec(), rows, allow_add: false, allow_delete: false });
                d = Self::back(d);
            }
            5 => {
                let rows: Vec<Vec<String>> = self
                    .stations
                    .iter()
                    .map(|&s| {
                        let x = self.row_of(s);
                        let mut r = vec![sta(s)];
                        for v in [x.ineffective[0], x.ineffective[1], x.levees[0], x.levees[1]] {
                            r.push(opt_text(v.map(|v| v[0])));
                            r.push(opt_text(v.map(|v| v[1])));
                        }
                        r
                    })
                    .collect();
                d = d
                    .with_control(DialogControl::InfoText { text: "Left and right are the river's, looking downstream; stations are sample line offsets. An ineffective area holds no flow beyond its station until the water rises above its elevation; a levee keeps the water out beyond its station until it is overtopped.".into(), align_h: None })
                    .with_control(DialogControl::Table {
                        id: "limits".into(),
                        label: Some("Cross sections".into()),
                        headers: ["Station", "Ineff. L offset", "Ineff. L elev.", "Ineff. R offset", "Ineff. R elev.", "Levee L offset", "Levee L elev.", "Levee R offset", "Levee R elev."].map(String::from).to_vec(),
                        rows,
                        allow_add: false,
                        allow_delete: false,
                    });
                d = Self::back(d);
            }
            _ => {
                let culvert = |st: &&RiverStructure| matches!(st.kind, StructureKind::Culvert(_));
                let culverts: Vec<Vec<String>> = m.structures.iter().filter(culvert).map(|st| structure_row(st, &CULVERT_COLUMNS)).collect();
                let weirs: Vec<Vec<String>> = m.structures.iter().filter(|st| !culvert(st)).map(|st| structure_row(st, &WEIR_COLUMNS)).collect();
                let first = self.stations.first().copied().unwrap_or(0.0);
                let headers = |columns: &[(&str, &str)]| ["Name", "Station"].into_iter().chain(columns.iter().map(|(h, _)| *h)).map(String::from).collect::<Vec<_>>();
                d = d
                    .with_control(DialogControl::InfoText {
                        text: format!(
                            "One row per culvert or weir, each between two cross sections (sections {} to {}). A blank cell takes the default.                              A culvert is round (its diameter) or a box (span and rise); its inverts, blank, are the bed at the sections on each side;                              its inlet is one of {}; with a road crest the water also passes over the road as over a weir.                              A weir's type is broad, rehbock or francis.",
                            sta(first),
                            sta(self.stations.last().copied().unwrap_or(first)),
                            InletType::ALL.iter().map(|t| t.word()).collect::<Vec<_>>().join(", ")
                        ),
                        align_h: None,
                    })
                    .with_control(DialogControl::Table { id: "culverts".into(), label: Some("Culverts".into()), headers: headers(&CULVERT_COLUMNS), rows: culverts, allow_add: true, allow_delete: true })
                    .with_control(DialogControl::Table { id: "weirs".into(), label: Some("Weirs".into()), headers: headers(&WEIR_COLUMNS), rows: weirs, allow_add: true, allow_delete: true })
                    .with_control(DialogControl::Checkbox { id: "run".into(), label: name_the_buttons("Compute it after saving (RD_RIVERRUN)"), default: self.run });
                d = Self::back(d).submit_label("Save");
            }
        }
        d
    }

    /// Take a page's values; Ok(true) when the model is complete (last page).
    pub(super) fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        let choice = |k: &str| match values.get(k) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        let text = |k: &str| match values.get(k) {
            Some(DialogValue::Text(t)) => Some(t.trim().to_owned()),
            _ => None,
        };
        let table = |k: &str| match values.get(k) {
            Some(DialogValue::Table(rows)) => Some(rows.clone()),
            _ => None,
        };
        self.typed = values
            .iter()
            .filter_map(|(k, v)| match v {
                DialogValue::Text(t) => Some((k.clone(), t.clone())),
                _ => None,
            })
            .collect();
        let m = &mut self.model;
        match self.page {
            1 => {
                if let Some(i) = choice("river") {
                    if i != self.pick && i > 0 {
                        let (real, loaded) = river::load_river(&self.project.dir, &self.rivers[i - 1])?;
                        self.name = real;
                        *m = loaded;
                    }
                    self.pick = i.min(self.rivers.len());
                }
                if self.pick == 0 {
                    if let Some(n) = text("name") {
                        // Kept as typed, so a refusal shows it again.
                        self.name = n;
                    }
                    self.name = river::check_river_name(&self.name)?;
                    if self.rivers.iter().any(|r| r.eq_ignore_ascii_case(&self.name)) {
                        return Err(format!("a river '{}' exists: choose it above to edit it", self.name));
                    }
                }
                if let Some(i) = choice("align") {
                    if let Some(a) = self.alignments.get(i) {
                        if !a.eq_ignore_ascii_case(&m.alignment) {
                            m.group.clear();
                        }
                        m.alignment = a.clone();
                    }
                }
                if let Some(i) = choice("surf") {
                    if let Some(s) = self.surfaces.get(i) {
                        m.surface = s.clone();
                    }
                }
                Ok(false)
            }
            2 => {
                let groups = self.project.sample_groups(&m.alignment).into_iter().map(|g| g.name).collect::<Vec<_>>();
                if groups.is_empty() {
                    return Err(format!("'{}' has no sample line groups (RD_SAMPLELINES)", m.alignment));
                }
                m.group = groups[choice("group").unwrap_or(0).min(groups.len() - 1)].clone();
                if let Some(i) = choice("stationing") {
                    m.stationing = if i == 1 { Stationing::Upstream } else { Stationing::Downstream };
                }
                if let Some(i) = choice("regime") {
                    m.regime = RiverRegime::ALL[i.min(2)];
                }
                if let Some(rows) = table("flows") {
                    let mut pfs = Vec::new();
                    for r in rows.iter().filter(|r| r.iter().any(|c| !c.trim().is_empty())) {
                        let name = r.first().map(|s| s.trim().to_owned()).unwrap_or_default();
                        let q = cell_num(r, 1, &format!("profile '{name}' Q"))?.ok_or_else(|| format!("profile '{name}' needs a Q"))?;
                        if name.is_empty() || q <= 0.0 {
                            return Err("each flow profile needs a name and a Q above 0".into());
                        }
                        let bc = |i: usize| -> Result<Option<Bc>, String> {
                            let t = r.get(i).map(|s| s.trim()).unwrap_or("");
                            if t.is_empty() { Ok(None) } else { Bc::parse(t).map(Some) }
                        };
                        let mut pf = FlowProfile::new(&name, q);
                        pf.upstream = bc(2)?;
                        pf.downstream = bc(3)?;
                        pfs.push(pf);
                    }
                    if pfs.is_empty() {
                        return Err("add at least one flow profile".into());
                    }
                    m.profiles = pfs;
                }
                if let Some(rows) = table("changes") {
                    for r in rows.iter().filter(|r| r.iter().any(|c| !c.trim().is_empty())) {
                        let pn = r.first().map(|s| s.trim()).unwrap_or("");
                        let s = parse_station(r.get(1).map(|s| s.trim()).unwrap_or(""))?;
                        let q = cell_num(r, 2, "flow change Q")?.filter(|q| *q > 0.0).ok_or("a flow change needs a Q above 0")?;
                        let pf = profile_mut(m, pn)?;
                        pf.changes.push(FlowChange { station: s, q });
                    }
                }
                if let Some(t) = text("up") {
                    m.upstream = Bc::parse(&t)?;
                }
                if let Some(t) = text("down") {
                    m.downstream = Bc::parse(&t)?;
                }
                if let Some(t) = text("flood") {
                    m.flood_step = num("Floodplain step", &t)?;
                    if m.flood_step <= 0.0 {
                        return Err("the floodplain step must be above 0".into());
                    }
                }
                if let Some(DialogValue::Bool(b)) = values.get("labels") {
                    m.flood_labels = *b;
                }
                self.load_stations();
                if self.stations.len() < 2 {
                    return Err(format!("sample line group '{}' has fewer than two lines", self.model.group));
                }
                Ok(false)
            }
            3 => {
                if let Some(t) = text("n") {
                    m.n = n_values("Default n", &t.replace(' ', ""))?;
                }
                if let Some(rows) = table("banks") {
                    for (r, &s) in rows.iter().zip(&self.stations) {
                        let at = civil_engine::format::format_station(s, 2);
                        let (b1, b2) = (cell_num(r, 1, &format!("{at} bank 1"))?, cell_num(r, 2, &format!("{at} bank 2"))?);
                        let banks = match (b1, b2) {
                            (Some(a), Some(b)) => Some([a, b]),
                            (None, None) => None,
                            _ => return Err(format!("{at}: give both banks or neither")),
                        };
                        let n: Vec<Option<f64>> = (3..6).map(|i| cell_num(r, i, &format!("{at} n"))).collect::<Result<_, _>>()?;
                        let n = match (n[0], n[1], n[2]) {
                            (Some(a), Some(b), Some(c)) if [a, b, c].iter().all(|v| *v > 0.0 && *v < 1.0) => Some([a, b, c]),
                            (None, None, None) => None,
                            _ => return Err(format!("{at}: give all three n (between 0 and 1) or none")),
                        };
                        // The n change points, when the table has their
                        // column (a dialog answered without it leaves them).
                        let changes = match r.get(6).map(|c| c.split_whitespace().collect::<String>()) {
                            Some(c) if c.is_empty() => Some(Vec::new()),
                            Some(c) => Some(n_changes("n change points", &c).map_err(|e| format!("{at}: {}", e.replace("n change points=", "n change points '").replacen(": ", "': ", 1)))?),
                            None => None,
                        };
                        let x = self.model.setting_mut(s);
                        x.banks = banks;
                        x.n = n;
                        if let Some(c) = changes {
                            x.n_changes = c;
                        }
                    }
                }
                self.model.tidy();
                Ok(false)
            }
            4 => {
                if let Some(t) = text("cc") {
                    m.contraction = coefficient("Contraction", &t)?;
                }
                if let Some(t) = text("ce") {
                    m.expansion = coefficient("Expansion", &t)?;
                }
                if let Some(rows) = table("lengths") {
                    for (r, &s) in rows.iter().zip(&self.stations) {
                        let at = civil_engine::format::format_station(s, 2);
                        let l: Vec<Option<f64>> = (1..4).map(|i| cell_num(r, i, &format!("{at} length"))).collect::<Result<_, _>>()?;
                        let lengths = match (l[0], l[1], l[2]) {
                            (Some(a), Some(b), Some(c)) if [a, b, c].iter().all(|v| *v >= 0.0) => Some([a, b, c]),
                            (None, None, None) => None,
                            _ => return Err(format!("{at}: give all three reach lengths (0 or more) or none")),
                        };
                        let cc = cell_num(r, 4, &format!("{at} contraction"))?;
                        let ce = cell_num(r, 5, &format!("{at} expansion"))?;
                        if [cc, ce].iter().flatten().any(|c| !(0.0..=1.0).contains(c)) {
                            return Err(format!("{at}: coefficients from 0 to 1"));
                        }
                        let x = self.model.setting_mut(s);
                        x.lengths = lengths;
                        x.contraction = cc;
                        x.expansion = ce;
                    }
                }
                self.model.tidy();
                Ok(false)
            }
            5 => {
                if let Some(rows) = table("limits") {
                    for (r, &s) in rows.iter().zip(&self.stations) {
                        let at = civil_engine::format::format_station(s, 2);
                        let mut pairs = [None; 4];
                        for (k, slot) in pairs.iter_mut().enumerate() {
                            let (o, z) = (cell_num(r, 1 + 2 * k, &at)?, cell_num(r, 2 + 2 * k, &at)?);
                            *slot = match (o, z) {
                                (Some(o), Some(z)) => Some([o, z]),
                                (None, None) => None,
                                _ => return Err(format!("{at}: an ineffective area or levee needs both its offset and its elevation")),
                            };
                        }
                        let x = self.model.setting_mut(s);
                        x.ineffective = [pairs[0], pairs[1]];
                        x.levees = [pairs[2], pairs[3]];
                    }
                }
                self.model.tidy();
                Ok(false)
            }
            _ => {
                // The two tables as answered (a dialog answered without one
                // of them keeps the model's structures of that kind).
                let (culverts, weirs) = (table("culverts"), table("weirs"));
                if culverts.is_some() || weirs.is_some() {
                    let kept = |culvert: bool| self.model.structures.iter().filter(move |st| matches!(st.kind, StructureKind::Culvert(_)) == culvert).cloned();
                    let mut built = RiverModel { structures: Vec::new(), ..self.model.clone() };
                    for (culvert, rows, columns) in [(true, &culverts, &CULVERT_COLUMNS[..]), (false, &weirs, &WEIR_COLUMNS[..])] {
                        let Some(rows) = rows else {
                            built.structures.extend(kept(culvert));
                            continue;
                        };
                        for r in rows.iter().filter(|r| r.iter().any(|c| !c.trim().is_empty())) {
                            let name = r.first().map(|s| s.trim().to_owned()).unwrap_or_default();
                            let o = row_options(r, columns)?;
                            add_structure(&mut built, culvert, &o).map_err(|e| {
                                let e = headings_refusal(&e, culvert);
                                if name.is_empty() { e } else { format!("'{name}': {e}") }
                            })?;
                        }
                    }
                    self.model.structures = built.structures;
                }
                if let Some(DialogValue::Bool(b)) = values.get("run") {
                    self.run = *b;
                }
                Ok(true)
            }
        }
    }

    /// Check the whole model against the project, then save it.
    pub(super) fn save(&mut self) -> Result<std::path::PathBuf, String> {
        let d = river::river_data(&self.project.core(), &self.model)?;
        let (xs, _) = river::build_sections(&self.model, &d)?;
        river::place_structures(&self.model, &xs)?;
        river::save_river(&self.project.dir, &self.name, &self.model)
    }
}

impl InteractiveCommand for RiverDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_RIVER  {e}. Fix the values:"),
            None => "RD_RIVER  River model:".into(),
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
        if matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.page = self.page.saturating_sub(1).max(1);
            self.error = None;
            return CommandStep::NeedPoint;
        }
        match self.take(&values) {
            Ok(false) => {
                self.page += 1;
                self.error = None;
                CommandStep::NeedPoint
            }
            Ok(true) => match self.save() {
                Ok(_) => {
                    self.closed = true;
                    let n = self.name.replace(' ', "_");
                    CommandStep::Dispatch(if self.run { format!("RD_RIVERRUN {n}") } else { format!("RD_RIVER {n} INFO") })
                }
                Err(e) => {
                    self.error = Some(e);
                    CommandStep::NeedPoint
                }
            },
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
#[path = "river_tests.rs"]
mod tests;
