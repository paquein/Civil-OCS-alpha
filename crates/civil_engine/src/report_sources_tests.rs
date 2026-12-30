// SPDX-License-Identifier: GPL-3.0-or-later
//! Golden tests of the report builders on small known objects: every
//! expected row is worked out by hand in the comments.

use super::*;
use crate::alignment::build::{from_pis, Pi};
use crate::alignment::data::{AlignmentData, DesignSpeed, StaEquationData};
use crate::corridor::Placed;
use crate::masshaul::Reach;
use crate::points::PointGroup;
use crate::profile::VCurve;
use crate::surface::Definition;

fn meta() -> Meta {
    Meta::new("Demo", "2026-11-14")
}

/// East 50 m, a 90° left curve of R 50 (PC 0+050, PT 0+128.54), then north
/// 50 m: 178.540 m.
fn bend() -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), Some(50.0)), Pi::new(Point::new(100.0, 100.0), None)];
    let d = AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        design_speeds: vec![DesignSpeed { station: 0.0, speed_kmh: 50.0 }, DesignSpeed { station: 100.0, speed_kmh: 60.0 }],
        ..Default::default()
    };
    Alignment::new(&d).unwrap()
}

fn line(name: &str, from: (f64, f64), to: (f64, f64)) -> Alignment {
    let pis = [Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
    Alignment::new(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

#[test]
fn station_equations_rows() {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    let d = AlignmentData {
        name: Some("Main".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: Some("gain".into()) }],
        ..Default::default()
    };
    let r = station_equations(&meta(), &Alignment::new(&d).unwrap());
    assert_eq!(r.header, [("Project".into(), "Demo".into()), ("Alignment".into(), "Main".into()), ("Date".into(), "2026-11-14".into())]);
    assert_eq!(r.to_csv(), "Equation,Station Back,Station Ahead,Distance Along (m),Increase (m),Description\n1,0+050.00,0+150.00,50.000,100.000,gain\n");
    assert!(station_equations(&meta(), &bend()).to_csv().ends_with("\n\n\"The alignment has no station equations.\"\n"));
}

#[test]
fn design_speed_rows() {
    // 50 km/h from 0 to 100, 60 km/h from 100 to the end (178.540).
    assert_eq!(
        design_speeds(&meta(), &bend()).to_csv(),
        "No.,Start Station,End Station,Length (m),Design Speed (km/h)\n1,0+000.00,0+100.00,100.000,50\n2,0+100.00,0+178.54,78.540,60\n"
    );
}

#[test]
fn curve_only_rows() {
    // R 50, Δ 90°: L = 78.540, chord 70.711 from (0, 50) to (50, 100) bearing
    // N 45° E, tangent 50, turning left.
    assert_eq!(
        curves_only(&meta(), &bend()).to_csv(),
        "Curve,PC Station,PT Station,Radius (m),Length (m),Delta,Chord (m),Chord Bearing,Tangent (m),Turn\n\
         1,0+050.00,0+128.54,50.000,78.540,\"90°00'00.0\"\"\",70.711,\"N 45°00'00.0\"\" E\",50.000,Left\n\
         Total,,,,78.540,,,,,\n"
    );
}

#[test]
fn crossing_rows() {
    // Line B runs north along E 75 from N −50: it meets the curve (centre
    // N 50 E 50) at N 50 − √1875 = 6.699, 30° round from the PC: station
    // 50 + 50·π/6 = 76.180 on A, 56.699 on B.
    let b = line("B", (-50.0, 75.0), (150.0, 75.0));
    let far = line("C", (500.0, 500.0), (600.0, 500.0));
    assert_eq!(
        crossings(&meta(), &bend(), &[&b, &far]).to_csv(),
        "Station,Crossing Alignment,Its Station,Northing (m),Easting (m)\n0+076.18,B,0+056.70,6.699,75.000\n"
    );
}

#[test]
fn super_station_rows() {
    // Left curve, normal crown 2 %, e 6 %: the right lane is outside.
    let c = CurveSuper {
        start: 50.0,
        end: 128.54,
        side: crate::alignment::Side::Left,
        radius: 50.0,
        e_design: 6.0,
        begin_normal_crown: 10.0,
        level_crown: 20.0,
        reverse_crown: 30.0,
        begin_full_super: 40.0,
        end_full_super: 140.0,
        reverse_crown_out: 150.0,
        level_crown_out: 160.0,
        end_normal_crown: 170.0,
        direct_entry: false,
        direct_exit: false,
        overridden: [false; 9],
    };
    let r = super_stations(&meta(), &bend(), &SuperelevationSettings::default(), &[c]);
    assert_eq!(r.groups[0].name.as_deref(), Some("Curve 1 (left, R 50.000 m, e 6.00 %)"));
    assert_eq!(
        r.to_csv(),
        "Curve,Station,Critical Point,Left Slope (%),Right Slope (%)\n\
         1,0+010.00,Begin normal crown,-2.000,-2.000\n\
         1,0+020.00,Level crown,-2.000,0.000\n\
         1,0+030.00,Reverse crown,-2.000,2.000\n\
         1,0+040.00,Begin full super,-6.000,6.000\n\
         1,0+140.00,End full super,-6.000,6.000\n\
         1,0+150.00,Reverse crown out,-2.000,2.000\n\
         1,0+160.00,Level crown out,-2.000,0.000\n\
         1,0+170.00,End normal crown,-2.000,-2.000\n"
    );
}

fn cogo(number: u32, n: f64, e: f64, z: Option<f64>, desc: &str) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: desc.into(), layer: None }
}

