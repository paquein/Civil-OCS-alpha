// SPDX-License-Identifier: GPL-3.0-or-later
//! Parcels: areas with arcs by hand, the segment topology, the layout
//! tools, bearings, map check and legal descriptions.

use super::bearing::*;

use super::layout::*;
use super::text::*;
use super::*;

macro_rules! close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

fn rect(x0: f64, y0: f64, w: f64, h: f64) -> Vec<Seg> {
    let p = [[x0, y0], [x0 + w, y0], [x0 + w, y0 + h], [x0, y0 + h]];
    (0..4).map(|i| Seg::line(p[i], p[(i + 1) % 4])).collect()
}

#[test]
fn area_perimeter_and_centroid_with_arcs_match_hand_values() {
    // A 20 x 20 square whose top side is a half circle bulging out (R 10).
    let mut ring = rect(0.0, 0.0, 20.0, 20.0);
    ring[2] = Seg::arc([20.0, 20.0], [0.0, 20.0], 1.0); // counter-clockwise, outward
    close!(ring[2].radius(), 10.0, 1e-12);
    close!(ring[2].mid()[1], 30.0, 1e-9);
    let pi = std::f64::consts::PI;
    close!(ring_area(&ring), 400.0 + pi * 50.0, 1e-9);
    close!(ring_perimeter(&ring), 60.0 + pi * 10.0, 1e-9);
    // Centroid: square (10, 10) area 400; half disc centroid 20 + 4R/3π.
    let yc = (400.0 * 10.0 + pi * 50.0 * (20.0 + 40.0 / (3.0 * pi))) / (400.0 + pi * 50.0);
    let c = ring_centroid(&ring);
    close!(c[0], 10.0, 1e-9);
    close!(c[1], yc, 1e-9);
    // The same arc bulging in (a notch) takes the half disc away.
    ring[2] = Seg::arc([20.0, 20.0], [0.0, 20.0], -1.0);
    close!(ring_area(&ring), 400.0 - pi * 50.0, 1e-9);
    // A quarter-circle lot: two radii and a 90° arc, R 30.
    let q = vec![Seg::line([0.0, 0.0], [30.0, 0.0]), Seg::arc([30.0, 0.0], [0.0, 30.0], (pi / 8.0).tan()), Seg::line([0.0, 30.0], [0.0, 0.0])];
    close!(ring_area(&q), pi * 900.0 / 4.0, 1e-9);
    close!(ring_perimeter(&q), 60.0 + pi * 15.0, 1e-9);
    let c = ring_centroid(&q);
    close!(c[0], 4.0 * 30.0 / (3.0 * pi), 1e-9);
    // Clockwise: negative area.
    let cw: Vec<Seg> = q.iter().rev().map(Seg::reversed).collect();
    close!(ring_area(&cw), -pi * 900.0 / 4.0, 1e-9);
    // An arc through three points.
    let t = Seg::through([30.0, 0.0], [30.0 * (pi / 4.0).cos(), 30.0 * (pi / 4.0).sin()], [0.0, 30.0]);
    close!(t.bulge, (pi / 8.0).tan(), 1e-12);
}

