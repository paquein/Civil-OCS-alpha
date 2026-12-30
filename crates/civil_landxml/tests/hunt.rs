// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 7 (#1820): LandXML export → import round trips, and damaged files.
//!
//! Each case exports a document, reads it back and checks the geometry to
//! 1e-6. The first export is then repeated from what was read: with the same
//! timestamp the two documents must be the same text. The damaged files must
//! be refused with a message or skipped with a warning, never a panic.

use std::f64::consts::PI;

use civil_engine::alignment::build::{from_pis, same_geometry, Pi};
use civil_engine::alignment::data::{DesignSpeed, ElementData, StaEquationData};
use civil_engine::alignment::{Alignment, AlignmentData, AlignmentKind};
use civil_engine::points::{CogoPoint, PointGroup, PointStore};
use civil_engine::profile::{ProfileData, Pvi, Source, VCurve};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use civil_landxml::write::{write_all, Extras, Stamp};
use civil_landxml::LandXml;

const TOL: f64 = 1e-6;

fn stamp() -> Stamp {
    Stamp { date: "2026-11-03".into(), time: "12:00:00".into() }
}

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= TOL, "{what}: {a} != {b}");
}

/// Two exports of the same data must be the same document. Report the first
/// differing line, not two multi-megabyte strings.
fn assert_same_document(a: &str, b: &str) {
    if a == b {
        return;
    }
    let (la, lb): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    for (i, (x, y)) in la.iter().zip(&lb).enumerate() {
        if x != y {
            panic!("documents differ at line {}:\n  first:  {x}\n  second: {y}", i + 1);
        }
    }
    let n = lb.len().min(la.len());
    panic!(
        "documents differ after {n} lines: {} vs {} lines\n  first tail:  {:?}\n  second tail: {:?}",
        la.len(),
        lb.len(),
        &la[n..(n + 5).min(la.len())],
        &lb[n..(n + 5).min(lb.len())]
    );
}

fn read(xml: &str) -> LandXml {
    match civil_landxml::parse(xml) {
        Ok(x) => {
            assert!(x.warnings.is_empty(), "warnings: {:?}\n{xml}", x.warnings);
            x
        }
        Err(e) => panic!("{e}\n{xml}"),
    }
}

/// The same document, written again from what was read. `profiles`, `points`
/// and `surfaces` are passed back exactly as the parsed document holds them,
/// with the same stamp, so a faithful reader gives the same bytes.
fn reexport(project: &str, x: &LandXml, profiles: &[ProfileData], points: Option<&PointStore>, surfaces: &[SurfaceData]) -> String {
    let alignments: Vec<Alignment> = x.alignments.iter().map(|d| Alignment::new(d).unwrap()).collect();
    let extras = Extras { points, profiles, surfaces, coord_system: x.coord_system.as_ref() };
    write_all(project, &alignments, &extras, &stamp())
}

fn assert_same_alignment(a: &Alignment, b: &Alignment) {
    let name = a.name.clone().unwrap_or_default();
    // The writer names an unnamed alignment "Alignment", so compare what the
    // file holds rather than the Option.
    assert_eq!(a.name.clone().unwrap_or_else(|| "Alignment".into()), b.name.clone().unwrap_or_else(|| "Alignment".into()), "{name}: name");
    assert_eq!(a.desc, b.desc, "{name}: desc");
    close(a.length, b.length, &format!("{name}: length"));
    close(a.sta_start, b.sta_start, &format!("{name}: staStart"));
    close(a.start.n, b.start.n, &format!("{name}: start.n"));
    close(a.start.e, b.start.e, &format!("{name}: start.e"));
    assert_eq!(a.kind, b.kind, "{name}: kind");
    assert_eq!(a.elements.len(), b.elements.len(), "{name}: element count");
    for (x, y) in a.elements.iter().zip(&b.elements) {
        assert_eq!(x.type_name(), y.type_name(), "{name}: element type");
        assert_eq!(x.start(), y.start(), "{name}: element start");
        close(x.sta_start(), y.sta_start(), &format!("{name}: element staStart"));
        close(x.length(), y.length(), &format!("{name}: element length"));
    }
    assert_eq!(a.station_equations.len(), b.station_equations.len(), "{name}: equation count");
    for (x, y) in a.station_equations.iter().zip(&b.station_equations) {
        close(x.sta_back, y.sta_back, &format!("{name}: staBack"));
        close(x.sta_ahead, y.sta_ahead, &format!("{name}: staAhead"));
        close(x.sta_internal, y.sta_internal, &format!("{name}: staInternal"));
        assert_eq!(x.desc, y.desc, "{name}: equation desc");
    }
    assert_eq!(a.design_speeds.len(), b.design_speeds.len(), "{name}: speed count");
    for (&(xa, xv), &(ya, yv)) in a.design_speeds.iter().zip(&b.design_speeds) {
        close(a.internal_to_station(xa), b.internal_to_station(ya), &format!("{name}: speed station"));
        close(xv, yv, &format!("{name}: speed"));
    }
    assert!(same_geometry(a, b, TOL), "{name}: sampled geometry");
}

