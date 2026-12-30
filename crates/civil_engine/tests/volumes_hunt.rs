// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 11 (#1855): sample lines, sections and volumes at the engine
//! level. Station generation (increments, geometry points, station
//! equations, gaps, extra stations), section sampling of a TIN, the areas
//! between two sections, and the average end area volumes, on flat and
//! hand-computable prism and frustum cases; the sample line group through a
//! save and load.

use std::path::{Path, PathBuf};

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::{AlignmentData, StaEquationData};
use civil_engine::alignment::Alignment;
use civil_engine::section::{area_between, average_end_area, elevation_at, sections, SampleLines};
use civil_engine::surface::{Tin, TinIndex};
use civil_engine::Point;

/// Hand values here are exact arithmetic; the TIN pipeline should stay
/// within this of them (it is float maths on straight lines and planes).
const EPS: f64 = 1e-9;

/// A straight alignment running north: station `sta_start` is northing 0,
/// so a sample line's centre is (northing = station - sta_start, easting 0),
/// its left end west and its right end east.
fn north(len: f64, sta_start: f64) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(len, 0.0), None)];
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(sta_start), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
}

/// 100 m of north-running line with a station equation: displayed `back`
/// becomes `ahead` at internal station `at`.
fn with_equation(back: f64, ahead: f64, at: f64) -> Alignment {
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    let data = AlignmentData {
        name: Some("A".into()),
        sta_start: Some(0.0),
        coord_geom: from_pis(&pis).unwrap(),
        sta_equations: vec![StaEquationData { sta_back: back, sta_ahead: ahead, sta_internal: Some(at), desc: None }],
        ..Default::default()
    };
    Alignment::new(&data).unwrap()
}

