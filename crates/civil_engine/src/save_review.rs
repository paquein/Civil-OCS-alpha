// SPDX-License-Identifier: GPL-3.0-or-later
//! What saving an alignment or a design profile edited in the windows
//! changes: the review the window shows before Save, and the save itself.
//!
//! The save covers the edited alignment and the offset alignments that
//! follow it (directly or deeper) and are rebuilt with it. For all of them
//! [`SaveReview::build`] writes nothing and lists:
//! - the existing-ground (surface) profiles, to be re-sampled from their
//!   surface, and the ones whose surface is not in the project (reported,
//!   not fatal);
//! - the profiles rebuilt with them: offset profiles that follow an updated
//!   profile and superimposed profiles carried from one, directly or
//!   through a chain of either link, as `Project::follow` rebuilds them;
//! - the design profiles (an offset profile that follows a design profile
//!   is one), corridors and sample line groups left as they are (the
//!   window warns about them);
//! - the kinks the saved alignment has afterwards, where a curve or spiral
//!   joint is not tangent, largest first (an alignment that does not
//!   round-trip is edited as it is, so its imported kinks stay).
//!
//! [`apply`] does the writes, in this order: the alignment through
//! [`Project::save_alignment`] (the project's own rules, so the
//! superimposed profiles tied to it follow), the offset alignments through
//! [`Project::rebuild_offsets`], then each existing-ground profile through
//! [`Project::save_profile`] (so the offset profiles following it follow
//! too). A surface profile that can't be re-sampled (its surface is
//! missing, or the alignment no longer crosses it) is reported in
//! [`SaveApplied::skipped`] and left as it was; it never stops the save.
//! The alignment's own PI table and those of the offsets it rebuilt are kept
//! in step with the new geometry, so the next edit on any of them is not
//! blocked as an unapplied table; a table that itself held changes not
//! applied yet is left as it is and reported in [`SaveApplied::tables`].
//!
//! The alignment data is taken as given: how the editor built it (the PI
//! rebuild, say) is none of this module's business. `new` must name the
//! alignment being saved, under the same spelling ignoring case; it is
//! saved under the spelling already stored. Corridors
//! (`<project>/corridor/<name>.json`) and sample line groups
//! (`<project>/samplelines/<alignment>/<group>.json`) are read only to
//! list them.
//!
//! [`ProfileSaveReview`] and [`apply_profile`] do the same for a design
//! profile edited in the profile window: they list the offset and
//! superimposed profiles that follow it, the links the save will drop, and
//! the corridors and sample line groups that use it, without writing;
//! [`apply_profile`] detaches it from any link first, so an edited offset
//! or superimposed profile becomes a profile of its own, then saves it
//! through [`Project::save_profile_edit`], so the profiles that follow it
//! are rebuilt as they are for the alignment save. Only design profiles are
//! saved: a surface profile is refused, since the window edits design
//! profiles. The profile data is taken as given; its alignment must be in
//! the project, and is saved under the spelling already stored.

use std::collections::VecDeque;
use std::path::Path;

use crate::alignment::build;
use crate::alignment::{Alignment, AlignmentData};
use crate::corridor::CorridorData;
use crate::names::file_stem;
use crate::pi_table;
use crate::profile::{Profile, ProfileData, Source, SuperimposeLink};
use crate::project::{detach, OffsetRebuild, ProfileDetached, Project};
use crate::section::SampleLines;
use crate::surface::sample_alignment;

/// An existing-ground profile: sampled from a surface along an alignment,
/// at an offset (right positive).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceProfile {
    pub alignment: String,
    pub name: String,
    pub surface: String,
    pub offset: f64,
}

/// A named thing on an alignment, for the lists that warn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedOnAlignment {
    pub alignment: String,
    pub name: String,
}

/// A superimposed profile the save rebuilds, and the profile it is carried
/// from.
#[derive(Debug, Clone, PartialEq)]
pub struct SuperimposedProfile {
    /// The alignment it is stored on.
    pub alignment: String,
    pub name: String,
    /// Its source: `from.profile` on `from.alignment`.
    pub from: SuperimposeLink,
}

