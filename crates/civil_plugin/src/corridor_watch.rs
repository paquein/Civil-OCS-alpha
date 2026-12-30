// SPDX-License-Identifier: GPL-3.0-or-later
//! Rebuild the corridors a save made out of date.
//!
//! A save of an alignment or a design profile marks every corridor that uses
//! it out of date (`civil_engine::corridor_state`). While a drawing with the
//! project is open, the history watcher ([`crate::history_watch`]) calls
//! [`run`] after each finished save and once when a project is bound:
//!
//! - a corridor ticked "Rebuild after save" is rebuilt from the project
//!   (with the corridor surfaces that follow it), its files written, and
//!   its drawing replaced if it is drawn here, all in one undo group. The
//!   mark is cleared;
//! - a corridor that does not build keeps its old corridor, surfaces and
//!   drawing, stays marked out of date with the reason, and OCS says why and
//!   what to change;
//! - an unticked corridor stays marked, and OCS says so.
//!
//! With OCS closed nothing runs, so the mark stays and the Civil-OCS panel
//! shows it: the save never loses the fact that the corridor is stale.

use std::collections::HashMap;
use std::sync::Arc;

use civil_engine::corridor::CorridorData;
use civil_engine::corridor_state;
use ocs_plugin_api::host::{EntityType, Handle, PluginRequestSender};
use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};

use crate::commands::{rebuild_corridor, section_view_entities, surface_drawing, Rebuilt};
use crate::draw::{self, Tag};
use crate::history_watch::{add_tagged, query_civil, remove_entities, request};
use crate::project::Project;

/// What a run did, for the tests and the messages.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Outcome {
    /// Corridors rebuilt, in name order.
    pub(crate) rebuilt: Vec<String>,
    /// Corridors that did not build, with why. They stay marked.
    pub(crate) failed: Vec<(String, String)>,
    /// Corridors left marked because their tick is off.
    pub(crate) waiting: Vec<(String, String)>,
    /// How many corridor surfaces each rebuilt corridor rebuilt with it.
    pub(crate) surfaces: Vec<(String, usize)>,
    /// Section views redrawn here with the corridors.
    pub(crate) section_views: usize,
    /// Volume tables redrawn here with the corridors.
    pub(crate) volume_tables: usize,
    /// Mass haul views redrawn here with the corridors, by name.
    pub(crate) mass_hauls: Vec<String>,
    /// Out-of-date intersections rebuilt before the corridors (their
    /// corridors then rebuild with the rest).
    pub(crate) intersections: Vec<String>,
    /// Out-of-date intersections left so: none of their corridors rebuilds
    /// after a save. With why.
    pub(crate) intersections_waiting: Vec<(String, String)>,
    pub(crate) intersections_failed: Vec<(String, String)>,
    /// The same for cul-de-sacs.
    pub(crate) culdesacs: Vec<String>,
    pub(crate) culdesacs_waiting: Vec<(String, String)>,
    pub(crate) culdesacs_failed: Vec<(String, String)>,
    /// The pieces those rebuilds wrote (curb returns, corner edges, bulbs,
    /// offsets) handed to the drawing's redraw: only drawn ones redraw.
    pub(crate) pieces: Vec<String>,
}

impl Outcome {
    /// The run as the one update model reports it (`Updated: corridor Main
    /// Road (+1 surface), 34 section views; out of date: …; failed: …`).
    pub(crate) fn summary(&self) -> civil_engine::update::Summary {
        use civil_engine::update::{Kind, Summary};
        let mut sum = Summary::default();
        for name in &self.intersections {
            sum.updated(Kind::Intersection, name);
        }
        for (name, why) in &self.intersections_waiting {
            sum.out_of_date(Kind::Intersection, name, format!("{why}; its corridors don't rebuild after a save: RD_INTERSECTION REBUILD rebuilds it"));
        }
        for (name, why) in &self.intersections_failed {
            sum.failed(Kind::Intersection, name, why);
        }
        for name in &self.culdesacs {
            sum.updated(Kind::CulDeSac, name);
        }
        for (name, why) in &self.culdesacs_waiting {
            sum.out_of_date(Kind::CulDeSac, name, format!("{why}; its corridors don't rebuild after a save: to rebuild it, type RD_CULDESAC REBUILD {}", name.replace(' ', "_")));
        }
        for (name, why) in &self.culdesacs_failed {
            sum.failed(Kind::CulDeSac, name, why);
        }
        for name in &self.rebuilt {
            let surfaces = self.surfaces.iter().find(|(n, _)| n == name).map_or(0, |(_, k)| *k);
            sum.updated(Kind::Corridor, crate::commands::corridor_label(name, surfaces));
        }
        for _ in 0..self.section_views {
            sum.updated(Kind::SectionViews, "");
        }
        for _ in 0..self.volume_tables {
            sum.updated(Kind::VolumeTables, "");
        }
        for n in &self.mass_hauls {
            sum.updated(Kind::MassHaul, n);
        }
        for (name, reason) in &self.waiting {
            let why = match reason.strip_prefix("auto rebuild paused: ") {
                Some(r) => format!("auto rebuild paused: {r}; RD_AUTOREBUILD resumes"),
                None => format!("rebuild after save off: {reason}; RD_REBUILD rebuilds it"),
            };
            sum.out_of_date(Kind::Corridor, name, why);
        }
        for (name, why) in &self.failed {
            sum.failed(Kind::Corridor, name, why);
        }
        sum
    }
}

/// What to change for a corridor that did not build, from the engine's
/// reason.
pub(crate) fn hint(reason: &str) -> &'static str {
    let r = reason.to_lowercase();
    if r.contains("has no profile") {
        "pick a profile that exists: RD_CORRIDOR <alignment> NAME=<corridor> PROFILE=<profile>"
    } else if r.contains("old assembly") {
        "assign a composer copy: RD_COMPOSER → Assembly tab → Save to project, then RD_CORRIDOR … ASSEMBLY=<copy>"
    } else if r.contains("no assembly") {
        "save the assembly from RD_COMPOSER or pick another: RD_CORRIDOR … ASSEMBLY=<assembly>"
    } else if r.contains("no surface") {
        "pick a surface that exists: RD_CORRIDOR … SURF=<surface>"
    } else if r.contains("station") || r.contains("past the end") || r.contains("range") {
        "change its stations to fit the alignment: RD_CORRIDOR … FROM=<station> TO=<station> (or * for the whole alignment)"
    } else {
        "fix what the reason names, then run RD_CORRIDOR <alignment> NAME=<corridor>"
    }
}

