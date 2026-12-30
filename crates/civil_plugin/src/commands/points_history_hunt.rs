// SPDX-License-Identifier: GPL-3.0-or-later
//! Points, point groups and description keys in the version history (user,
//! 2026-12-01): every point command is one save of the project's history
//! under a plain name, so `RD_RESTORE` takes back a rename, a delete, an
//! import or a key change, and the drawn points follow.

use super::dialogs_hunt::{discard, dispatch, two_road_project};
use super::profiles_hunt::{with_config, TestHost};
use crate::project::Project;
use civil_engine::history;
use civil_engine::points::{CogoPoint, PointGroup, PointStore, Rule};

fn point(number: u32, n: f64, e: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: Some(10.0 + f64::from(number)), desc: "EP".into(), layer: None }
}

/// Four points, the group `Edge` (1 to 3) and the group `Uses`, whose rule
/// takes `Edge`. Written as a fixture: no save in the history.
fn points_project(tag: &str) -> Project {
    let p = two_road_project(tag);
    let mut store = PointStore { points: vec![point(1, 0.0, 0.0), point(2, 50.0, 0.0), point(3, 0.0, 50.0), point(4, 60.0, 70.0)], ..Default::default() };
    store.push_group(PointGroup { name: "Edge".into(), points: vec![1, 2, 3], ..Default::default() });
    store.push_group(PointGroup { name: "Uses".into(), include: Rule { groups: vec!["Edge".into()], ..Default::default() }, ..Default::default() });
    p.save_points(&store).unwrap();
    p
}

fn run(p: &Project, host: &mut TestHost, line: &str) {
    host.errors.clear();
    with_config(p, || dispatch(host, line));
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
}

/// The labels of the project's saves, newest first.
fn labels(p: &Project) -> Vec<String> {
    history::saves(&p.core()).into_iter().map(|s| s.label).collect()
}

fn numbers(p: &Project) -> Vec<u32> {
    p.points().unwrap().points.iter().map(|q| q.number).collect()
}

/// A delete and an import are each one save, named as the button, and
/// `RD_RESTORE LAST` puts the points back; taking the restore back brings
/// the change again.
#[test]
fn a_point_delete_and_an_import_can_be_restored() {
    let p = points_project("points-history-delete");
    let mut host = TestHost::new();
    assert!(labels(&p).is_empty(), "a fixture is no save: {:?}", labels(&p));

    run(&p, &mut host, "RD_POINTDEL 2");
    assert_eq!(numbers(&p), [1, 3, 4]);
    assert_eq!(labels(&p), ["Points: Delete Points"]);
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(numbers(&p), [1, 2, 3, 4], "the deleted point is back");
    assert_eq!(p.points().unwrap().group("Edge").unwrap().points, [1, 2, 3], "and in its group");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(numbers(&p), [1, 3, 4], "restoring the restore deletes it again");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(numbers(&p), [1, 2, 3, 4]);

    let before = std::fs::read(p.dir.join("points.json")).unwrap();
    let saves = labels(&p).len();
    let file = p.dir.join("more.csv");
    std::fs::write(&file, "101,500.0,500.0,12.0,GR\n102,510.0,500.0,12.5,GR\n").unwrap();
    run(&p, &mut host, &format!("RD_POINTIMPORT {}", file.display()));
    assert_eq!(numbers(&p), [1, 2, 3, 4, 101, 102]);
    assert_eq!(labels(&p).len(), saves + 1, "one command, one save: {:?}", labels(&p));
    assert_eq!(labels(&p)[0], "Points: Import Points");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(std::fs::read(p.dir.join("points.json")).unwrap(), before, "the import is taken back byte for byte");
    discard(&p);
}

