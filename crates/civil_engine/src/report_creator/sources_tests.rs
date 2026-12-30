// SPDX-License-Identifier: GPL-3.0-or-later
//! Golden tests of every Report Creator source: the builders on small
//! known objects (each value worked out in the comments), and `load` on a
//! small synthetic project folder.

use super::sources::*;
use super::*;
use crate::alignment::build::{from_pis, Pi};
use crate::alignment::data::{AlignmentData, DesignSpeed};
use crate::alignment::Alignment;
use crate::corridor::{CorridorData, CorridorSection, Placed};
use crate::points::{CogoPoint, DescKey, PointGroup, PointStore};
use crate::profile::{Profile, ProfileData, Pvi};
use crate::project::Project;
use crate::report::Cell;
use crate::report_sources::Range;
use crate::section::SampleLines;
use crate::surface::{Definition, SurfaceData, Tin};
use crate::test_support::TempDir;
use crate::Point;

fn meta() -> Meta {
    Meta::new("Demo", "2026-11-14")
}

/// The source rows as CSV, every field a column (a template with all of
/// them, as New in the window starts).
fn csv(set: &RowSet) -> String {
    let mut t = Template::new("T", SourceKind::Points);
    t.columns = set.fields.iter().map(|f| ColumnDef::field(&f.name, &f.name)).collect();
    let ran = run(&t, set, &meta(), None);
    assert!(ran.problems.is_empty(), "{:?}", ran.problems);
    ran.report.to_csv()
}

/// East 50 m, a 90° left curve of R 50 (PC 0+050, PT 0+128.54), then north
/// 50 m: 178.540 m; 50 km/h to 0+100, then 60.
fn bend() -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), Some(50.0)), Pi::new(Point::new(100.0, 100.0), None)];
    let d = AlignmentData {
        name: Some("Bend".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        design_speeds: vec![DesignSpeed { station: 0.0, speed_kmh: 50.0 }, DesignSpeed { station: 100.0, speed_kmh: 60.0 }],
        ..Default::default()
    };
    Alignment::new(&d).unwrap()
}

fn line_data(name: &str, len: f64) -> AlignmentData {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)];
    AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }
}

/// East along N 0 from E 0 to E 100.
fn line() -> Alignment {
    Alignment::new(&line_data("Main", 100.0)).unwrap()
}

fn row<'a>(csv: &'a str, starts: &str) -> &'a str {
    csv.lines().find(|l| l.starts_with(starts)).unwrap_or_else(|| panic!("no row {starts} in\n{csv}"))
}

#[test]
fn alignment_station_rows() {
    let r = alignment_stations(&bend(), None, &Range { step: Some(25.0), ..Default::default() });
    let c = csv(&r);
    assert_eq!(c.lines().next().unwrap(), "Station,Northing (m),Easting (m),Bearing,Element,Radius (m),Design Speed (km/h),Super Left (%),Super Right (%)");
    // 0, 25, … 175 and the end 178.54.
    assert_eq!(r.rows.len(), 9);
    assert!(row(&c, "0+000.00").starts_with("0+000.00,0.000,0.000,") && row(&c, "0+000.00").ends_with(",Line,,50,,"), "{c}");
    assert!(matches!(r.rows[0][3], Cell::Num(b) if (b - std::f64::consts::FRAC_PI_2).abs() < 1e-9), "due east");
    // 0+075 is 25 m into the curve, centre (50, 50): 0.5 rad round from the
    // PC, so N 50 − 50·cos 0.5 = 6.121, E 50 + 50·sin 0.5 = 73.971.
    assert!(row(&c, "0+075.00").starts_with("0+075.00,6.121,73.971,"), "{c}");
    assert!(row(&c, "0+075.00").ends_with(",Curve,50.000,50,,"), "{c}");
    assert!(row(&c, "0+125.00").ends_with(",Curve,50.000,60,,"), "{c}");
    // 0+150 is 21.46 m up the last tangent: N 71.460, E 100, due north.
    assert!(row(&c, "0+150.00").starts_with("0+150.00,71.460,100.000,") && row(&c, "0+150.00").ends_with(",Line,,60,,"), "{c}");
    assert!(matches!(r.rows[6][3], Cell::Num(b) if b.abs() < 1e-9), "due north");
    assert!(row(&c, "0+178.54").starts_with("0+178.54,100.000,100.000,"), "{c}");
    assert!(r.notes[0].contains("no superelevation"));
}

