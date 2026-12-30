// SPDX-License-Identifier: LGPL-2.1-or-later
//! Write alignments as LandXML and read them back.

use civil_engine::alignment::build::{from_pis, same_geometry, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::Point;
use civil_landxml::write::{write, Stamp};

fn stamp() -> Stamp {
    Stamp { date: "2026-10-31".into(), time: "04:00:00".into() }
}

fn round_trip(alignments: &[Alignment]) -> Vec<Alignment> {
    let xml = write("Test & <Job>", alignments, &stamp());
    // Kept for checking with Road's reader (tools/landxml_road_check.py).
    let name = alignments.first().and_then(|a| a.name.clone()).unwrap_or_default().replace(|c: char| !c.is_alphanumeric(), "_");
    std::fs::write(format!("{}/{name}.xml", env!("CARGO_TARGET_TMPDIR")), &xml).unwrap();
    let back = civil_landxml::parse(&xml).unwrap_or_else(|e| panic!("{e}\n{xml}"));
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    back.alignments.iter().map(|d| Alignment::new(d).unwrap()).collect()
}

fn assert_same(a: &Alignment, b: &Alignment) {
    let name = a.name.clone().unwrap_or_default();
    assert_eq!(a.name, b.name);
    assert_eq!(a.desc, b.desc);
    assert_eq!(a.sta_start, b.sta_start, "{name}");
    assert_eq!(a.length, b.length, "{name}");
    assert_eq!(a.elements.len(), b.elements.len(), "{name}");
    for (x, y) in a.elements.iter().zip(&b.elements) {
        assert_eq!(x.type_name(), y.type_name(), "{name}");
        assert_eq!(x.start(), y.start(), "{name}");
        assert_eq!(x.sta_start(), y.sta_start(), "{name}");
        assert!((x.length() - y.length()).abs() < 1e-9, "{name}");
    }
    assert_eq!(a.station_equations.len(), b.station_equations.len(), "{name}");
    for (x, y) in a.station_equations.iter().zip(&b.station_equations) {
        assert_eq!((x.sta_back, x.sta_ahead, x.sta_internal, &x.desc), (y.sta_back, y.sta_ahead, y.sta_internal, &y.desc));
    }
    assert_eq!(a.design_speeds, b.design_speeds, "{name}");
    assert!(same_geometry(a, b, 1e-9), "{name}");
}

#[test]
fn design_speeds() {
    let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/speeds.xml")).unwrap();
    let read = civil_landxml::parse(&text).unwrap();
    assert!(read.warnings.is_empty(), "{:?}", read.warnings);
    let d = &read.alignments[0];
    // The content form and the attribute form both read.
    let rows: Vec<(f64, f64)> = d.design_speeds.iter().map(|s| (s.station, s.speed_kmh)).collect();
    assert_eq!(rows, [(1000.0, 80.0), (1300.0, 60.0)]);
    // Export → import gives the same table, written as content after CoordGeom.
    let a = Alignment::new(d).unwrap();
    let xml = write("Speeds", std::slice::from_ref(&a), &stamp());
    assert!(xml.contains("      </CoordGeom>\n      <DesignSpeed staStart=\"1000\">80</DesignSpeed>\n      <DesignSpeed staStart=\"1300\">60</DesignSpeed>\n"), "{xml}");
    let back = round_trip(std::slice::from_ref(&a));
    assert_same(&a, &back[0]);
    // Without speeds nothing is written.
    let none = Alignment::new(&AlignmentData { design_speeds: vec![], ..d.clone() }).unwrap();
    assert!(!write("x", &[none], &stamp()).contains("DesignSpeed"));
    // A file in feet has its speeds in mph and stations in feet.
    let feet = text.replace("<Metric areaUnit=\"squareMeter\" linearUnit=\"meter\"", "<Imperial areaUnit=\"squareFoot\" linearUnit=\"foot\"").replace("milliBars\"", "inHG\"").replace("<Metric", "<Imperial");
    let feet = feet.replace("cubicMeter", "cubicFeet").replace("celsius", "fahrenheit");
    let f = civil_landxml::parse(&feet).unwrap();
    let rows: Vec<(f64, f64)> = f.alignments[0].design_speeds.iter().map(|s| (s.station, s.speed_kmh)).collect();
    assert!((rows[0].0 - 304.8).abs() < 1e-9 && (rows[0].1 - 80.0 * 1.609_344).abs() < 1e-9, "{rows:?}");
    assert!((rows[1].0 - 1300.0 * 0.3048).abs() < 1e-9 && (rows[1].1 - 96.560_64).abs() < 1e-9, "{rows:?}");
}

#[test]
fn sample_round_trips() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/sample.xml");
    let x = civil_landxml::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    let ours: Vec<Alignment> = x.alignments.iter().map(|d| Alignment::new(d).unwrap()).collect();
    let back = round_trip(&ours);
    assert_eq!(ours.len(), back.len());
    for (a, b) in ours.iter().zip(&back) {
        assert_same(a, b);
    }
}

