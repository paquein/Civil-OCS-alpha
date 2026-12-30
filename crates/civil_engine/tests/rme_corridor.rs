// SPDX-License-Identifier: GPL-3.0-or-later
//! SPEC F5: RME codes on subassembly shapes, links and points, measured by
//! the corridor per region. Every expected number is worked out by hand
//! from the starter lane: 3.5 m wide at -2 %, pavement 0.07 m deep at its
//! edge, so its `Pavement` shape is the triangle Origin, P1 (3.5, -0.07),
//! PavementBottom (3.5, -0.14): 0.5 x 3.5 x 0.07 = 0.1225 m² per metre,
//! 3.5 m wide, 0.035 m thick on average.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{build, section_at, Assembly, CorridorData, GroundAt, Region, RmeKind, Side, Targets};
use civil_engine::profile::{Profile, ProfileData, Pvi, Source};
use civil_engine::rme::{Export, Measure};
use civil_engine::rme_corridor::{capture, CorridorQuantities, ElementQuantity};
use civil_engine::starter;
use civil_engine::subassembly::{parse_rme_codes, ParameterValue, Subassembly};
use civil_engine::Point;

const AREA: f64 = 0.5 * 3.5 * 0.07;

/// The starter lane with `CON-19` on its pavement shape, `SOD-1` on its
/// top link (Origin to P1) and `CURB-1` on its edge point P1.
fn coded_lane() -> Subassembly {
    let lane = starter::lane();
    let lane = lane.set_rme(RmeKind::Shape, 1, "", &["CON-19".to_owned()]).unwrap().sub;
    let lane = lane.set_rme(RmeKind::Link, 1, "", &["SOD-1".to_owned()]).unwrap().sub;
    lane.set_rme(RmeKind::Point, 0, "P1", &["CURB-1".to_owned()]).unwrap().sub
}

fn assembly(name: &str, sub: &Subassembly) -> Assembly {
    let mut a = sub.resolve().unwrap();
    a.name = name.to_owned();
    a
}

fn alignment(pis: &[Pi], equations: Vec<StaEquationData>) -> Alignment {
    Alignment::new(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(pis).unwrap(), sta_equations: equations, ..Default::default() }).unwrap()
}

/// A level profile at elevation 10 over internal stations 0 to `length`.
fn level(length: f64) -> Profile {
    ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(length, 10.0)], gaps: vec![], offset_of: None, superimposed_of: None }.profile().unwrap()
}

fn corridor(regions: Vec<Region>) -> CorridorData {
    CorridorData { name: "Main".into(), alignment: "Main Road".into(), profile: "FG".into(), assembly: "Lane".into(), surface: Some("EG".into()), start: None, end: None, frequency: 10.0, targets: vec![], elevation_targets: vec![], regions, slots: Default::default(), curve_frequency: None }
}

fn measured(a: &Alignment, profile: &Profile, assemblies: &[Assembly], d: &CorridorData, ground: Option<GroundAt>) -> CorridorQuantities {
    let sections = build(a, profile, assemblies, d, ground, &Targets::default()).unwrap();
    capture(a, d, &sections, ground, &|r, station| {
        let asm = assemblies.iter().find(|x| x.name.eq_ignore_ascii_case(&r.assembly)).expect("the region's assembly");
        section_at(a, profile, asm, station, ground, &Targets::default()).map_err(|e| e.to_string())
    })
    .unwrap()
}

fn element<'a>(q: &'a CorridorQuantities, region: usize, kind: RmeKind) -> &'a ElementQuantity {
    q.regions[region - 1].elements.iter().find(|e| e.kind == kind).unwrap_or_else(|| panic!("region {region} has no {kind:?}"))
}

fn near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-6, "got {got}, want {want}");
}

#[test]
fn the_codes_round_trip_and_an_uncoded_file_is_unchanged() {
    let plain = starter::lane();
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("rme"), "no codes: nothing written, older builds still read the file");
    let lane = coded_lane();
    let back: Subassembly = serde_json::from_str(&serde_json::to_string(&lane).unwrap()).unwrap();
    assert_eq!(back, lane);
    assert_eq!(back.shapes[0].rme, ["CON-19"]);
    assert_eq!(back.links[0].rme, ["SOD-1"]);
    assert_eq!(back.points[0].rme, ["CURB-1"]);
    // Typed in one box: commas, blanks and repeats.
    assert_eq!(parse_rme_codes(" CON-19 , sub-2;; con-19 "), ["CON-19", "sub-2"]);
    assert!(lane.set_rme(RmeKind::Shape, 1, "", &[]).unwrap().sub.shapes[0].rme.is_empty(), "none clears them");
    assert!(lane.set_rme(RmeKind::Shape, 9, "", &[]).is_err() && lane.set_rme(RmeKind::Point, 0, "Nope", &[]).is_err());
    // A copy for the other side and a renamed point keep their codes.
    assert_eq!(lane.copied("Lane L", true).shapes[0].rme, ["CON-19"]);
    let mut renamed = lane.clone();
    renamed.rename_point("P1", "Edge").unwrap();
    assert_eq!(renamed.points[0].rme, ["CURB-1"]);
    assert_eq!(renamed.rme_tags().iter().map(|t| (t.kind, t.name.as_str())).collect::<Vec<_>>(), [(RmeKind::Shape, "Pavement"), (RmeKind::Link, "Origin-Edge"), (RmeKind::Point, "Edge")]);
}