#[test]
fn alignment_station_rows_carry_superelevation() {
    let a = bend();
    let set = crate::superelevation::SuperelevationSettings::default();
    let (curves, _) = crate::superelevation::calculate(&a, &set);
    assert_eq!(curves.len(), 1);
    let r = alignment_stations(&a, Some((&curves, &set)), &Range { step: Some(25.0), ..Default::default() });
    // Off the curve's runs: normal crown both sides, −2 % (a fraction).
    let first = &r.rows[0];
    assert_eq!((first[7].clone(), first[8].clone()), (Cell::Num(-0.02), Cell::Num(-0.02)));
    // Mid-curve (0+075 is inside full super of a left curve): the outside
    // (right) lane rises to the left: right slope = −left slope = −e.
    let mid = &r.rows[3];
    let (Cell::Num(l), Cell::Num(rr)) = (&mid[7], &mid[8]) else { panic!("{mid:?}") };
    assert!((l + rr).abs() < 1e-9 && *l < -0.02 && (*l + curves[0].e_design / 100.0).abs() < 1e-9, "{l} {rr} {}", curves[0].e_design);
    assert!(r.notes.is_empty());
}

#[test]
fn profile_station_rows() {
    // FG rises 2 % from 100 over 0-100; EG is flat 99 over 0-50 only.
    let fg = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)]).unwrap();
    let eg = Profile::new(&[Pvi::new(0.0, 99.0), Pvi::new(50.0, 99.0)]).unwrap();
    let r = profile_stations(&line(), &[("FG".into(), fg), ("EG".into(), eg)], &Range { step: Some(25.0), ..Default::default() });
    assert_eq!(
        csv(&r),
        "Station,FG Elevation (m),FG Grade (%),EG Elevation (m),EG Grade (%)\n\
         0+000.00,100.000,2.000,99.000,0.000\n\
         0+025.00,100.500,2.000,99.000,0.000\n\
         0+050.00,101.000,2.000,99.000,0.000\n\
         0+075.00,101.500,2.000,,\n\
         0+100.00,102.000,2.000,,\n"
    );
    assert_eq!(r.header[1], ("Profiles".into(), "FG, EG".into()));
    // An expression on two profiles, a field typed with _ for its spaces.
    let mut t = Template::new("Diff", SourceKind::ProfileStations);
    t.columns = vec![ColumnDef::field("Station", "Station"), ColumnDef::expr("Diff", "FG_Elevation - [EG Elevation]").with_format(Format::Number, Some(2))];
    t.filters = vec![Filter { field: "Diff".into(), op: FilterOp::NotEmpty, value: String::new() }];
    assert_eq!(run(&t, &r, &meta(), None).report.to_csv(), "Station,Diff\n0+000.00,1.00\n0+025.00,1.50\n0+050.00,2.00\n");
}

/// A section at `station` on `line()` at grade 100: crown at 0, edges at
/// ±3.5 m 7 cm down, a TOP link each way and a 3.5 × 0.2 m pavement shape
/// on the right.
fn section(station: f64) -> CorridorSection {
    let placed = Placed {
        points: vec![("Crown".into(), 0.0, 0.0), ("ETW_L".into(), -3.5, -0.07), ("ETW_R".into(), 3.5, -0.07)],
        links: vec![(0, 1), (0, 2)],
        link_codes: vec![Some("Top".into()), None],
        shapes: vec![("Pave".into(), "Asphalt".into(), vec![(0.0, 0.0), (3.5, 0.0), (3.5, -0.2), (0.0, -0.2)])],
        ..Default::default()
    };
    // East-running: left is north.
    let world = vec![(Point::new(0.0, station), 100.0), (Point::new(3.5, station), 99.93), (Point::new(-3.5, station), 99.93)];
    CorridorSection { station, grade: 100.0, placed, world, gap_before: false }
}