#[test]
fn two_parcels_share_an_edge_and_editing_it_changes_both() {
    let mut site = Site::new("S");
    site.add_segments(&rect(0.0, 0.0, 20.0, 30.0));
    site.add_segments(&rect(20.0, 0.0, 25.0, 30.0));
    // The shared side is one segment.
    assert_eq!(site.segments.len(), 7, "{:?}", site.segments);
    let r = site.resolve();
    assert_eq!(r.created, [1, 2]);
    let shapes = site.shapes();
    let areas: Vec<f64> = shapes.iter().map(|s| s.area).collect();
    close!(areas[0] + areas[1], 45.0 * 30.0, 1e-9);
    assert!(areas.contains(&600.0) && areas.contains(&750.0), "{areas:?}");
    // Move the top of the shared side 5 m east: one parcel gains what the
    // other loses (a triangle 5 x 30 / 2 = 75 m²).
    site.move_node([20.0, 30.0], [25.0, 30.0], 0.01).unwrap();
    let shapes = site.shapes();
    assert_eq!(shapes.len(), 2);
    let left = shapes.iter().find(|s| s.centroid[0] < 20.0).unwrap();
    let right = shapes.iter().find(|s| s.centroid[0] > 20.0).unwrap();
    close!(left.area, 675.0, 1e-9);
    close!(right.area, 675.0, 1e-9);
    assert_eq!((left.parcel.number, right.parcel.number), (1, 2));
    // Merge them back into 1, delete a segment: one parcel either way.
    let mut m = site.clone();
    m.merge(1, 2).unwrap();
    assert_eq!(m.shapes().len(), 1);
    close!(m.shapes()[0].area, 1350.0, 1e-9);
    assert_eq!(m.parcels[0].number, 1);
    let (_, res) = site.delete_segment_at([22.5, 15.0], 1.0).unwrap();
    assert_eq!(res.merged, [(2, 1)]);
    assert_eq!(site.shapes().len(), 1);
}

#[test]
fn faces_from_a_line_set_with_a_t_junction() {
    // A 40 x 20 box from four long lines and a middle line from the top
    // down to the bottom (T-junctions at both ends), plus a dangling stub.
    let segs = vec![
        Seg::line([0.0, 0.0], [40.0, 0.0]),
        Seg::line([40.0, 0.0], [40.0, 20.0]),
        Seg::line([40.0, 20.0], [0.0, 20.0]),
        Seg::line([0.0, 20.0], [0.0, 0.0]),
        Seg::line([15.0, 20.0], [15.0, 0.0]),
        Seg::line([30.0, 10.0], [35.0, 10.0]),
    ];
    let norm = topo::normalize(&segs);
    // Top and bottom split at x 15: 4 + 2 + middle + stub = 8.
    assert_eq!(norm.len(), 8);
    let faces = topo::faces(&norm);
    let mut areas: Vec<f64> = faces.iter().map(|f| ring_area(f)).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas, [300.0, 500.0]);
    // Crossing lines split each other too.
    let x = topo::normalize(&[Seg::line([0.0, 0.0], [10.0, 10.0]), Seg::line([0.0, 10.0], [10.0, 0.0])]);
    assert_eq!(x.len(), 4);
    // A line ending on an arc (T on a curve).
    let mut ring = rect(0.0, 0.0, 20.0, 20.0);
    ring[2] = Seg::arc([20.0, 20.0], [0.0, 20.0], 1.0);
    let mut all = ring.clone();
    all.push(Seg::line([10.0, 0.0], [10.0, 30.0]));
    let f = topo::faces(&topo::normalize(&all));
    assert_eq!(f.len(), 2);
    for face in &f {
        close!(ring_area(face), (400.0 + std::f64::consts::PI * 50.0) / 2.0, 1e-6);
    }
}

/// A 100 m deep block with 120 m of straight frontage along y = 0.
fn block() -> (Vec<Seg>, Vec<Seg>) {
    let ring = rect(0.0, 0.0, 120.0, 100.0);
    let front = vec![ring[0]];
    (ring, front)
}

fn rules(area: f64) -> Rules {
    Rules { area, min_area: 0.0, min_frontage: None, setback: 0.0, auto: false, remainder: Remainder::Last }
}