#[test]
fn point_station_offset_rows() {
    // Along the first tangent (east): station = easting, right of it is
    // south (offset +). Point 3 is beside the curve's centre side; point 4
    // lies past the end in the wedge before the start (no station).
    let a = bend();
    let pts = [cogo(1, -2.0, 30.0, Some(5.0), "A"), cogo(2, 3.0, 10.0, None, "B"), cogo(4, -10.0, -10.0, None, "X")];
    let refs: Vec<&CogoPoint> = pts.iter().collect();
    assert_eq!(
        point_station_offsets(&meta(), &a, &refs, &Range::default()).to_csv(),
        "Point,Station,Offset (m),Northing (m),Easting (m),Elevation (m),Description\n\
         2,0+010.00,-3.000,3.000,10.000,,B\n\
         1,0+030.00,2.000,-2.000,30.000,5.000,A\n\
         4,,,-10.000,-10.000,,X\n"
    );
    let r = point_station_offsets(&meta(), &a, &refs, &Range { from: Some(20.0), to: None, step: None });
    assert_eq!(r.len(), 1);
}

#[test]
fn grade_break_rows() {
    let pvis = [Pvi::new(0.0, 100.0), Pvi { station: 100.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(40.0), k: None }) }, Pvi::new(200.0, 101.0)];
    assert_eq!(
        grade_breaks(&meta(), &bend(), "FG", &pvis).unwrap().to_csv(),
        "PVI,Station,Elevation (m),Grade In (%),Grade Out (%),Grade Change (%),Curve Length (m)\n\
         1,0+000.00,100.000,,2.000,,\n\
         2,0+100.00,102.000,2.000,-1.000,-3.000,40.000\n\
         3,0+200.00,101.000,-1.000,,,\n"
    );
}

