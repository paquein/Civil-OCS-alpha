// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 16 (#1937): sample lines, surface sections and material
//! quantities at the engine level. Stations across a station equation's
//! gap (Road keeps the generated multiples, which all map to the equation
//! point), surface sections on a hand plane and off it, and the average end
//! area and material quantity rows. Hand values are exact arithmetic
//! checked to `EPS`.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::corridor::quantities;
use civil_engine::section::{average_end_area, elevation_at, sections, SampleLine, SampleLines};
use civil_engine::surface::{Tin, TinIndex};
use civil_engine::Point;

const EPS: f64 = 1e-9;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

/// A straight east-running alignment `len` m; with `equation`, displayed
/// 0+050 becomes 1+150 at internal 50.
fn line(len: f64, equation: bool) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![StaEquationData { sta_back: 50.0, sta_ahead: 150.0, sta_internal: Some(50.0), desc: None }];
    }
    Alignment::new(&data).unwrap()
}

/// A plane rising 10 m per 10 m east over northing 0..10 and easting
/// 0..10, as two triangles: z = e.
fn plane() -> Tin {
    Tin {
        vertices: vec![[0.0, 0.0, 0.0], [0.0, 10.0, 10.0], [10.0, 0.0, 0.0], [10.0, 10.0, 10.0]],
        triangles: vec![[0, 1, 2], [1, 3, 2]],
    }
}

/// A sample line pointing east at northing 5, ten metres each side of
/// easting 5, so it crosses the whole plane: offsets -5..5.
fn crossing_line() -> SampleLine {
    SampleLine { station: 0.0, left: Point::new(5.0, -5.0), center: Point::new(5.0, 5.0), right: Point::new(5.0, 15.0) }
}

/// A group every `inc` metres: the displayed stations across an equation
/// keep the generated multiples inside its gap, as Road's do, and those
/// all map to the equation point. The distances along the alignment (the
/// internal stations) stay the increments, which is what a volume needs.
#[test]
fn sample_line_stations_across_a_station_equation() {
    let a = line(100.0, true);
    let mut g = SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    let stations = g.stations(&a).unwrap();
    let want: Vec<f64> = (0..=20).map(|k| k as f64 * 10.0).collect();
    assert_eq!(stations, want, "every 10 m of displayed station, gap included");

    // The gap's multiples (60..140) and the ahead end (150) all sit on the
    // equation point, which is internal 50; the lines there are duplicates
    // in geometry with their own displayed station, as Road generates them.
    let lines = g.lines(&a).unwrap();
    assert_eq!(lines.len(), stations.len());
    let at_equation: Vec<&SampleLine> = lines.iter().filter(|l| a.station_to_internal(l.station) == 50.0).collect();
    assert_eq!(at_equation.len(), 11, "0+050, the nine gap multiples and 1+150: {}", at_equation.iter().map(|l| l.station).collect::<Vec<_>>().len());
    for l in &at_equation {
        assert_eq!(l.center, at_equation[0].center, "station {} left the equation point", l.station);
    }
    // Distances along the alignment: first 50 m are 1:1, then the gap
    // collapses (the duplicate lines add no distance), then 1:1 again.
    let internal: Vec<f64> = lines.iter().map(|l| a.station_to_internal(l.station)).collect();
    for w in internal.windows(2) {
        let d = w[1] - w[0];
        assert!(d == 0.0 || (d - 10.0).abs() <= EPS, "{d}");
    }
    close(internal[5], 50.0);
    close(internal[6], 50.0);
    close(internal.last().copied().unwrap(), 100.0);

    // An explicit ADD or FROM/TO inside the gap is refused, naming the
    // group and what to change: those stations are not places on the road.
    let mut add = g.clone();
    add.extra = vec![60.0];
    let e = add.stations(&a).unwrap_err().to_string();
    assert!(e.contains("'SL'") && e.contains("ADD station") && e.contains("gap"), "{e}");
    let mut from = g.clone();
    from.start = Some(60.0);
    let e = from.stations(&a).unwrap_err().to_string();
    assert!(e.contains("FROM") && e.contains("gap"), "{e}");
}

/// A group every `inc` metres on an alignment without an equation keeps
/// the distances it shows, and the hostile values are refused rather than
/// making an endless list.
#[test]
fn sample_line_stations_plain_and_hostile() {
    let a = line(40.0, false);
    let mut g = SampleLines::new("SL", "Main Road");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (10.0, 10.0, 10.0);
    // The ends, the geometry points (the line's 0 and 40) and every 10 m.
    assert_eq!(g.stations(&a).unwrap(), vec![0.0, 10.0, 20.0, 30.0, 40.0]);

    let mut bad = g.clone();
    bad.inc_tangent = 0.0;
    assert!(bad.stations(&a).unwrap_err().to_string().contains("Increment for Line must be positive"));
    bad.inc_tangent = f64::NAN;
    assert!(bad.stations(&a).unwrap_err().to_string().contains("Increment for Line must be positive"));
    let mut width = g.clone();
    (width.left, width.right) = (0.0, 0.0);
    assert!(width.stations(&a).unwrap_err().to_string().contains("widths must be positive"));
    let mut far = g.clone();
    far.extra = vec![50.0];
    assert!(far.stations(&a).unwrap_err().to_string().contains("outside the alignment"));
    far.extra = vec![f64::INFINITY];
    assert!(far.stations(&a).unwrap_err().to_string().contains("not a number"));
}

