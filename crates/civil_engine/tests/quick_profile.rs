// SPDX-License-Identifier: LGPL-2.1-or-later
//! Quick profile sampling (WS13): the path's chords and a surface sampled
//! along them, with runs split wherever the path is off the surface.

use civil_engine::alignment::build::Segment;
use civil_engine::surface::{path_chords, sample_chords, Tin, TinIndex};
use civil_engine::Point;

fn p(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

fn line(start: Point, end: Point) -> Segment {
    Segment { start, end, bulge: 0.0 }
}

/// A 100 m square with z = 0.1·n + 0.2·e, two triangles.
fn plane() -> Tin {
    Tin {
        vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 20.0], [100.0, 100.0, 30.0], [100.0, 0.0, 10.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    }
}

#[test]
fn heights_along_a_path_are_the_surface_heights() {
    let chords = path_chords(&[line(p(-20.0, 20.0), p(120.0, 20.0))], 1.0).unwrap();
    assert_eq!((chords[0].0, chords.last().unwrap().0), (0.0, 140.0), "the path's own length");
    let runs = sample_chords(&TinIndex::new(&plane()), &chords);
    assert_eq!(runs.len(), 1, "one run across the surface");
    // Inside from n = 0 to n = 100 (distance 20 to 120), with the triangles'
    // shared edge crossed at n = 20; every height is 0.1 n + 0.2 e.
    let want = [(20.0, 4.0), (40.0, 6.0), (120.0, 14.0)];
    assert_eq!(runs[0].len(), want.len(), "{:?}", runs[0]);
    for (got, (s, z)) in runs[0].iter().zip(want) {
        assert!((got.0 - s).abs() < 1e-9, "{got:?} vs {s}");
        assert!((got.1 - z).abs() < 1e-9, "{got:?} vs {z}");
    }
}

#[test]
fn gaps_off_the_surface_split_the_runs() {
    // Two islands, 0..10 and 30..40 m north, flat at 5 m.
    let tin = Tin {
        vertices: vec![
            [0.0, 0.0, 5.0],
            [0.0, 10.0, 5.0],
            [10.0, 10.0, 5.0],
            [10.0, 0.0, 5.0],
            [30.0, 0.0, 5.0],
            [30.0, 10.0, 5.0],
            [40.0, 10.0, 5.0],
            [40.0, 0.0, 5.0],
        ],
        triangles: vec![[0, 1, 2], [0, 2, 3], [4, 5, 6], [4, 6, 7]],
    };
    let chords = path_chords(&[line(p(-5.0, 5.0), p(45.0, 5.0))], 1.0).unwrap();
    let runs = sample_chords(&TinIndex::new(&tin), &chords);
    assert_eq!(runs.len(), 2, "the 20 m between the islands is a gap: {runs:?}");
    // The path starts 5 m before the first island; the second starts at 35 m.
    assert_eq!((runs[0][0].0, runs[0].last().unwrap().0), (5.0, 15.0));
    assert_eq!((runs[1][0].0, runs[1].last().unwrap().0), (35.0, 45.0));
    assert!(runs.iter().all(|r| r.iter().all(|(_, z)| (*z - 5.0).abs() < 1e-9)));
    // A path that misses the surface gives no run at all.
    let off = path_chords(&[line(p(-20.0, -20.0), p(-5.0, -20.0))], 1.0).unwrap();
    assert!(sample_chords(&TinIndex::new(&tin), &off).is_empty());
}

#[test]
fn an_arc_path_is_measured_along_the_arc() {
    // A 10 m chord with bulge 0.5: a 6.25 m radius arc, 11.59 m long.
    let seg = Segment { start: p(0.0, 0.0), end: p(0.0, 10.0), bulge: 0.5 };
    let chords = path_chords(&[seg], 1.0).unwrap();
    let length = chords.last().unwrap().0;
    assert!((length - 11.591_190).abs() < 1e-5, "{length}");
    // Its centre is 3.75 m north of the chord's midpoint; every sampled
    // point is on the 6.25 m circle.
    let center = p(3.75, 5.0);
    for (s, q) in &chords {
        assert!((q.distance(center) - 6.25).abs() < 1e-9, "at {s}: {q:?}");
    }
    assert!(chords.len() > 4, "arc points, not just its ends");
}

#[test]
fn a_path_of_millions_of_samples_is_refused() {
    // 3000 km at 1 m is 3 million chords: refused before they are made.
    let e = path_chords(&[line(p(0.0, 0.0), p(3.0e6, 0.0))], 1.0).unwrap_err().to_string();
    assert!(e.contains("2 million samples"), "{e}");
    assert!(path_chords(&[line(p(0.0, 0.0), p(1.0e6, 0.0))], 1.0).is_ok());
}