/// Rebuild the corridors that are out of date and ticked, report the rest.
/// Returns what was done; the drawing and the project files are written
/// through `sender` and `project`.
pub(crate) fn run(sender: &Arc<dyn PluginRequestSender>, project: &Project) -> Result<Outcome, String> {
    let mut outcome = Outcome::default();
    // Intersections whose inputs changed (an assembly edit) rebuild first,
    // when one of their corridors rebuilds after a save: what they write
    // marks their corridors out of date for the loop below.
    let stale = project.core().rebuild_stale_intersections(&|c| civil_engine::update::corridor_rebuilds(&project.dir, c));
    outcome.intersections = stale.rebuilt.iter().map(|b| b.name.clone()).collect();
    outcome.intersections_waiting = stale.waiting;
    outcome.intersections_failed = stale.failed;
    outcome.culdesacs = stale.culdesacs_rebuilt.iter().map(|b| b.name.clone()).collect();
    outcome.culdesacs_waiting = stale.culdesacs_waiting;
    outcome.culdesacs_failed = stale.culdesacs_failed;
    // What they rebuilt is redrawn where it is drawn (curb returns, their
    // corner edges, bulbs), with the tied secondaries' profile views.
    let rebuilt: Vec<&civil_engine::intersection::Built> = stale.rebuilt.iter().chain(&stale.culdesacs_rebuilt).collect();
    if !rebuilt.is_empty() {
        let mut pieces: Vec<String> = Vec::new();
        for b in &rebuilt {
            for a in &b.alignments {
                if !pieces.iter().any(|q| q.eq_ignore_ascii_case(a)) {
                    pieces.push(a.clone());
                }
            }
        }
        let tied: Vec<String> = project
            .core()
            .intersections()
            .into_iter()
            .filter(|x| x.tie_profile.is_some() && stale.rebuilt.iter().any(|b| b.name.eq_ignore_ascii_case(&x.name)))
            .map(|x| x.secondary)
            .collect();
        let what = crate::history_watch::Redraw {
            alignments: pieces.clone(),
            profiles: tied,
            deleted: Vec::new(),
            renamed: Vec::new(),
            surfaces: Vec::new(),
            corridors: Vec::new(),
            networks: Vec::new(),
            label: "intersection rebuild".into(),
        };
        if let Err(e) = crate::history_watch::redraw(sender, project, &what) {
            crate::history_watch::push_output(sender.as_ref(), &format!("Civil-OCS: the rebuilt intersection pieces were not redrawn: {e}"));
        }
        outcome.pieces = pieces;
    }
    let states = corridor_state::out_of_date(&project.dir);
    let none = |v: &[(String, String)]| v.is_empty();
    if states.is_empty()
        && outcome.intersections.is_empty()
        && none(&outcome.intersections_waiting)
        && none(&outcome.intersections_failed)
        && outcome.culdesacs.is_empty()
        && none(&outcome.culdesacs_waiting)
        && none(&outcome.culdesacs_failed)
    {
        return Ok(outcome);
    }
    let corridors = project.corridors();
    let mut built: Vec<(CorridorData, Rebuilt)> = Vec::new();
    // The project's master switch (RD_AUTOREBUILD): paused, all wait.
    let auto_on = civil_engine::update::auto_rebuild_on(&project.dir);
    for state in states {
        let reason = state.out_of_date.clone().unwrap_or_default();
        // A corridor deleted since: nothing to rebuild or to keep marked.
        let Some(c) = corridors.iter().find(|c| c.name.eq_ignore_ascii_case(&state.name)) else {
            // A file that is there but cannot be read keeps its mark: it is
            // damaged, not deleted.
            if project.core().corridor_path(&state.name).is_file() {
                outcome.failed.push((state.name.clone(), "its corridor file cannot be read".into()));
            } else {
                let _ = corridor_state::clear_out_of_date(&project.dir, &state.name);
            }
            continue;
        };
        if !state.rebuild_after_save || !auto_on {
            outcome.waiting.push((c.name.clone(), if auto_on { reason } else { format!("auto rebuild paused: {reason}") }));
            continue;
        }
        match rebuild_corridor(project, c) {
            Ok(r) => built.push((c.clone(), r)),
            Err(why) => {
                // Keep it marked, with the newest reason.
                let _ = corridor_state::mark_out_of_date(&project.dir, &c.name, &format!("Rebuild failed: {why}"));
                outcome.failed.push((c.name.clone(), why));
            }
        }
    }

    let mut lines: Vec<String> = Vec::new();
    if !built.is_empty() {
        // One query for the fixed layers; a code's own layer (RD_CORRSTYLE)
        // is read by name.
        let corridor_layers = crate::corrstyle::project_layers(project);
        let corridor_layers: Vec<&str> = corridor_layers.iter().map(String::as_str).collect();
        let drawn_corridors = if corridor_layers.len() == crate::sview::CORRIDOR_LAYERS.len() {
            tagged_pattern(sender.as_ref(), "C-CORR*", &corridor_layers, "CORR")?
        } else {
            tagged(sender.as_ref(), &corridor_layers, "CORR")?
        };
        let drawn_surfaces = tagged(sender.as_ref(), &draw::SURFACE_LAYERS, "SURF")?;
        // Section views drawn here follow the corridors of their alignment.
        let drawn_views = tagged(sender.as_ref(), &crate::sview::SECTION_LAYERS, "SVIEW")?;
        // So do the volume tables drawn here with a record (B4); a table
        // drawn before the record existed is left as it is.
        let tables: Vec<crate::sview::VolumeTable> = project.volume_tables();
        let drawn_tables = if tables.is_empty() { HashMap::new() } else { tagged(sender.as_ref(), &[crate::sview::LAYER_TABLE], "VTABLE")? };
        let table_of = |c: &CorridorData| -> Vec<&crate::sview::VolumeTable> {
            tables.iter().filter(|t| t.corridor.eq_ignore_ascii_case(&c.name) && drawn_tables.contains_key(&t.key().to_lowercase())).collect()
        };
        // And the mass haul views drawn here.
        let hauls = project.mass_hauls();
        let drawn_hauls = if hauls.is_empty() { HashMap::new() } else { tagged(sender.as_ref(), &crate::masshaul::MASS_LAYERS, crate::masshaul::TAG_KIND)? };
        let haul_of = |c: &CorridorData| -> Vec<&crate::masshaul::MassHaulView> {
            hauls.iter().filter(|v| v.corridor.eq_ignore_ascii_case(&c.name) && drawn_hauls.contains_key(&v.name.to_lowercase())).collect()
        };
        // Nothing drawn here to replace: no undo step for a rebuild that
        // only wrote project files.
        let touches_drawing = built.iter().any(|(c, r)| {
            drawn_corridors.contains_key(&c.name.to_lowercase())
                || r.surfaces.iter().any(|s| drawn_surfaces.contains_key(&s.name.to_lowercase()))
                || drawn_views.keys().any(|k| view_of_alignment(k, &c.alignment))
                || !table_of(c).is_empty()
                || !haul_of(c).is_empty()
        });
        if touches_drawing {
            request(sender.as_ref(), PluginRequest::BeginUndoGroup { label: "Civil-OCS: rebuild corridors after save".into() })?;
        }
        let mut sent = crate::corrstyle::Sent::default();
        for (c, r) in &built {
            if let Err(e) = apply_one(sender, project, c, r, &drawn_corridors, &drawn_surfaces, &mut lines, &mut sent) {
                // Its project files may be half written: it stays marked.
                let _ = corridor_state::mark_out_of_date(&project.dir, &c.name, &format!("Rebuild failed: {e}"));
                outcome.failed.push((c.name.clone(), e.clone()));
                // The rest were not applied: say so, they stay marked.
                for (rest, _) in built.iter().skip_while(|(x, _)| x.name != c.name).skip(1) {
                    outcome.failed.push((rest.name.clone(), format!("not rebuilt: '{}' failed first ({e})", c.name)));
                }
                break;
            }
            outcome.rebuilt.push(c.name.clone());
        }
        if touches_drawing {
            let alignments: Vec<&str> = built.iter().filter(|(c, _)| outcome.rebuilt.contains(&c.name)).map(|(c, _)| c.alignment.as_str()).collect();
            outcome.section_views = redraw_section_views(sender, project, &alignments, &drawn_views, &mut lines);
            for (c, _) in built.iter().filter(|(c, _)| outcome.rebuilt.contains(&c.name)) {
                for t in table_of(c) {
                    outcome.volume_tables += redraw_volume_table(sender, project, t, &drawn_tables, &mut lines);
                }
                for v in haul_of(c) {
                    let Some(old) = drawn_hauls.get(&v.name.to_lowercase()) else { continue };
                    let result = crate::commands::recorded_mass_haul_entities(project, v).and_then(|entities| {
                        remove_entities(sender, old).and_then(|_| add_tagged(sender.as_ref(), entities, &Tag::bare(crate::masshaul::TAG_KIND, &v.name)).map(|_| ()))
                    });
                    match result {
                        Ok(()) => outcome.mass_hauls.push(v.name.clone()),
                        Err(e) => lines.push(format!("  Mass haul view '{}' not updated: {e}", v.name)),
                    }
                }
            }
        }
        for (c, r) in built.iter().filter(|(c, _)| outcome.rebuilt.contains(&c.name)) {
            outcome.surfaces.push((c.name.clone(), r.surfaces.len()));
        }
        if touches_drawing {
            // F2.3: the OUT OF DATE cues go with the rebuild's undo step.
            if let Err(e) = crate::stale_cue::sync_via(sender, project, false) {
                lines.push(format!("  The OUT OF DATE marks were not updated: {e}"));
            }
            // Close the group even after a failure, like the redraw does.
            let _ = request(sender.as_ref(), PluginRequest::EndUndoGroup);
            let _ = request(sender.as_ref(), PluginRequest::BumpGeometry);
            let _ = request(sender.as_ref(), PluginRequest::SetDirty);
        }
    }

    for line in lines {
        crate::history_watch::push_output(sender.as_ref(), &line);
    }
    // One line, in the same form every command ends with; a corridor that
    // did not build keeps its own error with what to change.
    let summary = outcome.summary();
    if !summary.is_empty() {
        let _ = request(sender.as_ref(), PluginRequest::PushInfo(crate::commands::say_the_buttons(&format!("Civil-OCS: after the save: {}", summary.line()))));
    }
    for (name, why) in &outcome.failed {
        let _ = request(
            sender.as_ref(),
            PluginRequest::PushError(format!(
                "Civil-OCS: corridor '{name}' was NOT rebuilt and keeps its old geometry: {why}. To change: {}. It stays marked out of date.",
                hint(why)
            )),
        );
    }
    Ok(outcome)
}

