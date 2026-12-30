// SPDX-License-Identifier: GPL-3.0-or-later
//! The Reports section at the command level: typed options, the files and
//! the drawn table, the RD_REPORTS dialog's pages and lines, and golden
//! rows of the reports only the plugin's project can build. Everything
//! runs on temporary projects through the fake host; no window opens.

use super::*;
use super::super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
use civil_engine::points::{CogoPoint, DescKey, PointGroup, PointStore};
use civil_engine::profile::Pvi;
use std::collections::HashMap;

fn meta() -> Meta {
    Meta::new("P", "2026-11-14")
}

fn read(p: &Project, file: &str) -> String {
    std::fs::read_to_string(p.dir.join("reports").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"))
}

fn run(p: &Project, host: &mut TestHost, line: &str) {
    let (verb, args) = line.split_once(' ').unwrap_or((line, ""));
    with_config(p, || {
        if verb == "RD_REPORTS" {
            super::reports(host, args)
        } else {
            super::rpt(host, verb, args)
        }
    });
}

#[test]
fn typed_options() {
    let a = rpt_args("Main Road FROM=0+010 TO=50 STEP=5 OUT=html TABLE=yes AT=1.5:-2 WITH=B_1").unwrap();
    assert_eq!(a.name, "Main Road");
    assert_eq!(a.range, Range { from: Some(10.0), to: Some(50.0), step: Some(5.0) });
    assert_eq!((a.out, a.table, a.at, a.with.as_deref()), (Some(Output::Html), true, Some([1.5, -2.0]), Some("B_1")));
    assert_eq!(rpt_args("EG RANGES=3 BREAKS=1,2.5").unwrap().breaks, Some(vec![1.0, 2.5]));
    assert_eq!(rpt_args("X AT=3,4").unwrap().at, Some([3.0, 4.0]));
    for (bad, why) in [
        ("X STEP=0", "STEP=0: above 0"),
        ("X FROM=50 TO=10", "is before FROM"),
        ("X OUT=pdf", "OUT=pdf"),
        ("X BREAKS=2,1", "BREAKS=2,1"),
        ("X RANGES=0", "RANGES=0"),
        ("X TABLE=maybe", "TABLE=maybe"),
        ("X COLOR=red", "Unknown option 'COLOR'"),
        ("#2A", "reports don't take a pick"),
    ] {
        let e = rpt_args(bad).unwrap_err();
        assert!(e.contains(why), "{bad}: {e}");
    }
}

/// Every report command is dispatched, is a Def, and every new Def is on
/// the dispatch list (the ribbon test checks the buttons).
#[test]
fn every_report_has_a_definition() {
    let src = include_str!("../lib.rs");
    for d in DEFS {
        assert!(src.contains(&format!("\"{}\" =>", d.cmd)), "{} not dispatched", d.cmd);
        if d.new {
            assert!(d.cmd.starts_with("RD_RPT"), "{}", d.cmd);
            assert!(!d.suffix.is_empty());
        }
    }
    assert_eq!(DEFS.iter().filter(|d| d.new).count(), 38);
    for c in Cat::ALL {
        assert!(!of_cat(c).is_empty(), "{c:?}");
    }
}

#[test]
fn station_equation_report_writes_csv_html_and_a_table() {
    let p = hunt_project("rpt-staeq", 100.0, true, 10.0);
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTSTAEQ Main Road");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(read(&p, "Main Road_StationEquations.csv"), "Equation,Station Back,Station Ahead,Distance Along (m),Increase (m),Description\n1,0+050.00,0+150.00,50.000,100.000,\n");
    let html = read(&p, "Main Road_StationEquations.html");
    assert!(html.contains("<h1>Station Equations</h1>") && html.contains("<td>Main Road</td>") && html.contains("<td class=\"n\">0+150.00</td>"));
    let msg = host.infos.last().unwrap();
    let full = p.dir.join("reports").join("Main Road_StationEquations.html");
    assert!(msg.contains(&format!("HTML {}", full.display())), "{msg}");
    assert!(msg.starts_with("Civil-OCS: Station Equations (1 row): CSV "), "{msg}");
    assert!(host.on_layer(crate::rptout::LAYER_REPORT_TABLE).is_empty());

    // Drawn as a table, twice: the second replaces the first.
    run(&p, &mut host, "RD_RPTSTAEQ Main Road TABLE=yes AT=100:200");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let n = host.on_layer(crate::rptout::LAYER_REPORT_TABLE).len();
    assert!(n > 10, "{n}");
    assert_eq!(host.undo.last().map(String::as_str), Some("Draw report table"));
    assert!(host.infos.last().unwrap().contains("Table drawn at 100.000, 200.000"));
    run(&p, &mut host, "RD_RPTSTAEQ Main Road TABLE=yes AT=0:0");
    assert_eq!(host.on_layer(crate::rptout::LAYER_REPORT_TABLE).len(), n);
    let texts: Vec<String> = host
        .on_layer(crate::rptout::LAYER_REPORT_TABLE)
        .into_iter()
        .filter_map(|e| match e {
            EntityType::Text(t) => Some(t.value.clone()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"Station Equations — Main Road".to_owned()) && texts.contains(&"0+050.00".to_owned()), "{texts:?}");
}

#[test]
fn table_without_a_corner_picks_it_first_and_writes_nothing_yet() {
    let p = hunt_project("rpt-pick", 100.0, false, 10.0);
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTCURVES Main Road TABLE=yes");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, 1);
    assert!(!p.dir.join("reports").join("Main Road_Curves.csv").exists());
    let step = host.started[0].on_point([5.0, 6.0, 0.0]);
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTCURVES Main Road TABLE=yes AT=5:6"), "{step:?}");
    // Refusals come before the pick.
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTCURVES Nowhere TABLE=yes");
    assert_eq!(host.interactive, 0);
    assert_eq!(host.errors.len(), 1);
}

#[test]
fn out_writes_one_kind_and_bare_opens_the_dialog() {
    let p = hunt_project("rpt-out", 100.0, false, 10.0);
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTCURVES Main Road OUT=csv");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(read(&p, "Main Road_Curves.csv"), "Curve,PC Station,PT Station,Radius (m),Length (m),Delta,Chord (m),Chord Bearing,Tangent (m),Turn\n\n\"The alignment has no curves.\"\n");
    assert!(!p.dir.join("reports").join("Main Road_Curves.html").exists());
    run(&p, &mut host, "RD_RPTSPEEDS");
    assert_eq!(host.interactive, 1);
    let d = host.started[0].modal_dialog().expect("the dialog on its report");
    assert_eq!(d.title, "Design Speeds", "its own report's dialog (B18)");
    run(&p, &mut host, "RD_REPORTS");
    assert_eq!(host.interactive, 2);
    run(&p, &mut host, "RD_REPORTS X");
    assert!(host.errors.last().unwrap().contains("takes no options"));
}

#[test]
fn profile_difference_command() {
    let p = hunt_project("rpt-profdiff", 100.0, false, 10.0);
    save_design(&p, "FG", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]);
    save_design(&p, "Old FG", vec![Pvi::new(0.0, 99.0), Pvi::new(100.0, 99.0)]);
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTPROFDIFF FG WITH=Old_FG STEP=50");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(
        read(&p, "Main Road_FG_Old FG_ProfileDiff.csv"),
        "Station,FG (m),Old FG (m),Difference (m)\n0+000.00,100.000,99.000,1.000\n0+050.00,101.000,99.000,2.000\n0+100.00,102.000,99.000,3.000\n"
    );
    run(&p, &mut host, "RD_RPTPROFDIFF FG");
    assert!(host.errors.last().unwrap().contains("WITH="));
    // A range wholly past the 100 m alignment is refused with its range.
    let before = host.errors.len();
    run(&p, &mut host, "RD_RPTPROFDIFF FG WITH=Old_FG FROM=0+200 TO=0+300");
    assert_eq!(host.errors.len(), before + 1);
    let e = host.errors.last().unwrap();
    assert!(e.contains("lie outside Main Road") && e.contains("0+000") && e.contains("0+100"), "{e}");
    run(&p, &mut host, "RD_RPTGRADEBREAKS FG");
    assert_eq!(read(&p, "Main Road_FG_GradeBreaks.csv"), "PVI,Station,Elevation (m),Grade In (%),Grade Out (%),Grade Change (%),Curve Length (m)\n1,0+000.00,100.000,,2.000,,\n2,0+100.00,102.000,2.000,,,\n");
}