#[test]
fn built_alignment_round_trips_with_unequal_spirals_and_escaping() {
    let p = |n, e| Point::new(n, e);
    let pis = [
        Pi::new(p(1000.0, 500.0), None),
        Pi { spiral_in: 80.0, spiral_out: 30.0, ..Pi::new(p(1600.0, 500.0), Some(250.0)) },
        Pi::new(p(1900.0, 1100.0), Some(400.0)),
        Pi::new(p(2400.0, 1150.0), None),
    ];
    let data = AlignmentData {
        name: Some("Ramp \"B\" & <C>".into()),
        desc: Some("Built 'by' hand".into()),
        sta_start: Some(2500.0),
        coord_geom: from_pis(&pis).unwrap(),
        ..Default::default()
    };
    let a = Alignment::new(&data).unwrap();
    let back = round_trip(std::slice::from_ref(&a));
    assert_same(&a, &back[0]);
}

#[test]
fn header_and_units() {
    let xml = write("P", &[], &stamp());
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<LandXML xmlns=\"http://www.landxml.org/schema/LandXML-1.2\""));
    assert!(xml.contains("linearUnit=\"meter\"") && xml.contains("directionUnit=\"decimal degrees\""));
    assert!(xml.contains("date=\"2026-10-31\" time=\"04:00:00\" version=\"1.2\""));
}