/// Sections of a hand plane: the run crosses where the plane starts and
/// ends, its offsets are measured from the line's centre, and elevations
/// interpolate exactly. A line beside the plane has no section.
#[test]
fn surface_sections_hand_values() {
    let tin = plane();
    let idx = TinIndex::new(&tin);
    let runs = crossing_line().section(&idx);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let want = [(-5.0, 0.0), (0.0, 5.0), (5.0, 10.0)];
    assert_eq!(runs[0].len(), want.len(), "the chord's centre vertex is kept: {runs:?}");
    for (got, want) in runs[0].iter().zip(&want) {
        close(got.0, want.0);
        close(got.1, want.1);
    }
    close(elevation_at(&runs, 0.0).unwrap(), 5.0);
    close(elevation_at(&runs, 5.0).unwrap(), 10.0);
    assert!(elevation_at(&runs, 6.0).is_none());

    // Every surface is sampled along the same line, in the project's order.
    let doubled = Tin { vertices: tin.vertices.iter().map(|v| [v[0], v[1], v[2] * 2.0]).collect(), triangles: tin.triangles.clone() };
    let both = sections(&[crossing_line()], &[("one", &tin), ("two", &doubled)]);
    assert_eq!(both.len(), 1);
    let per_surface = &both[0];
    assert_eq!(per_surface.len(), 2);
    assert_eq!(per_surface[0].0, "one");
    for (got, want) in per_surface[0].1[0].iter().zip(&[(-5.0, 0.0), (0.0, 5.0), (5.0, 10.0)]) {
        close(got.0, want.0);
        close(got.1, want.1);
    }
    for (got, want) in per_surface[1].1[0].iter().zip(&[(-5.0, 0.0), (0.0, 10.0), (5.0, 20.0)]) {
        close(got.0, want.0);
        close(got.1, want.1);
    }

    // A line 50 m north of the plane crosses nothing.
    let beside = SampleLine { station: 0.0, left: Point::new(55.0, -5.0), center: Point::new(55.0, 5.0), right: Point::new(55.0, 15.0) };
    assert!(beside.section(&idx).is_empty());

    // A section line that repeats a crossing on a triangle edge is deduped.
    let edge = SampleLine { station: 0.0, left: Point::new(5.0, 0.0), center: Point::new(5.0, 0.0), right: Point::new(5.0, 10.0) };
    for run in edge.section(&idx) {
        for w in run.windows(2) {
            assert!((w[1].0 - w[0].0).abs() > 1e-9, "repeated offset in {run:?}");
        }
    }
}

/// Average end area on hand rows, and the rows a station equation's
/// internal (continuous) stations give: the same section seen again at the
/// equation point adds no volume.
#[test]
fn volume_rows_hand_values_and_equation_spacing() {
    let rows = average_end_area(&[(0.0, 2.0, 4.0), (10.0, 4.0, 2.0)]);
    close(rows[0].cut, 0.0);
    close(rows[1].cut, (2.0 + 4.0) / 2.0 * 10.0);
    close(rows[1].fill, (4.0 + 2.0) / 2.0 * 10.0);
    close(rows[1].cum_cut, 30.0);
    close(rows[1].cum_fill, 30.0);

    // A group across the equation, by internal stations: 0..50, the
    // equation point repeated, then 50..100 (the gap's distance is zero).
    let areas = [(0.0, 3.5, 0.0), (10.0, 3.5, 0.0), (20.0, 0.0, 3.5), (30.0, 0.0, 3.5), (40.0, 3.5, 0.0), (50.0, 3.5, 0.0)];
    let rows = average_end_area(&areas);
    close(rows.last().unwrap().cum_cut, 3.5 * 30.0);
    close(rows.last().unwrap().cum_fill, 3.5 * 20.0);
}

/// Material quantities on hand areas: a material missing at a station
/// counts zero there, and the cumulative totals are the volumes before
/// each row.
#[test]
fn material_quantities_hand_values() {
    let q = quantities(&[
        (0.0, vec![("Asphalt".into(), 1.0), ("Base".into(), 2.0)]),
        (10.0, vec![("Asphalt".into(), 3.0)]),
        (20.0, vec![("Asphalt".into(), 2.0), ("Base".into(), 2.0)]),
    ]);
    assert_eq!(q.materials, ["Asphalt", "Base"]);
    let hand = [
        // Asphalt area, volume, cumulative; Base the same.
        (1.0, 0.0, 0.0, 2.0, 0.0, 0.0),
        (3.0, (1.0 + 3.0) / 2.0 * 10.0, 20.0, 0.0, (2.0 + 0.0) / 2.0 * 10.0, 10.0),
        (2.0, (3.0 + 2.0) / 2.0 * 10.0, 45.0, 2.0, (0.0 + 2.0) / 2.0 * 10.0, 20.0),
    ];
    for (r, &(a_area, a_vol, a_cum, b_area, b_vol, b_cum)) in q.rows.iter().zip(&hand) {
        assert_eq!(r.area, [a_area, b_area], "{r:?}");
        close(r.volume[0], a_vol);
        close(r.cumulative[0], a_cum);
        close(r.volume[1], b_vol);
        close(r.cumulative[1], b_cum);
    }
    // The engine spaces by the numbers it is given, so a caller passing
    // displayed stations across an equation would count its jump as
    // distance; the commands pass internal stations instead.
    let displayed = quantities(&[(50.0, vec![("M".into(), 3.5)]), (60.0, vec![("M".into(), 3.5)])]);
    close(displayed.rows.last().unwrap().cumulative[0], 35.0);
    let internal = quantities(&[(50.0, vec![("M".into(), 3.5)]), (50.0, vec![("M".into(), 3.5)])]);
    close(internal.rows.last().unwrap().cumulative[0], 0.0);
}