#[test]
fn slide_line_by_area_hits_the_target() {
    // A skewed block: the back is a slanted line and one side an arc, so
    // the area isn't linear in the slide.
    let ring = vec![
        Seg::line([0.0, 0.0], [120.0, 0.0]),
        Seg::arc([120.0, 0.0], [130.0, 80.0], 0.15),
        Seg::line([130.0, 80.0], [-10.0, 100.0]),
        Seg::line([-10.0, 100.0], [0.0, 0.0]),
    ];
    let front = vec![ring[0]];
    for (m, target) in [(Method::SlideAngle(std::f64::consts::FRAC_PI_2), 2345.678), (Method::SlideBearing(parse("N 10 E").unwrap()), 3000.0), (Method::SlideAngle(2.0), 1500.0)] {
        let plan = layout(&ring, &front, m, &rules(target)).unwrap();
        assert_eq!(plan.cuts.len(), 1);
        assert_eq!(plan.pieces.len(), 2);
        close!(plan.pieces[0].area, target, 0.01);
        close!(plan.pieces[0].area + plan.pieces[1].area, ring_area(&ring), 1e-6);
        // The cut really makes that face.
        let mut site = Site::new("S");
        site.add_segments(&ring);
        site.add_segments(&plan.cuts);
        site.resolve();
        let mut areas: Vec<f64> = site.shapes().iter().map(|s| s.area).collect();
        areas.sort_by(f64::total_cmp);
        assert!(areas.iter().any(|a| (a - target).abs() <= 0.01), "{m:?}: {areas:?}");
    }
    // Under the minimum for the rest: refused.
    let (ring, front) = block();
    let e = layout(&ring, &front, Method::SlideAngle(std::f64::consts::FRAC_PI_2), &Rules { min_area: 5000.0, ..rules(8000.0) }).unwrap_err();
    assert!(e.contains("under the minimum area"), "{e}");
}

#[test]
fn swing_line_by_area_from_a_pivot() {
    let (ring, front) = block();
    // From the back corner over the frontage start: each lot is a
    // triangle (0,0), (x,0), (0,100) of area 50·x, so 2000 m² is x = 40.
    let plan = layout(&ring, &front, Method::Swing([0.0, 100.0]), &rules(2000.0)).unwrap();
    close!(plan.pieces[0].area, 2000.0, 0.01);
    let cut = plan.cuts[0];
    close!(dist(cut.b, [0.0, 100.0]), 0.0, 1e-6);
    close!(cut.a[0], 40.0, 1e-4);
    close!(cut.a[1], 0.0, 1e-9);
    // Automatic: a fan of lots from the pivot, 2000 m² each until the last
    // (which takes the rest, 12 000 − 4·2000 − ... = what is left).
    let fan = layout(&ring, &front, Method::Swing([0.0, 100.0]), &Rules { auto: true, ..rules(2000.0) }).unwrap();
    assert!(fan.cuts.iter().all(|c| dist(c.b, [0.0, 100.0]) < 1e-6 || c.b[1] > 99.999), "{:?}", fan.cuts);
    for p in &fan.pieces[..fan.pieces.len() - 1] {
        close!(p.area, 2000.0, 0.01);
    }
    close!(fan.pieces.iter().map(|p| p.area).sum::<f64>(), 12_000.0, 1e-6);
}

#[test]
fn frontage_rule_at_the_setback() {
    // A wedge: frontage 100 m along y = 0, the sides closing in to 40 m at
    // the back (y = 60), so square lots get narrower behind the frontage.
    let ring = vec![Seg::line([0.0, 0.0], [100.0, 0.0]), Seg::line([100.0, 0.0], [70.0, 60.0]), Seg::line([70.0, 60.0], [30.0, 60.0]), Seg::line([30.0, 60.0], [0.0, 0.0])];
    let front = vec![ring[0]];
    let sq = Method::SlideAngle(std::f64::consts::FRAC_PI_2);
    // 600 m² alone: the first lot is a triangle-ish sliver.
    let a = layout(&ring, &front, sq, &rules(600.0)).unwrap();
    // With a 25 m minimum frontage 10 m back (the setback line y = 10
    // starts at x = 5), the line moves to x = 30.
    let b = layout(&ring, &front, sq, &Rules { min_frontage: Some(25.0), setback: 10.0, ..rules(600.0) }).unwrap();
    close!(b.pieces[0].frontage, 25.0, 1e-6);
    close!(b.cuts[0].a[0], 30.0, 1e-6);
    assert!(b.pieces[0].area > a.pieces[0].area + 100.0);
    close!(a.pieces[0].area, 600.0, 0.01);
}

