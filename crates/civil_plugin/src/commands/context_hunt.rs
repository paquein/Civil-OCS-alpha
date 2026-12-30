// SPDX-License-Identifier: GPL-3.0-only
//! "The object's verbs where the object is" (workflow polish pass, batch
//! 5), through the plugin's own dispatcher on a fake host: every button of
//! a contextual tab (`civil_ribbon::CONTEXT_TABS`) is pressed with an
//! object of the tab's kind selected, and must go on with that object.
//!
//! The fixture has two of everything, and the selected one is never the
//! one a command would open on by itself (`Side Road`, its view `V2`, its
//! corridor `Side Corr`, the surface `FG`): a button that shows it was
//! given it by the selection.

use ocs_plugin_api::dialog::{DialogControl, DialogDef};

use super::dialogs_hunt::{discard, dispatch, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;

/// The object selected for a tab of `kind`: its tag, and the names a
/// command that took it shows (its own, the road it is on, or that road's
/// corridor, which Edit Corridor opens).
fn selected_object(kind: &str) -> (Tag, &'static [&'static str]) {
    match kind {
        "ALIGN" => (Tag::alignment("Side Road"), &["Side Road", "Side Corr"]),
        "PVIEW" => (Tag::profile_view("V2"), &["V2", "Side Road", "Side FG", "Side Corr"]),
        "PROFILE" => (Tag::profile("V2", "Side FG"), &["V2", "Side Road", "Side FG", "Side Corr"]),
        "CORR" => (Tag::corridor("Side Corr"), &["Side Corr", "Side Road"]),
        "SURF" => (Tag::surface("FG"), &["FG"]),
        other => panic!("no fixture for a tab of kind {other}"),
    }
}

