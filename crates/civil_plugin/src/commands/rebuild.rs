// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_REBUILD` and the shared downstream-update path (Civil 3D's one
//! model: objects go out of date, each rebuilds by itself or waits for
//! Rebuild).
//!
//! The dependency knowledge and the policy are the engine's
//! (`civil_engine::dependents`, `civil_engine::update`): a change marks its
//! dependents out of date, and the ones set to rebuild automatically are
//! rebuilt here, in the command's undo group, through the same functions
//! every command uses (`rebuild_surface_into`, `draw_corridor`,
//! `refresh_surface_profiles_into`, `refresh_sections_into`). Each of them
//! records what it did in a [`Summary`], and the command ends with
//! [`Summary::line`]: `Updated: surface EG, profile EG (Main), corridor Main
//! Road (+1 surface), 34 section views; out of date: corridor Side Road
//! (rebuild after save off: …).`
//!
//! Points → surface is [`after_points`]: every surface built from the
//! changed points is marked, and the ones with auto rebuild on (the default)
//! are rebuilt at once, with everything under them.

use super::*;
use civil_engine::surface::{Definition, SurfaceData};
use civil_engine::update::{self, Kind, Summary};
use civil_engine::{corridor_state, surface_state};

/// The output line every command ends with (when something depended on the
/// change).
pub(super) fn push_summary(host: &mut dyn HostApi, sum: &Summary) {
    push_summary_undo(host, sum, None);
}

/// [`push_summary`] for a caller that may have opened no undo step: `undo`
/// is the label of the step a cue change then opens (`None`: the caller's
/// step is open). A cue drawn with no step open is not recorded by the host
/// and Undo would leave it behind.
pub(super) fn push_summary_undo(host: &mut dyn HostApi, sum: &Summary, undo: Option<&str>) {
    push_summary_line(host, sum);
    // F2.3: the drawing's OUT OF DATE cues follow what is out of date now,
    // in the command's undo step.
    if let Ok(p) = project::current(host) {
        crate::stale_cue::sync_undo(host, &p, undo);
    }
}

/// Only the line of [`push_summary`], for a caller that synced the cues
/// itself (inside an undo group it has closed since).
pub(super) fn push_summary_line(host: &mut dyn HostApi, sum: &Summary) {
    if !sum.is_empty() {
        host.push_output(&say_the_buttons(&format!("  {}", sum.line())));
    }
}

/// Rebuild surface `old` from the project as it is now (points, DEM grid,
/// sources of a volume surface, ground of a grading) and everything under
/// it (`refresh_surface_profiles_into`), recording the outcome in `sum`.
/// Returns whether the surface was rebuilt. A surface with nothing to
/// rebuild from (an imported TIN, a corridor surface) says so and is not
/// counted. The caller holds the undo group.
pub(super) fn rebuild_surface_into(host: &mut dyn HostApi, p: &Project, store: &civil_engine::points::PointStore, old: &SurfaceData, sum: &mut Summary) -> bool {
    if old.definition == Definition::Tin {
        host.push_output(&format!("  {}: imported as a TIN, nothing to rebuild from.", old.name));
        return false;
    }
    if let Definition::Corridor { corridor, .. } = &old.definition {
        host.push_output(&say_the_buttons(&format!("  {}: follows corridor '{corridor}' and is rebuilt with it (RD_REBUILD CORRIDORS).", old.name)));
        return false;
    }
    if let Definition::Grading { grading } = &old.definition {
        if p.grading_stored(grading).is_err() {
            if let Ok(g) = civil_engine::featgrade::find(&p.dir, grading) {
                // A feature-line grading: graded again from its line.
                return match super::featline::draw_feat_grading(host, p, &g) {
                    Ok(_) => {
                        let _ = surface_state::clear_out_of_date(&p.dir, &old.name);
                        sum.updated(Kind::Surface, &old.name);
                        true
                    }
                    Err(e) => {
                        sum.failed(Kind::Surface, &old.name, e);
                        false
                    }
                };
            }
        }
        // Regraded to its ground as it is now (rebuilt earlier in this list if it was in it).
        return match p.grading_stored(grading).and_then(|g| draw_grading(host, p, &g).map(|v| (g, v))) {
            Ok((g, (cut, fill, _))) => {
                host.push_output(&format!("  {}: regraded to '{}': cut {cut:.3} m³, fill {fill:.3} m³.", old.name, g.surface));
                let _ = surface_state::clear_out_of_date(&p.dir, &old.name);
                sum.updated(Kind::Surface, &old.name);
                true
            }
            Err(e) => {
                sum.failed(Kind::Surface, &old.name, e);
                false
            }
        };
    }
    // A volume surface samples its sources as saved now: rebuilt earlier in
    // this run if listed, as volume surfaces come last. A TIN volume
    // surface overlays them again; a grid one samples its grid again and
    // builds from that like a DEM grid.
    let built = if matches!(old.definition, Definition::TinVolume { .. }) {
        super::surface_voltin::overlaid_saved(p, old).map(|s| (s, Default::default(), 0))
    } else {
        super::surface_dem::resample_saved(p, old).and_then(|definition| SurfaceData::build(&old.name, definition, store).map_err(|e| e.to_string()))
    };
    let (mut s, rep, no_z) = match built {
        Ok(b) => b,
        Err(e) => {
            // "<name>: not sampled: …" (a source is gone) is printed in full.
            if e.starts_with(&format!("{}: not ", old.name)) {
                host.push_output(&format!("  {e}"));
            }
            sum.failed(Kind::Surface, &old.name, e);
            return false;
        }
    };
    if let Definition::GridVolume { base, comparison, grid } = &s.definition {
        host.push_output(&format!(
            "  {}: '{base}' → '{comparison}' sampled again: {}.",
            s.name,
            super::surface_dem::cut_fill_text(grid, !old.boundaries.is_empty() || !old.edits.is_empty())
        ));
    }
    s.desc = old.desc.clone();
    s.style = old.style.clone();
    match s.finish_with(old.boundaries.clone(), old.edits.clone(), &|n| p.surface_tin(n)) {
        Ok(warnings) => {
            for w in warnings {
                host.push_output(&format!("  {}: {w}", old.name));
            }
        }
        Err(e) => {
            sum.failed(Kind::Surface, &old.name, e.to_string());
            return false;
        }
    }
    if let Definition::TinVolume { base, comparison } = &s.definition {
        // From the surface as it is, boundaries and edits included.
        host.push_output(&format!("  {}: '{base}' → '{comparison}' overlaid again: {}.", s.name, super::surface_dem::cut_fill_line(s.tin.cut_fill_volume())));
    }
    build_report(host, &rep, no_z);
    if let Err(e) = p.save_surface(&s) {
        sum.failed(Kind::Surface, &old.name, e);
        return false;
    }
    draw_surface(host, p, &s);
    // A rebuild from the project is what an out-of-date mark waits for.
    let _ = surface_state::clear_out_of_date(&p.dir, &s.name);
    sum.updated(Kind::Surface, &s.name);
    refresh_surface_profiles_into(host, p, &s, sum);
    true
}

