// SPDX-License-Identifier: GPL-3.0-or-later
//! Workflow hunt 3 (2026-12-02): the Survey & Ground, Site & Utilities and
//! Quantities & Sheets tabs driven in a real host on copies of real
//! projects. One regression test per bug it found.

use super::dialogs_hunt::{discard, dispatch, project};
use super::profiles_hunt::{with_config, TestHost};
use crate::project::Project;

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

/// What `line` printed.
fn said(p: &Project, host: &mut TestHost, line: &str) -> String {
    host.infos.clear();
    run(p, host, line);
    host.infos.join("\n")
}

/// On Campbell: Delete Point Group took a group a surface was built from.
/// The surface then read `OUT OF DATE` and every rebuild failed with `No
/// point group named 'Grid'`, and nothing had said so. The delete is
/// refused and names the surfaces and the way out; once the surface no
/// longer uses the group it goes through.
#[test]
fn a_point_group_a_surface_is_built_from_is_not_deleted_under_it() {
    let p = project("hunt3-group-delete");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTADD AT=0,0;40,0;0,40;40,40 Z=5 GROUP=Grid_A");
    run(&p, &mut host, "RD_POINTADD AT=100,0;140,0;100,40 Z=6 GROUP=Other");
    run(&p, &mut host, "RD_SURFCREATE Lot GROUP=Grid_A");

    let e = refused(&p, &mut host, "RD_POINTGROUP Grid_A DEL");
    assert!(e.contains("Point group 'Grid A' is used by surface 'Lot' (built from it)"), "{e}");
    assert!(e.contains("REMOVE=Grid_A") && e.contains("take the group out of that surface first") && e.contains("or delete it."), "{e}");
    assert!(p.points().unwrap().group("Grid A").is_some(), "the group is still there");
    run(&p, &mut host, "RD_SURFREBUILD Lot");

    // A group no surface uses goes as before, and so does this one once
    // the surface is built from another.
    run(&p, &mut host, "RD_SURFADDGROUP Lot GROUP=Other");
    run(&p, &mut host, "RD_SURFADDGROUP Lot REMOVE=Grid_A");
    run(&p, &mut host, "RD_POINTGROUP Grid_A DEL");
    assert!(p.points().unwrap().group("Grid A").is_none());
    run(&p, &mut host, "RD_SURFREBUILD Lot");
    discard(&p);
}

/// On Campbell: Delete Surface took the surface a pipe network read its
/// rims from, and Compute Pipe Network then refused with `No surface 'Pad'
/// in the project`. The delete is refused and names the network, as it
/// names a corridor or a grading; a network on another surface does not
/// block it.
#[test]
fn a_surface_a_pipe_network_reads_is_not_deleted_under_it() {
    let p = project("hunt3-surface-network");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTADD AT=500,500;600,500;500,600;600,600 Z=50 GROUP=Yard");
    run(&p, &mut host, "RD_SURFCREATE Yard GROUP=Yard");
    run(&p, &mut host, "RD_PIPENET Storm_1 SURF=Yard AT=520,520;560,560;590,590");

    let e = refused(&p, &mut host, "RD_SURFDELETE Yard");
    assert!(e.contains("Surface 'Yard' is used by pipe network 'Storm 1' (its rims and cover are read from it)"), "{e}");
    assert!(p.surface("Yard").is_ok());
    // The batch form reads the same blockers.
    let e = refused(&p, &mut host, "RD_SURFDELETE NAMES=Yard");
    assert!(e.contains("pipe network 'Storm 1'"), "{e}");

    run(&p, &mut host, "RD_PIPENET Storm_1 DELETE");
    run(&p, &mut host, "RD_SURFDELETE Yard");
    assert!(p.surface("Yard").is_err());
    discard(&p);
}

