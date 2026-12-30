// SPDX-License-Identifier: GPL-3.0-or-later
//! Workflow hunt 2 (2026-12-01): the road job driven end to end in a real
//! host on a copy of a real project. One regression test per bug it found.

use super::profiles_hunt::*;
use super::*;
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::profile::Pvi;

/// A refusal that ends `run RD_X again` named a command to type where the
/// ribbon has the button: it reads `press <path> again` now. A command the
/// ribbon has no button for, and one followed by arguments, stay.
#[test]
fn run_again_names_the_button_to_press() {
    let got = name_the_buttons("Project 'P' has no assembly copies. Save one from the composer's Assembly tab (RD_COMPOSER), then run RD_ASSEMBLYINSERT again.");
    assert!(!got.contains("RD_"), "{got}");
    assert!(got.ends_with("then press Road Design › Assemblies › Insert Assembly again."), "{got}");
    assert!(got.contains("(Road Design › Assemblies › Assembly Composer)"), "{got}");
    let got = name_the_buttons("drawn before its place was saved; run RD_SUPERVIEW again.");
    assert!(got.contains("; press ") && got.ends_with("Draw Superelevation again.") && !got.contains("RD_"), "{got}");
    // Typed lines stay as they are.
    assert_eq!(name_the_buttons("run RD_PANELS again"), "run RD_PANELS again");
    assert_eq!(name_the_buttons("run RD_SUPERVIEW Main AT=0,0 again"), "run RD_SUPERVIEW Main AT=0,0 again");
}

fn run(p: &Project, f: fn(&mut dyn HostApi, &str), args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host
}

