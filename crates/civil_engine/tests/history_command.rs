// SPDX-License-Identifier: GPL-3.0-or-later
//! One version-history save per command (`history::command`): the files a
//! command changes between `begin` and `end` are one save, whichever
//! writer it used.

use civil_engine::history::{self, command};
use civil_engine::project::{write_atomic, Project};
use civil_engine::test_support::TempDir;

fn project(tag: &str) -> (TempDir, Project) {
    let tmp = TempDir::new(tag);
    let dir = tmp.path().join("P");
    std::fs::create_dir_all(&dir).unwrap();
    (tmp, Project::new("P", dir))
}

fn read(p: &Project, rel: &str) -> Option<String> {
    std::fs::read_to_string(p.dir.join(rel)).ok()
}

/// A changed file, a new file and a removed file are one save; Restore
/// puts all three back, and restoring the Restore brings the change again.
#[test]
fn a_command_is_one_save_and_restore_puts_it_back() {
    let (_tmp, p) = project("history-command-one");
    write_atomic(&p.dir.join("parcels.json"), "old").unwrap();
    write_atomic(&p.dir.join("gone.json"), "here").unwrap();
    assert!(history::saves(&p).is_empty(), "no command open: no save");

    command::begin(&p.dir);
    write_atomic(&p.dir.join("parcels.json"), "new").unwrap();
    write_atomic(&p.dir.join("parcels.json"), "newer").unwrap();
    std::fs::create_dir_all(p.dir.join("survey")).unwrap();
    history::write(p.dir.join("survey/T1.json"), "made").unwrap();
    history::remove_file(p.dir.join("gone.json")).unwrap();
    let save = command::end("Create Parcels").expect("a save");

    assert_eq!(save.label, "Create Parcels");
    assert!(save.drawn, "a command redraws what it changes");
    let mut files: Vec<(&str, bool)> = save.files.iter().map(|f| (f.path.as_str(), f.existed)).collect();
    files.sort();
    assert_eq!(files, [("gone.json", true), ("parcels.json", true), ("survey/T1.json", false)]);
    let saves = history::saves(&p);
    assert_eq!(saves.len(), 1);
    assert!(history::finished(&p, &saves[0].id));

    history::restore(&p, &save.id).unwrap();
    assert_eq!(read(&p, "parcels.json").as_deref(), Some("old"), "the first copy, not the one before the second write");
    assert_eq!(read(&p, "gone.json").as_deref(), Some("here"));
    assert_eq!(read(&p, "survey/T1.json"), None, "the file the command made is removed");
    let undo = &history::saves(&p)[0];
    history::restore(&p, &undo.id.clone()).unwrap();
    assert_eq!(read(&p, "parcels.json").as_deref(), Some("newer"));
    assert_eq!(read(&p, "gone.json"), None);
    assert_eq!(read(&p, "survey/T1.json").as_deref(), Some("made"));
}

/// A command that writes a file back as it was, or writes only what is not
/// project data, leaves no save and no history folder.
#[test]
fn a_command_that_changes_nothing_leaves_no_save() {
    let (_tmp, p) = project("history-command-none");
    write_atomic(&p.dir.join("profileviews.json"), "same").unwrap();

    command::begin(&p.dir);
    assert!(command::end("List").is_none(), "nothing written");

    command::begin(&p.dir);
    write_atomic(&p.dir.join("profileviews.json"), "same").unwrap();
    std::fs::create_dir_all(p.dir.join("reports")).unwrap();
    write_atomic(&p.dir.join("reports/P_Curves.csv"), "a,b").unwrap();
    write_atomic(&p.dir.join("working.json"), "{}").unwrap();
    assert!(command::end("Draw").is_none(), "a redraw and a report are no save");
    assert!(history::saves(&p).is_empty());
    assert!(!p.dir.join("history").exists(), "the folder made for the copies is gone");

    for rel in ["reports/P.csv", "working.json", "history/x/manifest.json", ".civil-live/section-cut.json", "rme/civil-ocs-estimate.json", "a.tmp"] {
        assert!(!command::is_project_data(rel), "{rel}");
    }
    for rel in ["points.json", "surface/EG.json", "hydraulics/pipes/Storm.json", "rme/layers.json"] {
        assert!(command::is_project_data(rel), "{rel}");
    }
}