/// `RD_SURFELEV EG AT=<northing>,<easting>` (the order the help gave, and
/// the order Set Point Elevation beside it takes) read `point is outside
/// the surface` and no more: `AT=` is x,y here. The line says where it
/// looked, and that the two numbers the other way round are on the surface.
#[test]
fn elevation_inquiry_says_where_it_looked_and_which_order_is_on_the_surface() {
    let p = project("hunt3-surfelev");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTADD AT=1000,5000;1100,5000;1000,5100;1100,5100 Z=7 GROUP=Far");
    run(&p, &mut host, "RD_SURFCREATE Far GROUP=Far");
    // x,y: on the surface.
    let on = said(&p, &mut host, "RD_SURFELEV Far AT=1050,5050");
    assert!(on.contains("Far: elevation 7.000 at N 5050.000 E 1050.000"), "{on}");
    // Northing first: off it, and the other order is named.
    let off = said(&p, &mut host, "RD_SURFELEV Far AT=5050,1050");
    assert!(off.contains("Far: N 1050.000 E 5050.000 is outside the surface."), "{off}");
    assert!(off.contains("AT= takes x,y (easting first): AT=1050,5050 is on it."), "{off}");
    // Off it either way: no hint.
    let off = said(&p, &mut host, "RD_SURFELEV Far AT=1,2");
    assert!(off.contains("Far: N 2.000 E 1.000 is outside the surface.") && !off.contains("easting first"), "{off}");
    discard(&p);
}

/// A site whose last parcel was deleted listed as `0 parcel(s), -0.00 m²
/// (-0.0000 ha)`: the sum of no areas is minus zero. And the list counts in
/// words.
#[test]
fn an_empty_site_lists_no_negative_area() {
    use ocs_plugin_api::host::codec::entities::{EntityType, LwPolyline, LwVertex};
    use ocs_plugin_api::host::codec::types::Vector2;
    use ocs_plugin_api::host::HostApi;
    let p = project("hunt3-parcel-list");
    let mut host = TestHost::new();
    let mut lw = LwPolyline::new();
    for q in [[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(q[0], q[1]), 0.0));
    }
    lw.is_closed = true;
    let h = format!("{:X}", u64::from(host.add_entity(EntityType::LwPolyline(lw))));
    run(&p, &mut host, &format!("RD_PARCEL POLY={h} SITE=S1"));
    let list = said(&p, &mut host, "RD_PARCELLIST");
    assert!(list.contains("site S1: 1 parcel, 900.00 m² (0.0900 ha)") && list.contains("1 site listed."), "{list}");

    // The slide line's refusal named `FRONT=ROW`, an option the command
    // does not have. It says what a frontage is and the two ways to get one.
    let e = refused(&p, &mut host, "RD_PARCELSUB SLIDE PARCEL=1 SITE=S1 AREA=200 BEARING=90");
    assert!(!e.contains("FRONT=") && e.contains("none of its boundary runs along a right of way of its site"), "{e}");
    assert!(e.contains("ALIGN=<alignment>"), "{e}");

    run(&p, &mut host, "RD_PARCELDELETE PARCEL=1 SITE=S1");
    let list = said(&p, &mut host, "RD_PARCELLIST");
    assert!(list.contains("site S1: 0 parcels, 0.00 m² (0.0000 ha)"), "{list}");
    assert!(!list.contains("-0.0"), "{list}");
    discard(&p);
}

/// Every report's result line read `(1 rows)` for one row.
#[test]
fn a_report_of_one_row_says_one_row() {
    let p = project("hunt3-report-rows");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_SURFVOLTIN V1 BASE=EG COMP=FG");
    let one = said(&p, &mut host, "RD_RPTSURFVOLUMES OUT=csv");
    assert!(one.contains("Surface Volumes (1 row):"), "{one}");
    run(&p, &mut host, "RD_SURFVOLGRID V2 BASE=EG COMP=FG GRID=60");
    let two = said(&p, &mut host, "RD_RPTSURFVOLUMES OUT=csv");
    assert!(two.contains("Surface Volumes (2 rows):"), "{two}");
    // The grid volume surface's row is its cells' volume, the same as the
    // exact one beside it here (two flat surfaces 2 m apart).
    let csv = std::fs::read_to_string(p.dir.join("reports").join(format!("{}_SurfaceVolumes.csv", p.name))).unwrap();
    let rows: Vec<Vec<&str>> = csv.lines().skip(1).take(2).map(|l| l.split(',').collect()).collect();
    assert_eq!((rows[0][0], rows[1][0]), ("V1", "V2"), "{csv}");
    assert_eq!(rows[0][3..], rows[1][3..], "cut, fill, net and area agree: {csv}");
    discard(&p);
}

