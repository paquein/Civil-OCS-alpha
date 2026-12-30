// SPDX-License-Identifier: GPL-3.0-or-later
//! Watch a project's version history and redraw what an outside save changed.
//!
//! The alignment editor is a separate program: it saves to the project folder
//! and records each save in `<project>/history` (see `civil_engine::history`).
//! OCS does not tell a plugin about another program's file write, so while a
//! drawing with a project is bound, the `civil-panels` worker polls the
//! history folder. A save entry it has not seen yet redraws the alignments its
//! manifest names that are drawn in that drawing, and, when it wrote a
//! profile, those alignments' profile views drawn in the drawing, through the
//! tab's request sender and inside one undo group. An alignment the entry
//! lists as deleted (the editor window's Delete) has its tagged entities and
//! geometry tables erased in the same group. A save a plugin command
//! made is marked `drawn` in its manifest, since that command already redrew
//! the drawing: a poll only marks such an entry seen, and a redraw cannot
//! trigger another one.
//!
//! The first poll after a project is bound is a baseline: the entries already
//! there are old saves, not new ones. A `.staging-` folder is a save still
//! being written and is not an entry; an entry's manifest is complete when its
//! folder gets its final name, but the save writes the project files after
//! that. The engine marks the entry done when those writes are over (or
//! failed), and only a marked entry is new: an unmarked one is still being
//! written and is checked again on a later poll.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use civil_engine::history::{self, SaveManifest};
use ocs_plugin_api::host::codec::types::Color;
use ocs_plugin_api::host::{EntityPage, EntityType, Handle, LayerConfig, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::commands::{alignment_drawing_with_space, AlignmentDrawing};
use crate::draw::{self, Tag};
use crate::project::Project;

/// What a poll found: the alignments to redraw, in manifest order, without
/// repeated spellings, the ones whose profiles the saves wrote (their drawn
/// profile views are redrawn too), and the alignments the saves deleted.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Redraw {
    pub(crate) alignments: Vec<String>,
    pub(crate) profiles: Vec<String>,
    /// Alignments whose files moved to `align/deleted/`: their entities and
    /// geometry tables are erased.
    pub(crate) deleted: Vec<String>,
    /// Alignments the saves renamed, `[old, new]` in save order (the
    /// editor window's Rename, and a Restore of one): their drawing moves to
    /// the new name.
    pub(crate) renamed: Vec<[String; 2]>,
    /// Surfaces whose drawing changed: one gone from the project has its
    /// entities erased, one a Restore wrote back is drawn again.
    pub(crate) surfaces: Vec<String>,
    /// Corridors whose drawing changed (see `surfaces`).
    pub(crate) corridors: Vec<String>,
    /// Pipe networks the saves wrote (the Utilities window, U4): their
    /// plan and 3D drawing and the section views are redrawn and the saved
    /// conflict check run again ([`crate::utility_watch`]).
    pub(crate) networks: Vec<String>,
    /// The newest new save's label, for the message.
    pub(crate) label: String,
}

/// The watcher's memory: which history entries it has already seen.
#[derive(Debug)]
pub(crate) struct Watch {
    seen: BTreeSet<String>,
    /// The next poll takes the entries it finds as its baseline instead of
    /// reporting them: a project just bound has old saves, not new ones.
    baseline: bool,
    /// A corridor scan is due: the project was just bound, or a save
    /// finished since the last scan (see [`crate::corridor_watch`]).
    scan: bool,
    /// The entries the last poll took as seen, so a redraw decided from it
    /// that cannot run (the binding changed first) can give them back.
    taken: Vec<String>,
    /// New outside saves that wrote the points or the description keys,
    /// oldest first, until [`Watch::take_points`]: their points are redrawn
    /// ([`crate::point_watch`]).
    points: Vec<String>,
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

impl Watch {
    /// A watcher for a project just bound: its first poll only takes the
    /// baseline.
    pub(crate) fn new() -> Self {
        Self { seen: BTreeSet::new(), baseline: true, scan: false, taken: Vec::new(), points: Vec::new() }
    }

    /// A watcher bound to `project` now: the saves already there are the
    /// baseline, taken at once. Binding happens at the start of the dispatch
    /// that binds the project, and that dispatch's command may write a save
    /// (a delete or a restore writes its history entry and relies on this
    /// watcher to redraw). A baseline taken at the first poll would swallow
    /// that save instead of drawing it.
    pub(crate) fn bound(project: &Path) -> Self {
        let p = civil_engine::project::Project::new("", project);
        let seen = history::saves(&p).iter().map(|s| s.id.clone()).collect();
        // Binding also asks for a corridor scan: the project may have been
        // saved while OCS was closed (see `poll`'s baseline).
        Self { seen, baseline: false, scan: true, taken: Vec::new(), points: Vec::new() }
    }

    /// The redraw a poll of `project`'s history calls for, if any. `None`
    /// when no project is bound, no save has finished since the last poll,
    /// every new save is one a command drew itself, or this is the baseline.
    pub(crate) fn poll(&mut self, project: Option<&Path>) -> Option<Redraw> {
        let dir = project?;
        self.taken.clear();
        let p = civil_engine::project::Project::new("", dir);
        // Newest first, and without the `.staging-` folders of saves still
        // being written.
        // Only the directory names: a poll runs every 250 ms and must not
        // parse every manifest of a long history each time.
        let ids = history::save_ids(&p);
        if self.baseline {
            self.seen = ids.into_iter().collect();
            self.baseline = false;
            // A mark left by a save made while OCS was closed is picked up
            // now.
            self.scan = true;
            return None;
        }
        // Oldest first, so a run of saves ends at the newest state. An entry
        // whose save is still writing its project files is not new yet: it is
        // left unseen and checked again on a later poll.
        let mut new: Vec<&SaveManifest> = Vec::new();
        let mut loaded: Vec<SaveManifest> = Vec::new();
        for id in &ids {
            if self.seen.contains(id) || !history::finished(&p, id) {
                continue;
            }
            let Some(save) = history::load_one(&p, id) else { continue };
            loaded.push(save);
        }
        for save in &loaded {
            self.seen.insert(save.id.clone());
            self.taken.push(save.id.clone());
            // Any finished save, drawn or not, may have marked corridors.
            self.scan = true;
            // A save a plugin command made is already drawn: only mark it
            // seen, or the watcher would draw it again in a second undo group.
            if save.drawn {
                continue;
            }
            // A restore of the points from outside a command (an editor
            // window's Restore): the points are redrawn too.
            if crate::point_watch::wanted(save) {
                self.points.push(save.id.clone());
            }
            new.push(save);
        }
        if new.is_empty() {
            return None;
        }
        // B10b: the one alignment the newest outside save (an editor
        // window's Save) acted on is the working alignment from here on.
        if let Some(one) = new.last().and_then(|s| working_of(s)) {
            crate::project::set_working_in(dir, one);
        }
        let alignments = unique_names(new.iter().flat_map(|s| s.alignments.iter().cloned()));
        let profiles = unique_names(new.iter().flat_map(|s| saved_profiles(s).chain(s.view_alignments.iter().cloned())));
        // What the engine rebuilt with them: curb returns and bulbs, and the
        // secondary roads' tied profiles.
        let (more, tied) = followers(&p, &alignments);
        let alignments = unique_names(alignments.into_iter().chain(more));
        let profiles = unique_names(profiles.into_iter().chain(tied));
        let deleted = unique_names(new.iter().flat_map(|s| s.deleted.iter().cloned()));
        let surfaces = unique_names(new.iter().flat_map(|s| s.surfaces.iter().cloned()));
        let corridors = unique_names(new.iter().flat_map(|s| s.corridors.iter().cloned()));
        let networks = unique_names(new.iter().flat_map(|s| s.networks.iter().cloned()));
        let renamed: Vec<[String; 2]> = new.iter().flat_map(|s| s.renamed.iter().cloned()).collect();
        // A renamed alignment's views name the alignment: redraw them.
        let mut profiles = profiles;
        for [_, to] in &renamed {
            if !profiles.iter().any(|q| q.eq_ignore_ascii_case(to)) {
                profiles.push(to.clone());
            }
        }
        let label = new.last().map(|s| s.label.clone()).unwrap_or_default();
        Some(Redraw { alignments, profiles, deleted, renamed, surfaces, corridors, networks, label })
    }
}

impl Watch {
    /// Give back what the last poll took: the redraw it called for did not
    /// run, so the next poll reports those saves (and the scan) again.
    pub(crate) fn retract(&mut self) {
        for id in self.taken.drain(..) {
            self.seen.remove(&id);
        }
        // Found again with the saves given back.
        self.points.clear();
        self.scan = true;
    }

    /// The new outside saves that wrote the points or the description
    /// keys since the last call, oldest first; clears them.
    pub(crate) fn take_points(&mut self) -> Vec<String> {
        std::mem::take(&mut self.points)
    }

    /// Whether a corridor scan is due since the last call; clears it.
    pub(crate) fn take_scan(&mut self) -> bool {
        std::mem::take(&mut self.scan)
    }
}

/// The alignment `save` acted on, when it is one: a save of several (a
/// batch, a restore) or a delete names no working alignment.
fn working_of(save: &SaveManifest) -> Option<&str> {
    match save.alignments.as_slice() {
        [one] if !save.deleted.iter().any(|d| d.eq_ignore_ascii_case(one)) => Some(one),
        _ => None,
    }
}

/// The alignments whose profiles `save` wrote: a profile file lies under
/// `profile/<the alignment's file stem>/`, and the manifest lists every
/// alignment the save touched.
fn saved_profiles(save: &SaveManifest) -> impl Iterator<Item = String> + '_ {
    save.files.iter().filter_map(|f| {
        let stem = f.path.strip_prefix("profile/")?.split('/').next()?;
        save.alignments.iter().find(|a| civil_engine::names::file_stem(a).eq_ignore_ascii_case(stem)).cloned()
    })
}

/// The alignments an intersection or cul-de-sac rebuilt when a save
/// touched `saved` (the engine rebuilds them with the save): their curb
/// returns and bulbs; and the secondary roads whose tied profile changed
/// with them (their profile views redraw).
fn followers(p: &civil_engine::project::Project, saved: &[String]) -> (Vec<String>, Vec<String>) {
    let is = |n: &str| saved.iter().any(|s| s.eq_ignore_ascii_case(n));
    let (mut alignments, mut profiles) = (Vec::new(), Vec::new());
    if !p.dir.join("intersections").is_dir() && !p.dir.join("culdesacs").is_dir() {
        return (alignments, profiles);
    }
    for x in p.intersections().into_iter().filter(|x| is(&x.primary) || is(&x.secondary)) {
        alignments.extend(x.returns.into_iter().map(|r| r.alignment));
        if x.tie_profile.is_some() {
            profiles.push(x.secondary);
        }
    }
    for x in p.culdesacs().into_iter().filter(|x| is(&x.alignment)) {
        alignments.push(x.loop_alignment);
    }
    (alignments, profiles)
}