fn assert_same_profile(a: &ProfileData, b: &ProfileData) {
    let name = &a.name;
    assert_eq!(a.alignment, b.alignment, "{name}: alignment");
    assert_eq!(a.desc, b.desc, "{name}: desc");
    assert_eq!(a.source, b.source, "{name}: source");
    assert_eq!(a.pvis.len(), b.pvis.len(), "{name}: PVI count");
    for (x, y) in a.pvis.iter().zip(&b.pvis) {
        close(x.station, y.station, &format!("{name}: PVI station"));
        close(x.elevation, y.elevation, &format!("{name}: PVI elevation"));
        assert_eq!(x.curve.map(|c| std::mem::discriminant(&c)), y.curve.map(|c| std::mem::discriminant(&c)), "{name}: curve kind");
    }
    assert_eq!(a.gaps.len(), b.gaps.len(), "{name}: gap count");
    for (x, y) in a.gaps.iter().zip(&b.gaps) {
        close(x[0], y[0], &format!("{name}: gap start"));
        close(x[1], y[1], &format!("{name}: gap end"));
    }
    // Every station from the first PVI to the last: same elevation, or both
    // off the profile (in a gap).
    let (pa, pb) = (a.profile().unwrap(), b.profile().unwrap());
    let (first, last) = (a.pvis[0].station, a.pvis[a.pvis.len() - 1].station);
    let mut s = first;
    while s <= last {
        match (pa.elevation_at(s), pb.elevation_at(s)) {
            (Some(x), Some(y)) => close(x, y, &format!("{name}: elevation at {s}")),
            (None, None) => {}
            (x, y) => panic!("{name}: station {s}: {x:?} vs {y:?}"),
        }
        s += 0.5;
    }
}

#[test]
fn alignment_families_round_trip() {
    let mut cases = Vec::new();
    // A line.
    cases.push(
        Alignment::new(&AlignmentData {
            name: Some("Line".into()),
            desc: Some("A straight run".into()),
            coord_geom: from_pis(&[Pi::new(p(1000.0, 500.0), None), Pi::new(p(1000.0, 900.0), None)]).unwrap(),
            ..Default::default()
        })
        .unwrap(),
    );
    // A simple curve between two tangents.
    cases.push(
        Alignment::new(&AlignmentData {
            name: Some("Curve".into()),
            coord_geom: from_pis(&[Pi::new(p(1000.0, 500.0), None), Pi::new(p(1600.0, 500.0), Some(250.0)), Pi::new(p(1900.0, 1100.0), None)]).unwrap(),
            ..Default::default()
        })
        .unwrap(),
    );
    // Spirals of different lengths either side of a curve, with escaping
    // names and descriptions.
    cases.push(
        Alignment::new(&AlignmentData {
            name: Some("Ramp \"B\" & <C>".into()),
            desc: Some("Built 'by' hand".into()),
            sta_start: Some(2500.0),
            coord_geom: from_pis(&[
                Pi::new(p(1000.0, 500.0), None),
                Pi { spiral_in: 80.0, spiral_out: 30.0, ..Pi::new(p(1600.0, 500.0), Some(250.0)) },
                Pi { spiral_in: 40.0, spiral_out: 55.0, ..Pi::new(p(1900.0, 1100.0), Some(400.0)) },
                Pi::new(p(2400.0, 1150.0), None),
            ])
            .unwrap(),
            kind: Some(AlignmentKind::CurbReturn),
            ..Default::default()
        })
        .unwrap(),
    );
    // A compound pair and a reverse pair (no tangent between the curves).
    let deg = |x: f64| x.to_radians();
    for (name, d1, d2, r1, r2) in [("Compound", deg(30.0), deg(25.0), 200.0, 300.0), ("Reverse", deg(30.0), -deg(20.0), 200.0, 250.0)] {
        let pi1 = p(1000.0, 500.0);
        let t1 = r1 * (d1.abs() / 2.0).tan();
        let t2 = r2 * (d2.abs() / 2.0).tan();
        let pi2 = pi1.polar(d1, t1 + t2);
        let pis = [
            Pi::new(pi1.polar(PI, t1 + 2000.0), None),
            Pi::new(pi1, Some(r1)),
            Pi::new(pi2, Some(r2)),
            Pi::new(pi2.polar(d1 + d2, t2 + 2000.0), None),
        ];
        cases.push(Alignment::new(&AlignmentData { name: Some(name.into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap());
    }
    // Station equations, design speeds and an alignment type, on a 400 m line.
    cases.push(
        Alignment::new(&AlignmentData {
            name: Some("Equations".into()),
            sta_start: Some(0.0),
            coord_geom: from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 400.0), None)]).unwrap(),
            sta_equations: vec![
                StaEquationData { sta_back: 100.0, sta_ahead: 1000.0, sta_internal: Some(100.0), desc: Some("CNTRL 2".into()) },
                StaEquationData { sta_back: 250.0, sta_ahead: 1250.0, sta_internal: Some(250.0), desc: None },
            ],
            design_speeds: vec![DesignSpeed { station: 50.0, speed_kmh: 50.0 }, DesignSpeed { station: 1100.0, speed_kmh: 40.0 }],
            kind: Some(AlignmentKind::Rail),
            ..Default::default()
        })
        .unwrap(),
    );

    let xml = write_all("Hunt", &cases, &Extras::default(), &stamp());
    let x = read(&xml);
    assert_eq!(x.alignments.len(), cases.len());
    let back: Vec<Alignment> = x.alignments.iter().map(|d| Alignment::new(d).unwrap()).collect();
    for (a, b) in cases.iter().zip(&back) {
        assert_same_alignment(a, b);
    }
    // A second export is the same document.
    assert_same_document(&xml, &reexport("Hunt", &x, &[], None, &[]));
}

