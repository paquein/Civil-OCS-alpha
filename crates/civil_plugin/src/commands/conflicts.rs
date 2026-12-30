// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CONFLICTS` (U3): the interference check over the project's utility
//! networks (see [`civil_engine::hydraulics::interference`]).
//!
//! - `RD_CONFLICTS [NETS=a,b|*] [SURF=<surface>] [ALIGN=<alignment>]` runs
//!   the check, saves `hydraulics/pipes/conflicts.json`, writes the
//!   conflicts and crossings reports, draws the markers (plan, 3D, the
//!   alignment's profile and section views) and lists a summary;
//! - `RD_CONFLICTS FIX <id> [APPLY [FORCE]]` shows a conflict's suggested
//!   fix, APPLY performs it and checks again. A water fix lowers or raises
//!   the pipe with bends (`RD_WATERLOWER`'s change); a gravity fix moves
//!   one end invert and locks the pipe, refused when it breaks the slope
//!   rules unless FORCE. `RD_CONFLICTS FIX * APPLY` applies every water
//!   fix (the gravity ones are listed to apply one by one);
//! - `RD_CONFLICTS RULES [RESET] [PAIR=<kind>,<kind> H= V= ABOVE= RUN=
//!   STRUCT=]… [COVER=<kind> MIN= MAX=]…` lists or edits the clearance
//!   table (`hydraulics/pipes/clearances.json`);
//! - `RD_CONFLICTS LIST` lists the saved check, `RD_CONFLICTS CLEAR`
//!   erases the markers;
//! - bare, a page dialog: networks, surface, alignment, or the rules.

use super::pipes::{net_kind, num, redraw_all_sections, refresh, save_and_draw, Ground};
use super::*;
use civil_engine::hydraulics::interference::{self as itf, CheckOptions, Clearances, ConflictSet, ConflictType, FixAction};
use civil_engine::hydraulics::interference_out;
use civil_engine::hydraulics::pipenet::{self, NetKind};
use civil_engine::hydraulics::waternet::{self, Lower};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// What `RD_CONFLICTS` was asked.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ConfCmd {
    Dialog,
    Run(CheckOptions),
    Fix { id: String, apply: bool, force: bool },
    Rules { reset: bool, edits: Vec<(String, String)> },
    List,
    Clear,
}

const RUN_KEYS: &str = "NETS=<a,b>|*, SURF=<surface>, ALIGN=<alignment>";

pub(super) fn parse(args: &str) -> Result<ConfCmd, String> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let Some(first) = words.first() else { return Ok(ConfCmd::Dialog) };
    let flag = |w: &str| words[1..].iter().any(|x| x.eq_ignore_ascii_case(w));
    match first.to_ascii_uppercase().as_str() {
        "FIX" => {
            let id = words.get(1).filter(|w| !w.eq_ignore_ascii_case("APPLY")).ok_or("RD_CONFLICTS FIX <id>|* [APPLY [FORCE]]: name the conflict (C1, C2…)")?;
            for w in &words[2..] {
                if !w.eq_ignore_ascii_case("APPLY") && !w.eq_ignore_ascii_case("FORCE") {
                    return Err(format!("'{w}': RD_CONFLICTS FIX <id>|* [APPLY [FORCE]]"));
                }
            }
            let (apply, force) = (flag("APPLY"), flag("FORCE"));
            if force && !apply {
                return Err("FORCE goes with APPLY".into());
            }
            Ok(ConfCmd::Fix { id: (*id).to_owned(), apply, force })
        }
        "RULES" => {
            let rest = words[1..].join(" ");
            let (opts, _, name) = split_args(&rest);
            let reset = name.split_whitespace().any(|w| w.eq_ignore_ascii_case("RESET"));
            if let Some(w) = name.split_whitespace().find(|w| !w.eq_ignore_ascii_case("RESET")) {
                return Err(format!("'{w}': RD_CONFLICTS RULES [RESET] [PAIR=<kind>,<kind> H= V= ABOVE=yes|no RUN= STRUCT=] [COVER=<kind> MIN= MAX=]"));
            }
            Ok(ConfCmd::Rules { reset, edits: opts })
        }
        "LIST" if words.len() == 1 => Ok(ConfCmd::List),
        "CLEAR" if words.len() == 1 => Ok(ConfCmd::Clear),
        _ => {
            let (opts, hex, rest) = split_args(args);
            if let Some(h) = hex {
                return Err(format!("#{h}: RD_CONFLICTS takes no pick ({RUN_KEYS})"));
            }
            if !rest.trim().is_empty() {
                return Err(format!("'{}': RD_CONFLICTS [{RUN_KEYS}], or FIX, RULES, LIST, CLEAR", rest.trim()));
            }
            let mut o = CheckOptions::default();
            for (k, v) in opts {
                match k.as_str() {
                    "NETS" => o.networks = if v.trim() == "*" { Vec::new() } else { v.split(',').map(|n| n.trim().replace('_', " ")).filter(|n| !n.is_empty()).collect() },
                    "SURF" => o.surface = if matches!(v.trim(), "-" | "") { String::new() } else { v.replace('_', " ") },
                    "ALIGN" => o.alignment = if matches!(v.trim(), "-" | "") { String::new() } else { v.replace('_', " ") },
                    _ => return Err(format!("Unknown option '{k}' ({RUN_KEYS})")),
                }
            }
            Ok(ConfCmd::Run(o))
        }
    }
}