/// `names` without repeated spellings, ignoring case.
fn unique_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if !out.iter().any(|q| q.eq_ignore_ascii_case(&name)) {
            out.push(name);
        }
    }
    out
}

/// Layers the redraw writes on, with the colours [`draw::ensure_layers`]
/// gives them. `C-ANNO-TABL` holds the alignment's geometry tables.
const LAYERS: [(&str, i16); 5] = [
    (draw::LAYER_ALIGN, 1),
    (draw::LAYER_ALIGN_LBL, 7),
    (draw::LAYER_ALIGN_PI, 8),
    (draw::LAYER_ALIGN_CHECK, 1),
    (crate::sview::LAYER_TABLE, 7),
];

/// The layers a profile view's redraw writes on, with the colours
/// [`draw::ensure_layers`] gives them.
const PROFILE_LAYERS: [(&str, i16); 29] = [
    (crate::pview::LAYER_PROF_GRID, 8),
    (crate::pview::LAYER_PROF_TEXT, 7),
    (crate::pview::LAYER_PROF_EG, 1),
    (crate::pview::LAYER_PROF_FG, 3),
    (crate::pview::LAYER_PROF_CHECK, 1),
    (crate::pview::LAYER_PROF_HATCH, 8),
    (crate::pview::LAYER_PROF_PROJ, 5),
    (crate::plabel::LAYER_PROF_LBL, 7),
    (crate::plabel::LAYER_PROF_BAND, 7),
    (crate::pissue::LAYER_PROF_ISSUE, crate::pissue::ISSUE_COLOR),
    (crate::pissue::LAYER_PROF_ISSUE_TXT, crate::pissue::ISSUE_COLOR),
    (crate::rivdraw::LAYER_HYDR_WS, 5),
    (crate::rivdraw::LAYER_HYDR_EGL, 3),
    (crate::rivdraw::LAYER_HYDR_CRIT, 1),
    (crate::pipedraw::LAYER_PIPE_VIEW, 4),
    (crate::pipedraw::LAYER_PIPE_HGL, 5),
    (crate::pipedraw::LAYER_PIPE_EGL, 3),
    crate::pipedraw::LAYER_COLORS[0],
    crate::pipedraw::LAYER_COLORS[1],
    crate::pipedraw::LAYER_COLORS[2],
    crate::pipedraw::LAYER_COLORS[3],
    crate::pipedraw::LAYER_COLORS[5],
    crate::pipedraw::LAYER_COLORS[6],
    crate::pipedraw::LAYER_COLORS[7],
    crate::pipedraw::LAYER_COLORS[8],
    crate::pipedraw::LAYER_COLORS[10],
    crate::pipedraw::LAYER_COLORS[11],
    crate::pipedraw::LAYER_COLORS[12],
    crate::pipedraw::LAYER_COLORS[13],
];

/// The tagged entities in the drawing, by the tag they carry: alignment
/// entities by lowercased alignment name, geometry tables by lowercased
/// table-tag name, profile views by lowercased view name (a view's own
/// entities and its profile lines, keyed by the view that drew them; only
/// read when a save wrote a profile).
#[derive(Default)]
struct Tagged {
    align: HashMap<String, Vec<Handle>>,
    tables: HashMap<String, Vec<Handle>>,
    views: HashMap<String, Vec<Handle>>,
    /// Sample lines and section views (tagged "alignment/group"), read only
    /// when a rename needs them.
    sections: Vec<(Handle, Tag)>,
}

/// A drawn profile view to redraw: its name, its old entities and the new
/// ones.
struct ViewJob {
    name: String,
    old: Vec<Handle>,
    drawing: crate::commands::ViewDrawing,
}