/// Whether a drawn section view's tag name ("alignment/group", lowercased)
/// belongs to `alignment`.
fn view_of_alignment(key: &str, alignment: &str) -> bool {
    key.split_once('/').is_some_and(|(a, _)| a == alignment.to_lowercase())
}

/// Redraw the section views drawn here whose alignment has a rebuilt
/// corridor (their design lines come from the corridor). Views that are not
/// drawn stay undrawn; one that fails to build keeps what is drawn, with a
/// line saying so.
pub(crate) fn redraw_section_views(
    sender: &Arc<dyn PluginRequestSender>,
    project: &Project,
    alignments: &[&str],
    drawn: &HashMap<String, Vec<Handle>>,
    lines: &mut Vec<String>,
) -> usize {
    let mut redrawn = 0;
    for v in project.section_views() {
        if !alignments.iter().any(|a| a.eq_ignore_ascii_case(&v.alignment)) {
            continue;
        }
        let key = format!("{}/{}", v.alignment, v.group).to_lowercase();
        let Some(old) = drawn.get(&key) else { continue };
        let entities = project
            .alignment(&v.alignment)
            .and_then(|d| civil_engine::alignment::Alignment::new(&d).map_err(|e| e.to_string()))
            .and_then(|a| {
                let g = project.sample_groups(&v.alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&v.group)).ok_or("the sample line group is gone")?;
                // Projected drawing objects (RD_SECTIONPROJECT OBJ=) are
                // read through the sender; one that can't be read is skipped.
                let found = |hs: &[String]| -> Vec<EntityType> {
                    let handles: Vec<Handle> = hs.iter().filter_map(|h| u64::from_str_radix(h, 16).ok()).map(Handle::from).collect();
                    match request(sender.as_ref(), PluginRequest::GetEntitiesBatch { handles }) {
                        Ok(PluginResponse::GetEntitiesBatchResult(Ok(es))) => es.into_iter().flatten().collect(),
                        _ => Vec::new(),
                    }
                };
                section_view_entities(project, &a, &g, &found)
            });
        let result = match entities {
            Ok(Some(entities)) => remove_entities(sender, old).and_then(|_| add_tagged(sender.as_ref(), entities, &Tag::section_views(&v.alignment, &v.group)).map(|_| ())),
            Ok(None) => continue,
            Err(e) => Err(e),
        };
        match result {
            Ok(()) => redrawn += 1,
            Err(e) => lines.push(format!("  Sections of '{}/{}' not updated: {e}", v.alignment, v.group)),
        }
    }
    redrawn
}

/// Redraw one recorded volume table drawn here from the rebuilt corridor,
/// in the run's undo group. One that fails keeps what is drawn, with a line
/// saying so.
fn redraw_volume_table(
    sender: &Arc<dyn PluginRequestSender>,
    project: &Project,
    t: &crate::sview::VolumeTable,
    drawn: &HashMap<String, Vec<Handle>>,
    lines: &mut Vec<String>,
) -> usize {
    let Some(old) = drawn.get(&t.key().to_lowercase()) else { return 0 };
    let result = crate::commands::recorded_volume_table_entities(project, t)
        .and_then(|entities| remove_entities(sender, old).and_then(|_| add_tagged(sender.as_ref(), entities, &Tag::bare("VTABLE", &t.key())).map(|_| ())));
    match result {
        Ok(()) => 1,
        Err(e) => {
            lines.push(format!("  Volume table '{}' not updated: {e}", t.key()));
            0
        }
    }
}

/// Write one rebuilt corridor: its surfaces' files, its drawing and its
/// surfaces' drawings where they are drawn here, then clear its mark.
fn apply_one(
    sender: &Arc<dyn PluginRequestSender>,
    project: &Project,
    c: &CorridorData,
    r: &Rebuilt,
    drawn_corridors: &HashMap<String, Vec<Handle>>,
    drawn_surfaces: &HashMap<String, Vec<Handle>>,
    lines: &mut Vec<String>,
    sent: &mut crate::corrstyle::Sent,
) -> Result<(), String> {
    for s in &r.surfaces {
        project.save_surface(s)?;
    }
    lines.extend(r.lines.iter().cloned());
    if let Some(old) = drawn_corridors.get(&c.name.to_lowercase()) {
        remove_entities(sender, old)?;
        let drawing = crate::corrstyle::corridor_drawing(&r.sections, &crate::corrstyle::DrawStyle::of(project, c));
        crate::corrstyle::ensure_sent(sender.as_ref(), &drawing, sent);
        add_tagged(sender.as_ref(), drawing.entities, &Tag::corridor(&c.name))?;
    }
    for s in &r.surfaces {
        if let Some(old) = drawn_surfaces.get(&s.name.to_lowercase()) {
            remove_entities(sender, old)?;
            let (entities, out) = surface_drawing(project, s);
            lines.extend(out);
            add_tagged(sender.as_ref(), entities, &Tag::surface(&s.name))?;
        }
    }
    r.save_rme(project);
    corridor_state::clear_out_of_date(&project.dir, &c.name)
}

/// The drawing's entities on `layers` that carry a `kind` tag, by lowercased
/// tag name.
pub(crate) fn tagged(sender: &dyn PluginRequestSender, layers: &[&str], kind: &str) -> Result<HashMap<String, Vec<Handle>>, String> {
    let mut out: HashMap<String, Vec<Handle>> = HashMap::new();
    for layer in layers {
        for entity in query_civil(sender, layer)? {
            let Some(record) = entity.common().extended_data.get_record(draw::XDATA_APP) else { continue };
            let Some(tag) = Tag::from_record(record) else { continue };
            if tag.kind == kind {
                out.entry(tag.name.to_lowercase()).or_default().push(entity.common().handle);
            }
        }
    }
    Ok(out)
}

/// Every `CIVIL` entity on the corridor layers `layers`, layer by layer in
/// their order: one host query for the fixed corridor layers
/// ([`crate::corrstyle::CORR_FAMILY`], filtered to `layers` here) and one
/// for each layer outside that family (a code's own). A query per layer was
/// six host requests or more for every declaration of the grips, each
/// about 100 ms while the host is idle (`docs/perf-large-corridor.md`).
pub(crate) fn on_corridor_layers(sender: &dyn PluginRequestSender, layers: &[&str]) -> Result<Vec<EntityType>, String> {
    let family = crate::corrstyle::CORR_FAMILY;
    let prefix = family.trim_end_matches('*').to_ascii_uppercase();
    let in_family = |l: &str| l.to_ascii_uppercase().starts_with(&prefix);
    let at = |e: &EntityType| layers.iter().position(|l| l.eq_ignore_ascii_case(&e.common().layer));
    let mut found: Vec<(usize, EntityType)> = Vec::new();
    if layers.iter().filter(|l| in_family(l)).count() >= 2 {
        found.extend(query_civil(sender, family)?.into_iter().filter_map(|e| Some((at(&e)?, e))));
    } else {
        for layer in layers.iter().filter(|l| in_family(l)) {
            found.extend(query_civil(sender, layer)?.into_iter().filter_map(|e| Some((at(&e)?, e))));
        }
    }
    for layer in layers.iter().filter(|l| !in_family(l)) {
        found.extend(query_civil(sender, layer)?.into_iter().filter_map(|e| Some((at(&e)?, e))));
    }
    found.sort_by_key(|f| f.0);
    Ok(found.into_iter().map(|f| f.1).collect())
}