fn layout(name: &str, pvis: Vec<Pvi>) -> ProfileData {
    ProfileData { name: name.into(), alignment: "CL".into(), desc: None, source: Source::Layout, pvis, gaps: vec![], offset_of: None, superimposed_of: None }
}

#[test]
fn profile_curve_kinds_round_trip() {
    let alignment = Alignment::new(&AlignmentData {
        name: Some("CL".into()),
        coord_geom: from_pis(&[Pi::new(p(0.0, 0.0), None), Pi::new(p(0.0, 1000.0), None)]).unwrap(),
        ..Default::default()
    })
    .unwrap();
    let profiles = vec![
        layout(
            "Parabola by length",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Parabola { length: Some(120.0), k: None }) },
                Pvi::new(400.0, 100.0),
            ],
        ),
        layout(
            "Parabola by K",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Parabola { length: None, k: Some(35.0) }) },
                Pvi::new(400.0, 100.0),
            ],
        ),
        layout(
            "Circular by radius",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Circular { length: None, radius: Some(2000.0) }) },
                Pvi::new(400.0, 100.0),
            ],
        ),
        layout(
            "Circular by length",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 200.0, elevation: 104.0, curve: Some(VCurve::Circular { length: Some(120.0), radius: None }) },
                Pvi::new(400.0, 100.0),
            ],
        ),
        layout(
            "Unsymmetric",
            vec![
                Pvi::new(0.0, 100.0),
                Pvi { station: 300.0, elevation: 103.0, curve: Some(VCurve::Unsymmetric { length_in: 40.0, length_out: 60.0 }) },
                Pvi::new(600.0, 100.0),
            ],
        ),
        ProfileData {
            name: "Surface profile".into(),
            alignment: "CL".into(),
            desc: Some("EG at the ditch".into()),
            source: Source::Surface { surface: "Existing Ground & <EG>".into(), offset: -7.5 },
            pvis: [0.0, 10.0, 20.0, 30.0, 40.0, 50.0].iter().enumerate().map(|(i, &s)| Pvi::new(s, 100.0 + i as f64 * 0.1)).collect(),
            gaps: vec![[10.0, 20.0], [30.0, 40.0]],
            offset_of: None,
            superimposed_of: None,
        },
    ];
    // Every profile builds before it is exported.
    for prof in &profiles {
        prof.profile().unwrap();
    }
    let xml = write_all("Hunt", std::slice::from_ref(&alignment), &Extras { profiles: &profiles, ..Default::default() }, &stamp());
    let x = read(&xml);
    assert_eq!(x.profiles.len(), profiles.len(), "{:?}", x.warnings);
    for (a, name) in profiles.iter().zip(["Parabola by length", "Parabola by K", "Circular by radius", "Circular by length", "Unsymmetric", "Surface profile"]) {
        let b = x.profiles.iter().find(|q| q.name == name).unwrap_or_else(|| panic!("no '{name}'"));
        assert_same_profile(a, b);
    }
    assert_same_document(&xml, &reexport("Hunt", &x, &x.profiles, None, &[]));
}

