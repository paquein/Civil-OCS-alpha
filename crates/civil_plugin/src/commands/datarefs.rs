// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_DATAREF`: Civil 3D's data shortcuts. Another project's alignment,
//! profile or surface used here by reference (`references.json`, see
//! `civil_engine::datarefs`): read from its source by every command, never
//! edited here; SYNC takes a changed source and rebuilds what was built
//! from it; PROMOTE makes a local copy.

use super::*;
use civil_engine::datarefs::{DataRef, RefKind, RefStatus};
use civil_engine::update::{Kind, Summary};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

const KEYS: &str = "KIND, FROM, NAME, ALIGN, AS";
const USAGE: &str = "RD_DATAREF ADD KIND=alignment|profile|surface FROM=<project> NAME=<name> [ALIGN=<alignment>] [AS=<local name>], RD_DATAREF LIST, RD_DATAREF SYNC [NAME=<name>|ALL], RD_DATAREF REMOVE NAME=<name>, RD_DATAREF PROMOTE NAME=<name>";

fn take(opts: &mut Vec<(String, String)>, k: &str) -> Option<String> {
    opts.iter().position(|(o, _)| o == k).map(|i| opts.remove(i).1)
}

/// `↗ alignment Main ← project A (Main): current`.
fn list_line(core: &civil_engine::project::Project, r: &DataRef) -> String {
    let src = match (&r.kind, &r.align) {
        (RefKind::Profile, Some(a)) => format!("{} on {a}", r.name),
        _ => r.name.clone(),
    };
    format!("  ↗ {} ← project '{}' ({src}): {}", r.label(), core.ref_source_name(r), core.ref_status(r).text())
}

/// `RD_DATAREF …` (see [`USAGE`]). Bare, the Add dialog.
pub fn data_ref(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let core = p.core();
        let (args, quoted_from) = take_quoted_opt(args, "FROM");
        let (mut opts, _hex, rest) = split_args(&args);
        let verb = rest.split_whitespace().next().unwrap_or_default().to_ascii_uppercase();
        let tail: String = rest.split_whitespace().skip(1).collect::<Vec<_>>().join(" ");
        if verb.is_empty() && opts.is_empty() {
            let d = AddDialog::new(&p)?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let kind = take(&mut opts, "KIND").map(|k| RefKind::parse(&k)).transpose()?;
        let name = take(&mut opts, "NAME");
        let align = take(&mut opts, "ALIGN");
        let from = match (quoted_from, take(&mut opts, "FROM")) {
            (Some(_), Some(_)) => return Err("FROM= given twice".into()),
            (q, plain) => q.or(plain),
        };
        let as_ = take(&mut opts, "AS").map(|a| spaced_name(&a)).transpose()?;
        if let Some((k, _)) = opts.first() {
            return Err(format!("Unknown option '{k}' ({KEYS})"));
        }
        let named = |what: &str| -> Result<DataRef, String> {
            let n = name.clone().or_else(|| (!tail.is_empty()).then(|| tail.clone())).ok_or_else(|| format!("{what} needs NAME=<reference>"))?;
            core.find_reference(&n, kind, align.as_deref())
        };
        match verb.as_str() {
            "ADD" => {
                let kind = kind.ok_or("ADD needs KIND=alignment|profile|surface")?;
                let from = from.ok_or("ADD needs FROM=<project>")?;
                let name = name.ok_or("ADD needs NAME=<name in the source project>")?;
                let dir = core.resolve_source(&from)?;
                let added = core.add_reference(kind, &dir, &name, align.as_deref(), as_.as_deref())?;
                let main = added.last().expect("one reference added");
                let mut msg = format!(
                    "Civil-OCS: {} now reads {} '{}' of project '{}' by reference (read-only here; to make it local, type RD_DATAREF PROMOTE NAME=<name>).",
                    main.label(),
                    main.kind.as_str(),
                    main.name,
                    core.ref_source_name(main)
                );
                if added.len() > 1 {
                    msg.push_str(&format!(" Its alignment came with it: {}.", added[0].label()));
                }
                host.push_info(&say_the_buttons(&msg));
                Ok(())
            }
            "LIST" => {
                let refs = core.references();
                if refs.is_empty() {
                    host.push_info(&say_the_buttons("Civil-OCS: this project has no data references (RD_DATAREF makes one)."));
                    return Ok(());
                }
                host.push_info(&format!("Civil-OCS: {} data reference{}:", refs.len(), if refs.len() == 1 { "" } else { "s" }));
                for r in &refs {
                    host.push_output(&list_line(&core, r));
                }
                Ok(())
            }
            "SYNC" => {
                let all = tail.eq_ignore_ascii_case("ALL") || (name.is_none() && tail.is_empty());
                let list = if all { core.references() } else { vec![named("SYNC")?] };
                if list.is_empty() {
                    host.push_info("Civil-OCS: this project has no data references to sync.");
                    return Ok(());
                }
                sync(host, &p, &list, !all)
            }
            "REMOVE" => {
                let r = named("REMOVE")?;
                let removed = core.remove_reference(&r)?;
                let mut msg = format!("Civil-OCS: reference {} removed; project '{}' is not changed.", r.label(), core.ref_source_name(&r));
                if removed.len() > 1 {
                    msg.push_str(&format!(" The profile references on it went too: {}.", removed.iter().filter(|x| **x != r).map(DataRef::label).collect::<Vec<_>>().join(", ")));
                }
                let users = match r.kind {
                    RefKind::Alignment => core.alignment_dependents(&r.local).corridors,
                    RefKind::Profile => core.profile_dependents(r.on.as_deref().unwrap_or_default(), &r.local).corridors,
                    RefKind::Surface => core.surface_dependents(&r.local).corridors,
                };
                if !users.is_empty() {
                    msg.push_str(&format!(" Corridors built on it keep their last build and will not rebuild without it: {}.", users.join(", ")));
                }
                host.push_info(&msg);
                Ok(())
            }
            "PROMOTE" => {
                let r = named("PROMOTE")?;
                let file = core.promote_reference(&r)?;
                host.push_info(&format!(
                    "Civil-OCS: {} promoted: a local copy ({}) that no longer follows project '{}'.",
                    r.label(),
                    file.display(),
                    core.ref_source_name(&r)
                ));
                Ok(())
            }
            _ => Err(format!("Write {USAGE}")),
        }
    });
}