#[test]
fn automatic_layout_counts_and_remainder_rules() {
    let (ring, front) = block(); // 12 000 m²
    let sq = Method::SlideAngle(std::f64::consts::FRAC_PI_2);
    let auto = |area: f64, rem: Remainder, min: f64| layout(&ring, &front, sq, &Rules { area, min_area: min, min_frontage: None, setback: 0.0, auto: true, remainder: rem }).unwrap();
    // 2500 m² lots: four full lots and 2000 left.
    let last = auto(2500.0, Remainder::Last, 0.0);
    let areas: Vec<f64> = last.pieces.iter().map(|p| (p.area * 100.0).round() / 100.0).collect();
    assert_eq!(areas, [2500.0, 2500.0, 2500.0, 4500.0]);
    let new = auto(2500.0, Remainder::New, 0.0);
    let areas: Vec<f64> = new.pieces.iter().map(|p| (p.area * 100.0).round() / 100.0).collect();
    assert_eq!(areas, [2500.0, 2500.0, 2500.0, 2500.0, 2000.0]);
    // The remainder under the minimum area joins the last lot.
    let small = auto(2500.0, Remainder::New, 2200.0);
    assert_eq!(small.pieces.len(), 4);
    close!(small.pieces[3].area, 4500.0, 0.01);
    // Evenly: four lots of 3000.
    let even = auto(2500.0, Remainder::Even, 0.0);
    assert_eq!(even.pieces.len(), 4);
    for p in &even.pieces {
        close!(p.area, 3000.0, 0.01);
    }
    assert_eq!(even.cuts.len(), 3);
    // An exact fit: 3000 m² lots make four, nothing left over.
    let exact = auto(3000.0, Remainder::Last, 0.0);
    assert_eq!(exact.pieces.len(), 4);
    // Too big a lot for the parcel.
    assert!(layout(&ring, &front, sq, &Rules { auto: true, ..rules(20_000.0) }).is_err());
    // Frontage rule in automatic layout: 30 m minimum on a 120 m front
    // allows four lots even though 1000 m² lots would make twelve.
    let fr = layout(&ring, &front, sq, &Rules { area: 1000.0, min_area: 0.0, min_frontage: Some(30.0), setback: 6.0, auto: true, remainder: Remainder::Last }).unwrap();
    assert_eq!(fr.pieces.len(), 4);
    for p in &fr.pieces {
        close!(p.frontage, 30.0, 1e-6);
    }
}

#[test]
fn free_form_line_across_the_parcel() {
    let (ring, _) = block();
    let s = free_cut(&ring, [50.0, 0.0], [0.0, 1.0]).unwrap();
    close!(dist(s.a, [50.0, 0.0]), 0.0, 1e-9);
    close!(dist(s.b, [50.0, 100.0]), 0.0, 1e-9);
    // From inside: both ways to the boundary.
    let s = free_cut(&ring, [50.0, 50.0], [1.0, 0.0]).unwrap();
    close!(s.length(), 120.0, 1e-9);
    assert!(free_cut(&ring, [500.0, 50.0], [0.0, 1.0]).is_err());
}