/// A joint of the saved alignment where consecutive elements meet at an
/// angle, with a curve or spiral on either side. Two lines meeting at an
/// angle are a PI, not a kink, so they are not listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Kink {
    /// Displayed station of the joint (the start of the second element).
    pub station: f64,
    /// The deflection at the joint, in degrees.
    pub angle: f64,
}

/// Deflections above this many degrees are listed as kinks, the tolerance
/// `RD_ALIGNDEFINE` warns with.
pub const KINK_TOLERANCE_DEG: f64 = 0.01;

/// What saving an edited alignment would change. Built without writing.
#[derive(Debug, Clone, PartialEq)]
pub struct SaveReview {
    /// The kinks the saved alignment has afterwards, largest angle first.
    /// Editing an alignment as it is ([`crate::edit_session::EditSession`]
    /// around-edited mode) keeps its imported kinks.
    pub kinks: Vec<Kink>,
    /// Existing-ground profiles that will be re-sampled from their surface.
    pub resample: Vec<SurfaceProfile>,
    /// Of those, the ones whose surface is not in the project: they can't
    /// be re-sampled and are left as they are.
    pub missing_surfaces: Vec<SurfaceProfile>,
    /// Offset profiles that follow a re-sampled profile, directly or
    /// through other offset profiles; rebuilt from it.
    pub offset_profiles: Vec<NamedOnAlignment>,
    /// Superimposed profiles from or onto the saved alignments; rebuilt.
    pub superimposed: Vec<SuperimposedProfile>,
    /// Offset alignments that follow the edited one, directly or deeper;
    /// rebuilt with it.
    pub offset_alignments: Vec<String>,
    /// Design profiles: edited by hand, or an offset of one. Left as they
    /// are.
    pub design_profiles: Vec<NamedOnAlignment>,
    /// Corridors that use one of the saved alignments (as theirs, or as a
    /// target). Left as they are.
    pub corridors: Vec<NamedOnAlignment>,
    /// Sample line groups of the saved alignments. Left as they are.
    pub sample_lines: Vec<NamedOnAlignment>,
}

