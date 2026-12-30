// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_RESTORE`: take a project change back from OCS.
//!
//! OCS's undo puts the drawing back, never the project folder, so after a
//! grip drag or a region edit Ctrl+Z alone leaves the drawing and the
//! project apart. Every such change is a save in the project's version
//! history; this command puts one back without opening the editor window's
//! Restore list. The restore is itself a save (so `RD_RESTORE LAST` again
//! brings the change back), and it is not marked `drawn`: the history
//! watcher redraws what it touched, as after the editor's Restore. What the
//! watcher does not draw (sample lines and section views, points, parcels,
//! traverses) this command redraws itself.

use civil_engine::history::{self, SaveManifest};

use super::*;

/// How many saves the list shows.
const LISTED: usize = 10;

/// What a save touched, by name, for a list line or the done message.
fn touched(s: &SaveManifest) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (word, names) in [("alignment", &s.alignments), ("corridor", &s.corridors), ("surface", &s.surfaces), ("network", &s.networks)] {
        if !names.is_empty() {
            parts.push(format!("{word} {}", names.join(", ")));
        }
    }
    if parts.is_empty() {
        plural(s.files.len(), "file")
    } else {
        parts.join("; ")
    }
}

/// The save `arg` names among `saves` (newest first): `LAST`, or its number
/// in the list.
fn chosen<'a>(saves: &'a [SaveManifest], arg: &str) -> Result<&'a SaveManifest, String> {
    if saves.is_empty() {
        return Err("the project's version history is empty: nothing to take back".into());
    }
    let shown = saves.len().min(LISTED);
    let n = if arg.eq_ignore_ascii_case("LAST") {
        1
    } else {
        arg.parse::<usize>()
            .ok()
            .filter(|n| (1..=shown).contains(n))
            .ok_or_else(|| format!("RD_RESTORE takes LAST, LIST or a number from its list (1 to {shown}), not '{arg}'"))?
    };
    Ok(&saves[n - 1])
}

/// `RD_RESTORE [LAST|<n>|LIST]`: bare or `LIST` shows the newest saves;
/// `LAST` takes the newest back, `<n>` the one with that number.
pub fn restore(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let core = p.core();
        let saves = history::saves(&core);
        let arg = args.trim();
        if arg.is_empty() || arg.eq_ignore_ascii_case("LIST") {
            if saves.is_empty() {
                host.push_info(&format!("Civil-OCS: project '{}' has no saves to take back yet.", p.name));
                return Ok(());
            }
            host.push_info(&say_the_buttons(&format!(
                "Civil-OCS: the last {} of '{}', newest first (RD_RESTORE LAST takes the newest back; for another, type RD_RESTORE <n>):",
                plural(saves.len().min(LISTED), "save"),
                p.name
            )));
            for (i, s) in saves.iter().take(LISTED).enumerate() {
                // A save labelled with its command reads as that button.
                host.push_output(&format!("  {}. {}  {}  ({})", i + 1, civil_engine::format::local_time(&s.time), undo_cmd(&s.label), touched(s)));
            }
            return Ok(());
        }
        let save = chosen(&saves, arg)?;
        // The points as drawn now, for the redraw after a save of theirs
        // is put back (the layers to erase, the surfaces to mark).
        let points_before = (p.points().unwrap_or_default(), p.desc_keys());
        let applied = history::restore(&core, &save.id)?;
        // Sample lines and section views are not the history watcher's:
        // this command draws them again itself, in one undo step.
        let paths: Vec<&str> = applied.changes.iter().map(|c| c.path.as_str()).collect();
        redraw_sections(host, &p, &paths);
        redraw_points(host, &p, &paths, &points_before.0, &points_before.1);
        redraw_parcels(host, &p, &paths);
        redraw_traverses(host, &p, &paths);
        // The history watcher redraws the points after an outside restore;
        // this one's are drawn here, in this command's undo step.
        crate::point_watch::command_drew(&applied.save.id);
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: took back '{}' ({}): {} put back. The drawing follows by itself; RD_RESTORE LAST brings the change back.",
            applied.restored.label,
            touched(&applied.restored),
            plural(applied.changes.len(), "file")
        )));
        // An assembly rename took the library's file with it: say whether
        // its old name is back there too.
        if let Some(library) = &applied.library {
            host.push_output(&format!("  {}{}", if library.problem.is_some() { "warning: " } else { "" }, library.sentence()));
        }
        Ok(())
    });
}