#[test]
fn the_composer_rates_come_from_the_placed_section() {
    let lane = coded_lane();
    let bones = lane.bones().unwrap();
    assert_eq!(lane.rme_rate(&bones, RmeKind::Shape, 1, "").as_deref(), Some("0.123 m\u{b3}/m \u{b7} 3.50 m\u{b2}/m \u{b7} 0.035 m thick"));
    assert_eq!(lane.rme_rate(&bones, RmeKind::Link, 1, "").as_deref(), Some("3.50 m\u{b2}/m \u{b7} 1 m/m"));
    assert_eq!(lane.rme_rate(&bones, RmeKind::Point, 0, "P1").as_deref(), Some("1 m/m"));
    assert_eq!(lane.rme_rate(&bones, RmeKind::Point, 0, "Nope"), None);
}

#[test]
fn a_section_places_the_coded_elements_and_the_assembly_carries_them() {
    let asm = assembly("Lane", &coded_lane());
    assert_eq!(asm.components[0].rme.len(), 3);
    // Carried through the corridor's own file form.
    let back: Assembly = serde_json::from_str(&serde_json::to_string(&asm).unwrap()).unwrap();
    assert_eq!(back.components[0].rme, asm.components[0].rme);
    let placed = asm.place(None).unwrap();
    let shape = placed.rme.iter().find(|e| e.kind == RmeKind::Shape).unwrap();
    assert_eq!((shape.codes.as_slice(), shape.name.as_str(), shape.side), (&["CON-19".to_owned()][..], "Pavement", Side::Right));
    near(shape.area, AREA);
    near(shape.width(), 3.5);
    near(shape.thickness(), 0.035);
    let link = placed.rme.iter().find(|e| e.kind == RmeKind::Link).unwrap();
    near(link.width(), 3.5);
    near(link.slope_width, 3.5 * (1.0f64 + 0.02 * 0.02).sqrt());
    let point = placed.rme.iter().find(|e| e.kind == RmeKind::Point).unwrap();
    assert_eq!((point.x0, point.x1), (3.5, 3.5));
    // No codes: nothing placed for RME.
    assert!(assembly("Lane", &starter::lane()).place(None).unwrap().rme.is_empty());
}

#[test]
fn a_straight_corridor_is_area_times_length() {
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![]);
    let asm = [assembly("Lane", &coded_lane())];
    let q = measured(&a, &level(100.0), &asm, &corridor(vec![]), None);
    assert_eq!(q.regions.len(), 1);
    near(q.regions[0].length, 100.0);
    assert_eq!(q.regions[0].earthwork, None, "no ground: no earthwork");
    assert_eq!(q.surface, None);
    let s = element(&q, 1, RmeKind::Shape);
    near(s.volume, AREA * 100.0);
    near(s.length, 100.0);
    near(s.plan_area, 3.5 * 100.0);
    near(s.avg_width(), 3.5);
    near(s.avg_thickness(), 0.035);
    assert_eq!((s.from, s.to), (0.0, 100.0));
    let l = element(&q, 1, RmeKind::Link);
    near(l.plan_area, 350.0);
    near(l.length, 100.0);
    near(l.slope_area, 350.0 * (1.0f64 + 0.0004).sqrt());
    near(element(&q, 1, RmeKind::Point).line_length, 100.0);
}