impl SaveReview {
    /// The review of saving `new` over alignment `name`. Reads the project
    /// and writes nothing. `new` must name the same alignment, ignoring
    /// case.
    pub fn build(p: &Project, name: &str, new: &AlignmentData) -> Result<Self, String> {
        let stored = stored_name(p, name);
        if let Some(n) = &new.name {
            if !n.eq_ignore_ascii_case(&stored) {
                return Err(format!("The new data names the alignment '{n}', not '{stored}'; saving it would replace another alignment"));
            }
        }
        let data = AlignmentData { name: Some(stored.clone()), ..new.clone() };
        let alignment = Alignment::new(&data).map_err(|e| e.to_string())?;

        // The kinks the save leaves behind, largest first.
        let mut kinks: Vec<Kink> = build::kinks(&alignment, KINK_TOLERANCE_DEG)
            .into_iter()
            .map(|(station, angle)| Kink { station, angle })
            .collect();
        kinks.sort_by(|x, y| y.angle.total_cmp(&x.angle));

        // The edited alignment and the offsets that move with it.
        let offset_alignments = offset_updates(p, &data, 0);
        let mut covered = vec![stored.clone()];
        covered.extend(offset_alignments.iter().cloned());

        let surfaces = p.surfaces();
        let profiles = all_profiles(p);

        // Roots: the profiles `save_alignment` and `save_profile` start
        // from, walked by the same closure `follow` uses.
        let mut closure = FollowClosure::new(&profiles);

        // Superimposed profiles from or onto a saved alignment, as
        // `Project::save_alignment` picks them. They are followed at depth
        // 1, as its `resuperimpose(0)` calls `follow`.
        let mut superimposed = Vec::new();
        for pr in &profiles {
            let Some(link) = &pr.superimposed_of else { continue };
            let tied = |n: &str| pr.alignment.eq_ignore_ascii_case(n) || link.alignment.eq_ignore_ascii_case(n);
            if covered.iter().any(|n| tied(n)) {
                closure.root(&pr.alignment, &pr.name, 1);
                superimposed.push(SuperimposedProfile { alignment: pr.alignment.clone(), name: pr.name.clone(), from: link.clone() });
            }
        }

        // Existing-ground profiles of the saved alignments, re-sampled;
        // `follow` starts on each at depth 0.
        let (mut resample, mut missing_surfaces) = (Vec::new(), Vec::new());
        for pr in &profiles {
            if !covered.iter().any(|n| pr.alignment.eq_ignore_ascii_case(n)) {
                continue;
            }
            let Source::Surface { surface, offset } = &pr.source else { continue };
            let entry = SurfaceProfile {
                alignment: pr.alignment.clone(),
                name: pr.name.clone(),
                surface: surface.clone(),
                offset: *offset,
            };
            if surfaces.iter().any(|s| s.name.eq_ignore_ascii_case(surface)) {
                closure.root(&pr.alignment, &pr.name, 0);
                resample.push(entry);
            } else {
                missing_surfaces.push(entry);
            }
        }

        // The closure: what `follow` rebuilds from each root, over the
        // offset and the superimposed link alike, with `follow`'s depth
        // limit.
        closure.run();
        let FollowClosure { offset_profiles, superimposed: followed, .. } = closure;
        superimposed.extend(followed);

        // Every design profile of a saved alignment stays as it is, unless
        // an offset profile of it updates above.
        let mut design_profiles = Vec::new();
        for pr in &profiles {
            if !covered.iter().any(|n| pr.alignment.eq_ignore_ascii_case(n)) {
                continue;
            }
            if pr.source != Source::Layout || pr.superimposed_of.is_some() {
                continue;
            }
            let updating = offset_profiles
                .iter()
                .any(|q| q.alignment.eq_ignore_ascii_case(&pr.alignment) && q.name.eq_ignore_ascii_case(&pr.name));
            if !updating {
                design_profiles.push(NamedOnAlignment { alignment: pr.alignment.clone(), name: pr.name.clone() });
            }
        }

        let mut corridors: Vec<NamedOnAlignment> = Vec::new();
        for c in read_records::<CorridorData>(&p.dir.join("corridor")) {
            if covered.iter().any(|n| uses_alignment(&c, n)) && !corridors.iter().any(|q| q.name.eq_ignore_ascii_case(&c.name)) {
                corridors.push(NamedOnAlignment { alignment: c.alignment.clone(), name: c.name });
            }
        }
        corridors.sort_by_key(|q| (q.alignment.to_lowercase(), q.name.to_lowercase()));

        let mut sample_lines = Vec::new();
        for align in &covered {
            for g in read_records::<SampleLines>(&p.dir.join("samplelines").join(file_stem(align))) {
                if g.alignment.eq_ignore_ascii_case(align) {
                    sample_lines.push(NamedOnAlignment { alignment: align.clone(), name: g.name });
                }
            }
        }
        sample_lines.sort_by_key(|q| (q.alignment.to_lowercase(), q.name.to_lowercase()));

        Ok(Self {
            kinks,
            resample,
            missing_surfaces,
            offset_profiles,
            superimposed,
            offset_alignments,
            design_profiles,
            corridors,
            sample_lines,
        })
    }
}

/// The surface profile [`apply`] re-sampled.
#[derive(Debug, Clone, PartialEq)]
pub struct Resampled {
    pub alignment: String,
    pub name: String,
    pub surface: String,
    /// How many PVIs the re-sampled profile has.
    pub points: usize,
}

/// A surface profile [`apply`] left as it was, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct ResampleSkipped {
    pub alignment: String,
    pub name: String,
    pub surface: String,
    pub reason: String,
}

/// What [`apply`] did to PI tables: the alignment's own and the rebuilt
/// offsets' existing ones are kept in step with the save, unless they hold
/// changes not applied yet.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PiTables {
    /// Alignments whose existing table was rewritten from the saved data.
    pub rewritten: Vec<String>,
    /// Alignments whose table has changes not applied yet: left as it is.
    pub left: Vec<String>,
    /// Alignments whose table could not be written, with the reason.
    pub failed: Vec<(String, String)>,
}

/// What [`apply`] did: the review it followed, and the outcome of each step.
#[derive(Debug)]
pub struct SaveApplied {
    pub review: SaveReview,
    /// Whether a stored alignment was replaced.
    pub replaced: bool,
    /// The surface profiles re-sampled.
    pub resampled: Vec<Resampled>,
    /// Surface profiles left as they were (reported, never fatal).
    pub skipped: Vec<ResampleSkipped>,
    /// The offset alignments rebuilt from this one, in save order; one that
    /// couldn't be rebuilt keeps its old geometry, with the reason in its
    /// `result`.
    pub offsets: Vec<OffsetRebuild>,
    /// The PI tables kept in step with the save (reported, never fatal).
    pub tables: PiTables,
}