#[test]
fn cogo_points_and_groups_round_trip() {
    let mut store = PointStore::default();
    let pts = vec![
        CogoPoint { number: 1, name: None, northing: 0.0, easting: 0.0, elevation: Some(10.0), desc: "EP".into(), layer: None },
        CogoPoint { number: 2, name: None, northing: 0.0, easting: 10.0, elevation: Some(10.0), desc: String::new(), layer: None },
        CogoPoint { number: 3, name: None, northing: 10.0, easting: 0.0, elevation: Some(20.0), desc: "CL & <x>".into(), layer: None },
        CogoPoint { number: 4, name: None, northing: 10.0, easting: 10.0, elevation: None, desc: String::new(), layer: None },
    ];
    store.add(pts, Some("Topo"));
    store.add(vec![CogoPoint { number: 5, name: None, northing: 5.0, easting: 5.0, elevation: Some(15.5), desc: "Ditch".into(), layer: None }], Some("Misc"));
    let xml = write_all("Hunt", &[], &Extras { points: Some(&store), ..Default::default() }, &stamp());
    let x = read(&xml);
    assert_eq!(x.points.len(), store.points.len());
    for (a, b) in store.points.iter().zip(&x.points) {
        assert_eq!(a.number, b.number, "point number");
        assert_eq!(a.name, b.name, "point name");
        close(a.northing, b.northing, &format!("point {} northing", a.number));
        close(a.easting, b.easting, &format!("point {} easting", a.number));
        assert_eq!(a.elevation.is_some(), b.elevation.is_some(), "point {} elevation", a.number);
        if let (Some(x), Some(y)) = (a.elevation, b.elevation) {
            close(x, y, &format!("point {} elevation", a.number));
        }
        assert_eq!(a.desc, b.desc, "point {} desc", a.number);
    }
    let groups: Vec<&PointGroup> = store.groups.iter().filter(|g| !g.is_all_points()).collect();
    assert_eq!(groups.len(), x.point_groups.len());
    for g in groups {
        let want: Vec<String> = store.members(&g.name).unwrap().iter().map(|n| n.to_string()).collect();
        let got = x.point_groups.iter().find(|(name, _)| name == &g.name).unwrap_or_else(|| panic!("no group '{}'", g.name));
        assert_eq!(got.1, want, "group '{}' members", g.name);
    }
    // A second export from the parsed points and groups is the same text.
    let mut back = PointStore { points: x.points.clone(), ..Default::default() };
    for (name, refs) in &x.point_groups {
        let numbers: Vec<u32> = refs.iter().filter_map(|r| x.points.iter().find(|q| q.number.to_string() == *r).map(|q| q.number)).collect();
        back.groups.push(PointGroup { name: name.clone(), points: numbers, ..Default::default() });
    }
    assert_same_document(&xml, &write_all("Hunt", &[], &Extras { points: Some(&back), ..Default::default() }, &stamp()));
}

#[test]
fn surfaces_round_trip() {
    let surf = SurfaceData {
        name: "EG & <Top>".into(),
        desc: Some("Existing ground".into()),
        definition: Definition::Tin,
        style: Default::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin: Tin {
            vertices: vec![[0.0, 0.0, 10.0], [0.0, 10.0, 10.0], [10.0, 0.0, 20.0], [10.0, 10.0, 20.0], [5.0, 5.0, 15.0]],
            triangles: vec![[0, 1, 2], [1, 3, 2], [2, 4, 3]],
        },
    };
    // Triangles counter-clockwise in plan, as the writer expects.
    let xml = write_all("Hunt", &[], &Extras { surfaces: std::slice::from_ref(&surf), ..Default::default() }, &stamp());
    let x = read(&xml);
    assert_eq!(x.surfaces.len(), 1);
    let s = &x.surfaces[0];
    assert_eq!((s.name.as_str(), s.desc.as_deref()), (surf.name.as_str(), surf.desc.as_deref()));
    assert_eq!(s.tin.vertices, surf.tin.vertices);
    assert_eq!(s.tin.triangles, surf.tin.triangles);
    assert_same_document(&xml, &reexport("Hunt", &x, &[], None, &x.surfaces));
}

/// Copy the parts of a project folder the export reads, never touching the
/// original.
fn copy_project(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for f in ["project.json", "points.json"] {
        if from.join(f).is_file() {
            std::fs::copy(from.join(f), to.join(f)).unwrap();
        }
    }
    for dir in ["align", "profile", "surface"] {
        if !from.join(dir).is_dir() {
            continue;
        }
        for e in std::fs::read_dir(from.join(dir)).unwrap() {
            let e = e.unwrap();
            let target = to.join(dir).join(e.file_name());
            if e.file_type().unwrap().is_dir() {
                std::fs::create_dir_all(&target).unwrap();
                for f in std::fs::read_dir(e.path()).unwrap() {
                    let f = f.unwrap();
                    if f.file_type().unwrap().is_file() {
                        std::fs::copy(f.path(), target.join(f.file_name())).unwrap();
                    }
                }
            } else {
                std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                std::fs::copy(e.path(), target).unwrap();
            }
        }
    }
}

/// The triangles as plain index sets: the reader turns faces counter-clockwise,
/// so a clockwise face in the source comes back with two corners swapped.
fn triangle_set(t: &[[u32; 3]]) -> Vec<[u32; 3]> {
    let mut v: Vec<[u32; 3]> = t.iter().map(|x| { let mut y = *x; y.sort_unstable(); y }).collect();
    v.sort_unstable();
    v
}