#[test]
fn profile_difference_rows() {
    // FG rises 2 %, EG is flat at 99: the difference grows 1 m per 50 m.
    let fg = Profile::new(&[Pvi::new(0.0, 100.0), Pvi::new(200.0, 104.0)]).unwrap();
    let eg = Profile::new(&[Pvi::new(0.0, 99.0), Pvi::new(200.0, 99.0)]).unwrap();
    let r = profile_difference(&meta(), &bend(), ("FG", "EG"), &fg, &eg, &Range { step: Some(50.0), ..Default::default() });
    assert_eq!(r.header[2], ("Stations".into(), "whole length, every 50 m".into()));
    assert_eq!(
        r.to_csv(),
        "Station,FG (m),EG (m),Difference (m)\n0+000.00,100.000,99.000,1.000\n0+050.00,101.000,99.000,2.000\n0+100.00,102.000,99.000,3.000\n0+150.00,103.000,99.000,4.000\n0+200.00,104.000,99.000,5.000\n"
    );
    let part = profile_difference(&meta(), &bend(), ("FG", "EG"), &fg, &eg, &Range { from: Some(30.0), to: Some(75.0), step: Some(20.0) });
    assert_eq!(part.to_csv(), "Station,FG (m),EG (m),Difference (m)\n0+030.00,100.600,99.000,1.600\n0+050.00,101.000,99.000,2.000\n0+070.00,101.400,99.000,2.400\n0+075.00,101.500,99.000,2.500\n");
}

/// One section at 0+010: the origin at grade 100, a 3 m lane at −2 % to
/// EOP_R and a 1:2 fill slope down to DAY_R at 6 m; one 0.3 m deep shape
/// under the lane (0.9 m²).
fn section() -> CorridorSection {
    let placed = Placed {
        points: vec![("Origin".into(), 0.0, 0.0), ("EOP_R".into(), 3.0, -0.06), ("DAY_R".into(), 6.0, -1.56)],
        links: vec![(0, 1), (1, 2)],
        link_codes: vec![Some("TOP".into()), Some("TOP".into())],
        shapes: vec![("Pave".into(), "Pave".into(), vec![(0.0, 0.0), (3.0, -0.06), (3.0, -0.36), (0.0, -0.3)])],
        ..Default::default()
    };
    let world = vec![(Point::new(0.0, 10.0), 100.0), (Point::new(-3.0, 10.0), 99.94), (Point::new(-6.0, 10.0), 98.44)];
    CorridorSection { station: 10.0, grade: 100.0, placed, world, gap_before: false }
}

#[test]
fn point_code_rows() {
    assert_eq!(
        point_codes(&meta(), &bend(), "C1", &[section()], &Range::default()).to_csv(),
        "Station,Code,Offset (m),Elevation (m),Northing (m),Easting (m)\n\
         0+010.00,Origin,0.000,100.000,0.000,10.000\n\
         0+010.00,EOP_R,3.000,99.940,-3.000,10.000\n\
         0+010.00,DAY_R,6.000,98.440,-6.000,10.000\n"
    );
    assert!(point_codes(&meta(), &bend(), "C1", &[section()], &Range { from: Some(20.0), ..Default::default() }).is_empty());
}

#[test]
fn slope_stake_rows() {
    // Ground at 99 everywhere: fill 1.000 at the origin, 0.940 at the edge,
    // cut 0.560 at the daylight; its slope (98.44 − 99.94) / 3 = −50 %.
    let r = slope_stakes(&meta(), &bend(), "C1", "EG", &[section()], &|_| Some(99.0), &Range::default());
    assert_eq!(r.groups[0].name.as_deref(), Some("Station 0+010.00"));
    assert_eq!(r.header[2], ("Target surface".into(), "EG".into()));
    assert_eq!(
        r.to_csv(),
        "Station,Code,Offset (m),Elevation (m),Ground (m),Cut/Fill (m),Slope (%)\n\
         0+010.00,Origin,0.000,100.000,99.000,1.000,\n\
         0+010.00,EOP_R,3.000,99.940,99.000,0.940,\n\
         0+010.00,DAY_R,6.000,98.440,99.000,-0.560,\n\
         0+010.00,Daylight Right,6.000,98.440,99.000,-0.560,-50.00\n"
    );
}

#[test]
fn shape_area_rows() {
    // Links: √(9 + 0.0036) + √(9 + 2.25) = 6.355 m.
    assert_eq!(
        shape_areas(&meta(), &bend(), "C1", &[section()], &Range::default()).to_csv(),
        "Station,Pave (m²),All Shapes (m²),Links,Link Length (m)\n0+010.00,0.900,0.900,2,6.355\n"
    );
}

