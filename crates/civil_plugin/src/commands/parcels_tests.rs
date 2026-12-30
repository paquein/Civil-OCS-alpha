// SPDX-License-Identifier: GPL-3.0-or-later
//! The parcel commands on a synthetic project (alignment "Main Road", 200 m)
//! through the fake host: create from polylines, a right of way, a slide-line
//! layout, the edits, labels, tables, reports, list and delete. No window
//! opens.

use super::*;
use super::super::profiles_hunt::{hunt_project, with_config, TestHost};
use ocs_plugin_api::host::codec::entities::{Circle, LwPolyline, LwVertex};
use ocs_plugin_api::host::codec::types::{Vector2, Vector3};

fn run(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) {
    with_config(p, || f(host, args));
    assert!(host.errors.is_empty(), "{args}: {:?}", host.errors);
}

fn refused(p: &Project, host: &mut TestHost, f: fn(&mut dyn HostApi, &str), args: &str) -> String {
    let n = host.errors.len();
    with_config(p, || f(host, args));
    assert!(host.errors.len() > n, "{args}: not refused ({:?})", host.infos.last());
    host.errors.pop().unwrap()
}

/// A closed polyline through `pts` (bulge on the first edge).
fn poly(host: &mut TestHost, pts: &[[f64; 2]], bulge0: f64) -> String {
    let mut lw = LwPolyline::new();
    for (i, q) in pts.iter().enumerate() {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(q[0], q[1]), if i == 0 { bulge0 } else { 0.0 }));
    }
    lw.is_closed = true;
    format!("{:X}", u64::from(host.add_entity(EntityType::LwPolyline(lw))))
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn site(p: &Project) -> Site {
    parcel::find_site(&p.dir, "").unwrap()
}

fn areas(s: &Site) -> Vec<(u32, f64)> {
    let mut v: Vec<(u32, f64)> = s.shapes().iter().map(|x| (x.parcel.number, x.area)).collect();
    v.sort_by_key(|x| x.0);
    v
}

#[test]
fn entities_give_their_segments() {
    let mut lw = LwPolyline::new();
    for (q, b) in [([0.0, 0.0], 0.0), ([10.0, 0.0], 1.0), ([10.0, 10.0], 0.0), ([0.0, 10.0], 0.0)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(q[0], q[1]), b));
    }
    lw.is_closed = true;
    let (segs, closed) = entity_segments(&EntityType::LwPolyline(lw)).unwrap();
    assert!(closed);
    assert_eq!(segs.len(), 4);
    // A half circle of radius 5 bulging east out of the 10 m square.
    let a = geom::ring_area(&segs);
    assert!((a - (100.0 + std::f64::consts::PI * 12.5)).abs() < 1e-6, "{a}");
    let mut c = Circle::default();
    c.center = Vector3::new(5.0, 5.0, 0.0);
    c.radius = 2.0;
    let (segs, closed) = entity_segments(&EntityType::Circle(c)).unwrap();
    assert!(closed);
    assert!((geom::ring_area(&segs) - std::f64::consts::PI * 4.0).abs() < 1e-6);
    assert!(entity_segments(&EntityType::Text(Default::default())).is_none());
}

