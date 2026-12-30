// SPDX-License-Identifier: GPL-3.0-or-later
//! Placing a corridor with slot maps: the targets change at a range edge,
//! each side finds the ground on its own surface, and an unset slot stays
//! as designed.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::*;
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::section::SampleLine;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, PCodeLibrary, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef,
    TargetKind, ASSEMBLY_VERSION, VERSION,
};
use civil_engine::Point;

fn pt(name: &str, code: &str, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: vec![code.to_owned()],
        line_by_name: false,
        from: None,
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// A lane whose edge follows the "Edge" offset slot and the "Grade"
/// elevation slot, and whose daylight finds the "Ground" surface slot.
fn lane() -> Subassembly {
    let mut edge = pt("E", "ETW", RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) });
    edge.target = Some("Edge".to_owned());
    edge.elevation_target = Some("Grade".to_owned());
    let mut day = pt("D", "DAY", RuleTemplate::SlopeToSurface { cut: ParamValue::Number(-2.0), fill: ParamValue::Number(-2.0) });
    day.from = Some("E".to_owned());
    day.target = Some("Ground".to_owned());
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: vec![
            TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset },
            TargetDef { name: "Grade".to_owned(), kind: TargetKind::Elevation },
            TargetDef { name: "Ground".to_owned(), kind: TargetKind::Surface },
        ],
        geometry: Vec::new(),
        points: vec![edge, day],
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".to_owned(), to: "E".to_owned(), codes: vec!["Top".to_owned()], mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn file() -> AssemblyFile {
    let piece = Piece { subassembly: "Lane".to_owned(), side: None, attach: None, values: Vec::new(), mirror: true };
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".to_owned(), pieces: vec![piece] }
}


fn line(name: &str, e0: f64, e1: f64) -> Alignment {
    let g = from_pis(&[Pi::new(Point::new(-10.0, e0), None), Pi::new(Point::new(210.0, e1), None)]).unwrap();
    Alignment::new(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).unwrap()
}

fn flat(name: &str, alignment: &str, z: f64, to: f64) -> ProfileData {
    ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(0.0, z), Pvi::new(to, z)], gaps: vec![], offset_of: None, superimposed_of: None }
}

fn flat_ground(z: f64) -> impl Fn(&SampleLine) -> Vec<Vec<(f64, f64)>> {
    move |_| vec![vec![(-1000.0, z), (1000.0, z)]]
}

fn range(slot: &str, mirrored: bool, start: f64, end: f64, line: SlotLine) -> SlotRange {
    SlotRange { piece: 1, slot: slot.to_owned(), mirrored, start, end, line }
}

fn al(n: &str) -> SlotLine {
    SlotLine::Alignment { alignment: n.to_owned() }
}

fn data(slots: SlotMap, surface: Option<&str>) -> CorridorData {
    CorridorData {
        name: "C".into(),
        alignment: "A".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: surface.map(Into::into),
        start: None,
        end: None,
        frequency: 50.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots,
        curve_frequency: None,
    }
}

struct World {
    road: Alignment,
    e1: Alignment,
    e2: Alignment,
    prof: ProfileData,
    p1: ProfileData,
    asm: SlottedAssembly,
}

fn world() -> World {
    let road = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)]).unwrap(), ..Default::default() }).unwrap();
    let (assembly, uses) = file().resolve_slots(&[lane()], &PCodeLibrary::default()).unwrap();
    World { road, e1: line("E1", 5.0, 5.0), e2: line("E2", 6.0, 6.0), prof: flat("FG", "A", 50.0, 200.0), p1: flat("P1", "E1", 52.0, 220.0), asm: SlottedAssembly { assembly, uses, overrides: Vec::new() } }
}