/// Redraw the alignments `what` names that are drawn in the drawing, and the
/// drawn profile views of the ones whose profiles changed. Runs on the panels
/// worker, so every host call is a blocking request through `sender`, which
/// is bound to the drawing's tab.
///
/// The manifest also names offsets rebuilt by the save and alignments whose
/// profiles changed; only the ones with entities in this drawing are redrawn,
/// so an edit never adds an undrawn alignment to it, and a profile view stays
/// undrawn unless its entities are there too. An alignment the save deleted
/// and that is gone from the project has its tagged entities and geometry
/// tables erased. Returns how many objects (alignments and profile views)
/// were redrawn or erased; per-object warnings go to the command line.
pub(crate) fn redraw(sender: &Arc<dyn PluginRequestSender>, project: &Project, what: &Redraw) -> Result<usize, String> {
    let views_wanted = !what.profiles.is_empty();
    let tagged = tagged_entities(sender.as_ref(), views_wanted, !what.renamed.is_empty())?;
    // The alignments to redraw, drawn together below in one label space.
    let mut job_data: Vec<(String, Vec<Handle>, civil_engine::alignment::data::AlignmentData)> = Vec::new();
    let mut view_jobs: Vec<ViewJob> = Vec::new();
    let mut erase: Vec<(String, Vec<Handle>)> = Vec::new();
    let mut erasing: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for name in &what.deleted {
        // Still in the project (a delete that failed half-way): its entities
        // stay, and a later save redraws it.
        if project.alignment_stored(name).is_ok() {
            continue;
        }
        let old = deleted_entities(&tagged, name);
        if !old.is_empty() {
            erasing.push(name.clone());
            erase.push((name.clone(), old));
        }
    }
    // A rename moves the drawing: the old name's entities and tables are
    // replaced by the new name's drawing, and its sample lines and section
    // views take the new name in their tags. An alignment that isn't drawn
    // here, or whose rename did not happen, is left alone.
    let mut renames: Vec<[String; 2]> = Vec::new();
    for [from, to] in &what.renamed {
        let Ok(data) = project.alignment_stored(to) else { continue };
        let stored = data.name.clone().unwrap_or_else(|| to.clone());
        if !from.eq_ignore_ascii_case(to) && project.alignment_stored(from).is_ok() {
            continue;
        }
        renames.push([from.clone(), stored.clone()]);
        let old = if from.eq_ignore_ascii_case(to) {
            tagged.align.get(&from.to_lowercase()).cloned().unwrap_or_default()
        } else {
            deleted_entities(&tagged, from)
        };
        if !tagged.align.contains_key(&from.to_lowercase()) {
            continue;
        }
        job_data.push((stored, old, data));
    }
    let retags = retag_sections(&renames, &tagged.sections);
    for name in &what.alignments {
        // A renamed alignment is redrawn above, under its new name.
        if what.renamed.iter().any(|[a, b]| a.eq_ignore_ascii_case(name) || b.eq_ignore_ascii_case(name)) {
            continue;
        }
        // A delete's manifest lists the deleted alignment here too, as every
        // alignment the save touched; it is erased above, and looking it up
        // would only warn that the project no longer has it.
        if erasing.iter().any(|d| d.eq_ignore_ascii_case(name)) {
            continue;
        }
        // Not in the drawing: the save rebuilt it or touched its profiles,
        // but nothing here shows it.
        let Some(old) = tagged.align.get(&name.to_lowercase()) else { continue };
        let data = match project.alignment_stored(name) {
            Ok(d) => d,
            Err(e) => {
                warnings.push(format!("  {name}: {e}"));
                continue;
            }
        };
        let stored = data.name.clone().unwrap_or_else(|| name.clone());
        job_data.push((stored, old.clone(), data));
    }
    // Build the redraws in one label space, parents first, so the labels of
    // the alignments drawn here thin against each other and a parent's win
    // over its offsets'. The labels of the alignments not being redrawn are
    // seeded first: what stays in the drawing wins where it clashes.
    let mut jobs: Vec<(String, Vec<Handle>, AlignmentDrawing)> = Vec::new();
    if !job_data.is_empty() {
        // Only the alignments this redraw replaces or removes are left out:
        // a delete that failed half-way keeps its drawing, which wins. A
        // rename's old name is left out too: its old drawing is replaced by
        // the new name's.
        let mut exclude: Vec<String> = job_data.iter().map(|(n, _, _)| n.clone()).collect();
        exclude.extend(erasing.iter().cloned());
        exclude.extend(renames.iter().map(|[from, _]| from.clone()));
        let mut labels = match plan_label_seed_from(sender.as_ref(), &exclude) {
            Ok(space) => space,
            Err(e) => {
                warnings.push(format!("  {e}"));
                draw::LabelSpace::default()
            }
        };
        // Every alignment this redraw replaces adds its ticks and PI tangent
        // lines up front, so each label stands clear of the other
        // alignments' linework and not only of its own (#2469).
        crate::commands::add_plan_linework(Some(project), job_data.iter().map(|(_, _, data)| data), &mut labels);
        let items: Vec<(String, Option<String>)> = job_data
            .iter()
            .map(|(name, _, data)| (name.clone(), data.offset_of.as_ref().map(|l| l.parent.clone())))
            .collect();
        for i in draw::roots_first(&items) {
            let (stored, old, data) = job_data[i].clone();
            match alignment_drawing_with_space(Some(project), &data, &mut labels) {
                Ok(d) => {
                    // Its warnings (a label that isn't beside the alignment,
                    // a design check) go to the command line like a
                    // redraw's do.
                    for w in &d.warnings {
                        warnings.push(format!("  {stored}: {w}"));
                    }
                    jobs.push((stored, old, d));
                }
                Err(e) => warnings.push(format!("  {e}")),
            }
        }
    }
    if views_wanted {
        for v in project.profile_views() {
            if !what.profiles.iter().any(|a| v.alignment.eq_ignore_ascii_case(a)) {
                continue;
            }
            // Not in the drawing: the save changed the view's data, but
            // nothing here shows the view.
            let Some(old) = tagged.views.get(&v.name.to_lowercase()) else { continue };
            match view_entities(sender.as_ref(), project, &v) {
                Ok(drawing) => view_jobs.push(ViewJob { name: v.name.clone(), old: old.clone(), drawing }),
                Err(e) => warnings.push(format!("  profile view '{}': {e}", v.name)),
            }
        }
    }
    // Surfaces and corridors a save deleted (gone from the project) are
    // erased; ones a Restore wrote back are drawn again.
    let mut surface_jobs: Vec<(String, Vec<Handle>, civil_engine::surface::SurfaceData)> = Vec::new();
    if !what.surfaces.is_empty() {
        let drawn = crate::corridor_watch::tagged(sender.as_ref(), &draw::SURFACE_LAYERS, "SURF")?;
        for name in &what.surfaces {
            let old = drawn.get(&name.to_lowercase()).cloned().unwrap_or_default();
            match project.surface_stored(name) {
                Ok(s) => surface_jobs.push((s.name.clone(), old, s)),
                // A file that is there but cannot be read is not a deleted
                // surface: its drawing stays.
                Err(_) if project.core().surface_path(name).is_file() => warnings.push(format!("  surface '{name}': its file cannot be read, so its drawing was left as it is")),
                Err(_) if !old.is_empty() => erase.push((name.clone(), old)),
                Err(_) => {}
            }
        }
    }
    let mut corridor_jobs: Vec<(String, Vec<Handle>, crate::commands::Rebuilt, crate::corrstyle::Drawing)> = Vec::new();
    if !what.corridors.is_empty() {
        let corridor_layers = crate::corrstyle::project_layers(project);
        let corridor_layers: Vec<&str> = corridor_layers.iter().map(String::as_str).collect();
        let drawn = crate::corridor_watch::tagged(sender.as_ref(), &corridor_layers, "CORR")?;
        // Ditch marks are the user's drawing, not the corridor's: a rebuild
        // leaves them, but a corridor the project no longer has takes its
        // marks with it.
        let ditch = crate::corridor_watch::tagged(sender.as_ref(), &[draw::LAYER_DITCH], "DITCH")?;
        for name in &what.corridors {
            let old = drawn.get(&name.to_lowercase()).cloned().unwrap_or_default();
            match project.core().corridor_stored(name) {
                Ok(c) => match crate::commands::rebuild_corridor(project, &c) {
                    Ok(r) => {
                        // Built from the project as it is now: its RME capture too.
                        r.save_rme(project);
                        let drawing = crate::corrstyle::corridor_drawing(&r.sections, &crate::corrstyle::DrawStyle::of(project, &c));
                        corridor_jobs.push((c.name.clone(), old, r, drawing));
                    }
                    Err(e) => warnings.push(format!("  corridor '{}': not drawn: {e}", c.name)),
                },
                // Damaged, not deleted: keep the drawing and the ditch marks.
                Err(_) if project.core().corridor_path(name).is_file() => {
                    warnings.push(format!("  corridor '{name}': its file cannot be read, so its drawing was left as it is"));
                }
                Err(_) => {
                    let mut gone = old;
                    gone.extend(ditch.get(&name.to_lowercase()).cloned().unwrap_or_default());
                    if !gone.is_empty() {
                        erase.push((name.clone(), gone));
                    }
                }
            }
        }
    }
    if jobs.is_empty() && view_jobs.is_empty() && erase.is_empty() && retags.is_empty() && surface_jobs.is_empty() && corridor_jobs.is_empty() {
        for warning in warnings {
            push_output(sender.as_ref(), &warning);
        }
        return Ok(0);
    }

    add_layers(sender.as_ref(), &LAYERS)?;
    if !view_jobs.is_empty() {
        add_layers(sender.as_ref(), &PROFILE_LAYERS)?;
    }
    if !surface_jobs.is_empty() {
        add_layers_named(sender.as_ref(), &draw::SURFACE_LAYERS)?;
    }
    if !corridor_jobs.is_empty() {
        add_layers_named(sender.as_ref(), &crate::sview::CORRIDOR_LAYERS)?;
    }
    // The redraw writes texts with the Civil style; a drawing last drawn by
    // an older plugin may not have it yet. Creating one that exists is
    // refused, and that refusal is the "already made" answer.
    let _ = request(sender.as_ref(), PluginRequest::TableOperation { operation: draw::text_style_operation() });

    request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: redraw from version history".into() })?;
    let mut redrawn = 0;
    let mut views_redrawn = 0;
    let mut surfaces_redrawn = 0;
    let mut corridors_redrawn = 0;
    let mut erased = 0;
    let mut error = None;
    let mut lines = Vec::new();
    // Deletes first, so a save that re-created an alignment in the same poll
    // leaves the re-created one in the drawing.
    for (name, old) in erase {
        match remove_entities(sender, &old) {
            Ok(()) => {
                erased += 1;
                lines.push(format!("  {name}: removed from the drawing (deleted from the project)"));
            }
            Err(e) => {
                error = Some(e);
                break;
            }
        }
    }
    if error.is_none() {
        for (handle, tag) in retags {
            if let Err(e) = request(sender.as_ref(), PluginRequest::WriteRecord { handle, record: tag.record() }) {
                error = Some(e);
                break;
            }
        }
    }
    if error.is_none() {
        for (name, old, drawing) in jobs {
            match redraw_one(sender, &name, &old, drawing, &tagged) {
                Ok(n) => {
                    redrawn += 1;
                    lines.push(format!("  {name}: {n_entities} (redrawn from version history)", n_entities = civil_engine::format::plural(n, "entity")));
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    if error.is_none() {
        for job in view_jobs {
            let name = job.name.clone();
            match redraw_view(sender, job) {
                Ok(n) => {
                    views_redrawn += 1;
                    lines.push(format!("  profile view '{name}': {n_entities} (redrawn from version history)", n_entities = civil_engine::format::plural(n, "entity")));
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    if error.is_none() {
        for (name, old, s) in surface_jobs {
            let drawn = remove_entities(sender, &old).and_then(|()| {
                let (entities, out) = crate::commands::surface_drawing(project, &s);
                warnings.extend(out);
                add_tagged(sender.as_ref(), entities, &Tag::surface(&name)).map(|_| ())
            });
            match drawn {
                Ok(()) => {
                    surfaces_redrawn += 1;
                    lines.push(format!("  surface '{name}': redrawn from version history"));
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    if error.is_none() {
        // The fixed corridor layers were added with the others above.
        let mut sent = crate::corrstyle::Sent::with_fixed_layers();
        for (name, old, r, drawing) in corridor_jobs {
            warnings.extend(r.lines.iter().cloned());
            crate::corrstyle::ensure_sent(sender.as_ref(), &drawing, &mut sent);
            let drawn = remove_entities(sender, &old).and_then(|()| add_tagged(sender.as_ref(), drawing.entities, &Tag::corridor(&name)).map(|_| ()));
            match drawn {
                Ok(()) => {
                    corridors_redrawn += 1;
                    lines.push(format!("  corridor '{name}': redrawn from version history"));
                }
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
    }
    // Close the group even after a failure: the writes before it stay one
    // undo step, and the drawing is marked changed.
    let _ = request(sender.as_ref(), PluginRequest::EndUndoGroup);
    let _ = request(sender.as_ref(), PluginRequest::BumpGeometry);
    let _ = request(sender.as_ref(), PluginRequest::SetDirty);
    for line in lines {
        push_output(sender.as_ref(), &line);
    }
    for warning in warnings {
        push_output(sender.as_ref(), &warning);
    }
    if let Some(e) = error {
        return Err(e);
    }
    let label = if what.label.is_empty() { "outside save" } else { &what.label };
    let mut parts: Vec<String> = Vec::new();
    if redrawn > 0 {
        parts.push(counted(redrawn, "alignment"));
    }
    if views_redrawn > 0 {
        parts.push(counted(views_redrawn, "profile view"));
    }
    if surfaces_redrawn > 0 {
        parts.push(counted(surfaces_redrawn, "surface"));
    }
    if corridors_redrawn > 0 {
        parts.push(counted(corridors_redrawn, "corridor"));
    }
    if !parts.is_empty() {
        let objects = match parts.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        let _ = request(
            sender.as_ref(),
            PluginRequest::PushInfo(format!("Civil-OCS: redrew {objects} after a version-history save ({label})")),
        );
    }
    if erased > 0 {
        let _ = request(
            sender.as_ref(),
            PluginRequest::PushInfo(format!(
                "Civil-OCS: removed {} from the drawing after a version-history save ({label})", counted(erased, "deleted object"))),
        );
    }
    Ok(redrawn + views_redrawn + surfaces_redrawn + corridors_redrawn + erased)
}

/// The new tags for the sample lines and section views of renamed
/// alignments. The tag name is "alignment/group": split at the slash, not at
/// the old name's length, since lowercasing can change a name's byte length.
fn retag_sections(renames: &[[String; 2]], sections: &[(Handle, Tag)]) -> Vec<(Handle, Tag)> {
    let mut retags = Vec::new();
    for [from, to] in renames {
        for (handle, tag) in sections {
            // The alignment's name may hold a slash itself ("A/B/G1"): take the
            // slash after which the owner matches the old name.
            let from_lc = from.to_lowercase();
            let split = tag.name.match_indices('/').map(|(i, _)| i).find(|&i| tag.name[..i].to_lowercase() == from_lc);
            if let Some(i) = split {
                let rest = &tag.name[i + 1..];
                retags.push((*handle, Tag { kind: tag.kind.clone(), name: format!("{to}/{rest}"), owner: tag.owner.clone() }));
            }
        }
    }
    retags
}

/// The drawing entities a deleted alignment leaves: its tagged entities and
/// its four geometry tables.
fn deleted_entities(tagged: &Tagged, name: &str) -> Vec<Handle> {
    let mut out: Vec<Handle> = tagged.align.get(&name.to_lowercase()).cloned().unwrap_or_default();
    for kind in [
        crate::geotable::TableKind::Line,
        crate::geotable::TableKind::Curve,
        crate::geotable::TableKind::Spiral,
        crate::geotable::TableKind::Segment,
    ] {
        if let Some(old) = tagged.tables.get(&kind.tag_name(name).to_lowercase()) {
            out.extend(old.iter().copied());
        }
    }
    out
}

/// Add `layers` to the drawing, if they are not there yet.
pub(crate) fn add_layers(sender: &dyn PluginRequestSender, layers: &[(&str, i16)]) -> Result<(), String> {
    for &(name, color) in layers {
        request(
            sender,
            PluginRequest::AddLayer(LayerConfig { name: name.into(), color: Some(Color::from_index(color)), ..Default::default() }),
        )?;
    }
    Ok(())
}

/// Add the layers named, with the colours [`draw::ensure_layers`] gives them.
fn add_layers_named(sender: &dyn PluginRequestSender, names: &[&str]) -> Result<(), String> {
    let pairs: Vec<(&str, i16)> = names
        .iter()
        .filter_map(|name| draw::LAYER_COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).copied())
        .collect();
    add_layers(sender, &pairs)
}

/// Replace one alignment's tagged entities (and geometry tables) with
/// `drawing`'s. Returns the number of alignment entities added.
fn redraw_one(
    sender: &Arc<dyn PluginRequestSender>,
    name: &str,
    old: &[Handle],
    drawing: AlignmentDrawing,
    tagged: &Tagged,
) -> Result<usize, String> {
    remove_entities(sender, old)?;
    let tag = Tag::alignment(name);
    let n = add_tagged(sender.as_ref(), drawing.entities, &tag)?;
    for (ttag, entities) in drawing.tables {
        if let Some(old) = tagged.tables.get(&ttag.name.to_lowercase()) {
            remove_entities(sender, old)?;
        }
        add_tagged(sender.as_ref(), entities, &ttag)?;
    }
    Ok(n)
}

/// Remove the drawing's old entities through the sender.
///
/// The host serves a worker's requests only a few per poll tick (its timer
/// drains once every 100 ms, and one request is answered per drain), so a
/// large alignment's entities — one request each, the API has no bulk
/// remove — would otherwise take hundreds of ticks. They are removed from
/// several threads at once: the sender is `Send + Sync` for exactly this,
/// the host applies them in arrival order, and the caller's undo group
/// still holds them all.
pub(crate) fn remove_entities(sender: &Arc<dyn PluginRequestSender>, handles: &[Handle]) -> Result<(), String> {
    const THREADS: usize = 8;
    if handles.len() <= 1 {
        return remove_part(sender.as_ref(), handles);
    }
    let chunk = handles.len().div_ceil(THREADS);
    std::thread::scope(|scope| {
        let workers: Vec<_> = handles
            .chunks(chunk)
            .map(|part| {
                let sender = Arc::clone(sender);
                scope.spawn(move || remove_part(sender.as_ref(), part))
            })
            .collect();
        // Each thread's part goes through the same one-by-one removal.
        let mut first = None;
        for worker in workers {
            match worker.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    first.get_or_insert(e);
                }
                Err(_) => {
                    first.get_or_insert("a removal thread panicked".to_owned());
                }
            }
        }
        match first {
            Some(e) => Err(e),
            None => Ok(()),
        }
    })
}

/// Remove `handles` one request each, on whichever thread calls it.
fn remove_part(sender: &dyn PluginRequestSender, handles: &[Handle]) -> Result<(), String> {
    for &handle in handles {
        request(sender, PluginRequest::RemoveEntity { handle })?;
    }
    Ok(())
}

/// Replace one profile view's tagged entities with `job`'s: the view's own
/// with its `PVIEW` tag, each profile's lines with a `PROFILE` tag naming
/// that profile. Returns the number of entities added.
fn redraw_view(sender: &Arc<dyn PluginRequestSender>, job: ViewJob) -> Result<usize, String> {
    remove_entities(sender, &job.old)?;
    let mut n = add_tagged(sender.as_ref(), job.drawing.view, &Tag::profile_view(&job.name))?;
    for (profile, entities) in job.drawing.profiles {
        n += add_tagged(sender.as_ref(), entities, &Tag::profile(&job.name, &profile))?;
    }
    Ok(n)
}

/// The entities to redraw `v` with, its projected drawing objects read
/// through `sender` when it names any.
fn view_entities(sender: &dyn PluginRequestSender, project: &Project, v: &crate::pview::ProfileView) -> Result<crate::commands::ViewDrawing, String> {
    let mut found = Vec::new();
    if !v.objects.is_empty() {
        let handles: Vec<Handle> = v.objects.iter().filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Handle::from).collect();
        found = match request(sender, PluginRequest::GetEntitiesBatch { handles })? {
            PluginResponse::GetEntitiesBatchResult(Ok(entities)) => entities,
            PluginResponse::GetEntitiesBatchResult(Err(e)) => return Err(e),
            other => return Err(format!("Unexpected answer reading a profile view's objects: {other:?}")),
        };
    }
    crate::commands::view_entities_from(project, v, &found)
}

/// Add `entities` with `tag` already on them, through the sender. The tag
/// goes on before the add: one `AddEntities` request instead of one
/// `WriteRecord` per entity, which on a large alignment is hundreds of
/// round trips (the host serves a worker's requests a few per poll tick).
/// The `CIVIL` app id is already in the drawing — the entities this redraw
/// replaces carried it — so adding a record needs no registration.
pub(crate) fn add_tagged(sender: &dyn PluginRequestSender, entities: Vec<EntityType>, tag: &Tag) -> Result<usize, String> {
    let record = tag.record();
    let mut entities = entities;
    for entity in &mut entities {
        entity.common_mut().extended_data.upsert_record(record.clone());
        // Every drawn text names the one Civil text style, as a command's
        // own draw does (draw::add_tagged).
        if let EntityType::Text(t) = entity {
            t.style = draw::TEXT_STYLE.into();
        }
    }
    let handles = match request(sender, PluginRequest::AddEntities(entities))? {
        PluginResponse::Handles(handles) => handles,
        other => return Err(format!("Unexpected answer adding entities: {other:?}")),
    };
    Ok(handles.len())
}

/// The drawing's tagged alignment entities, geometry tables and (when
/// `views`) profile views, read through the sender.
fn tagged_entities(sender: &dyn PluginRequestSender, views: bool, sections: bool) -> Result<Tagged, String> {
    let mut out = Tagged::default();
    for layer in draw::ALIGN_LAYERS.iter().copied().chain(std::iter::once(crate::sview::LAYER_TABLE)) {
        let is_table = layer.eq_ignore_ascii_case(crate::sview::LAYER_TABLE);
        for entity in query_civil(sender, layer)? {
            let Some(record) = entity.common().extended_data.get_record(draw::XDATA_APP) else { continue };
            let Some(tag) = Tag::from_record(record) else { continue };
            let handle = entity.common().handle;
            if !is_table && tag.kind == "ALIGN" {
                out.align.entry(tag.name.to_lowercase()).or_default().push(handle);
            } else if is_table && tag.kind == "ATABLE" {
                out.tables.entry(tag.name.to_lowercase()).or_default().push(handle);
            }
        }
    }
    if sections {
        for layer in crate::sview::SECTION_LAYERS {
            for entity in query_civil(sender, layer)? {
                let Some(record) = entity.common().extended_data.get_record(draw::XDATA_APP) else { continue };
                let Some(tag) = Tag::from_record(record) else { continue };
                if tag.kind == "SAMP" || tag.kind == "SVIEW" {
                    out.sections.push((entity.common().handle, tag));
                }
            }
        }
    }
    if views {
        for layer in crate::pview::PROFILE_LAYERS {
            for entity in query_civil(sender, layer)? {
                let Some(record) = entity.common().extended_data.get_record(draw::XDATA_APP) else { continue };
                let Some(tag) = Tag::from_record(record) else { continue };
                if tag.kind == "PVIEW" {
                    out.views.entry(tag.name.to_lowercase()).or_default().push(entity.common().handle);
                } else if tag.kind == "PROFILE" {
                    // A profile line belongs to the view that drew it.
                    if let Some(view) = &tag.owner {
                        out.views.entry(view.to_lowercase()).or_default().push(entity.common().handle);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The plan labels and tick/tangent linework of the alignments drawn in the
/// drawing except the names in `exclude` (any case), read through the
/// sender: the space a redraw thins against, as [`draw::plan_label_seed`]
/// does on the host side.
fn plan_label_seed_from(sender: &dyn PluginRequestSender, exclude: &[String]) -> Result<draw::LabelSpace, String> {
    let mut space = draw::LabelSpace::default();
    for layer in [draw::LAYER_ALIGN_LBL, draw::LAYER_ALIGN_PI] {
        for entity in query_civil(sender, layer)? {
            let Some(record) = entity.common().extended_data.get_record(draw::XDATA_APP) else { continue };
            let Some(tag) = Tag::from_record(record) else { continue };
            if tag.kind != "ALIGN" || exclude.iter().any(|n| n.eq_ignore_ascii_case(&tag.name)) {
                continue;
            }
            space.seed(std::slice::from_ref(&entity));
        }
    }
    Ok(space)
}

/// Every entity on `layer` carrying `CIVIL` XDATA, one query page at a time.
/// `layer` may end in `*` to match a name prefix (one query for a layer family:
/// the host answers a request on a tick of about 100 ms, whatever its size, #2272).
pub(crate) fn query_civil(sender: &dyn PluginRequestSender, layer: &str) -> Result<Vec<EntityType>, String> {
    const PAGE: u64 = 10_000;
    let mut out = Vec::new();
    let mut offset = 0;
    loop {
        let query = serde_json::json!({
            "xdata_app": draw::XDATA_APP,
            "layer": layer,
            "offset": offset,
            "limit": PAGE,
        })
        .to_string();
        match request(sender, PluginRequest::QueryEntities { query })? {
            PluginResponse::EntityPage(Ok(EntityPage { entities, next_offset, .. })) => {
                out.extend(entities);
                match next_offset {
                    Some(next) => offset = next,
                    None => break,
                }
            }
            PluginResponse::EntityPage(Err(e)) => return Err(format!("Cannot read the drawing's '{layer}' entities: {e}")),
            other => return Err(format!("Unexpected answer reading the drawing: {other:?}")),
        }
    }
    Ok(out)
}

pub(crate) fn request(sender: &dyn PluginRequestSender, req: PluginRequest) -> Result<PluginResponse, String> {
    sender.request(req).map_err(|e| e.to_string())
}

pub(crate) fn push_output(sender: &dyn PluginRequestSender, text: &str) {
    let _ = sender.request(PluginRequest::PushOutput(text.to_owned()));
}

/// `n` things, in words: `1 surface`, `3 surfaces` (the messages read
/// `1 surface(s)`).
fn counted(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use crate::commands::alignment_drawing;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::Point;
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{ExtendedDataRecord, PluginRequestError, XDataValue};

    /// An editor save of a road redraws, with it, the curb returns its
    /// intersection rebuilt and the secondary's profile views (its tied
    /// profile changed); a save of another alignment adds nothing.
    #[test]
    fn a_road_save_brings_its_intersection_pieces() {
        let p = crate::project::tests::temp_project("hw-followers");
        let core = p.core();
        core.copy_library_assembly(&p.dir.join("no-library"), "Basic Road").unwrap();
        for (a, [p0, p1]) in [("Main", [(0.0, 0.0), (0.0, 200.0)]), ("Side", [(-100.0, 100.0), (100.0, 100.0)]), ("Other", [(500.0, 0.0), (500.0, 50.0)])] {
            let pis = vec![Pi::new(Point::new(p0.0, p0.1), None), Pi::new(Point::new(p1.0, p1.1), None)];
            p.save_alignment(&AlignmentData { name: Some(a.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
            let pvis = vec![civil_engine::profile::Pvi::new(0.0, 10.0), civil_engine::profile::Pvi::new(200.0, 12.0)];
            p.save_profile(&civil_engine::profile::ProfileData { name: "FG".into(), alignment: a.into(), pvis, ..Default::default() }).unwrap();
        }
        core.create_intersection(&civil_engine::intersection::IntersectionRequest {
            primary: "Main".into(),
            secondary: "Side".into(),
            radius: 10.0,
            offset: Some(3.5),
            ..Default::default()
        })
        .unwrap();
        let (al, prof) = followers(&core, &["main".to_owned()]);
        assert_eq!(al.len(), 4, "{al:?}");
        assert!(al.iter().all(|n| n.starts_with("Intersection 1 - CR")));
        assert_eq!(prof, ["Side"]);
        assert_eq!(followers(&core, &["Other".to_owned()]), (Vec::new(), Vec::new()));
    }

    #[test]
    fn redraw_profile_layers_keep_the_colours_ensure_layers_gives_them() {
        for &(name, color) in &PROFILE_LAYERS {
            assert_eq!(
                draw::LAYER_COLORS.iter().copied().find(|(layer, _)| *layer == name),
                Some((name, color)),
                "{name}'s colour differs from ensure_layers"
            );
        }
        // Existing ground red, design green.
        assert_eq!(
            draw::LAYER_COLORS.iter().copied().find(|(layer, _)| *layer == crate::pview::LAYER_PROF_EG),
            Some((crate::pview::LAYER_PROF_EG, 1))
        );
        assert_eq!(
            draw::LAYER_COLORS.iter().copied().find(|(layer, _)| *layer == crate::pview::LAYER_PROF_FG),
            Some((crate::pview::LAYER_PROF_FG, 3))
        );
    }

    /// A fresh project folder under the temp dir, removed when the test's
    /// thread ends even if it panics.
    fn temp(tag: &str) -> PathBuf {
        let root = civil_engine::test_support::TempDir::new(&format!("ocs-watch-{tag}"));
        Project::create(root.path(), "P").unwrap();
        root.path().join("P")
    }

    /// Write a history entry with `alignments` and a complete manifest, as a
    /// save does before it writes the project files.
    fn entry(project: &Path, id: &str, label: &str, alignments: &[&str]) {
        entry_files(project, id, label, alignments, &[]);
    }

    /// [`entry`], with the project files the save writes.
    fn entry_files(project: &Path, id: &str, label: &str, alignments: &[&str], files: &[&str]) {
        write_entry(project, id, label, alignments, files, false, &[]);
    }

    /// An entry for a save a plugin command made and drew itself.
    fn drawn_entry(project: &Path, id: &str, label: &str, alignments: &[&str]) {
        write_entry(project, id, label, alignments, &[], true, &[]);
    }

    /// An entry for an editor Delete, shaped as [`history::apply_delete`]
    /// records one: the deleted alignments are listed in `alignments` too.
    fn deleted_entry(project: &Path, id: &str, label: &str, deleted: &[&str]) {
        write_entry(project, id, label, deleted, &[], false, deleted);
    }

    fn write_entry(project: &Path, id: &str, label: &str, alignments: &[&str], files: &[&str], drawn: bool, deleted: &[&str]) {
        let dir = project.join("history").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let save = SaveManifest {
            id: id.into(),
            time: "2026-11-02T23:00:00Z".into(),
            label: label.into(),
            alignments: alignments.iter().map(|s| (*s).to_string()).collect(),
            files: files.iter().map(|p| history::SaveFile { path: (*p).into(), existed: true }).collect(),
            deleted: deleted.iter().map(|s| (*s).to_string()).collect(),
            surfaces: Vec::new(),
            corridors: Vec::new(),
            networks: Vec::new(),
            renamed: vec![],
            view_alignments: vec![],
            drawn,
        };
        std::fs::write(dir.join("manifest.json"), serde_json::to_string(&save).unwrap()).unwrap();
    }

    /// Mark an entry as applied, as the engine does after the save's project
    /// writes are over.
    fn finish(project: &Path, id: &str) {
        std::fs::write(project.join("history").join(id).join(history::DONE_FILE), b"").unwrap();
    }

    /// Timing for the lag check (#2272): `cargo test --release -p civil_plugin
    /// -- --ignored --nocapture poll_cost`.
    #[test]
    #[ignore]
    fn poll_cost_with_a_long_history() {
        let p = temp("pollcost");
        for i in 0..200 {
            let id = format!("save-{i:030}-000000");
            entry(&p, &id, "x", &["A", "B", "C", "D"]);
            finish(&p, &id);
        }
        let mut w = Watch::new();
        let _ = w.poll(Some(&p));
        let t = std::time::Instant::now();
        for _ in 0..100 {
            let _ = w.poll(Some(&p));
        }
        eprintln!("poll with 200 saves: {:?} per poll", t.elapsed() / 100);
        let pr = civil_engine::project::Project::new("", &p);
        let t = std::time::Instant::now();
        for _ in 0..100 {
            let _ = history::saves(&pr);
        }
        eprintln!("(old way) saves() with 200 saves: {:?} per poll", t.elapsed() / 100);
    }

    #[test]
    fn a_corridor_scan_is_due_at_the_baseline_and_after_every_finished_save() {
        let dir = temp("scan");
        let mut watch = Watch::new();
        assert!(!watch.take_scan(), "nothing bound yet");
        assert_eq!(watch.poll(Some(&dir)), None);
        assert!(watch.take_scan(), "the baseline picks up a mark left while OCS was closed");
        assert!(!watch.take_scan(), "taken once");

        assert_eq!(watch.poll(Some(&dir)), None);
        assert!(!watch.take_scan(), "no save, no scan");

        entry(&dir, "save-0001", "Editor Save", &["Main"]);
        assert_eq!(watch.poll(Some(&dir)), None, "still being written");
        assert!(!watch.take_scan(), "an unfinished save is not a scan yet");
        finish(&dir, "save-0001");
        assert!(watch.poll(Some(&dir)).is_some());
        assert!(watch.take_scan(), "a finished save may have marked corridors");

        drawn_entry(&dir, "save-0002", "Command save", &["Main"]);
        finish(&dir, "save-0002");
        assert_eq!(watch.poll(Some(&dir)), None, "a command drew it: no redraw");
        assert!(watch.take_scan(), "but it can still have marked corridors");
    }

    /// A redraw the binding changed under is given back: the saves are
    /// reported again by the next poll, with a corridor scan.
    #[test]
    fn a_redraw_that_could_not_run_is_given_back() {
        let dir = temp("retract");
        let mut watch = Watch::new();
        assert_eq!(watch.poll(Some(&dir)), None);
        watch.take_scan();
        entry(&dir, "save-0001", "Editor Save", &["Main"]);
        finish(&dir, "save-0001");
        let first = watch.poll(Some(&dir)).expect("new save");
        watch.take_scan();
        watch.retract();
        assert!(watch.take_scan(), "the scan is due again");
        assert_eq!(watch.poll(Some(&dir)), Some(first), "the same save is reported again");
        assert_eq!(watch.poll(Some(&dir)), None, "and taken once it is drawn");
        watch.retract();
        watch.retract();
        assert_eq!(watch.poll(Some(&dir)), None, "a second give-back has nothing to give");
        // A scan-only poll (nothing taken) keeps its scan too.
        assert!(watch.take_scan());
        watch.retract();
        assert!(watch.take_scan(), "a scan with no saves is given back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The baseline is taken when the project is bound, not on the first
    /// poll: the command that binds it may write a save (a delete or a
    /// restore writes its history entry and relies on this watcher), and
    /// that save must still be reported when the watcher next polls.
    #[test]
    fn a_save_written_after_binding_is_new_before_the_first_poll() {
        let dir = temp("bound");
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::bound(&dir);
        assert!(watch.take_scan(), "binding asks for a corridor scan");
        // The binding dispatch's own save lands before any poll.
        entry(&dir, "save-0002", "RD_ALIGNDELETE", &["Gone"]);
        finish(&dir, "save-0002");
        // A lazy baseline (taken at the first poll) swallows that save: the
        // watcher bound after the command and before the poll never drew it.
        let mut lazy = Watch::new();
        assert_eq!(lazy.poll(Some(&dir)), None, "the old baseline-at-first-poll behaviour");
        let redraw = watch.poll(Some(&dir)).expect("the save written after binding is new");
        assert_eq!(redraw.alignments, ["Gone"]);
        assert_eq!(watch.poll(Some(&dir)), None, "taken once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Section tags move to the new alignment name even when lowercasing the
    /// old name changes its byte length (it used to slice mid-character).
    #[test]
    fn retagging_sections_survives_names_that_change_length_when_lowercased() {
        let tag = |n: &str| Tag { kind: "SVIEW".into(), name: n.into(), owner: None };
        let sections = vec![(Handle::new(1), tag("İyi/G1")), (Handle::new(2), tag("Other/G1"))];
        let out = retag_sections(&[["İyi".to_string(), "New".to_string()]], &sections);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].1.name, "New/G1");
    }

    #[test]
    fn retagging_sections_handles_a_slash_in_the_alignment_name() {
        let tag = |n: &str| Tag { kind: "SVIEW".into(), name: n.into(), owner: None };
        let sections = vec![(Handle::new(1), tag("A/B/G1")), (Handle::new(2), tag("A/G1"))];
        let out = retag_sections(&[["A/B".to_string(), "New".to_string()]], &sections);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].1.name, "New/G1");
    }

    #[test]
    fn the_first_poll_takes_the_history_as_the_baseline() {
        let dir = temp("baseline");
        entry(&dir, "save-0000", "Started save", &["Main"]);
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        assert_eq!(watch.poll(None), None, "no project is not a redraw");
        assert_eq!(watch.poll(Some(&dir)), None, "an old save is the baseline");
        assert_eq!(watch.poll(Some(&dir)), None, "the baseline is seen once");
        // The baseline takes every entry, even one still being written.
        finish(&dir, "save-0000");
        assert_eq!(watch.poll(Some(&dir)), None, "a baselined entry is not new when it finishes");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_new_entry_names_the_alignments_to_redraw() {
        let dir = temp("new-entry");
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        entry(&dir, "save-0002", "Alignment save", &["Main", "Kerb"]);
        finish(&dir, "save-0002");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Main".into(), "Kerb".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Alignment save".into() })
        );
        assert_eq!(watch.poll(Some(&dir)), None, "an entry is reported once");

        // Two entries between polls: oldest first, one spelling per alignment.
        entry(&dir, "save-0003", "First", &["Road"]);
        finish(&dir, "save-0003");
        entry(&dir, "save-0004", "Second", &["road", "Verge"]);
        finish(&dir, "save-0004");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Road".into(), "Verge".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Second".into() })
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    /// B10b: an editor window's Save of one alignment makes it the working
    /// alignment; a save of several, a delete, a save a command drew
    /// itself and the baseline's old saves do not.
    #[test]
    fn an_editor_save_of_one_alignment_sets_the_working_alignment() {
        let dir = temp("working");
        entry(&dir, "save-0001", "Old save", &["Old"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        assert_eq!(crate::project::working_in(&dir), None, "the baseline is no save");
        entry(&dir, "save-0002", "Alignment save", &["Side Road"]);
        finish(&dir, "save-0002");
        watch.poll(Some(&dir));
        assert_eq!(crate::project::working_in(&dir).as_deref(), Some("Side Road"));
        entry(&dir, "save-0003", "Two", &["Main", "Kerb"]);
        finish(&dir, "save-0003");
        deleted_entry(&dir, "save-0004", "Delete", &["Kerb"]);
        finish(&dir, "save-0004");
        drawn_entry(&dir, "save-0005", "A command's", &["Main"]);
        finish(&dir, "save-0005");
        watch.poll(Some(&dir));
        assert_eq!(crate::project::working_in(&dir).as_deref(), Some("Side Road"), "none of these names one alignment an editor saved");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_delete_entry_names_the_alignments_to_erase() {
        let dir = temp("deleted-entry");
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        deleted_entry(&dir, "save-0002", "Editor Delete", &["Gone"]);
        finish(&dir, "save-0002");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Gone".into()], profiles: vec![], deleted: vec!["Gone".into()], surfaces: vec![], corridors: vec![], networks: vec![], renamed: vec![], label: "Editor Delete".into() })
        );
        assert_eq!(watch.poll(Some(&dir)), None, "a delete is reported once");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_save_its_command_drew_is_seen_without_a_redraw() {
        let dir = temp("drawn");
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        drawn_entry(&dir, "save-0002", "Add line to alignment", &["Main"]);
        finish(&dir, "save-0002");
        assert_eq!(watch.poll(Some(&dir)), None, "the command drew it already");
        assert_eq!(watch.poll(Some(&dir)), None, "and it is seen once");
        // An outside save still redraws.
        entry(&dir, "save-0003", "Editor save", &["Main"]);
        finish(&dir, "save-0003");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Main".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Editor save".into() })
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_outside_save_beside_a_drawn_one_still_redraws() {
        let dir = temp("drawn-beside");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        entry(&dir, "save-0001", "Editor save", &["Main"]);
        finish(&dir, "save-0001");
        drawn_entry(&dir, "save-0002", "Add line to alignment", &["Main"]);
        finish(&dir, "save-0002");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Main".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Editor save".into() })
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_save_that_wrote_a_profile_names_the_alignments_whose_views_redraw() {
        let dir = temp("profile-files");
        entry(&dir, "save-0001", "Old save", &["Main"]);
        finish(&dir, "save-0001");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));

        // A profile save: its file names the alignment's file stem, and the
        // manifest names every alignment the save touched.
        entry_files(
            &dir,
            "save-0002",
            "Profile save",
            &["Main", "Kerb"],
            &["profile/Main/Main EG.json", "alignment/Kerb.json"],
        );
        finish(&dir, "save-0002");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Main".into(), "Kerb".into()], profiles: vec!["Main".into()], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Profile save".into() })
        );

        // An alignment-only save redraws no profile view.
        entry(&dir, "save-0003", "Alignment save", &["Main"]);
        finish(&dir, "save-0003");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw { alignments: vec!["Main".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Alignment save".into() })
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_staging_folder_is_not_a_save_until_it_is_renamed() {
        let dir = temp("staging");
        let mut watch = Watch::new();
        watch.poll(Some(&dir));
        entry(&dir, ".staging-save-0002", "Still writing", &["Main"]);
        assert_eq!(watch.poll(Some(&dir)), None, "a save still being written is not an entry");
        std::fs::rename(dir.join("history").join(".staging-save-0002"), dir.join("history").join("save-0002")).unwrap();
        assert_eq!(watch.poll(Some(&dir)), None, "an entry without its marker is still being written");
        finish(&dir, "save-0002");
        assert_eq!(watch.poll(Some(&dir)), Some(Redraw { alignments: vec!["Main".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Still writing".into() }));
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    /// A profile delete redraws the views of its own alignment (from the
    /// profile file in the entry) and of other alignments whose views marked
    /// it where they cross (`view_alignments`).
    #[test]
    fn a_profile_delete_redraws_the_views_that_marked_it() {
        let dir = temp("profile-delete-views");
        let mut watch = Watch::new();
        assert_eq!(watch.poll(Some(&dir)), None);
        let entry = dir.join("history").join("save-0002");
        std::fs::create_dir_all(&entry).unwrap();
        let save = SaveManifest {
            id: "save-0002".into(),
            time: "2026-11-03T00:00:00Z".into(),
            label: "Editor Delete Profile".into(),
            alignments: vec!["Main".into()],
            files: vec![history::SaveFile { path: "profile/Main/FG.json".into(), existed: true }],
            deleted: vec![],
            renamed: vec![],
            view_alignments: vec!["Cross".into()],
            surfaces: vec![],
            corridors: vec![],
            networks: vec![],
            drawn: false,
        };
        std::fs::write(entry.join("manifest.json"), serde_json::to_string(&save).unwrap()).unwrap();
        finish(&dir, "save-0002");
        assert_eq!(
            watch.poll(Some(&dir)),
            Some(Redraw {
                alignments: vec!["Main".into()],
                profiles: vec!["Main".into(), "Cross".into()],
                deleted: vec![],
                renamed: vec![],
                surfaces: vec![],
                corridors: vec![],
                networks: vec![],
                label: "Editor Delete Profile".into(),
            })
        );
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn no_project_watches_nothing() {
        let mut watch = Watch::new();
        assert_eq!(watch.poll(None), None);
        let dir = temp("no-project");
        entry(&dir, "save-0001", "Save", &["Main"]);
        finish(&dir, "save-0001");
        // A detached poll does not take a baseline either.
        assert_eq!(watch.poll(None), None);
        assert_eq!(watch.poll(Some(&dir)), None, "the first bound poll is the baseline");
        std::fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    /// A sender that answers queries with one tagged line per layer, records
    /// every request, and hands out handles for adds.
    struct Fake {
        log: Mutex<Vec<PluginRequest>>,
        entities: HashMap<String, Vec<EntityType>>,
        next_handle: AtomicU64,
    }

    impl Fake {
        fn new() -> Self {
            Self { log: Mutex::new(Vec::new()), entities: HashMap::new(), next_handle: AtomicU64::new(1) }
        }
    }

    impl PluginRequestSender for Fake {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = query["layer"].as_str().unwrap_or_default();
                    let entities = self.entities.get(layer).cloned().unwrap_or_default();
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(entities) => {
                    let handles = (0..entities.len())
                        .map(|_| Handle::new(self.next_handle.fetch_add(1, Ordering::Relaxed)))
                        .collect();
                    PluginResponse::Handles(handles)
                }
                PluginRequest::WriteRecord { .. } => PluginResponse::Bool(true),
                PluginRequest::RemoveEntity { .. } => PluginResponse::Bool(true),
                PluginRequest::AddLayer(_) => PluginResponse::OptHandle(None),
                PluginRequest::GetEntitiesBatch { handles } => {
                    PluginResponse::GetEntitiesBatchResult(Ok(handles.iter().map(|_| None).collect()))
                }
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    /// A line on `layer` carrying the `CIVIL` `tag`.
    fn tagged_line(handle: u64, layer: &str, tag: (&str, &str)) -> EntityType {
        let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        line.common.handle = Handle::new(handle);
        line.common.layer = layer.into();
        let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
        record.add_value(XDataValue::String(tag.0.into()));
        record.add_value(XDataValue::String(tag.1.into()));
        line.common.extended_data.upsert_record(record);
        EntityType::Line(line)
    }

    /// A text carrying the `CIVIL` `tag`.
    fn tagged_text(handle: u64, value: &str, tag: (&str, &str)) -> EntityType {
        use ocs_plugin_api::host::codec::entities::{Text, TextHorizontalAlignment, TextVerticalAlignment};
        let at = Vector3::new(0.0, 0.0, 0.0);
        let mut text = Text::with_value(value, at).with_height(2.0);
        text.common.handle = Handle::new(handle);
        text.common.layer = draw::LAYER_ALIGN_LBL.into();
        text.horizontal_alignment = TextHorizontalAlignment::Center;
        text.vertical_alignment = TextVerticalAlignment::Middle;
        text.alignment_point = Some(at);
        let mut record = ExtendedDataRecord::new(draw::XDATA_APP);
        record.add_value(XDataValue::String(tag.0.into()));
        record.add_value(XDataValue::String(tag.1.into()));
        text.common.extended_data.upsert_record(record);
        EntityType::Text(text)
    }

    /// The redraw's seed is the plan labels and ticks of the alignments it
    /// is not redrawing: a drawn label wins where it clashes, while the
    /// alignment being redrawn is left out (its old labels are about to be
    /// replaced).
    #[test]
    fn the_redraw_seed_takes_the_other_alignments_labels_only() {
        let mut fake = Fake::new();
        let text = tagged_text(21, "1+000", ("ALIGN", "A"));
        let t = match &text {
            EntityType::Text(t) => t.clone(),
            _ => panic!("a text"),
        };
        let tick = tagged_line(22, draw::LAYER_ALIGN_LBL, ("ALIGN", "A"));
        fake.entities.entry(draw::LAYER_ALIGN_LBL.into()).or_default().extend([text, tick]);
        let sender: Arc<dyn PluginRequestSender> = Arc::new(fake);
        // Another alignment is redrawn: A's labels and ticks are seeded.
        let mut space = plan_label_seed_from(sender.as_ref(), &["B".into()]).unwrap();
        assert!(!space.keep(&t), "a drawn label wins at its spot");
        // A is the one redrawn (any case): its old labels are left out.
        let mut space = plan_label_seed_from(sender.as_ref(), &["a".into()]).unwrap();
        assert!(space.keep(&t), "the redrawn alignment's old labels are not seeded");
    }

    #[test]
    fn a_redraw_replaces_the_drawn_alignment_inside_one_undo_group() {
        let project = crate::project::tests::temp_project("watch-redraw");
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
        let data = AlignmentData { name: Some("Main".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
        project.save_alignment(&data).unwrap();

        let mut fake = Fake::new();
        // Three old entities: the removal path that runs on several threads.
        for handle in [7, 8, 9] {
            fake.entities
                .entry(draw::LAYER_ALIGN.into())
                .or_default()
                .push(tagged_line(handle, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        }

        let what = Redraw { alignments: vec!["Main".into(), "Undrawn".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Alignment save".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1);

        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = position(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group is opened");
        let end = position(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("the undo group is closed");
        let mut removed = Vec::new();
        for handle in 7..=9 {
            removed.push(
                position(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(handle)))
                    .unwrap_or_else(|| panic!("old entity {handle} is removed")),
            );
        }
        let added = position(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the alignment is added again");
        assert!(begin < *removed.iter().min().unwrap() && *removed.iter().max().unwrap() < added && added < end, "the edits join the one undo group");
        let tags = added_tag_names(&log);
        assert!(!tags.is_empty() && tags.iter().all(|t| t == "Main"), "{tags:?}");
        assert!(
            !log.iter().any(|r| matches!(r, PluginRequest::WriteRecord { .. })),
            "the tag goes on before the add; a per-entity record write is a host round trip each"
        );
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    /// A renamed alignment's drawing moves to the new name in one undo
    /// group: the old entities and tables go, the new drawing is added, and
    /// its sample lines and section views are tagged with the new name. One
    /// that isn't drawn here is not added, and a rename that did not happen
    /// (the old name is still in the project) is left alone.
    #[test]
    fn a_renamed_alignment_moves_its_drawing_to_the_new_name() {
        let project = crate::project::tests::temp_project("watch-rename");
        project.save_alignment(&AlignmentData { name: Some("Highway".into()), ..main_alignment(100.0) }).unwrap();
        let mut fake = Fake::new();
        for handle in [7, 8] {
            fake.entities.entry(draw::LAYER_ALIGN.into()).or_default().push(tagged_line(handle, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        }
        fake.entities.entry(crate::sview::LAYER_TABLE.into()).or_default().push(tagged_line(9, crate::sview::LAYER_TABLE, ("ATABLE", "Main/Curve")));
        let samp = crate::sview::SECTION_LAYERS[0];
        fake.entities.entry(samp.into()).or_default().push(tagged_line(12, samp, ("SAMP", "Main/SL")));
        fake.entities.entry(samp.into()).or_default().push(tagged_line(13, samp, ("SAMP", "Other/SL")));
        let what = Redraw {
            alignments: vec!["Main".into(), "Highway".into()],
            profiles: vec!["Highway".into()],
            deleted: vec![],
            renamed: vec![["Main".into(), "Highway".into()]],
            surfaces: vec![],
            corridors: vec![],
            networks: vec![],
            label: "Editor Rename".into(),
        };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert!(redraw(&sender, &project, &what).unwrap() >= 1);
        let log = fake.log.lock().unwrap();
        let at = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = at(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group");
        let end = at(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        for handle in [7, 8, 9] {
            let i = at(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(handle))).unwrap_or_else(|| panic!("{handle} removed"));
            assert!(begin < i && i < end);
        }
        assert!(log.iter().any(|r| matches!(r, PluginRequest::AddEntities(_))), "the drawing is added under the new name");
        let retagged: Vec<(u64, String)> = log
            .iter()
            .filter_map(|r| match r {
                PluginRequest::WriteRecord { handle, record } => Tag::from_record(record).map(|t| (u64::from(*handle), format!("{}:{}", t.kind, t.name))),
                _ => None,
            })
            .collect();
        assert_eq!(retagged, [(12, "SAMP:Highway/SL".to_string())], "only the renamed alignment's sample lines are retagged");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(13))));
        drop(log);

        // Not drawn here: nothing is added or removed.
        let fake = Arc::new(Fake::new());
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        redraw(&sender, &project, &what).unwrap();
        let log = fake.log.lock().unwrap();
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::AddEntities(_) | PluginRequest::RemoveEntity { .. })));
        drop(log);

        // The old name still in the project: the rename did not happen.
        project.save_alignment(&main_alignment(100.0)).unwrap();
        let mut fake = Fake::new();
        fake.entities.entry(draw::LAYER_ALIGN.into()).or_default().push(tagged_line(7, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        let only_rename = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![["Main".into(), "Highway".into()]], surfaces: vec![], corridors: vec![], networks: vec![], label: "Editor Rename".into() };
        redraw(&sender, &project, &only_rename).unwrap();
        let log = fake.log.lock().unwrap();
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { .. })));
    }

    /// A deleted alignment's entities and its geometry tables are erased in
    /// one undo group, and nothing is added; one still in the project (a
    /// delete that failed half-way) is left alone.
    #[test]
    fn a_deleted_alignment_is_erased_inside_one_undo_group() {
        let project = crate::project::tests::temp_project("watch-delete");
        let mut fake = Fake::new();
        for handle in [7, 8] {
            fake.entities
                .entry(draw::LAYER_ALIGN.into())
                .or_default()
                .push(tagged_line(handle, draw::LAYER_ALIGN, ("ALIGN", "Gone")));
        }
        fake.entities
            .entry(crate::sview::LAYER_TABLE.into())
            .or_default()
            .push(tagged_line(9, crate::sview::LAYER_TABLE, ("ATABLE", "Gone/Curve")));
        // Another alignment's entities stay.
        fake.entities
            .entry(draw::LAYER_ALIGN.into())
            .or_default()
            .push(tagged_line(10, draw::LAYER_ALIGN, ("ALIGN", "Kept")));

        // [`history::apply_delete`]'s manifest lists the deleted alignment in
        // `alignments` too; that must not warn that the project lacks it.
        let what = Redraw { alignments: vec!["Gone".into()], profiles: vec![], deleted: vec!["Gone".into()], surfaces: vec![], corridors: vec![], networks: vec![], renamed: vec![], label: "Editor Delete".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "one alignment is erased");

        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = position(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group is opened");
        let end = position(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("the undo group is closed");
        for handle in [7, 8, 9] {
            let at = position(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(handle)))
                .unwrap_or_else(|| panic!("entity {handle} of the deleted alignment is removed"));
            assert!(begin < at && at < end, "entity {handle} is removed in the undo group");
        }
        assert!(
            !log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(10))),
            "another alignment's entity stays"
        );
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::AddEntities(_))), "a delete adds nothing");
        let output: Vec<&str> = log
            .iter()
            .filter_map(|r| match r {
                PluginRequest::PushOutput(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            !output.iter().any(|line| line.contains("No alignment named")),
            "a delete's own `alignments` entry is not a missing alignment: {output:?}"
        );
        drop(log);

        // Still in the project: a delete that failed half-way leaves it drawn.
        project.save_alignment(&main_alignment(100.0)).unwrap();
        let mut fake = Fake::new();
        fake.entities
            .entry(draw::LAYER_ALIGN.into())
            .or_default()
            .push(tagged_line(11, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        let what_main = Redraw { alignments: vec![], profiles: vec![], deleted: vec!["Main".into()], surfaces: vec![], corridors: vec![], networks: vec![], renamed: vec![], label: "Editor Delete".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what_main).unwrap(), 0, "a stored alignment is not erased");
        assert!(
            !fake.log.lock().unwrap().iter().any(|r| matches!(
                r,
                PluginRequest::RemoveEntity { .. } | PluginRequest::AddEntities(_) | PluginRequest::BeginUndoGroup { .. }
            )),
            "nothing is written"
        );
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    /// A project with alignment `Main`, a design profile, and profile views
    /// of it named by `views`.
    fn view_project(tag: &str, views: &[&str]) -> Project {
        let project = crate::project::tests::temp_project(tag);
        project.save_alignment(&main_alignment(100.0)).unwrap();
        let fg = civil_engine::profile::ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: civil_engine::profile::Source::Layout,
            pvis: vec![civil_engine::profile::Pvi::new(0.0, 10.0), civil_engine::profile::Pvi::new(100.0, 12.0)],
            ..Default::default()
        };
        project.save_profile(&fg).unwrap();
        let vs: Vec<_> = views.iter().map(|n| crate::pview::ProfileView::new(n, "Main", [0.0, 0.0])).collect();
        project.save_profile_views(&vs).unwrap();
        project
    }

    #[test]
    fn a_profile_save_redraws_the_drawn_view_inside_the_one_undo_group() {
        let project = view_project("watch-view", &["Main - Profile"]);
        let mut fake = Fake::new();
        fake.entities
            .entry(crate::pview::LAYER_PROF_GRID.into())
            .or_default()
            .push(tagged_line(9, crate::pview::LAYER_PROF_GRID, ("PVIEW", "Main - Profile")));

        let what = Redraw { alignments: vec!["Main".into()], profiles: vec!["Main".into()], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Profile save".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "the drawn view is redrawn");

        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = position(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group is opened");
        let end = position(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("the undo group is closed");
        let removed = position(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(9)))
            .expect("the drawn view's old entities are removed");
        let added = position(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the view is added again");
        assert!(begin < removed && removed < added && added < end, "the edits join the one undo group");
        let tags = added_tag_names(&log);
        assert!(tags.iter().any(|t| t == "Main - Profile"), "the view's own entities: {tags:?}");
        assert!(tags.iter().any(|t| t == "FG"), "the profile's lines, tagged by profile: {tags:?}");
        assert!(tags.iter().all(|t| t == "Main - Profile" || t == "FG"), "{tags:?}");
        drop(log);
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_view_not_drawn_stays_undrawn() {
        let project = view_project("watch-view-undrawn", &["Drawn", "Undrawn"]);
        let mut fake = Fake::new();
        fake.entities
            .entry(crate::pview::LAYER_PROF_GRID.into())
            .or_default()
            .push(tagged_line(9, crate::pview::LAYER_PROF_GRID, ("PVIEW", "Drawn")));

        let what = Redraw { alignments: vec!["Main".into()], profiles: vec!["Main".into()], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Profile save".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1);

        let log = fake.log.lock().unwrap();
        let added = log.iter().filter(|r| matches!(r, PluginRequest::AddEntities(_))).count();
        assert_eq!(added, 2, "only the drawn view is added: its own entities and its profile lines");
        let tags = added_tag_names(&log);
        assert!(tags.iter().any(|n| n == "Drawn"), "{tags:?}");
        assert!(tags.iter().all(|n| n == "Drawn" || n == "FG"), "{tags:?}");
        drop(log);
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    /// A straight alignment from `(0, 0)` to `(e, 0)` called `Main`.
    fn main_alignment(e: f64) -> AlignmentData {
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(e, 0.0), None)];
        AlignmentData { name: Some("Main".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// The tag names on the entities of every `AddEntities` request, in
    /// order. The redraw puts the tag on before the add, so a large
    /// alignment needs one request, not one `WriteRecord` per entity.
    fn added_tag_names(log: &[PluginRequest]) -> Vec<String> {
        log.iter()
            .filter_map(|r| match r {
                PluginRequest::AddEntities(entities) => Some(entities.as_slice()),
                _ => None,
            })
            .flatten()
            .filter_map(|entity| entity.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record))
            .map(|tag| tag.name)
            .collect()
    }

    #[test]
    fn a_slow_save_is_new_only_when_marked_and_then_reads_the_new_data() {
        let project = crate::project::tests::temp_project("watch-slow");
        project.save_alignment(&main_alignment(100.0)).unwrap();
        let mut watch = Watch::new();
        assert_eq!(watch.poll(Some(&project.dir)), None, "the baseline");

        // The editor renames the entry into place, then writes the project
        // files: until the marker lands the entry is not new.
        entry(&project.dir, "save-0001", "Alignment save", &["Main"]);
        assert_eq!(watch.poll(Some(&project.dir)), None, "the entry is still being written");

        project.save_alignment(&main_alignment(300.0)).unwrap();
        finish(&project.dir, "save-0001");
        let what = watch.poll(Some(&project.dir)).expect("the marked entry is new");

        let mut fake = Fake::new();
        fake.entities
            .entry(draw::LAYER_ALIGN.into())
            .or_default()
            .push(tagged_line(7, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1);
        let stored = project.alignment_stored("Main").unwrap();
        let expected = alignment_drawing(Some(&project), &stored).unwrap().entities;
        let old = alignment_drawing(Some(&project), &main_alignment(100.0)).unwrap().entities;
        let log = fake.log.lock().unwrap();
        let added = log
            .iter()
            .find_map(|r| match r {
                PluginRequest::AddEntities(e) => Some(e),
                _ => None,
            })
            .expect("the alignment is added again");
        let added = serde_json::to_value(&added[0]).unwrap();
        // The redraw puts the alignment's tag on before the add; the drawing
        // plane's own entities have no XDATA.
        let mut expected_first = expected[0].clone();
        expected_first.common_mut().extended_data.upsert_record(Tag::alignment("Main").record());
        assert_eq!(added, serde_json::to_value(&expected_first).unwrap(), "the redraw reads the files the save wrote");
        assert_ne!(added, serde_json::to_value(&old[0]).unwrap(), "the redraw did not reuse the old data");
        drop(log);
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_redraw_reports_the_drawing_warnings_on_the_command_line() {
        let project = crate::project::tests::temp_project("watch-warnings");
        project.save_alignment(&main_alignment(100.0)).unwrap();
        // A label behind the alignment's start cannot be placed beside it.
        project.save_staoff_labels("Main", &[[-1000.0, 0.0]]).unwrap();
        let mut fake = Fake::new();
        fake.entities
            .entry(draw::LAYER_ALIGN.into())
            .or_default()
            .push(tagged_line(7, draw::LAYER_ALIGN, ("ALIGN", "Main")));
        let what = Redraw { alignments: vec!["Main".into()], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec![], networks: vec![], label: "Save".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1);

        let log = fake.log.lock().unwrap();
        let output: Vec<&str> = log
            .iter()
            .filter_map(|r| match r {
                PluginRequest::PushOutput(t) => Some(t.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            output.iter().any(|line| line.contains("Main: station/offset label 1 is not beside the alignment")),
            "{output:?}"
        );
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    /// A surface or corridor file that cannot be read is damaged, not
    /// deleted: its drawing stays and the command line says so.
    #[test]
    fn a_damaged_surface_or_corridor_file_is_not_a_delete() {
        let project = crate::project::tests::temp_project("watch-damaged");
        drawn_surface(&project, "Ground");
        std::fs::write(project.core().surface_path("Ground"), b"{ nope").unwrap();
        std::fs::create_dir_all(project.dir.join("corridor")).unwrap();
        std::fs::write(project.core().corridor_path("Main Road"), b"{ nope").unwrap();
        let mut fake = Fake::new();
        fake.entities.entry(draw::LAYER_TOPO_TIN.into()).or_default().push(tagged_line(21, draw::LAYER_TOPO_TIN, ("SURF", "Ground")));
        fake.entities
            .entry(crate::sview::CORRIDOR_LAYERS[0].into())
            .or_default()
            .push(tagged_line(31, crate::sview::CORRIDOR_LAYERS[0], ("CORR", "Main Road")));
        let what = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec!["Ground".into()], corridors: vec!["Main Road".into()], networks: vec![], label: "Restore".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 0);
        let log = fake.log.lock().unwrap();
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { .. })), "nothing erased");
        let said: Vec<String> = log.iter().filter_map(|r| if let PluginRequest::PushOutput(t) = r { Some(t.clone()) } else { None }).collect();
        assert!(said.iter().any(|t| t.contains("surface 'Ground'") && t.contains("cannot be read")), "{said:?}");
        assert!(said.iter().any(|t| t.contains("corridor 'Main Road'") && t.contains("cannot be read")), "{said:?}");
        drop(log);
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    fn drawn_surface(project: &Project, name: &str) {
        use civil_engine::surface::{Definition, SurfaceData, Tin};
        project
            .save_surface(&SurfaceData {
                name: name.into(),
                desc: None,
                definition: Definition::Tin,
                style: Default::default(),
                edits: Vec::new(),
                boundaries: Vec::new(),
                base: None,
                tin: Tin { vertices: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 5.0], [0.0, 10.0, 9.0]], triangles: vec![[0, 1, 2]] },
            })
            .unwrap();
    }

    /// A save that names a surface erases its tagged entities when the
    /// project no longer has it, and draws it again when a Restore wrote it
    /// back, both inside the one undo group.
    #[test]
    fn a_deleted_surface_is_erased_and_a_restored_one_drawn() {
        let project = crate::project::tests::temp_project("watch-surface");
        let mut fake = Fake::new();
        fake.entities
            .entry(draw::LAYER_TOPO_TIN.into())
            .or_default()
            .push(tagged_line(21, draw::LAYER_TOPO_TIN, ("SURF", "Ground")));
        // Gone from the project: its entities are erased, nothing is added.
        let what = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec!["Ground".into()], corridors: vec![], networks: vec![], label: "RD_SURFDELETE".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "one surface is erased");
        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        position(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(21))).expect("the old surface is removed");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::AddEntities(_))), "a delete adds nothing");
        drop(log);

        // Back in the project (a Restore): the old entities go and it is
        // drawn again, in one undo group.
        drawn_surface(&project, "Ground");
        let mut fake = Fake::new();
        fake.entities
            .entry(draw::LAYER_TOPO_TIN.into())
            .or_default()
            .push(tagged_line(22, draw::LAYER_TOPO_TIN, ("SURF", "Ground")));
        // The surface's default style draws contours and its boundary.
        fake.entities
            .entry(draw::LAYER_TOPO_MAJOR.into())
            .or_default()
            .push(tagged_line(23, draw::LAYER_TOPO_MAJOR, ("SURF", "Ground")));
        let what = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec!["Ground".into()], corridors: vec![], networks: vec![], label: "Restore of RD_SURFDELETE".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "one surface is drawn again");
        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = position(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group is opened");
        let end = position(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("the undo group is closed");
        for handle in [22, 23] {
            let at = position(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(handle)))
                .unwrap_or_else(|| panic!("old surface entity {handle} is removed"));
            assert!(begin < at && at < end, "entity {handle} is removed in the undo group");
        }
        let added = position(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the surface is drawn again");
        assert!(begin < added && added < end, "the drawing joins the one undo group");
        let tags = added_tag_names(&log);
        assert!(!tags.is_empty() && tags.iter().all(|t| t == "Ground"), "{tags:?}");
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }

    /// A save that names a corridor erases its tagged entities when the
    /// project no longer has it, and rebuilds and draws it when it is back.
    #[test]
    fn a_deleted_corridor_is_erased_and_a_restored_one_drawn() {
        use civil_engine::corridor::CorridorData;
        use civil_engine::profile::{ProfileData, Pvi, Source};

        let project = crate::project::tests::temp_project("watch-corridor");
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        project.save_alignment(&AlignmentData { name: Some("Main".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        project.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)], ..Default::default() }).unwrap();
        crate::project::tests::save_composer_copy(&project, "Road");
        let corridor = CorridorData {
            name: "Main Road".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        };
        project.save_corridor(&corridor).unwrap();

        // Gone from the project: erased, nothing added.
        std::fs::remove_file(project.dir.join("corridor").join("Main Road.json")).unwrap();
        let mut fake = Fake::new();
        fake.entities
            .entry(crate::sview::LAYER_CORR_FEAT.into())
            .or_default()
            .push(tagged_line(31, crate::sview::LAYER_CORR_FEAT, ("CORR", "Main Road")));
        // Its ditch marks go with it.
        fake.entities
            .entry(draw::LAYER_DITCH.into())
            .or_default()
            .push(tagged_line(33, draw::LAYER_DITCH, ("DITCH", "Main Road")));
        let what = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec!["Main Road".into()], networks: vec![], label: "RD_CORRDELETE".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "one corridor is erased");
        let log = fake.log.lock().unwrap();
        assert!(log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(31))), "the old corridor is removed");
        assert!(log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(33))), "its ditch marks are removed too");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::AddEntities(_))), "a delete adds nothing");
        drop(log);

        // Back in the project (a Restore): rebuilt and drawn again.
        project.save_corridor(&corridor).unwrap();
        let mut fake = Fake::new();
        fake.entities
            .entry(crate::sview::LAYER_CORR_FEAT.into())
            .or_default()
            .push(tagged_line(32, crate::sview::LAYER_CORR_FEAT, ("CORR", "Main Road")));
        // Ditch marks are the user's drawing: a rebuild leaves them.
        fake.entities
            .entry(draw::LAYER_DITCH.into())
            .or_default()
            .push(tagged_line(34, draw::LAYER_DITCH, ("DITCH", "Main Road")));
        let what = Redraw { alignments: vec![], profiles: vec![], deleted: vec![], renamed: vec![], surfaces: vec![], corridors: vec!["Main Road".into()], networks: vec![], label: "Restore of RD_CORRDELETE".into() };
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        assert_eq!(redraw(&sender, &project, &what).unwrap(), 1, "one corridor is drawn again");
        let log = fake.log.lock().unwrap();
        let position = |pred: &dyn Fn(&PluginRequest) -> bool| log.iter().position(pred);
        let begin = position(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("one undo group is opened");
        let end = position(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("the undo group is closed");
        let removed = position(&|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(32))).expect("the old corridor is removed");
        let added = position(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the corridor is drawn again");
        assert!(begin < removed && removed < added && added < end, "the redraw joins the one undo group");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle: h } if *h == Handle::new(34))), "its ditch marks are left by a rebuild");
        let tags = added_tag_names(&log);
        assert!(!tags.is_empty() && tags.iter().all(|t| t == "Main Road"), "{tags:?}");
        std::fs::remove_dir_all(project.dir.parent().unwrap()).unwrap();
    }
}
