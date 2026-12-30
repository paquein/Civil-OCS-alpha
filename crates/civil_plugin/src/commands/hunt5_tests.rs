// SPDX-License-Identifier: GPL-3.0-or-later
//! Hunt 5 (2026-12-02), the plugin side: what the last merge left over.
//! Restore redraws parcels and traverses, and every typed coordinate is
//! x,y (easting first).

use super::dialogs_hunt::{discard, dispatch, project};
use super::profiles_hunt::{with_config, TestHost};
use crate::draw;
use crate::parceldraw as pdraw;
use crate::project::Project;
use crate::draw::Tag;
use ocs_plugin_api::host::EntityType;

/// Run `line`, which must go through.
fn run(p: &Project, host: &mut TestHost, line: &str) {
    host.errors.clear();
    with_config(p, || dispatch(host, line));
    assert!(host.errors.is_empty(), "{line}: {:?}", host.errors);
}

/// Run `line`, which must be refused; its refusal.
fn refused(p: &Project, host: &mut TestHost, line: &str) -> String {
    host.errors.clear();
    with_config(p, || dispatch(host, line));
    assert_eq!(host.errors.len(), 1, "{line}: {:?} / {:?}", host.errors, host.infos.last());
    host.errors.remove(0)
}

const PARCEL_LAYERS: [&str; 2] = [pdraw::LAYER_PROP_LINE, pdraw::LAYER_PROP_LABL];