/// A flat TIN at `z` over the rectangle `n0..n1 × e0..e1`.
fn flat(n0: f64, n1: f64, e0: f64, e1: f64, z: f64) -> Tin {
    let pts = [(n0, e0), (n0, e1), (n1, e0), (n1, e1)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    Tin::build(&pts, &[], 1e9, 180.0).unwrap().0
}

/// A sample line group of `north`-style alignment `A` with the given
/// increment (all three) and widths.
fn group(inc: f64, left: f64, right: f64) -> SampleLines {
    let mut g = SampleLines::new("S", "A");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (inc, inc, inc);
    (g.left, g.right) = (left, right);
    g
}

/// Sections of one surface along a group's lines, as runs.
fn runs_of(lines: &[civil_engine::section::SampleLine], t: &Tin) -> Vec<Vec<Vec<(f64, f64)>>> {
    let idx = TinIndex::new(t);
    lines.iter().map(|l| l.section(&idx)).collect()
}

// --- Volumes: average end area, hand prism and frustum ---

#[test]
fn average_end_area_prism_and_frustum_hand_values() {
    // A prism: the same cut and fill areas at every station. 10 m² cut over
    // 20 m + 30 m = 500 m³; 5 m² fill over the same = 250 m³.
    let rows = average_end_area(&[(0.0, 10.0, 5.0), (20.0, 10.0, 5.0), (50.0, 10.0, 5.0)]);
    assert_eq!(rows.len(), 3);
    // The first row is the datum: no volume before it.
    assert_eq!((rows[0].cut, rows[0].fill, rows[0].cum_cut, rows[0].cum_fill), (0.0, 0.0, 0.0, 0.0));
    assert!((rows[1].cut - 200.0).abs() < EPS && (rows[1].fill - 100.0).abs() < EPS, "{rows:?}");
    assert!((rows[2].cut - 300.0).abs() < EPS && (rows[2].fill - 150.0).abs() < EPS, "{rows:?}");
    assert!((rows[2].cum_cut - 500.0).abs() < EPS && (rows[2].cum_fill - 250.0).abs() < EPS, "{rows:?}");

    // A frustum: the area grows linearly, the one shape average end area is
    // exact for. Cut areas 0 → 10 → 40 over 10 m + 15 m:
    // (0+10)/2×10 + (10+40)/2×15 = 50 + 375 = 425 m³. Fill 0 → 20 → 50:
    // 100 + 525 = 625 m³.
    let rows = average_end_area(&[(0.0, 0.0, 0.0), (10.0, 10.0, 20.0), (25.0, 40.0, 50.0)]);
    assert!((rows[1].cut - 50.0).abs() < EPS && (rows[1].fill - 100.0).abs() < EPS, "{rows:?}");
    assert!((rows[2].cut - 375.0).abs() < EPS && (rows[2].fill - 525.0).abs() < EPS, "{rows:?}");
    assert!((rows[2].cum_cut - 425.0).abs() < EPS && (rows[2].cum_fill - 625.0).abs() < EPS, "{rows:?}");
    // Cut and fill are independent: a pure cut never adds to the fill.
    let rows = average_end_area(&[(0.0, 2.0, 0.0), (10.0, 4.0, 0.0)]);
    assert_eq!((rows[1].cut, rows[1].fill, rows[1].cum_fill), (30.0, 0.0, 0.0));
}

#[test]
fn average_end_area_uneven_stations_gaps_and_no_nan() {
    // Unequal lengths use each pair's own difference: 7.5 m then 22.5 m.
    let rows = average_end_area(&[(0.0, 10.0, 0.0), (7.5, 10.0, 0.0), (30.0, 10.0, 0.0)]);
    assert!((rows[1].cut - 75.0).abs() < EPS && (rows[2].cut - 225.0).abs() < EPS, "{rows:?}");

    // A gap in the stations is bridged by one average end area segment over
    // the whole true length, not split at a station that isn't there:
    // 10 → 30 m carries (10+30)/2 × 20 = 400 m³.
    let rows = average_end_area(&[(0.0, 10.0, 0.0), (10.0, 10.0, 0.0), (30.0, 30.0, 0.0)]);
    assert!((rows[2].cut - 400.0).abs() < EPS, "{rows:?}");

    // Two rows at one station add nothing (an extra station landed on a
    // generated one), and a single row has no volume at all.
    let rows = average_end_area(&[(5.0, 3.0, 4.0), (5.0, 3.0, 4.0), (15.0, 3.0, 4.0)]);
    assert_eq!((rows[1].cut, rows[1].fill, rows[1].cum_cut, rows[1].cum_fill), (0.0, 0.0, 0.0, 0.0));
    assert!((rows[2].cut - 30.0).abs() < EPS && (rows[2].fill - 40.0).abs() < EPS, "{rows:?}");
    let rows = average_end_area(&[(10.0, 2.0, 3.0)]);
    assert_eq!((rows.len(), rows[0].cut, rows[0].fill), (1, 0.0, 0.0));

    // Realistic float areas keep every result finite, and cut/fill volumes
    // never go negative for ascending stations.
    let areas: Vec<(f64, f64, f64)> = (0..200).map(|i| (i as f64 * 7.3, 1234.5678 / (i as f64 + 1.0), 0.000_123_456)).collect();
    let rows = average_end_area(&areas);
    assert!(rows.iter().all(|r| r.cut.is_finite() && r.fill.is_finite() && r.cum_cut.is_finite() && r.cum_fill.is_finite()), "{rows:?}");
    assert!(rows.iter().all(|r| r.cut >= 0.0 && r.fill >= 0.0), "{rows:?}");
}

// --- Areas between two sections, hand prism and frustum shapes ---

#[test]
fn area_between_hand_prism_and_frustum_sections() {
    // A flat 10 m road 1 m above flat ground: a 10 m² prism end, cut only.
    let road = vec![vec![(-5.0, 1.0), (5.0, 1.0)]];
    let ground = vec![vec![(-20.0, 0.0), (20.0, 0.0)]];
    assert!((area_between(&road, &ground) - 10.0).abs() < EPS);
    assert_eq!(area_between(&ground, &road), 0.0);

    // A frustum-shaped end: the design rises from 3 m to 1 m above the
    // ground over 8 m: (3 + 1)/2 × 8 = 16 m².
    let top = vec![vec![(-4.0, 3.0), (4.0, 1.0)]];
    assert!((area_between(&top, &ground) - 16.0).abs() < EPS, "{}", area_between(&top, &ground));
    assert_eq!(area_between(&ground, &top), 0.0);

    // The lines cross at offset 0: a ½×4×1 = 2 m² triangle each way.
    let crossing = vec![vec![(-4.0, -1.0), (4.0, 1.0)]];
    let flat4 = vec![vec![(-4.0, 0.0), (4.0, 0.0)]];
    assert!((area_between(&crossing, &flat4) - 2.0).abs() < EPS, "{}", area_between(&crossing, &flat4));
    assert!((area_between(&flat4, &crossing) - 2.0).abs() < EPS, "{}", area_between(&flat4, &crossing));

    // The ground is narrower than the design: only where both exist counts.
    let narrow = vec![vec![(-3.0, 0.0), (3.0, 0.0)]];
    assert!((area_between(&road, &narrow) - 6.0).abs() < EPS, "{}", area_between(&road, &narrow));

    // A gap in the ground under the road: 4 m covered each side of a 2 m
    // gap at 1 m high = 8 m².
    let gappy = vec![vec![(-20.0, 0.0), (-1.0, 0.0)], vec![(1.0, 0.0), (20.0, 0.0)]];
    assert!((area_between(&road, &gappy) - 8.0).abs() < EPS, "{}", area_between(&road, &gappy));

    // No overlap at all: zero, finite, no NaN from the empty intersection.
    let away = vec![vec![(30.0, 0.0), (40.0, 0.0)]];
    assert_eq!(area_between(&road, &away), 0.0);
    // A design that is one point (a damaged or empty corridor section) has
    // no area either.
    let point = vec![vec![(0.0, 1.0)]];
    assert_eq!(area_between(&point, &ground), 0.0);
    assert_eq!(area_between(&ground, &point), 0.0);

    // Overlapping runs are not joined across their gap.
    let split_top = vec![vec![(-5.0, 1.0), (-1.0, 1.0)], vec![(1.0, 1.0), (5.0, 1.0)]];
    assert!((area_between(&split_top, &ground) - 8.0).abs() < EPS);
}

// --- Sample line stations ---

#[test]
fn sample_stations_defaults_increments_and_extras() {
    let a = north(100.0, 500.0);
    let mut g = group(25.0, 15.0, 30.0);
    // Both ends and every multiple of the increment: the whole alignment.
    assert_eq!(g.stations(&a).unwrap(), [500.0, 525.0, 550.0, 575.0, 600.0]);
    // Extra stations are added, sorted and collapsed when within 1 µm.
    g.extra = vec![512.5, 600.0, 512.500_000_1, 500.0];
    assert_eq!(g.stations(&a).unwrap(), [500.0, 512.5, 525.0, 550.0, 575.0, 600.0]);
    // Outside the alignment is refused, naming the station.
    for s in [499.0, 601.0] {
        let mut g = group(25.0, 15.0, 30.0);
        g.extra = vec![s];
        let e = g.stations(&a).unwrap_err().to_string();
        assert!(e.contains(&format!("Station {s}")) && e.contains("outside the alignment"), "{e}");
    }
    // A range of its own: FROM/TO, and the default shows the geometry's end
    // (the alignment here is exactly 100 m).
    let mut g = group(20.0, 15.0, 30.0);
    g.start = Some(530.0);
    g.end = Some(580.0);
    assert_eq!(g.stations(&a).unwrap(), [530.0, 540.0, 560.0, 580.0]);
    // The increment has to be a positive, finite number.
    for bad in [0.0, -10.0, f64::NAN, f64::INFINITY] {
        let g = group(bad, 15.0, 30.0);
        assert!(g.stations(&a).is_err(), "increment {bad}");
    }
    // Widths: both lengths not negative, and not both zero.
    for (l, r) in [(-1.0, 20.0), (20.0, -1.0), (0.0, 0.0)] {
        let g = group(10.0, l, r);
        assert!(g.stations(&a).is_err(), "{l}/{r}");
    }
    let g = group(10.0, 0.0, 20.0);
    assert!(g.stations(&a).is_ok(), "a one-sided group is allowed");
}

#[test]
fn sample_stations_follow_each_element_type() {
    // 100 m into a 90° right curve of radius 50, then 50 m out. The curve
    // is 50 × π/2 = 78.5398 m, so the alignment is 178.5398 m long.
    let pis = [
        Pi::new(Point::new(0.0, 0.0), None),
        Pi::new(Point::new(100.0, 0.0), Some(50.0)),
        Pi::new(Point::new(100.0, -100.0), None),
    ];
    let a = Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let curve = 50.0 * std::f64::consts::FRAC_PI_2;
    let end = 50.0 + curve + 50.0;
    let mut g = SampleLines::new("S", "A");
    (g.inc_tangent, g.inc_curve, g.inc_spiral) = (20.0, 5.0, 5.0);
    let st = g.stations(&a).unwrap();
    // Line multiples of 20 in 0..50, then 5s through the curve (50..128.54),
    // then line multiples of 20 again, plus both ends and both tangent
    // points (0, 50, 128.5398, 178.5398).
    let mut want = vec![0.0, 20.0, 40.0, 50.0];
    want.extend((0..=15).map(|i| 50.0 + 5.0 * i as f64)); // 50 .. 125
    want.extend([curve + 50.0, 140.0, 160.0, end]);
    want.sort_by(f64::total_cmp);
    want.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
    assert_eq!(st.len(), want.len(), "{st:?}");
    for (x, y) in st.iter().zip(&want) {
        assert!((x - y).abs() < 1e-9, "{st:?}\n{want:?}");
    }
    // Every station resolves to a real point, and the lines are perpendicular
    // to the alignment there (the left end is 15 m out on the left).
    g.left = 15.0;
    g.right = 15.0;
    for l in g.lines(&a).unwrap() {
        assert!((l.center.distance(l.left) - 15.0).abs() < 1e-9 && (l.center.distance(l.right) - 15.0).abs() < 1e-9);
    }
}

#[test]
fn stations_in_a_station_equation_gap_follow_road() {
    // Displayed 0+050 becomes 1+150 at the same physical point. Road's
    // generate_stations keeps the multiples of the increment inside that
    // gap (the golden case `lcl_ccw_equation` has them), so the port keeps
    // them too: stations 0+060 to 1+140 all map onto the equation point.
    let a = with_equation(50.0, 150.0, 50.0);
    let g = group(10.0, 20.0, 20.0);
    let st = g.stations(&a).unwrap();
    assert_eq!(st, (0..=20).map(|i| i as f64 * 10.0).collect::<Vec<_>>(), "{st:?}");

    // The back value (50), the nine gap multiples (60..140) and the ahead
    // value (150) all sit on the equation point: eleven lines on one point,
    // which is what Road's region would draw too.
    let lines = g.lines(&a).unwrap();
    assert_eq!(lines.len(), 21);
    let at_equation: Vec<_> = lines.iter().filter(|l| l.center == lines[5].center).collect();
    assert_eq!(at_equation.len(), 11, "{:?}", at_equation.iter().map(|l| l.station).collect::<Vec<_>>());
    assert!(at_equation.iter().all(|l| (50.0..=150.0).contains(&l.station)));
    // The physical station after the equation is true 100 m at display 200,
    // so the group reaches the alignment's end.
    assert_eq!(lines.last().unwrap().center.n, 100.0);

    // An extra station in the gap is our own option (Civil 3D's "at a
    // station"), not Road's, and is refused rather than piled onto the
    // equation point; the ahead value itself is a real station, and a
    // FROM inside the gap is refused by the station generator.
    let mut g = group(10.0, 20.0, 20.0);
    g.extra = vec![60.0];
    let e = g.stations(&a).unwrap_err().to_string();
    assert!(e.contains("station equation") && e.contains("60"), "{e}");
    let mut g = group(10.0, 20.0, 20.0);
    g.extra = vec![150.0];
    assert!(g.stations(&a).is_ok());
    let mut g = group(10.0, 20.0, 20.0);
    g.start = Some(60.0);
    assert!(g.stations(&a).is_err());
}

/// A station stored when the group was saved, put in an equation's gap by
/// an equation added later: the refusal names the group and what to change,
/// so a damaged group is not just "Station 60 is in the gap".
#[test]
fn stored_group_stations_in_an_equation_gap_name_the_group() {
    let a = with_equation(50.0, 150.0, 50.0);
    let mut g = group(10.0, 20.0, 20.0);
    g.name = "Edge Lines".into();
    g.extra = vec![60.0];
    let e = g.stations(&a).unwrap_err().to_string();
    assert!(e.contains("Sample line group 'Edge Lines'"), "{e}");
    assert!(e.contains("ADD station 0+060.00"), "{e}");
    assert!(e.contains("RD_SAMPLELINES") && e.contains("RD_ALIGNSTATION"), "{e}");
    for (opt, from) in [("FROM", (Some(60.0), None)), ("TO", (None, Some(60.0)))] {
        let mut g = group(10.0, 20.0, 20.0);
        g.name = "Edge Lines".into();
        (g.start, g.end) = from;
        let e = g.stations(&a).unwrap_err().to_string();
        assert!(e.contains("Sample line group 'Edge Lines'"), "{opt}: {e}");
        assert!(e.contains(&format!("{opt} station 0+060.00")), "{opt}: {e}");
        assert!(e.contains("RD_SAMPLELINES") && e.contains("RD_ALIGNSTATION"), "{opt}: {e}");
    }
}

#[test]
fn non_finite_stations_are_refused() {
    let a = north(100.0, 0.0);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut g = group(10.0, 20.0, 20.0);
        g.extra = vec![bad];
        assert!(g.stations(&a).is_err(), "extra {bad}");
        let mut g = group(10.0, 20.0, 20.0);
        g.start = Some(bad);
        assert!(g.stations(&a).is_err(), "start {bad}");
        let mut g = group(10.0, 20.0, 20.0);
        g.end = Some(bad);
        assert!(g.stations(&a).is_err(), "end {bad}");
        let mut g = group(10.0, 20.0, 20.0);
        (g.inc_tangent, g.inc_curve, g.inc_spiral) = (bad, 10.0, 10.0);
        assert!(g.stations(&a).is_err(), "increment {bad}");
    }
}