fn points_project(tag: &str) -> Project {
    let p = hunt_project(tag, 100.0, false, 10.0);
    let pt = |number, n, e, z, desc: &str| CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None };
    let store = PointStore {
        points: vec![pt(1, 0.0, 0.0, Some(10.0), "TREE 5"), pt(2, 3.0, 4.0, Some(11.0), "tree"), pt(3, 50.0, -2.0, None, "MH")],
        groups: vec![PointGroup { name: "Big Trees".into(), points: vec![1, 2], ..Default::default() }],
        ..Default::default()
    };
    p.save_points(&store).unwrap();
    p.save_desc_keys(&[DescKey { code: "TREE*".into(), full: Some("Tree $1".into()), ..Default::default() }]).unwrap();
    p
}

#[test]
fn point_reports_by_group() {
    let p = points_project("rpt-points");
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTPOINTLIST Big_Trees");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let list = read(&p, "Big Trees_PointList.csv");
    assert!(list.starts_with("Point,Northing (m),Easting (m),Elevation (m),Raw Description,Full Description,Groups\n1,0.000,0.000,10.000,TREE 5,Tree 5,"), "{list}");
    assert_eq!(list.lines().count(), 3);
    run(&p, &mut host, "RD_RPTDESCKEYS *");
    assert_eq!(read(&p, "P_DescKeys.csv"), "Code,Matched By,Layer,Points\nTREE*,key,,2\nMH,no key,,1\nTotal,,,3\n");
    // Station/offset from Main Road (north along E 0): point 3 is 2 m left
    // at 0+050; points 1 and 2 at 0+000 and 0+003 (4 m right).
    run(&p, &mut host, "RD_RPTPOINTSTAOFF Main Road");
    assert_eq!(
        read(&p, "Main Road_PointStaOff.csv"),
        "Point,Station,Offset (m),Northing (m),Easting (m),Elevation (m),Description\n1,0+000.00,0.000,0.000,0.000,10.000,TREE 5\n2,0+003.00,4.000,3.000,4.000,11.000,tree\n3,0+050.00,-2.000,50.000,-2.000,,MH\n"
    );
    run(&p, &mut host, "RD_RPTPOINTSTAOFF Main Road GROUP=Big_Trees FROM=1");
    assert_eq!(read(&p, "Main Road_PointStaOff.csv").lines().count(), 2);
    run(&p, &mut host, "RD_RPTPOINTINVERSE GROUP=Nope");
    assert!(host.errors.last().unwrap().contains("No point group named 'Nope'"), "{:?}", host.errors);
}

