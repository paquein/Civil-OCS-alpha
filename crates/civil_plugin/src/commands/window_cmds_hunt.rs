// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 35 (#2194): `RD_ALIGNDEFINE`, `RD_ALIGNEDIT`, `RD_PROFILEDESIGN`,
//! `RD_PROFEDIT`, the editor windows, `RD_COMPOSER`, `RD_COMPOSERPLINES` and
//! the panel commands. See docs/window-cmds-hunt.md.

use super::profiles_hunt::*;
use super::*;

fn run(p: &crate::project::Project, f: fn(&mut dyn HostApi, &str), args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host
}

#[test]
fn windows_refuse_unknown_alignments() {
    let p = hunt_project("h35-win", 200.0, false, 10.0);
    for f in [super::align_window, super::prof_window, super::super_window] {
        assert_err(&run(&p, f, "Nope"), "Nope");
        assert_err(&run(&p, f, "#ZZ"), "");
    }
}

#[test]
fn define_refuses_non_finite_picks() {
    let p = hunt_project("h35-def", 200.0, false, 10.0);
    for a in ["#1A@nan,5", "#1A@5,inf", "#1A@5", "#1A", "#@1,2", "#1A@1,2 R=nan", "#1A@1,2 L=-5"] {
        let h = run(&p, super::align_define, a);
        assert!(!h.errors.is_empty(), "{a}: {:?}", h.infos);
        assert!(h.undo.is_empty(), "{a}");
    }
}

#[test]
fn edit_and_design_refuse_bad_names_without_undo() {
    let p = hunt_project("h35-edit", 200.0, false, 10.0);
    for (f, a) in [
        (super::align_edit as fn(&mut dyn HostApi, &str), "Nope"),
        (super::prof_edit, "Nope"),
        (super::prof_edit, "Main_Road ALIGN=Nope"),
        (super::profile_design, "Nope"),
        (super::profile_design, "Main_Road NOPE=1"),
        (super::composer, "junk"),
        (super::composer_plines, "junk"),
        (super::composer_plines, "#1A@nan,5"),
    ] {
        let h = run(&p, f, a);
        assert!(!h.errors.is_empty(), "{a}");
        assert!(h.undo.is_empty(), "{a}");
    }
}

#[test]
fn define_refuses_a_non_finite_pick_point_before_reading_objects() {
    let p = hunt_project("h35-nan", 200.0, false, 10.0);
    let h = run(&p, super::align_define, "#1A@nan,5");
    assert_err(&h, "not finite");
}
