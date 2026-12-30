// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 34 (#2189): the list and inquiry commands `RD_PROFILELIST`,
//! `RD_ALIGNLIST`, `RD_POINTLIST`, `RD_POINTDRAW`, `RD_STAOFF`, `RD_ALIGNINQ`.
//! See docs/list-cmds-hunt.md.

use super::profiles_hunt::*;
use super::*;

fn run(p: &crate::project::Project, f: fn(&mut dyn HostApi, &str), args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host
}

#[test]
fn profile_list_finds_the_alignment_like_other_commands() {
    let p = hunt_project("h34-plist", 200.0, false, 10.0);
    let h = run(&p, super::profile_list, "main_road");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let h = run(&p, super::profile_list, "Nope");
    assert_err(&h, "Nope");
}

#[test]
fn list_commands_refuse_stray_options() {
    let p = hunt_project("h34-stray", 200.0, false, 10.0);
    assert_err(&run(&p, super::align_list, "junk"), "takes no options");
    assert_err(&run(&p, super::point_list, "junk"), "takes no options");
    assert_err(&run(&p, super::point_draw, "junk"), "takes no options");
}

#[test]
fn sta_off_and_inq_refuse_bad_points() {
    let p = hunt_project("h34-staoff", 200.0, false, 10.0);
    for a in ["Main_Road AT=nan,5", "Main_Road AT=1,inf", "Main_Road AT=abc", "Main_Road BAD=1"] {
        assert!(!run(&p, super::sta_off, a).errors.is_empty(), "{a}");
        assert!(!run(&p, super::align_inq, a).errors.is_empty(), "{a}");
    }
}

#[test]
fn point_draw_refuses_bad_group_style_before_the_undo_group() {
    use civil_engine::points::{CogoPoint, PointGroup, PointStore, PointStyle, Rule};
    let p = hunt_project("h34-pdraw", 200.0, false, 10.0);
    let points = vec![CogoPoint { number: 1, name: None, northing: 1.0, easting: 2.0, elevation: None, desc: String::new(), layer: None }];
    // A styled group whose rule names a group that doesn't exist.
    let bad = PointGroup { name: "Bad".into(), style: Some(PointStyle::default()), include: Rule { groups: vec!["Missing".into()], ..Default::default() }, ..Default::default() };
    p.save_points(&PointStore { points, groups: vec![bad], ..Default::default() }).unwrap();
    let h = run(&p, super::point_draw, "");
    assert_err(&h, "Point group styles");
    assert!(h.undo.is_empty(), "no undo group: {:?}", h.undo);
}