/// The user's real Cad_Test project (a copy of it): every alignment,
/// profile, point and surface exported, read back and compared, then
/// exported again.
#[test]
fn real_cad_test_copy_round_trips() {
    let source = std::env::var_os("CIVIL_CAD_TEST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("CivilProjects/Cad_Test"));
    if !source.join("project.json").is_file() {
        eprintln!("skipping: no Cad_Test project at {}", source.display());
        return;
    }
    let copy = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("hunt-cad-test/Cad_Test");
    let _ = std::fs::remove_dir_all(copy.parent().unwrap());
    copy_project(&source, &copy);
    let project = civil_engine::project::Project::new("Cad_Test", &copy);
    let aligns: Vec<Alignment> = project.alignments().iter().map(|d| Alignment::new(d).unwrap()).collect();
    let profiles: Vec<ProfileData> = aligns.iter().flat_map(|a| project.profiles(a.name.as_deref().unwrap())).collect();
    let store = project.points().unwrap();
    let surfaces = project.surfaces();
    assert!(!aligns.is_empty() && !profiles.is_empty() && !surfaces.is_empty() && !store.points.is_empty());
    let xml = write_all(&project.name, &aligns, &Extras { points: Some(&store), profiles: &profiles, surfaces: &surfaces, coord_system: None }, &stamp());
    let x = read(&xml);
    assert_eq!(x.alignments.len(), aligns.len());
    for a in &aligns {
        let b = x.alignments.iter().find(|d| d.name == a.name).unwrap_or_else(|| panic!("no alignment '{}'", a.name.as_deref().unwrap_or("")));
        assert_same_alignment(a, &Alignment::new(b).unwrap());
    }
    assert_eq!(x.profiles.len(), profiles.len());
    for a in &profiles {
        let b = x.profiles.iter().find(|q| q.name == a.name && q.alignment == a.alignment).unwrap_or_else(|| panic!("no profile '{}' of '{}'", a.name, a.alignment));
        assert_same_profile(a, b);
    }
    assert_eq!(x.points.len(), store.points.len());
    for (a, b) in store.points.iter().zip(&x.points) {
        assert_eq!(a.number, b.number);
        close(a.northing, b.northing, "point northing");
        close(a.easting, b.easting, "point easting");
        assert_eq!(a.elevation.is_some(), b.elevation.is_some());
        assert_eq!(a.desc, b.desc);
    }
    assert_eq!(x.surfaces.len(), surfaces.len());
    for a in &surfaces {
        let b = x.surfaces.iter().find(|s| s.name == a.name).unwrap_or_else(|| panic!("no surface '{}'", a.name));
        assert_eq!(a.tin.vertices, b.tin.vertices, "surface '{}' vertices", a.name);
        assert_eq!(triangle_set(&a.tin.triangles), triangle_set(&b.tin.triangles), "surface '{}' faces", a.name);
    }
    // A second export is the same document.
    let mut back = PointStore { points: x.points.clone(), ..Default::default() };
    for (name, refs) in &x.point_groups {
        let numbers: Vec<u32> = refs.iter().filter_map(|r| x.points.iter().find(|q| q.number.to_string() == *r).map(|q| q.number)).collect();
        back.groups.push(PointGroup { name: name.clone(), points: numbers, ..Default::default() });
    }
    assert_same_document(&xml, &reexport("Cad_Test", &x, &x.profiles, Some(&back), &x.surfaces));
}

/// The user's real Civil 3D export (`.local-test/11th-ave.xml`): what Civil
/// 3D writes, read, exported by us and read again.
#[test]
fn real_civil3d_export_round_trips() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
    if !path.is_file() {
        eprintln!("skipping: no {}", path.display());
        return;
    }
    let text = std::fs::read_to_string(&path).unwrap();
    let first = civil_landxml::parse(&text).unwrap();
    assert!(first.alignments.len() > 10, "{} alignments", first.alignments.len());
    // Keep the alignments that build; a name is needed to attach profiles.
    let mut aligns = Vec::new();
    let mut names = Vec::new();
    for d in &first.alignments {
        if let Ok(a) = Alignment::new(d) {
            names.push(a.name.clone().unwrap_or_default());
            aligns.push(a);
        }
    }
    assert_eq!(aligns.len(), first.alignments.len(), "every alignment builds");
    let profiles: Vec<ProfileData> = first.profiles.iter().filter(|q| names.iter().any(|n| n.eq_ignore_ascii_case(&q.alignment))).cloned().collect();
    let xml = write_all("11th Avenue", &aligns, &Extras { profiles: &profiles, ..Default::default() }, &stamp());
    let second = read(&xml);
    assert_eq!(second.alignments.len(), aligns.len());
    for a in &aligns {
        let b = second.alignments.iter().find(|d| d.name == a.name).unwrap();
        assert_same_alignment(a, &Alignment::new(b).unwrap());
    }
    for a in &profiles {
        let b = second.profiles.iter().find(|q| q.name == a.name && q.alignment == a.alignment).unwrap_or_else(|| panic!("no profile '{}' of '{}'", a.name, a.alignment));
        assert_same_profile(a, b);
    }
    assert_same_document(&xml, &reexport("11th Avenue", &second, &second.profiles, None, &[]));
}