// --- Sections of a TIN ---

#[test]
fn sections_sample_a_flat_surface_and_stop_at_its_edges() {
    let a = north(100.0, 0.0);
    let g = group(25.0, 20.0, 20.0);
    let lines = g.lines(&a).unwrap();
    let t = flat(-20.0, 120.0, -30.0, 30.0, 10.0);
    let runs = runs_of(&lines, &t);
    for r in &runs {
        assert_eq!(r.len(), 1);
        let run = &r[0];
        assert!((run[0].0 + 20.0).abs() < 1e-6 && (run.last().unwrap().0 - 20.0).abs() < 1e-6, "{run:?}");
        assert!(run.iter().all(|&(_, z)| (z - 10.0).abs() < 1e-9), "{run:?}");
        assert!(run.windows(2).all(|w| w[0].0 < w[1].0), "offsets ascend: {run:?}");
    }
    assert_eq!(elevation_at(&runs[0], 0.0), Some(10.0));
    assert_eq!(elevation_at(&runs[0], 7.5), Some(10.0));
    // Past the sampled line there is no elevation at all.
    assert_eq!(elevation_at(&runs[0], 20.5), None);

    // A surface narrower than the line: the run starts at the surface's
    // edge (east 2) and the design's part over bare ground is not counted.
    let narrow = flat(-20.0, 120.0, 2.0, 30.0, 5.0);
    let runs = runs_of(&lines, &narrow);
    for r in &runs {
        assert_eq!(r.len(), 1);
        assert!((r[0][0].0 - 2.0).abs() < 1e-6, "{:?}", r[0]);
        assert!((r[0].last().unwrap().0 - 20.0).abs() < 1e-6, "{:?}", r[0]);
    }
    let design = vec![vec![(-20.0, 1.0), (20.0, 1.0)]];
    // Ground at 5, design at 1, both over offsets 2..20: 18 m × 4 m.
    assert!((area_between(&runs[0], &design) - 72.0).abs() < 1e-6, "{}", area_between(&runs[0], &design));
    assert_eq!(area_between(&design, &runs[0]), 0.0);
}