/// Save `new` over alignment `name`: see [`SaveReview::build`] for what is
/// listed and the module documentation for the order of the writes.
pub fn apply(p: &Project, name: &str, new: &AlignmentData) -> Result<SaveApplied, String> {
    let review = SaveReview::build(p, name, new)?;
    let stored = stored_name(p, name);
    // The PI tables as they are before the save: one that is not its
    // alignment's own derived copy holds changes not applied yet, and the
    // save must leave it alone. Taken before the rebuild replaces the
    // offsets it compares with.
    let parent_table = pi_table::state(p, &stored);
    let offset_tables: Vec<(String, Option<bool>)> =
        review.offset_alignments.iter().map(|n| (n.clone(), pi_table::state(p, n))).collect();
    let data = AlignmentData { name: Some(stored.clone()), ..new.clone() };
    Alignment::new(&data).map_err(|e| e.to_string())?;
    let replaced = p.save_alignment(&data)?;

    // The offsets move with it, then their ground profiles are stale too.
    let offsets = p.rebuild_offsets(&stored);
    // Keep the alignment's own table and the rebuilt offsets' tables in step,
    // as the PI tools and the grips do, so the next edit on any of them is
    // not blocked as an unapplied table. A table that held changes not
    // applied yet is left as it is, and reported.
    let mut tables = PiTables::default();
    keep_pi_table(p, &stored, &data, parent_table, &mut tables);
    tables.merge(keep_offset_pi_tables(p, &offsets, &offset_tables));
    let mut moved = Vec::new();
    collect_rebuilt(&offsets, &mut moved);

    let mut resampled = Vec::new();
    let mut skipped = Vec::new();
    let surfaces = p.surfaces();
    let moved_with_it = |a: &str| a.eq_ignore_ascii_case(&stored) || moved.iter().any(|n| n.eq_ignore_ascii_case(a));

    for eg in review.resample.iter().filter(|e| moved_with_it(&e.alignment)) {
        let reason = |reason: String| ResampleSkipped {
            alignment: eg.alignment.clone(),
            name: eg.name.clone(),
            surface: eg.surface.clone(),
            reason,
        };
        let Some(s) = surfaces.iter().find(|s| s.name.eq_ignore_ascii_case(&eg.surface)) else {
            skipped.push(reason(format!("Surface '{}' is not in the project", eg.surface)));
            continue;
        };
        let a = match p.alignment_stored(&eg.alignment).map_err(|e| e.to_string()).and_then(|ad| Alignment::new(&ad).map_err(|e| e.to_string())) {
            Ok(a) => a,
            Err(reason) => {
                skipped.push(ResampleSkipped { alignment: eg.alignment.clone(), name: eg.name.clone(), surface: eg.surface.clone(), reason });
                continue;
            }
        };
        let Some(old) = p.profiles(&eg.alignment).into_iter().find(|q| q.name.eq_ignore_ascii_case(&eg.name)) else { continue };
        let sampled = sample_alignment(&a, &s.tin, eg.offset)
            .map_err(|e| e.to_string())
            .and_then(|runs| ProfileData::from_runs(&old.name, &old.alignment, old.source.clone(), &runs).map_err(|e| e.to_string()));
        let mut n = match sampled {
            Ok(n) => n,
            Err(why) => {
                skipped.push(reason(why));
                continue;
            }
        };
        n.desc = old.desc.clone();
        match p.save_profile(&n) {
            Ok(_) => resampled.push(Resampled {
                alignment: eg.alignment.clone(),
                name: n.name.clone(),
                surface: eg.surface.clone(),
                points: n.pvis.len(),
            }),
            Err(why) => skipped.push(reason(why)),
        }
    }
    for eg in review.missing_surfaces.iter().filter(|e| moved_with_it(&e.alignment)) {
        skipped.push(ResampleSkipped {
            alignment: eg.alignment.clone(),
            name: eg.name.clone(),
            surface: eg.surface.clone(),
            reason: format!("Surface '{}' is not in the project", eg.surface),
        });
    }

    // The corridors that use it are now out of date. The OCS history watcher
    // rebuilds the ticked ones; the rest stay marked until rebuilt.
    mark_corridors(p, &review.corridors, &format!("Alignment '{stored}' was saved"));

    Ok(SaveApplied { review, replaced, resampled, skipped, offsets, tables })
}