/// Profile View (to draw a pipe network in) typed `AT=525000,5584000`, as
/// the section views, the volume table and the mass haul view take it, was
/// refused with the two words `bad point`: it took only the pick's `x:y`.
/// Both spellings place it, and a bad value is named with the form.
#[test]
fn a_view_corner_is_typed_x_comma_y_everywhere() {
    let p = project("hunt3-at");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_PROFILEVIEW Main_Road AT=900,500 NAME=V1");
    run(&p, &mut host, "RD_PROFILEVIEW Main_Road AT=1900:700 NAME=V2");
    let views = p.profile_views();
    let origin = |n: &str| views.iter().find(|v| v.name == n).map(|v| v.origin);
    assert_eq!((origin("V1"), origin("V2")), (Some([900.0, 500.0]), Some([1900.0, 700.0])));
    let e = refused(&p, &mut host, "RD_PROFILEVIEW Main_Road AT=north NAME=V3");
    assert!(e.contains("AT=north: bad point (give it as x,y)"), "{e}");
    let e = refused(&p, &mut host, "RD_PROFILEVIEW Main_Road AT=5,inf NAME=V3");
    assert!(e.contains("AT=5,inf: bad point"), "{e}");
    discard(&p);
}

/// The messages of these tabs read `1 point(s)`, `0 structure(s) flooding`,
/// `1 traverse(s)`, `deleted point(s) 5002`. A run of them across the
/// Survey & Ground and Site & Utilities commands counts in words.
#[test]
fn the_survey_and_site_messages_count_in_words() {
    let p = project("hunt3-words");
    let mut host = TestHost::new();
    let mut all = String::new();
    let mut say = |host: &mut TestHost, line: &str| {
        let text = said(&p, host, line);
        all.push_str(&format!(">> {line}\n{text}\n"));
        text
    };
    let one = say(&mut host, "RD_POINTADD AT=500,500 Z=50 GROUP=Yard");
    assert!(one.contains("added point 4 to group 'Yard'"), "{one}");
    let many = say(&mut host, "RD_POINTADD AT=600,500;500,600;600,600 Z=50 GROUP=Yard");
    assert!(many.contains("added points 5-7"), "{many}");
    let list = say(&mut host, "RD_POINTLIST LIST");
    assert!(list.contains("7 points in"), "{list}");
    let group = say(&mut host, "RD_POINTGROUP One NUMBERS=4");
    assert!(group.contains("point group 'One': 1 point."), "{group}");
    let locked = say(&mut host, "RD_POINTLOCK ON POINTS=4");
    assert!(locked.contains("locked 1 point (4); 1 point is locked in the project."), "{locked}");
    say(&mut host, "RD_POINTLOCK OFF POINTS=4");
    say(&mut host, "RD_DESCKEY EP* MARKER=CIRCLE");
    say(&mut host, "RD_FIGURES GROUP=*");
    let table = say(&mut host, "RD_POINTTABLE GROUP=One AT=900,900");
    assert!(table.contains("point table with 1 row"), "{table}");
    say(&mut host, "RD_POINTEXPORT GROUP=One");
    let gone = say(&mut host, "RD_POINTDEL 3");
    assert!(gone.contains("deleted point 3 (6 left). It is kept in"), "{gone}");
    say(&mut host, "RD_SURFCREATE Yard GROUP=Yard");
    let stats = say(&mut host, "RD_SURFSTATS Yard");
    assert!(stats.contains("statistics of 1 surface in"), "{stats}");
    say(&mut host, "RD_PIPENET Storm_1 SURF=Yard AT=520,520;560,560;590,590");
    let run_line = say(&mut host, "RD_PIPERUN Storm_1");
    assert!(run_line.contains("0 structures flooding; 0 violations"), "{run_line}");
    let drawn = say(&mut host, "RD_PIPEDRAW *");
    assert!(drawn.contains("pipe network Storm 1 drawn") && drawn.contains("0 profile views, 0 section view groups redrawn"), "{drawn}");
    let trav = say(&mut host, "RD_TRAVERSE T1 COURSES=A,0,100;B,270-00-00,100;C,270-00-00,100;D,270-00-00,100;A CONTROL=A:1000,1000 BSAZ=180");
    assert!(trav.contains("traverse made: T1: 4 setups, 4 observations (0 sideshots), 1 control; not adjusted ("), "{trav}");
    let travs = say(&mut host, "RD_TRAVLIST");
    assert!(travs.contains("1 traverse in project"), "{travs}");
    say(&mut host, "RD_IDF EXAMPLE");
    let idf = say(&mut host, "RD_IDF LIST");
    assert!(idf.contains("6 IDF curves"), "{idf}");
    let parcels = say(&mut host, "RD_PARCEL ROW ALIGN=Main_Road LEFT=10 RIGHT=10 SITE=RW");
    assert!(parcels.contains("1 new parcel, 1 in all."), "{parcels}");
    assert!(!all.contains("(s)"), "{all}");
    discard(&p);
}