/// On Campbell: Create View Frames, then Rename Alignment, then Create
/// Sheets refused with `No alignment named '<old>'`: the group kept the old
/// name. So did the profile its sheets show after Rename Profile. Both
/// follow now, and the group's frames and sheets are made again.
#[test]
fn view_frames_follow_a_renamed_alignment_and_profile() {
    let p = hunt_project("hunt2-frames-rename", 300.0, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(300.0, 102.0)]);
    let h = run(&p, super::view_frames, "Main_Road PROFILE=FG NAME=VF1");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(p.view_frame_groups()[0].alignment, "Main Road");

    let h = run(&p, super::align_rename, "Main Road = High Street");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let g = &p.view_frame_groups()[0];
    assert_eq!((g.alignment.as_str(), g.profile.as_deref()), ("High Street", Some("FG")));
    let h = run(&p, super::prof_rename, "High Street/FG = Design");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(p.view_frame_groups()[0].profile.as_deref(), Some("Design"));

    // The group still works: its frames are laid out again along the
    // renamed alignment (Create Sheets reads the same record; the test
    // host has no layouts, the real host was driven in the hunt).
    let h = run(&p, super::view_frames, "NAME=VF1 SCALE=1:250");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(p.view_frame_groups()[0].scale, 250.0);
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// `RD_PROFILEDRAW Main_Road` (a space typed `_`, as every other command
/// takes it) matched no view and said `No profile views to draw. Make one
/// with …` in a project full of them. It reads the alignment as the others
/// do; an alignment with no views is named, and so is one that is not there.
#[test]
fn profile_redraw_reads_the_alignment_as_typed_and_names_what_is_missing() {
    let p = hunt_project("hunt2-profdraw", 200.0, false, 100.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(200.0, 102.0)]);
    let pis = [Pi::new(Point::new(0.0, 50.0), None), Pi::new(Point::new(200.0, 50.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side Street".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=400:500 NAME=V1 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    with_config(&p, || super::profile_draw(&mut host, "Main_Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|i| i.contains("redrew 1 profile view")), "{:?}", host.infos);
    with_config(&p, || super::profile_draw(&mut host, "main road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);

    // An alignment with no views: named, not "the project has none".
    with_config(&p, || super::profile_draw(&mut host, "Side_Street"));
    assert_err(&host, "'Side Street' has no profile views to draw");
    host.errors.clear();
    with_config(&p, || super::profile_draw(&mut host, "Nowhere"));
    assert_err(&host, "No alignment named 'Nowhere'");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// `RD_ALIGNDRAW Main_Road` drew it and `RD_ALIGNUNDRAW Main_Road` then said
/// `Alignment 'Main_Road' is not drawn in this drawing`: the single-name
/// form compared the typed text with the drawn names letter for letter.
/// (`NAMES=Main_Road` already worked.) Surfaces and corridors the same.
#[test]
fn remove_from_drawing_reads_a_name_typed_with_underscores() {
    let p = hunt_project("hunt2-undraw", 200.0, false, 100.0);
    let mut host = TestHost::new();
    with_config(&p, || super::align_draw(&mut host, "Main_Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let drawn = host.doc.entities().count();
    assert!(drawn > 0);
    with_config(&p, || super::align_undraw(&mut host, "Main_Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.doc.entities().count(), 0, "the alignment is out of the drawing");
    // One that is not drawn is still refused, in the words typed.
    with_config(&p, || super::align_undraw(&mut host, "Main_Road"));
    assert_err(&host, "Alignment 'Main_Road' is not drawn in this drawing");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// A corridor's RME capture names its alignment and its daylight surface,
/// and Export to RME repeats them on every line. A rename of either (with
/// no rebuild in between) left the old name in the capture.
#[test]
fn the_rme_capture_follows_a_renamed_alignment_and_surface() {
    let p = hunt_project("hunt2-rme-rename", 100.0, false, 100.0);
    let capture = civil_engine::rme_corridor::path(&p.dir, "Road");
    std::fs::create_dir_all(capture.parent().unwrap()).unwrap();
    std::fs::write(&capture, r#"{"version":1,"corridor":"Road","alignment":"Main Road","surface":"EG","regions":[]}"#).unwrap();
    let read = || -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(&capture).unwrap()).unwrap() };

    let h = run(&p, super::surf_rename, "EG = Ground");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(read()["surface"].as_str(), Some("Ground"));
    let h = run(&p, super::align_rename, "Main Road = High Street");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(read()["alignment"].as_str(), Some("High Street"));
    assert_eq!(read()["corridor"].as_str(), Some("Road"), "the rest is left as it was");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// A result line names a button the way a refusal does.
#[test]
fn say_the_buttons_reads_a_result_line() {
    use super::common::say_the_buttons as say;
    assert_eq!(say("Saved (RD_RESTORE LAST takes it back)."), "Saved (Civil-OCS › Project › Take Back Last Save takes it back).");
    let got = say("The project keeps them; RD_ALIGNDRAW draws them again.");
    assert!(got.ends_with("› Draw Alignments draws them again.") && !got.contains("RD_"), "{got}");
    assert_eq!(say("out of date; RD_REBUILD rebuilds them."), "out of date; Civil-OCS › Update › Rebuild Out of Date rebuilds them.");
    let got = say("no coordinate system set. Run RD_COORDSYS to set one.");
    assert!(got.contains("set. Press ") && got.ends_with(" to set one.") && !got.contains("RD_"), "{got}");
    // A line to type stays: arguments, a typed key's brackets, no button.
    for typed in ["Unlock them with RD_POINTLOCK OFF POINTS=3.", "change AT= (RD_PVIINSERT)", "RD_PANELS shows both", "RD_SURFEDITS EG lists it"] {
        assert_eq!(say(typed), typed);
    }
}

/// Item 3 of the second hunt round: result lines (what a command says it
/// did, its notes and warnings: `push_info`, `push_output` and the
/// watchers' messages) named commands to type (`RD_ALIGNDRAW draws them
/// again`, `RD_RESTORE LAST takes it back`). Every such text in the
/// plugin's sources now reads with the button's ribbon path
/// ([`say_the_buttons`]). What may stay is a line to type: a command with
/// a `KEY=` among its arguments, the brackets after a typed key, and a
/// command the ribbon has no button for.
#[test]
fn result_lines_name_buttons() {
    use super::common::{after_a_key, name_the_buttons, say_the_buttons};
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
    // The call that starts at `open` (just past its bracket), to its end,
    // and the string literals in it with where each starts.
    fn call(body: &str, open: usize) -> (&str, Vec<(usize, &str)>) {
        let bytes = body.as_bytes();
        let (mut depth, mut i, mut lits, mut start) = (1usize, open, vec![], None);
        while i < bytes.len() && depth > 0 {
            match (start, bytes[i]) {
                (Some(_), b'\\') => i += 1,
                (Some(s), b'"') => {
                    lits.push((s - open, &body[s..i]));
                    start = None;
                }
                (Some(_), _) => {}
                (None, b'"') => start = Some(i + 1),
                (None, b'(') => depth += 1,
                (None, b')') => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        (&body[open..i], lits)
    }
    // The command names of a text: (byte offset, name).
    fn names(text: &str) -> Vec<(usize, &str)> {
        text.match_indices("RD_")
            .filter(|(at, _)| text[..*at].chars().next_back().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_'))
            .filter_map(|(at, _)| {
                let name = &text[at..];
                let len = name.char_indices().find(|(i, c)| *i >= 3 && !c.is_ascii_uppercase()).map_or(name.len(), |(i, _)| i);
                (len > 4 && !name[len..].starts_with('_')).then(|| (at, &name[..len]))
            })
            .collect()
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    rs_files(&root, &mut files);
    let (mut bad, mut paths, mut typed) = (vec![], 0, 0);
    for f in files {
        let file = f.file_name().unwrap().to_string_lossy().to_string();
        if file.ends_with("_hunt.rs") || file.ends_with("_tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let body = text.find("#[cfg(test)]\nmod ").map_or(text.as_str(), |cut| &text[..cut]);
        for door in ["push_output(", "push_info(", "PushInfo(", "PushOutput("] {
            for (at, _) in body.match_indices(door) {
                let (stmt, lits) = call(body, at + door.len());
                let line = body[..at].lines().count();
                let here = format!("{}:{line}", f.strip_prefix(&root).unwrap().display());
                for (i, lit) in lits {
                    // A command handed to the ribbon's own lookups is a path already.
                    if ["ribbon_path", "button_label", "ribbon_group_path", "undo_cmd", "next_in_job"].iter().any(|w| stmt[..i - 1].trim_end().strip_suffix('(').is_some_and(|s| s.ends_with(w))) {
                        continue;
                    }
                    if names(lit).is_empty() {
                        continue;
                    }
                    let shown = say_the_buttons(lit);
                    for (n, cmd) in names(&shown) {
                        // The arguments typed after it: up to the first word of prose.
                        let args: Vec<&str> = shown[n + cmd.len()..].split(' ').skip(1).take_while(|w| !w.chars().next().is_some_and(|c| c.is_lowercase())).collect();
                        let told = shown[..n].to_lowercase().ends_with("type ") && !args.is_empty();
                        if told || after_a_key(&shown[..n]) || civil_ribbon::place_of_line(cmd).is_none() || args.iter().any(|w| w.contains('=')) {
                            typed += 1;
                        } else {
                            bad.push(format!("{here}: {cmd} is a command to remember: {shown}"));
                        }
                    }
                    if shown != lit {
                        paths += 1;
                        let wrapped = stmt.contains("say_the_buttons(") || (stmt.contains("name_the_buttons(") && name_the_buttons(lit) == shown);
                        if !wrapped {
                            bad.push(format!("{here}: wrap it in say_the_buttons: {lit}"));
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} result lines name a command:\n{}", bad.len(), bad.join("\n"));
    assert!(paths >= 40 && typed >= 5, "{paths} paths, {typed} typed: the scan lost its texts");
}

/// Round 2 of hunt 2: Rename Surface and Rename Corridor follow the
/// intersections and cul-de-sacs that name them, and a surface rename the
/// pipe networks and river models that read it (the alignment and profile
/// renames are held in the engine's `history_hunt`).
#[test]
fn junctions_and_networks_follow_a_renamed_surface_and_corridor() {
    let p = hunt_project("hunt2-rename-follow", 100.0, false, 100.0);
    let write = |rel: &str, text: &str| {
        let path = p.dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    };
    let read = |path: &std::path::Path| -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap() };
    let x = write(
        "intersections/X1.json",
        r#"{"name":"X1","primary":"Main Road","surface":"eg","returns":[{"quadrant":[1,1],"alignment":"X1 - NE","profile":"Return","corridor":"road","sta_primary":40.0,"sta_secondary":10.0}],"primary_corridor":{"corridor":"Road","assembly":"A"},"secondary_corridor":{"corridor":"Side","assembly":"A"}}"#,
    );
    let bulb = write("culdesacs/End.json", r#"{"name":"End","alignment":"Main Road","surface":"EG","loop_corridor":"Road","road_corridor":{"corridor":"Road","assembly":"A"}}"#);
    let net = write("hydraulics/pipes/Storm.json", r#"{"surface":"EG","alignment":"Main Road"}"#);
    let river = write("hydraulics/rivers/Creek.json", r#"{"alignment":"Main Road","group":"SL-1","surface":"EG"}"#);

    let h = run(&p, super::surf_rename, "EG = Ground");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!((read(&x)["surface"].as_str(), read(&bulb)["surface"].as_str()), (Some("Ground"), Some("Ground")));
    assert_eq!((read(&net)["surface"].as_str(), read(&river)["surface"].as_str()), (Some("Ground"), Some("Ground")));
    assert_eq!(read(&net)["alignment"].as_str(), Some("Main Road"), "the rest is left as it was");

    crate::project::tests::save_composer_copy(&p, "Road");
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(100.0, 102.0)]);
    p.save_corridor(&civil_engine::corridor::CorridorData {
        name: "Road".into(),
        alignment: "Main Road".into(),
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
    let h = run(&p, super::corridor_rename, "Road = High Street");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let v = read(&x);
    assert_eq!((v["returns"][0]["corridor"].as_str(), v["primary_corridor"]["corridor"].as_str(), v["secondary_corridor"]["corridor"].as_str()), (Some("High Street"), Some("High Street"), Some("Side")), "{v}");
    let v = read(&bulb);
    assert_eq!((v["loop_corridor"].as_str(), v["road_corridor"]["corridor"].as_str()), (Some("High Street"), Some("High Street")), "{v}");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Open decision 1 of hunt 2, the leader's default: after Rename Corridor
/// the next Corridor Surface made a second surface (`<old> Top` kept,
/// `<new> Top` added). The corridor's surfaces that still carry the name
/// Corridor Surface gave them (`<old> Top`, `<old> <code>`) are renamed
/// with it; one the user named, and one whose new name is taken, stay.
#[test]
fn rename_corridor_takes_its_default_named_surfaces_along() {
    use civil_engine::surface::Definition;
    let p = hunt_project("hunt2-corridor-surfaces", 100.0, false, 100.0);
    crate::project::tests::save_composer_copy(&p, "Road");
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(100.0, 102.0)]);
    let corridor = |name: &str| civil_engine::corridor::CorridorData {
        name: name.into(),
        alignment: "Main Road".into(),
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
    };
    p.save_corridor(&corridor("Road")).unwrap();
    p.save_corridor(&corridor("Lane")).unwrap();
    let of = |corridor: &str, code: Option<&str>| Definition::Corridor { corridor: corridor.into(), code: code.map(str::to_owned), boundary: None, overhang: None };
    let surface = |name: &str, d: Definition| {
        let mut s = flat_surface(name, 100.0);
        s.definition = d;
        p.save_surface(&s).unwrap();
    };
    surface("Road Top", of("Road", None));
    surface("road Datum", of("Road", Some("Datum")));
    surface("Finished", of("Road", None));
    surface("Lane Top", of("Lane", None));
    let names = || -> Vec<String> { p.surfaces().into_iter().map(|s| s.name).filter(|n| n != "EG").collect() };

    let h = run(&p, super::corridor_rename, "Road = High Street");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(names(), ["Finished", "High Street Datum", "High Street Top", "Lane Top"]);
    for s in p.surfaces() {
        if let Definition::Corridor { corridor, .. } = &s.definition {
            assert_eq!(corridor, if s.name == "Lane Top" { "Lane" } else { "High Street" }, "{}", s.name);
        }
    }
    let said = h.infos.join("\n");
    assert!(said.contains("Its surface 'Road Top' is now 'High Street Top'.") && said.contains("'road Datum' is now 'High Street Datum'") && !said.contains("Finished"), "{said}");
    assert_eq!(h.undo.len(), 1, "one undo step: {:?}", h.undo);

    // A new name that is taken: the surface keeps its name, and says why.
    let h = run(&p, super::corridor_rename, "High Street = Lane");
    assert_err(&h, "already a corridor named 'Lane'");
    surface("Avenue Top", Definition::Tin);
    let h = run(&p, super::corridor_rename, "High Street = Avenue");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(names(), ["Avenue Datum", "Avenue Top", "Finished", "High Street Top", "Lane Top"]);
    assert!(h.infos.join("\n").contains("Its surface 'High Street Top' keeps its name: There is already a surface named 'Avenue Top'."), "{:?}", h.infos);
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Open decision 4 of hunt 2, the leader's default: `CURVEFREQ=0.01` was
/// taken (2215 sections on 283 m). `FREQ=` and `CURVEFREQ=` (and a region's
/// `FREQ=`) take 0.5 m or more; below it the refusal gives the bound, and
/// nothing is saved.
#[test]
fn section_spacing_has_a_lower_bound() {
    let p = hunt_project("hunt2-freq-bound", 100.0, false, 100.0);
    crate::project::tests::save_composer_copy(&p, "Road");
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(100.0, 102.0)]);
    for (args, key) in [("Main_Road PROFILE=FG ASSEMBLY=Road NAME=C1 FREQ=0.01", "FREQ=0.01"), ("Main_Road PROFILE=FG ASSEMBLY=Road NAME=C1 CURVEFREQ=0.49", "CURVEFREQ=0.49")] {
        let h = run(&p, super::corridor, args);
        assert_err(&h, &format!("{key}: sections can't be closer than 0.5 m apart. Give 0.5 or more."));
        assert!(p.corridors().is_empty(), "{args}: nothing is saved");
    }
    // The bound itself is taken, and what is not a number reads as before.
    let h = run(&p, super::corridor, "Main_Road PROFILE=FG ASSEMBLY=Road NAME=C1 FREQ=0.5 CURVEFREQ=0.5");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let c = &p.corridors()[0];
    assert_eq!((c.frequency, c.curve_frequency), (0.5, Some(0.5)));
    let h = run(&p, super::corridor, "Main_Road NAME=C1 FREQ=-2");
    assert_err(&h, "FREQ=-2: needs a positive number");
    // A region's own frequency the same.
    let h = run(&p, super::corr_region, "C1 ADD FROM=0 TO=50 FREQ=0.1");
    assert_err(&h, "FREQ=0.1: sections can't be closer than 0.5 m apart");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// Open decision 2 of hunt 2, the leader's default: Delete Alignment keeps
/// what names the alignment (as documented) and now says so: its result
/// lists what it left and how to remove it. The typed delete is a save in
/// the version history, so `RD_RESTORE LIST` shows it and a Restore brings
/// the alignment back. A corridor left without its alignment is marked out
/// of date, and every rebuild of it (Rebuild, Export to RME's, the one
/// after a save) gives the same reason: it needs its alignment.
#[test]
fn delete_alignment_says_what_it_left_and_can_be_taken_back() {
    let p = hunt_project("hunt2-align-delete", 300.0, false, 100.0);
    crate::project::tests::save_composer_copy(&p, "Road");
    save_design(&p, "FG", vec![Pvi::new(0.0, 101.0), Pvi::new(300.0, 102.0)]);
    let corridor = civil_engine::corridor::CorridorData {
        name: "Road".into(),
        alignment: "Main Road".into(),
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
    };
    p.save_corridor(&corridor).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::profile_view(&mut host, "AT=400:500 NAME=V1 Main Road"));
    with_config(&p, || super::view_frames(&mut host, "Main_Road PROFILE=FG NAME=VF1"));
    with_config(&p, || super::rebuild(&mut host, "CORRIDORS ALL"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(civil_engine::corridor_state::out_of_date(&p.dir).is_empty());

    host.infos.clear();
    with_config(&p, || super::align_delete(&mut host, "Main_Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let said = host.infos.join("\n");
    assert!(said.contains("Left in the project, still naming 'Main Road': 1 profile (FG); 1 profile view (V1); 1 corridor (Road); 1 view frame group (VF1)."), "{said}");
    assert!(said.contains("Take Back Last Save brings it back") && said.contains("To remove them instead: corridors with ") && said.contains("› Delete Corridor;") && said.contains("Profiles, views and sample lines are listed under their alignment"), "{said}");
    assert!(!said.contains("RD_"), "the result names buttons: {said}");
    assert!(p.alignment("Main Road").is_err());

    // The corridor is out of date, and each rebuild says what it needs.
    assert_eq!(civil_engine::corridor_state::read(&p.dir, "Road").out_of_date.as_deref(), Some("Alignment 'Main Road' was deleted"));
    let why = super::rebuild_corridor(&p, &corridor).err().expect("no alignment, no rebuild");
    assert!(why.starts_with("Corridor 'Road' needs its alignment 'Main Road', which is no longer in the project."), "{why}");
    host.infos.clear();
    with_config(&p, || super::rebuild(&mut host, ""));
    let said = host.infos.join("\n");
    assert!(said.contains("needs its alignment 'Main Road'") && !said.contains("up to date"), "{said}");
    assert!(civil_engine::corridor_state::read(&p.dir, "Road").out_of_date.is_some_and(|w| w.contains("needs its alignment")));

    // The delete is in the list, and the newest save: taken back.
    host.infos.clear();
    host.errors.clear();
    with_config(&p, || super::restore(&mut host, "LIST"));
    assert!(host.infos.iter().any(|l| l.contains("1. ") && l.contains("Delete Alignment") && l.contains("alignment Main Road")), "{:?}", host.infos);
    with_config(&p, || super::restore(&mut host, "LAST"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(p.alignment("Main Road").is_ok(), "the alignment is back");
    host.infos.clear();
    with_config(&p, || super::rebuild(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.join("\n").contains("Updated: corridor Road"), "{:?}", host.infos);
    assert!(civil_engine::corridor_state::out_of_date(&p.dir).is_empty());

    // An alignment nothing names: the delete says only that it went.
    let pis = [Pi::new(Point::new(0.0, 50.0), None), Pi::new(Point::new(200.0, 50.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side Street".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    host.infos.clear();
    with_config(&p, || super::align_delete(&mut host, "NAMES=Side_Street,Main_Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let said = host.infos.join("\n");
    assert_eq!(said.matches("Left in the project").count(), 1, "{said}");
    assert!(said.contains("still naming 'Main Road'") && said.contains("for the others, type RD_RESTORE LIST"), "{said}");
    let _ = std::fs::remove_dir_all(&p.dir);
}