impl PiTables {
    /// Add `other`'s entries to this one.
    fn merge(&mut self, other: PiTables) {
        self.rewritten.extend(other.rewritten);
        self.left.extend(other.left);
        self.failed.extend(other.failed);
    }
}

/// The offset alignments [`Project::rebuild_offsets`] would rebuild from
/// `parent` as it is stored now, in the same order, without writing. Taken
/// before the rebuild: it names the offsets whose PI tables
/// [`keep_offset_pi_tables`] will consider.
pub fn offsets_of(p: &Project, parent: &str) -> Vec<String> {
    match p.alignment_stored(parent) {
        Ok(data) => offset_updates(p, &data, 0),
        Err(_) => Vec::new(),
    }
}

/// Keep the existing PI table of alignment `name` in step with `data`, when
/// `state` (from [`pi_table::state`], taken before the save) says it was the
/// alignment's own derived copy. A table with changes not applied yet is
/// left as it is and reported in `tables.left`; a write that fails is
/// reported in `tables.failed`. Never fatal: the alignment was saved.
fn keep_pi_table(p: &Project, name: &str, data: &AlignmentData, state: Option<bool>, tables: &mut PiTables) {
    match state {
        Some(true) => match pi_table::rewrite(p, name, data) {
            Ok(_) => tables.rewritten.push(name.to_owned()),
            Err(e) => tables.failed.push((name.to_owned(), e)),
        },
        Some(false) => tables.left.push(name.to_owned()),
        None => {}
    }
}

/// [`keep_pi_table`] for every offset `tree` rebuilt, and theirs, with the
/// table each offset had before the rebuild (`states`, by name; see
/// [`pi_table::state`]).
pub fn keep_offset_pi_tables(p: &Project, tree: &[OffsetRebuild], states: &[(String, Option<bool>)]) -> PiTables {
    fn walk(p: &Project, tree: &[OffsetRebuild], states: &[(String, Option<bool>)], tables: &mut PiTables) {
        for node in tree {
            if let Ok(new) = &node.result {
                let state = states.iter().find(|(n, _)| n.eq_ignore_ascii_case(&node.name)).and_then(|(_, s)| *s);
                keep_pi_table(p, &node.name, new, state, tables);
            }
            walk(p, &node.children, states, tables);
        }
    }
    let mut tables = PiTables::default();
    walk(p, tree, states, &mut tables);
    tables
}

/// What saving a design profile would change. Built without writing.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileSaveReview {
    /// The links the save drops: an offset or superimposed profile edited
    /// in the window becomes a profile of its own. Shown before Save.
    pub detached: ProfileDetached,
    /// Offset profiles that follow it, directly or through other offset
    /// profiles; rebuilt from it.
    pub offset_profiles: Vec<NamedOnAlignment>,
    /// Superimposed profiles carried from it, directly or through a chain
    /// of links; rebuilt.
    pub superimposed: Vec<SuperimposedProfile>,
    /// Corridors that use it (as theirs, or as an elevation target). Left
    /// as they are.
    pub corridors: Vec<NamedOnAlignment>,
    /// Sample line groups of its alignment. Left as they are.
    pub sample_lines: Vec<NamedOnAlignment>,
}