#[test]
fn big_documents_do_not_panic() {
    // 3000 lines, each 100 m: the file the reader is given when a whole
    // subdivision is exported in one go.
    let mut geom = String::new();
    for i in 0..3000 {
        let s = i as f64 * 100.0;
        geom.push_str(&format!("<Line staStart=\"{s}\" length=\"100\"><Start>{s} 0</Start><End>{} 0</End></Line>", s + 100.0));
    }
    let xml = format!(
        "<?xml version=\"1.0\"?><LandXML><Units><Metric linearUnit=\"meter\"/></Units><Alignments><Alignment name=\"Big\" length=\"300000\"><CoordGeom>{geom}</CoordGeom></Alignment></Alignments></LandXML>"
    );
    let x = civil_landxml::parse(&xml).unwrap();
    assert_eq!(x.alignments.len(), 1);
    assert_eq!(x.alignments[0].coord_geom.len(), 3000);
}


/// No value the reader hands out is NaN or infinite. A spiral radius may be
/// infinite: that is LandXML's straight end.
fn assert_finite(x: &LandXml) {
    let f = |v: f64, what: &str| assert!(v.is_finite(), "{what} is {v}");
    for a in &x.alignments {
        if let Some(v) = a.length {
            f(v, "alignment length");
        }
        if let Some(v) = a.sta_start {
            f(v, "alignment staStart");
        }
        if let Some(p) = &a.start {
            f(p.n, "alignment start northing");
            f(p.e, "alignment start easting");
        }
        for e in &a.coord_geom {
            match e {
                ElementData::Line(l) => {
                    for (p, w) in [(&l.start, "line start"), (&l.end, "line end")] {
                        f(p.n, w);
                        f(p.e, w);
                    }
                    if let Some(v) = l.length {
                        f(v, "line length");
                    }
                }
                ElementData::Curve(c) => {
                    for p in [&c.start, &c.center, &c.end] {
                        f(p.n, "curve point northing");
                        f(p.e, "curve point easting");
                    }
                    if let Some(p) = &c.pi {
                        f(p.n, "curve PI northing");
                        f(p.e, "curve PI easting");
                    }
                    for v in [c.length, c.delta, c.chord, c.tangent, c.mid_ord, c.external].into_iter().flatten() {
                        f(v, "curve value");
                    }
                }
                ElementData::Spiral(s) => {
                    for p in [&s.start, &s.pi, &s.end] {
                        f(p.n, "spiral point northing");
                        f(p.e, "spiral point easting");
                    }
                    f(s.length, "spiral length");
                    assert!(!s.radius_start.is_nan() && !s.radius_end.is_nan(), "spiral radius is NaN");
                    for v in [s.theta, s.total_x, s.total_y, s.tan_long, s.tan_short, s.constant, s.chord].into_iter().flatten() {
                        f(v, "spiral value");
                    }
                }
            }
        }
        for eq in &a.sta_equations {
            f(eq.sta_back, "staBack");
            f(eq.sta_ahead, "staAhead");
            if let Some(v) = eq.sta_internal {
                f(v, "staInternal");
            }
        }
        for s in &a.design_speeds {
            f(s.station, "speed station");
            f(s.speed_kmh, "speed");
        }
    }
    for p in &x.points {
        f(p.northing, "point northing");
        f(p.easting, "point easting");
        if let Some(z) = p.elevation {
            f(z, "point elevation");
        }
    }
    for s in &x.surfaces {
        for v in &s.tin.vertices {
            for c in v {
                f(*c, "surface vertex");
            }
        }
    }
    for p in &x.profiles {
        for q in &p.pvis {
            f(q.station, "PVI station");
            f(q.elevation, "PVI elevation");
        }
        for g in &p.gaps {
            f(g[0], "gap start");
            f(g[1], "gap end");
        }
    }
}

fn doc(body: &str) -> String {
    format!("<?xml version=\"1.0\"?><LandXML><Units><Metric linearUnit=\"meter\"/></Units>{body}</LandXML>")
}

fn one_alignment(geom: &str) -> String {
    doc(&format!("<Alignments><Alignment name=\"A\"><CoordGeom>{geom}</CoordGeom></Alignment></Alignments>"))
}