/// The surfaces to rebuild for the names `rebuild`, with the volume
/// surfaces that sample them (each once, if its own setting allows), in
/// rebuild order. A name whose file is gone drops its stale state.
fn surfaces_to_rebuild(p: &Project, rebuild: &[String], sum: &mut Summary, reason: &str) -> Vec<SurfaceData> {
    let mut list: Vec<SurfaceData> = Vec::new();
    for name in rebuild {
        match p.surface_stored(name) {
            Ok(s) => list.push(s),
            Err(_) => {
                let _ = surface_state::remove(&p.dir, name);
            }
        }
    }
    let core = p.core();
    let mut volumes: Vec<String> = Vec::new();
    for name in rebuild {
        for v in core.surface_dependents(name).volumes {
            if !list.iter().any(|s| s.name.eq_ignore_ascii_case(&v)) && !volumes.iter().any(|w| w.eq_ignore_ascii_case(&v)) {
                volumes.push(v);
            }
        }
    }
    let split = update::surfaces_after_points(&p.dir, &volumes, reason);
    for (n, why) in split.waiting {
        sum.out_of_date(Kind::Surface, n, why);
    }
    for v in split.rebuild {
        if let Ok(s) = p.surface_stored(&v) {
            list.push(s);
        }
    }
    super::surface_dem::rebuild_order(list)
}

/// After a point command saved the points: every surface built from the
/// points it changed is marked out of date, the ones set to rebuild
/// automatically (the default) are rebuilt with everything under them, and
/// one line says what was updated and what waits. `undo` is the undo label
/// to push when the command has not opened its undo group yet; `None` when
/// it has.
pub(super) fn after_points(
    host: &mut dyn HostApi,
    p: &Project,
    before: &civil_engine::points::PointStore,
    after: &civil_engine::points::PointStore,
    changed: &[u32],
    undo: Option<&str>,
) {
    let names = civil_engine::surface::surfaces_using(before, after, changed, &p.surfaces());
    if names.is_empty() {
        return;
    }
    let reason = "Points changed";
    let split = update::surfaces_after_points(&p.dir, &names, reason);
    let mut sum = Summary::default();
    for (n, why) in &split.waiting {
        sum.out_of_date(Kind::Surface, n, why);
    }
    let mut undo = undo;
    if !split.rebuild.is_empty() {
        if let Some(label) = undo.take() {
            host.push_undo(&undo_cmd(label));
        }
        let list = surfaces_to_rebuild(p, &split.rebuild, &mut sum, reason);
        for old in list {
            rebuild_surface_into(host, p, after, &old, &mut sum);
        }
    }
    // Nothing rebuilt (paused, or auto rebuild off) and no step open yet:
    // an OUT OF DATE cue opens it.
    push_summary_undo(host, &sum, undo);
}