#[test]
fn link_rows() {
    // Outward from the baseline: 0 → 3 m falls 0.06 (−2.00 %), 3 → 6 m
    // falls 1.50 (−50.00 %); lengths √(9 + 0.0036) and √(9 + 2.25).
    let r = links(&meta(), &bend(), "C1", &[section()], &Range::default());
    assert_eq!(r.header[1], ("Corridor".into(), "C1".into()));
    assert_eq!(
        r.to_csv(),
        "Station,Code,From,To,From Offset (m),From Elevation (m),To Offset (m),To Elevation (m),Length (m),Slope (%)\n\
         0+010.00,TOP,Origin,EOP_R,0.000,100.000,3.000,99.940,3.001,-2.00\n\
         0+010.00,TOP,EOP_R,DAY_R,3.000,99.940,6.000,98.440,3.354,-50.00\n\
         Total,,,,,,,,6.355,\n"
    );
    // A link listed inward and on the left still runs outward; a vertical
    // one has no slope.
    let mut s = section();
    s.placed.points = vec![("Origin".into(), 0.0, 0.0), ("EOP_L".into(), -3.0, -0.06), ("CURB".into(), -3.0, 0.09)];
    s.placed.links = vec![(1, 0), (1, 2)];
    s.placed.link_codes = vec![Some("TOP".into()), None];
    s.world = vec![(Point::new(0.0, 10.0), 100.0), (Point::new(3.0, 10.0), 99.94), (Point::new(3.0, 10.0), 100.09)];
    assert_eq!(
        links(&meta(), &bend(), "C1", &[s], &Range::default()).to_csv(),
        "Station,Code,From,To,From Offset (m),From Elevation (m),To Offset (m),To Elevation (m),Length (m),Slope (%)\n\
         0+010.00,TOP,Origin,EOP_L,0.000,100.000,-3.000,99.940,3.001,-2.00\n\
         0+010.00,,EOP_L,CURB,-3.000,99.940,-3.000,100.090,0.150,\n\
         Total,,,,,,,,3.151,\n"
    );
    assert!(links(&meta(), &bend(), "C1", &[section()], &Range { from: Some(20.0), ..Default::default() }).is_empty());
}

#[test]
fn region_rows() {
    let c: CorridorData = serde_json::from_str(
        r#"{"name":"C1","alignment":"A","profile":"FG","assembly":"Basic","frequency":10,
            "regions":[{"start":0,"end":50,"assembly":"Basic"},{"start":50,"end":150,"assembly":"Wide","frequency":5}]}"#,
    )
    .unwrap();
    let r = regions(&meta(), &bend(), &c);
    assert_eq!(r.header[2], ("Baseline".into(), "A / FG".into()));
    assert_eq!(
        r.to_csv(),
        "Region,Start Station,End Station,Length (m),Assembly,Frequency (m),Overrides\n\
         1,0+000.00,0+050.00,50.000,Basic,10.000,0\n\
         2,0+050.00,0+150.00,100.000,Wide,5.000,0\n\
         Total,,,150.000,,,\n"
    );
}

#[test]
fn mass_haul_reach_rows() {
    let reach = |from, to, ahead, closed, volume, moment, distance| Reach { from, to, level: 0.0, ahead, closed, volume, moment, distance, free: None };
    let mh = MassHaul {
        rows: vec![],
        balance: vec![100.0],
        reaches: vec![reach(0.0, 100.0, true, true, 500.0, 25_000.0, 50.0), reach(100.0, 178.54, false, false, 200.0, 4_000.0, 20.0)],
        end: -50.0,
        freehaul: None,
    };
    assert_eq!(
        mass_haul_reaches(&meta(), &bend(), "MH1", &mh).to_csv(),
        "Reach,From,To,Haul,Volume (m³),Haul Distance (m),Moment (m³·m),Free Haul (m³),Overhaul Volume (m³),Overhaul (m³·m)\n\
         1,0+000.00,0+100.00,Ahead,500.0,50.0,25000.0,,,\n\
         2,0+100.00,0+178.54,Back (open end),200.0,20.0,4000.0,,,\n\
         Total,,,,700.0,,29000.0,0.0,0.0,0.0\n\n\"Borrow at the end: 50.0 m³.\"\n"
    );
}