#[test]
fn corridor_point_rows() {
    let secs = [section(0.0), section(10.0), section(20.0)];
    // Ground 99.5 north of the alignment, none south.
    let ground = |p: Point| (p.n >= 0.0).then_some(99.5);
    let r = corridor_points(&line(), &secs, Some(&ground), &Range { from: Some(5.0), ..Default::default() });
    assert_eq!(
        csv(&r),
        "Station,Code,Offset (m),Elevation (m),Northing (m),Easting (m),Ground (m),Cut/Fill (m)\n\
         0+010.00,ETW_L,-3.500,99.930,3.500,10.000,99.500,0.430\n\
         0+010.00,Crown,0.000,100.000,0.000,10.000,99.500,0.500\n\
         0+010.00,ETW_R,3.500,99.930,-3.500,10.000,,\n\
         0+020.00,ETW_L,-3.500,99.930,3.500,20.000,99.500,0.430\n\
         0+020.00,Crown,0.000,100.000,0.000,20.000,99.500,0.500\n\
         0+020.00,ETW_R,3.500,99.930,-3.500,20.000,,\n"
    );
}

#[test]
fn corridor_link_rows() {
    let r = corridor_links(&line(), &[section(0.0), section(20.0)], &Range { step: Some(15.0), ..Default::default() });
    // Links √(3.5² + 0.07²) = 3.501 m; the shape 3.5 × 0.2 = 0.7 m², 7.4 m round.
    assert_eq!(
        csv(&r),
        "Station,Kind,Code,Name,Area (m²),Length (m)\n\
         0+000.00,Link,Top,Crown - ETW_L,,3.501\n\
         0+000.00,Link,,Crown - ETW_R,,3.501\n\
         0+000.00,Shape,Asphalt,Pave,0.700,7.400\n\
         0+020.00,Link,Top,Crown - ETW_L,,3.501\n\
         0+020.00,Link,,Crown - ETW_R,,3.501\n\
         0+020.00,Shape,Asphalt,Pave,0.700,7.400\n"
    );
}