#[test]
fn sections_carry_every_surface_by_name() {
    let a = north(20.0, 0.0);
    let g = group(10.0, 20.0, 20.0);
    let lines = g.lines(&a).unwrap();
    let low = flat(-20.0, 40.0, -30.0, 30.0, 1.0);
    let high = flat(-20.0, 40.0, -30.0, 30.0, 2.0);
    let secs = sections(&lines, &[("LOW", &low), ("HIGH", &high)]);
    for s in &secs {
        assert_eq!(s.iter().map(|(n, _)| *n).collect::<Vec<_>>(), ["LOW", "HIGH"]);
        assert_eq!(elevation_at(&s[0].1, 0.0), Some(1.0));
        assert_eq!(elevation_at(&s[1].1, 0.0), Some(2.0));
    }
}

// --- A whole prism and frustum through the TIN pipeline ---

#[test]
fn volumes_from_sampled_sections_match_hand_values() {
    // Flat ground at 0; a 10 m wide design at +1 over 40 m, stations every
    // 10 m: 10 m² fill at each of 5 sections, 400 m³ (a prism).
    let a = north(40.0, 0.0);
    let g = group(10.0, 20.0, 20.0);
    let lines = g.lines(&a).unwrap();
    assert_eq!(lines.len(), 5);
    let ground = flat(-20.0, 60.0, -30.0, 30.0, 0.0);
    let runs = runs_of(&lines, &ground);
    let mut areas = Vec::new();
    for (l, r) in lines.iter().zip(&runs) {
        let design = vec![vec![(-5.0, 1.0), (5.0, 1.0)]];
        areas.push((l.station, area_between(r, &design), area_between(&design, r)));
    }
    let rows = average_end_area(&areas);
    assert!((rows.last().unwrap().cum_fill - 400.0).abs() < EPS, "{rows:?}");
    assert_eq!(rows.last().unwrap().cum_cut, 0.0);

    // Frustum: the design rises from 1 m to 3 m above the ground, so its
    // area grows linearly 10 → 30 m²; average end area is exact:
    // (10 + 30)/2 × 40 = 800 m³.
    let mut areas = Vec::new();
    for (l, r) in lines.iter().zip(&runs) {
        let z = 1.0 + l.station * 0.05;
        let design = vec![vec![(-5.0, z), (5.0, z)]];
        areas.push((l.station, area_between(r, &design), area_between(&design, r)));
    }
    let rows = average_end_area(&areas);
    assert!((rows.last().unwrap().cum_fill - 800.0).abs() < EPS, "{rows:?}");
    assert_eq!(rows.last().unwrap().cum_cut, 0.0);
    assert!(rows.iter().all(|r| r.cut_area.is_finite() && r.fill_area.is_finite() && r.cum_fill.is_finite()));
    // The section areas are the hand ones: 10, 15, 20, 25, 30 m².
    let want = [10.0, 15.0, 20.0, 25.0, 30.0];
    for (r, w) in rows.iter().zip(&want) {
        assert!((r.fill_area - w).abs() < EPS, "{} vs {w}: {rows:?}", r.fill_area);
    }

    // Cut instead of fill: the ground rises above a design at 0 (5 → 15 m²
    // over 40 m = 400 m³), and the two are separate totals.
    let mut areas = Vec::new();
    for (l, _) in lines.iter().zip(&runs) {
        let z = 0.5 + l.station * 0.025;
        let ground_line = vec![vec![(-5.0, z), (5.0, z)]];
        areas.push((l.station, area_between(&ground_line, &design_at(0.0)), area_between(&design_at(0.0), &ground_line)));
    }
    let rows = average_end_area(&areas);
    assert!((rows.last().unwrap().cum_cut - 400.0).abs() < EPS, "{rows:?}");
    assert_eq!(rows.last().unwrap().cum_fill, 0.0);
}