/// Sync `list`: store each source's state, then in one undo step redraw
/// what is drawn here of the changed ones and rebuild the corridors built
/// from them. `one`: a missing source is an error, not a line.
fn sync(host: &mut dyn HostApi, p: &Project, list: &[DataRef], one: bool) -> Result<(), String> {
    let core = p.core();
    let mut done = Vec::new();
    let mut broken = Vec::new();
    for r in list {
        match core.sync_reference(r) {
            Ok(s) => done.push(s),
            Err(e) if one => return Err(e),
            Err(e) => broken.push(e),
        }
    }
    let changed: Vec<_> = done.iter().filter(|s| s.changed).collect();
    let mut sum = Summary::default();
    let mut redrawn_views = 0;
    if !changed.is_empty() {
        host.begin_undo_group(&undo_cmd("RD_DATAREF"));
        let drawn = draw::drawn_alignments(host);
        let mut views: Vec<String> = Vec::new();
        // Each corridor built on a changed source, with the first source
        // that names it (the reason a waiting one is marked with).
        let mut corridors: Vec<(String, String)> = Vec::new();
        for s in &changed {
            let r = &s.reference;
            if r.kind == RefKind::Alignment && drawn.iter().any(|d| d.eq_ignore_ascii_case(&r.local)) {
                match p.alignment_stored(&r.local).and_then(|d| draw_alignment_with(host, Some(p), &d)) {
                    Ok(()) => sum.updated(Kind::Alignment, r.local.clone()),
                    Err(e) => sum.failed(Kind::Alignment, r.local.clone(), e),
                }
            }
            // A surface drawn here in plan is drawn again from the synced
            // source, as any surface redraw does (its tag replaced).
            if r.kind == RefKind::Surface && draw::count_tagged(host, &draw::SURFACE_LAYERS, &Tag::surface(&r.local)) > 0 {
                match p.surface_stored(&r.local) {
                    Ok(s) => {
                        super::surface::draw_surface(host, p, &s);
                        sum.updated(Kind::Surface, r.local.clone());
                    }
                    Err(e) => sum.failed(Kind::Surface, r.local.clone(), e),
                }
            }
            for a in &s.view_alignments {
                if !views.iter().any(|v| v.eq_ignore_ascii_case(a)) {
                    views.push(a.clone());
                }
            }
            for c in &s.corridors {
                if !corridors.iter().any(|(v, _)| v.eq_ignore_ascii_case(c)) {
                    corridors.push((c.clone(), format!("data reference {} was synced", r.label())));
                }
            }
        }
        redrawn_views = super::profile::redraw_drawn_views(host, p, &views);
        // Intersections and cul-de-sacs on a changed alignment (or on a
        // changed profile's alignment) rebuild first, as after a save: when
        // one of their corridors rebuilds after a save; the others wait,
        // listed. The corridors they wrote rebuild below, as ticked.
        let on: Vec<String> = changed
            .iter()
            .filter_map(|s| match s.reference.kind {
                RefKind::Alignment => Some(s.reference.local.clone()),
                RefKind::Profile => s.reference.on.clone(),
                _ => None,
            })
            .collect();
        if !on.is_empty() {
            for c in super::intersection::rebuild_stale_on_into(host, p, &|a| on.iter().any(|n| n.eq_ignore_ascii_case(a)), &mut sum) {
                if !corridors.iter().any(|(v, _)| v.eq_ignore_ascii_case(&c)) {
                    corridors.push((c, "an intersection on a synced data reference was rebuilt".into()));
                }
            }
        }
        // A corridor with "rebuild after save" off is not rebuilt: it is
        // marked out of date and listed, as after any save.
        let mut list = Vec::new();
        for c in p.corridors() {
            let Some((_, reason)) = corridors.iter().find(|(n, _)| n.eq_ignore_ascii_case(&c.name)) else { continue };
            if civil_engine::update::corridor_rebuilds(&p.dir, &c.name) {
                list.push(c);
            } else {
                let _ = civil_engine::corridor_state::mark_out_of_date(&p.dir, &c.name, reason);
                let why = if civil_engine::update::auto_rebuild_on(&p.dir) { "rebuild after save off" } else { "auto rebuild paused" };
                sum.out_of_date(Kind::Corridor, c.name.clone(), format!("{why}: {reason}; RD_REBUILD rebuilds it"));
            }
        }
        rebuild_corridors_into(host, p, &list, &mut sum);
        // F2.3: the OUT OF DATE cues of what waits, before the group closes
        // (after it the host records no edit, and Undo would leave them).
        crate::stale_cue::sync(host, p);
        host.end_undo_group();
        host.bump_geometry();
        host.set_dirty();
    }
    let words: Vec<String> = done.iter().map(|s| format!("{} ({})", s.reference.label(), if s.changed { "changed" } else { "no change" })).collect();
    let mut msg = format!("Civil-OCS: synced {}.", if words.is_empty() { "nothing".into() } else { words.join(", ") });
    if redrawn_views > 0 {
        msg.push_str(&format!(" {redrawn_views} profile view{} redrawn.", if redrawn_views == 1 { "" } else { "s" }));
    }
    if !broken.is_empty() {
        msg.push_str(&format!(" Broken: {}.", broken.join("; ")));
    }
    host.push_info(&msg);
    if changed.is_empty() {
        // No group was opened: a cue left to fix opens its own step.
        super::rebuild::push_summary_undo(host, &sum, Some("RD_DATAREF"));
    } else {
        super::rebuild::push_summary_line(host, &sum);
    }
    Ok(())
}