fn xy(s: &CorridorSection, p: &str) -> (f64, f64) {
    s.placed.get(p).unwrap()
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

#[test]
fn width_and_elevation_targets_change_at_a_range_edge() {
    let w = world();
    let map = SlotMap {
        ranges: vec![
            range("Edge", false, 0.0, 100.0, al("E1")),
            range("Edge", false, 100.0, 200.0, al("E2")),
            range("Grade", false, 0.0, 100.0, SlotLine::Profile { alignment: "E1".into(), profile: "P1".into() }),
        ],
    };
    let (p, p1) = (w.prof.profile().unwrap(), w.p1.profile().unwrap());
    let mut lines = SlotLines::default();
    lines.alignment("E1", &w.e1);
    lines.alignment("E2", &w.e2);
    lines.profile("E1", "P1", &p1);
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, None), None, &Targets::default(), &lines).unwrap();
    assert_eq!(secs.iter().map(|s| s.station).collect::<Vec<_>>(), [0.0, 50.0, 100.0, 150.0, 200.0]);
    // Right edge: e = 5 up to 100, 6 from 100 (the shared edge takes the later range).
    // Its elevation: the profile gives 52 against the 50 grade, so +2, up to 100;
    // the range edge 100 is in both Grade and Edge ranges (width: the later one);
    // after that the point keeps its design slope (-2 % of 6 m = -0.12).
    let want = [(5.0, 2.0), (5.0, 2.0), (6.0, 2.0), (6.0, -0.12), (6.0, -0.12)];
    for (s, w) in secs.iter().zip(want) {
        assert!(near(xy(s, "ETW_R"), w), "{}: {:?}", s.station, xy(s, "ETW_R"));
        // The left edge has no mapped slot: as designed.
        assert!(near(xy(s, "ETW_L"), (-3.5, -0.07)), "{}: {:?}", s.station, xy(s, "ETW_L"));
    }
}

#[test]
fn each_side_finds_the_ground_on_its_own_surface() {
    let w = world();
    let map = SlotMap {
        ranges: vec![
            range("Ground", false, 0.0, 200.0, SlotLine::Surface { surface: "S1".into() }),
            range("Ground", true, 0.0, 200.0, SlotLine::Surface { surface: "S2".into() }),
        ],
    };
    let (g1, g2) = (flat_ground(48.0), flat_ground(45.0));
    let mut lines = SlotLines::default();
    lines.surface("S1", &g1);
    lines.surface("S2", &g2);
    let p = w.prof.profile().unwrap();
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, Some("EG")), None, &Targets::default(), &lines).unwrap();
    // The edge is 0.07 m below the grade; the daylight falls at 2 %.
    // Right: ground 2 m below, (2 - 0.07) / 0.02 = 96.5 m past the edge -> 100.
    // Left: ground 5 m below, (5 - 0.07) / 0.02 = 246.5 m -> 250.
    for s in &secs {
        assert!(near(xy(s, "DAY_R"), (100.0, -2.0)), "{}: {:?}", s.station, xy(s, "DAY_R"));
        assert!(near(xy(s, "DAY_L"), (-250.0, -5.0)), "{}: {:?}", s.station, xy(s, "DAY_L"));
    }
}

#[test]
fn an_unmapped_surface_slot_falls_back_to_the_corridor_surface() {
    let w = world();
    let map = SlotMap { ranges: vec![range("Ground", false, 0.0, 100.0, SlotLine::Surface { surface: "S1".into() })] };
    let (g1, eg) = (flat_ground(48.0), flat_ground(49.0));
    let mut lines = SlotLines::default();
    lines.surface("S1", &g1);
    let p = w.prof.profile().unwrap();
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, Some("EG")), Some(&eg), &Targets::default(), &lines).unwrap();
    for s in &secs {
        // Left is never mapped: the corridor surface, 1 m below -> (1 - 0.07) / 0.02 = 46.5 -> 50.
        assert!(near(xy(s, "DAY_L"), (-50.0, -1.0)), "{}: {:?}", s.station, xy(s, "DAY_L"));
        // Right: S1 up to 100, the corridor surface after.
        let want = if s.station <= 100.0 { (100.0, -2.0) } else { (50.0, -1.0) };
        assert!(near(xy(s, "DAY_R"), want), "{}: {:?}", s.station, xy(s, "DAY_R"));
    }
}