#[test]
fn surface_reports_and_older_reports_get_html() {
    let p = hunt_project("rpt-surf", 100.0, false, 10.0);
    let mut host = TestHost::new();
    // The flat EG at 10 over 420 × 600 m: one band holds it all.
    run(&p, &mut host, "RD_RPTELEVBANDS EG RANGES=1");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(read(&p, "EG_ElevationBands.csv"), "Band,Minimum (m),Maximum (m),Area (m²),Share (%)\n1,10.000,10.000,252000.000,100.00\nTotal,,,252000.000,100.00\n");
    run(&p, &mut host, "RD_RPTSURFPOINTS EG");
    assert_eq!(read(&p, "EG_SurfacePoints.csv").lines().count(), 5);
    run(&p, &mut host, "RD_RPTSURFVOLUMES *");
    // The engine's note names the two buttons (the report writer words it).
    let volume = |line: &str| civil_ribbon::place_of_line(line).unwrap().full_path();
    assert!(read(&p, "P_SurfaceVolumes.csv").ends_with(&format!("\"The project has no volume surfaces ({}, {}).\"\n", volume("RD_SURFVOLGRID"), volume("RD_SURFVOLTIN"))));
    // An older report: its CSV is as before, the HTML page beside it.
    with_config(&p, || super::surf_stats(&mut host, "EG"));
    let csv = read(&p, "EG_Statistics.csv");
    assert!(csv.starts_with("Statistic,Value\nPoints,4\n"), "{csv}");
    let html = read(&p, "EG_Statistics.html");
    assert!(html.contains("<title>Surface Statistics — EG</title>") && html.contains("<td>Points</td><td>4</td>"), "{html}");
}

/// One straight section and a corridor record for the summary.
fn corridor() -> (CorridorData, Vec<CorridorSection>) {
    let c: CorridorData = serde_json::from_str(r#"{"name":"C1","alignment":"Main Road","profile":"FG","assembly":"Basic","frequency":10,"surface":"EG"}"#).unwrap();
    let placed = civil_engine::corridor::Placed {
        points: vec![("Origin".into(), 0.0, 0.0), ("EOP_R".into(), 3.0, -0.06)],
        links: vec![(0, 1)],
        link_codes: vec![Some("TOP".into())],
        ..Default::default()
    };
    let s = |st: f64| CorridorSection { station: st, grade: 100.0, placed: placed.clone(), world: vec![(civil_engine::Point::new(st, 0.0), 100.0), (civil_engine::Point::new(st, 3.0), 99.94)], gap_before: false };
    (c, vec![s(0.0), s(10.0)])
}

#[test]
fn corridor_summary_rows() {
    let p = hunt_project("rpt-corr", 100.0, false, 10.0);
    let (c, sections) = corridor();
    let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
    let r = corridor_summary(&meta(), &p, &a, &c, &sections);
    assert_eq!(
        r.to_csv(),
        "Item,Value\n\
         Baseline alignment,Main Road\n\
         Profile,FG\n\
         Start station,0+000.00\n\
         End station,0+100.00\n\
         Length (m),100.000\n\
         Regions,1\n\
         Assemblies,Basic\n\
         Frequency (m),10.000\n\
         Target surface,EG\n\
         Sections built,2\n\
         Point codes,\"Origin, EOP_R\"\n\
         Link codes,TOP\n\
         Corridor surfaces,none\n\
         Intersections,none\n"
    );
}

#[test]
fn curb_return_rows() {
    let p = hunt_project("rpt-curb", 100.0, false, 10.0);
    // The return: east 20 m from N 10 E 0, its profile rising 1 m.
    let pis = [civil_engine::alignment::build::Pi::new(civil_engine::Point::new(10.0, 0.0), None), civil_engine::alignment::build::Pi::new(civil_engine::Point::new(10.0, 20.0), None)];
    p.save_alignment(&civil_engine::alignment::AlignmentData { name: Some("R1".into()), sta_start: Some(0.0), coord_geom: civil_engine::alignment::build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&civil_engine::profile::ProfileData { name: "R1 FG".into(), alignment: "R1".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(20.0, 101.0)], ..Default::default() }).unwrap();
    let dir = p.dir.join("intersections");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("X1.json"),
        r#"{"name":"X1","primary":"Main Road","primary_profile":"FG","secondary":"B","secondary_profile":"FG","radius":10,
            "primary_edges":{"left":5,"right":5},"secondary_edges":{"left":4,"right":4},"station":50,
            "returns":[{"quadrant":[1,-1],"alignment":"R1","profile":"R1 FG","sta_primary":40,"sta_secondary":12},
                       {"quadrant":[-1,1],"alignment":"Gone","profile":"FG","sta_primary":60,"sta_secondary":8}]}"#,
    )
    .unwrap();
    let r = curb_returns(&meta(), &p);
    assert_eq!(r.groups[0].name.as_deref(), Some("Intersection X1 (Main Road × B)"));
    assert_eq!(
        r.to_csv(),
        "Return,Quadrant,Radius (m),Primary Station,Secondary Station,Length (m),Start Northing (m),Start Easting (m),Start Elevation (m),End Northing (m),End Easting (m),End Elevation (m)\n\
         R1,+1 -1,10.000,0+040.00,0+012.00,20.000,10.000,0.000,100.000,10.000,20.000,101.000\n\
         Gone,-1 +1,10.000,0+060.00,0+008.00,(alignment missing),,,,,,\n"
    );
    let empty = curb_returns(&meta(), &hunt_project("rpt-curb0", 100.0, false, 10.0));
    assert_eq!(empty.to_csv(), "Return,Quadrant,Radius (m),Primary Station,Secondary Station,Length (m),Start Northing (m),Start Easting (m),Start Elevation (m),End Northing (m),End Easting (m),End Elevation (m)\n\n\"The project has no intersections or cul-de-sacs (Road Design \u{203a} Corridors \u{203a} New Intersection \u{203a} Create Intersection, Road Design \u{203a} Corridors \u{203a} New Intersection \u{203a} Create Cul-de-sac).\"\n");
}