#[test]
fn points_profiles_and_surfaces_round_trip() {
    use civil_engine::points::{parse_points, PointFormat, PointStore};
    use civil_engine::profile::{ProfileData, Pvi, Source, VCurve};
    use civil_engine::surface::{Definition, SurfaceData};
    use civil_landxml::write::{write_all, Extras};
    let mut store = PointStore::default();
    let (pts, _) = parse_points("1,0,0,10,EP\n2,0,10,10,\n3,10,0,20,CL & <x>\n4,10,10,20\n5,5,5,\n", &PointFormat::parse("PNEZD").unwrap()).unwrap();
    store.add(pts[..4].to_vec(), Some("Topo"));
    store.add(pts[4..].to_vec(), None);
    let def = Definition::Points { groups: vec!["Topo".into()], breaklines: vec![], contours: vec![], objects: vec![], max_length: 500.0, max_angle: 180.0 };
    let (surf, _, _) = SurfaceData::build("EG", def, &store).unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 500.0), None)];
    let a = Alignment::new(&AlignmentData { name: Some("CL".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let fg = ProfileData {
        name: "FG".into(),
        alignment: "CL".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![
            Pvi::new(0.0, 100.0),
            Pvi { station: 150.0, elevation: 103.0, curve: Some(VCurve::Parabola { length: None, k: Some(20.0) }) },
            Pvi { station: 300.0, elevation: 99.0, curve: Some(VCurve::Unsymmetric { length_in: 30.0, length_out: 50.0 }) },
            Pvi { station: 420.0, elevation: 101.0, curve: Some(VCurve::Circular { length: None, radius: Some(2500.0) }) },
            Pvi::new(500.0, 100.0),
        ],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    };
    let eg = ProfileData {
        name: "EG".into(),
        alignment: "CL".into(),
        desc: None,
        source: Source::Surface { surface: "EG".into(), offset: -7.5 },
        pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(10.0, 2.0), Pvi::new(30.0, 3.0), Pvi::new(40.0, 2.5)],
        gaps: vec![[10.0, 30.0]],
        offset_of: None,
        superimposed_of: None,
    };
    let profiles = [fg.clone(), eg.clone()];
    let cs = civil_engine::coords::CoordSystem { name: Some("NAD83 / UTM 17N".into()), epsg_code: Some("26917".into()), ..Default::default() };
    let xml = write_all("Job", std::slice::from_ref(&a), &Extras { points: Some(&store), profiles: &profiles, surfaces: std::slice::from_ref(&surf), coord_system: Some(&cs) }, &stamp());
    std::fs::write(format!("{}/all.xml", env!("CARGO_TARGET_TMPDIR")), &xml).unwrap();
    let back = civil_landxml::parse(&xml).unwrap();
    assert!(back.warnings.is_empty(), "{:?}", back.warnings);
    assert_eq!(back.coord_system.as_ref(), Some(&cs));
    // Points, with descriptions and the group.
    assert_eq!(back.points.len(), 5);
    assert_eq!((back.points[2].number, back.points[2].desc.as_str(), back.points[4].elevation), (3, "CL & <x>", None));
    assert_eq!(back.point_groups, vec![("Topo".to_string(), vec!["1".into(), "2".into(), "3".into(), "4".into()])]);
    // The surface: same vertices and triangles.
    assert_eq!(back.surfaces.len(), 1);
    assert_eq!(back.surfaces[0].tin.vertices, surf.tin.vertices);
    assert_eq!(back.surfaces[0].tin.triangles.len(), surf.tin.triangles.len());
    // Profiles: the same elevations everywhere; gaps kept.
    let by = |n: &str| back.profiles.iter().find(|p| p.name == n).unwrap().clone();
    let (f0, f1) = (fg.profile().unwrap(), by("FG").profile().unwrap());
    for k in 0..=500 {
        let s = k as f64;
        assert!((f0.elevation_at(s).unwrap() - f1.elevation_at(s).unwrap()).abs() < 1e-9, "{s}");
    }
    let e = by("EG");
    assert_eq!((e.gaps.clone(), e.pvis.len()), (vec![[10.0, 30.0]], 4));
    assert_eq!(e.source, Source::Surface { surface: "EG".into(), offset: -7.5 });
    assert!(e.profile().unwrap().elevation_at(20.0).is_none());
}

#[test]
fn alignment_types_round_trip() {
    use civil_engine::alignment::AlignmentKind;
    let geom = from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)]).unwrap();
    let make = |name: &str, kind: Option<AlignmentKind>| Alignment::new(&AlignmentData { name: Some(name.into()), coord_geom: geom.clone(), kind, ..Default::default() }).unwrap();
    let list = [make("Curb", Some(AlignmentKind::CurbReturn)), make("Main", None)];
    let xml = write("Types", &list, &stamp());
    assert!(xml.contains("<Feature code=\"Civil-OCS\"><Property label=\"alignmentType\" value=\"Curb Return\"/></Feature>"), "{xml}");
    assert_eq!(xml.matches("alignmentType").count(), 1, "a centerline writes nothing");
    let back = round_trip(&list);
    assert_eq!((back[0].kind, back[1].kind), (AlignmentKind::CurbReturn, AlignmentKind::Centerline));
    // An unknown type is skipped with a warning.
    let read = civil_landxml::parse(&xml.replace("Curb Return", "Tramway")).unwrap();
    assert!(read.warnings.iter().any(|w| w.contains("Unknown alignment type 'Tramway'")), "{:?}", read.warnings);
}

/// A one-element alignment parsed from a `<CoordGeom>` snippet.
fn alignment_with(coord_geom: &str, length: f64) -> Alignment {
    let xml = format!(
        r#"<?xml version="1.0"?>
<LandXML xmlns="http://www.landxml.org/schema/LandXML-1.2" version="1.2">
  <Units><Metric linearUnit="meter" angularUnit="decimal degrees" directionUnit="decimal degrees"/></Units>
  <Alignments><Alignment name="A" length="{length}" staStart="0.">
    <CoordGeom>{coord_geom}</CoordGeom>
  </Alignment></Alignments>
</LandXML>"#
    );
    let x = civil_landxml::parse(&xml).unwrap();
    assert!(x.warnings.is_empty(), "{:?}", x.warnings);
    Alignment::new(&x.alignments[0]).unwrap()
}

