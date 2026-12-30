// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt of the night of 2026-11-30 (`~/.cache/ux-review/workflow/A/
//! hunt-night.md`): the user's seven patterns, through the commands.
//!
//! Pattern 1, "a dialog default that depends on another field doesn't
//! follow it": each dialog below is opened bare on the two-road fixture,
//! one of its lists is changed as the host reports it, and what depends on
//! the list must be right in the open dialog, with no OK in between.

use super::dialog_rules::{change_list, control_options, notes, untouched};
use super::dialogs_hunt::{discard, dispatch, opened, side_road_selected, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use super::*;
use crate::project::Project;
use ocs_plugin_api::dialog::{DialogActionResponse, DialogDef, DialogResponse, DialogValue};

/// The row of the list `id` whose option holds `word`.
fn row(def: &DialogDef, id: &str, word: &str) -> usize {
    let options = control_options(def, id);
    options.iter().position(|o| o.contains(word)).unwrap_or_else(|| panic!("no option with '{word}' in list '{id}': {options:?}"))
}

/// `cmd` run bare on `p`: its dialog command.
fn bare(p: &Project, cmd: &str) -> Box<dyn InteractiveCommand> {
    // No road remembered from the dialog before: the lists open on the
    // first of each, so the change below is a change.
    let _ = std::fs::remove_file(p.dir.join("working.json"));
    let mut started = opened(p, cmd);
    assert_eq!(started.len(), 1, "{cmd} starts one command");
    started.remove(0)
}

/// Change the list `id` of `command`'s dialog to its option holding `word`
/// and give the dialog as it then stands: the one shown in its place, or
/// the open one with the values set.
fn follow(command: &mut dyn InteractiveCommand, id: &str, word: &str) -> (DialogDef, std::collections::HashMap<String, DialogValue>) {
    let before = command.modal_dialog().expect("a dialog");
    let i = row(&before, id, word);
    match change_list(command, id, i, &[]) {
        DialogActionResponse::ReplaceDialog(d) => {
            let values = untouched(&d);
            (*d, values)
        }
        DialogActionResponse::UpdateValues(set) => {
            let mut values = untouched(&before);
            values.insert(id.to_string(), DialogValue::Choice { index: i, text: String::new() });
            values.extend(set);
            (before, values)
        }
        other => panic!("the dialog did not follow its list '{id}': {other:?}"),
    }
}

fn text(values: &std::collections::HashMap<String, DialogValue>, id: &str) -> String {
    match values.get(id) {
        Some(DialogValue::Text(t)) => t.clone(),
        Some(DialogValue::Choice { text, .. }) => text.clone(),
        Some(DialogValue::Number(x)) => x.to_string(),
        Some(DialogValue::Bool(b)) => b.to_string(),
        Some(DialogValue::Table(rows)) => rows.iter().map(|r| r.join("|")).collect::<Vec<_>>().join(";"),
        other => panic!("no value '{id}': {other:?}"),
    }
}

/// The dialogs whose suggested name follows a list: (command, the list,
/// the option chosen, the name field, the name it must then hold).
#[test]
fn a_suggested_name_follows_its_list() {
    let p = two_road_project("night-names");
    for (cmd, list, word, field, want) in [
        ("RD_ALIGNRENAME", "alignment", "Side Road", "name", "Side Road"),
        ("RD_CORRIDORRENAME", "item", "Side Corr", "name", "Side Corr"),
        ("RD_SURFRENAME", "item", "FG", "name", "FG"),
        ("RD_PROFRENAME", "item", "Side FG", "name", "Side FG"),
        ("RD_PROFCOPY", "profile", "Side FG", "name", "Side FG copy"),
        ("RD_PROFOFFSET", "profile", "Side FG", "name", "Side FG offset"),
        ("RD_PROFLAYOUT", "align", "Side Road", "name", "Side Road - FG 1"),
        ("RD_PROFILEDESIGN", "align", "Side Road", "name", "Side Road - FG 1"),
        ("RD_PROFBESTFIT", "profile", "Side FG", "name", "Side Road - FG 1"),
        ("RD_SAMPLELINES", "alignment", "Side Road", "name", "Side Road - SL 1"),
        ("RD_CORRIDORSURF", "corridor", "Side Corr", "name", "Side Corr Top"),
        ("RD_ALIGNFROMCORR", "corridor", "Side Corr", "name", "Side Corr Edge"),
    ] {
        let mut c = bare(&p, cmd);
        let (def, values) = follow(c.as_mut(), list, word);
        assert_eq!(text(&values, field), want, "{cmd}: the name follows '{list}'");
        assert!(!notes(&def).contains("now show"), "{cmd}: no 'check them' stop: {}", notes(&def));
        // The OK that follows is not answered with "the fields now show".
        let step = c.on_dialog_response(DialogResponse::Submitted(values));
        if let Some(d) = c.modal_dialog() {
            let said = notes(&d);
            assert!(!said.contains("now show") && !said.contains("type the new name for"), "{cmd}: {said} ({step:?})");
        }
    }
    discard(&p);
}

/// The two-road fixture with `Side Road` unlike `Main Road` in what the
/// dialogs prefill: it starts at station 1+000, is a Rail alignment and
/// has a design speed of 60 km/h.
fn unlike_roads(tag: &str) -> Project {
    let p = two_road_project(tag);
    let mut side = p.alignment("Side Road").unwrap();
    side.sta_start = Some(1000.0);
    side.kind = Some(civil_engine::alignment::AlignmentKind::Rail);
    side.design_speeds = vec![civil_engine::alignment::DesignSpeed { station: 1000.0, speed_kmh: 60.0 }];
    p.save_alignment(&side).unwrap();
    p
}

/// The dialogs whose prefilled fields follow a list: (command, the list,
/// the option chosen, a field, what it must then hold). Before, the field
/// kept the first object's value until an OK reopened the dialog with
/// "the fields now show ...; check them".
#[test]
fn prefilled_fields_follow_their_list() {
    let p = unlike_roads("night-fields");
    for (cmd, list, word, field, want) in [
        ("RD_ALIGNSTATION", "alignment", "Side Road", "start", "1+000.000"),
        ("RD_ALIGNSPEED", "alignment", "Side Road", "speeds", "1+000.000|60"),
        ("RD_ALIGNTYPE", "alignment", "Side Road", "type", "Rail"),
        ("RD_SUPERELEV", "alignment", "Side Road", "speed", "60"),
        ("RD_RAILCANT", "alignment", "Side Road", "speed", "60"),
    ] {
        let mut c = bare(&p, cmd);
        let (def, values) = follow(c.as_mut(), list, word);
        assert_eq!(text(&values, field), want, "{cmd}: '{field}' follows '{list}'");
        assert!(text(&values, list).contains(word), "{cmd}: the list stays on the choice");
        let said = notes(&def);
        assert!(!said.contains("now show") && !said.contains("Not "), "{cmd}: no refusal for a choice: {said}");
        // A second change, back: the fields go back too (nothing was typed).
        let (_, back) = follow(c.as_mut(), list, "Main Road");
        assert_ne!(text(&back, field), want, "{cmd}: back on Main Road");
    }
    discard(&p);
}

/// The dialogs whose notes or dependent lists follow a list.
#[test]
fn notes_and_dependent_lists_follow_their_list() {
    let p = unlike_roads("night-lists");
    // Alignment Labels: the note names the set shown.
    let mut c = bare(&p, "RD_ALIGNLABELS");
    let (def, values) = follow(c.as_mut(), "alignment", "Side Road");
    assert!(notes(&def).contains("'Side Road' has"), "{}", notes(&def));
    assert_eq!(text(&values, "alignment"), "Side Road");
    assert!(!notes(&def).contains("save again"));
    // Corridor Styles: the note names the corridor.
    let mut c = bare(&p, "RD_CORRSTYLE");
    let (def, _) = follow(c.as_mut(), "corridor", "Side Corr");
    assert!(notes(&def).contains("Side Corr") && !notes(&def).contains("save again"), "{}", notes(&def));
    // New Alignment: From Corridor: the runs are the chosen corridor's.
    let q = two_road_project("night-lists-runs");
    let mut c = bare(&q, "RD_ALIGNFROMCORR");
    let (def, _) = follow(c.as_mut(), "corridor", "Side Corr");
    assert!(control_options(&def, "run")[0].contains("0+300.00"), "{:?}", control_options(&def, "run"));
    discard(&q);
    // Add Data: Point Groups: the dialog is shown again on the surface.
    let mut c = bare(&p, "RD_SURFADDGROUP");
    let (_, values) = follow(c.as_mut(), "surface", "FG");
    assert_eq!(text(&values, "surface"), "FG");
    discard(&p);
}

/// The PVI list of PVI Curve follows the profile; the sample line
/// groups of Earthwork and of Section Views follow their lists.
#[test]
fn pvis_and_sample_line_groups_follow_their_list() {
    use civil_engine::profile::{ProfileData, Pvi, Source};
    let p = two_road_project("night-pvis");
    // A design profile with a PVI between its ends on each road.
    for (a, name, at) in [("Main Road", "Design", 200.0), ("Side Road", "Side FG", 120.0)] {
        let pvis = vec![Pvi::new(0.0, 10.0), Pvi::new(at, 12.0), Pvi::new(300.0, 11.0)];
        p.save_profile(&ProfileData { name: name.into(), alignment: a.into(), source: Source::Layout, pvis, ..Default::default() }).unwrap();
    }
    let mut c = bare(&p, "RD_PVICURVE");
    let before = control_options(&c.modal_dialog().unwrap(), "pvi");
    let (def, values) = follow(c.as_mut(), "profile", "Side FG");
    let after = control_options(&def, "pvi");
    assert_ne!(before, after, "the PVIs are the chosen profile's");
    assert!(after.iter().any(|o| o.contains("0+120")), "{after:?}");
    assert!(text(&values, "profile").contains("Side FG") && !notes(&def).contains("check them"), "{}", notes(&def));
    // A curve length typed before the profile is changed stays (review B).
    let mut c = bare(&p, "RD_PVICURVE");
    let def = c.modal_dialog().unwrap();
    let d = match change_list(c.as_mut(), "profile", row(&def, "profile", "Side FG"), &[("L", DialogValue::Text("80".into()))]) {
        DialogActionResponse::ReplaceDialog(d) => *d,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&untouched(&d), "L"), "80");
    assert!(control_options(&d, "pvi").iter().any(|o| o.contains("0+120")));

    // A sample line group on each road, typed.
    let mut host = TestHost::new();
    with_config(&p, || {
        dispatch(&mut host, "RD_SAMPLELINES NAME=Main_SL Main Road");
        dispatch(&mut host, "RD_SAMPLELINES NAME=Side_SL Side Road");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut c = bare(&p, "RD_VOLUMES");
    let (def, _) = follow(c.as_mut(), "alignment", "Side Road");
    let (groups, corridors) = (control_options(&def, "group"), control_options(&def, "corridor"));
    assert!(groups.iter().all(|g| g.contains("Side SL")) && !groups.is_empty(), "{groups:?}");
    assert!(corridors.iter().all(|g| g.contains("Side Corr")) && !corridors.is_empty(), "{corridors:?}");
    assert!(!notes(&def).contains("check them"), "{}", notes(&def));
    discard(&p);
}

/// The first dialog opens on the selected alignment because its lists are
/// moved there. What follows a list is then right as the dialog opens:
/// before, Rename Alignment opened with the list on `Side Road` and the
/// first alignment's name in the field (the user's bug 1, at open).
#[test]
fn what_follows_a_list_is_right_when_the_dialog_opens_on_the_selection() {
    let p = super::night_hunt::unlike_roads("night-open");
    for (cmd, field, want) in [
        ("RD_ALIGNRENAME", "name", "Side Road"),
        ("RD_SAMPLELINES", "name", "Side Road - SL 1"),
        ("RD_PROFLAYOUT", "name", "Side Road - FG 1"),
        ("RD_ALIGNSTATION", "start", "1+000.000"),
        ("RD_ALIGNTYPE", "type", "Rail"),
        ("RD_SUPERELEV", "speed", "60"),
    ] {
        let mut host = side_road_selected(&p);
        with_config(&p, || dispatch(&mut host, cmd));
        assert_eq!(host.started.len(), 1, "{cmd}: {:?}", host.errors);
        let def = host.started[0].modal_dialog().expect("a dialog");
        let values = untouched(&def);
        assert_eq!(text(&values, field), want, "{cmd}: '{field}' as the dialog opens on Side Road");
    }
    discard(&p);
}

/// Along Alignment: the `Elevation from` list holds the chosen alignment's
/// profiles only, and follows the alignment. It listed every alignment's,
/// and one of another alignment was refused on OK.
#[test]
fn along_alignment_lists_the_chosen_alignment_s_profiles() {
    let p = two_road_project("night-pointalign");
    let mut c = bare(&p, "RD_POINTALIGN");
    let opened = control_options(&c.modal_dialog().unwrap(), "elev");
    assert!(opened.iter().any(|o| o.contains("Design")) && !opened.iter().any(|o| o.contains("Side FG")), "{opened:?}");
    assert!(opened.iter().any(|o| o.contains("Surface: EG")), "{opened:?}");
    // The description typed so far is kept when the alignment changes.
    let def = c.modal_dialog().unwrap();
    let i = row(&def, "align", "Side Road");
    let d = match change_list(c.as_mut(), "align", i, &[("desc", DialogValue::Text("EP".into()))]) {
        DialogActionResponse::ReplaceDialog(d) => *d,
        other => panic!("{other:?}"),
    };
    let after = control_options(&d, "elev");
    assert!(after.iter().any(|o| o.contains("Side FG")) && !after.iter().any(|o| o.contains("Design")), "{after:?}");
    let values = untouched(&d);
    assert_eq!((text(&values, "desc").as_str(), text(&values, "elev").as_str()), ("EP", "None"));
    discard(&p);
}

/// Pattern 5, a name the user had to remember: Polyline Section's surface
/// is a list, and Quick Profile's surfaces are ticks. Both were typed.
#[test]
fn surfaces_are_chosen_not_typed() {
    let p = two_road_project("night-surfaces");
    let dispatched = |step: CommandStep| match step {
        CommandStep::Dispatch(line) => line,
        other => panic!("{other:?}"),
    };
    let mut c = bare(&p, "RD_POLYSECTION");
    let def = c.modal_dialog().unwrap();
    assert_eq!(control_options(&def, "surf"), ["EG", "FG"]);
    assert!(!notes(&def).contains("The project has"), "no recital of names to type: {}", notes(&def));
    let mut values = untouched(&def);
    values.insert("surf".into(), DialogValue::Choice { index: 1, text: "FG".into() });
    assert!(matches!(c.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint), "the path pick is this command's own");
    assert!(c.modal_dialog().is_none(), "no dialog over the pick");
    let line = dispatched(c.on_object_pick(ocs_plugin_api::host::Handle::from(0x2Au64), [0.0; 3]));
    assert!(line.contains("SURF=FG") && line.contains("#2A"), "{line}");

    let mut c = bare(&p, "RD_QUICKPROFILE");
    let def = c.modal_dialog().unwrap();
    let values = untouched(&def);
    assert_eq!((values.get("surf0"), values.get("surf1")), (Some(&DialogValue::Bool(false)), Some(&DialogValue::Bool(false))), "a tick per surface, none ticked: all");
    assert!(!values.contains_key("surf") && !notes(&def).contains("the project has"), "{}", notes(&def));
    let mut ticked = values.clone();
    ticked.insert("surf1".into(), DialogValue::Bool(true));
    assert!(matches!(c.on_dialog_response(DialogResponse::Submitted(ticked)), CommandStep::NeedPoint));
    let line = dispatched(c.on_object_pick(ocs_plugin_api::host::Handle::from(0x2Au64), [0.0; 3]));
    assert!(line.contains("SURF=FG") && !line.contains("EG"), "{line}");
    // None ticked: every surface, as the blank field was.
    let mut c = bare(&p, "RD_QUICKPROFILE");
    assert!(matches!(c.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
    let line = dispatched(c.on_object_pick(ocs_plugin_api::host::Handle::from(0x2Au64), [0.0; 3]));
    assert!(!line.contains("SURF="), "{line}");
    discard(&p);
}

/// Create View Frames: the name field and the **Profile shown** list
/// follow the alignment (the name field kept the first alignment's
/// suggestion; the profile was a name typed from memory).
#[test]
fn view_frames_follow_the_alignment() {
    let p = two_road_project("night-viewframes");
    let mut c = bare(&p, "RD_VIEWFRAMES");
    let opened = c.modal_dialog().unwrap();
    assert_eq!(control_options(&opened, "profile"), ["Every profile", "Design", "EG Profile"]);
    let (def, mut values) = follow(c.as_mut(), "alignment", "Side Road");
    assert_eq!(text(&values, "name"), "Side Road - VF 1");
    assert_eq!(control_options(&def, "profile"), ["Every profile", "Side EG", "Side FG"]);
    // A profile chosen from the list goes on the line.
    values.insert("profile".into(), DialogValue::Choice { index: 2, text: "Side FG".into() });
    match c.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(line) => assert!(line.contains("PROFILE=Side_FG") && line.contains("NAME=Side_Road_-_VF_1") && line.ends_with("Side Road"), "{line}"),
        other => panic!("{other:?}: {}", c.modal_dialog().map(|d| notes(&d)).unwrap_or_default()),
    }
    // A name typed before the change is kept.
    let mut c = bare(&p, "RD_VIEWFRAMES");
    let def = c.modal_dialog().unwrap();
    let d = match change_list(c.as_mut(), "alignment", row(&def, "alignment", "Side Road"), &[("name", DialogValue::Text("Sheets A".into()))]) {
        DialogActionResponse::ReplaceDialog(d) => *d,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&untouched(&d), "name"), "Sheets A");
    // A chosen profile goes back to every profile when the other
    // alignment has none of that name (review B: one it has stays).
    let mut c = bare(&p, "RD_VIEWFRAMES");
    let def = c.modal_dialog().unwrap();
    let d = match change_list(c.as_mut(), "alignment", row(&def, "alignment", "Side Road"), &[("profile", DialogValue::Choice { index: 1, text: "Design".into() })]) {
        DialogActionResponse::ReplaceDialog(d) => *d,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&untouched(&d), "profile"), "Every profile");
    let d = match change_list(c.as_mut(), "alignment", row(&d, "alignment", "Side Road"), &[("profile", DialogValue::Choice { index: 2, text: "Side FG".into() })]) {
        DialogActionResponse::ReplaceDialog(d) => *d,
        other => panic!("{other:?}"),
    };
    assert_eq!(text(&untouched(&d), "profile"), "Side FG", "the alignment's own profile stays chosen");
    discard(&p);
}

/// Online Terrain, Aerial Imagery and Point Cloud Surface: the suggested
/// name follows the source (or the file) in the open dialog. The field
/// kept the first suggestion until OK.
#[test]
fn a_fetch_dialog_s_name_follows_its_source() {
    let p = two_road_project("night-fetch");
    for (cmd, word, want) in [("RD_TERRAIN", "Custom", "Terrain custom"), ("RD_IMAGERY", "Automatic", "imagery")] {
        let mut c = bare(&p, cmd);
        let before = text(&untouched(&c.modal_dialog().unwrap()), "name");
        let (_, values) = follow(c.as_mut(), "source", word);
        assert_eq!(text(&values, "name"), want, "{cmd}");
        assert_ne!(before, want, "{cmd}: the name changed");
        // A typed name stays.
        let mut c = bare(&p, cmd);
        let def = c.modal_dialog().unwrap();
        let r = change_list(c.as_mut(), "source", row(&def, "source", word), &[("name", DialogValue::Text("Mine".into()))]);
        assert_eq!(r, DialogActionResponse::None, "{cmd}");
    }
    // The LAS file picked names the surface.
    let mut c = bare(&p, "RD_LASIMPORT");
    let mut values = untouched(&c.modal_dialog().unwrap());
    let picked = DialogValue::FilePath("/data/North Hill.laz".into());
    values.insert("file".into(), picked.clone());
    let event = ocs_plugin_api::dialog::DialogEvent { control_id: "file".into(), action: "pick".into(), value: Some(picked), current_values: values };
    match c.on_dialog_action(event) {
        DialogActionResponse::UpdateValues(set) => assert_eq!(set.get("name"), Some(&DialogValue::Text("North Hill".into()))),
        other => panic!("{other:?}"),
    }
    discard(&p);
}

/// Superimpose Profile: the name and the target alignments follow the
/// profile; Corridor Surface: the name follows the link code too.
#[test]
fn superimpose_and_corridor_surface_follow_their_lists() {
    let p = two_road_project("night-superimpose");
    let mut c = bare(&p, "RD_PROFSUPERIMPOSE");
    let before = untouched(&c.modal_dialog().unwrap());
    let (def, values) = follow(c.as_mut(), "profile", "Side FG");
    assert_ne!(text(&values, "name"), text(&before, "name"), "the name follows the profile");
    assert!(text(&values, "name").contains("Side FG"), "{}", text(&values, "name"));
    assert!(!notes(&def).contains("check it"), "{}", notes(&def));

    let mut c = bare(&p, "RD_CORRIDORSURF");
    let (_, values) = follow(c.as_mut(), "code", "DATUM");
    assert_eq!(text(&values, "name"), "Main Corr DATUM");
    discard(&p);
}

/// Pattern 6, an object with no Rename: a point group is renamed, typed
/// (`RENAME=`) or by the Name field of its dialog, and what names it
/// follows: other groups' rules, description keys, surfaces built from it.
#[test]
fn a_point_group_is_renamed_with_what_names_it() {
    use civil_engine::points::{CogoPoint, PointGroup, PointStore, Rule};
    let p = two_road_project("night-group-rename");
    let point = |number: u32, n: f64, e: f64| CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(10.0 + f64::from(number)), desc: "EP".into(), layer: None };
    let mut store = PointStore { points: vec![point(1, 0.0, 0.0), point(2, 50.0, 0.0), point(3, 0.0, 50.0), point(4, 60.0, 70.0)], ..Default::default() };
    store.push_group(PointGroup { name: "Edge".into(), points: vec![1, 2, 3], ..Default::default() });
    store.push_group(PointGroup { name: "Uses".into(), include: Rule { groups: vec!["Edge".into()], ..Default::default() }, ..Default::default() });
    p.save_points(&store).unwrap();
    let run = |line: &str| {
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, line));
        host
    };
    assert!(run("RD_DESCKEY EP* GROUP=Edge").errors.is_empty());
    let made = run("RD_SURFCREATE Edge Ground GROUP=Edge");
    assert!(made.errors.is_empty(), "{:?}", made.errors);

    // A points report template that lists the group (review B).
    use civil_engine::report_creator as rc;
    let mut template = rc::Template::new("Edge points", rc::sources::SourceKind::Points);
    template.params.group = Some("edge".into());
    rc::save_template(&p.dir, "Edge points", &template).unwrap();

    // Typed: the group, the rule that takes it, the key and the surface.
    let h = run("RD_POINTGROUP Edge RENAME=Kerb_left");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(h.infos.iter().any(|i| i.contains("Report templates that list it now name it: Edge points")), "{:?}", h.infos);
    assert_eq!(rc::load_template(&p.dir, "Edge points").unwrap().1.params.group.as_deref(), Some("Kerb left"));
    // A rename moves no point: the surface is not marked out of date.
    let said = format!("{:?}", h.infos).to_lowercase();
    assert!(!said.contains("out of date") && !said.contains("updated:") && !said.contains("failed:") && !said.contains("rebuil"), "{said}");
    assert!(h.infos.iter().any(|i| i.contains("renamed point group 'Edge' to 'Kerb left'") && i.contains("Edge Ground")), "{:?}", h.infos);
    let store = p.points().unwrap();
    assert!(store.group("Edge").is_none() && store.group("Kerb left").is_some_and(|g| g.points == [1, 2, 3]));
    assert_eq!(store.group("Uses").unwrap().include.groups, ["Kerb left"]);
    assert_eq!(p.desc_keys()[0].group.as_deref(), Some("Kerb left"));
    let surface = p.surfaces().into_iter().find(|s| s.name == "Edge Ground").unwrap();
    assert!(matches!(&surface.definition, civil_engine::surface::Definition::Points { groups, .. } if groups == &["Kerb left".to_string()]));
    // Refused: a taken name, the built-in group, a group that is not there.
    for (line, why) in [("RD_POINTGROUP Kerb left RENAME=Uses", "already"), ("RD_POINTGROUP All Points RENAME=Everything", "can't be renamed"), ("RD_POINTGROUP Nope RENAME=X", "No point group")] {
        let h = run(line);
        assert!(h.errors.iter().any(|e| e.contains(why)), "{line}: {:?}", h.errors);
    }
    assert!(p.points().unwrap().group("Kerb left").is_some(), "a refusal changes nothing");

    // The dialog: the group's Name field, changed, renames it on Set.
    let mut c = bare(&p, "RD_POINTGROUP");
    let def = c.modal_dialog().unwrap();
    let mut values = untouched(&def);
    values.insert("group".into(), DialogValue::Choice { index: row(&def, "group", "Kerb left"), text: "Kerb left".into() });
    assert!(matches!(c.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
    let form = c.modal_dialog().unwrap();
    let mut values = untouched(&form);
    assert_eq!(text(&values, "name"), "Kerb left", "the name is a field of the group's dialog");
    values.insert("name".into(), DialogValue::Text("Kerb".into()));
    let line = match c.on_dialog_response(DialogResponse::Submitted(values)) {
        CommandStep::Dispatch(line) => line,
        other => panic!("{other:?}: {}", c.modal_dialog().map(|d| notes(&d)).unwrap_or_default()),
    };
    assert!(line.starts_with("RD_POINTGROUP Kerb left ") && line.ends_with(" RENAME=Kerb"), "{line}");
    let h = run(&line);
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let store = p.points().unwrap();
    assert!(store.group("Kerb").is_some_and(|g| g.points == [1, 2, 3]) && store.stored_group_index("Kerb left").is_none());
    // The name left alone: no RENAME on the line.
    let mut c = bare(&p, "RD_POINTGROUP");
    let def = c.modal_dialog().unwrap();
    let mut values = untouched(&def);
    values.insert("group".into(), DialogValue::Choice { index: row(&def, "group", "Kerb"), text: "Kerb".into() });
    let _ = c.on_dialog_response(DialogResponse::Submitted(values));
    match c.on_dialog_response(DialogResponse::Submitted(untouched(&c.modal_dialog().unwrap()))) {
        CommandStep::Dispatch(line) => assert!(!line.contains("RENAME"), "{line}"),
        other => panic!("{other:?}"),
    }
    discard(&p);
}

/// Pattern 5, a name the user must remember: a refusal names the button
/// to press, not a command to type; a line to type stays as it is.
#[test]
fn a_refusal_names_the_button_not_a_command_to_remember() {
    use super::common::name_the_buttons;
    assert_eq!(name_the_buttons("Project 'P' has no surfaces. Make one with RD_SURFCREATE."), "Project 'P' has no surfaces. Make one with Survey & Ground \u{203a} Surfaces \u{203a} New Surface \u{203a} Create Surface.");
    let two = name_the_buttons("Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.");
    assert!(two.contains("Draw by PIs or Road Design") && two.ends_with("From Objects.") && !two.contains("RD_"), "{two}");
    assert!(!name_the_buttons("no pipe networks yet (RD_PIPENET makes them)").contains("RD_"));
    assert!(!name_the_buttons("Remove them with RD_ALIGNSTATION first.").contains("RD_"));
    // Something to type keeps its command: a line with arguments, a usage
    // line, a command with no button.
    for typed in ["change AT= (RD_PVIINSERT)", "give OFFZ=<rim elevation> for them (RD_PIPENET), or RIM= (RD_STRUCTADD, RD_STRUCTEDIT)", "Unlock them with RD_POINTLOCK OFF POINTS=3.", "Name the group: RD_POINTGROUP <name> [options]", "the typed line can't name 'A=B'", "Rebuild it with RD_SURFREBUILD.", "RD_", "see RD_NOSUCHCOMMAND."] {
        assert_eq!(name_the_buttons(typed), typed);
    }
    // A name in brackets is a name to remember too (user, 2026-12-01):
    // only the brackets after a typed key keep the command.
    let speeds = civil_ribbon::place_of_line("RD_ALIGNSPEED").unwrap().full_path();
    assert_eq!(name_the_buttons("No design speeds (RD_ALIGNSPEED)"), format!("No design speeds ({speeds})"));
    let equation = civil_ribbon::place_of_line("RD_ALIGNSTATION").unwrap().full_path();
    assert_eq!(name_the_buttons("change AT= (RD_PVIINSERT) or the equation (RD_ALIGNSTATION)"), format!("change AT= (RD_PVIINSERT) or the equation ({equation})"));
    assert_eq!(name_the_buttons("change EQ= or the equation (RD_ALIGNSTATION)"), format!("change EQ= or the equation ({equation})"));
    assert!(!name_the_buttons("'A': the typed line can't carry this alignment's name; rename it first (RD_ALIGNRENAME)").contains("RD_"));
    assert!(!name_the_buttons("Point 3 is locked: unlock it (RD_POINTLOCK) or pick another N=").contains("RD_"));
    // Through a command: a project with no profile view.
    let p = two_road_project("night-buttons");
    let mut host = TestHost::new();
    with_config(&p, || dispatch(&mut host, "RD_PROFVIEWSTYLE"));
    assert!(host.errors.iter().any(|e| e.contains("No profile views") && e.contains("Profile View") && !e.contains("RD_")), "{:?}", host.errors);
    discard(&p);
}

/// Pattern 2, a prompt in plain words: the polyline pick of New Points:
/// From Surface carried a typed keyword (`EVERY=<m> adds more`).
#[test]
fn the_polyline_pick_of_points_from_surface_has_no_typed_keyword() {
    let p = two_road_project("night-pointsurf");
    let mut c = bare(&p, "RD_POINTSURF");
    let def = c.modal_dialog().unwrap();
    let mut values = untouched(&def);
    values.insert("layout".into(), DialogValue::Choice { index: row(&def, "layout", "polyline"), text: String::new() });
    let step = c.on_dialog_response(DialogResponse::Submitted(values));
    assert!(matches!(step, CommandStep::NeedPoint) && c.modal_dialog().is_none(), "{step:?}: {}", c.modal_dialog().map(|d| notes(&d)).unwrap_or_default());
    let prompt = c.prompt();
    assert!(prompt.contains("Select a polyline") && prompt.contains("at the spacing given") && !prompt.contains('='), "{prompt}");
    discard(&p);
}

/// No refusal names a command in brackets (user, 2026-12-01): every text
/// in the plugin's and the engine's sources that holds a bracketed `RD_`
/// name reads, as the user gets it, with the button's ribbon path there.
/// The exceptions are the brackets after a typed `KEY=` (which typed line
/// the key belongs to) and a command the ribbon has no button for. A text
/// that is not a refusal does not pass `report`, so its line must call
/// `name_the_buttons` (or `ribbon_path`) itself.
#[test]
fn no_refusal_names_a_bracketed_command_except_after_a_key() {
    use super::common::{after_a_key, name_the_buttons, TYPED_ONLY};
    fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let f = e.unwrap().path();
            if f.is_dir() {
                rs_files(&f, out);
            } else if f.extension().is_some_and(|x| x == "rs") {
                out.push(f);
            }
        }
    }
    // The bracketed names of a text: (byte offset of the name, the name).
    fn bracketed(text: &str) -> Vec<(usize, &str)> {
        let mut out = vec![];
        for (at, _) in text.match_indices("(RD_") {
            let name = &text[at + 1..];
            let len = name.char_indices().find(|(i, c)| *i >= 3 && !c.is_ascii_uppercase()).map_or(name.len(), |(i, _)| i);
            if len > 3 && name[len..].starts_with([')', ',', ';']) {
                out.push((at + 1, &name[..len]));
            }
        }
        out
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![];
    rs_files(&root.join("src"), &mut files);
    rs_files(&root.join("../civil_engine/src"), &mut files);
    let (mut paths, mut keyed) = (0, 0);
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        // The tests' own lines pin both wordings. The report creator's
        // notes and source descriptions are scanned like the rest: the
        // report writer and the Reports window word them
        // (`rptout::write`, the editor's `ocs_path::name_the_buttons`).
        if name.ends_with("_hunt.rs") || name.ends_with("_tests.rs") {
            continue;
        }
        let plugin = f.starts_with(root.join("src"));
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in text.lines().enumerate() {
            let at = format!("{}:{}", f.display(), n + 1);
            if line.trim_start().starts_with("//") || line.contains("assert") {
                continue;
            }
            let shown = name_the_buttons(line);
            for (i, cmd) in bracketed(line) {
                if after_a_key(&line[..i]) {
                    assert!(shown.contains(&format!("({cmd}")) || shown.contains(&format!(" {cmd})")), "{at}: the name after a key is typed");
                    keyed += 1;
                } else if !TYPED_ONLY.contains(&cmd) {
                    assert!(civil_ribbon::place_of_line(cmd).is_some(), "{at}: {cmd} has no ribbon button");
                    assert!(!shown.contains(&format!("({cmd}")), "{at}: {cmd} stays a command to remember: {shown}");
                    // Not a refusal: the line names the button itself.
                    let direct = ["push_output(", "push_info(", "label:", "text:", ".note(", ".push(", "+="].iter().any(|w| line.contains(w));
                    assert!(!plugin || !direct || line.contains("name_the_buttons("), "{at}: this text does not pass report; wrap it in name_the_buttons");
                    paths += 1;
                }
            }
        }
    }
    assert!(paths >= 30 && keyed >= 6, "{paths} paths, {keyed} after a key: the scan lost its texts");
}