#[test]
fn bearings_by_quadrant_and_rounding() {
    let deg = |d: f64| d.to_radians();
    assert_eq!(quadrant(deg(45.0 + 30.0 / 60.0 + 15.0 / 3600.0)), "N 45°30'15\" E");
    assert_eq!(quadrant(deg(180.0 - 12.5)), "S 12°30'00\" E");
    assert_eq!(quadrant(deg(180.0 + 89.0)), "S 89°00'00\" W");
    assert_eq!(quadrant(deg(360.0 - 0.25)), "N 0°15'00\" W");
    assert_eq!(quadrant_in(deg(200.0), Lang::Es), "S 20°00'00\" O");
    assert_eq!(quadrant(deg(90.0)), "N 90°00'00\" E");
    assert_eq!(quadrant(deg(180.0)), "S 0°00'00\" E");
    assert_eq!(quadrant(deg(270.0)), "S 90°00'00\" W");
    assert_eq!(quadrant(0.0), "N 0°00'00\" E");
    // 59.6" carries into the minute, 59'59.6" into the degree; 359°59'59.7"
    // is north.
    assert_eq!(quadrant(deg(10.0 + 20.0 / 60.0 + 59.6 / 3600.0)), "N 10°21'00\" E");
    assert_eq!(quadrant(deg(10.0 + 59.0 / 60.0 + 59.6 / 3600.0)), "N 11°00'00\" E");
    assert_eq!(quadrant(deg(360.0 - 0.3 / 3600.0)), "N 0°00'00\" E");
    assert_eq!(quadrant(deg(89.0 + 59.0 / 60.0 + 59.7 / 3600.0)), "N 90°00'00\" E");
    assert_eq!(azimuth_text(deg(275.0 + 1.0 / 60.0)), "275°01'00\"");
    // Typed bearings.
    close!(parse("N45-30-15E").unwrap(), deg(45.0 + 30.0 / 60.0 + 15.0 / 3600.0), 1e-12);
    close!(parse("S 10 W").unwrap(), deg(190.0), 1e-12);
    close!(parse("N 20°00'00\" O").unwrap(), deg(340.0), 1e-12);
    close!(parse("123.5").unwrap(), deg(123.5), 1e-12);
    close!(parse("S 30 E").unwrap(), deg(150.0), 1e-12);
    assert!(parse("N 95 E").is_none() && parse("N 10-75 E").is_none() && parse("x").is_none());
    // Course bearing in drawing coordinates (x east, y north).
    close!(of_course([0.0, 0.0], [1.0, 1.0]), deg(45.0), 1e-12);
}

#[test]
fn mapcheck_closure_on_a_known_traverse() {
    // A 100 m square walked with a west side 100.02 m long: 0.02 m west
    // of the start, perimeter 400.02 → 1:20001.
    let p = |x: f64, y: f64| [x, y];
    let cs = vec![
        Course::Line { from: p(0.0, 0.0), to: p(0.0, 100.0), bearing: 0.0, distance: 100.0 },
        Course::Line { from: p(0.0, 100.0), to: p(100.0, 100.0), bearing: 90f64.to_radians(), distance: 100.0 },
        Course::Line { from: p(100.0, 100.0), to: p(100.0, 0.0), bearing: 180f64.to_radians(), distance: 100.0 },
        Course::Line { from: p(100.0, 0.0), to: p(0.0, 0.0), bearing: 270f64.to_radians(), distance: 100.02 },
    ];
    let m = mapcheck(&cs, [0.0, 0.0]);
    close!(m.error_len, 0.02, 1e-9);
    close!(m.error[0], 0.02, 1e-9);
    close!(m.perimeter, 400.02, 1e-9);
    assert_eq!(m.precision_text(), "1:20001");
    assert_eq!(quadrant(m.error_bearing), "N 90°00'00\" E");
    // A parcel's own courses close (within the rounding of the written
    // bearings and distances).
    let ring = rect(500.0, 1000.0, 20.0, 30.0);
    let cs = courses(&ring);
    let m = mapcheck(&cs, cs[0].from());
    assert!(m.error_len < 1e-6, "{}", m.error_len);
    assert_eq!(m.precision_text(), "closes (under 0.1 mm)");
}

fn lot_shape() -> Shape {
    let ring = rect(500.0, 1000.0, 20.0, 30.0);
    Shape { parcel: Parcel::new(1, [510.0, 1015.0]), area: ring_area(&ring), perimeter: ring_perimeter(&ring), centroid: ring_centroid(&ring), ring }
}