/// The texts drawn under `tag` on `layers`.
fn texts(host: &mut TestHost, layers: &[&str], tag: &Tag) -> Vec<String> {
    use ocs_plugin_api::host::HostApi as _;
    let handles = draw::tagged_handles(host, layers, tag);
    let mut out: Vec<String> = host
        .document()
        .entities()
        .filter(|e| handles.contains(&e.common().handle))
        .filter_map(|e| match e {
            EntityType::Text(t) => Some(t.value.clone()),
            EntityType::MText(t) => Some(t.value.clone()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

/// Restore put a parcel site's file back and left the drawing as the
/// taken-back command had it: a renamed parcel kept its new label, a
/// site deleted again stayed drawn. The drawn sites follow the project now.
#[test]
fn restore_redraws_the_parcels() {
    let p = project("hunt5-restore-parcels");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 SITE=RW");
    let tag = pdraw::tag("RW");
    let drawn = draw::tagged_handles(&mut host, &PARCEL_LAYERS, &tag).len();
    assert!(drawn > 0, "the site is drawn");
    let before = texts(&mut host, &PARCEL_LAYERS, &tag);

    run(&p, &mut host, "RD_PARCELEDIT RW RENAME PARCEL=ROW_1 NAME=Strip");
    let renamed = texts(&mut host, &PARCEL_LAYERS, &tag);
    assert_ne!(renamed, before, "the label shows the new name: {renamed:?}");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(texts(&mut host, &PARCEL_LAYERS, &tag), before, "the old name is back in the drawing");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(texts(&mut host, &PARCEL_LAYERS, &tag), renamed, "restoring the restore draws the new name");

    // A deleted site comes back in the project, not in the drawing: it
    // was not drawn when the restore ran, and nothing is added.
    run(&p, &mut host, "RD_PARCELDELETE SITE=RW ALL");
    assert!(draw::tagged_handles(&mut host, &PARCEL_LAYERS, &tag).is_empty());
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(civil_engine::parcel::sites(&p.dir).len(), 1);
    assert!(draw::tagged_handles(&mut host, &PARCEL_LAYERS, &tag).is_empty(), "nothing is added that was not drawn");
    run(&p, &mut host, "RD_PARCELLABEL SITE=RW");
    assert!(!draw::tagged_handles(&mut host, &PARCEL_LAYERS, &tag).is_empty());
    // The save before the labels is the restore of the delete: taking it
    // back deletes the site again, and its drawing goes with it.
    run(&p, &mut host, "RD_RESTORE 2");
    assert!(civil_engine::parcel::sites(&p.dir).is_empty(), "the site is deleted again");
    assert!(draw::tagged_handles(&mut host, &PARCEL_LAYERS, &tag).is_empty(), "and erased");
    discard(&p);
}

/// The same for a traverse: a drawn one follows its adjustment back and
/// forth, and goes when a restore takes its file.
#[test]
fn restore_redraws_the_traverses() {
    let p = project("hunt5-restore-traverses");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_TRAVERSE T1 COURSES=A,0,100;B,270-00-00,100;C,270-00-00,100;D,270-00-00,100.5;A CONTROL=A:1000,1000 BSAZ=180");
    run(&p, &mut host, "RD_TRAVDRAW T1");
    let tag = Tag::bare("TRAV", "T1");
    let shape = |host: &mut TestHost| -> Vec<(i64, i64)> {
        use ocs_plugin_api::host::HostApi as _;
        let handles = draw::tagged_handles(host, &[super::survey::LAYER_SURV_TRAV], &tag);
        host.document()
            .entities()
            .filter(|e| handles.contains(&e.common().handle))
            .filter_map(|e| match e {
                EntityType::LwPolyline(pl) => Some(pl.vertices.iter().map(|v| ((v.location.x * 1e4).round() as i64, (v.location.y * 1e4).round() as i64)).collect::<Vec<_>>()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let raw = shape(&mut host);
    assert!(!raw.is_empty());
    run(&p, &mut host, "RD_TRAVADJUST T1 METHOD=COMPASS");
    run(&p, &mut host, "RD_TRAVDRAW T1");
    let adjusted = shape(&mut host);
    assert_ne!(adjusted, raw, "the adjustment moved the drawn stations");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(shape(&mut host), raw, "the unadjusted traverse is drawn again");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(shape(&mut host), adjusted);

    // Back to before the traverse was made (the oldest save): its file
    // goes, and so does its drawing.
    let n = civil_engine::history::saves(&p.core()).len();
    run(&p, &mut host, &format!("RD_RESTORE {n}"));
    assert!(civil_engine::survey::all(&p.dir).is_empty(), "the traverse is gone from the project");
    assert!(shape(&mut host).is_empty(), "and from the drawing");
    discard(&p);
}

/// **Every typed coordinate is x,y, easting first** (user, 2026-12-02: "x,y
/// everywhere"). After `AT=`, the point lists of `TO=`, `ABOUT=`,
/// `PICK=NEAR:`, a leg's coordinate base, `POLY=` and a traverse's
/// `CONTROL=` still read northing,easting; each is asymmetric here, so the
/// old order would land somewhere else.
#[test]
fn every_typed_coordinate_is_x_then_y() {
    let p = project("hunt5-typed-xy");
    let mut host = TestHost::new();
    let at = |p: &Project, n: u32| {
        let q = p.points().unwrap().get(n).cloned().unwrap_or_else(|| panic!("no point {n}"));
        ((q.northing * 1e6).round() / 1e6, (q.easting * 1e6).round() / 1e6)
    };
    // Point 50 at x 100, y 200.
    run(&p, &mut host, "RD_POINTADD AT=100,200 N=50 Z=100");
    assert_eq!(at(&p, 50), (200.0, 100.0));

    // TO=: 10 m east of it.
    run(&p, &mut host, "RD_POINTSLOPE 50 TO=110,200 SLOPE=10 N=60");
    assert_eq!(at(&p, 60), (200.0, 110.0), "TO= is x,y");
    assert_eq!(p.points().unwrap().get(60).unwrap().elevation, Some(101.0));
    assert_eq!(refused(&p, &mut host, "RD_POINTSLOPE 50 TO=110,x SLOPE=10"), "Civil-OCS: TO=110,x: bad point (give it as x,y)");

    // ABOUT=: point 60 turned a quarter (counter-clockwise) about x 110,
    // y 205 goes from 5 m south of it to 5 m east of it.
    run(&p, &mut host, "RD_POINTMOVE 60 ROTATE=90 ABOUT=110,205");
    assert_eq!(at(&p, 60), (205.0, 115.0), "ABOUT= is x,y");
    assert_eq!(refused(&p, &mut host, "RD_POINTMOVE 60 ROTATE=90 ABOUT=110"), "Civil-OCS: ABOUT=110: bad point (give it as x,y)");

    // A leg's coordinate base and PICK=NEAR: circles of 6 m about x 100,
    // y 200 and x 110, y 200 meet at x 105, y 200 ± 3.3166; NEAR keeps the
    // one below.
    run(&p, &mut host, "RD_POINTINT DISTDIST=100,200:6,110,200:6 PICK=NEAR:105,190 N=70");
    let (n, e) = at(&p, 70);
    assert!((n - (200.0 - 11.0_f64.sqrt())).abs() < 1e-5 && e == 105.0, "N {n} E {e}");
    assert!(refused(&p, &mut host, "RD_POINTINT DISTDIST=100,200:6,110,200:6 PICK=NEAR:105").contains("give NEAR:<x>,<y>"));

    // POLY=: the same reader, one refusal.
    assert_eq!(refused(&p, &mut host, "RD_SURFDELPOLY FG POLY=1,2;3;4,5"), "Civil-OCS: POLY=3: bad point (give it as x,y)");

    // CONTROL=: the station's x, then its y, then its elevation.
    run(&p, &mut host, "RD_TRAVERSE T1 COURSES=A,0,100;B,270-00-00,100;A CONTROL=A:1000,2000,50 BSAZ=180 CLOSE=-");
    let t = civil_engine::survey::find(&p.dir, "T1").unwrap();
    let a = t.control("A").unwrap();
    assert_eq!((a.e, a.n, a.z), (1000.0, 2000.0, Some(50.0)), "CONTROL= is name:x,y[,z]");
    // Its refusals say x,y too (answer 1: CONTROL= stays x,y).
    let e = refused(&p, &mut host, "RD_TRAVERSE T2 COURSES=A,0,100;B,270-00-00,100;A CONTROL=A:1000 BSAZ=180 CLOSE=-");
    assert_eq!(e, "Civil-OCS: CONTROL=A:1000: write name:x,y[,z] (easting first)");
    let e = refused(&p, &mut host, "RD_TRAVERSE T2 COURSES=A,0,100;B,270-00-00,100;A CONTROL=A BSAZ=180 CLOSE=-");
    assert!(e.contains("name:x,y[,z] (easting first)"), "{e}");
    discard(&p);
}

/// The top-left-most text of the table drawn under `tag`: where it is.
fn table_corner(host: &mut TestHost, tag: &Tag) -> Option<(i64, i64)> {
    use ocs_plugin_api::host::HostApi as _;
    let handles = draw::tagged_handles(host, &[pdraw::LAYER_PROP], tag);
    let mut at: Vec<(i64, i64)> = host
        .document()
        .entities()
        .filter(|e| handles.contains(&e.common().handle))
        .filter_map(|e| match e {
            EntityType::Line(l) => Some(((l.start.x * 1e3).round() as i64, (l.start.y * 1e3).round() as i64)),
            _ => None,
        })
        .collect();
    at.sort_by_key(|(x, y)| (*x, -*y));
    at.first().copied()
}

/// A parcel table's place is in the project (answer 4): the site keeps it,
/// a Restore puts the table back where it was (moved back, or drawn again
/// after it was erased), an edit redraws a drawn table in place with the
/// new rows, and a table drawn again with no `AT=` stays where it is kept.
#[test]
fn a_parcel_table_keeps_its_place_in_the_project() {
    use ocs_plugin_api::host::HostApi as _;
    let p = project("hunt5-table-place");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 SITE=RW");
    run(&p, &mut host, "RD_PARCELTABLE AREA SITE=RW AT=500,700");
    let tag = pdraw::table_tag("RW", "AREA");
    let site = || civil_engine::parcel::find_site(&p.dir, "RW").unwrap();
    assert_eq!(site().tables.area, Some([500.0, 700.0]), "the place is in site.json");
    assert_eq!(site().tables.line, None);
    let first = table_corner(&mut host, &tag).expect("the table is drawn");
    let rows = texts(&mut host, &[pdraw::LAYER_PROP], &tag);

    // An edit redraws the drawn table where it is, with the new name.
    run(&p, &mut host, "RD_PARCELEDIT RW RENAME PARCEL=ROW_1 NAME=Strip");
    assert_eq!(table_corner(&mut host, &tag), Some(first));
    let renamed = texts(&mut host, &[pdraw::LAYER_PROP], &tag);
    assert!(renamed != rows && renamed.iter().any(|t| t == "Strip"), "{renamed:?}");

    // Moved, then the move taken back: the table is where it was.
    run(&p, &mut host, "RD_PARCELTABLE AREA SITE=RW AT=900,100");
    assert_eq!(site().tables.area, Some([900.0, 100.0]));
    assert_ne!(table_corner(&mut host, &tag), Some(first));
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(site().tables.area, Some([500.0, 700.0]));
    assert_eq!(table_corner(&mut host, &tag), Some(first), "Restore put the table back");

    // Drawn again with no AT=, it stays where the site keeps it.
    run(&p, &mut host, "RD_PARCELTABLE AREA SITE=RW");
    assert_eq!(table_corner(&mut host, &tag), Some(first));

    // Erased by hand: an edit leaves it erased, a Restore draws it again.
    for h in draw::tagged_handles(&mut host, &[pdraw::LAYER_PROP], &tag) {
        host.remove_entity(h);
    }
    run(&p, &mut host, "RD_PARCELEDIT RW RENAME PARCEL=Strip NAME=Band");
    assert_eq!(table_corner(&mut host, &tag), None, "an erased table is not drawn by an edit");
    run(&p, &mut host, "RD_RESTORE LAST");
    assert_eq!(table_corner(&mut host, &tag), Some(first), "Restore draws it where it was");
    assert!(texts(&mut host, &[pdraw::LAYER_PROP], &tag).iter().any(|t| t == "Strip"));
    discard(&p);
}

/// RD_RESTORE LIST shows each save's time in local time, as the editor's
/// Restore list does (answer 2), not the stored UTC.
#[test]
fn the_restore_list_shows_local_time() {
    let p = project("hunt5-restore-local-time");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 SITE=RW");
    let save = civil_engine::history::saves(&p.core()).into_iter().next().expect("a save");
    host.infos.clear();
    run(&p, &mut host, "RD_RESTORE LIST");
    let line = host.infos.iter().find(|l| l.starts_with("  1. ")).expect("the newest save is listed");
    assert!(line.starts_with(&format!("  1. {}  ", civil_engine::format::local_time(&save.time))), "{line}");
    assert!(!line.contains(&save.time), "{line}");
    discard(&p);
}