/// The out-of-date and broken references, as one note for a project open
/// (`None` when every reference is current).
pub(crate) fn stale_note(p: &Project) -> Option<String> {
    let core = p.core();
    let mut stale = Vec::new();
    for r in core.references() {
        match core.ref_status(&r) {
            RefStatus::Current => {}
            RefStatus::OutOfDate => stale.push(format!("{} out of date", r.label())),
            RefStatus::Missing(_) => stale.push(format!("{} broken", r.label())),
        }
    }
    (!stale.is_empty()).then(|| format!("Civil-OCS: data references: {} (RD_DATAREF LIST, RD_DATAREF SYNC).", stale.join(", ")))
}

/// The objects a source project offers for `kind`: (label, NAME=, ALIGN=).
fn offers(src: &civil_engine::project::Project, kind: RefKind) -> Vec<(String, String, Option<String>)> {
    match kind {
        RefKind::Alignment => src.local_alignments().into_iter().filter_map(|a| a.name).map(|n| (n.clone(), n, None)).collect(),
        RefKind::Surface => src.local_surfaces().into_iter().map(|s| (s.name.clone(), s.name, None)).collect(),
        RefKind::Profile => src
            .local_alignments()
            .into_iter()
            .filter_map(|a| a.name)
            .flat_map(|a| src.local_profiles(&a).into_iter().map(move |q| (format!("{a} / {}", q.name), q.name, Some(a.clone()))))
            .collect(),
    }
}