/// A flat (or `z(n, e)`) TIN over N −30…30, E −10…110.
fn flat(name: &str, z: impl Fn(f64, f64) -> f64) -> SurfaceData {
    let pts: Vec<(Point, f64)> = [(-30.0, -10.0), (30.0, -10.0), (30.0, 110.0), (-30.0, 110.0)].iter().map(|&(n, e)| (Point::new(n, e), z(n, e))).collect();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

#[test]
fn section_point_rows() {
    let a = line();
    let mut g = SampleLines::new("SL", "Main");
    g.inc_tangent = 50.0;
    g.left = 10.0;
    g.right = 10.0;
    let lines = g.lines(&a).unwrap();
    let eg = flat("EG", |_, _| 99.0);
    let r = section_points(&a, &lines, &[("EG", &eg.tin)], &Range { to: Some(60.0), ..Default::default() });
    let c = csv(&r);
    // Lines at 0 and 50 (100 is past TO); every point 99.0, from −10 to 10.
    let stations: std::collections::BTreeSet<&str> = c.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect();
    assert_eq!(stations.into_iter().collect::<Vec<_>>(), ["0+000.00", "0+050.00"]);
    for l in c.lines().skip(1) {
        let f: Vec<&str> = l.split(',').collect();
        assert_eq!((f[1], f[3]), ("EG", "99.000"), "{l}");
    }
    assert!(row(&c, "0+050.00,EG,-10.000,99.000").len() > 0);
    assert!(c.contains("0+050.00,EG,10.000,99.000"), "{c}");
}

#[test]
fn volume_and_mass_haul_rows() {
    let a = line();
    // End areas: cut 10 / fill 0 at 0, cut 20 / fill 5 at 20: (10 + 20)/2·20
    // = 300 cut, (0 + 5)/2·20 = 50 fill.
    let rows = crate::section::average_end_area(&[(0.0, 10.0, 0.0), (20.0, 20.0, 5.0)]);
    assert_eq!(
        csv(&volumes(&a, &rows, &Range::default())),
        "Station,Cut Area (m²),Fill Area (m²),Cut Volume (m³),Fill Volume (m³),Cumulative Cut (m³),Cumulative Fill (m³),Cumulative Net (m³)\n\
         0+000.00,10.000,0.000,0.000,0.000,0.000,0.000,0.000\n\
         0+020.00,20.000,5.000,300.000,50.000,300.000,50.000,-250.000\n"
    );
    // Swell 1.2, shrink 0.9: 360 − 45 = 315 at 0+020.
    let mh = crate::masshaul::mass_haul(&[(0.0, 0.0, 0.0), (20.0, 300.0, 50.0)], 1.2, 0.9, None).unwrap();
    assert_eq!(
        csv(&mass_haul(&a, &mh)),
        "Station,Cut Volume (m³),Fill Volume (m³),Adjusted Cut (m³),Adjusted Fill (m³),Mass Ordinate (m³)\n\
         0+000.00,0.000,0.000,0.000,0.000,0.000\n\
         0+020.00,300.000,50.000,360.000,45.000,315.000\n"
    );
}

fn cogo(number: u32, n: f64, e: f64, z: Option<f64>, desc: &str) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None }
}

fn store() -> PointStore {
    PointStore {
        points: vec![cogo(1, -2.0, 30.0, Some(10.0), "TREE 5"), cogo(2, 5.0, 40.0, Some(11.0), "MH"), cogo(3, 50.0, 200.0, None, "")],
        groups: vec![PointGroup { name: "Trees".into(), points: vec![1], ..Default::default() }],
        ..Default::default()
    }
}

#[test]
fn point_rows() {
    let s = store();
    let keys = vec![DescKey { code: "TREE*".into(), full: Some("Tree $1".into()), ..Default::default() }];
    let pts: Vec<&CogoPoint> = s.points.iter().collect();
    // East-running: point 1 is 2 m south (right, +2) at station 30; point 2
    // 5 m north (left, −5) at 40; point 3 lies past the end (no station).
    assert_eq!(
        csv(&points(&s, &keys, &pts, Some(&line()))),
        "Point,Name,Northing (m),Easting (m),Elevation (m),Raw Description,Full Description,Groups,Station,Offset (m)\n\
         1,,-2.000,30.000,10.000,TREE 5,Tree 5,Trees,0+030.00,2.000\n\
         2,,5.000,40.000,11.000,MH,MH,,0+040.00,-5.000\n\
         3,,50.000,200.000,,,,,,\n"
    );
}

#[test]
fn surface_rows() {
    // A 60 × 120 m plane rising 1 m per metre north: 3D area √2 times the plan.
    let r = surfaces(&[flat("Ramp", |n, _| n), flat("EG", |_, _| 99.0)]);
    assert_eq!(
        csv(&r),
        "Name,Kind,Description,Points,Triangles,Minimum Elevation (m),Maximum Elevation (m),Mean Elevation (m),2D Area (m²),3D Area (m²)\n\
         Ramp,TIN,,4,2,-30.000,30.000,0.000,7200.000,10182.338\n\
         EG,TIN,,4,2,99.000,99.000,99.000,7200.000,7200.000\n"
    );
}