fn yes_no(k: &str, v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "yes" | "y" | "on" | "true" | "1" => Ok(true),
        "no" | "n" | "off" | "false" | "0" => Ok(false),
        _ => Err(format!("{k}={v}: yes or no")),
    }
}

/// Apply `RULES`' edits in order (`PAIR=` and `COVER=` say what the
/// values after them change); what changed.
pub(super) fn apply_rules(c: &mut Clearances, edits: &[(String, String)]) -> Result<Vec<String>, String> {
    let mut pair: Option<(NetKind, NetKind)> = None;
    let mut cover: Option<NetKind> = None;
    let mut said = Vec::new();
    for (k, v) in edits {
        let nonneg = |v: &str| -> Result<f64, String> {
            let x = num(k, v)?;
            if x >= 0.0 { Ok(x) } else { Err(format!("{k}={v}: 0 or more")) }
        };
        match k.as_str() {
            "PAIR" => {
                let ks: Vec<&str> = v.split(',').collect();
                let [a, b] = ks.as_slice() else { return Err(format!("PAIR={v}: two kinds, as PAIR=water,sanitary")) };
                pair = Some((net_kind(a)?, net_kind(b)?));
                cover = None;
            }
            "COVER" => {
                cover = Some(net_kind(v)?);
                pair = None;
            }
            "H" | "V" | "ABOVE" | "RUN" | "STRUCT" => {
                let (a, b) = pair.ok_or_else(|| format!("{k}= follows PAIR=<kind>,<kind>"))?;
                let r = c.pair_mut(a, b);
                match k.as_str() {
                    "H" => r.horizontal = nonneg(v)?,
                    "V" => r.vertical = nonneg(v)?,
                    "RUN" => r.parallel_length = nonneg(v)?,
                    "STRUCT" => r.structure = nonneg(v)?,
                    _ => r.water_above = yes_no(k, v)?,
                }
                said.push(format!("{}–{} {k}={v}", a.word().to_lowercase(), b.word().to_lowercase()));
            }
            "MIN" | "MAX" => {
                let kind = cover.ok_or_else(|| format!("{k}= follows COVER=<kind>"))?;
                let r = c.cover_mut(kind);
                if k == "MIN" {
                    r.min = nonneg(v)?;
                } else {
                    r.max = nonneg(v)?;
                }
                said.push(format!("{} cover {k}={v}", kind.word().to_lowercase()));
            }
            _ => return Err(format!("Unknown option '{k}' (PAIR=, H=, V=, ABOVE=, RUN=, STRUCT=, COVER=, MIN=, MAX=)")),
        }
    }
    c.check()?;
    Ok(said)
}

/// The table as lines.
pub(super) fn rules_lines(c: &Clearances) -> Vec<String> {
    let mut out = vec![format!("  {}", c.note)];
    for r in &c.pairs {
        out.push(format!(
            "  {}–{}: horizontal {:.2} m (runs of {:.1} m or more), vertical {:.2} m at crossings{}, structures {:.2} m",
            r.a.word().to_lowercase(),
            r.b.word().to_lowercase(),
            r.horizontal,
            r.parallel_length,
            r.vertical,
            if r.water_above { ", water above" } else { "" },
            r.structure
        ));
    }
    for k in &c.cover {
        out.push(format!("  {} cover {:.2} to {:.2} m (ground to outside crown)", k.kind.word().to_lowercase(), k.min, k.max));
    }
    out
}