fn choice(values: &std::collections::HashMap<String, DialogValue>, id: &str) -> Option<usize> {
    match values.get(id) {
        Some(DialogValue::Choice { index, .. }) => Some(*index),
        _ => None,
    }
}

/// The bare `RD_DATAREF` dialog (Civil 3D's Create Reference): first the
/// source project and the kind, then the object from that project and its
/// name here. OK dispatches `RD_DATAREF ADD …`.
pub(super) struct AddDialog {
    root: std::path::PathBuf,
    projects: Vec<String>,
    /// The project and kind chosen on the first page.
    picked: Option<(usize, RefKind)>,
    error: Option<String>,
    closed: bool,
}

impl AddDialog {
    fn new(p: &Project) -> Result<Self, String> {
        let root = p.core().projects_root();
        let projects: Vec<String> = Project::list(&root).into_iter().filter(|n| root.join(n) != p.dir).collect();
        if projects.is_empty() {
            return Err(format!("No other project in {} to reference from.", root.display()));
        }
        Ok(Self { root, projects, picked: None, error: None, closed: false })
    }

    fn source(&self, i: usize) -> civil_engine::project::Project {
        let n = &self.projects[i];
        civil_engine::project::Project::new(n.clone(), self.root.join(n))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Data Reference").width(520.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not added: {e}"), align_h: None });
        }
        match self.picked {
            None => d
                .with_control(DialogControl::InfoText {
                    text: "Use another project's alignment, profile or surface here by reference: it is read from that project, cannot be edited here, and SYNC follows its changes.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::Choice { id: "project".into(), label: "Source project:".into(), options: self.projects.clone(), default_index: 0 })
                .with_control(DialogControl::Choice {
                    id: "kind".into(),
                    label: "Kind:".into(),
                    options: RefKind::ALL.iter().map(|k| k.title().to_string()).collect(),
                    default_index: 0,
                })
                .submit_label("Next"),
            Some((pi, kind)) => {
                let list = offers(&self.source(pi), kind);
                d.with_control(DialogControl::InfoText { text: format!("{} of project '{}':", kind.title(), self.projects[pi]), align_h: None })
                    .with_control(DialogControl::Choice { id: "object".into(), label: format!("{}:", kind.title()), options: list.into_iter().map(|o| o.0).collect(), default_index: 0 })
                    .with_control(DialogControl::Text { id: "as".into(), label: "Name here (blank: the same):".into(), default: String::new() })
                    .submit_label("Add")
            }
        }
    }
}

impl InteractiveCommand for AddDialog {
    fn prompt(&self) -> String {
        "RD_DATAREF  Add a data reference:".into()
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        self.error = None;
        match self.picked {
            None => {
                let pi = choice(&values, "project").unwrap_or(0).min(self.projects.len() - 1);
                let kind = RefKind::ALL[choice(&values, "kind").unwrap_or(0).min(2)];
                if offers(&self.source(pi), kind).is_empty() {
                    self.error = Some(format!("project '{}' has no {}s of its own", self.projects[pi], kind.as_str()));
                } else {
                    self.picked = Some((pi, kind));
                }
                CommandStep::NeedPoint
            }
            Some((pi, kind)) => {
                let list = offers(&self.source(pi), kind);
                let Some((_, name, align)) = list.get(choice(&values, "object").unwrap_or(0)).cloned() else {
                    // The object went while the dialog was open.
                    self.error = Some(format!("project '{}' has no {}s of its own any more", self.projects[pi], kind.as_str()));
                    self.picked = None;
                    return CommandStep::NeedPoint;
                };
                let u = |s: &str| s.replace(' ', "_");
                let mut line = format!("RD_DATAREF ADD KIND={} FROM={} NAME={}", kind.as_str(), u(&self.projects[pi]), u(&name));
                if let Some(a) = align {
                    line.push_str(&format!(" ALIGN={}", u(&a)));
                }
                if let Some(DialogValue::Text(t)) = values.get("as") {
                    if !t.trim().is_empty() {
                        line.push_str(&format!(" AS={}", u(t.trim())));
                    }
                }
                self.closed = true;
                CommandStep::Dispatch(line)
            }
        }
    }
}

#[cfg(test)]
#[path = "datarefs_tests.rs"]
mod tests;