fn design_at(z: f64) -> Vec<Vec<(f64, f64)>> {
    vec![vec![(-5.0, z), (5.0, z)]]
}

// --- Save and load of a sample line group ---

#[test]
fn sample_group_round_trips_through_json() {
    let mut g = group(7.5, 12.0, 18.0);
    g.start = Some(100.0);
    g.end = Some(400.0);
    g.extra = vec![137.5, 250.0];
    g.at_geometry = false;
    let text = serde_json::to_string_pretty(&g).unwrap();
    let back: SampleLines = serde_json::from_str(&text).unwrap();
    assert_eq!(back.name, "S");
    assert_eq!(back.alignment, "A");
    assert_eq!((back.inc_tangent, back.inc_curve, back.inc_spiral), (7.5, 7.5, 7.5));
    assert_eq!((back.left, back.right, back.at_geometry), (12.0, 18.0, false));
    assert_eq!((back.start, back.end), (Some(100.0), Some(400.0)));
    assert_eq!(back.extra, vec![137.5, 250.0]);
    // Serialising the loaded copy gives the same text (no field lost or
    // spelled differently on the way back).
    assert_eq!(serde_json::to_string_pretty(&back).unwrap(), text);

    // An older file without start, end or extra loads with their defaults:
    // the alignment's ends and no extra stations.
    let old = r#"{"name":"G","alignment":"A","incTangent":10.0,"incCurve":10.0,"incSpiral":10.0,"atGeometry":true,"left":20.0,"right":20.0}"#;
    let g: SampleLines = serde_json::from_str(old).unwrap();
    assert_eq!((g.start, g.end, g.extra.len()), (None, None, 0));
    // And a damaged file (a value that is not a number) is an error, not a
    // silently half-loaded group.
    assert!(serde_json::from_str::<SampleLines>(&old.replace("20.0", "\"wide\"")).is_err());
}