#[test]
fn section_view_list_rows() {
    let p = hunt_project("rpt-sv", 100.0, false, 10.0);
    let mut g = civil_engine::section::SampleLines::new("SL", "Main Road");
    g.inc_tangent = 20.0;
    p.save_sample_group(&g).unwrap();
    let v: crate::sview::SectionViews = serde_json::from_str(r#"{"alignment":"Main Road","group":"SL","origin":[0,0],"columns":3,"vexag":10,"hgrid":10,"vgrid":5,"points":[1,2]}"#).unwrap();
    p.save_section_views(&[v]).unwrap();
    // 0, 20, …, 100: six sample lines, six views.
    assert_eq!(
        section_view_list(&meta(), &p).to_csv(),
        "Alignment,Sample Line Group,Views,Columns,V. Exaggeration,Grid H (m),Grid V (m),Points,Crossings,Objects\nMain Road,SL,6,3,10.0,10.000,5.000,2,0,0\nTotal,,6,,,,,,,\n"
    );
}

/// RD_RPTDATAREFS on a project that references a profile (its alignment
/// comes with it) and a renamed surface from `Source A`, then with the
/// source folder gone.
#[test]
fn data_references_report_lists_each_reference_and_its_status() {
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::profile::{ProfileData, Source};
    let b = crate::project::tests::temp_project("rpt-datarefs");
    let a = Project::create(b.dir.parent().unwrap(), "Source A").unwrap();
    let pis = vec![Pi::new(civil_engine::Point::new(0.0, 0.0), None), Pi::new(civil_engine::Point::new(0.0, 100.0), None)];
    a.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    a.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)], ..Default::default() }).unwrap();
    a.save_surface(&super::super::profiles_hunt::flat_surface("EG", 9.0)).unwrap();
    let mut host = TestHost::new();
    with_config(&b, || {
        super::super::datarefs::data_ref(&mut host, "ADD KIND=profile FROM=Source_A NAME=FG ALIGN=Main");
        super::super::datarefs::data_ref(&mut host, "ADD KIND=surface FROM=Source_A NAME=EG AS=Ground_A");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(
        data_refs(&meta(), &b).to_csv(),
        "Kind,Name Here,Source Project,Source Name,Status\n\
         alignment,Main,Source A,Main,current\n\
         profile,Main / FG,Source A,Main / FG,current\n\
         surface,Ground A,Source A,EG,current\n"
    );
    run(&b, &mut host, "RD_RPTDATAREFS OUT=csv");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(read(&b, &format!("{}_DataRefs.csv", b.name)).contains("surface,Ground A,Source A,EG,current\n"));
    std::fs::rename(&a.dir, a.dir.with_file_name("Moved")).unwrap();
    let csv = data_refs(&meta(), &b).to_csv();
    assert_eq!(csv.lines().count(), 4, "{csv}");
    assert!(csv.lines().skip(1).all(|l| l.contains(",broken")), "{csv}");
}

/// RD_RPTSHEETS: one group of rows per view frame group that has sheets,
/// current or out of date by the alignment's geometry hash; a group with
/// no sheets is left out.
#[test]
fn sheets_report_lists_layouts_by_group_with_their_status() {
    use crate::planprod::{SheetSet, ViewFrameGroup};
    let p = hunt_project("rpt-sheets", 100.0, false, 10.0);
    let al = p.alignment("Main Road").unwrap();
    let hash = civil_engine::plan_production::alignment_hash(&al);
    let group = |name: &str, scale: f64, sheets: Option<SheetSet>| ViewFrameGroup {
        name: name.into(),
        alignment: "Main Road".into(),
        profile: None,
        scale,
        sheet: [841.0, 594.0],
        template: Default::default(),
        overlap: 5.0,
        snap: 10.0,
        start: None,
        end: None,
        sheets,
    };
    let set = |prefix: &str, n: usize, h: Option<String>| SheetSet {
        prefix: prefix.into(),
        layouts: (1..=n).map(|i| format!("{prefix}{i}")).collect(),
        profile_views: (1..n).map(|i| format!("{prefix}{i} - PV")).collect(),
        alignment_hash: h,
    };
    p.save_view_frame_group(&group("VF 1", 500.0, Some(set("A-", 2, Some(hash))))).unwrap();
    p.save_view_frame_group(&group("VF 2", 250.0, Some(set("B-", 1, Some("old".into()))))).unwrap();
    p.save_view_frame_group(&group("VF 3", 1000.0, None)).unwrap();
    let r = sheets(&meta(), &p);
    assert_eq!(
        r.to_csv(),
        "Layout,Profile View,Alignment,Scale,Status\n\
         A-1,A-1 - PV,Main Road,1:500,current\n\
         A-2,,Main Road,1:500,current\n\
         B-1,,Main Road,1:250,out of date\n"
    );
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTSHEETS OUT=html");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let html = read(&p, &format!("{}_Sheets.html", p.name));
    // The CSV is flat; the HTML heads each group.
    assert!(html.contains("View frame group VF 1") && html.contains("View frame group VF 2"), "{html}");
    assert!(html.contains("<td>A-2</td>") && html.contains("out of date") && !html.contains("VF 3"), "{html}");
}

#[test]
fn inventory_data_ref_and_sheet_rows() {
    let p = points_project("rpt-inv");
    let r = inventory(&meta(), &p);
    let csv = r.to_csv();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[..5], ["Kind,Count,Status", "Alignments,1,", "Profiles,0,", "Surfaces,1,", "Corridors,0,"]);
    assert!(lines.contains(&"Points,3,") && lines.contains(&"Point groups,2,") && lines.contains(&"Description keys,1,"), "{csv}");
    assert_eq!(r.len(), 4 + 22);
    assert_eq!(data_refs(&meta(), &p).to_csv(), format!("Kind,Name Here,Source Project,Source Name,Status\n\n\"The project has no data references ({}).\"\n", ribbon_path("RD_DATAREF")));
    assert_eq!(sheets(&meta(), &p).to_csv(), format!("Layout,Profile View,Alignment,Scale,Status\n\n\"The project has no sheets ({}).\"\n", ribbon_path("RD_SHEETS")));
    let mut host = TestHost::new();
    run(&p, &mut host, "RD_RPTINVENTORY OUT=html");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(read(&p, "P_Inventory.html").contains("<td>Description keys</td><td class=\"n\">1</td>"));
}