/// Erase the plan and 3D markers.
fn erase_markers(host: &mut dyn HostApi) -> usize {
    draw::erase_tagged(host, &[crate::confdraw::LAYER_UTIL_CONF], &Tag::bare(crate::confdraw::TAG_KIND, crate::confdraw::TAG_NAME))
}

/// Draw `set`'s markers (plan, 3D, and the views of its alignment and
/// `old` alignment); the plan entity count and views redrawn.
fn draw_set(host: &mut dyn HostApi, p: &Project, set: &ConflictSet, old: Option<&str>) -> (usize, usize, usize) {
    draw::ensure_layers(host);
    erase_markers(host);
    let n = if set.shown {
        let mut ents = crate::confdraw::plan_entities(set, p.text_height());
        ents.extend(crate::confdraw::entities_3d(set));
        draw::add_tagged(host, ents, &Tag::bare(crate::confdraw::TAG_KIND, crate::confdraw::TAG_NAME))
    } else {
        0
    };
    let mut aligns: Vec<String> = Vec::new();
    for a in [Some(set.options.alignment.as_str()), old].into_iter().flatten() {
        if !a.trim().is_empty() && !aligns.iter().any(|x| x.eq_ignore_ascii_case(a)) {
            aligns.push(a.to_owned());
        }
    }
    let pv = if aligns.is_empty() { 0 } else { super::profile::redraw_drawn_views(host, p, &aligns) };
    let sv = if aligns.is_empty() { 0 } else { redraw_all_sections(host, p) };
    host.bump_geometry();
    host.set_dirty();
    (n, pv, sv)
}

/// The conflicts and crossings reports in `reports/`.
fn write_reports(host: &mut dyn HostApi, p: &Project, set: &ConflictSet) -> Vec<std::path::PathBuf> {
    let al = (!set.options.alignment.is_empty()).then_some(set.options.alignment.as_str());
    let m = crate::rptout::meta(p, al);
    let mut written = Vec::new();
    for (rep, suffix) in [(interference_out::conflicts_table(&m, set, false), "Conflicts"), (interference_out::crossings_table(&m, set, false), "UtilityCrossings")] {
        match crate::rptout::write(p, &format!("{}_{suffix}", p.name), &rep, crate::rptout::Output::Both) {
            Ok(files) => written.extend(files.csv.into_iter().chain(files.html)),
            Err(e) => host.push_output(&format!("  Report not written: {e}")),
        }
    }
    written
}

/// One conflict as a line.
fn conflict_line(p: &Project, set: &ConflictSet, c: &itf::Conflict) -> String {
    let sta = c.station.map(|s| {
        let fmt = p.label_set_for(&set.options.alignment);
        format!(" sta {} off {:+.2}", fmt.station(s), c.offset.unwrap_or(0.0))
    });
    format!(
        "  {} {} {}: {} at ({:.2}, {:.2}, {:.2}){}: {} {:.3} m, needs {:.3} m. Fix: {}",
        c.id,
        c.kind.word(),
        c.what,
        c.pipes(),
        c.x,
        c.y,
        c.z,
        sta.unwrap_or_default(),
        c.direction,
        c.measured,
        c.required,
        if c.fix.text.is_empty() { "—" } else { &c.fix.text }
    )
}

fn summary(set: &ConflictSet) -> String {
    let n = |t| set.count(t);
    format!(
        "{}: {} HARD, {} ORDER, {} CLEARANCE, {} COVER; {} between networks",
        plural(set.conflicts.len(), "conflict"),
        n(ConflictType::Hard),
        n(ConflictType::Order),
        n(ConflictType::Clearance),
        n(ConflictType::Cover),
        plural(set.crossings.len(), "crossing")
    )
}