/// The two-road project with a profile view on each road, and a host in
/// whose drawing one piece of the object of `kind` is selected.
fn fixture(kind: &str, tag: &str) -> (Project, TestHost) {
    let p = two_road_project(tag);
    // A PVI between the ends, for the vertical curve tool to have a place.
    let mut fg = p.profiles("Side Road").into_iter().find(|q| q.name == "Side FG").expect("the fixture's design profile");
    fg.pvis.insert(1, civil_engine::profile::Pvi::new(150.0, 12.0));
    p.save_profile(&fg).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || {
        dispatch(&mut host, "RD_ALIGNDRAW Side Road");
        dispatch(&mut host, "RD_PROFILEVIEW AT=100:200 NAME=V1 Main Road");
        dispatch(&mut host, "RD_PROFILEVIEW AT=100:900 NAME=V2 Side Road");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let (object, _) = selected_object(kind);
    let drawn = host.doc.entities().map(|e| e.common().handle).find(|h| host.records.get(&u64::from(*h)).and_then(Tag::from_record).is_some_and(|t| t.same_as(&object)));
    let piece = drawn.unwrap_or_else(|| {
        // Not drawn by the fixture (a corridor, a surface): one tagged
        // line stands for it, as a click on the drawn object would give.
        let line = ocs_plugin_api::host::codec::entities::Line::from_points(ocs_plugin_api::host::codec::types::Vector3::new(0.0, 0.0, 0.0), ocs_plugin_api::host::codec::types::Vector3::new(10.0, 0.0, 0.0));
        let before: Vec<Handle> = host.doc.entities().map(|e| e.common().handle).collect();
        crate::draw::add_tagged(&mut host, vec![EntityType::Line(line)], &object);
        host.doc.entities().map(|e| e.common().handle).find(|h| !before.contains(h)).expect("the tagged line")
    });
    host.selected = vec![piece];
    host.infos.clear();
    host.errors.clear();
    host.undo.clear();
    host.started.clear();
    host.interactive = 0;
    (p, host)
}

/// What a dialog opens on: its title and texts, every dropdown's chosen
/// option and every text field's value with the label in front, and the
/// boxes that are ticked.
fn opens_on(def: &DialogDef) -> Vec<String> {
    fn walk(c: &DialogControl, out: &mut Vec<String>) {
        match c {
            DialogControl::Choice { label, options, default_index, .. } => out.push(format!("{label} = {}", options.get(*default_index).cloned().unwrap_or_default())),
            DialogControl::Text { label, default, .. } => out.push(format!("{label} = {default}")),
            DialogControl::InfoText { text, .. } => out.push(text.clone()),
            DialogControl::Checkbox { label, default: true, .. } => out.push(format!("ticked: {label}")),
            DialogControl::Row { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![def.title.clone()];
    def.rows.iter().flat_map(|r| r.controls.iter()).for_each(|c| walk(c, &mut out));
    out
}

/// Everything a press showed: what it said, the prompt it left, and what
/// its dialog opens on.
fn shown(host: &TestHost) -> Vec<String> {
    let mut out: Vec<String> = host.infos.iter().chain(&host.errors).cloned().collect();
    for c in &host.started {
        match c.modal_dialog() {
            Some(def) => out.extend(opens_on(&def)),
            None => out.push(c.prompt()),
        }
    }
    out.retain(|l| !l.contains("PI grips not declared"));
    out
}

/// Whether `line` names `name` as a word of its own (`FG`, not `Side FG`).
fn names(line: &str, name: &str) -> bool {
    line.match_indices(name).any(|(at, _)| {
        let (before, after) = (&line[..at], &line[at + name.len()..]);
        let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
        edge(before.chars().next_back()) && edge(after.chars().next()) && !(name == "FG" && before.ends_with("Side "))
    })
}

/// The buttons that act on every object of the kind at once, the selected
/// one with them: nothing is chosen, so nothing is shown to hold against
/// the selection.
const WHOLE_KIND: [&str; 2] = ["RD_REBUILD SURFACES", "RD_REBUILD CORRIDORS"];

/// Done-when of batch 5: a contextual tab lists only commands that accept
/// its kind of object. Each button, pressed with the object selected,
/// goes on with it (it says so, opens its window or its dialog on it, or
/// starts its pick in it) and never asks which object.
#[test]
fn every_contextual_button_goes_on_with_the_selected_object() {
    let dump = std::env::var_os("CTX_DUMP").map(std::path::PathBuf::from);
    let (mut report, mut failed) = (Vec::new(), Vec::new());
    for tab in civil_ribbon::CONTEXT_TABS {
        let (_, want) = selected_object(tab.kind);
        for (i, line) in tab.lines().into_iter().enumerate() {
            let (p, mut host) = fixture(tab.kind, &format!("ctx-{}-{i}", tab.kind.to_lowercase()));
            // The two editors that read the drawing's plain lines for
            // their backdrop: the fake host hands them none.
            host.lines = matches!(line, "RD_ALIGNWINDOW" | "RD_PROFWINDOW");
            with_config(&p, || dispatch(&mut host, line));
            let shown = shown(&host);
            discard(&p);
            report.push(format!("## {} · {line}\n{}\n", tab.title, shown.join("\n")));
            let asks = shown.iter().any(|l| l.contains("Select an alignment:") || l.contains("Select a profile view (its grid):") || l.contains("Select a corridor") || l.contains("Select a surface"));
            let on_it = WHOLE_KIND.contains(&line) || shown.iter().any(|l| want.iter().any(|name| names(l, name)));
            if asks || !on_it {
                failed.push(format!("{} › {line}: {}", tab.title, if asks { "asks which object" } else { "does not go on with the selected object" }));
            }
        }
    }
    if let Some(path) = dump {
        std::fs::write(path, report.join("\n")).unwrap();
    }
    assert!(failed.is_empty(), "contextual buttons that do not accept their tab's object:\n{}", failed.join("\n"));
}

/// The word test itself: `FG` is not named by `Side FG`.
#[test]
fn a_name_is_named_as_a_word_of_its_own() {
    assert!(names("Surface = FG", "FG") && names("Statistics of 'FG':", "FG") && names("FG (12 points)", "FG"));
    assert!(!names("Profile = Side FG (Side Road)", "FG") && !names("EG", "FG") && !names("FGX", "FG"));
    assert!(names("Using the selected alignment 'Side Road'.", "Side Road") && names("Profile = Side FG (Side Road)", "Side FG"));
}

/// Civil Properties keeps its six **Open** buttons for every object (the
/// host draws a panel's buttons once). One that does not apply to the
/// selected object answers with the line and the button, as Edit Corridor
/// does on a road with no corridor: Edit Sample Line Group on a selected
/// road that has no group does not list another road's groups.
#[test]
fn a_button_that_does_not_apply_to_the_selected_object_says_so_with_the_button() {
    let (p, mut host) = fixture("ALIGN", "ctx-sledit");
    p.save_sample_group(&civil_engine::section::SampleLines::new("SL-1", "Main Road")).unwrap();
    with_config(&p, || dispatch(&mut host, "RD_SLEDIT"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.started.len(), 1, "the refusal with its button");
    let def = host.started[0].modal_dialog().expect("a two-button dialog");
    let text = opens_on(&def).join("\n");
    assert!(text.contains("'Side Road' has no sample line group yet. Create one first: Road Design › Cross Sections › Sample Lines."), "{text}");
    assert_eq!(def.submit_label, "Sample Lines…");
    assert!(!text.contains("Main Road / SL-1"), "another road's group is not offered: {text}");

    // Its own group: the settings open on it, with nothing said.
    p.save_sample_group(&civil_engine::section::SampleLines::new("SL-2", "Side Road")).unwrap();
    host.started.clear();
    with_config(&p, || dispatch(&mut host, "RD_SLEDIT"));
    let shown = shown(&host).join("\n");
    assert!(!shown.contains("has no sample line group yet"), "{shown}");
    discard(&p);
}

/// Delete from a contextual tab's Manage menu opens the tick list with the
/// selected object ticked, and only that one; with nothing selected, none.
#[test]
fn delete_opens_with_the_selected_object_ticked() {
    for (kind, line, ticked) in [("ALIGN", "RD_ALIGNDELETE", "Side Road"), ("PROFILE", "RD_PROFILEDELETE", "Side Road / Side FG"), ("CORR", "RD_CORRDELETE", "Side Corr"), ("SURF", "RD_SURFDELETE", "FG")] {
        let (p, mut host) = fixture(kind, &format!("ctx-del-{}", kind.to_lowercase()));
        with_config(&p, || dispatch(&mut host, line));
        let ticks: Vec<String> = shown(&host).into_iter().filter(|l| l.starts_with("ticked: ")).collect();
        assert_eq!(ticks.len(), 1, "{line}: {ticks:?}");
        assert!(ticks[0] == format!("ticked: {ticked}") || ticks[0].starts_with(&format!("ticked: {ticked} (")), "{line}: {ticks:?}");
        // Nothing was deleted: the dialog's button still asks once more.
        assert!(host.undo.is_empty() && p.surfaces().len() == 2 && p.corridors().len() == 2, "{line}");

        host.selected.clear();
        host.started.clear();
        host.infos.clear();
        with_config(&p, || dispatch(&mut host, line));
        assert!(shown(&host).iter().all(|l| !l.starts_with("ticked: ")), "{line}: nothing selected, nothing ticked");
        discard(&p);
    }
    // A road reached only through its profile view is not the alignment
    // selected: Delete Alignment ticks nothing.
    let (p, mut host) = fixture("PVIEW", "ctx-del-view");
    with_config(&p, || dispatch(&mut host, "RD_ALIGNDELETE"));
    assert!(shown(&host).iter().all(|l| !l.starts_with("ticked: ")), "{:?}", shown(&host));
    discard(&p);
}

/// Edit Region with a corridor selected takes its point in that corridor
/// and names it; with none selected the prompt is the old one.
#[test]
fn edit_region_picks_in_the_selected_corridor() {
    let (p, mut host) = fixture("CORR", "ctx-region");
    with_config(&p, || dispatch(&mut host, "RD_CORREDITREGION"));
    assert_eq!(shown(&host), ["RD_CORREDITREGION  Edit Region \u{2013} corridor 'Side Corr': pick a point in the region to edit:"]);
    host.selected.clear();
    host.started.clear();
    with_config(&p, || dispatch(&mut host, "RD_CORREDITREGION"));
    assert_eq!(shown(&host), ["RD_CORREDITREGION  Edit Region \u{2013} Pick a point in the corridor region to edit:"]);
    discard(&p);
}

/// B's review of batch 5: three buttons the press-all test let through
/// because some line named the object or its road. Rename opens on the
/// selected object with its own name to edit (not the project's first),
/// Paste Surface pastes INTO the selected surface, and Statistics reports
/// the selected surface alone.
#[test]
fn rename_paste_and_statistics_take_the_selected_object() {
    let press = |kind: &str, line: &str, tag: &str| {
        let (p, mut host) = fixture(kind, tag);
        with_config(&p, || dispatch(&mut host, line));
        let shown = shown(&host);
        discard(&p);
        shown
    };
    let has = |shown: &[String], start: &str, end: &str| shown.iter().any(|l| l.starts_with(start) && l.ends_with(end));
    for (kind, line, list, object, name) in [
        ("PROFILE", "RD_PROFRENAME", "Profile", "= Side FG (Side Road)", "= Side FG"),
        ("SURF", "RD_SURFRENAME", "Surface", "= FG", "= FG"),
        ("CORR", "RD_CORRIDORRENAME", "Corridor", "= Side Corr", "= Side Corr"),
    ] {
        let shown = press(kind, line, &format!("ctx-b-{}", line.to_lowercase()));
        assert!(has(&shown, list, object) && has(&shown, "New name", name), "{line}: {shown:?}");
    }
    let shown = press("SURF", "RD_SURFPASTE", "ctx-b-paste");
    assert!(has(&shown, "Paste into surface", "= FG") && has(&shown, "From surface", "= EG"), "{shown:?}");
    let shown = press("SURF", "RD_SURFSTATS", "ctx-b-stats");
    assert!(shown.iter().any(|l| l.contains("Using the selected surface 'FG'.")), "{shown:?}");
    assert!(shown.iter().any(|l| l.trim() == "FG:") && !shown.iter().any(|l| l.trim() == "EG:"), "{shown:?}");
}