impl ProfileSaveReview {
    /// The review of saving `pr`. Reads the project and writes nothing.
    /// Refused, with the reason, when the profile has no name, is a surface
    /// profile (the window edits design profiles), its PVIs don't build, or
    /// its alignment is not in the project.
    pub fn build(p: &Project, pr: &ProfileData) -> Result<Self, String> {
        if pr.name.trim().is_empty() {
            return Err("The profile needs a name".into());
        }
        if let Source::Surface { surface, .. } = &pr.source {
            return Err(format!(
                "'{}' is a surface profile (sampled from '{surface}'), so it cannot be saved: the profile window edits design profiles",
                pr.name
            ));
        }
        Profile::new(&pr.pvis).map_err(|e| e.to_string())?;
        let alignment = stored_alignment_name(p, &pr.alignment)
            .ok_or_else(|| format!("The alignment '{}' is not in the project", pr.alignment))?;
        // The name the save keeps: a stored one, in its spelling.
        let name = p.profile_name(&alignment, &pr.name);
        // The links the save drops, as `save_profile_edit` drops them.
        let data = ProfileData { name: name.clone(), alignment: alignment.clone(), ..pr.clone() };
        let (_, detached) = detach(&data);

        // The closure: the profiles `save_profile` rebuilds when it writes
        // this one, found from it as `follow` finds them.
        let profiles = all_profiles(p);
        let mut closure = FollowClosure::new(&profiles);
        closure.root(&alignment, &name, 0);
        closure.run();
        let FollowClosure { offset_profiles, superimposed, .. } = closure;

        let mut corridors: Vec<NamedOnAlignment> = Vec::new();
        for c in read_records::<CorridorData>(&p.dir.join("corridor")) {
            if uses_profile(&c, &alignment, &name) && !corridors.iter().any(|q| q.name.eq_ignore_ascii_case(&c.name)) {
                corridors.push(NamedOnAlignment { alignment: c.alignment.clone(), name: c.name });
            }
        }
        corridors.sort_by_key(|q| (q.alignment.to_lowercase(), q.name.to_lowercase()));

        let mut sample_lines = Vec::new();
        for g in read_records::<SampleLines>(&p.dir.join("samplelines").join(file_stem(&alignment))) {
            if g.alignment.eq_ignore_ascii_case(&alignment) {
                sample_lines.push(NamedOnAlignment { alignment: alignment.clone(), name: g.name });
            }
        }
        sample_lines.sort_by_key(|q| (q.alignment.to_lowercase(), q.name.to_lowercase()));

        Ok(Self { detached, offset_profiles, superimposed, corridors, sample_lines })
    }
}

/// What [`apply_profile`] did: the review it followed, the links the save
/// dropped, and whether a stored profile was replaced.
#[derive(Debug)]
pub struct ProfileSaveApplied {
    pub review: ProfileSaveReview,
    /// The links the save dropped (the review's `detached`).
    pub detached: ProfileDetached,
    pub replaced: bool,
}

/// Save the design profile `pr`: see [`ProfileSaveReview::build`] for what
/// is listed. [`Project::save_profile_edit`] detaches it from its link (an
/// edited offset or superimposed profile becomes a profile of its own),
/// writes it, and rebuilds the offset and superimposed profiles that follow
/// it, as the alignment save does.
pub fn apply_profile(p: &Project, pr: &ProfileData) -> Result<ProfileSaveApplied, String> {
    let review = ProfileSaveReview::build(p, pr)?;
    let alignment = stored_alignment_name(p, &pr.alignment)
        .ok_or_else(|| format!("The alignment '{}' is not in the project", pr.alignment))?;
    let name = p.profile_name(&alignment, &pr.name);
    let data = ProfileData { name, alignment, ..pr.clone() };
    let saved = p.save_profile_edit(&data)?;
    mark_corridors(p, &review.corridors, &format!("Profile '{}' on '{}' was saved", data.name, data.alignment));
    Ok(ProfileSaveApplied { review, detached: saved.detached, replaced: saved.replaced })
}

/// What a Restore changed, for [`mark_restored`]: alignment names, and
/// profiles as (alignment, name).
#[derive(Debug, Default)]
pub(crate) struct RestoredThings {
    pub alignments: Vec<String>,
    pub profiles: Vec<(String, String)>,
    pub surfaces: Vec<String>,
    pub corridors: Vec<String>,
}

/// Mark the corridors that use something a Restore changed out of date,
/// with the reason `Restore of <label>`, as a save does. A corridor that
/// was out of date already keeps its older reason.
pub(crate) fn mark_restored(p: &Project, things: &RestoredThings, label: &str) {
    let mut hit: Vec<NamedOnAlignment> = Vec::new();
    for c in read_records::<CorridorData>(&p.dir.join("corridor")) {
        let used = things.alignments.iter().any(|n| uses_alignment(&c, n))
            || things.profiles.iter().any(|(a, n)| uses_profile(&c, a, n));
        if used {
            hit.push(NamedOnAlignment { alignment: c.alignment.clone(), name: c.name });
        }
    }
    let reason = format!("Restore of {label}");
    for c in &hit {
        let _ = crate::corridor_state::mark_out_of_date_keeping(&p.dir, &c.name, &reason);
    }
}