/// Run, save, report and draw; the saved set.
fn run_check(host: &mut dyn HostApi, p: &Project, o: &CheckOptions, undo: &str) -> Result<ConflictSet, String> {
    let old = itf::load_conflicts(&p.dir).map(|s| s.options.alignment);
    let set = itf::run(&p.core(), o)?;
    let path = itf::save_conflicts(&p.dir, &set)?;
    host.push_undo(&undo_cmd(undo));
    let written = write_reports(host, p, &set);
    let (n, pv, sv) = draw_set(host, p, &set, old.as_deref());
    for note in &set.notes {
        host.push_output(&format!("  {note}"));
    }
    for c in set.conflicts.iter().take(30) {
        host.push_output(&conflict_line(p, &set, c));
    }
    if set.conflicts.len() > 30 {
        host.push_output(&format!("  … and {} more (see the conflicts report)", set.conflicts.len() - 30));
    }
    let mut msg = format!("Civil-OCS: interference check of {}: {}; saved in {}; markers {n_entities}", set.networks.join(", "), summary(&set), path.display(), n_entities = plural(n, "entity"));
    if pv + sv > 0 {
        msg.push_str(&format!(", redrawn {}, {}", plural(pv, "profile view"), plural(sv, "section view group")));
    }
    if !written.is_empty() {
        msg.push_str(&format!(". Reports: {}", written.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", ")));
    }
    msg.push_str(&format!(". Rules: {}.", set.rules_note));
    host.push_info(&msg);
    Ok(set)
}

/// Perform `action`; what was done.
fn apply_fix(host: &mut dyn HostApi, p: &Project, action: &FixAction, force: bool) -> Result<String, String> {
    match action {
        FixAction::None => Err("no automatic fix".into()),
        FixAction::Water { network, pipe, from, to, dz, bends, .. } => {
            let (real, mut net) = pipenet::load_network(&p.dir, network)?;
            let i = net.pipe_index(pipe).ok_or_else(|| format!("No pipe '{pipe}' in '{real}' any more"))?;
            // Lay first so the change starts from the pipe as it is now.
            refresh(p, &mut net)?;
            let g = Ground::of(p, &net)?;
            let notes = g.with(|f| waternet::lower_pipe(&mut net, i, *from, *to, Lower::By(*dz), *bends, f))?;
            for n in &notes {
                host.push_output(&format!("  {n}"));
            }
            for n in refresh(p, &mut net)? {
                host.push_output(&format!("  {n}"));
            }
            let tail = save_and_draw(host, p, &real, &net, None, true, "RD_CONFLICTS")?;
            Ok(format!("'{real}' pipe {pipe} {} by {:.2} m from {from:.2} to {to:.2} m along it with {bends}° bends (locked); network {tail}", if *dz < 0.0 { "lowered" } else { "raised" }, dz.abs()))
        }
        FixAction::Gravity { network, pipe, structure, at_end, invert_after, breaks, .. } => {
            if let Some(b) = breaks.as_ref().filter(|_| !force) {
                return Err(format!("this breaks the slope rules ({b}); add FORCE to apply it anyway, or change the design by hand"));
            }
            let (real, mut net) = pipenet::load_network(&p.dir, network)?;
            let i = net.pipe_index(pipe).ok_or_else(|| format!("No pipe '{pipe}' in '{real}' any more"))?;
            {
                let pm = &mut net.pipes[i];
                if *at_end {
                    pm.inv_end = *invert_after;
                } else {
                    pm.inv_start = *invert_after;
                }
                pm.locked = true;
            }
            for n in refresh(p, &mut net)? {
                host.push_output(&format!("  {n}"));
            }
            let tail = save_and_draw(host, p, &real, &net, None, true, "RD_CONFLICTS")?;
            Ok(format!("'{real}' pipe {pipe}'s invert at {structure} set to {invert_after:.3} (locked: RD_PIPEEDIT {} {pipe} INV=auto lays it again); network {tail}", real.replace(' ', "_")))
        }
    }
}