#[test]
fn alignment_profile_and_corridor_rows() {
    assert_eq!(
        csv(&alignments(&[(bend(), 2), (line(), 0)])),
        "Name,Kind,Description,Start Station,End Station,Length (m),Elements,Lines,Curves,Spirals,Minimum Radius (m),Profiles\n\
         Bend,Centerline,,0+000.00,0+178.54,178.540,3,2,1,0,50.000,2\n\
         Main,Centerline,,0+000.00,0+100.00,100.000,1,1,0,0,,0\n"
    );
    let a = line();
    let fg = ProfileData { name: "FG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(40.0, 99.0), Pvi::new(100.0, 102.0)], ..Default::default() };
    // Grades −2.5 % then +5 %: the steepest is +5 %.
    assert_eq!(
        csv(&profiles(&[(&a, &fg)])),
        "Alignment,Profile,Kind,Surface,Start Station,End Station,Length (m),PVIs,Minimum Elevation (m),Maximum Elevation (m),Steepest Grade (%)\n\
         Main,FG,Layout,,0+000.00,0+100.00,100.000,3,99.000,102.000,5.000\n"
    );
    let c = CorridorData {
        name: "Main road".into(),
        alignment: "Main".into(),
        profile: "FG".into(),
        assembly: "Basic Road".into(),
        surface: Some("EG".into()),
        start: Some(10.0),
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    assert_eq!(
        csv(&corridors(&[(&c, Some(&a))])),
        "Name,Alignment,Profile,Assembly,Target Surface,Start Station,End Station,Length (m),Regions,Assemblies,Frequency (m)\n\
         Main road,Main,FG,Basic Road,EG,0+010.00,0+100.00,90.000,1,Basic Road,10.000\n"
    );
}

// ── Loading from a synthetic project ────────────────────────────────────

/// "Main" east 0-100 with FG (100 → 102) and EG (flat 99) profiles, an EG
/// surface flat at 99, a Basic Road corridor on FG targeting EG, sample
/// lines every 20 m, and three points.
fn project(tag: &str) -> (TempDir, Project) {
    let t = TempDir::new(tag);
    let p = Project::new("P", t.path());
    p.copy_library_assembly(&t.join("no-library"), "Basic Road").unwrap();
    p.save_alignment(&line_data("Main", 100.0)).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 102.0)], ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "EG".into(), alignment: "Main".into(), pvis: vec![Pvi::new(0.0, 99.0), Pvi::new(100.0, 99.0)], ..Default::default() }).unwrap();
    crate::project::write_json(&p.surface_path("EG"), &flat("EG", |_, _| 99.0)).unwrap();
    let c = CorridorData {
        name: "Main".into(),
        alignment: "Main".into(),
        profile: "FG".into(),
        assembly: "Basic Road".into(),
        surface: Some("EG".into()),
        start: None,
        end: None,
        frequency: 10.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: Default::default(),
        curve_frequency: None,
    };
    crate::project::write_json(&p.corridor_path("Main"), &c).unwrap();
    let mut g = SampleLines::new("SL", "Main");
    g.inc_tangent = 20.0;
    p.save_sample_group(&g).unwrap();
    crate::project::write_json(&p.dir.join("points.json"), &store()).unwrap();
    (t, p)
}