/// z = northing over a 10 m square: slope 100 % everywhere.
fn ramp(name: &str, def: Definition, z: impl Fn(f64) -> f64) -> SurfaceData {
    let pts: Vec<(Point, f64)> = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)].iter().map(|&(n, e)| (Point::new(n, e), z(n))).collect();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: def, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

#[test]
fn surface_band_rows() {
    let s = ramp("EG", Definition::Tin, |n| n);
    assert_eq!(
        surface_bands(&meta(), &s, false, 2, None).to_csv(),
        "Band,Minimum (m),Maximum (m),Area (m²),Share (%)\n1,0.000,5.000,50.000,50.00\n2,5.000,10.000,50.000,50.00\nTotal,,,100.000,100.00\n"
    );
    let by_break = surface_bands(&meta(), &s, false, 2, Some(vec![2.5]));
    assert_eq!(by_break.to_csv(), "Band,Minimum (m),Maximum (m),Area (m²),Share (%)\n1,0.000,2.500,25.000,25.00\n2,2.500,10.000,75.000,75.00\nTotal,,,100.000,100.00\n");
    let slope = surface_bands(&meta(), &s, true, 1, None);
    assert_eq!(slope.title, "Surface Slope Bands");
    assert_eq!(slope.to_csv(), "Band,Minimum (%),Maximum (%),Area (m²),Share (%)\n1,100.000,100.000,100.000,100.00\nTotal,,,100.000,100.00\n");
}

#[test]
fn volume_summary_rows() {
    let v = ramp("V1", Definition::TinVolume { base: "EG".into(), comparison: "FG".into() }, |_| 1.0);
    let eg = ramp("EG", Definition::Tin, |n| n);
    assert_eq!(
        volume_summary(&meta(), &[eg, v]).to_csv(),
        "Volume Surface,Base,Comparison,Cut (m³),Fill (m³),Net (fill positive) (m³),Area (m²)\nV1,EG,FG,0.000,100.000,100.000,100.000\nTotal,,,0.000,100.000,100.000,100.000\n"
    );
}