#[test]
fn legal_descriptions_in_english_and_spanish() {
    let s = lot_shape();
    assert_eq!(
        legal(&s, Lang::En),
        "Lot 1: area 600.00 m² (0.0600 ha), perimeter 100.000 m. Beginning at point 1 (N 1030.000, E 500.000); thence N 90°00'00\" E a distance of 20.000 m to point 2; thence S 0°00'00\" E a distance of 30.000 m to point 3; thence S 90°00'00\" W a distance of 20.000 m to point 4; thence N 0°00'00\" E a distance of 30.000 m to the point of beginning, closing the polygon."
    );
    assert_eq!(
        legal(&s, Lang::Es),
        "Lote 1: área 600.00 m² (0.0600 ha), perímetro 100.000 m. Partiendo del punto 1 (N 1030.000, E 500.000), rumbo N 90°00'00\" E, distancia 20.000 m, se llega al punto 2; de este punto, rumbo S 0°00'00\" E, distancia 30.000 m, se llega al punto 3; de este punto, rumbo S 90°00'00\" O, distancia 20.000 m, se llega al punto 4; de este punto, rumbo N 0°00'00\" E, distancia 30.000 m, se llega al punto de partida, cerrando así el polígono."
    );
    // A named lot with a curved side.
    let mut s = lot_shape();
    s.parcel.name = Some("Casa Blanca".into());
    s.ring[2] = Seg::arc([520.0, 1030.0], [500.0, 1030.0], 1.0);
    let es = legal(&s, Lang::Es);
    assert!(es.starts_with("Lote 1 (Casa Blanca): área"), "{es}");
    assert!(es.contains("curva a la derecha de radio 10.000 m, longitud de arco 31.416 m y ángulo central 180°00'00\", con cuerda de rumbo N 90°00'00\" E y distancia 20.000 m, se llega al punto 2"), "{es}");
    let en = legal(&s, Lang::En);
    assert!(en.contains("thence along a curve to the right with a radius of 10.000 m, an arc length of 31.416 m and a central angle of 180°00'00\" (chord N 90°00'00\" E 20.000 m) to point 2"), "{en}");
    assert_eq!(Lang::parse("ES"), Some(Lang::Es));
}

#[test]
fn right_of_way_band_splits_the_parcels_it_crosses() {
    let mut site = Site::new("S");
    site.add_segments(&rect(0.0, 0.0, 100.0, 60.0));
    site.resolve();
    // A 12 m band across the middle (x 44 to 56).
    // It runs past the lot (y -10 to 70): clipped to it, as Civil 3D does.
    let band = rect(44.0, -10.0, 12.0, 80.0);
    let mut row = Parcel::new(0, [0.0, 0.0]);
    row.kind = Kind::Row;
    let r = site.add_band(&band, row).unwrap();
    let shapes = site.shapes();
    let row = shapes.iter().find(|s| s.parcel.kind == Kind::Row).unwrap();
    close!(row.area, 12.0 * 60.0, 1e-6);
    let lots: Vec<&Shape> = shapes.iter().filter(|s| s.parcel.kind == Kind::Lot).collect();
    assert_eq!(lots.len(), 2, "{r:?}");
    for l in &lots {
        close!(l.area, 44.0 * 60.0, 1e-6);
        // Frontage along the right of way: the 60 m side.
        let f = frontage(&l.ring, &|s| on_rows(&site.row_rings(), s));
        close!(ring_perimeter(&f), 60.0, 1e-6);
    }
    close!(shapes.iter().map(|s| s.area).sum::<f64>(), 100.0 * 60.0, 1e-6);
    assert_eq!(lots[0].parcel.number, 1);
    // Lot 1 keeps its number, the right of way is 2, the cut-off piece 3.
    assert_eq!((row.parcel.number, lots[1].parcel.number), (2, 3));
    assert_eq!(r.created, vec![3]);
}