/// After feature line `name` changed: every points surface with it as a
/// breakline is marked out of date, and the ones set to rebuild
/// automatically are rebuilt (taking its new points), into `sum`. The
/// caller holds the undo group.
pub(super) fn surfaces_after_feature_line(host: &mut dyn HostApi, p: &Project, name: &str, skip: &[String], sum: &mut Summary) {
    let names: Vec<String> = p
        .surfaces()
        .into_iter()
        .filter(|s| !skip.iter().any(|k| k.eq_ignore_ascii_case(&s.name)))
        .filter(|s| matches!(&s.definition, Definition::Points { breaklines, .. } if breaklines.iter().any(|b| b.feature_line().is_some_and(|n| n.eq_ignore_ascii_case(name)))))
        .map(|s| s.name)
        .collect();
    if names.is_empty() {
        return;
    }
    let reason = "Feature line changed";
    let split = update::surfaces_after_points(&p.dir, &names, reason);
    for (n, why) in &split.waiting {
        sum.out_of_date(Kind::Surface, n, why);
    }
    if split.rebuild.is_empty() {
        return;
    }
    let store = match p.points() {
        Ok(s) => s,
        Err(e) => {
            for n in &split.rebuild {
                sum.failed(Kind::Surface, n, e.clone());
            }
            return;
        }
    };
    for old in surfaces_to_rebuild(p, &split.rebuild, sum, reason) {
        rebuild_surface_into(host, p, &store, &old, sum);
    }
}

/// Rebuild corridors `list` from the project and redraw the section views
/// and volume tables of their alignments, recording the outcome in `sum`.
/// A corridor that does not build keeps its old files and drawing and stays
/// marked with the reason. The caller holds the undo group.
pub(super) fn rebuild_corridors_into(host: &mut dyn HostApi, p: &Project, list: &[civil_engine::corridor::CorridorData], sum: &mut Summary) {
    let mut alignments: Vec<String> = Vec::new();
    for c in list {
        match draw_corridor(host, p, c) {
            Ok((_, _, surfaces)) => {
                sum.updated(Kind::Corridor, corridor_label(&c.name, surfaces));
                if !alignments.iter().any(|a| a.eq_ignore_ascii_case(&c.alignment)) {
                    alignments.push(c.alignment.clone());
                }
            }
            Err(e) => {
                // The reason in full, with what to change (the line only
                // names it).
                host.push_output(&format!("  {}: {e}", c.name));
                let _ = corridor_state::mark_out_of_date(&p.dir, &c.name, &format!("Rebuild failed: {e}"));
                sum.failed(Kind::Corridor, &c.name, e);
            }
        }
    }
    for a in &alignments {
        refresh_sections_into(host, p, Some(a), sum);
    }
}

/// `Main Road (+1 surface)`: a corridor's name with the corridor surfaces
/// rebuilt with it.
pub(crate) fn corridor_label(name: &str, surfaces: usize) -> String {
    match surfaces {
        0 => name.to_owned(),
        1 => format!("{name} (+1 surface)"),
        n => format!("{name} (+{n} surfaces)"),
    }
}

/// The corridors to rebuild: the out-of-date ones (or every one with `all`),
/// in name order. A stale state whose corridor is gone is dropped.
fn corridors_to_rebuild(p: &Project, all: bool) -> Vec<civil_engine::corridor::CorridorData> {
    let mut corridors = p.corridors();
    corridors.sort_by_key(|c| c.name.to_lowercase());
    if all {
        return corridors;
    }
    let mut out = Vec::new();
    for state in corridor_state::out_of_date(&p.dir) {
        match corridors.iter().find(|c| c.name.eq_ignore_ascii_case(&state.name)) {
            Some(c) => out.push(c.clone()),
            None if p.core().corridor_path(&state.name).is_file() => {}
            None => {
                let _ = corridor_state::clear_out_of_date(&p.dir, &state.name);
            }
        }
    }
    out
}

/// The surfaces to rebuild: the out-of-date ones (or, with `all`, every
/// surface with something to rebuild from), in rebuild order.
fn surfaces_to_rebuild_now(p: &Project, all: bool, sum: &mut Summary) -> Vec<SurfaceData> {
    if all {
        let list: Vec<SurfaceData> = p.surfaces().into_iter().filter(|s| !matches!(s.definition, Definition::Tin | Definition::Corridor { .. })).collect();
        return super::surface_dem::rebuild_order(list);
    }
    let names: Vec<String> = surface_state::out_of_date(&p.dir).into_iter().map(|s| s.name).collect();
    surfaces_to_rebuild(p, &names, sum, "Surface rebuilt")
}