fn fix_cmd(host: &mut dyn HostApi, p: &Project, id: &str, apply: bool, force: bool) -> Result<(), String> {
    let set = itf::load_conflicts(&p.dir).ok_or("No interference check yet: run RD_CONFLICTS first")?;
    let stale = itf::out_of_date(&p.core()).unwrap_or(true);
    let todo: Vec<&itf::Conflict> = if id.trim() == "*" {
        set.conflicts.iter().filter(|c| matches!(c.fix.action, FixAction::Water { .. })).collect()
    } else {
        vec![set.conflict(id).ok_or_else(|| format!("No conflict '{id}' in the last check ({})", set.conflicts.iter().map(|c| c.id.as_str()).take(30).collect::<Vec<_>>().join(", ")))?]
    };
    if !apply {
        for c in &todo {
            host.push_output(&conflict_line(p, &set, c));
            if let FixAction::Water { notes, .. } = &c.fix.action {
                for n in notes {
                    host.push_output(&format!("    {n}"));
                }
            }
        }
        let how = match todo.first().map(|c| &c.fix.action) {
            _ if id.trim() == "*" => format!("{}; to apply {}, type RD_CONFLICTS FIX * APPLY", plural(todo.len(), "water fix"), one_or(todo.len(), "it", "them")),
            Some(FixAction::Gravity { breaks: Some(_), .. }) => format!("it breaks the slope rules: to apply it anyway, type RD_CONFLICTS FIX {id} APPLY FORCE"),
            Some(FixAction::None) => "no automatic fix: change the design by hand".into(),
            _ => format!("to apply it, type RD_CONFLICTS FIX {id} APPLY"),
        };
        host.push_info(&say_the_buttons(&format!("Civil-OCS: {}{how}.", if stale { "the check is OUT OF DATE (run RD_CONFLICTS again); " } else { "" })));
        return Ok(());
    }
    if stale {
        return Err("The check is out of date (a network, the surface or the rules changed since): run RD_CONFLICTS again, then apply the fix".into());
    }
    if todo.is_empty() {
        return Err("No water fixes to apply in the last check (gravity fixes are applied one by one: RD_CONFLICTS FIX <id> APPLY)".into());
    }
    let mut done = Vec::new();
    for c in &todo {
        match apply_fix(host, p, &c.fix.action, force) {
            Ok(t) => done.push((c.id.clone(), c.kind, c.a.label(), c.b.as_ref().map(|b| b.label()), t)),
            Err(e) if todo.len() == 1 => return Err(format!("{} not fixed: {e}", c.id)),
            Err(e) => host.push_output(&format!("  {} not fixed: {e}", c.id)),
        }
    }
    for (_, _, _, _, t) in &done {
        host.push_output(&format!("  {t}"));
    }
    if id.trim() == "*" {
        let gravity: Vec<&str> = set.conflicts.iter().filter(|c| matches!(c.fix.action, FixAction::Gravity { .. })).map(|c| c.id.as_str()).collect();
        if !gravity.is_empty() {
            host.push_output(&say_the_buttons(&format!("  Gravity fixes not applied (one by one: type RD_CONFLICTS FIX <id> APPLY): {}", gravity.join(", "))));
        }
    }
    // Check again with the same options.
    let new = run_check(host, p, &set.options, "RD_CONFLICTS")?;
    let cleared: Vec<String> = done.iter().filter(|(_, k, a, b, _)| !new.conflicts.iter().any(|c| c.kind == *k && c.a.label() == *a && c.b.as_ref().map(|x| x.label()) == *b)).map(|d| d.0.clone()).collect();
    host.push_info(&format!(
        "Civil-OCS: applied {}; rechecked: {} cleared{}.",
        plural(done.len(), "fix"),
        if cleared.is_empty() { "none".to_owned() } else { cleared.join(", ") },
        if cleared.len() < done.len() { " (the others remain: see the new list; ids are renumbered)" } else { " (ids are renumbered)" }
    ));
    Ok(())
}