/// On Campbell: with a TIN volume surface over the road (Existing to
/// Finished Ground, depths of about a metre), Section Views cut it like a
/// ground surface. Each view then spanned from elevation 0 to the road: 640
/// entities became 19 537 and the views stood 1.7 km tall. A volume
/// surface's elevations are depths; the views leave it out and say how
/// many surfaces they cut.
#[test]
fn section_views_do_not_cut_a_volume_surface_as_ground() {
    let p = project("hunt3-volume-sections");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_SAMPLELINES Main_Road NAME=SL INC=100 LEFT=10 RIGHT=10");
    let before_line = said(&p, &mut host, "RD_SECTIONVIEWS Main_Road GROUP=SL AT=5000,5000");
    let count = |host: &TestHost| host.doc.entities().filter(|e| e.common().layer.starts_with("C-SECT")).count();
    let before = count(&host);
    assert!(before > 0 && before_line.contains("with 2 surfaces"), "{before} {before_line}");

    run(&p, &mut host, "RD_SURFVOLTIN Depth BASE=EG COMP=FG");
    run(&p, &mut host, "RD_SURFVOLGRID Depth_Grid BASE=EG COMP=FG GRID=60");
    let after_line = said(&p, &mut host, "RD_SECTIONVIEWS Main_Road GROUP=SL");
    assert!(after_line.contains("with 2 surfaces"), "{after_line}");
    assert_eq!(count(&host), before, "the volume surfaces add no line and no grid to the views");
    // A quick profile of every surface leaves them out the same way; one
    // named in SURF= is still drawn.
    let names = |list: Vec<civil_engine::surface::SurfaceData>| list.into_iter().map(|s| s.name).collect::<Vec<_>>();
    assert_eq!(names(super::quick_profile::chosen_surfaces(&p, None).unwrap()), ["EG", "FG"]);
    assert_eq!(names(super::quick_profile::chosen_surfaces(&p, Some(&["Depth".to_owned()])).unwrap()), ["Depth"]);
    discard(&p);
}

