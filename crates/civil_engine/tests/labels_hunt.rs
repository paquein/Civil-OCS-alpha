// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 15 (#1907): the engine values the label and table commands
//! print. Earthwork rows (average end area, cumulative totals), point
//! number ranges, surface label values (spot elevation, one-point slope and
//! two-point grade), and station/offset lookups past a station equation.
//! Hand values are exact arithmetic checked to `EPS`.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::points::parse_range;
use civil_engine::section::average_end_area;
use civil_engine::surface::Tin;
use civil_engine::Point;

const EPS: f64 = 1e-9;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

/// A plane rising 10 m per 100 m east over [0,100]×[0,100].
fn plane() -> Tin {
    let pts = [(0.0, 0.0, 100.0), (0.0, 100.0, 110.0), (100.0, 0.0, 100.0), (100.0, 100.0, 110.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// The earthwork table's rows: between consecutive sections, the cut and
/// fill volumes are the mean area over the distance, and each row's
/// cumulative totals carry the volumes before it. The first row has no
/// volume, as the table shows it.
#[test]
fn volume_rows_hand_areas_and_totals() {
    // (station, cut area, fill area): 0 m²/0 m², 2/0, 4/1 and 0/3 at 0, 10,
    // 30 and 40 m.
    let rows = average_end_area(&[(0.0, 0.0, 0.0), (10.0, 2.0, 0.0), (30.0, 4.0, 1.0), (40.0, 0.0, 3.0)]);
    assert_eq!(rows.len(), 4);
    let hand = [
        // station, cut, fill, cum cut, cum fill
        (0.0, 0.0, 0.0, 0.0, 0.0),
        (10.0, (0.0 + 2.0) / 2.0 * 10.0, 0.0, 10.0, 0.0),
        (30.0, (2.0 + 4.0) / 2.0 * 20.0, (0.0 + 1.0) / 2.0 * 20.0, 70.0, 10.0),
        (40.0, (4.0 + 0.0) / 2.0 * 10.0, (1.0 + 3.0) / 2.0 * 10.0, 90.0, 30.0),
    ];
    for (r, &(s, cut, fill, cc, cf)) in rows.iter().zip(&hand) {
        close(r.station, s);
        close(r.cut, cut);
        close(r.fill, fill);
        close(r.cum_cut, cc);
        close(r.cum_fill, cf);
        // Cum Net is cum fill − cum cut (fill positive), as the table prints it.
        close(civil_engine::section::net(r.cum_cut, r.cum_fill), cf - cc);
    }
    // The second row's fill is exactly zero, not a rounded NaN from a gap.
    assert_eq!(rows[1].fill, 0.0);
}

/// Every value on a section table row is finite for finite input, and a
/// downhill section (a station before the last, as a hand edit could give)
/// keeps its sign rather than hiding it.
#[test]
fn volume_rows_are_finite() {
    let rows = average_end_area(&[(30.0, 2.0, 1.0), (20.0, 4.0, 3.0)]);
    close(rows[1].cut, (2.0 + 4.0) / 2.0 * -10.0);
    close(rows[1].fill, (1.0 + 3.0) / 2.0 * -10.0);
    for r in &rows {
        for v in [r.station, r.cut_area, r.fill_area, r.cut, r.fill, r.cum_cut, r.cum_fill] {
            assert!(v.is_finite(), "{v}");
        }
    }
}

/// Point number ranges for RD_POINTTABLE: ascending, deduplicated, and
/// refused when backwards, empty or too long.
#[test]
fn point_number_ranges_for_a_table() {
    assert_eq!(parse_range("3,1-2,2").unwrap(), [1, 2, 3]);
    assert_eq!(parse_range(" 5 , 7-8 ").unwrap(), [5, 7, 8]);
    assert_eq!(parse_range("1-3,5").unwrap(), [1, 2, 3, 5]);
    assert!(parse_range("").is_err());
    assert!(parse_range(",,").is_err());
    assert!(parse_range("0").is_err(), "numbers start at 1");
    assert!(parse_range("5-3").is_err(), "backwards");
    assert!(parse_range("1-1000002").is_err(), "too long");
    assert!(parse_range("1-x").is_err(), "not a number");
}

/// Surface label values: a spot elevation is the triangle's interpolation,
/// a one-point slope the triangle's gradient (%) with its downhill
/// azimuth, and a two-point slope the rise over the plan distance. A point
/// off the surface has no value at all (the label shows "?").
#[test]
fn surface_label_values_hand() {
    let t = plane();
    close(t.elevation_at(Point::new(50.0, 50.0)).unwrap(), 105.0);
    close(t.elevation_at(Point::new(100.0, 100.0)).unwrap(), 110.0);
    close(t.elevation_at(Point::new(0.0, 100.0)).unwrap(), 110.0);
    // 10 m over 100 m is 10 %; it falls to the west (azimuth 270°).
    let (slope, az) = t.slope_at(Point::new(50.0, 50.0)).unwrap();
    close(slope, 10.0);
    close(az.expect("a slope has a downhill direction") * 180.0 / std::f64::consts::PI, 270.0);
    // Rising east is positive, the other way negative.
    close(t.grade_between(Point::new(50.0, 0.0), Point::new(50.0, 100.0)).unwrap(), 10.0);
    close(t.grade_between(Point::new(50.0, 100.0), Point::new(50.0, 0.0)).unwrap(), -10.0);
    // Off the surface, or the same point twice: no value.
    assert!(t.elevation_at(Point::new(200.0, 200.0)).is_none());
    assert!(t.slope_at(Point::new(200.0, 200.0)).is_none());
    assert!(t.grade_between(Point::new(10.0, 10.0), Point::new(10.0, 10.0)).is_none());
    assert!(t.grade_between(Point::new(10.0, 10.0), Point::new(200.0, 200.0)).is_none());

    // A flat triangle: 0 % and no downhill direction.
    let flat_pts = [(0.0, 0.0, 5.0), (0.0, 100.0, 5.0), (100.0, 0.0, 5.0)].iter().map(|&(n, e, z)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let flat = Tin::build(&flat_pts, &[], 1e9, 180.0).unwrap().0;
    let (slope, az) = flat.slope_at(Point::new(20.0, 20.0)).unwrap();
    close(slope, 0.0);
    assert!(az.is_none(), "flat ground has no downhill direction");
    close(flat.elevation_at(Point::new(20.0, 20.0)).unwrap(), 5.0);
}

/// Station/offset labels across a station equation: the station is the
/// displayed one (past the jump), and the offset is positive to the right
/// of travel and negative to the left.
#[test]
fn station_offset_past_an_equation() {
    // East-running 300 m from (n, e) = (0, 0); displayed 1+050 becomes
    // 1+150 at internal 50 once 1000 m is the start station.
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 300.0), None)];
    let a = Alignment::new(&AlignmentData {
        name: Some("Main".into()),
        sta_start: Some(1000.0),
        coord_geom: from_pis(&pis).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }],
        ..Default::default()
    })
    .unwrap();
    // North of the line is the left (negative), south the right.
    let (s, o) = a.station_offset(Point::new(5.0, 120.0)).unwrap();
    close(s, 1220.0);
    close(o, -5.0);
    let (s, o) = a.station_offset(Point::new(-7.0, 60.0)).unwrap();
    close(s, 1160.0);
    close(o, 7.0);
    let (s, o) = a.station_offset(Point::new(0.0, 60.0)).unwrap();
    close(s, 1160.0);
    assert_eq!(o, 0.0, "on the alignment");
    // Before the start or past the end: not beside it.
    assert!(a.station_offset(Point::new(0.0, -5.0)).is_none());
    assert!(a.station_offset(Point::new(0.0, 320.0)).is_none());
}

/// The label rows' station text uses displayed stations after an equation,
/// so every label on an alignment agrees with the alignment's own labels.
#[test]
fn displayed_stations_for_label_text() {
    use civil_engine::format::format_station;
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
    let a = Alignment::new(&AlignmentData {
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(format_station(a.internal_to_station(40.0), 2), "0+040.00");
    assert_eq!(format_station(a.internal_to_station(60.0), 2), "0+160.00");
    // A station in the gap reads as the equation's ahead value.
    assert_eq!(format_station(a.internal_to_station(50.0), 2), "0+150.00");
}