#[test]
fn bad_files_are_refused_with_a_message() {
    for (name, xml) in [
        ("empty", ""),
        ("whitespace", "   \n"),
        ("not xml", "not xml at all"),
        ("truncated", "<LandXML"),
        ("unclosed", r#"<?xml version="1.0"?><LandXML><Alignments>"#),
    ] {
        let e = civil_landxml::parse(xml).unwrap_err();
        assert!(e.0.contains("Failed to parse LandXML file"), "{name}: {e}");
    }
    let xml = r#"<?xml version="1.0"?><LandXML><Units><Metric linearUnit="furlong"/></Units></LandXML>"#;
    let e = civil_landxml::parse(xml).unwrap_err();
    assert!(e.0.contains("furlong"), "{e}");
}

#[test]
fn bad_elements_are_named_and_skipped() {
    let line = "<Line><Start>0 0</Start><End>0 100</End></Line>";
    let cases: Vec<(&str, String, &str)> = vec![
        (
            "no units",
            r#"<?xml version="1.0"?><LandXML><Alignments><Alignment name="A"><CoordGeom><Line><Start>0 0</Start><End>0 100</End></Line></CoordGeom></Alignment></Alignments></LandXML>"#.to_string(),
            "No Units element found",
        ),
        (
            "unknown units",
            r#"<?xml version="1.0"?><LandXML><Units><Foo bar="1"/></Units></LandXML>"#.to_string(),
            "No Metric or Imperial Units element",
        ),
        ("no CoordGeom", doc(r#"<Alignments><Alignment name="A"><Start>0 0</Start></Alignment></Alignments>"#), "no CoordGeom"),
        ("empty CoordGeom", one_alignment(""), "no geometry"),
        ("line missing end", one_alignment("<Line><Start>0 0</Start></Line>"), "missing End point"),
        ("curve missing rot", one_alignment(r#"<Curve><Start>0 0</Start><Center>0 1</Center><End>0 2</End></Curve>"#), "missing 'rot'"),
        ("curve missing center", one_alignment(r#"<Curve rot="cw"><Start>0 0</Start><End>0 2</End></Curve>"#), "missing Center point"),
        (
            "spiral missing length",
            one_alignment(r#"<Spiral rot="cw" radiusStart="INF" radiusEnd="100"><Start>0 0</Start><PI>0 10</PI><End>0 20</End></Spiral>"#),
            "missing 'length'",
        ),
        ("unknown geometry", one_alignment(&format!("{line}<Spline><Start>0 0</Start></Spline>")), "Unknown geometry type 'Spline'"),
        (
            "unknown alignment type",
            doc(r#"<Alignments><Alignment name="A"><Feature><Property label="alignmentType" value="Tramway"/></Feature><CoordGeom><Line><Start>0 0</Start><End>0 100</End></Line></CoordGeom></Alignment></Alignments>"#),
            "Unknown alignment type 'Tramway'",
        ),
        ("nan start point", one_alignment("<Line><Start>NaN 0</Start><End>0 100</End></Line>"), "not a finite number"),
        ("inf start point", one_alignment("<Line><Start>INF 0</Start><End>0 100</End></Line>"), "not a finite number"),
        (
            "nan cgpoint",
            doc(r#"<CgPoints><CgPoint name="1">NaN 0 0</CgPoint></CgPoints>"#),
            "CgPoint '1' has a coordinate that is not a finite number",
        ),
        (
            "nan surface point",
            doc(r#"<Surfaces><Surface name="S"><Definition surfType="TIN"><Pnts><P id="1">0 0 0</P><P id="2">0 1 NaN</P><P id="3">1 0 0</P></Pnts><Faces><F>1 2 3</F></Faces></Definition></Surface></Surfaces>"#),
            "point 2 has a coordinate that is not a finite number",
        ),
        (
            "nan pvi elevation",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><Profile><ProfAlign name=\"P\"><PVI>0 100</PVI><PVI>50 NaN</PVI><PVI>100 100</PVI></ProfAlign></Profile>"),
            "has an elevation that is not a finite number",
        ),
        (
            "nan pvi station",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><Profile><ProfAlign name=\"P\"><PVI>0 100</PVI><PVI>NaN 101</PVI><PVI>100 100</PVI></ProfAlign></Profile>"),
            "has a station that is not a finite number",
        ),
        (
            "nan design speed",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><DesignSpeed staStart=\"NaN\">60</DesignSpeed>"),
            "A DesignSpeed without staStart or speed was skipped",
        ),
        (
            "nan sta equation",
            doc(r#"<Alignments><Alignment name="A"><CoordGeom><Line><Start>0 0</Start><End>0 100</End></Line></CoordGeom><StaEquation staBack="NaN" staAhead="1000"/></Alignment></Alignments>"#),
            "A StaEquation without finite staBack and staAhead was skipped",
        ),
        (
            "nan profile curve length",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><Profile><ProfAlign name=\"P\"><PVI>0 100</PVI><ParaCurve length=\"NaN\">50 104</ParaCurve><PVI>100 100</PVI></ProfAlign></Profile>"),
            "ParaCurve: length=\"NaN\" is not a finite number, ignored",
        ),
        (
            "pvi text not numbers",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><Profile><ProfAlign name=\"P\"><PVI>0 100</PVI><PVI>50 x</PVI><PVI>100 100</PVI></ProfAlign></Profile>"),
            "is not numbers",
        ),
        (
            "odd pntlist",
            one_alignment(line).replace("</CoordGeom>", "</CoordGeom><Profile><ProfSurf name=\"S\" surfRef=\"EG\"><PntList2D>0 100 50</PntList2D><PntList2D>60 101 100 100</PntList2D></ProfSurf></Profile>"),
            "odd number of values",
        ),
        (
            "surface with no definition",
            doc(r#"<Surfaces><Surface name="S"/></Surfaces>"#),
            "has no Definition",
        ),
        (
            "grid surface",
            doc(r#"<Surfaces><Surface name="S"><Definition surfType="grid"/></Surface></Surfaces>"#),
            "only TIN is supported",
        ),
        (
            "face names a missing point",
            doc(r#"<Surfaces><Surface name="S"><Definition><Pnts><P id="1">0 0 0</P><P id="2">0 10 0</P><P id="3">10 0 0</P></Pnts><Faces><F>1 2 3</F><F>1 2 99</F></Faces></Definition></Surface></Surfaces>"#),
            "1 face with unknown points or no area skipped",
        ),
    ];
    for (name, xml, needle) in cases {
        let x = civil_landxml::parse(&xml).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(x.warnings.iter().any(|w| w.contains(needle)), "{name}: {:?}", x.warnings);
        assert_finite(&x);
    }
}

/// A non-finite number in an optional or redundant attribute (the geometry
/// is already fixed by points) is read as missing with a warning; the
/// engine's own value is used and nothing NaN reaches the data.
#[test]
fn non_finite_optional_numbers_are_ignored_with_a_warning() {
    let line = one_alignment(r#"<Line staStart="NaN" length="NaN"><Start>0 0</Start><End>0 100</End></Line>"#);
    let x = civil_landxml::parse(&line).unwrap();
    let w = x.warnings.join("\n");
    assert!(w.contains("staStart=\"NaN\" is not a finite number, ignored") && w.contains("length=\"NaN\" is not a finite number, ignored"), "{w}");
    let a = Alignment::new(&x.alignments[0]).unwrap();
    close(a.sta_start, 0.0, "staStart falls back to 0");
    close(a.length, 100.0, "length comes from the points");

    let curve = one_alignment(r#"<Curve rot="cw" delta="NaN"><Start>0 100</Start><Center>100 100</Center><End>200 100</End></Curve>"#);
    let x = civil_landxml::parse(&curve).unwrap();
    assert!(x.warnings.iter().any(|w| w.contains("delta=\"NaN\"")), "{:?}", x.warnings);
    assert_finite(&x);
    let a = Alignment::new(&x.alignments[0]).unwrap();
    assert!(a.length.is_finite() && a.elements[0].length().is_finite());
}

/// Huge but finite numbers are read (no panic, no NaN): it is the drawing's
/// problem, not the file's. Kept for the record; see docs/landxml-hunt.md.
#[test]
fn huge_finite_values_do_not_panic() {
    let x = civil_landxml::parse(&one_alignment("<Line><Start>0 0</Start><End>1e300 1e300</End></Line>")).unwrap();
    assert_finite(&x);
    let a = Alignment::new(&x.alignments[0]).unwrap();
    assert!(a.length.is_finite() && a.length > 1e299);
    let s = doc(r#"<Surfaces><Surface name="S"><Definition><Pnts><P id="1">0 0 0</P><P id="2">0 1e308 0</P><P id="3">1 0 0</P></Pnts><Faces><F>1 2 3</F></Faces></Definition></Surface></Surfaces>"#);
    let x = civil_landxml::parse(&s).unwrap();
    assert_eq!(x.surfaces.len(), 1);
    assert_finite(&x);
}

/// One damaged alignment is skipped by name; the next one still reads.
#[test]
fn one_bad_alignment_does_not_stop_the_next() {
    let xml = doc(r#"<Alignments>
        <Alignment name="Bad"><CoordGeom><Line><Start>0 0</Start></Line></CoordGeom></Alignment>
        <Alignment name="Good"><CoordGeom><Line><Start>0 0</Start><End>0 100</End></Line></CoordGeom></Alignment>
    </Alignments>"#);
    let x = civil_landxml::parse(&xml).unwrap();
    assert_eq!(x.alignments.len(), 1);
    assert_eq!(x.alignments[0].name.as_deref(), Some("Good"));
    let w = x.warnings.join("\n");
    assert!(w.contains("Alignment 'Bad' skipped") && w.contains("missing End point"), "{w}");
}