/// Review B of the night hunt: an alignment, surface or corridor rename
/// follows the report templates that name it, as the point group rename
/// does: `params.alignment`, `.surface`, `.corridor`, and the object of a
/// source that reads an alignment or a corridor. A template of another
/// object is left as it was.
#[test]
fn a_rename_follows_the_report_templates() {
    use civil_engine::report_creator as rc;
    use rc::sources::SourceKind;
    let p = two_road_project("night-rename-templates");
    let save = |name: &str, source: SourceKind, set: &dyn Fn(&mut rc::sources::Params)| {
        let mut t = rc::Template::new(name, source);
        set(&mut t.params);
        rc::save_template(&p.dir, name, &t).unwrap();
    };
    // As typed in the window: any case, `_` for a space.
    save("Side stations", SourceKind::AlignmentStations, &|q| q.object = Some("side_road".into()));
    save("Side links", SourceKind::CorridorLinks, &|q| q.object = Some("Side Corr".into()));
    save("Side cut", SourceKind::CorridorPoints, &|q| {
        q.object = Some("Side Corr".into());
        q.surface = Some("fg".into());
    });
    save("Side points", SourceKind::Points, &|q| {
        q.alignment = Some("Side Road".into());
        q.corridor = Some("SIDE CORR".into());
    });
    save("Main stations", SourceKind::AlignmentStations, &|q| q.object = Some("Main Road".into()));
    let params = |name: &str| rc::load_template(&p.dir, name).unwrap().1.params;
    let run = |line: &str| {
        let mut host = TestHost::new();
        with_config(&p, || dispatch(&mut host, line));
        assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
        host
    };

    let h = run("RD_ALIGNRENAME Side Road = Link Road");
    assert!(h.infos.iter().any(|i| i.contains("Report templates that name it now name it: Side points, Side stations")), "{:?}", h.infos);
    assert_eq!(params("Side stations").object.as_deref(), Some("Link Road"));
    assert_eq!(params("Side points").alignment.as_deref(), Some("Link Road"));
    assert_eq!(params("Main stations").object.as_deref(), Some("Main Road"), "another alignment's template");
    assert_eq!(params("Side links").object.as_deref(), Some("Side Corr"), "a corridor's object is no alignment");

    let h = run("RD_CORRIDORRENAME Side Corr = Link Corr");
    assert!(h.infos.iter().any(|i| i.contains("Report templates that name it now name it: Side cut, Side links, Side points")), "{:?}", h.infos);
    assert_eq!(params("Side links").object.as_deref(), Some("Link Corr"));
    assert_eq!(params("Side cut").object.as_deref(), Some("Link Corr"));
    assert_eq!(params("Side points").corridor.as_deref(), Some("Link Corr"));
    assert_eq!(params("Side stations").object.as_deref(), Some("Link Road"), "an alignment's object is no corridor");

    let h = run("RD_SURFRENAME FG = Finished");
    assert!(h.infos.iter().any(|i| i.contains("renamed surface 'FG' to 'Finished'. Report templates that name it now name it: Side cut.")), "{:?}", h.infos);
    assert_eq!(params("Side cut").surface.as_deref(), Some("Finished"));
    // A rename no template names says nothing of templates.
    let h = run("RD_SURFRENAME EG = Ground");
    assert!(h.infos.iter().any(|i| i.contains("renamed surface 'EG' to 'Ground'")) && !h.infos.iter().any(|i| i.contains("Report templates")), "{:?}", h.infos);
    discard(&p);
}