/// After a restore that put back the points and point groups
/// (`points.json`) or the description keys (`desckeys.json`): the points
/// are redrawn where they are drawn (one undo step), the profile views that
/// project points follow, and the surfaces built from points that differ
/// are rebuilt or marked out of date, as after any point command. `before`
/// and `keys` are the points and keys as they were. True when the drawing
/// was redrawn.
fn redraw_points(host: &mut dyn HostApi, p: &Project, changed: &[&str], before: &civil_engine::points::PointStore, keys: &[civil_engine::points::DescKey]) -> bool {
    if !changed.iter().any(|c| *c == "points.json" || *c == "desckeys.json") {
        return false;
    }
    let store = match p.points() {
        Ok(s) => s,
        Err(e) => {
            host.push_output(&format!("  warning: the points were not redrawn: {e}"));
            return false;
        }
    };
    // Drawn on the old layers (the old keys' too), or all hidden before.
    let old_layers = draw::point_layers(keys, &before.points);
    let drawn = before.all_hidden() || super::points::points_drawn(host, p, &before.points) || super::points::points_drawn_on(host, &old_layers);
    let projected = !super::profile::views_projecting(&p.profile_views(), None).is_empty();
    if drawn || projected {
        host.push_undo(&undo_cmd("RD_RESTORE"));
    }
    if drawn {
        super::points::erase_points(host, &old_layers);
        if let Err(e) = super::points::draw_points(host, p, &store, &before.points) {
            host.push_output(&format!("  warning: the points were not redrawn: {e}"));
        }
        host.bump_geometry();
        host.set_dirty();
    }
    if projected {
        super::profile::refresh_point_views(host, p, None, None);
        host.set_dirty();
    }
    // Every point that is not what it was, by number.
    let was: std::collections::HashMap<u32, &civil_engine::points::CogoPoint> = before.points.iter().map(|q| (q.number, q)).collect();
    let now: std::collections::HashMap<u32, &civil_engine::points::CogoPoint> = store.points.iter().map(|q| (q.number, q)).collect();
    let mut numbers: Vec<u32> = was.iter().filter(|(n, q)| now.get(*n) != Some(*q)).map(|(n, _)| *n).collect();
    numbers.extend(now.keys().filter(|n| !was.contains_key(*n)));
    numbers.sort_unstable();
    super::rebuild::after_points(host, p, before, &store, &numbers, (!(drawn || projected)).then_some("RD_RESTORE"));
    drawn
}

/// After a restore that put back sample line groups (`samplelines/…`) or
/// the section views' places (`sectionviews.json`): redraw every group
/// drawn here from the project as it is now (its plan lines where they are
/// drawn, its views where they are), and erase what the project no longer
/// has. One undo step; nothing is added that was not drawn. How many
/// groups were redrawn or erased.
fn redraw_sections(host: &mut dyn HostApi, p: &Project, changed: &[&str]) -> usize {
    if !changed.iter().any(|c| c.starts_with("samplelines/") || *c == "sectionviews.json") {
        return 0;
    }
    let layers = &crate::sview::SECTION_LAYERS;
    let lines = draw::drawn_names(host, layers, "SAMP");
    let views = draw::drawn_names(host, layers, "SVIEW");
    let has = |list: &[String], n: &str| list.iter().any(|x| x.eq_ignore_ascii_case(n));
    let mut names = lines.clone();
    names.extend(views.iter().filter(|v| !has(&lines, v)).cloned());
    if names.is_empty() {
        return 0;
    }
    host.push_undo(&undo_cmd("RD_RESTORE"));
    for name in &names {
        let (plan, drawn_views) = (has(&lines, name), has(&views, name));
        let group = super::object_tools::tagged_group(p, name).and_then(|(alignment, group)| {
            let a = load(host, &alignment).ok()?;
            let g = p.sample_groups(&alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&group))?;
            Some((a, g))
        });
        let redrawn = match &group {
            Some((a, g)) => redraw_group(host, p, a, g, plan, drawn_views),
            // Gone from the project: its drawing goes too.
            None => {
                for kind in ["SAMP", "SVIEW"] {
                    draw::erase_tagged(host, layers, &Tag { kind: kind.into(), name: name.clone(), owner: None });
                }
                Ok(())
            }
        };
        if let Err(e) = redrawn {
            host.push_output(&format!("  warning: '{name}' was not redrawn: {e}"));
        }
    }
    host.bump_geometry();
    host.set_dirty();
    names.len()
}