/// Mark every corridor that uses alignment `name` (as its own, a target or
/// an elevation target) out of date for `reason`, as an alignment save does.
/// For a save of something the alignment's corridors are built from that is
/// not the alignment itself (its superelevation).
pub(crate) fn mark_users_of_alignment(p: &Project, name: &str, reason: &str) {
    mark_corridors(p, &users_of_alignment(p, name), reason);
}

/// The corridors that use alignment `name` (as their own, a target or a
/// profile's): what a save of its superelevation marks out of date, for
/// the editor's Save review to list before it writes.
pub fn users_of_alignment(p: &Project, name: &str) -> Vec<NamedOnAlignment> {
    read_records::<CorridorData>(&p.dir.join("corridor"))
        .into_iter()
        .filter(|c| uses_alignment(c, name))
        .map(|c| NamedOnAlignment { alignment: c.alignment.clone(), name: c.name })
        .collect()
}

/// Mark each of `corridors` out of date for `reason` (see
/// [`crate::corridor_state`]). A mark that can't be written is not a failed
/// save: the rest of the save is already on disk.
fn mark_corridors(p: &Project, corridors: &[NamedOnAlignment], reason: &str) {
    for c in corridors {
        let _ = crate::corridor_state::mark_out_of_date(&p.dir, &c.name, reason);
    }
}

/// The closure [`SaveReview::build`] and [`ProfileSaveReview::build`] walk:
/// what `Project::follow` rebuilds from their roots, over the offset and
/// superimposed links alike, with its depth limit.
struct FollowClosure<'a> {
    profiles: &'a [ProfileData],
    /// Every profile the closure has listed; the loop guard.
    seen: Vec<(String, String)>,
    queue: VecDeque<(String, String, usize)>,
    offset_profiles: Vec<NamedOnAlignment>,
    superimposed: Vec<SuperimposedProfile>,
}

impl<'a> FollowClosure<'a> {
    fn new(profiles: &'a [ProfileData]) -> Self {
        Self { profiles, seen: Vec::new(), queue: VecDeque::new(), offset_profiles: Vec::new(), superimposed: Vec::new() }
    }

    /// Walk from `(alignment, name)` at `depth` too, unless it was already
    /// listed.
    fn root(&mut self, alignment: &str, name: &str, depth: usize) {
        let key = (alignment.to_owned(), name.to_owned());
        if !seen_ci(&self.seen, &key) {
            self.seen.push(key.clone());
            self.queue.push_back((key.0, key.1, depth));
        }
    }

    /// Walk the links from every root.
    fn run(&mut self) {
        while let Some((align, name, depth)) = self.queue.pop_front() {
            if depth > 16 {
                continue;
            }
            for pr in self.profiles {
                let Some(link) = &pr.offset_of else { continue };
                if !pr.alignment.eq_ignore_ascii_case(&align) || pr.name.eq_ignore_ascii_case(&name) {
                    continue;
                }
                if !link.parent.eq_ignore_ascii_case(&name) {
                    continue;
                }
                let key = (pr.alignment.clone(), pr.name.clone());
                if seen_ci(&self.seen, &key) {
                    continue;
                }
                self.seen.push(key.clone());
                self.offset_profiles.push(NamedOnAlignment { alignment: key.0.clone(), name: key.1.clone() });
                self.queue.push_back((key.0, key.1, depth + 1));
            }
            for pr in self.profiles {
                let Some(link) = &pr.superimposed_of else { continue };
                if !link.alignment.eq_ignore_ascii_case(&align) || !link.profile.eq_ignore_ascii_case(&name) {
                    continue;
                }
                let key = (pr.alignment.clone(), pr.name.clone());
                if seen_ci(&self.seen, &key) {
                    continue;
                }
                self.seen.push(key.clone());
                self.superimposed.push(SuperimposedProfile { alignment: key.0.clone(), name: key.1.clone(), from: link.clone() });
                self.queue.push_back((key.0, key.1, depth + 1));
            }
        }
    }
}