/// `RD_CONFLICTS …` (see the module notes).
pub fn conflicts(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        match parse(args)? {
            ConfCmd::Dialog => {
                host.start_interactive(crate::commands::polished(Box::new(ConflictsDialog::new(&p))));
                Ok(())
            }
            ConfCmd::Run(o) => run_check(host, &p, &o, "RD_CONFLICTS").map(|_| ()),
            ConfCmd::Fix { id, apply, force } => fix_cmd(host, &p, &id, apply, force),
            ConfCmd::Rules { reset, edits } => {
                let (mut c, from_file) = itf::load_clearances(&p.dir)?;
                if reset {
                    c = Clearances::generic();
                }
                let said = apply_rules(&mut c, &edits)?;
                for l in rules_lines(&c) {
                    host.push_output(&l);
                }
                if reset || !said.is_empty() {
                    let path = itf::save_clearances(&p.dir, &c)?;
                    let stale = name_the_buttons(if itf::load_conflicts(&p.dir).is_some() { "; the last check is now out of date (RD_CONFLICTS)" } else { "" });
                    host.push_info(&format!("Civil-OCS: clearance rules {} saved in {}{stale}.", if reset { "reset to the generic ones and".to_owned() } else { format!("changed ({})", said.join(", ")) }, path.display()));
                } else {
                    host.push_info(&say_the_buttons(&format!(
                        "Civil-OCS: clearance rules {}. Change them with RD_CONFLICTS RULES PAIR=water,sanitary H=3 V=0.45 ABOVE=yes RUN=6 STRUCT=0.3, COVER=water MIN=1 MAX=3, or RESET.",
                        if from_file { format!("from {}", itf::clearances_path(&p.dir).display()) } else { "(the shipped generic ones; editing them writes hydraulics/pipes/clearances.json)".to_owned() }
                    )));
                }
                Ok(())
            }
            ConfCmd::List => {
                let set = itf::load_conflicts(&p.dir).ok_or("No interference check yet: run RD_CONFLICTS")?;
                for c in &set.conflicts {
                    host.push_output(&conflict_line(&p, &set, c));
                }
                let stale = itf::out_of_date(&p.core()).unwrap_or(true);
                host.push_info(&format!("Civil-OCS: interference check of {} ({}): {}{}.", set.networks.join(", "), set.date, summary(&set), name_the_buttons(if stale { "; OUT OF DATE: a network, the surface or the rules changed since (RD_CONFLICTS)" } else { "" })));
                Ok(())
            }
            ConfCmd::Clear => {
                let mut set = itf::load_conflicts(&p.dir).unwrap_or_default();
                host.push_undo(&undo_cmd("RD_CONFLICTS"));
                let n = erase_markers(host);
                set.shown = false;
                let (mut pv, mut sv) = (0, 0);
                if itf::conflicts_path(&p.dir).is_file() {
                    itf::save_conflicts(&p.dir, &set)?;
                    (_, pv, sv) = draw_set(host, &p, &set, None);
                }
                host.bump_geometry();
                host.set_dirty();
                host.push_info(&say_the_buttons(&format!("Civil-OCS: conflict markers erased ({}; {}, {} redrawn without them). RD_CONFLICTS checks again.", plural(n, "plan/3D entity"), plural(pv, "profile view"), plural(sv, "section view group"))));
                Ok(())
            }
        }
    });
}

// ── Dialog ──────────────────────────────────────────────────────────────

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

fn tx(id: &str, label: &str, default: String) -> DialogControl {
    DialogControl::Text { id: id.into(), label: label.into(), default }
}

fn info(text: String) -> DialogControl {
    DialogControl::InfoText { text, align_h: None }
}

pub(super) const ACTIONS: [&str; 3] = ["Run the check", "Edit the clearance rules", "Reset the clearance rules to the typical ones"];
const PAGES: [&str; 4] = ["Check", "Pairs with water", "Sewer pairs", "Cover"];