// --- Real data: sample lines over a real alignment and surface ---

/// A recursive copy of `from` into `to` (created), for working on the user's
/// real project without ever writing to the original.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (a, b) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&a, &b);
        } else {
            std::fs::copy(&a, &b).unwrap();
        }
    }
}

#[test]
fn real_alignment_sections_are_finite_and_inside_their_surface() {
    // The user's Cad_Test project, copied to a temp folder and read only
    // there; the original is never written. Skipped when it is absent.
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align/11th Avenue.json").is_file() || !src.join("surface/_Existing Ground.json").is_file() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("cad-test-copy");
    let copy = root.path().join("Cad_Test");
    copy_dir(&src, &copy);
    let p = civil_engine::project::Project::new("Cad_Test", &copy);
    let a = Alignment::new(&p.alignment("11th Avenue").unwrap()).unwrap();
    let surfaces = p.surfaces();
    let eg = surfaces.iter().find(|s| s.name == "_Existing Ground").unwrap();

    // A default group over the whole alignment, 20 m each side: both ends
    // and every 10 m.
    let g = group(10.0, 20.0, 20.0);
    let lines = g.lines(&a).unwrap();
    assert!(lines.len() > 40, "{} lines", lines.len());
    assert!((lines.first().unwrap().station - a.sta_start).abs() < 1e-9);
    assert!((lines.last().unwrap().station - a.built_sta_end()).abs() < 1e-9, "{} vs {}", lines.last().unwrap().station, a.built_sta_end());
    let runs = runs_of(&lines, &eg.tin);
    let idx = TinIndex::new(&eg.tin);
    let (mut covered, mut points) = (0, 0);
    for (l, r) in lines.iter().zip(&runs) {
        for run in r {
            points += run.len();
            covered += 1;
            let (left_len, right_len) = (l.center.distance(l.left), l.center.distance(l.right));
            for &(o, z) in run {
                assert!(o.is_finite() && z.is_finite(), "station {}: {o} {z}", l.station);
                assert!((-20.0 - 1e-6..=20.0 + 1e-6).contains(&o), "offset {o} outside the line at {}", l.station);
                // Every sampled point is on the surface: the section agrees
                // with a point query of the same TIN at the point the offset
                // names on the line.
                let k = if o < 0.0 { -o / left_len } else { o / right_len };
                let (from, to) = if o < 0.0 { (l.center, l.left) } else { (l.center, l.right) };
                let here = Point::new(from.n + (to.n - from.n) * k, from.e + (to.e - from.e) * k);
                let want = idx.elevation_at(here);
                if let Some(want) = want {
                    assert!((z - want).abs() < 1e-6, "station {} offset {o}: {z} vs {want}", l.station);
                }
            }
        }
    }
    assert!(covered > 40, "sections cover {covered} runs");
    assert!(points > 80, "{points} sampled points");
}

/// Net volume is fill − cut everywhere (user, 2026-12-02): Earthwork read
/// `cut 219.4, fill 145.0, net +74.5`, cut positive and unlabelled, beside
/// surface volumes that read fill positive. One function gives the sign
/// to the Earthwork line and CSV, the volume table, the mass haul table's
/// per-station net and the report sources.
#[test]
fn net_volume_is_fill_minus_cut() {
    use civil_engine::section::net;
    assert!((net(219.4, 145.0) + 74.4).abs() < 1e-9, "more cut than fill: negative");
    assert!((net(10.0, 35.5) - 25.5).abs() < 1e-9, "more fill than cut: positive");
    // Balanced is 0, never -0 (which prints `-0.0`).
    assert!(net(5.0, 5.0) == 0.0 && net(5.0, 5.0).is_sign_positive());
    assert!(net(0.0, 0.0).is_sign_positive());
    // The running net of a table is the same rule on its running totals.
    let rows = civil_engine::section::average_end_area(&[(0.0, 10.0, 0.0), (20.0, 20.0, 5.0)]);
    assert!((net(rows[1].cum_cut, rows[1].cum_fill) + 250.0).abs() < 1e-9, "{rows:?}");
}