/// The alignment's name as stored, when it exists; `name` itself otherwise.
/// Files are named from the stored spelling, so an edit found by a name in
/// another case saves over the right ones.
fn stored_name(p: &Project, name: &str) -> String {
    p.alignment(name).ok().and_then(|d| d.name).unwrap_or_else(|| name.to_string())
}

/// The alignment's name as it is stored, when the project has it.
fn stored_alignment_name(p: &Project, name: &str) -> Option<String> {
    p.alignment(name).ok().and_then(|d| d.name)
}

/// The names of the offsets [`Project::rebuild_offsets`] rebuilt, in order.
fn collect_rebuilt(tree: &[OffsetRebuild], out: &mut Vec<String>) {
    for c in tree {
        if c.result.is_ok() {
            out.push(c.name.clone());
            collect_rebuilt(&c.children, out);
        }
    }
}

/// Every stored profile of the project, in the order the project lists its
/// alignments and their profiles.
fn all_profiles(p: &Project) -> Vec<ProfileData> {
    p.alignments().into_iter().filter_map(|d| d.name).flat_map(|n| p.profiles(&n)).collect()
}

/// Whether `seen` holds `key`, ignoring case.
fn seen_ci(seen: &[(String, String)], key: &(String, String)) -> bool {
    seen.iter().any(|k| k.0.eq_ignore_ascii_case(&key.0) && k.1.eq_ignore_ascii_case(&key.1))
}

/// The offset alignments [`Project::rebuild_offsets`] would rebuild from
/// `parent`'s new data, in the same order, without writing: a preview of
/// its recursion. An offset whose geometry no longer builds is left out.
fn offset_updates(p: &Project, parent: &AlignmentData, depth: usize) -> Vec<String> {
    // As `rebuild_offsets`: a chain this deep is a loop (A follows B
    // follows A), so stop.
    if depth > 8 {
        return Vec::new();
    }
    let Ok(pa) = Alignment::new(parent) else { return Vec::new() };
    let pname = parent.name.as_deref().unwrap_or_default();
    let mut out = Vec::new();
    for child in p.alignments() {
        let Some(link) = child.offset_of.as_ref().filter(|l| l.parent.eq_ignore_ascii_case(pname)) else { continue };
        let rebuilt = build::offset_of(&pa, link).map_err(|e| e.to_string()).and_then(|geom| {
            let data = AlignmentData { length: None, sta_start: Some(link.start.unwrap_or(pa.sta_start)), coord_geom: geom, ..child.clone() };
            Alignment::new(&data).map_err(|e| e.to_string())?;
            Ok(data)
        });
        if let Ok(data) = rebuilt {
            out.push(child.name.clone().unwrap_or_default());
            out.extend(offset_updates(p, &data, depth + 1));
        }
    }
    out
}

/// Whether a corridor uses `name`: as its alignment or as a width or
/// elevation target.
pub fn uses_alignment(c: &CorridorData, name: &str) -> bool {
    let is = |n: &str| n.eq_ignore_ascii_case(name);
    is(&c.alignment) || c.targets.iter().any(|t| is(&t.alignment)) || c.elevation_targets.iter().any(|t| is(&t.alignment)) || c.slot_maps().any(|m| m.names_alignment(name))
}

/// Whether `c` uses the profile `name` of `alignment`: as its profile, or
/// as an elevation target.
pub fn uses_profile(c: &CorridorData, alignment: &str, name: &str) -> bool {
    let is = |a: &str, n: &str| a.eq_ignore_ascii_case(alignment) && n.eq_ignore_ascii_case(name);
    is(&c.alignment, &c.profile) || c.elevation_targets.iter().any(|t| is(&t.alignment, &t.profile)) || c.slot_maps().any(|m| m.names_profile(alignment, name))
}

/// Named JSON records in `dir`; unreadable files and ones that don't
/// deserialize are skipped, as the project's other readers do.
fn read_records<T: serde::de::DeserializeOwned>(dir: &Path) -> Vec<T> {
    crate::names::sorted_paths(dir)
        .into_iter()
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect()
}