/// A group rename is one save with everything that follows it (the store,
/// the description keys, the report template), and one Restore puts them
/// all back.
#[test]
fn a_point_group_rename_is_restored_with_what_follows_it() {
    use civil_engine::report_creator as rc;
    let p = points_project("points-history-rename");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_DESCKEY EP* GROUP=Edge");
    let mut template = rc::Template::new("Edge points", rc::sources::SourceKind::Points);
    template.params.group = Some("Edge".into());
    rc::save_template(&p.dir, "Edge points", &template).unwrap();
    let saves = labels(&p).len();

    run(&p, &mut host, "RD_POINTGROUP Edge RENAME=Kerb_left");
    assert_eq!(labels(&p).len(), saves + 1, "{:?}", labels(&p));
    assert_eq!(labels(&p)[0], "Points: Point Groups");
    let store = p.points().unwrap();
    assert!(store.group("Edge").is_none() && store.group("Kerb left").is_some());
    assert_eq!(p.desc_keys()[0].group.as_deref(), Some("Kerb left"));
    assert_eq!(rc::load_template(&p.dir, "Edge points").unwrap().1.params.group.as_deref(), Some("Kerb left"));

    run(&p, &mut host, "RD_RESTORE LAST");
    let store = p.points().unwrap();
    assert!(store.group("Kerb left").is_none() && store.group("Edge").is_some_and(|g| g.points == [1, 2, 3]));
    assert_eq!(store.group("Uses").unwrap().include.groups, ["Edge"], "the rule that takes it");
    assert_eq!(p.desc_keys()[0].group.as_deref(), Some("Edge"), "the key");
    assert_eq!(rc::load_template(&p.dir, "Edge points").unwrap().1.params.group.as_deref(), Some("Edge"), "the template");
    discard(&p);
}

/// A description key change is a save too. The first key creates
/// `desckeys.json`, so its Restore removes the file; with the points drawn
/// the Restore redraws them on the layers they had.
#[test]
fn a_description_key_change_is_restored_and_the_points_redrawn() {
    let p = points_project("points-history-keys");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTDRAW");
    let drawn = host.on_layer(crate::draw::LAYER_POINTS).len();
    assert!(drawn >= 4, "{drawn} marker entities");
    assert!(labels(&p).is_empty(), "drawing writes nothing: {:?}", labels(&p));

    run(&p, &mut host, "RD_DESCKEY EP* LAYER=V-EP");
    assert_eq!(labels(&p), ["Points: Description Keys"]);
    assert_eq!(p.desc_keys().len(), 1);
    assert!(host.on_layer(crate::draw::LAYER_POINTS).is_empty() && !host.on_layer("V-EP").is_empty(), "the key's layer");

    run(&p, &mut host, "RD_RESTORE LAST");
    assert!(p.desc_keys().is_empty() && !p.dir.join("desckeys.json").exists(), "the file the key made is gone");
    assert!(host.on_layer("V-EP").is_empty(), "nothing left on the key's layer");
    assert_eq!(host.on_layer(crate::draw::LAYER_POINTS).len(), drawn, "the points are drawn as before");

    // A second key, then the first one changed: each its own save.
    run(&p, &mut host, "RD_DESCKEY EP* LAYER=V-EP");
    run(&p, &mut host, "RD_DESCKEY GR* LAYER=V-GR");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(p.desc_keys().iter().map(|k| k.code.as_str()).collect::<Vec<_>>(), ["EP*"]);
    discard(&p);
}

/// A delete with the points drawn: the Restore draws the point again.
#[test]
fn a_restored_delete_draws_the_point_again() {
    let p = points_project("points-history-drawn");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTDRAW");
    let drawn = host.on_layer(crate::draw::LAYER_POINTS).len();
    run(&p, &mut host, "RD_POINTDEL 2-3");
    assert!(host.on_layer(crate::draw::LAYER_POINTS).len() < drawn);
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(host.on_layer(crate::draw::LAYER_POINTS).len(), drawn);
    discard(&p);
}

/// No command saves the points or the keys past the history: outside the
/// tests, only the project's own writers call the plain `save_points` and
/// `save_desc_keys`.
#[test]
fn no_command_writes_the_points_outside_the_history() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
    let mut seen = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let f = e.unwrap().path();
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        if !name.ends_with(".rs") || name.ends_with("_hunt.rs") || name.ends_with("_tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        // The file's own tests (fixtures) start at its test module.
        let code = text.split("#[cfg(test)]\nmod ").next().unwrap();
        for (n, line) in code.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            assert!(!line.contains(".save_points(") && !line.contains(".save_desc_keys("), "{}:{}: use commit_points / commit_desc_keys, so Restore can take it back", f.display(), n + 1);
            seen += usize::from(line.contains(".commit_points(") || line.contains(".commit_desc_keys("));
        }
    }
    assert!(seen >= 9, "only {seen} point saves found: the scan lost its call sites");
}