/// The value of attribute `name` in the first `<tag>` element.
fn attr(xml: &str, tag: &str, name: &str) -> f64 {
    let block = xml.split(&format!("<{tag}")).nth(1).unwrap_or_else(|| panic!("no <{tag}> in {xml}"));
    let pattern = format!(" {name}=\"");
    let i = block.find(&pattern).unwrap_or_else(|| panic!("no {name} in <{tag}>")) + pattern.len();
    block[i..].split('"').next().unwrap().parse().unwrap()
}

/// `dir`, `dirStart` and `dirEnd` are written as Civil 3D writes them: math
/// angles from east in decimal degrees, counter-clockwise, not azimuths. The
/// geometry and the expected values are from a real Civil 3D export
/// (`.local-test/11th-ave.xml`): the line is 11th Avenue's first line, the
/// curve is Cornwall's first curve.
#[test]
fn direction_attributes_match_civil_3ds_export() {
    let line = "<Line staStart=\"0.\" length=\"91.491577551405\" dir=\"0.840089584619\">\
                <Start>5588775.489125127904 527111.593392570969</Start>\
                <End>5588776.830556697212 527203.075135690509</End></Line>";
    let a = alignment_with(line, 91.491577551405);
    let xml = write("Dirs", &[a], &stamp());
    let dir = attr(&xml, "Line", "dir");
    assert!((dir - 0.840089584619).abs() < 1e-9, "dir {dir}\n{xml}");

    let curve = "<Curve rot=\"ccw\" crvType=\"arc\" delta=\"10.514601238759\" dirStart=\"270.303554377985\" \
                 dirEnd=\"280.818155616744\" staStart=\"0.\" length=\"16.516297002569\" radius=\"89.999999994622\">\
                 <Start>5588750.383414418437 527528.271895875223</Start>\
                 <Center>5588750.86023428943 527618.270632765489</Center>\
                 <End>5588733.967903194949 527529.870128529263</End></Curve>";
    let a = alignment_with(curve, 16.516297002569);
    let xml = write("Dirs", &[a], &stamp());
    for (name, want) in [("dirStart", 270.303554377985), ("dirEnd", 280.818155616744)] {
        let got = attr(&xml, "Curve", name);
        assert!((got - want).abs() < 1e-9, "{name} {got} != {want}\n{xml}");
    }
}

/// Spirals write their tangents in the same convention, taken from the
/// element's own travel directions (azimuths in the engine).
#[test]
fn spiral_direction_attributes_use_math_angles() {
    let pis = [
        Pi::new(Point::new(1000.0, 500.0), None),
        Pi { spiral_in: 80.0, spiral_out: 30.0, ..Pi::new(Point::new(1600.0, 500.0), Some(250.0)) },
        Pi::new(Point::new(1900.0, 1100.0), Some(400.0)),
        Pi::new(Point::new(2400.0, 1150.0), None),
    ];
    let data = AlignmentData { name: Some("S".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    let xml = write("Dirs", std::slice::from_ref(&a), &stamp());
    let spirals: Vec<&civil_engine::alignment::Spiral> = a
        .elements
        .iter()
        .filter_map(|e| match e {
            civil_engine::alignment::Element::Spiral(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(spirals.len(), 2);
    let mut blocks = xml.split("<Spiral").skip(1);
    let want = |azimuth: f64| (std::f64::consts::FRAC_PI_2 - azimuth).to_degrees().rem_euclid(360.0);
    for s in spirals {
        let block = blocks.next().unwrap();
        let pattern = |name: &str| {
            let p = format!(" {name}=\"");
            let i = block.find(&p).unwrap_or_else(|| panic!("no {name} in {block}")) + p.len();
            block[i..].split('"').next().unwrap().parse::<f64>().unwrap()
        };
        for (name, azimuth) in [("dirStart", s.direction_at(0.0)), ("dirEnd", s.direction_at(s.length))] {
            let got = pattern(name);
            let expected = want(azimuth);
            assert!((got - expected).abs() < 1e-9, "{name} {got} != {expected}\n{xml}");
        }
    }
}