/// Hunt 3: a grid volume surface's row gave the volume of its drawn TIN,
/// which joins the cell centres and so stops half a cell short all round:
/// 1225 m³ over 1225 m² where RD_SURFVOLGRID had just printed 1600 over
/// 1600. The row is the cells' volume, the same as the command's.
#[test]
fn volume_summary_gives_a_grid_volume_surface_its_cells_not_its_tin() {
    let (eg, fg) = (ramp("EG", Definition::Tin, |_| 0.0), ramp("FG", Definition::Tin, |_| 1.0));
    let def = Definition::grid_volume("VG", "EG", "FG", &eg.tin, &fg.tin, 5.0, 5.0).unwrap();
    let grid = def.grid().unwrap().clone();
    assert_eq!(grid.cut_fill(), (0.0, 100.0, 100.0));
    let tin = grid.to_tin().unwrap();
    assert_eq!(tin.cut_fill_volume().2, 25.0, "the TIN joins the four cell centres");
    let vg = SurfaceData { name: "VG".into(), desc: None, definition: def, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
    assert_eq!(
        volume_summary(&meta(), &[eg, fg, vg]).to_csv(),
        "Volume Surface,Base,Comparison,Cut (m³),Fill (m³),Net (fill positive) (m³),Area (m²)\nVG,EG,FG,0.000,100.000,100.000,100.000\nTotal,,,0.000,100.000,100.000,100.000\n"
    );
}

#[test]
fn surface_point_rows() {
    let tin = Tin { vertices: vec![[1.0, 2.0, 3.0], [4.0, 5.0, -0.0001]], triangles: vec![] };
    assert_eq!(surface_points(&meta(), "EG", &tin).to_csv(), "Vertex,Northing (m),Easting (m),Elevation (m)\n1,1.000,2.000,3.000\n2,4.000,5.000,0.000\n");
}

fn store() -> (PointStore, Vec<DescKey>) {
    let store = PointStore {
        points: vec![cogo(1, 0.0, 0.0, Some(10.0), "TREE 5"), cogo(2, 3.0, 4.0, Some(11.0), "tree"), cogo(3, 3.0, 4.0, None, "MH")],
        groups: vec![PointGroup { name: "Trees".into(), points: vec![1, 2], ..Default::default() }],
        ..Default::default()
    };
    let keys = vec![DescKey { code: "TREE*".into(), layer: Some("V-TREE".into()), full: Some("Tree $1".into()), ..Default::default() }];
    (store, keys)
}

#[test]
fn point_list_rows() {
    let (s, keys) = store();
    let pts: Vec<&CogoPoint> = s.points.iter().collect();
    assert_eq!(
        point_list(&meta(), &s, &keys, &pts, None).to_csv(),
        "Point,Northing (m),Easting (m),Elevation (m),Raw Description,Full Description,Groups\n\
         1,0.000,0.000,10.000,TREE 5,Tree 5,Trees\n\
         2,3.000,4.000,11.000,tree,Tree,Trees\n\
         3,3.000,4.000,,MH,MH,\n"
    );
}

#[test]
fn point_inverse_rows() {
    // 1 → 2: 3-4-5, bearing atan(4/3) = N 53°07'48.4" E, up 1 m (20 %),
    // slope √26 = 5.099. 2 → 3: the same place, no elevation on 3.
    let (s, _) = store();
    let pts: Vec<&CogoPoint> = s.points.iter().collect();
    assert_eq!(
        point_inverse(&meta(), &pts, Some("Trees")).to_csv(),
        "From,To,Distance (m),Bearing,Elev. Change (m),Grade (%),Slope Distance (m)\n\
         1,2,5.000,\"N 53°07'48.4\"\" E\",1.000,20.000,5.099\n\
         2,3,0.000,,,,0.000\n\
         Total,,5.000,,,,5.099\n"
    );
}

#[test]
fn desc_key_summary_rows() {
    let (s, keys) = store();
    let pts: Vec<&CogoPoint> = s.points.iter().collect();
    assert_eq!(
        desc_key_summary(&meta(), &keys, &pts).to_csv(),
        "Code,Matched By,Layer,Points\nTREE*,key,V-TREE,2\nMH,no key,,1\nTotal,,,3\n"
    );
}

#[test]
fn a_station_range_wholly_off_the_alignment_is_refused_with_its_range() {
    let a = bend();
    let f = meta().stations;
    // Open, overlapping, touching and inside ranges pass.
    for r in [Range::default(), Range { from: Some(100.0), ..Default::default() }, Range { from: Some(-50.0), to: Some(10.0), step: None }, Range { from: Some(178.0), to: Some(500.0), step: None }, Range { to: Some(0.0), ..Default::default() }] {
        assert!(r.check_on(&a, &f).is_ok(), "{r:?}");
    }
    // Past the end, before the start: refused, naming the alignment's range.
    for r in [Range { from: Some(200.0), ..Default::default() }, Range { from: Some(300.0), to: Some(400.0), step: None }, Range { to: Some(-5.0), ..Default::default() }] {
        let e = r.check_on(&a, &f).unwrap_err();
        assert!(e.contains("outside A") && e.contains(&f.format(0.0)) && e.contains(&f.format(a.sta_end())), "{e}");
        assert!(e.contains("FROM=/TO="), "{e}");
    }
}