/// Night follow-up (2026-11-15): the right of way clips the lots it
/// crosses: across two lots it takes its area out of both, splits each in
/// two (the pieces numbered next), keeps one shared segment between each
/// piece and the right of way, and the areas still sum to the total. Two
/// lots apart give two right-of-way parcels; a band clear of every lot is
/// refused.
#[test]
fn right_of_way_clips_the_lots_it_crosses_and_keeps_the_total_area() {
    let mut site = Site::new("S");
    site.add_segments(&rect(0.0, 0.0, 50.0, 60.0));
    site.add_segments(&rect(50.0, 0.0, 50.0, 60.0));
    site.resolve();
    let total: f64 = site.shapes().iter().map(|s| s.area).sum();
    close!(total, 6000.0, 1e-6);
    let mut row = Parcel::new(0, [0.0, 0.0]);
    row.kind = Kind::Row;
    row.name = Some("Main Road".into());
    let r = site.add_band(&rect(-10.0, 24.0, 120.0, 12.0), row.clone()).unwrap();
    let shapes = site.shapes();
    close!(shapes.iter().map(|s| s.area).sum::<f64>(), total, 1e-6);
    let rows: Vec<&Shape> = shapes.iter().filter(|s| s.parcel.kind == Kind::Row).collect();
    assert_eq!(rows.len(), 1, "one face: the lot line inside it is gone");
    close!(rows[0].area, 100.0 * 12.0, 1e-6);
    assert_eq!(rows[0].parcel.number, 3);
    let lots: Vec<&Shape> = shapes.iter().filter(|s| s.parcel.kind == Kind::Lot).collect();
    assert_eq!(lots.iter().map(|s| s.parcel.number).collect::<Vec<_>>(), vec![1, 2, 4, 5], "{r:?}");
    for l in &lots {
        close!(l.area, 50.0 * 24.0, 1e-6);
        // The side on the right of way is one of its segments, shared.
        let f = frontage(&l.ring, &|s| on_rows(&site.row_rings(), s));
        close!(ring_perimeter(&f), 50.0, 1e-6);
    }
    // Shared, not doubled: each segment once, nothing outside the lots.
    for (i, s) in site.segments.iter().enumerate() {
        assert!(!site.segments[i + 1..].iter().any(|t| same(t.mid(), s.mid())), "{s:?} twice");
        assert!(s.a[0] >= -1e-9 && s.b[0] <= 100.0 + 1e-9 && s.a[0] <= 100.0 + 1e-9, "{s:?} outside the lots");
    }
    // Two lots apart: two right-of-way faces.
    let mut apart = Site::new("A");
    apart.add_segments(&rect(0.0, 0.0, 40.0, 60.0));
    apart.add_segments(&rect(60.0, 0.0, 40.0, 60.0));
    apart.resolve();
    apart.add_band(&rect(-10.0, 24.0, 120.0, 12.0), row.clone()).unwrap();
    let shapes = apart.shapes();
    close!(shapes.iter().map(|s| s.area).sum::<f64>(), 4800.0, 1e-6);
    let rows: Vec<String> = shapes.iter().filter(|s| s.parcel.kind == Kind::Row).map(|s| s.parcel.display_name()).collect();
    assert_eq!(rows, vec!["Main Road", "Main Road (2)"]);
    // Clear of every lot: refused, nothing changed.
    let keep = apart.clone();
    let e = apart.add_band(&rect(0.0, 500.0, 100.0, 12.0), row.clone()).unwrap_err();
    assert!(e.contains("overlaps none"), "{e}");
    assert_eq!(apart.segments, keep.segments);
    // An empty site takes the whole band.
    let mut empty = Site::new("E");
    empty.add_band(&rect(0.0, 0.0, 100.0, 12.0), row).unwrap();
    close!(empty.shapes()[0].area, 1200.0, 1e-6);
}