/// `RD_REBUILD [CORRIDORS | SURFACES | <name> | * | LIST] [ALL]
/// [AUTOREBUILD=on|off]`: Civil 3D's Rebuild. Bare, it rebuilds every
/// surface and corridor that is out of date (and what depends on them);
/// `CORRIDORS` or `SURFACES` only that kind; `ALL` (or `*`) every one, out of
/// date or not; a name that one surface or corridor. `LIST` says what is out
/// of date, why, and each item's setting. With `AUTOREBUILD=` and a name,
/// sets whether that surface rebuilds when its points change (or that
/// corridor after a save that touches it) and rebuilds nothing.
pub fn rebuild(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (opts, _, rest) = split_args(args);
        // `Some(None)`: TOGGLE (F2.2, Civil Properties' button).
        let mut auto: Option<Option<bool>> = None;
        for (k, v) in &opts {
            match k.as_str() {
                "AUTOREBUILD" if v.eq_ignore_ascii_case("toggle") => auto = Some(None),
                "AUTOREBUILD" => auto = Some(Some(update::parse_on_off(v)?)),
                _ => return Err(format!("Unknown option '{k}' (AUTOREBUILD)")),
            }
        }
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let all = words.iter().any(|w| w.eq_ignore_ascii_case("ALL"));
        words.retain(|w| !w.eq_ignore_ascii_case("ALL"));
        let mut what = words.join(" ");
        // AUTOREBUILD= with no name: the corridor or surface selected in
        // the drawing (Civil Properties' Auto Rebuild button).
        if what.is_empty() && auto.is_some() {
            what = host
                .selection()
                .into_iter()
                .take(200)
                .filter_map(|h| Tag::read(host, h))
                .find(|t| t.kind == "CORR" || t.kind == "SURF")
                .map(|t| t.name)
                .ok_or("Select a corridor or a surface in the drawing first (or name one: RD_REBUILD <name> AUTOREBUILD=on|off)")?;
        }
        let (surfaces, corridors) = match what.to_ascii_uppercase().as_str() {
            "" => (true, true),
            "*" => (true, true),
            "CORRIDORS" => (false, true),
            "SURFACES" => (true, false),
            "LIST" => return list(host, &p),
            _ => return one(host, &p, &what, auto),
        };
        if auto.is_some() {
            return Err("AUTOREBUILD= needs a surface or corridor name: RD_REBUILD <name> AUTOREBUILD=on|off|toggle".into());
        }
        let all = all || what == "*";
        rebuild_now(host, &p, surfaces, corridors, all, false);
        Ok(())
    });
}

/// Rebuild the out-of-date surfaces and corridors (or every one with
/// `all`) and what depends on them, in one undo step, with the summary
/// line. With `own_only` (Resume), one whose own setting is off stays
/// marked and is listed instead.
fn rebuild_now(host: &mut dyn HostApi, p: &Project, surfaces: bool, corridors: bool, all: bool, own_only: bool) {
    let mut sum = Summary::default();
    let mut surfaces = if surfaces { surfaces_to_rebuild_now(p, all, &mut sum) } else { Vec::new() };
    if own_only {
        surfaces.retain(|s| {
            let st = surface_state::read(&p.dir, &s.name);
            if !st.auto_rebuild {
                sum.out_of_date(Kind::Surface, s.name.clone(), format!("auto rebuild off: {}", st.out_of_date.unwrap_or_default()));
            }
            st.auto_rebuild
        });
    }
    // Out-of-date intersections and cul-de-sacs first: what they
    // rebuild marks their corridors out of date for the list below.
    let stale_pieces = corridors && p.core().intersections().iter().any(|x| p.core().intersection_out_of_date(x).is_some())
        || corridors && p.core().culdesacs().iter().any(|x| p.core().culdesac_out_of_date(x).is_some());
    if stale_pieces {
        host.push_undo(&undo_cmd("RD_REBUILD"));
        super::intersection::rebuild_stale_into(host, p, &mut sum);
    }
    let mut corridors = if corridors { corridors_to_rebuild(p, all) } else { Vec::new() };
    if own_only {
        corridors.retain(|c| {
            let st = corridor_state::read(&p.dir, &c.name);
            if !st.rebuild_after_save {
                sum.out_of_date(Kind::Corridor, c.name.clone(), format!("rebuild after save off: {}", st.out_of_date.unwrap_or_default()));
            }
            st.rebuild_after_save
        });
    }
    if surfaces.is_empty() && corridors.is_empty() {
        push_summary_undo(host, &sum, (!stale_pieces).then_some("RD_REBUILD"));
        if !stale_pieces {
            host.push_info(&format!("Civil-OCS: nothing to rebuild in '{}': everything is up to date.", p.name));
        }
        return;
    }
    if !stale_pieces {
        host.push_undo(&undo_cmd("RD_REBUILD"));
    }
    let store = match p.points() {
        Ok(s) => s,
        Err(e) => {
            host.push_error(&format!("Civil-OCS: {e}"));
            return;
        }
    };
    let mut done = 0;
    for old in &surfaces {
        if rebuild_surface_into(host, p, &store, old, &mut sum) {
            done += 1;
        }
    }
    // A corridor the surface rebuild already rebuilt is not built twice.
    let corridors: Vec<_> = corridors
        .into_iter()
        .filter(|c| !sum.updated.iter().any(|i| i.kind == Kind::Corridor && i.name.split(" (+").next().unwrap_or(&i.name).eq_ignore_ascii_case(&c.name)))
        .collect();
    let n_corr = corridors.len();
    rebuild_corridors_into(host, p, &corridors, &mut sum);
    host.bump_geometry();
    host.set_dirty();
    push_summary(host, &sum);
    host.push_info(&format!(
        "Civil-OCS: rebuilt {done_surface} and {}{}.",
        plural(n_corr - sum.failed.iter().filter(|i| i.kind == Kind::Corridor).count(), "corridor"),
        if sum.failed.is_empty() { "" } else { "; see the failed ones above" }
    , done_surface = plural(done, "surface")));
}