/// After a restore that put back a parcel site (`parcels/<site>/…`): every
/// site drawn here is redrawn from the project as it is now (its lines and
/// labels, and each table at the place the site keeps for it, drawn or
/// not: the tables are back where they were), and a site the project no
/// longer has is erased with its tables. A table whose place the site does
/// not hold (drawn before places were kept) stays as drawn. One undo step;
/// no site is added that was not drawn. How many sites were redrawn or
/// erased.
fn redraw_parcels(host: &mut dyn HostApi, p: &Project, changed: &[&str]) -> usize {
    use crate::parceldraw as pdraw;
    if !changed.iter().any(|c| c.starts_with("parcels/")) {
        return 0;
    }
    let names = draw::drawn_names(host, &[pdraw::LAYER_PROP_LINE, pdraw::LAYER_PROP_LABL], "PARCEL");
    if names.is_empty() {
        return 0;
    }
    let sites = civil_engine::parcel::sites(&p.dir);
    host.push_undo(&undo_cmd("RD_RESTORE"));
    for name in &names {
        match sites.iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
            Some(s) => {
                super::parcels::draw_site(host, p, s);
                super::parcels::draw_tables(host, p, s, true);
            }
            None => {
                draw::erase_tagged(host, &[pdraw::LAYER_PROP_LINE, pdraw::LAYER_PROP_LABL], &pdraw::tag(name));
                for kind in ["AREA", "LINE", "CURVE"] {
                    draw::erase_tagged(host, &[pdraw::LAYER_PROP], &pdraw::table_tag(name, kind));
                }
            }
        }
    }
    host.bump_geometry();
    host.set_dirty();
    names.len()
}

/// After a restore that put back a traverse (`survey/<name>.json`): every
/// traverse drawn here is redrawn from the project as it is now, and one
/// the project no longer has is erased. One undo step; nothing is added
/// that was not drawn. How many traverses were redrawn or erased.
fn redraw_traverses(host: &mut dyn HostApi, p: &Project, changed: &[&str]) -> usize {
    use super::survey::{LAYER_SURV_SETUP, LAYER_SURV_TRAV};
    if !changed.iter().any(|c| c.starts_with("survey/")) {
        return 0;
    }
    let layers = [LAYER_SURV_TRAV, LAYER_SURV_SETUP];
    let names = draw::drawn_names(host, &layers, "TRAV");
    if names.is_empty() {
        return 0;
    }
    let all = civil_engine::survey::all(&p.dir);
    host.push_undo(&undo_cmd("RD_RESTORE"));
    for name in &names {
        match all.iter().find(|t| t.name.eq_ignore_ascii_case(name)) {
            Some(t) => {
                if let Err(e) = super::survey::draw_traverse(host, p, t) {
                    host.push_output(&format!("  warning: traverse '{name}' was not redrawn: {e}"));
                }
            }
            None => {
                draw::erase_tagged(host, &layers, &Tag::bare("TRAV", name));
            }
        }
    }
    host.bump_geometry();
    host.set_dirty();
    names.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(id: &str, label: &str) -> SaveManifest {
        SaveManifest {
            id: id.into(),
            time: "2026-11-19T10:00:00Z".into(),
            label: label.into(),
            alignments: vec!["Main".into()],
            files: Vec::new(),
            deleted: Vec::new(),
            renamed: Vec::new(),
            view_alignments: Vec::new(),
            surfaces: Vec::new(),
            corridors: vec!["Road".into()],
            networks: Vec::new(),
            drawn: true,
        }
    }

    #[test]
    fn last_is_the_newest_and_a_number_is_its_place_in_the_list() {
        let saves = [save("b", "Move PI"), save("a", "RD_CORRREGION")];
        assert_eq!(chosen(&saves, "LAST").unwrap().id, "b");
        assert_eq!(chosen(&saves, "last").unwrap().id, "b");
        assert_eq!(chosen(&saves, "2").unwrap().id, "a");
        assert!(chosen(&saves, "3").unwrap_err().contains("1 to 2"));
        assert!(chosen(&saves, "0").is_err());
        assert!(chosen(&[], "LAST").unwrap_err().contains("empty"));
    }

    #[test]
    fn a_save_is_described_by_what_it_touched() {
        assert_eq!(touched(&save("a", "x")), "alignment Main; corridor Road");
        let mut bare = save("a", "x");
        bare.alignments.clear();
        bare.corridors.clear();
        assert_eq!(touched(&bare), "0 files");
    }
}