#[test]
fn on_a_curve_plan_areas_follow_the_elements_own_offset() {
    // North 200 m, then east: a 90° turn to the right on a 100 m radius.
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), Some(100.0)), Pi::new(Point::new(200.0, 200.0), None)];
    let a = alignment(&pis, vec![]);
    let length = a.sta_end();
    near(length, 100.0 + 100.0 * std::f64::consts::FRAC_PI_2 + 100.0);
    let turn = std::f64::consts::FRAC_PI_2;
    for (side, sign) in [(Side::Right, 1.0), (Side::Left, -1.0)] {
        let mut lane = coded_lane();
        lane.side = side;
        let asm = [assembly("Lane", &lane)];
        let q = measured(&a, &level(length), &asm, &corridor(vec![]), None);
        let s = element(&q, 1, RmeKind::Shape);
        // Volume and length stay on the centreline (average end area).
        near(s.volume, AREA * length);
        near(s.length, length);
        // The shape's middle is 1.75 m off the centreline: on the inside of
        // the turn (right) its line is 1.75 x π/2 shorter, outside longer.
        near(s.plan_area, 3.5 * (length - sign * 1.75 * turn));
        near(element(&q, 1, RmeKind::Link).plan_area, 3.5 * (length - sign * 1.75 * turn));
        // The edge point is 3.5 m off: its feature line.
        near(element(&q, 1, RmeKind::Point).line_length, length - sign * 3.5 * turn);
        // The shape's and the link's own length (`own_length_m`) is that
        // of their middle line; `length_m` stays along the alignment.
        for kind in [RmeKind::Shape, RmeKind::Link] {
            let e = element(&q, 1, kind);
            near(e.line_length, length - sign * 1.75 * turn);
            let m = e.measures();
            near(m["own_length_m"].as_f64().unwrap(), length - sign * 1.75 * turn);
            near(m["length_m"].as_f64().unwrap(), length);
        }
        let m = element(&q, 1, RmeKind::Point).measures();
        assert_eq!(m["own_length_m"], m["length_m"], "a point's length is its own line's already");
    }
}

#[test]
fn a_region_ends_on_its_own_section_where_the_next_begins() {
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![]);
    let mut wide = coded_lane();
    wide.parameters[0].value = ParameterValue::Number(5.0);
    let asm = [assembly("Lane", &coded_lane()), assembly("Wide", &wide)];
    let region = |start: f64, end: f64, assembly: &str| Region { start, end, assembly: assembly.into(), frequency: None, slots: Default::default(), overrides: vec![] };
    let d = corridor(vec![region(0.0, 40.0, "Lane"), region(40.0, 100.0, "Wide")]);
    let q = measured(&a, &level(100.0), &asm, &d, None);
    assert_eq!(q.regions.iter().map(|r| (r.region, r.assembly.as_str(), r.length)).collect::<Vec<_>>(), [(1, "Lane", 40.0), (2, "Wide", 60.0)]);
    // Region 1 is the 3.5 m lane all the way to 40, not a taper into the
    // wide one that the built corridor shows at 40.
    near(element(&q, 1, RmeKind::Shape).volume, AREA * 40.0);
    near(element(&q, 1, RmeKind::Shape).plan_area, 3.5 * 40.0);
    assert_eq!(element(&q, 1, RmeKind::Shape).to, 40.0);
    // Region 2: 5 m wide at -2 %, 0.07 deep: 0.5 x 5 x 0.07 = 0.175 m².
    near(element(&q, 2, RmeKind::Shape).volume, 0.175 * 60.0);
    near(element(&q, 2, RmeKind::Shape).plan_area, 5.0 * 60.0);
    // One line per region x element x code.
    let lines = q.lines();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0].uid, "corr:Main:@0.00:Lane:shape:Pavement:CON-19");
    assert_eq!(lines[3].uid, "corr:Main:@40.00:Lane:shape:Pavement:CON-19");
    // A gap between regions is nobody's.
    let d = corridor(vec![region(0.0, 40.0, "Lane"), region(60.0, 100.0, "Wide")]);
    let q = measured(&a, &level(100.0), &asm, &d, None);
    near(element(&q, 1, RmeKind::Shape).length, 40.0);
    near(element(&q, 2, RmeKind::Shape).length, 40.0);
}

#[test]
fn a_station_equation_is_not_distance() {
    // 100 m of road; at 50 the stations jump to 150, so it ends at 200.
    let eq = StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None };
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![eq]);
    let asm = [assembly("Lane", &coded_lane())];
    let q = measured(&a, &level(100.0), &asm, &corridor(vec![]), None);
    let s = element(&q, 1, RmeKind::Shape);
    near(s.length, 100.0);
    near(s.volume, AREA * 100.0);
    near(s.plan_area, 350.0);
    assert_eq!((s.from, s.to), (0.0, 200.0), "the line's stations are the displayed ones");
    near(q.regions[0].length, 100.0);
}