// ── RD_REPORTS ──────────────────────────────────────────────────────────

fn lists() -> Lists {
    Lists {
        aligns: vec!["Main Road".into(), "B".into()],
        profiles: vec![("Main Road".into(), "FG".into()), ("Main Road".into(), "EG".into()), ("B".into(), "B FG".into())],
        corridors: vec!["C1".into()],
        surfaces: vec!["EG".into(), "Top Soil".into()],
        groups: vec!["Big Trees".into()],
        mass: vec![],
        rivers: vec![],
        pipenets: vec![],
        templates: vec!["Edge list".into(), "Two  spaces".into()],
    }
}

fn choice(index: usize) -> DialogValue {
    DialogValue::Choice { index, text: String::new() }
}

fn page2(report: usize, object: usize, with: usize, from: &str, out: usize, table: bool) -> HashMap<String, DialogValue> {
    HashMap::from([
        ("report".to_owned(), choice(report)),
        ("object".to_owned(), choice(object)),
        ("with".to_owned(), choice(with)),
        ("from".to_owned(), DialogValue::Text(from.into())),
        ("to".to_owned(), DialogValue::Text(String::new())),
        ("step".to_owned(), DialogValue::Text(String::new())),
        ("more".to_owned(), DialogValue::Text(String::new())),
        ("out".to_owned(), choice(out)),
        ("table".to_owned(), DialogValue::Bool(table)),
    ])
}

fn index(cat: Cat, cmd: &str) -> usize {
    of_cat(cat).iter().position(|d| d.cmd == cmd).unwrap()
}