fn fmt(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// `RD_CONFLICTS`'s page dialog: page 1 the networks, surface and
/// alignment and what to do; pages 2–4 the clearance rules (OK on page 4
/// dispatches the RULES line).
pub(super) struct ConflictsDialog {
    pub(super) page: usize,
    surfaces: Vec<String>,
    alignments: Vec<String>,
    pub(super) nets: String,
    pub(super) surface: usize,
    pub(super) alignment: usize,
    pub(super) action: usize,
    pub(super) rules: Clearances,
    pub(super) error: Option<String>,
    pub(super) closed: bool,
}

impl ConflictsDialog {
    pub(super) fn new(p: &Project) -> Self {
        let surfaces: Vec<String> = p.surfaces().iter().map(|s| s.name.clone()).collect();
        let alignments: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let last = itf::load_conflicts(&p.dir).map(|s| s.options).unwrap_or_default();
        let pos = |list: &[String], n: &str| list.iter().position(|s| s.eq_ignore_ascii_case(n)).map_or(0, |i| i + 1);
        let surface = if last.surface.is_empty() { pipenet::default_surface(&p.surfaces()).map_or(0, |s| pos(&surfaces, &s)) } else { pos(&surfaces, &last.surface) };
        let alignment = pos(&alignments, &last.alignment);
        let nets = if last.networks.is_empty() { "*".to_owned() } else { last.networks.iter().map(|n| n.replace(' ', "_")).collect::<Vec<_>>().join(",") };
        let rules = itf::load_clearances(&p.dir).map(|r| r.0).unwrap_or_default();
        Self { page: 1, surfaces, alignments, nets, surface, alignment, action: 0, rules, error: None, closed: false }
    }

    fn pair_row(&self, a: NetKind, b: NetKind, above: bool) -> DialogControl {
        let r = self.rules.pair(a, b);
        let id = format!("{}_{}", a.word(), b.word()).to_lowercase();
        let mut controls = vec![
            info(format!("{}–{}:", a.word().to_lowercase(), b.word().to_lowercase())),
            tx(&format!("{id}_h"), "Horizontal m", fmt(r.horizontal)),
            tx(&format!("{id}_run"), "over runs of m", fmt(r.parallel_length)),
            tx(&format!("{id}_v"), "Vertical m", fmt(r.vertical)),
            tx(&format!("{id}_s"), "Structures m", fmt(r.structure)),
        ];
        if above {
            controls.push(DialogControl::Choice { id: format!("{id}_above"), label: "Water above".into(), options: vec!["no".into(), "yes".into()], default_index: usize::from(r.water_above) });
        }
        DialogControl::Row { controls, align_h: None, align_v: None }
    }

    pub(super) fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Conflict Check").width(820.0);
        d = d.with_control(info(format!("Page {} of {}: {}.", self.page, if self.action == 1 { PAGES.len() } else { 1 }, PAGES[self.page - 1])));
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        match self.page {
            1 => {
                let mut surfaces = vec!["None (no cover check)".to_owned()];
                surfaces.extend(self.surfaces.iter().cloned());
                let mut aligns = vec!["None (no stations, no view markers)".to_owned()];
                aligns.extend(self.alignments.iter().cloned());
                d.with_control(tx("nets", "Networks (a,b or * for all; spaces as _):", self.nets.clone()))
                    .with_control(DialogControl::Choice { id: "surf".into(), label: "Cover against surface:".into(), options: surfaces, default_index: self.surface })
                    .with_control(DialogControl::Choice { id: "align".into(), label: "Stations and views of alignment:".into(), options: aligns, default_index: self.alignment })
                    .with_control(DialogControl::Choice { id: "action".into(), label: "Then:".into(), options: ACTIONS.iter().map(|s| (*s).to_owned()).collect(), default_index: self.action })
                    // Hunt 4 (C): the note ended with the typed line to edit
                    // them; the list above does it.
                    .with_control(info(format!("Rules: {}. To change them, choose 'Edit the clearance rules' under Then.", self.rules.note.replace("; edit with RD_CONFLICTS RULES", ""))))
                    .submit_label(["Check", "Next", "Reset"][self.action.min(2)])
            }
            2 => d
                .with_control(info("Least clear distances, outside to outside (generic until replaced with the local standard).".into()))
                .with_control(self.pair_row(NetKind::Water, NetKind::Sanitary, true))
                .with_control(self.pair_row(NetKind::Water, NetKind::Storm, true))
                .with_control(self.pair_row(NetKind::Water, NetKind::Water, false))
                .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false })
                .submit_label("Next"),
            3 => d
                .with_control(self.pair_row(NetKind::Sanitary, NetKind::Storm, false))
                .with_control(self.pair_row(NetKind::Sanitary, NetKind::Sanitary, false))
                .with_control(self.pair_row(NetKind::Storm, NetKind::Storm, false))
                .with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false })
                .submit_label("Next"),
            _ => {
                let mut d = d.with_control(info("Cover: ground to the pipe's outside crown, on the surface chosen for the check.".into()));
                for k in NetKind::ALL {
                    let c = self.rules.cover_of(k);
                    let id = k.word().to_lowercase();
                    d = d.with_control(DialogControl::Row {
                        controls: vec![info(format!("{}:", k.label())), tx(&format!("{id}_min"), "Minimum m", fmt(c.min)), tx(&format!("{id}_max"), "Maximum m", fmt(c.max.min(99.0)))],
                        align_h: None,
                        align_v: None,
                    });
                }
                d.with_control(DialogControl::Checkbox { id: "back".into(), label: "Back to the page before instead".into(), default: false }).submit_label("Save rules")
            }
        }
    }

    /// The typed check line of page 1.
    pub(super) fn run_line(&self) -> String {
        let mut l = format!("RD_CONFLICTS NETS={}", if self.nets.trim().is_empty() { "*" } else { self.nets.trim() });
        if self.surface > 0 {
            l.push_str(&format!(" SURF={}", self.surfaces[self.surface - 1].replace(' ', "_")));
        }
        if self.alignment > 0 {
            l.push_str(&format!(" ALIGN={}", self.alignments[self.alignment - 1].replace(' ', "_")));
        }
        l
    }

    fn read_pair(&mut self, v: &Values, a: NetKind, b: NetKind, above: bool) -> Result<(), String> {
        let id = format!("{}_{}", a.word(), b.word()).to_lowercase();
        let mut edits = vec![("PAIR".to_owned(), format!("{},{}", a.word(), b.word()))];
        for (k, f) in [("H", "h"), ("RUN", "run"), ("V", "v"), ("STRUCT", "s")] {
            edits.push((k.to_owned(), d_text(v, &format!("{id}_{f}"))));
        }
        if above {
            edits.push(("ABOVE".into(), if d_choice(v, &format!("{id}_above"), 2, 0) == 1 { "yes" } else { "no" }.into()));
        }
        apply_rules(&mut self.rules, &edits).map(|_| ())
    }

    /// Take a page; `Some(line)` to dispatch.
    pub(super) fn take(&mut self, v: &Values) -> Result<Option<String>, String> {
        match self.page {
            1 => {
                self.nets = d_text(v, "nets");
                self.surface = d_choice(v, "surf", self.surfaces.len() + 1, self.surface);
                self.alignment = d_choice(v, "align", self.alignments.len() + 1, self.alignment);
                self.action = d_choice(v, "action", ACTIONS.len(), self.action);
                let line = self.run_line();
                let ConfCmd::Run(_) = parse(line.trim_start_matches("RD_CONFLICTS").trim())? else { unreachable!("a check line") };
                Ok(match self.action {
                    0 => Some(line),
                    1 => None,
                    _ => Some("RD_CONFLICTS RULES RESET".to_owned()),
                })
            }
            2 => {
                self.read_pair(v, NetKind::Water, NetKind::Sanitary, true)?;
                self.read_pair(v, NetKind::Water, NetKind::Storm, true)?;
                self.read_pair(v, NetKind::Water, NetKind::Water, false)?;
                Ok(None)
            }
            3 => {
                self.read_pair(v, NetKind::Sanitary, NetKind::Storm, false)?;
                self.read_pair(v, NetKind::Sanitary, NetKind::Sanitary, false)?;
                self.read_pair(v, NetKind::Storm, NetKind::Storm, false)?;
                Ok(None)
            }
            _ => {
                let mut edits = Vec::new();
                for k in NetKind::ALL {
                    let id = k.word().to_lowercase();
                    edits.push(("COVER".to_owned(), k.word().to_owned()));
                    edits.push(("MIN".to_owned(), d_text(v, &format!("{id}_min"))));
                    edits.push(("MAX".to_owned(), d_text(v, &format!("{id}_max"))));
                }
                apply_rules(&mut self.rules, &edits)?;
                Ok(Some(self.rules_line()))
            }
        }
    }

    /// The typed RULES line holding the whole table.
    pub(super) fn rules_line(&self) -> String {
        let mut l = "RD_CONFLICTS RULES".to_owned();
        for (a, b) in itf::PAIRS {
            let r = self.rules.pair(a, b);
            l.push_str(&format!(" PAIR={},{} H={} RUN={} V={} STRUCT={}", a.word(), b.word(), fmt(r.horizontal), fmt(r.parallel_length), fmt(r.vertical), fmt(r.structure)));
            if a.gravity() != b.gravity() {
                l.push_str(if r.water_above { " ABOVE=yes" } else { " ABOVE=no" });
            }
        }
        for k in NetKind::ALL {
            let c = self.rules.cover_of(k);
            l.push_str(&format!(" COVER={} MIN={} MAX={}", k.word(), fmt(c.min), fmt(c.max.min(99.0))));
        }
        l
    }
}

impl InteractiveCommand for ConflictsDialog {
    /// The button says what the chosen `Then` does (Check, Next to the
    /// rules' pages, Reset), in the open dialog.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || self.page != 1 || !super::dialog_rules::is_list_change(&event, &["action"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let v = super::dialog_rules::event_values(&event);
        self.nets = d_text(&v, "nets");
        self.surface = d_choice(&v, "surf", self.surfaces.len() + 1, self.surface);
        self.alignment = d_choice(&v, "align", self.alignments.len() + 1, self.alignment);
        self.action = d_choice(&v, "action", ACTIONS.len(), self.action);
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_CONFLICTS  {e}. Fix the values:"),
            None => "RD_CONFLICTS  Interference check:".into(),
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
        if self.page > 1 && matches!(values.get("back"), Some(DialogValue::Bool(true))) {
            self.page -= 1;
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
                self.page += 1;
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

#[cfg(test)]
#[path = "conflicts_tests.rs"]
mod tests;