#[test]
fn site_json_round_trip_and_storage() {
    let mut site = Site::new("Las Colinas");
    site.add_segments(&rect(0.0, 0.0, 20.0, 30.0));
    let mut ring = rect(20.0, 0.0, 20.0, 30.0);
    ring[2] = Seg::arc([40.0, 30.0], [20.0, 30.0], 0.2);
    site.add_segments(&ring);
    site.resolve();
    site.parcels[0].name = Some("Casa".into());
    site.parcels[1].use_ = "Comercial".into();
    site.labels.segments = true;
    site.labels.style = SegStyle::Tag;
    let text = serde_json::to_string_pretty(&site).unwrap();
    let back: Site = serde_json::from_str(&text).unwrap();
    assert_eq!(back, site);
    assert!(text.contains("\"use\": \"Comercial\""), "{text}");
    // Old files without labels read with the defaults.
    let bare: Site = serde_json::from_str(r#"{"name":"X","segments":[{"a":[0,0],"b":[1,0]}]}"#).unwrap();
    assert_eq!(bare.labels, Labels::default());
    assert_eq!(bare.segments[0].bulge, 0.0);
    let root = crate::test_support::TempDir::new("parcel-store");
    save(root.path(), &site).unwrap();
    assert!(path(root.path(), "Las Colinas").is_file());
    assert_eq!(find_site(root.path(), "las_colinas").unwrap(), site);
    assert_eq!(find_site(root.path(), "").unwrap().name, "Las Colinas");
    assert!(find_site(root.path(), "Nope").unwrap_err().contains("Las Colinas"));
    // Tags: 7 distinct edges, one an arc.
    let tags = site.tags();
    assert_eq!(tags.iter().filter(|(_, t)| t.starts_with('C')).count(), 1);
    assert_eq!(tags.len(), 7);
    delete_site(root.path(), "Las Colinas").unwrap();
    assert!(sites(root.path()).is_empty());
}

#[test]
fn renumber_and_find() {
    let mut site = Site::new("S");
    site.add_segments(&rect(0.0, 0.0, 10.0, 10.0));
    site.add_segments(&rect(10.0, 0.0, 10.0, 10.0));
    site.add_segments(&rect(20.0, 0.0, 10.0, 10.0));
    site.resolve();
    assert_eq!(site.parcels.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2, 3]);
    site.renumber(&[], 101, 1).unwrap();
    assert_eq!(site.parcels.iter().map(|p| p.number).collect::<Vec<_>>(), [101, 102, 103]);
    site.renumber(&[103], 102, 1).unwrap_err();
    assert_eq!(site.find("Lot 102").unwrap(), 102);
    assert_eq!(site.find("101").unwrap(), 101);
    assert!(site.find("Lot 9").is_err());
    // Deleting the middle lot removes its own segments only.
    site.delete_parcel(102).unwrap();
    let shapes = site.shapes();
    assert_eq!(shapes.len(), 2, "{:?}", site.parcels);
}

#[test]
fn frontage_rule_with_no_setback_measures_inside_the_lot() {
    // Hunt (Lewvan block east of L101's right of way): with SETBACK 0 the
    // frontage line lay on the lot's own edge, its inside test flickered,
    // and AREA=1500 FRONTAGE=15 gave lots of 2339 and 2249 m² among the
    // 1500s. A 200 m frontage broken in pieces (as a right of way's edge
    // is), 80 m deep: every lot but the last is 1500 m², 18.75 m wide.
    // Turned 7° and moved to real coordinates, so the edge isn't exact.
    let (c, s) = (7f64.to_radians().cos(), 7f64.to_radians().sin());
    let at = |x: f64, y: f64| [525_320.0 + x * c - y * s, 5_589_000.0 + x * s + y * c];
    let mut ring = vec![Seg::line(at(0.0, 0.0), at(80.0, 0.0)), Seg::line(at(80.0, 0.0), at(80.0, 200.0)), Seg::line(at(80.0, 200.0), at(0.0, 200.0))];
    let ys = [200.0, 174.5, 166.4, 157.9, 148.3, 133.66, 131.1, 95.0, 60.2, 33.3, 0.0];
    let front: Vec<Seg> = ys.windows(2).map(|w| Seg::line(at(0.0, w[0]), at(0.0, w[1]))).collect();
    ring.extend(front.iter().copied());
    let plan = layout(&ring, &front, Method::SlideAngle(std::f64::consts::FRAC_PI_2), &Rules { min_frontage: Some(15.0), auto: true, ..rules(1500.0) }).unwrap();
    let n = plan.pieces.len();
    assert_eq!(n, 10, "{:?}", plan.pieces);
    for p in &plan.pieces[..n - 1] {
        close!(p.area, 1500.0, 0.01);
        close!(p.frontage, 18.75, 0.01);
    }
    close!(plan.pieces.iter().map(|p| p.area).sum::<f64>(), 16_000.0, 1e-6);
}