#[test]
fn a_corridor_without_slot_choices_places_as_before() {
    let w = world();
    let p = w.prof.profile().unwrap();
    let eg = flat_ground(49.0);
    let lines = SlotLines::default();
    let d = data(SlotMap::default(), Some("EG"));
    let old = build(&w.road, &p, std::slice::from_ref(&w.asm.assembly), &d, Some(&eg), &Targets::default()).unwrap();
    let new = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &d, Some(&eg), &Targets::default(), &lines).unwrap();
    assert_eq!(old, new);
    // An old file has no slots, and a corridor with none does not write the key.
    let json = serde_json::to_string(&d).unwrap();
    assert!(!json.contains("slots"), "{json}");
    let back: CorridorData = serde_json::from_str(&json).unwrap();
    assert_eq!(back, d);
}

#[test]
fn a_region_uses_its_own_slot_map() {
    let w = world();
    let p = w.prof.profile().unwrap();
    let mut lines = SlotLines::default();
    lines.alignment("E1", &w.e1);
    lines.alignment("E2", &w.e2);
    let mut d = data(SlotMap::default(), None);
    let region = |start, end, e: &str| Region {
        start,
        end,
        assembly: "Road".into(),
        frequency: None,
        slots: SlotMap { ranges: vec![range("Edge", false, start, end, al(e))] },
        overrides: Vec::new(),
    };
    d.regions = vec![region(0.0, 100.0, "E1"), region(100.0, 200.0, "E2")];
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &d, None, &Targets::default(), &lines).unwrap();
    let got: Vec<f64> = secs.iter().map(|s| xy(s, "ETW_R").0).collect();
    assert_eq!(got.len(), 5);
    for (g, w) in got.iter().zip([5.0, 5.0, 6.0, 6.0, 6.0]) {
        assert!((g - w).abs() < 1e-6, "{got:?}");
    }
    // Splitting a region keeps its map on both halves.
    d.set_region(&w.road, 20.0, 30.0, Some("Road"), None).unwrap();
    assert!(d.regions.iter().filter(|r| !r.slots.is_empty()).count() >= 3);
}

#[test]
fn a_slot_naming_a_missing_line_is_an_error() {
    let w = world();
    let p = w.prof.profile().unwrap();
    let map = SlotMap { ranges: vec![range("Edge", false, 0.0, 200.0, al("Nope"))] };
    let e = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, None), None, &Targets::default(), &SlotLines::default()).unwrap_err().to_string();
    assert!(e.contains("No alignment 'Nope'"), "{e}");
}

#[test]
fn a_line_that_spans_exactly_the_range_is_found_at_both_ends() {
    // The edge line runs from station 0 to 200, just as the road does, so the
    // section line at the first and last station meets it at the line's own
    // end point. Both ends must reach it, not only the stations between. Its
    // ends are a centimetre short of the perpendicular, as a line drawn a
    // hair off parallel to the road is.
    let w = world();
    let exact = Alignment::new(&AlignmentData {
        name: Some("E3".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&[Pi::new(Point::new(0.01, 9.0), None), Pi::new(Point::new(199.99, 9.0), None)]).unwrap(),
        ..Default::default()
    })
    .unwrap();
    let map = SlotMap { ranges: vec![range("Edge", false, 0.0, 200.0, al("E3"))] };
    let p = w.prof.profile().unwrap();
    let mut lines = SlotLines::default();
    lines.alignment("E3", &exact);
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, None), None, &Targets::default(), &lines).unwrap();
    for s in &secs {
        assert!((xy(s, "ETW_R").0 - 9.0).abs() < 1e-6, "{}: {:?}", s.station, xy(s, "ETW_R"));
    }
}