/// A command that makes a save of its own and writes another file past it
/// is still one line of the Restore list: the other file joins that save.
#[test]
fn files_written_past_the_commands_own_save_join_it() {
    let (_tmp, p) = project("history-command-own");
    write_atomic(&p.dir.join("sectionviews.json"), "views").unwrap();
    write_atomic(&p.dir.join("volumetable.json"), "table").unwrap();

    command::begin(&p.dir);
    // Written before the command's own save names it: the older copy wins.
    write_atomic(&p.dir.join("sectionviews.json"), "half").unwrap();
    history::apply_files(&p, &[p.dir.join("sectionviews.json")], "Move section views", || write_atomic(&p.dir.join("sectionviews.json"), "moved")).unwrap();
    write_atomic(&p.dir.join("volumetable.json"), "moved too").unwrap();
    let save = command::end("Move Object").expect("the command's own save");

    assert_eq!(save.label, "Move section views", "the command's own label stays");
    let saves = history::saves(&p);
    assert_eq!(saves.len(), 1, "{:?}", saves.iter().map(|s| &s.label).collect::<Vec<_>>());
    let mut files: Vec<&str> = saves[0].files.iter().map(|f| f.path.as_str()).collect();
    files.sort();
    assert_eq!(files, ["sectionviews.json", "volumetable.json"]);
    history::restore(&p, &save.id).unwrap();
    assert_eq!(read(&p, "sectionviews.json").as_deref(), Some("views"));
    assert_eq!(read(&p, "volumetable.json").as_deref(), Some("table"));
}

/// A folder moved away (a delete that keeps the files in a bin) is kept
/// file by file at both ends.
#[test]
fn a_renamed_folder_is_restored() {
    let (_tmp, p) = project("history-command-rename");
    std::fs::create_dir_all(p.dir.join("parcels/S1")).unwrap();
    write_atomic(&p.dir.join("parcels/S1/site.json"), "site").unwrap();
    std::fs::create_dir_all(p.dir.join("parcels/deleted")).unwrap();

    command::begin(&p.dir);
    history::rename(p.dir.join("parcels/S1"), p.dir.join("parcels/deleted/S1")).unwrap();
    let save = command::end("Delete Parcels").expect("a save");
    assert_eq!(read(&p, "parcels/S1/site.json"), None);
    assert_eq!(read(&p, "parcels/deleted/S1/site.json").as_deref(), Some("site"));

    history::restore(&p, &save.id).unwrap();
    assert_eq!(read(&p, "parcels/S1/site.json").as_deref(), Some("site"));
    assert_eq!(read(&p, "parcels/deleted/S1/site.json"), None);
}

/// A command left open (a panic before its end) is dropped by the next
/// one, and writes outside the open project are not its business.
#[test]
fn a_command_left_open_is_dropped() {
    let (_tmp, p) = project("history-command-open");
    let (_tmp2, other) = project("history-command-other");
    write_atomic(&p.dir.join("a.json"), "1").unwrap();
    command::begin(&p.dir);
    write_atomic(&p.dir.join("a.json"), "2").unwrap();
    command::begin(&p.dir);
    write_atomic(&other.dir.join("b.json"), "x").unwrap();
    assert!(command::end("Second").is_none());
    assert!(history::saves(&p).is_empty() && history::saves(&other).is_empty());
    assert!(!p.dir.join("history").exists());
}

/// A step of a command the host calls past the dispatcher (a click, a
/// dialog's answer) runs in `scoped`: what it writes is one save, and
/// inside an open command it joins that command's save.
#[test]
fn a_step_outside_the_dispatcher_is_a_save_and_joins_an_open_command() {
    let (_tmp, p) = project("history-command-scoped");
    write_atomic(&p.dir.join("a.json"), "1").unwrap();
    let out = command::scoped(&p.dir, "Edit Regions", || write_atomic(&p.dir.join("a.json"), "2").map(|()| 7));
    assert_eq!(out, Ok(7));
    assert_eq!(history::saves(&p).iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["Edit Regions"]);
    // A step that writes nothing makes no save.
    command::scoped(&p.dir, "Edit Regions", || ());
    assert_eq!(history::saves(&p).len(), 1);

    command::begin(&p.dir);
    write_atomic(&p.dir.join("b.json"), "x").unwrap();
    command::scoped(&p.dir, "Inner", || write_atomic(&p.dir.join("a.json"), "3").unwrap());
    let save = command::end("Outer").expect("one save for both");
    assert_eq!(save.label, "Outer");
    let mut files: Vec<&str> = save.files.iter().map(|f| f.path.as_str()).collect();
    files.sort();
    assert_eq!(files, ["a.json", "b.json"]);
    assert_eq!(history::saves(&p).len(), 2);
}