/// `RD_AUTOREBUILD [ON|OFF|TOGGLE]` (bare: toggle): the project's master
/// switch (F2). Paused, every edit saves and marks what depends on it out
/// of date, and nothing heavy rebuilds (surfaces, corridors and what
/// follows them). Back ON, everything out of date whose own setting is on
/// rebuilds at once, in one undo step.
pub fn auto_rebuild(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let was = update::auto_rebuild_on(&p.dir);
        let on = match args.trim().to_ascii_uppercase().as_str() {
            "" | "TOGGLE" => !was,
            "ON" | "RESUME" => true,
            "OFF" | "PAUSE" => false,
            other => return Err(format!("RD_AUTOREBUILD takes ON, OFF or TOGGLE (got '{other}')")),
        };
        if on == was {
            host.push_info(&format!("Civil-OCS: Auto rebuild is already {}.", if on { "on" } else { "paused" }));
            return Ok(());
        }
        update::set_auto_rebuild(&p.dir, on)?;
        if !on {
            // A21: both lines are Info, in plain case, and name the button
            // (its label; it closes every tab's Update group), not a command.
            host.push_info(&format!("Civil-OCS: Auto rebuild paused. Edits mark things out of date; {} rebuilds now.", button_label("RD_REBUILD")));
            return Ok(());
        }
        host.push_info("Civil-OCS: Auto rebuild on.");
        rebuild_now(host, &p, true, true, false, true);
        Ok(())
    });
}

/// What is out of date, why, and each item's setting.
fn list(host: &mut dyn HostApi, p: &Project) -> Result<(), String> {
    if !update::auto_rebuild_on(&p.dir) {
        host.push_output(&say_the_buttons("  Auto rebuild is PAUSED for this project (RD_AUTOREBUILD resumes)."));
    }
    let surfaces = surface_state::out_of_date(&p.dir);
    let corridors = corridor_state::out_of_date(&p.dir);
    for s in &surfaces {
        host.push_output(&format!("  surface {}: OUT OF DATE ({}); auto rebuild {}", s.name, s.out_of_date.as_deref().unwrap_or_default(), on_off(s.auto_rebuild)));
    }
    for c in &corridors {
        host.push_output(&format!(
            "  corridor {}: OUT OF DATE ({}); rebuild after save {}",
            c.name,
            c.out_of_date.as_deref().unwrap_or_default(),
            on_off(c.rebuild_after_save)
        ));
    }
    let core = p.core();
    let mut pieces = 0;
    for x in core.intersections() {
        if let Some(why) = core.intersection_out_of_date(&x) {
            host.push_output(&format!("  intersection {}: OUT OF DATE ({why})", x.name));
            pieces += 1;
        }
    }
    for x in core.culdesacs() {
        if let Some(why) = core.culdesac_out_of_date(&x) {
            host.push_output(&format!("  cul-de-sac {}: OUT OF DATE ({why})", x.name));
            pieces += 1;
        }
    }
    if surfaces.is_empty() && corridors.is_empty() && pieces == 0 {
        host.push_info(&format!("Civil-OCS: nothing is out of date in '{}'.", p.name));
    } else {
        let extra = if pieces > 0 { format!(", {pieces} {}", one_or(pieces, "intersection or cul-de-sac", "intersections or cul-de-sacs")) } else { String::new() };
        host.push_info(&say_the_buttons(&format!("Civil-OCS: {} and {}{extra} out of date; RD_REBUILD rebuilds them.", plural(surfaces.len(), "surface"), plural(corridors.len(), "corridor"))));
    }
    Ok(())
}

fn on_off(b: bool) -> &'static str {
    if b {
        "on"
    } else {
        "off"
    }
}