/// [`tagged`] with a single host query on a layer pattern (`C-ALIGN*`, the
/// host's own wildcard), filtering the exact `layers` here. The host answers
/// each request on a tick of about 100 ms when idle, so this is one tick where
/// [`tagged`] takes one per layer (#2272). The pattern keeps the read to those
/// layers: a drawn surface's tagged lines (tens of thousands, one 10k page
/// each) are never read (#2282).
pub(crate) fn tagged_pattern(sender: &dyn PluginRequestSender, pattern: &str, layers: &[&str], kind: &str) -> Result<HashMap<String, Vec<Handle>>, String> {
    let mut out: HashMap<String, Vec<Handle>> = HashMap::new();
    for entity in crate::history_watch::query_civil(sender, pattern)? {
        let common = entity.common();
        if !layers.iter().any(|l| l.eq_ignore_ascii_case(&common.layer)) {
            continue;
        }
        let Some(record) = common.extended_data.get_record(draw::XDATA_APP) else { continue };
        let Some(tag) = Tag::from_record(record) else { continue };
        if tag.kind == kind {
            out.entry(tag.name.to_lowercase()).or_default().push(common.handle);
        }
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::corridor::Assembly;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::Point;
    use ocs_plugin_api::host::codec::entities::Line;
    use ocs_plugin_api::host::codec::types::Vector3;
    use ocs_plugin_api::host::{EntityPage, EntityType, ExtendedDataRecord, PluginRequestError, XDataValue};
    use ocs_plugin_api::ipc::protocol::PluginResponse;

    /// The run's one line, in the form every command ends with.
    #[test]
    fn the_outcome_reads_as_the_one_update_line() {
        let outcome = Outcome {
            rebuilt: vec!["Main Road".into()],
            failed: vec![("Broken".into(), "has no profile 'FG'".into())],
            waiting: vec![("Side Road".into(), "Alignment 'Side' was saved".into())],
            surfaces: vec![("Main Road".into(), 1)],
            section_views: 34,
            volume_tables: 1,
            mass_hauls: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            outcome.summary().line(),
            "Updated: corridor Main Road (+1 surface), 34 section views, 1 volume table; out of date: corridor Side Road (rebuild after save off: Alignment 'Side' was saved; RD_REBUILD rebuilds it); failed: corridor Broken (has no profile 'FG')."
        );
        let outcome = Outcome { intersections: vec!["Intersection 1".into()], intersections_waiting: vec![("X".into(), "An assembly changed".into())], ..Default::default() };
        let line = outcome.summary().line();
        assert!(line.contains("intersection Intersection 1") && line.contains("RD_INTERSECTION REBUILD rebuilds it"), "{line}");
        assert!(Outcome::default().summary().is_empty(), "nothing to say, no line");
    }

    /// A sender that records every request; `entities` answers layer queries.
    struct Fake {
        log: Mutex<Vec<PluginRequest>>,
        entities: HashMap<String, Vec<EntityType>>,
        next_handle: AtomicU64,
    }

    impl Fake {
        fn new() -> Self {
            Self { log: Mutex::new(Vec::new()), entities: HashMap::new(), next_handle: AtomicU64::new(100) }
        }
    }

    impl PluginRequestSender for Fake {
        fn request(&self, req: PluginRequest) -> Result<PluginResponse, PluginRequestError> {
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = query["layer"].as_str().unwrap_or_default();
                    let entities = match layer.strip_suffix('*') {
                        Some(prefix) => self.entities.iter().filter(|(k, _)| k.starts_with(prefix)).flat_map(|(_, v)| v.clone()).collect(),
                        None => self.entities.get(layer).cloned().unwrap_or_default(),
                    };
                    PluginResponse::EntityPage(Ok(EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(entities) => {
                    PluginResponse::Handles((0..entities.len()).map(|_| Handle::new(self.next_handle.fetch_add(1, Ordering::Relaxed))).collect())
                }
                PluginRequest::RemoveEntity { .. } => PluginResponse::Bool(true),
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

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

    /// A project with alignment `Main` (0 to `len`), design profile `FG`,
    /// composer copy `Road`, corridor `Main Road` and a corridor surface on
    /// it.
    fn project(tag: &str, len: f64) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(len, 12.0)],
            ..Default::default()
        })
        .unwrap();
        crate::project::tests::save_composer_copy(&p, "Road");
        p.save_corridor(&CorridorData {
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
        })
        .unwrap();
        p
    }

    fn run_with(fake: Fake, p: &Project) -> (Outcome, Arc<Fake>) {
        let fake = Arc::new(fake);
        let sender: Arc<dyn PluginRequestSender> = fake.clone();
        (run(&sender, p).unwrap(), fake)
    }

    fn texts(fake: &Fake) -> Vec<String> {
        fake.log
            .lock()
            .unwrap()
            .iter()
            .filter_map(|r| match r {
                PluginRequest::PushInfo(t) | PluginRequest::PushError(t) | PluginRequest::PushOutput(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn nothing_out_of_date_does_nothing() {
        let p = project("cw-none", 100.0);
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome, Outcome::default());
        assert!(fake.log.lock().unwrap().is_empty(), "no host call at all");
    }

    #[test]
    fn every_alignment_layer_matches_the_grip_query_pattern() {
        assert!(draw::ALIGN_LAYERS.iter().all(|l| l.starts_with("C-ALIGN")));
    }

    #[test]
    fn tagged_pattern_is_one_query_that_never_reads_other_layers() {
        let mut fake = Fake::new();
        fake.entities.entry("C-A".into()).or_default().push(tagged_line(1, "C-A", ("ALIGN", "Main")));
        fake.entities.entry("C-A-PI".into()).or_default().push(tagged_line(2, "c-a-pi", ("ALIGN", "Main")));
        fake.entities.entry("C-A-OTHER".into()).or_default().push(tagged_line(3, "C-A-OTHER", ("ALIGN", "Main")));
        fake.entities.entry("C-A".into()).or_default().push(tagged_line(4, "C-A", ("SURF", "Main")));
        // A surface's many tagged lines sit on layers the pattern doesn't match.
        for h in 10..60 {
            fake.entities.entry("C-TIN".into()).or_default().push(tagged_line(h, "C-TIN", ("SURF", "Big")));
        }
        let found = tagged_pattern(&fake, "C-A*", &["C-A", "C-A-PI"], "ALIGN").unwrap();
        let mut handles: Vec<u64> = found["main"].iter().map(|h| u64::from(*h)).collect();
        handles.sort();
        assert_eq!(handles, [1, 2]); // other layers and other kinds are left out
        let log = fake.log.lock().unwrap();
        assert_eq!(log.len(), 1); // one request, not one per layer
        let PluginRequest::QueryEntities { query } = &log[0] else { panic!("not a query") };
        assert!(query.contains("C-A*"), "{query}");
    }

    #[test]
    fn a_ticked_corridor_is_rebuilt_in_one_undo_group_and_unmarked() {
        let p = project("cw-rebuild", 100.0);
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
        let mut fake = Fake::new();
        for h in [7, 8, 9] {
            fake.entities.entry(crate::sview::LAYER_CORR_FEAT.into()).or_default().push(tagged_line(h, crate::sview::LAYER_CORR_FEAT, ("CORR", "Main Road")));
        }
        // Another corridor's drawing is not touched.
        fake.entities.entry(crate::sview::LAYER_CORR_FEAT.into()).or_default().push(tagged_line(50, crate::sview::LAYER_CORR_FEAT, ("CORR", "Other")));
        let (outcome, fake) = run_with(fake, &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert!(outcome.failed.is_empty() && outcome.waiting.is_empty());
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date, None, "the mark is cleared");

        let log = fake.log.lock().unwrap();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
        let begin = pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("an undo group");
        let end = pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        let added = pos(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the corridor is drawn again");
        for h in [7, 8, 9] {
            let removed = pos(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(h))).expect("old entity removed");
            assert!(begin < removed && removed < added && added < end);
        }
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(50))), "another corridor's entities stay");
        drop(log);
        assert!(texts(&fake).iter().any(|t| t.contains("after the save: Updated: corridor Main Road")), "{:?}", texts(&fake));
    }

    #[test]
    fn a_corridor_not_drawn_here_is_rebuilt_without_an_undo_step() {
        let p = project("cw-undrawn", 100.0);
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "x").unwrap();
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date, None);
        assert!(!fake.log.lock().unwrap().iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. } | PluginRequest::AddEntities(_))), "nothing drawn, nothing added");
    }

    #[test]
    fn a_corridor_surface_follows_and_is_redrawn_where_it_is_drawn() {
        let p = project("cw-surface", 100.0);
        let c = p.corridors().remove(0);
        let first = rebuild_corridor(&p, &c).unwrap();
        // The surface exists as the command makes it.
        let tin = civil_engine::corridor::surface(&first.sections).unwrap();
        let before = tin.triangles.len();
        p.save_surface(&civil_engine::surface::SurfaceData {
            name: "Main Road Top".into(),
            desc: None,
            definition: civil_engine::surface::Definition::Corridor { corridor: "Main Road".into(), code: None, boundary: None, overhang: None },
            style: Default::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin,
        })
        .unwrap();
        // The corridor is stationed to a shorter span, then the save marks it.
        p.save_corridor(&CorridorData { end: Some(50.0), ..c }).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Profile 'FG' on 'Main' was saved").unwrap();
        let mut fake = Fake::new();
        fake.entities.entry(draw::LAYER_TOPO_TIN.into()).or_default().push(tagged_line(31, draw::LAYER_TOPO_TIN, ("SURF", "Main Road Top")));
        let (outcome, fake) = run_with(fake, &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        let after = p.surface_tin("Main Road Top").unwrap().triangles.len();
        assert!(after < before, "the surface follows the shorter corridor: {before} -> {after}");
        let log = fake.log.lock().unwrap();
        assert!(log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(31))), "its old drawing is replaced");
        assert!(log.iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. })), "inside an undo group");
    }

    /// The project of [`project`], with a 3.5 m lane / 1.5 m shoulder,
    /// 0.3 m deep composer copy, so the corridor has a DATUM link and a top.
    fn depth_project(tag: &str, len: f64) -> Project {
        let p = project(tag, len);
        crate::project::tests::save_road_copy(&p, "Road", 0.3);
        p
    }

    fn datum_surface(tin: civil_engine::surface::Tin) -> civil_engine::surface::SurfaceData {
        civil_engine::surface::SurfaceData {
            name: "Main Road DATUM".into(),
            desc: None,
            definition: civil_engine::surface::Definition::Corridor { corridor: "Main Road".into(), code: Some("DATUM".into()), boundary: None, overhang: None },
            style: Default::default(),
            edits: Vec::new(),
            boundaries: Vec::new(),
            base: None,
            tin,
        }
    }

    /// A surface on a link code follows the rebuild of that code, not the
    /// top: its elevations are the pavement bottom.
    #[test]
    fn a_corridor_surface_on_a_link_code_follows_that_code() {
        let p = depth_project("cw-code-surface", 100.0);
        let c = p.corridors().remove(0);
        let first = rebuild_corridor(&p, &c).unwrap();
        let tin = civil_engine::corridor::code_surface(&first.sections, "DATUM").unwrap();
        let before = tin.triangles.len();
        p.save_surface(&datum_surface(tin)).unwrap();
        // The corridor is stationed to a shorter span, then the save marks it.
        p.save_corridor(&CorridorData { end: Some(50.0), ..c }).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Profile 'FG' on 'Main' was saved").unwrap();
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        let after = p.surface_stored("Main Road DATUM").unwrap();
        assert!(after.tin.triangles.len() < before, "the surface follows the shorter corridor: {before} -> {}", after.tin.triangles.len());
        // At station 25 the grade is 10.5; the pavement bottom is 0.3 under it.
        let z = after.tin.elevation_at(Point::new(0.0, 25.0)).unwrap();
        assert!((z - 10.2).abs() < 1e-9, "{z}");
    }

    /// A code the rebuilt corridor no longer places keeps the old surface,
    /// untouched, and says why.
    #[test]
    fn a_code_gone_after_a_rebuild_keeps_the_old_surface_and_says_why() {
        let p = depth_project("cw-code-gone", 100.0);
        let c = p.corridors().remove(0);
        let first = rebuild_corridor(&p, &c).unwrap();
        let tin = civil_engine::corridor::code_surface(&first.sections, "DATUM").unwrap();
        let old = tin.vertices.clone();
        p.save_surface(&datum_surface(tin)).unwrap();
        assert_eq!(old.len(), 33, "11 stations × 3 datum points");
        // Its file, as written.
        let datum_file = || {
            std::fs::read_dir(p.dir.join("surface"))
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .find(|path| path.file_name().unwrap().to_string_lossy().contains("DATUM"))
                .expect("the datum surface's file")
        };
        let before = std::fs::read(datum_file()).unwrap();
        // A new composer copy with no datum link: every link is TOP.
        crate::project::tests::save_composer_copy(&p, "Road");
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Assembly 'Road' was saved").unwrap();
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert_eq!(std::fs::read(datum_file()).unwrap(), before, "it keeps the old surface's file");
        let msgs = texts(&fake);
        assert!(
            msgs.iter().any(|t| t.contains("link code 'DATUM' is gone from corridor 'Main Road'") && t.contains("keeps its old surface")),
            "{msgs:?}"
        );
    }

    #[test]
    fn a_failed_rebuild_keeps_the_old_corridor_and_says_why_and_what_to_change() {
        let p = project("cw-fail", 100.0);
        let c = p.corridors().remove(0);
        // A stored To past an alignment that is then shortened.
        p.save_corridor(&CorridorData { end: Some(90.0), ..c }).unwrap();
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 40.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
        let mut fake = Fake::new();
        fake.entities.entry(crate::sview::LAYER_CORR_FEAT.into()).or_default().push(tagged_line(7, crate::sview::LAYER_CORR_FEAT, ("CORR", "Main Road")));
        let (outcome, fake) = run_with(fake, &p);
        assert!(outcome.rebuilt.is_empty());
        assert_eq!(outcome.failed.len(), 1);
        assert!(outcome.failed[0].1.contains("past the end"), "{:?}", outcome.failed);
        let state = corridor_state::read(&p.dir, "Main Road");
        assert!(state.out_of_date.as_deref().is_some_and(|r| r.starts_with("Rebuild failed:")), "{state:?}");
        let log = fake.log.lock().unwrap();
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { .. } | PluginRequest::AddEntities(_) | PluginRequest::BeginUndoGroup { .. })), "the old drawing is untouched");
        drop(log);
        let msgs = texts(&fake);
        let m = msgs.iter().find(|t| t.contains("NOT rebuilt")).expect("an error message");
        assert!(m.contains("past the end") && m.contains("FROM=") && m.contains("TO="), "{m}");
        assert!(p.corridors()[0].end == Some(90.0), "the corridor's own file is not changed");
    }

    #[test]
    fn an_unticked_corridor_stays_marked_and_ocs_says_so() {
        let p = project("cw-unticked", 100.0);
        corridor_state::set_rebuild_after_save(&p.dir, "Main Road", false).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert!(outcome.rebuilt.is_empty() && outcome.failed.is_empty());
        assert_eq!(outcome.waiting.len(), 1);
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date.as_deref(), Some("Alignment 'Main' was saved"));
        assert!(fake.log.lock().unwrap().iter().all(|r| matches!(r, PluginRequest::PushInfo(_))), "only a message");
        assert!(texts(&fake).iter().any(|t| t.contains("Out of date: corridor Main Road (rebuild after save off") && t.contains("Rebuild Out of Date rebuilds it") && !t.contains("RD_")), "{:?}", texts(&fake));
    }

    #[test]
    fn a_paused_project_keeps_a_ticked_corridor_marked() {
        let p = project("cw-paused", 100.0);
        civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert!(outcome.rebuilt.is_empty() && outcome.failed.is_empty());
        assert_eq!(outcome.waiting.len(), 1);
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date.as_deref(), Some("Alignment 'Main' was saved"));
        assert!(fake.log.lock().unwrap().iter().all(|r| matches!(r, PluginRequest::PushInfo(_))), "only a message");
        assert!(texts(&fake).iter().any(|t| t.contains(&crate::commands::say_the_buttons("Out of date: corridor Main Road (auto rebuild paused: Alignment 'Main' was saved; RD_AUTOREBUILD resumes)")) && !t.contains("RD_")), "{:?}", texts(&fake));
    }

    /// Review of F2.3, the watcher's cue sync: nothing out of date and no
    /// cue is one drawing read and no undo step; a drawn corridor a paused
    /// save marked gets its cue inside one step; a cue whose corridor is up
    /// to date again is removed inside one.
    #[test]
    fn the_watcher_cue_sync_is_one_read_when_idle_and_one_undo_step_when_not() {
        let p = project("cw-cue", 100.0);
        let via = |fake: Fake| {
            let fake = Arc::new(fake);
            let sender: Arc<dyn PluginRequestSender> = fake.clone();
            let changed = crate::stale_cue::sync_via(&sender, &p, true).unwrap();
            let log: Vec<PluginRequest> = std::mem::take(&mut *fake.log.lock().unwrap());
            (changed, log)
        };
        let grouped = |log: &[PluginRequest], edit: &dyn Fn(&PluginRequest) -> bool| {
            let at = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
            let (begin, end, edit) = (at(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })), at(&|r| matches!(r, PluginRequest::EndUndoGroup)), at(edit));
            matches!((begin, edit, end), (Some(b), Some(x), Some(e)) if b < x && x < e)
        };
        let (changed, log) = via(Fake::new());
        assert!(!changed);
        assert!(matches!(log.as_slice(), [PluginRequest::QueryEntities { .. }]), "idle: only the cue layer is read: {log:?}");

        civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
        // Not drawn here: no cue, no step.
        let (changed, log) = via(Fake::new());
        assert!(!changed && log.iter().all(|r| matches!(r, PluginRequest::QueryEntities { .. })), "{log:?}");
        let mut drawn = Fake::new();
        drawn.entities.insert(crate::sview::LAYER_CORR_SECT.into(), vec![tagged_line(1, crate::sview::LAYER_CORR_SECT, ("CORR", "Main Road"))]);
        let (changed, log) = via(drawn);
        assert!(changed);
        assert!(grouped(&log, &|r| matches!(r, PluginRequest::AddEntities(e) if matches!(e.as_slice(), [EntityType::Text(t)] if t.value == crate::stale_cue::CUE_TEXT))), "{log:?}");

        // Rebuilt since: the cue goes, in a step.
        corridor_state::clear_out_of_date(&p.dir, "Main Road").unwrap();
        let mut cued = Fake::new();
        cued.entities.insert(crate::stale_cue::LAYER_STALE.into(), vec![tagged_line(7, crate::stale_cue::LAYER_STALE, ("CORR", "Main Road"))]);
        let (changed, log) = via(cued);
        assert!(changed);
        assert!(grouped(&log, &|r| matches!(r, PluginRequest::RemoveEntity { .. })), "{log:?}");
    }

    /// An assembly edit leaves an intersection out of date: the scan after
    /// the save rebuilds it, then its corridors with the rest; with every
    /// corridor of it unticked it waits, and OCS says so.
    #[test]
    fn an_out_of_date_intersection_is_rebuilt_before_its_corridors() {
        let p = crate::project::tests::temp_project("cw-intersection");
        let core = p.core();
        core.copy_library_assembly(&p.dir.join("no-library"), "Basic Road").unwrap();
        for (n, a, [p0, p1]) in [("Main Road", "Main", [(0.0, 0.0), (0.0, 200.0)]), ("Side Road", "Side", [(-100.0, 100.0), (100.0, 100.0)])] {
            let pis = vec![Pi::new(Point::new(p0.0, p0.1), None), Pi::new(Point::new(p1.0, p1.1), None)];
            p.save_alignment(&AlignmentData { name: Some(a.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
            p.save_profile(&ProfileData { name: "FG".into(), alignment: a.into(), pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(200.0, 12.0)], ..Default::default() }).unwrap();
            p.save_corridor(&CorridorData {
                name: n.into(),
                alignment: a.into(),
                profile: "FG".into(),
                assembly: "Basic Road".into(),
                surface: None,
                start: None,
                end: None,
                frequency: 10.0,
                targets: vec![],
                elevation_targets: vec![],
                regions: vec![],
                slots: Default::default(),
                curve_frequency: None,
            })
            .unwrap();
        }
        core.create_intersection(&civil_engine::intersection::IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), radius: 10.0, ..Default::default() }).unwrap();
        for s in corridor_state::out_of_date(&p.dir) {
            corridor_state::clear_out_of_date(&p.dir, &s.name).unwrap();
        }
        let (mut file, _) = core.load_assembly_copy("Basic Road").unwrap();
        file.pieces[0].values.push(civil_engine::subassembly::Parameter::new("Width".to_owned(), civil_engine::subassembly::ParameterValue::Number(4.0)));
        core.save_derived_assembly(&file).unwrap();
        // Every corridor of it unticked: it waits.
        let names: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        for n in &names {
            corridor_state::set_rebuild_after_save(&p.dir, n, false).unwrap();
        }
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.intersections_waiting.len(), 1, "{outcome:?}");
        assert!(texts(&fake).iter().any(|t| t.contains("intersection Intersection 1") && t.contains(&crate::commands::say_the_buttons("RD_INTERSECTION REBUILD rebuilds it")) && !t.contains("RD_")), "{:?}", texts(&fake));
        // The secondary's corridor ticked: the intersection rebuilds, and
        // its ticked corridor with it.
        corridor_state::set_rebuild_after_save(&p.dir, "Side Road", true).unwrap();
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome.intersections, ["Intersection 1"], "{outcome:?}");
        assert!(outcome.rebuilt.iter().any(|n| n == "Side Road"), "{outcome:?}");
        assert!(outcome.waiting.iter().any(|(n, _)| n == "Main Road"), "unticked: marked, not rebuilt: {outcome:?}");
        let x = core.intersections().remove(0);
        assert!((x.secondary_edges.right - 4.0).abs() < 1e-9);
        assert_eq!(core.intersection_out_of_date(&x), None);
        // Its curb returns go to the drawing's redraw.
        assert!(x.returns.iter().all(|r| outcome.pieces.iter().any(|q| q == &r.alignment)), "{:?}", outcome.pieces);
    }

    /// A cul-de-sac goes out of date by hash too, waits while its corridors
    /// are unticked, and rebuilds (its bulb redrawn) when one is ticked.
    #[test]
    fn an_out_of_date_culdesac_is_rebuilt_before_its_corridors() {
        let p = crate::project::tests::temp_project("cw-culdesac");
        let core = p.core();
        core.copy_library_assembly(&p.dir.join("no-library"), "Basic Road").unwrap();
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 200.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(200.0, 12.0)], ..Default::default() }).unwrap();
        p.save_corridor(&CorridorData {
            name: "Main Road".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Basic Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        core.create_culdesac(&civil_engine::intersection::CulDeSacRequest { alignment: "Main".into(), radius: 12.0, return_radius: 8.0, ..Default::default() }).unwrap();
        for s in corridor_state::out_of_date(&p.dir) {
            corridor_state::clear_out_of_date(&p.dir, &s.name).unwrap();
        }
        let x = core.culdesacs().remove(0);
        assert_eq!(core.culdesac_out_of_date(&x), None);
        let (mut file, _) = core.load_assembly_copy("Basic Road").unwrap();
        file.pieces[0].values.push(civil_engine::subassembly::Parameter::new("Width".to_owned(), civil_engine::subassembly::ParameterValue::Number(4.0)));
        core.save_derived_assembly(&file).unwrap();
        let x = core.culdesacs().remove(0);
        assert!(core.culdesac_out_of_date(&x).is_some_and(|w| w.contains("changed")));
        for n in p.corridors().into_iter().map(|c| c.name) {
            corridor_state::set_rebuild_after_save(&p.dir, &n, false).unwrap();
        }
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.culdesacs_waiting.len(), 1, "{outcome:?}");
        assert!(texts(&fake).iter().any(|t| t.contains("cul-de-sac Cul-de-sac 1") && t.contains("RD_CULDESAC REBUILD")), "{:?}", texts(&fake));
        corridor_state::set_rebuild_after_save(&p.dir, "Main Road", true).unwrap();
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome.culdesacs, ["Cul-de-sac 1"], "{outcome:?}");
        assert!(outcome.pieces.iter().any(|q| q == &x.loop_alignment), "{:?}", outcome.pieces);
        let x = core.culdesacs().remove(0);
        assert_eq!(core.culdesac_out_of_date(&x), None);
    }

    #[test]
    fn a_corridor_deleted_since_the_mark_is_dropped() {
        let p = project("cw-gone", 100.0);
        corridor_state::mark_out_of_date(&p.dir, "Ghost", "x").unwrap();
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome, Outcome::default());
        assert!(corridor_state::out_of_date(&p.dir).is_empty());
    }

    /// A corridor file that cannot be read is damaged, not deleted: its mark
    /// stays and OCS says why.
    #[test]
    fn a_damaged_corridor_file_keeps_its_mark() {
        let p = project("cw-damaged", 100.0);
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "x").unwrap();
        std::fs::write(p.core().corridor_path("Main Road"), b"{ not json").unwrap();
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.failed.len(), 1, "{outcome:?}");
        assert_eq!(corridor_state::out_of_date(&p.dir).len(), 1, "the mark stays");
        assert!(texts(&fake).iter().any(|t| t.contains("Main Road") && t.contains("cannot be read")), "{:?}", texts(&fake));
        std::fs::remove_dir_all(p.dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_restore_marks_the_corridor_and_the_watcher_rebuilds_it_like_after_a_save() {
        let p = project("cw-restore", 100.0);
        // A save shortens 'Main'; the watcher has seen it and rebuilt.
        let mut shorter = p.alignment("Main").unwrap();
        shorter.coord_geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 60.0), None)]).unwrap();
        let save = civil_engine::history::apply(&p.core(), "Main", &shorter, "Alignment save").unwrap().save;
        let mut watch = crate::history_watch::Watch::new();
        assert!(watch.poll(Some(&p.dir)).is_none());
        assert!(watch.take_scan());
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date, None);

        // Restore puts the long alignment back: the corridor is marked, and
        // the next scan rebuilds it (its tick defaults to on).
        civil_engine::history::restore(&p.core(), &save.id).unwrap();
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date.as_deref(), Some("Restore of Alignment save"));
        let _ = watch.poll(Some(&p.dir));
        assert!(watch.take_scan(), "the finished Restore entry calls for a scan");
        let (outcome, _) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert_eq!(corridor_state::read(&p.dir, "Main Road").out_of_date, None);
    }

    #[test]
    fn hints_name_what_to_change() {
        assert!(hint("'Main' has no profile 'FG'").contains("PROFILE="));
        assert!(hint("No assembly 'Road' (save it from RD_COMPOSER)").contains("ASSEMBLY"));
        assert!(hint("No surface 'EG'").contains("SURF="));
        assert!(hint("Station 90 is past the end of the alignment's geometry (40)").contains("FROM="));
        assert!(hint("something else").contains("RD_CORRIDOR"));
    }

    fn widest(sections: &[civil_engine::corridor::CorridorSection]) -> f64 {
        sections.iter().flat_map(|s| civil_engine::corridor::top_line(s)).map(|(x, _)| x).fold(f64::MIN, f64::max)
    }

    #[test]
    fn a_corridor_builds_from_a_composer_copy_and_a_slot_changes_a_width() {
        let p = project("cw-composer", 100.0);
        crate::project::tests::save_composer_copy(&p, "Lane Road");
        let mut c = p.corridors().remove(0);
        c.assembly = "Lane Road".into();
        let plain = rebuild_corridor(&p, &c).unwrap();
        assert!((widest(&plain.sections) - 3.5).abs() < 1e-6, "{}", widest(&plain.sections));

        // The Edge slot follows an alignment 5 m to the right of Main.
        let pis = vec![Pi::new(Point::new(-5.0, 0.0), None), Pi::new(Point::new(-5.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Edge".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        c.slots = civil_engine::corridor_slots::SlotMap {
            ranges: vec![civil_engine::corridor_slots::SlotRange {
                piece: 1,
                slot: "Edge".into(),
                mirrored: false,
                start: 0.0,
                end: 100.0,
                line: civil_engine::corridor_slots::SlotLine::Alignment { alignment: "Edge".into() },
            }],
        };
        let slotted = rebuild_corridor(&p, &c).unwrap();
        assert!((widest(&slotted.sections) - 5.0).abs() < 1e-6, "{}", widest(&slotted.sections));
    }

    /// An old assembly file that shares a composer copy's name changes
    /// nothing: the copy is built and only copies are listed.
    #[test]
    fn an_old_assembly_file_does_not_shadow_a_composer_copy() {
        let p = project("cw-shadow", 100.0);
        // `project` saves the composer copy; add the old assembly file with
        // its name, as a project from before the composer would have.
        let old = Assembly::basic("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0);
        std::fs::create_dir_all(p.dir.join("assembly")).unwrap();
        std::fs::write(p.dir.join("assembly").join("Road.json"), serde_json::to_string(&old).unwrap()).unwrap();
        assert_eq!(crate::commands::corridor_assembly_names(&p), ["Road"]);
        let c = p.corridors().remove(0);
        let built = rebuild_corridor(&p, &c).unwrap();
        assert!((widest(&built.sections) - 3.5).abs() < 1e-6, "the composer lane (3.5 m, no shoulder), not the old road");
    }

    /// A corridor on an old assembly (an `assembly/*.json` file, from a
    /// project made before the composer) is refused, naming the corridor and
    /// the assembly; old assemblies are no longer built.
    #[test]
    fn an_old_assembly_corridor_is_refused() {
        let p = crate::project::tests::temp_project("cw-old-build");
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)],
            ..Default::default()
        })
        .unwrap();
        let old = Assembly::basic("Road", 3.5, -2.0, 1.5, -4.0, 50.0, 33.0);
        std::fs::create_dir_all(p.dir.join("assembly")).unwrap();
        std::fs::write(p.dir.join("assembly").join("Road.json"), serde_json::to_string(&old).unwrap()).unwrap();
        let c = CorridorData {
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
        let e = rebuild_corridor(&p, &c).err().expect("old assembly built");
        assert!(e.contains("Corridor 'Main Road'") && e.contains("old assembly 'Road'") && e.contains("RD_COMPOSER"), "{e}");
        // The composer's preview loads through the same function: same refusal.
        let e = p.core().corridor_preview(&c, 50.0).expect_err("old assembly previewed");
        assert!(e.contains("old assembly 'Road'"), "{e}");
        assert!(crate::commands::corridor_assembly_names(&p).is_empty(), "only composer copies are listed");
    }

    pub(crate) fn edge_slot(c: &mut civil_engine::corridor::CorridorData) {
        c.slots = civil_engine::corridor_slots::SlotMap {
            ranges: vec![civil_engine::corridor_slots::SlotRange {
                piece: 1,
                slot: "Edge".into(),
                mirrored: false,
                start: 0.0,
                end: 100.0,
                line: civil_engine::corridor_slots::SlotLine::Alignment { alignment: "Edge".into() },
            }],
        };
    }

    #[test]
    fn section_view_tops_honour_the_slots_like_the_corridor() {
        let p = project("cw-tops", 100.0);
        crate::project::tests::save_composer_copy(&p, "Lane Road");
        let mut c = p.corridors().remove(0);
        c.assembly = "Lane Road".into();
        let pis = vec![Pi::new(Point::new(-5.0, 0.0), None), Pi::new(Point::new(-5.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Edge".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        edge_slot(&mut c);
        p.save_corridor(&c).unwrap();
        let a = civil_engine::alignment::Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        let line = civil_engine::section::SampleLine { station: 50.0, left: Point::new(0.0, -20.0), center: Point::new(0.0, 0.0), right: Point::new(0.0, 20.0) };
        let (tops, _) = crate::commands::corridor_tops(&p, &a, &[], "Main", &[line]);
        let x = tops[0][0].iter().map(|&(x, _)| x).fold(f64::MIN, f64::max);
        assert!((x - 5.0).abs() < 1e-6, "the slot's 5 m, not the assembly's 3.5: {x}");
    }

    /// A project whose `Main` has a sample line group `G` and section views
    /// of it, with `Main Road` marked out of date.
    fn project_with_views(tag: &str) -> Project {
        let p = project(tag, 100.0);
        p.save_sample_group(&civil_engine::section::SampleLines::new("G", "Main")).unwrap();
        p.save_section_views(&[crate::sview::SectionViews::new("Main", "G", [200.0, 0.0])]).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "Profile 'FG' on 'Main' was saved").unwrap();
        p
    }

    #[test]
    fn drawn_section_views_are_redrawn_in_the_same_undo_group() {
        let p = project_with_views("cw-sviews");
        let layer = crate::sview::SECTION_LAYERS[1];
        let mut fake = Fake::new();
        for h in [61, 62] {
            fake.entities.entry(layer.into()).or_default().push(tagged_line(h, layer, ("SVIEW", "Main/G")));
        }
        // The sample lines' plan stay as they are.
        fake.entities.entry(crate::sview::SECTION_LAYERS[0].into()).or_default().push(tagged_line(70, crate::sview::SECTION_LAYERS[0], ("SAMP", "Main/G")));
        let (outcome, fake) = run_with(fake, &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        let log = fake.log.lock().unwrap();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
        let begin = pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("an undo group even though the corridor is not drawn");
        let end = pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        let added = pos(&|r| matches!(r, PluginRequest::AddEntities(_))).expect("the views are drawn again");
        for h in [61, 62] {
            let removed = pos(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(h))).expect("old view removed");
            assert!(begin < removed && removed < added && added < end);
        }
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(70))), "the plan lines stay");
    }

    /// [`project_with_views`] with a flat ground `EG` at 9 m and, when
    /// `record`, the volume table of `Main Road`/`G` recorded at (300, 0).
    fn project_with_table(tag: &str, record: bool) -> Project {
        let p = project_with_views(tag);
        let pts: Vec<(Point, f64)> = [(-200.0, -200.0), (-200.0, 300.0), (300.0, -200.0), (300.0, 300.0)].iter().map(|&(n, e)| (Point::new(n, e), 9.0)).collect();
        let (tin, _) = civil_engine::surface::Tin::build(&pts, &[], f64::INFINITY, 180.0).unwrap();
        p.save_surface(&civil_engine::surface::SurfaceData {
            name: "EG".into(),
            desc: None,
            definition: civil_engine::surface::Definition::Tin,
            style: Default::default(),
            edits: vec![],
            boundaries: vec![],
            base: None,
            tin,
        })
        .unwrap();
        if record {
            p.save_volume_table(&crate::sview::VolumeTable { alignment: "Main".into(), group: "G".into(), corridor: "Main Road".into(), surface: "EG".into(), at: [300.0, 0.0] }).unwrap();
        }
        p
    }

    fn fake_with_table() -> Fake {
        let mut fake = Fake::new();
        let layer = crate::sview::LAYER_TABLE;
        for h in [91, 92] {
            fake.entities.entry(layer.into()).or_default().push(tagged_line(h, layer, ("VTABLE", "Main Road/G")));
        }
        fake
    }

    /// B4: a recorded volume table drawn here is redrawn from the rebuilt
    /// corridor in the run's undo group.
    #[test]
    fn a_recorded_volume_table_is_redrawn_in_the_same_undo_group() {
        let p = project_with_table("cw-vtable", true);
        let (outcome, fake) = run_with(fake_with_table(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        let log = fake.log.lock().unwrap();
        let pos = |f: &dyn Fn(&PluginRequest) -> bool| log.iter().position(f);
        let begin = pos(&|r| matches!(r, PluginRequest::BeginUndoGroup { .. })).expect("an undo group for the table alone");
        let end = pos(&|r| matches!(r, PluginRequest::EndUndoGroup)).expect("closed");
        let added = log.iter().rposition(|r| matches!(r, PluginRequest::AddEntities(_))).expect("the table is drawn again");
        for h in [91, 92] {
            let removed = pos(&|r| matches!(r, PluginRequest::RemoveEntity { handle } if *handle == Handle::new(h))).expect("old table removed");
            assert!(begin < removed && removed < added && added < end);
        }
        let texts: Vec<String> = log
            .iter()
            .filter_map(|r| match r {
                PluginRequest::AddEntities(e) => Some(e.iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(texts.iter().any(|t| t.starts_with("Volumes: Main Road (G vs EG)")), "{texts:?}");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::PushOutput(m) if m.contains("not updated"))), "{log:?}");
    }

    /// An older drawing: a table drawn with no record is left as drawn, and
    /// a rebuild that touches nothing else drawn makes no undo step.
    #[test]
    fn an_unrecorded_volume_table_is_left_alone() {
        let p = project_with_table("cw-vtable-old", false);
        let (outcome, fake) = run_with(fake_with_table(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        let log = fake.log.lock().unwrap();
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. } | PluginRequest::RemoveEntity { .. } | PluginRequest::AddEntities(_))), "{log:?}");
        assert!(!log.iter().any(|r| matches!(r, PluginRequest::PushError(_))), "{log:?}");
    }

    #[test]
    fn section_views_that_are_not_drawn_stay_undrawn() {
        let p = project_with_views("cw-sviews-undrawn");
        let (outcome, fake) = run_with(Fake::new(), &p);
        assert_eq!(outcome.rebuilt, ["Main Road"]);
        assert!(!fake.log.lock().unwrap().iter().any(|r| matches!(r, PluginRequest::BeginUndoGroup { .. } | PluginRequest::AddEntities(_))));
    }

    #[test]
    fn views_of_another_alignment_are_left_alone() {
        let p = project_with_views("cw-sviews-other");
        let layer = crate::sview::SECTION_LAYERS[1];
        let mut fake = Fake::new();
        fake.entities.entry(layer.into()).or_default().push(tagged_line(80, layer, ("SVIEW", "Other/G")));
        let (_, fake) = run_with(fake, &p);
        assert!(!fake.log.lock().unwrap().iter().any(|r| matches!(r, PluginRequest::RemoveEntity { .. })));
    }

    #[test]
    fn the_corridor_resolves_a_composer_copy_with_the_project_codes() {
        let p = project("cw-codes", 100.0);
        crate::project::tests::save_composer_copy(&p, "Lane Road");
        let mut c = p.corridors().remove(0);
        c.assembly = "Lane Road".into();
        let names = |p: &Project| -> Vec<String> { rebuild_corridor(p, &c).unwrap().sections[0].placed.points.iter().map(|(n, _, _)| n.clone()).collect() };
        let before = names(&p);
        assert!(before.iter().any(|n| n == "ETW_R"), "{before:?}");
        let mut codes = civil_engine::subassembly::PCodeLibrary::default();
        codes.add_point(civil_engine::subassembly::PCode { name: "ETW".into(), side: false }).unwrap();
        codes.save(&p.dir.join("composer").join("codes.json")).unwrap();
        let after = names(&p);
        assert!(after.iter().any(|n| n == "ETW") && !after.iter().any(|n| n == "ETW_R"), "{after:?}");
    }
}