#[test]
fn earthwork_is_cut_and_fill_against_the_daylight_surface() {
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![]);
    let asm = [assembly("Lane", &coded_lane())];
    // Level ground 1 m under the profile: all fill. The datum runs from
    // the origin (10.00) to the pavement bottom at 3.5 m (9.86), so the
    // fill is 3.5 x (1.00 + 0.86) / 2 = 3.255 m² per metre.
    let below = |_: &civil_engine::section::SampleLine| vec![vec![(-1000.0, 9.0), (1000.0, 9.0)]];
    let q = measured(&a, &level(100.0), &asm, &corridor(vec![]), Some(&below));
    let w = q.regions[0].earthwork.unwrap();
    near(w.fill, 325.5);
    near(w.cut, 0.0);
    assert_eq!(q.surface.as_deref(), Some("EG"));
    // 1 m above: all cut, 3.5 x (1.00 + 1.14) / 2 = 3.745.
    let above = |_: &civil_engine::section::SampleLine| vec![vec![(-1000.0, 11.0), (1000.0, 11.0)]];
    let q = measured(&a, &level(100.0), &asm, &corridor(vec![]), Some(&above));
    let w = q.regions[0].earthwork.unwrap();
    near(w.cut, 374.5);
    near(w.fill, 0.0);
    let lines = q.lines();
    let cut = lines.iter().find(|l| l.kind == "earthwork").unwrap();
    assert_eq!((cut.element.as_str(), cut.uid.as_str(), cut.measure, cut.quantity), ("EARTHWORK-CUT", "earth:Main:@0.00:cut", Measure::Volume, 374.5));
    assert!(!lines.iter().any(|l| l.element == "EARTHWORK-FILL"), "no fill: no line");
}

/// Workflow hunt 2 (Campbell's L100): the design profile starts 40 m into
/// the alignment, so the corridor is built from 0+040. The earthwork line
/// said `0+000 to 0+100` beside a length of 60 m; it says where it was
/// measured now, as the element lines do, and keeps the region's uid.
#[test]
fn the_earthwork_line_says_the_stations_it_was_built_over() {
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![]);
    let asm = [assembly("Lane", &coded_lane())];
    let profile = ProfileData { name: "FG".into(), alignment: "Main Road".into(), source: Source::Layout, pvis: vec![Pvi::new(40.0, 10.0), Pvi::new(100.0, 10.0)], ..Default::default() }.profile().unwrap();
    let below = |_: &civil_engine::section::SampleLine| vec![vec![(-1000.0, 9.0), (1000.0, 9.0)]];
    let q = measured(&a, &profile, &asm, &corridor(vec![]), Some(&below));
    let r = &q.regions[0];
    assert_eq!((r.start, r.end), (0.0, 100.0), "the region is still the whole alignment");
    near(r.length, 60.0);
    assert_eq!(r.built, Some((40.0, 100.0)));
    near(r.earthwork.unwrap().fill, 3.255 * 60.0);
    let lines = q.lines();
    let fill = lines.iter().find(|l| l.kind == "earthwork").unwrap();
    assert_eq!((fill.uid.as_str(), fill.from, fill.to), ("earth:Main:@0.00:fill", Some(40.0), Some(100.0)));
    let shape = lines.iter().find(|l| l.element == "CON-19").unwrap();
    assert_eq!((shape.from, shape.to), (Some(40.0), Some(100.0)), "as the element lines already said");
    // A file written before `built` reads, and says the region's limits.
    let mut old = serde_json::to_value(&q).unwrap();
    old["regions"][0].as_object_mut().unwrap().remove("built");
    let old: CorridorQuantities = serde_json::from_value(old).unwrap();
    let fill = old.lines().into_iter().find(|l| l.kind == "earthwork").unwrap();
    assert_eq!((fill.from, fill.to), (Some(0.0), Some(100.0)));
}

/// The exchange file for a coded corridor, as RME reads it: one line per
/// region x element x code carrying every measure. Run with `RME_BLESS=1`
/// to write the golden file again after a deliberate format change.
#[test]
fn the_export_json_matches_the_golden_file() {
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)], vec![]);
    let asm = [assembly("Lane", &coded_lane())];
    let above = |_: &civil_engine::section::SampleLine| vec![vec![(-1000.0, 11.0), (1000.0, 11.0)]];
    let mut q = measured(&a, &level(100.0), &asm, &corridor(vec![]), Some(&above));
    // The piece's parameter values ride along (the project fills them in).
    q.regions[0].params.insert("Lane".into(), serde_json::from_str(r#"{"Width": 3.5}"#).unwrap());
    let text = Export::new("Synthetic Road", "2026-11-20T15:04:05Z", q.lines()).to_json();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/rme_export.json");
    if std::env::var_os("RME_BLESS").is_some() {
        std::fs::write(path, &text).unwrap();
    }
    let want = std::fs::read_to_string(path).expect("tests/golden/rme_export.json (RME_BLESS=1 writes it)");
    assert_eq!(text, want);
    // And it reads back as the same export.
    let back: Export = serde_json::from_str(&text).unwrap();
    assert_eq!(back.lines.len(), 4);
    assert_eq!(back.lines[0].measures.keys().map(String::as_str).collect::<Vec<_>>(), ["avg_thickness_m", "avg_width_m", "length_m", "own_length_m", "plan_area_m2", "volume_m3"]);
}