/// One corridor or surface by name: set its setting, or rebuild it.
fn one(host: &mut dyn HostApi, p: &Project, what: &str, auto: Option<Option<bool>>) -> Result<(), String> {
    let corridors = p.corridors();
    let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
    if let Some(i) = find_named(&names, what) {
        let c = corridors[i].clone();
        if let Some(on) = auto {
            let on = on.unwrap_or_else(|| !corridor_state::read(&p.dir, &c.name).rebuild_after_save);
            corridor_state::set_rebuild_after_save(&p.dir, &c.name, on)?;
            let state = corridor_state::read(&p.dir, &c.name);
            host.push_info(&say_the_buttons(&format!(
                "Civil-OCS: corridor '{}' rebuilds after a save: {}.{}",
                c.name,
                on_off(on),
                match state.out_of_date {
                    Some(why) => format!(" It is out of date ({why}): RD_REBUILD rebuilds it."),
                    None => String::new(),
                }
            )));
            return Ok(());
        }
        host.push_undo(&undo_cmd("RD_REBUILD"));
        let mut sum = Summary::default();
        rebuild_corridors_into(host, p, std::slice::from_ref(&c), &mut sum);
        host.bump_geometry();
        host.set_dirty();
        push_summary(host, &sum);
        return match sum.failed.first() {
            Some(f) => Err(format!("corridor '{}' was not rebuilt and keeps its old geometry: {}. To change: {}.", c.name, f.why, crate::corridor_watch::hint(&f.why))),
            None => {
                host.push_info(&format!("Civil-OCS: corridor '{}' rebuilt.", c.name));
                Ok(())
            }
        };
    }
    let s = p.surface(what).map_err(|e| {
        let corrs = if names.is_empty() { String::new() } else { format!("; corridors: {}", names.join(", ")) };
        format!("{e}{corrs}")
    })?;
    if let Some(on) = auto {
        let on = on.unwrap_or_else(|| !surface_state::read(&p.dir, &s.name).auto_rebuild);
        surface_state::set_auto_rebuild(&p.dir, &s.name, on)?;
        let state = surface_state::read(&p.dir, &s.name);
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: surface '{}' rebuilds when its points change: {}.{}",
            s.name,
            on_off(on),
            match state.out_of_date {
                Some(why) => format!(" It is out of date ({why}): RD_REBUILD rebuilds it."),
                None => String::new(),
            }
        )));
        return Ok(());
    }
    host.push_undo(&undo_cmd("RD_REBUILD"));
    let store = p.points()?;
    let mut sum = Summary::default();
    let list = surfaces_to_rebuild(p, std::slice::from_ref(&s.name), &mut sum, &format!("Surface '{}' was rebuilt", s.name));
    let mut done = 0;
    for old in &list {
        if rebuild_surface_into(host, p, &store, old, &mut sum) {
            done += 1;
        }
    }
    host.bump_geometry();
    host.set_dirty();
    push_summary(host, &sum);
    match sum.failed.iter().find(|f| f.kind == Kind::Surface && f.name.eq_ignore_ascii_case(&s.name)) {
        Some(f) => Err(format!("surface '{}' was not rebuilt: {}", s.name, f.why)),
        None => {
            host.push_info(&format!("Civil-OCS: rebuilt {done_surface}.", done_surface = plural(done, "surface")));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{with_config, TestHost};
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::corridor::CorridorData;
    use civil_engine::points::{CogoPoint, PointStore};
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::Point;

    /// A project with four points in a square at `z` and the surface `EG`
    /// built from all of them.
    fn point_project(tag: &str, z: f64) -> Project {
        let p = crate::project::tests::temp_project(tag);
        let mut store = PointStore::default();
        let pts = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0)]
            .iter()
            .enumerate()
            .map(|(i, &(n, e))| CogoPoint { number: i as u32 + 1, name: None, northing: n, easting: e, elevation: Some(z), desc: "GRD".into(), layer: None })
            .collect();
        store.add(pts, None);
        p.save_points(&store).unwrap();
        let definition = Definition::Points { groups: vec!["*".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
        let (s, _, _) = SurfaceData::build("EG", definition, &store).unwrap();
        p.save_surface(&s).unwrap();
        p
    }

    fn top_z(p: &Project) -> f64 {
        p.surface("EG").unwrap().tin.z_range().1
    }

    fn lines(host: &TestHost) -> String {
        host.infos.join("\n")
    }

    #[test]
    fn a_point_change_rebuilds_the_surface_by_itself_and_ends_with_the_line() {
        let p = point_project("rebuild-auto", 10.0);
        let mut host = TestHost::new();
        with_config(&p, || super::super::point_edit(&mut host, "1 DZ=5"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(top_z(&p), 15.0, "the surface followed the point");
        assert!(lines(&host).contains("Updated: surface EG."), "{}", lines(&host));
        assert!(surface_state::out_of_date(&p.dir).is_empty(), "a rebuild clears the mark");
        // The rebuild sits in the command's undo group, opened once.
        assert_eq!(host.undo, vec!["Edit Points".to_string()]);
    }

    #[test]
    fn with_auto_rebuild_off_the_surface_waits_and_rd_rebuild_rebuilds_it() {
        let p = point_project("rebuild-manual", 10.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            rebuild(&mut host, "EG AUTOREBUILD=off");
            assert!(lines(&host).contains("rebuilds when its points change: off"), "{}", lines(&host));
            assert!(!surface_state::read(&p.dir, "EG").auto_rebuild);
            host.infos.clear();

            super::super::point_edit(&mut host, "1 DZ=5");
            assert_eq!(top_z(&p), 10.0, "the surface waits");
            assert_eq!(surface_state::read(&p.dir, "EG").out_of_date.as_deref(), Some("Points changed"));
            assert!(lines(&host).contains("Out of date: surface EG (auto rebuild off: Points changed)."), "{}", lines(&host));
            host.infos.clear();

            rebuild(&mut host, "LIST");
            assert!(lines(&host).contains("surface EG: OUT OF DATE (Points changed); auto rebuild off"), "{}", lines(&host));
            host.infos.clear();

            // Bare: everything out of date.
            rebuild(&mut host, "");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(top_z(&p), 15.0);
            assert!(surface_state::out_of_date(&p.dir).is_empty());
            assert!(lines(&host).contains("Updated: surface EG."), "{}", lines(&host));
            assert!(lines(&host).contains("rebuilt 1 surface and 0 corridors"), "{}", lines(&host));
            assert!(!surface_state::read(&p.dir, "EG").auto_rebuild, "a rebuild keeps the setting");
            host.infos.clear();

            rebuild(&mut host, "");
            assert!(lines(&host).contains("everything is up to date"), "{}", lines(&host));
            assert!(host.errors.is_empty(), "{:?}", host.errors);

            // The setting needs a name or a selected object; an unknown
            // name says what exists.
            rebuild(&mut host, "AUTOREBUILD=on");
            assert!(host.errors.last().unwrap().contains("Select a corridor or a surface"), "{:?}", host.errors);
            rebuild(&mut host, "Nope");
            assert!(host.errors.last().unwrap().contains("No surface named 'Nope'"), "{:?}", host.errors);
        });
    }

    #[test]
    fn rd_surfrebuild_still_rebuilds_a_named_surface_and_says_so_once() {
        let p = point_project("rebuild-surfrebuild", 10.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            rebuild(&mut host, "EG AUTOREBUILD=off");
            super::super::point_edit(&mut host, "2 DZ=7");
            host.infos.clear();
            super::super::surf_rebuild(&mut host, "EG");
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(top_z(&p), 17.0);
        let text = lines(&host);
        assert_eq!(text.matches("Updated: surface EG.").count(), 1, "{text}");
        assert!(surface_state::out_of_date(&p.dir).is_empty());
    }

    /// A project with alignment `Main` (0 to 100), design profile `FG`,
    /// composer copy `Road` and corridor `Main Road`.
    fn corridor_project(tag: &str) -> Project {
        let p = crate::project::tests::temp_project(tag);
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
            targets: Vec::new(),
            elevation_targets: Vec::new(),
            regions: Vec::new(),
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        p
    }

    #[test]
    fn a_corridor_is_set_listed_and_rebuilt_by_name_or_by_kind() {
        let p = corridor_project("rebuild-corridor");
        let mut host = TestHost::new();
        with_config(&p, || {
            rebuild(&mut host, "CORRIDORS");
            assert!(lines(&host).contains("everything is up to date"), "{}", lines(&host));
            host.infos.clear();

            rebuild(&mut host, "Main_Road AUTOREBUILD=off");
            assert!(lines(&host).contains("corridor 'Main Road' rebuilds after a save: off"), "{}", lines(&host));
            assert!(!corridor_state::read(&p.dir, "Main Road").rebuild_after_save);
            host.infos.clear();

            corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
            rebuild(&mut host, "LIST");
            assert!(lines(&host).contains("corridor Main Road: OUT OF DATE (Alignment 'Main' was saved); rebuild after save off"), "{}", lines(&host));
            host.infos.clear();

            // The panel's button: the out-of-date corridors, no pick.
            rebuild(&mut host, "CORRIDORS");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert!(lines(&host).contains("Updated: corridor Main Road."), "{}", lines(&host));
            assert!(corridor_state::out_of_date(&p.dir).is_empty(), "a rebuild clears the mark");
            assert_eq!(host.undo, vec!["Rebuild Out of Date".to_string()]);
            host.infos.clear();

            // By name, and the ribbon's every-corridor form.
            rebuild(&mut host, "Main_Road");
            assert!(lines(&host).contains("corridor 'Main Road' rebuilt"), "{}", lines(&host));
            host.infos.clear();
            rebuild(&mut host, "CORRIDORS ALL");
            assert!(lines(&host).contains("Updated: corridor Main Road."), "{}", lines(&host));
            assert!(host.errors.is_empty(), "{:?}", host.errors);
        });
    }

    #[test]
    fn a_corridor_that_does_not_build_stays_marked_and_the_line_says_failed() {
        let p = corridor_project("rebuild-corridor-fails");
        // Its profile is gone: the build is refused.
        std::fs::remove_file(p.core().profile_path("Main", "FG")).unwrap();
        corridor_state::mark_out_of_date(&p.dir, "Main Road", "x").unwrap();
        let mut host = TestHost::new();
        with_config(&p, || rebuild(&mut host, ""));
        let text = lines(&host);
        assert!(text.contains("failed: corridor Main Road ("), "{text}");
        assert!(host.errors.is_empty(), "the bare form reports in the line, not as an error: {:?}", host.errors);
        let state = corridor_state::read(&p.dir, "Main Road");
        assert!(state.out_of_date.as_deref().is_some_and(|w| w.starts_with("Rebuild failed:")), "{state:?}");
        // By name, the failure is the command's error with what to change.
        with_config(&p, || rebuild(&mut host, "Main_Road"));
        assert!(host.errors.last().unwrap().contains("was not rebuilt"), "{:?}", host.errors);
    }

    #[test]
    fn paused_marks_only_and_resume_rebuilds_what_waits() {
        let p = point_project("rebuild-paused", 10.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            auto_rebuild(&mut host, "");
            assert!(lines(&host).contains("Auto rebuild paused."), "{}", lines(&host));
            assert!(!update::auto_rebuild_on(&p.dir));
            host.infos.clear();
            // An edit saves and marks; the surface keeps its old shape.
            super::super::point_edit(&mut host, "1 DZ=5");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(top_z(&p), 10.0, "paused: not rebuilt");
            assert!(lines(&host).contains("Out of date: surface EG (auto rebuild paused: Points changed)."), "{}", lines(&host));
            host.infos.clear();
            rebuild(&mut host, "LIST");
            assert!(lines(&host).contains("Auto rebuild is PAUSED"), "{}", lines(&host));
            host.infos.clear();
            auto_rebuild(&mut host, "OFF");
            assert!(lines(&host).contains("already paused"), "{}", lines(&host));
            host.infos.clear();
            host.undo.clear();
            // Resume: rebuilt at once, in one undo step.
            auto_rebuild(&mut host, "ON");
            assert!(host.errors.is_empty(), "{:?}", host.errors);
            assert_eq!(top_z(&p), 15.0);
            assert!(lines(&host).contains("Auto rebuild on.") && lines(&host).contains("Updated: surface EG."), "{}", lines(&host));
            assert_eq!(host.undo, vec!["Rebuild Out of Date".to_string()]);
            assert!(surface_state::out_of_date(&p.dir).is_empty());
            auto_rebuild(&mut host, "maybe");
            assert!(host.errors.last().unwrap().contains("ON, OFF or TOGGLE"), "{:?}", host.errors);
        });
    }

    #[test]
    fn resume_leaves_an_item_set_off_marked() {
        let p = corridor_project("rebuild-resume-own");
        let mut host = TestHost::new();
        with_config(&p, || {
            rebuild(&mut host, "Main_Road AUTOREBUILD=off");
            auto_rebuild(&mut host, "OFF");
            corridor_state::mark_out_of_date(&p.dir, "Main Road", "Alignment 'Main' was saved").unwrap();
            host.infos.clear();
            auto_rebuild(&mut host, "TOGGLE");
            assert!(update::auto_rebuild_on(&p.dir));
            assert!(lines(&host).contains("corridor Main Road (rebuild after save off: Alignment 'Main' was saved)"), "{}", lines(&host));
            assert_eq!(corridor_state::out_of_date(&p.dir).len(), 1, "its own setting is off: still waiting");
            // RD_REBUILD still rebuilds it.
            rebuild(&mut host, "");
            assert!(corridor_state::out_of_date(&p.dir).is_empty());
        });
    }

    #[test]
    fn another_project_setting_keeps_the_pause() {
        let p = point_project("rebuild-paused-keep", 10.0);
        update::set_auto_rebuild(&p.dir, false).unwrap();
        p.set_label_scale(1.5).unwrap();
        assert!(!update::auto_rebuild_on(&p.dir), "saving the label size keeps auto_rebuild");
    }

    /// Review of F2.3: a cue is never drawn or removed with no undo step
    /// open (the host records nothing then). A paused point change whose
    /// command drew nothing opens the step for its cue, once; RD_REBUILD
    /// with nothing left to rebuild opens one to take a leftover cue away,
    /// and none when there is nothing to change.
    #[test]
    fn a_cue_change_alone_opens_the_undo_step() {
        let p = point_project("rebuild-cue-undo", 10.0);
        let mut host = TestHost::new();
        let cues = |host: &TestHost| host.on_layer(crate::stale_cue::LAYER_STALE).len();
        with_config(&p, || {
            super::super::surface::draw_surface(&mut host, &p, &p.surface("EG").unwrap());
            update::set_auto_rebuild(&p.dir, false).unwrap();
            let store = p.points().unwrap();
            after_points(&mut host, &p, &store, &store, &[1], Some("RD_POINTGROUP"));
            assert_eq!(cues(&host), 1);
            assert_eq!(host.undo, ["Point Groups"], "the cue's own step");
            after_points(&mut host, &p, &store, &store, &[1], Some("RD_POINTGROUP"));
            assert_eq!((cues(&host), host.undo.len()), (1, 1), "already marked: no second cue, no empty step");
            // The mark cleared behind the drawing's back: bare RD_REBUILD
            // finds nothing to rebuild and removes the cue in a step.
            surface_state::clear_out_of_date(&p.dir, "EG").unwrap();
            host.undo.clear();
            rebuild(&mut host, "");
            assert_eq!(cues(&host), 0);
            assert_eq!(host.undo, ["Rebuild Out of Date"]);
            rebuild(&mut host, "");
            assert_eq!(host.undo, ["Rebuild Out of Date"], "nothing to change: no step");
        });
    }
}