#[test]
fn parcels_from_polylines_edit_label_table_report_and_delete() {
    let p = hunt_project("parcel-cmds", 200.0, false, 100.0);
    let mut host = TestHost::new();
    // Bare: the dialog (parcel_dialogs_tests.rs), no error.
    run(&p, &mut host, parcel_cmd, "");
    assert_eq!(host.interactive, 1);
    let a = poly(&mut host, &rect(0.0, 0.0, 20.0, 30.0), 0.0);
    let b = poly(&mut host, &rect(20.0, 0.0, 40.0, 30.0), 0.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={a},{b} SITE=Las_Flores USE=Residential"));
    let s = site(&p);
    assert_eq!(s.name, "Las Flores");
    assert_eq!(areas(&s), vec![(1, 600.0), (2, 600.0)]);
    // The shared edge is stored once.
    assert_eq!(s.segments.len(), 7);
    assert!(s.parcels.iter().all(|q| q.use_ == "Residential"));
    assert_eq!(host.undo.last().map(String::as_str), Some("Create Parcels"));
    assert_eq!(host.on_layer(pdraw::LAYER_PROP_LINE).len(), 7);
    assert!(!host.on_layer(pdraw::LAYER_PROP_LABL).is_empty());

    // Edits: rename, use, move the shared corner, merge.
    run(&p, &mut host, parcel_edit, "RENAME PARCEL=1 NAME=Corner_Lot");
    assert_eq!(site(&p).parcels[0].display_name(), "Corner Lot");
    run(&p, &mut host, parcel_edit, "MOVE FROM=20,30 TO=25,30");
    let v = areas(&site(&p));
    assert!((v[0].1 - 675.0).abs() < 1e-6 && (v[1].1 - 525.0).abs() < 1e-6, "{v:?}");
    let e = refused(&p, &mut host, parcel_edit, "MERGE PARCEL=1");
    assert!(e.contains("two parcels"), "{e}");

    // Labels and tables.
    run(&p, &mut host, parcel_label, "STYLE=AZIMUTH");
    assert_eq!(site(&p).labels.style, SegStyle::Azimuth);
    run(&p, &mut host, parcel_table, "LINE AT=100,0");
    assert_eq!(site(&p).labels.style, SegStyle::Tag);
    assert!(!host.on_layer(pdraw::LAYER_PROP).is_empty());
    let n = host.on_layer(pdraw::LAYER_PROP).len();
    run(&p, &mut host, parcel_table, "LINE AT=100,0");
    assert_eq!(host.on_layer(pdraw::LAYER_PROP).len(), n, "a table is replaced, not added again");
    assert!(refused(&p, &mut host, parcel_table, "AT=100,0").contains("AREA, LINE or CURVE"));
    // Bare (the button) it asks which table in a dialog (`forms.rs`).
    let before = host.interactive;
    with_config(&p, || parcel_table(&mut host, ""));
    assert_eq!(host.interactive, before + 1);

    // Reports: all three, legal in Spanish too.
    run(&p, &mut host, parcel_report, "*");
    run(&p, &mut host, parcel_report, "LEGAL LANG=es PARCEL=2");
    let dir = p.dir.join("reports");
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    for want in ["ParcelAreas", "MapCheck", "Legal_en", "Legal_es_2"] {
        assert!(names.iter().any(|n| n.contains(want)), "{want}: {names:?}");
    }
    let txt = names.iter().find(|n| n.contains("Legal_es_2") && n.ends_with(".txt")).expect("a .txt");
    let t = std::fs::read_to_string(dir.join(txt)).unwrap();
    assert!(t.contains("m²") || t.contains("metros"), "{t}");
    // Hunt: the ha heading read "Area (ha) (ha)"; the map check CSV ran
    // every parcel's courses together with no parcel column.
    let csv = |key: &str| std::fs::read_to_string(dir.join(names.iter().find(|n| n.contains(key) && n.ends_with(".csv")).unwrap())).unwrap();
    let areas_csv = csv("ParcelAreas");
    assert!(areas_csv.starts_with("Parcel,Name,Use,Area (m²),Area (ha),"), "{areas_csv}");
    let check = csv("MapCheck");
    assert!(check.starts_with("Parcel,Course,"), "{check}");
    let parcels: std::collections::BTreeSet<&str> = check.lines().skip(1).take_while(|l| !l.is_empty()).map(|l| l.split(',').next().unwrap()).collect();
    assert!(parcels.len() >= 2, "{check}");

    // Merge, list, delete.
    run(&p, &mut host, parcel_edit, "MERGE PARCEL=1,2");
    assert_eq!(areas(&site(&p)), vec![(1, 1200.0)]);
    run(&p, &mut host, parcel_list, "");
    assert!(host.infos.iter().any(|l| l.contains("site Las Flores: 1 parcel")), "{:?}", host.infos);
    run(&p, &mut host, parcel_delete, "PARCEL=1");
    assert!(site(&p).parcels.is_empty());
    run(&p, &mut host, parcel_delete, "SITE=Las_Flores ALL");
    assert!(parcel::sites(&p.dir).is_empty());
    assert!(host.on_layer(pdraw::LAYER_PROP_LINE).is_empty() && host.on_layer(pdraw::LAYER_PROP).is_empty());
}

#[test]
fn right_of_way_then_slide_line_lots() {
    let p = hunt_project("parcel-row", 200.0, false, 100.0);
    let mut host = TestHost::new();
    run(&p, &mut host, parcel_cmd, "ROW ALIGN=Main_Road WIDTH=20");
    let s = site(&p);
    assert_eq!(s.parcels.len(), 1);
    assert_eq!(s.parcels[0].kind, Kind::Row);
    assert!((areas(&s)[0].1 - 4000.0).abs() < 1e-3, "{:?}", areas(&s));
    // A 200 x 40 block along one side of the right of way.
    let (lo, hi) = s.extents().unwrap();
    let (w, h) = (hi[0] - lo[0], hi[1] - lo[1]);
    let block = if w > h { rect(lo[0], hi[1], hi[0], hi[1] + 40.0) } else { rect(hi[0], lo[1], hi[0] + 40.0, hi[1]) };
    let b = poly(&mut host, &block, 0.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={b}"));
    let s = site(&p);
    let lot = s.parcels.iter().find(|q| q.kind == Kind::Lot).unwrap().number;
    assert!((s.shape(lot).unwrap().area - 8000.0).abs() < 1e-3);
    // Lots of 1000 m² (25 m frontage), slide lines square to the frontage.
    run(&p, &mut host, parcel_sub, &format!("SLIDE PARCEL={lot} AREA=1000 AUTO"));
    let s = site(&p);
    let lots: Vec<(u32, f64)> = areas(&s).into_iter().filter(|(n, _)| s.parcel(*n).is_some_and(|q| q.kind == Kind::Lot)).collect();
    assert_eq!(lots.len(), 8, "{lots:?}");
    assert!(lots.iter().all(|(_, a)| (a - 1000.0).abs() < 0.05), "{lots:?}");
    assert!(lots.iter().any(|(n, _)| *n == lot), "the parcel keeps its number");
    // Refusals.
    assert!(refused(&p, &mut host, parcel_sub, &format!("SLIDE PARCEL={lot}")).contains("AREA="));
    let row = s.parcels.iter().find(|q| q.kind == Kind::Row).unwrap().number;
    assert!(refused(&p, &mut host, parcel_sub, &format!("SLIDE PARCEL={row} AREA=10")).contains("right of way"));
    assert!(refused(&p, &mut host, parcel_sub, &format!("SLIDE PARCEL={lot} AREA=10 BEARING=N10E ANGLE=80")).contains("not both"));
    assert!(refused(&p, &mut host, parcel_cmd, "ROW ALIGN=Main_Road").contains("LEFT="));
    assert!(refused(&p, &mut host, parcel_cmd, "POLY=ZZ").contains("bad handle"));
    assert!(refused(&p, &mut host, parcel_cmd, "BOGUS=1").contains("Unknown option"));
}

#[test]
fn slide_lines_that_cut_a_wrapped_lot_wrongly_are_refused() {
    // Hunt (Lewvan): a right of way stopping 20 m short of the block's far
    // edge leaves one U-shaped lot round it; the slide lines cut it into
    // other pieces than planned, lots merged and the printed areas were not
    // the parcels'. Now refused, with the site as it was.
    let p = hunt_project("parcel-wrap", 200.0, false, 100.0);
    let mut host = TestHost::new();
    let b = poly(&mut host, &rect(-60.0, 10.0, 60.0, 200.0), 0.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={b}"));
    run(&p, &mut host, parcel_cmd, "ROW ALIGN=Main_Road WIDTH=20 FROM=0 TO=180");
    let before = site(&p);
    let lot = site(&p).parcels.iter().find(|q| q.kind == Kind::Lot).unwrap().number;
    let e = refused(&p, &mut host, parcel_sub, &format!("SLIDE PARCEL={lot} AREA=1500 AUTO"));
    assert!(e.contains("other pieces than the planned lots"), "{e}");
    assert_eq!(areas(&before), areas(&site(&p)));
    assert_eq!(site(&p).parcels.len(), 2);
}

/// Night follow-up (2026-11-15): RD_PARCEL ROW over existing lots clips
/// them (Civil 3D): a lot it cuts in two becomes two parcels, the right
/// of way is only where the lots were, and the areas sum as before. A
/// right of way clear of every lot is refused.
#[test]
fn a_right_of_way_clips_the_lots_it_crosses() {
    let p = hunt_project("parcel-row-clip", 200.0, false, 100.0);
    let mut host = TestHost::new();
    let a = poly(&mut host, &rect(-60.0, 50.0, 60.0, 150.0), 0.0);
    let b = poly(&mut host, &rect(-60.0, 150.0, 60.0, 190.0), 0.0);
    run(&p, &mut host, parcel_cmd, &format!("POLY={a},{b}"));
    let total: f64 = areas(&site(&p)).iter().map(|x| x.1).sum();
    assert!((total - 16800.0).abs() < 1e-3, "{total}");
    run(&p, &mut host, parcel_cmd, "ROW ALIGN=Main_Road WIDTH=20");
    let msg = host.infos.last().unwrap();
    assert!(msg.contains("2800.00 m²") && msg.contains("clipping parcels 1, 2") && msg.contains("new parcels 4, 5"), "{msg}");
    let s = site(&p);
    let all = areas(&s);
    assert!((all.iter().map(|x| x.1).sum::<f64>() - total).abs() < 1e-3, "{all:?}");
    let row = s.parcels.iter().find(|q| q.kind == Kind::Row).unwrap().number;
    assert_eq!(row, 3);
    let want = [(1, 5000.0), (2, 2000.0), (3, 2800.0), (4, 5000.0), (5, 2000.0)];
    for ((n, a), (wn, wa)) in all.iter().zip(want) {
        assert!(*n == wn && (a - wa).abs() < 1e-3, "{all:?}");
    }
    let e = refused(&p, &mut host, parcel_cmd, "ROW ALIGN=Main_Road WIDTH=20 FROM=0 TO=40");
    assert!(e.contains("overlaps none"), "{e}");
    assert_eq!(areas(&site(&p)), all);
}