/// A typed `AT=` is x,y (easting first) in every command (user,
/// 2026-12-02, hunt 3's open decision 3): Set Point Elevation, Add Line,
/// Water Drop, Catchment and Point Table read `<northing>,<easting>`
/// beside Elevation Inquiry, which read x,y, so a line typed for one was
/// off the surface in the other. On a surface far from the diagonal
/// (x 1000 to 1100, y 5000 to 5100) each of them finds the surface with
/// x,y and misses it with the two numbers the other way round.
#[test]
fn a_typed_at_is_x_y_in_every_command() {
    use ocs_plugin_api::host::EntityType;
    let p = project("hunt3-at-xy");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_POINTADD AT=1000,5000;1100,5000;1000,5100;1100,5100;1050,5060 Z=7 GROUP=Far");
    run(&p, &mut host, "RD_SURFCREATE Far GROUP=Far");
    // Where x,y is: the inquiry that always read it.
    let on = said(&p, &mut host, "RD_SURFELEV Far AT=1050,5060");
    assert!(on.contains("at N 5060.000 E 1050.000"), "{on}");

    // Set Point Elevation: the point at x 1050, y 5060.
    run(&p, &mut host, "RD_SURFPTELEV Far AT=1050,5060 Z=9");
    let e = refused(&p, &mut host, "RD_SURFPTELEV Far AT=5060,1050 Z=9");
    assert!(e.contains("no surface point within 1 m of N 1050.000 E 5060.000"), "{e}");
    // The pick's x:y reads the same point.
    run(&p, &mut host, "RD_SURFPTELEV Far AT=1050:5060 Z=8");
    // Add Point took only the pick's x:y and answered a typed x,y with
    // `bad point`.
    run(&p, &mut host, "RD_SURFADDPT Far AT=1020,5010 Z=7.5");
    let added = said(&p, &mut host, "RD_SURFELEV Far AT=1020,5010");
    assert!(added.contains("elevation 7.500 at N 5010.000 E 1020.000"), "{added}");

    // Add Line: both ends x,y.
    run(&p, &mut host, "RD_SURFADDLINE Far AT=1000,5000;1100,5100");
    let e = refused(&p, &mut host, "RD_SURFADDLINE Far AT=5000,1000;5100,1100");
    assert!(e.contains("N 1000.000 E 5000.000"), "{e}");

    // Water Drop and Catchment: the start is on the surface with x,y.
    let drop = said(&p, &mut host, "RD_WATERDROP Far MARK=off AT=1050,5060");
    assert!(drop.contains("water drop 1 at N 5060.000 E 1050.000"), "{drop}");
    let e = refused(&p, &mut host, "RD_WATERDROP Far AT=5060,1050");
    assert!(e.contains("No start was on surface 'Far'") && e.contains("N 1050.000 E 5060.000"), "{e}");
    let catch = said(&p, &mut host, "RD_CATCHMENT Far AT=1050,5060");
    assert!(catch.contains("catchment from N 5060.000 E 1050.000 on 'Far'"), "{catch}");

    // Point Table: its upper-left corner lands at that x and y.
    run(&p, &mut host, "RD_POINTTABLE GROUP=Far AT=1200,5300");
    let corner = host
        .on_layer(crate::ptable::LAYER_POINT_TABLE)
        .into_iter()
        .filter_map(|e| match e {
            EntityType::Line(l) => Some((l.start.x.min(l.end.x), l.start.y.max(l.end.y))),
            _ => None,
        })
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    assert!((corner.0 - 1200.0).abs() < 1e-6 && (corner.1 - 5300.0).abs() < 1e-6, "{corner:?}");

    // A bad point is refused the same way by all of them.
    for line in ["RD_SURFPTELEV Far AT=abc Z=1", "RD_SURFADDLINE Far AT=1,2;x", "RD_WATERDROP Far AT=1", "RD_CATCHMENT Far AT=1,", "RD_POINTTABLE GROUP=Far AT=1,2,3"] {
        let e = refused(&p, &mut host, line);
        assert!(e.contains("bad point (give it as x,y)"), "{line}: {e}");
    }
    discard(&p);
}