/// A single arc of radius 1000 that leaves (0.01, 9) heading north and runs
/// 199.98 m, turning clockwise (right, `cw`) or counter-clockwise (left):
/// its ends are a centimetre short of the section lines at stations 0 and 200.
fn arc_edge(name: &str, cw: bool) -> (Alignment, Point, f64) {
    use civil_engine::alignment::data::{CurveData, ElementData, Rotation};
    let r = 1000.0;
    let n0 = 0.01;
    // Northing rises by r sin(th): the end is at 199.99, a centimetre short.
    let th = (199.98f64 / r).asin();
    let s = if cw { 1.0 } else { -1.0 };
    let centre = Point::new(n0, 9.0 + s * r);
    let at = |t: f64| Point::new(centre.n + r * t.sin(), centre.e - s * r * t.cos());
    let curve = CurveData {
        name: None,
        desc: None,
        sta_start: None,
        rot: if cw { Rotation::Cw } else { Rotation::Ccw },
        start: at(0.0),
        center: centre,
        end: at(th),
        pi: None,
        crv_type: None,
        length: None,
        delta: None,
        dir_start: None,
        dir_end: None,
        chord: None,
        tangent: None,
        mid_ord: None,
        external: None,
    };
    let a = Alignment::new(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: vec![ElementData::Curve(curve)], ..Default::default() }).unwrap();
    (a, centre, r)
}

fn arc_edge_reaches_both_range_ends(cw: bool) {
    let w = world();
    let (arc, centre, r) = arc_edge("A3", cw);
    let map = SlotMap { ranges: vec![range("Edge", false, 0.0, 200.0, al("A3"))] };
    let p = w.prof.profile().unwrap();
    let mut lines = SlotLines::default();
    lines.alignment("A3", &arc);
    let secs = build_slotted(&w.road, &p, std::slice::from_ref(&w.asm), &data(map, None), None, &Targets::default(), &lines).unwrap();
    assert!(!secs.is_empty());
    for s in &secs {
        // The road runs north along E = 0, so the point at offset x on the
        // section at this station is (station, x): on the circle, and not
        // left at the design's 3.5 m.
        let x = xy(s, "ETW_R").0;
        let d = ((s.station - centre.n).powi(2) + (x - centre.e).powi(2)).sqrt();
        assert!((d - r).abs() < 1e-3, "{}: offset {x} is {d} from the centre", s.station);
        if s.station == 0.0 || s.station == 200.0 {
            assert!((x - 3.5).abs() > 1.0, "{}: stayed as designed at {x}", s.station);
        }
    }
}

#[test]
fn an_arc_that_spans_the_range_is_found_at_both_ends_clockwise() {
    arc_edge_reaches_both_range_ends(true);
}

#[test]
fn an_arc_that_spans_the_range_is_found_at_both_ends_counter_clockwise() {
    arc_edge_reaches_both_range_ends(false);
}

#[test]
fn a_spiral_end_is_met_by_the_tangent_a_centimetre_short() {
    // The secant search misses a spiral's end as it does a line's, so the
    // tangent at the end stands in. Take the entry spiral of a curve on its
    // own, with section lines a centimetre outside each end.
    use civil_engine::alignment::data::ElementData;
    let g = from_pis(&[
        Pi::new(Point::new(0.0, 0.0), None),
        Pi { spiral_in: 60.0, spiral_out: 60.0, ..Pi::new(Point::new(200.0, 0.0), Some(300.0)) },
        Pi::new(Point::new(400.0, 150.0), None),
    ])
    .unwrap();
    let spirals: Vec<_> = g.iter().filter(|e| matches!(e, ElementData::Spiral(_))).cloned().collect();
    assert_eq!(spirals.len(), 2);
    let sp = Alignment::new(&AlignmentData { name: Some("S".into()), sta_start: Some(0.0), coord_geom: vec![spirals[0].clone()], ..Default::default() }).unwrap();
    let (start, dir_start) = sp.direction_at_station(0.0).unwrap();
    let len = sp.length;
    let (end, dir_end) = sp.direction_at_station(len).unwrap();
    for (p, dir, back) in [(start, dir_start, -0.01), (end, dir_end, 0.01)] {
        let (s, c) = dir.sin_cos();
        let c0 = Point::new(p.n + back * c, p.e + back * s);
        let right = Point::new(-s, c); // a quarter turn from the tangent, whichever way
        let o = target_offset(c0, right, &sp).expect("the spiral end is met");
        assert!(o.abs() < 1e-3, "offset {o}");
    }
}