#[test]
fn every_source_loads_from_a_project() {
    let (_t, p) = project("rc-load");
    let none = Params::default();
    let at = |set: &RowSet, f: &str, k: usize| set.rows[k][set.field(f).unwrap()].clone();
    let n = |c: Cell| match c {
        Cell::Num(v) => v,
        other => panic!("{other:?}"),
    };

    let s = load(&p, SourceKind::AlignmentStations, &none).unwrap();
    assert_eq!(s.rows.len(), 11, "every 10 m, 0 to 100");
    // A range wholly past the alignment is refused (no silent empty table).
    for k in [SourceKind::AlignmentStations, SourceKind::ProfileStations, SourceKind::CorridorPoints, SourceKind::CorridorLinks, SourceKind::SectionPoints, SourceKind::SampleVolumes] {
        let e = load(&p, k, &Params { from: Some(150.0), to: Some(200.0), ..none.clone() }).unwrap_err();
        assert!(e.contains("lie outside Main") && e.contains("0+100"), "{k:?}: {e}");
    }

    let s = load(&p, SourceKind::ProfileStations, &Params { step: Some(50.0), ..none.clone() }).unwrap();
    assert_eq!(s.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Station", "EG Elevation", "EG Grade", "FG Elevation", "FG Grade"]);
    assert_eq!(n(at(&s, "FG Elevation", 1)), 101.0);

    // Corridor points: the crown sits on FG (100 at 0+000), 1 m over EG.
    let s = load(&p, SourceKind::CorridorPoints, &Params { to: Some(0.0), ..none.clone() }).unwrap();
    let crown = s.rows.iter().position(|r| r[2] == Cell::Num(0.0)).expect("a point on the baseline");
    assert!((n(at(&s, "Elevation", crown)) - 100.0).abs() < 1e-9);
    assert!((n(at(&s, "Ground", crown)) - 99.0).abs() < 1e-9 && (n(at(&s, "Cut/Fill", crown)) - 1.0).abs() < 1e-9);
    assert!(s.rows.iter().all(|r| r[0] == Cell::Num(0.0)));
    assert_eq!(s.header[0], ("Corridor".into(), "Main".into()));

    let s = load(&p, SourceKind::CorridorLinks, &Params { to: Some(0.0), ..none.clone() }).unwrap();
    assert!(s.rows.iter().any(|r| r[1] == Cell::Text("Link".into())));

    let s = load(&p, SourceKind::SectionPoints, &none).unwrap();
    assert!(s.rows.iter().all(|r| r[1] == Cell::Text("EG".into()) && r[3] == Cell::Num(99.0)));
    assert_eq!(s.rows.iter().filter(|r| r[2] == Cell::Num(-20.0)).count(), 6, "a line every 20 m, 20 m each side");

    // Earthwork: the road sits up on fill all along; no cut.
    let s = load(&p, SourceKind::SampleVolumes, &none).unwrap();
    assert_eq!(s.rows.len(), 6);
    assert!(s.rows.iter().all(|r| r[1] == Cell::Num(0.0)), "no cut");
    assert!(n(at(&s, "Cumulative Fill", 5)) > 0.0 && n(at(&s, "Cumulative Net", 5)) > 0.0, "net is fill − cut");
    let s = load(&p, SourceKind::MassHaul, &Params { swell: Some(1.25), ..none.clone() }).unwrap();
    assert!(n(at(&s, "Mass Ordinate", 5)) < 0.0, "all fill: borrow");

    let s = load(&p, SourceKind::Points, &Params { group: Some("Trees".into()), alignment: Some("Main".into()), ..none.clone() }).unwrap();
    assert_eq!(s.rows.len(), 1);
    assert_eq!(at(&s, "Station", 0), Cell::Num(30.0));
    assert_eq!(s.header[0], ("Points".into(), "Trees".into()));

    assert_eq!(load(&p, SourceKind::Surfaces, &none).unwrap().rows.len(), 1);
    assert_eq!(at(&load(&p, SourceKind::Alignments, &none).unwrap(), "Profiles", 0), Cell::Num(2.0));
    assert_eq!(load(&p, SourceKind::Profiles, &none).unwrap().rows.len(), 2);
    assert_eq!(at(&load(&p, SourceKind::Corridors, &none).unwrap(), "Target Surface", 0), Cell::Text("EG".into()));
    let s = load(&p, SourceKind::CurbReturns, &none).unwrap();
    assert!(s.rows.is_empty() && s.notes[0].contains("no intersections"));

    // Refusals name what is missing.
    assert!(load(&p, SourceKind::CorridorPoints, &Params { object: Some("Nope".into()), ..none.clone() }).unwrap_err().contains("No corridor 'Nope'"));
    assert!(load(&p, SourceKind::CorridorPoints, &Params { surface: Some("Rock".into()), ..none.clone() }).unwrap_err().contains("No surface 'Rock'"));
    assert!(load(&p, SourceKind::SampleVolumes, &Params { group: Some("X".into()), ..none.clone() }).unwrap_err().contains("no sample line group 'X'"));
}

#[test]
fn curb_return_rows_come_from_the_intersections() {
    let (_t, p) = project("rc-curb");
    // A second road north along E 50 crossing Main at its 0+050, with a
    // corridor of its own.
    let pis = [Pi::new(Point::new(-50.0, 50.0), None), Pi::new(Point::new(50.0, 50.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Side".into(), pvis: vec![Pvi::new(0.0, 101.0), Pvi::new(100.0, 101.0)], ..Default::default() }).unwrap();
    let mut c = p.corridor_stored("Main").unwrap();
    c.name = "Side".into();
    c.alignment = "Side".into();
    crate::project::write_json(&p.corridor_path("Side"), &c).unwrap();
    p.create_intersection(&crate::intersection::IntersectionRequest { primary: "Main".into(), secondary: "Side".into(), primary_profile: Some("FG".into()), radius: 10.0, ..Default::default() }).unwrap();
    let s = load(&p, SourceKind::CurbReturns, &Params::default()).unwrap();
    assert_eq!(s.rows.len(), 4);
    for r in &s.rows {
        assert_eq!((r[0].clone(), r[1].clone(), r[2].clone(), r[5].clone()), ("Intersection".into(), "Intersection 1".into(), "Main × Side".into(), Cell::Num(10.0)));
        // A quarter circle of 10 m: 5π long.
        let Cell::Num(len) = r[8] else { panic!("{r:?}") };
        assert!((len - 5.0 * std::f64::consts::PI).abs() < 1e-6, "{len}");
        assert!(matches!(r[11], Cell::Num(_)) && matches!(r[14], Cell::Num(_)), "both ends have an elevation: {r:?}");
    }
}

#[test]
fn a_saved_template_runs_from_the_project() {
    let (_t, p) = project("rc-saved");
    write_examples_once(&p.dir).unwrap();
    let (name, _, r) = run_saved(&p, "example_-_fg_vs_eg_every_10_m", &meta()).unwrap();
    assert_eq!(name, "Example - FG vs EG every 10 m");
    // FG 100 → 102 over EG 99: fill 1.0 at 0+000 to 3.0 at 0+100.
    let c = r.to_csv();
    assert!(c.starts_with("Station,FG (m),EG (m),Cut/Fill (m),Side,FG Grade (%)\n0+000.00,100.000,99.000,1.000,Fill,2.000\n"), "{c}");
    assert!(c.contains("\nTotal,,,3.000,,\n"), "the total is the largest cut/fill: {c}");
    assert_eq!(r.header[1], ("Template".into(), name));
    let (_, _, r) = run_saved(&p, "Example - Corridor top width", &meta()).unwrap();
    assert!(r.groups.len() == 11 && r.groups[0].name.as_deref() == Some("Station: 0+000.00"), "{:?}", r.groups.first());
    // A template whose source does not load says why.
    assert!(run_saved(&p, "Example - Earthwork by station", &meta()).is_ok());
    let mut bad = Template::new("Bad", SourceKind::Points);
    bad.columns = vec![ColumnDef::expr("X", "Nope * 2")];
    save_template(&p.dir, "Bad", &bad).unwrap();
    assert_eq!(run_saved(&p, "Bad", &meta()).unwrap_err(), "Template 'Bad': column 1 'X': no field or earlier column 'Nope'");
}

#[test]
fn feature_line_grading_and_parcel_rows() {
    use crate::featgrade::{FeatGrading, GradeSide, Target};
    use crate::parcel::geom::Seg;
    let (_t, p) = project("rc-sites");
    let at = |set: &RowSet, f: &str, k: usize| set.rows[k][set.field(f).unwrap()].clone();
    let none = Params::default();
    // A 20 x 20 pad 1 m over EG (99), an elevation point mid first side.
    let mut fl = crate::featureline::FeatureLine::new("Pad", vec![[0.0, 10.0, 100.0], [0.0, 30.0, 100.0], [20.0, 30.0, 100.0], [20.0, 10.0, 100.0]], true).unwrap();
    fl.insert_elevation_point(10.0, Some(100.5)).unwrap();
    crate::featureline::save(&p.dir, &fl).unwrap();
    let s = load(&p, SourceKind::FeatureLineVertices, &none).unwrap();
    // 4 PIs + 1 elevation point + the first PI again at the end.
    assert_eq!(s.rows.len(), 6);
    assert_eq!(at(&s, "Kind", 1), Cell::Text("Elevation point".into()));
    assert_eq!(at(&s, "Station", 1), Cell::Num(10.0));
    assert_eq!(at(&s, "X (Easting)", 1), Cell::Num(20.0));
    assert_eq!(at(&s, "Grade", 0), Cell::Num(0.05));
    assert_eq!(at(&s, "Grade", 5), Cell::Empty);
    let g = |name: &str, target: Target, surface: Option<&str>| FeatGrading {
        name: name.into(),
        feature_line: "Pad".into(),
        side: GradeSide::Left,
        target,
        surface: surface.map(str::to_owned),
        step: 5.0,
        max_dist: 50.0,
        infill: false,
        cut_factor: 1.0,
        fill_factor: 1.2,
    };
    crate::featgrade::save(&p.dir, &g("G1", Target::Surface { cut: 2.0, fill: 2.0 }, Some("EG"))).unwrap();
    crate::featgrade::save(&p.dir, &g("G2", Target::Distance { distance: 3.0, grade: -0.02 }, None)).unwrap();
    let s = load(&p, SourceKind::FeatureGradings, &none).unwrap();
    assert_eq!(s.rows.len(), 2);
    assert_eq!(at(&s, "Criteria", 0), Cell::Text("to surface at 2:1 cut, 2:1 fill".into()));
    let Cell::Num(fill) = at(&s, "Fill", 0) else { panic!("{:?}", s.rows[0]) };
    assert!(fill > 0.0, "{fill}");
    assert_eq!(at(&s, "Problem", 1), Cell::Text("no ground surface".into()));
    // Parcels: two 20 x 30 lots, one with a curved back.
    let mut site = crate::parcel::Site::new("Las Flores");
    let rect = |x0: f64| -> Vec<Seg> {
        let q = [[x0, 0.0], [x0 + 20.0, 0.0], [x0 + 20.0, 30.0], [x0, 30.0]];
        (0..4).map(|i| Seg::line(q[i], q[(i + 1) % 4])).collect()
    };
    site.add_segments(&rect(0.0));
    let mut b = rect(20.0);
    b[2] = Seg::arc([40.0, 30.0], [20.0, 30.0], 1.0);
    site.add_segments(&b);
    site.resolve();
    crate::parcel::save(&p.dir, &site).unwrap();
    let s = load(&p, SourceKind::Parcels, &none).unwrap();
    assert_eq!(s.rows.len(), 2);
    assert_eq!(at(&s, "Area", 0), Cell::Num(600.0));
    let Cell::Num(a2) = at(&s, "Area", 1) else { panic!() };
    assert!((a2 - (600.0 + std::f64::consts::PI * 50.0)).abs() < 1e-6);
    assert_eq!(at(&s, "Name", 0), Cell::Text("Lot 1".into()));
    let s = load(&p, SourceKind::ParcelSegments, &none).unwrap();
    assert_eq!(s.rows.len(), 8);
    assert!(s.rows.iter().any(|r| r[3] == Cell::Text("Curve".into()) && r[6] == Cell::Num(10.0)));
    for k in [SourceKind::FeatureLineVertices, SourceKind::FeatureGradings, SourceKind::Parcels, SourceKind::ParcelSegments] {
        assert!(!fields_of(k).is_empty(), "{k:?}");
    }
}
