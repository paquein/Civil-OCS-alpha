// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 33 (#2186): `RD_PROFAPPLY`, `RD_PROFCOPY`, `RD_PROFOFFSET`,
//! `RD_PROFSUPERIMPOSE`, `RD_PROFIMPORT`, `RD_PROFCHECK` and `RD_PROFREPORT`
//! on a temporary project through the fake host of `profiles_hunt`. See
//! docs/prof-cmds-hunt.md.

use super::profiles_hunt::*;
use super::*;
use crate::project::Project;
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::profile::Pvi;
use civil_engine::Point;

fn pvi(s: f64, z: f64) -> Pvi {
    Pvi::new(s, z)
}

fn fg(p: &Project) {
    save_design(p, "FG", vec![pvi(0.0, 100.0), pvi(100.0, 102.0), pvi(200.0, 101.0)]);
}

fn profile(p: &Project, name: &str) -> Option<civil_engine::profile::ProfileData> {
    reloaded(p).profiles("Main Road").into_iter().find(|x| x.name == name)
}

/// A second alignment "Side Road", 150 m long, east of Main Road.
fn add_side(p: &Project) {
    let pis = [Pi::new(Point::new(0.0, 20.0), None), Pi::new(Point::new(150.0, 20.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
}

fn run(p: &Project, f: fn(&mut dyn HostApi, &str), args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host
}

#[test]
fn offset_loop_is_refused() {
    let p = hunt_project("h33-loop", 200.0, false, 10.0);
    fg(&p);
    assert!(run(&p, super::prof_offset, "FG NAME=Edge DZ=-1").errors.is_empty());
    assert!(run(&p, super::prof_offset, "Edge NAME=Edge2 DZ=-1").errors.is_empty());
    // Edge would follow Edge2, which follows Edge.
    let h = run(&p, super::prof_offset, "Edge2 NAME=Edge DZ=1");
    assert_err(&h, "loop");
    assert_eq!(profile(&p, "Edge").unwrap().offset_of.unwrap().parent, "FG", "Edge still follows FG");
}

#[test]
fn offset_and_raise_refuse_huge_values() {
    let p = hunt_project("h33-huge", 200.0, false, 10.0);
    fg(&p);
    for a in ["FG NAME=X SLOPE=1e200 WIDTH=1e200", "FG NAME=X DZ=1e308", "FG NAME=X DZ=1e300"] {
        let h = run(&p, super::prof_offset, a);
        assert_err(&h, "out of range");
        assert!(profile(&p, "X").is_none(), "{a}");
    }
    let h = run(&p, super::prof_raise, "FG DZ=1e300");
    assert_err(&h, "out of range");
    assert_eq!(profile(&p, "FG").unwrap().pvis[0].elevation, 100.0);
}

#[test]
fn superimpose_loop_is_refused() {
    let p = hunt_project("h33-sloop", 200.0, false, 10.0);
    add_side(&p);
    fg(&p);
    assert!(run(&p, super::prof_superimpose, "FG TO=Side_Road NAME=P").errors.is_empty());
    let h = run(&p, super::prof_superimpose, "P ALIGN=Side_Road TO=Main_Road NAME=Q");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    // P (Side) would now follow Q (Main), which follows P.
    let h = run(&p, super::prof_superimpose, "Q TO=Side_Road NAME=P");
    assert_err(&h, "loop");
}

#[test]
fn check_maxgrade_is_not_saved_when_the_profile_is_missing() {
    let p = hunt_project("h33-check", 200.0, false, 10.0);
    fg(&p);
    let h = run(&p, super::prof_check, "Nope MAXGRADE=8");
    assert!(!h.errors.is_empty());
    assert_eq!(reloaded(&p).criteria().max_grade, None, "a refused check leaves the setting alone");
    for bad in ["MAXGRADE=0", "MAXGRADE=-3", "MAXGRADE=nan", "MAXGRADE=inf", "FG MAXGRADE=x"] {
        let h = run(&p, super::prof_check, bad);
        assert!(!h.errors.is_empty(), "{bad}");
        assert_eq!(reloaded(&p).criteria().max_grade, None, "{bad}");
    }
}

#[test]
fn report_refuses_bad_step() {
    let p = hunt_project("h33-rep", 200.0, false, 10.0);
    fg(&p);
    for a in ["FG STEP=0", "FG STEP=-5", "FG STEP=NaN", "FG STEP=1e-9"] {
        let h = run(&p, super::prof_report, a);
        assert!(!h.errors.is_empty(), "{a}");
    }
    assert!(!p.dir.join("reports").exists() || std::fs::read_dir(p.dir.join("reports")).unwrap().next().is_none(), "no files from refused reports");
    let h = run(&p, super::prof_report, "FG STEP=50");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
}

#[test]
fn import_hostile_files() {
    let p = hunt_project("h33-imp", 200.0, false, 10.0);
    fg(&p);
    let dir = civil_engine::test_support::TempDir::new("h33-imp");
    let w = |n: &str, t: &str| {
        let f = dir.join(n);
        std::fs::write(&f, t).unwrap();
        f.display().to_string()
    };
    for (n, t, want) in [
        ("dup.csv", "0,100\n100,101\n100,102\n", "is not after"),
        ("one.csv", "0,100\n", "at least two rows"),
        ("nan.csv", "0,100\n100,nan\n", "not an elevation"),
        ("huge.csv", "0,1e308\n100,-1e308\n", "out of range"),
        ("stahuge.csv", "0,100\n1e300,101\n", "out of range"),
        ("curve.csv", "0,100\n100,101,500\n200,100\n", "overlaps"),
    ] {
        let f = w(n, t);
        let h = run(&p, super::prof_import, &format!("{f} NAME=I"));
        assert_err(&h, want);
        assert!(profile(&p, "I").is_none(), "{n}: nothing saved");
    }
    // A start before the alignment imports with a warning.
    let f = w("neg.csv", "-50,100\n100,101\n");
    let h = run(&p, super::prof_import, &format!("{f} NAME=I"));
    assert!(h.errors.is_empty() && h.infos.iter().any(|i| i.contains("runs past the ends")), "{:?} {:?}", h.errors, h.infos);
    assert!(profile(&p, "I").is_some());
    let h = run(&p, super::prof_import, &format!("{} NAME=I", dir.join("missing.csv").display()));
    assert!(!h.errors.is_empty());
    let h = run(&p, super::prof_import, &format!("{} NAME=I", dir.path().display()));
    assert!(!h.errors.is_empty());
}

/// RD_PROFEDIT opens the PVI table in a dialog (#2239); bare, it picks the
/// alignment first (no dialog after a pick).
#[test]
fn prof_edit_opens_the_table_dialog_and_picks_first() {
    let p = hunt_project("h33-edit-dialog", 200.0, false, 10.0);
    fg(&p);
    let h = run(&p, super::prof_edit, "FG");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(h.interactive, 1, "the table dialog opens");
    assert!(h.infos.iter().any(|l| l.contains("PVI table of 'FG'")), "{:?}", h.infos);
    assert!(proftable_path(&p, &profile(&p, "FG").unwrap()).exists());
    // The bare button picks an alignment; the pick dispatches the name.
    let h = run(&p, super::prof_edit, "");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(h.interactive, 1, "a pick starts, no dialog yet");
    // An edited table is shown as it is, and said so.
    let path = proftable_path(&p, &profile(&p, "FG").unwrap());
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut f: Vec<String> = lines[2].split(',').map(String::from).collect();
    f[2] = "109.000".into();
    lines[2] = f.join(",");
    let edited = lines.join("\n") + "\n";
    std::fs::write(&path, &edited).unwrap();
    let h = run(&p, super::prof_edit, "FG");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(h.infos.iter().any(|l| l.contains("changes not applied yet; they are shown")), "{:?}", h.infos);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited, "the edit is kept");
}

#[test]
fn copy_and_apply_edges() {
    let p = hunt_project("h33-copy", 200.0, false, 10.0);
    add_side(&p);
    fg(&p);
    for a in ["FG NAME=C FROM=150 TO=50", "FG NAME=C FROM=100 TO=100", "FG NAME=C FROM=500 TO=600", "FG NAME=C TOALIGN=Nope", "FG NAME=FG", "FG NAME=C FROM=abc"] {
        let h = run(&p, super::prof_copy, a);
        assert!(!h.errors.is_empty() && profile(&p, "C").is_none(), "{a}");
    }
    // Apply: no table, damaged table, duplicate stations.
    let h = run(&p, super::prof_apply, "FG");
    assert_err(&h, "Cannot read");
    let h = run(&p, super::prof_edit, "FG");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let path = proftable_path(&p, &profile(&p, "FG").unwrap());
    for t in ["garbage", "", "0,1\n0,2\n"] {
        std::fs::write(&path, t).unwrap();
        let h = run(&p, super::prof_apply, "FG");
        assert!(!h.errors.is_empty(), "{t:?}");
        assert_eq!(profile(&p, "FG").unwrap().pvis.len(), 3);
    }
}

/// Hunt 2 item 5: a save of one profile rebuilt (and reported) every
/// corridor on the alignment, also one that uses another profile. Only the
/// corridors that use the changed profile, or one that follows it, are
/// marked and rebuilt.
#[test]
fn a_profile_save_only_rebuilds_the_corridors_that_use_it() {
    use civil_engine::corridor::CorridorData;
    let p = hunt_project("h2-profile-corridors", 200.0, false, 10.0);
    fg(&p);
    save_design(&p, "H1", vec![pvi(0.0, 100.0), pvi(200.0, 104.0)]);
    crate::project::tests::save_composer_copy(&p, "Road");
    let corridor = |name: &str, profile: &str| CorridorData {
        name: name.into(),
        alignment: "Main Road".into(),
        profile: profile.into(),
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
    p.save_corridor(&corridor("On FG", "FG")).unwrap();
    p.save_corridor(&corridor("On H1", "H1")).unwrap();
    // A new profile nothing uses: no corridor is touched.
    let h = run(&p, super::prof_copy, "FG NAME=H2");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let said = |h: &TestHost| h.infos.join("\n");
    assert!(!said(&h).contains("corridor"), "{}", said(&h));
    assert!(civil_engine::corridor_state::out_of_date(&p.dir).is_empty());
    // A change of H1 rebuilds its corridor only.
    let h = run(&p, super::prof_raise, "H1 DZ=0.5");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(said(&h).contains("Updated: corridor On H1"), "{}", said(&h));
    assert!(!said(&h).contains("On FG"), "{}", said(&h));
    // A corridor on an offset profile follows a change of the parent.
    assert!(run(&p, super::prof_offset, "FG NAME=Edge DZ=-1").errors.is_empty());
    p.save_corridor(&corridor("On Edge", "Edge")).unwrap();
    let h = run(&p, super::prof_raise, "FG DZ=0.5");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(said(&h).contains("corridor On FG") && said(&h).contains("corridor On Edge"), "{}", said(&h));
    assert!(!said(&h).contains("On H1"), "{}", said(&h));
}