fn submit(d: &mut ReportsDialog, values: HashMap<String, DialogValue>) -> CommandStep {
    d.on_dialog_response(DialogResponse::Submitted(values))
}

#[test]
fn reports_dialog_pages_and_lines() {
    let mut d = ReportsDialog::with_lists(lists(), None);
    assert_eq!(d.page, 1);
    let first = d.modal_dialog().unwrap();
    assert_eq!(first.submit_label, "Next");
    // Page 1 → Corridors.
    let corr = Cat::ALL.iter().position(|c| *c == Cat::Corridors).unwrap();
    assert!(matches!(submit(&mut d, HashMap::from([("cat".to_owned(), choice(corr))])), CommandStep::NeedPoint));
    assert_eq!(d.page, 2);
    // Slope stake of C1 against Top Soil from 0+010, HTML only.
    let step = submit(&mut d, page2(index(Cat::Corridors, "RD_RPTSLOPESTAKE"), 0, 2, "10", 2, false));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTSLOPESTAKE C1 SURF=Top_Soil FROM=10 OUT=html"), "{step:?}");
    assert!(d.closed && d.modal_dialog().is_none());
}

#[test]
fn reports_dialog_table_takes_the_corner_then_dispatches_once() {
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    d.cat = 0; // Alignments
    let step = submit(&mut d, page2(index(Cat::Alignments, "RD_RPTCROSSINGS"), 0, 2, "", 0, true));
    assert!(matches!(step, CommandStep::NeedPoint));
    assert!(d.modal_dialog().is_none());
    assert!(d.prompt().contains("upper-left corner"));
    let step = d.on_point([7.0, 8.0, 0.0]);
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTCROSSINGS Main Road WITH=B TABLE=yes AT=7:8"), "{step:?}");
    // Enter at the corner: the report with no table.
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    submit(&mut d, page2(index(Cat::Alignments, "RD_RPTPOINTSTAOFF"), 1, 3, "", 1, true));
    let step = d.on_enter();
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTPOINTSTAOFF B GROUP=Big_Trees OUT=csv"), "{step:?}");
}

#[test]
fn reports_dialog_refusals_back_and_older_reports() {
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    d.cat = Cat::ALL.iter().position(|c| *c == Cat::Profiles).unwrap();
    // FG minus B FG: two alignments.
    let step = submit(&mut d, page2(index(Cat::Profiles, "RD_RPTPROFDIFF"), 0, 3, "", 0, false));
    assert!(matches!(step, CommandStep::NeedPoint));
    assert_eq!(d.error.as_deref(), Some("the two profiles must be on the same alignment ('Main Road', not 'B')"));
    assert!(d.prompt().contains("Fix the values"));
    let step = submit(&mut d, page2(index(Cat::Profiles, "RD_RPTPROFDIFF"), 0, 2, "", 0, false));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTPROFDIFF FG ALIGN=Main_Road WITH=EG"), "{step:?}");
    // An older report runs fully typed on the object (never into its own
    // dialog or a pick).
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;

    let step = submit(&mut d, page2(index(Cat::Alignments, "RD_ALIGNREPORT"), 0, 0, "", 0, true));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_ALIGNREPORT Main Road"), "{step:?}");
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    d.cat = Cat::ALL.iter().position(|c| *c == Cat::Profiles).unwrap();
    let step = submit(&mut d, page2(index(Cat::Profiles, "RD_SIGHTDIST"), 2, 0, "", 0, false));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_SIGHTDIST B FG ALIGN=B"), "{step:?}");
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    d.cat = Cat::ALL.iter().position(|c| *c == Cat::Sections).unwrap();
    let step = submit(&mut d, page2(index(Cat::Sections, "RD_PADVOLUME"), 0, 0, "", 0, false));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_PADVOLUME *"), "{step:?}");
    // Back to page 1.
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    let mut v = page2(0, 0, 0, "", 0, false);
    v.insert("back".into(), DialogValue::Bool(true));
    assert!(matches!(submit(&mut d, v), CommandStep::NeedPoint));
    assert_eq!(d.page, 1);
    // A bad station is refused as typed.
    let mut d = ReportsDialog::with_lists(lists(), None);
    d.page = 2;
    submit(&mut d, page2(index(Cat::Alignments, "RD_RPTCURVES"), 0, 0, "abc", 0, false));
    assert_eq!(d.error.as_deref(), Some("'abc' is not a station"));
    // Cancel ends it.
    assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
}

/// From one report's button, page 2 holds that report only, with no way
/// back to page 1; OK checks the line against the project (a refusal
/// reopens it).
#[test]
fn a_report_button_opens_its_own_page() {
    let p = hunt_project("rpt-fixed", 100.0, false, 10.0);
    let mut d = ReportsDialog::with_lists(Lists::of(&p), Some(p.clone()));
    d.fix(def_of("RD_RPTSUPER").unwrap());
    let dialog = d.dialog();
    let ids: Vec<String> = dialog.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| c.id().map(str::to_owned)).collect();
    assert!(!ids.contains(&"back".to_owned()) && ids.contains(&"object".to_owned()), "{ids:?}");
    let step = with_config(&p, || submit(&mut d, page2(0, 0, 0, "", 0, false)));
    assert!(matches!(step, CommandStep::NeedPoint));
    assert_eq!(d.error.as_deref(), Some("'Main Road' has no superelevation. Calculate it with RD_SUPERELEV."));
}

/// The options of choice `id` in a dialog.
fn options_of(d: &DialogDef, id: &str) -> Vec<String> {
    d.rows
        .iter()
        .flat_map(|r| r.controls.iter())
        .find_map(|c| match c {
            DialogControl::Choice { id: i, options, .. } if i == id => Some(options.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no choice {id}"))
}

#[test]
fn reports_dialog_my_reports_runs_a_template() {
    let mut d = ReportsDialog::with_lists(lists(), None);
    assert_eq!(options_of(&d.dialog(), "cat").last().unwrap(), "My reports (2 templates)");
    submit(&mut d, HashMap::from([("cat".to_owned(), choice(MINE))]));
    assert_eq!(d.page, 2);
    assert_eq!(options_of(&d.dialog(), "template"), ["Edge list", "Two  spaces"]);
    // CSV only, no table: one dispatch of the typed line.
    let values = HashMap::from([("template".to_owned(), choice(0)), ("out".to_owned(), choice(1)), ("table".to_owned(), DialogValue::Bool(false))]);
    let step = submit(&mut d, values);
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_REPORTRUN Edge list CSV"), "{step:?}");
    // With a table: the corner first, then one dispatch carrying it.
    let mut d = ReportsDialog::with_lists(lists(), None);
    submit(&mut d, HashMap::from([("cat".to_owned(), choice(MINE))]));
    let values = HashMap::from([("template".to_owned(), choice(0)), ("out".to_owned(), choice(0)), ("table".to_owned(), DialogValue::Bool(true))]);
    assert!(matches!(submit(&mut d, values), CommandStep::NeedPoint));
    let step = d.on_point([1.0, 2.0, 0.0]);
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_REPORTRUN Edge list TABLE=yes AT=1:2"), "{step:?}");
    assert!(super::super::rpt_creator::run_args("Edge list TABLE=yes AT=1:2").is_ok(), "the line reads back");
    // A name the line can't carry is refused, and the page stays open.
    let mut d = ReportsDialog::with_lists(lists(), None);
    submit(&mut d, HashMap::from([("cat".to_owned(), choice(MINE))]));
    let step = submit(&mut d, HashMap::from([("template".to_owned(), choice(1))]));
    assert!(matches!(step, CommandStep::NeedPoint) && d.error.as_deref().is_some_and(|e| e.contains("can't carry")), "{:?}", d.error);
    // No templates yet: the page says how to make one.
    let mut d = ReportsDialog::with_lists(Lists::default(), None);
    submit(&mut d, HashMap::from([("cat".to_owned(), choice(MINE))]));
    submit(&mut d, HashMap::new());
    assert!(d.error.as_deref().is_some_and(|e| e.contains("Report Creator") && !e.contains("RD_")), "{:?}", d.error);
}

/// B18 (workflow batch 13): a report button opens that report's own
/// dialog. Its title is the report, there is no one-row report list, the
/// object list is named for what it holds, a second list and the station
/// fields are there only when the report reads them, and the two bands
/// reports fold their ranges under Options. The lines are the typed ones.
#[test]
fn a_report_button_opens_that_reports_own_dialog() {
    use super::super::dialogs_hunt::controls;
    let open = |cmd: &str| {
        let mut d = ReportsDialog::with_lists(lists(), None);
        d.fix(def_of(cmd).unwrap());
        d
    };
    // (id, label) of every field, the folded ones in brackets.
    let fields = |d: &ReportsDialog| -> Vec<(String, String)> {
        let def = d.modal_dialog().unwrap();
        let mut folded: Vec<String> = Vec::new();
        for c in def.rows.iter().flat_map(|r| r.controls.iter()) {
            if let DialogControl::Fields { controls, collapsed, title, .. } = c {
                assert!(*collapsed && title.as_deref() == Some("Options"), "folded under Options");
                folded.extend(controls.iter().filter_map(|c| match c {
                    DialogControl::Text { id, .. } => Some(id.clone()),
                    _ => None,
                }));
            }
        }
        controls(&def)
            .into_iter()
            .filter_map(|c| match c {
                DialogControl::Text { id, label, .. } | DialogControl::Choice { id, label, .. } | DialogControl::Checkbox { id, label, .. } => {
                    Some((if folded.contains(id) { format!("[{id}]") } else { id.clone() }, label.trim_end_matches(':').to_owned()))
                }
                _ => None,
            })
            .collect()
    };
    let ids = |d: &ReportsDialog| fields(d).into_iter().map(|(id, _)| id).collect::<Vec<_>>().join(" ");
    let label = |d: &ReportsDialog, id: &str| fields(d).into_iter().find(|(i, _)| i == id).map(|(_, l)| l).unwrap_or_default();

    // The project reports: nothing to pick but what to write.
    for (cmd, title) in [("RD_RPTINVENTORY", "Project: Inventory"), ("RD_RPTDATAREFS", "Data References")] {
        let d = open(cmd);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), (title, "Report"), "{cmd}");
        assert_eq!(ids(&d), "out table", "{cmd}");
    }
    // Points: the points, no stations (they were ignored).
    let d = open("RD_RPTDESCKEYS");
    assert_eq!((ids(&d).as_str(), label(&d, "object").as_str()), ("object out table", "Points"));
    // An alignment report that reads no range, and the two with a second list.
    let d = open("RD_RPTCURVES");
    assert_eq!((ids(&d).as_str(), label(&d, "object").as_str()), ("object out table", "Alignment"));
    let d = open("RD_RPTCROSSINGS");
    assert_eq!((ids(&d).as_str(), label(&d, "with").as_str()), ("object with out table", "Crossing alignment"));
    let mut d = open("RD_RPTPOINTSTAOFF");
    assert_eq!((ids(&d).as_str(), label(&d, "with").as_str()), ("object with from to out table", "Points"));
    // Its own list holds the point groups only; the line names the group.
    let def = d.modal_dialog().unwrap();
    assert!(controls(&def).iter().any(|c| matches!(c, DialogControl::Choice { id, options, .. } if id == "with" && *options == ["(all points)".to_string(), "Big Trees".into()])));
    let step = submit(&mut d, HashMap::from([("object".to_owned(), choice(1)), ("with".to_owned(), choice(1)), ("from".to_owned(), DialogValue::Text("10".into()))]));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTPOINTSTAOFF B GROUP=Big_Trees FROM=10"), "{step:?}");
    // Profile Difference alone samples at an interval.
    let d = open("RD_RPTPROFDIFF");
    assert_eq!(ids(&d), "object with from to step out table");
    assert_eq!((label(&d, "object"), label(&d, "with"), label(&d, "step")), ("Profile".to_string(), "Minus profile".to_string(), "Station interval (m; blank: 20)".to_string()));
    assert_eq!(ids(&open("RD_RPTGRADEBREAKS")), "object out table");
    // Corridors: the target surface for the slope stakes only; no object
    // for the curb returns, which report the whole project.
    assert_eq!(ids(&open("RD_RPTSLOPESTAKE")), "object with from to out table");
    assert_eq!(ids(&open("RD_RPTLINKS")), "object from to out table");
    assert_eq!(ids(&open("RD_RPTCORRSUMMARY")), "object out table");
    assert_eq!(ids(&open("RD_RPTCURBRETURNS")), "out table");
    // The mass haul table picks its view, not an alignment.
    assert_eq!((ids(&open("RD_RPTMASSHAUL")).as_str(), label(&open("RD_RPTMASSHAUL"), "with").as_str()), ("with out table", "Mass haul view"));
    // The bands reports: ranges and breaks, folded, and on the line.
    let mut d = open("RD_RPTELEVBANDS");
    assert_eq!((ids(&d).as_str(), label(&d, "object").as_str()), ("object out table [ranges] [breaks]", "Surface"));
    assert_eq!(ids(&open("RD_RPTSURFPOINTS")), "object out table");
    let values = |ranges: &str, breaks: &str| HashMap::from([("object".to_owned(), choice(1)), ("ranges".to_owned(), DialogValue::Text(ranges.into())), ("breaks".to_owned(), DialogValue::Text(breaks.into()))]);
    let step = submit(&mut d, values("3", "10, 20"));
    assert!(matches!(&step, CommandStep::Dispatch(l) if l == "RD_RPTELEVBANDS Top Soil RANGES=3 BREAKS=10,20"), "{step:?}");
    let mut d = open("RD_RPTSLOPEBANDS");
    assert!(matches!(submit(&mut d, values("x", "")), CommandStep::NeedPoint));
    assert_eq!(d.error.as_deref(), Some("Ranges 'x': a whole number from 1 to 64"));
    // A refused value is not left behind a folded header.
    assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Fields { collapsed: false, .. })));
    // Every report's own dialog: titled with it, and no one-row report list.
    for def in DEFS.iter().filter(|d| d.new) {
        let d = open(def.cmd).modal_dialog().unwrap();
        assert!(d.title != "All Reports" && !d.title.contains('('), "{}: {:?}", def.cmd, d.title);
        assert!(!controls(&d).iter().any(|c| matches!(c, DialogControl::Choice { id, .. } if id == "report")), "{}: a one-row report list", def.cmd);
    }
    // All Reports' page 2 keeps the report list and shows its page's fields.
    let mut d = ReportsDialog::with_lists(lists(), None);
    let surf = Cat::ALL.iter().position(|c| *c == Cat::Surfaces).unwrap();
    submit(&mut d, HashMap::from([("cat".to_owned(), choice(surf))]));
    assert_eq!((d.modal_dialog().unwrap().title.as_str(), ids(&d).as_str()), ("All Reports", "report object out table [ranges] [breaks] back"));
}
