// SPDX-License-Identifier: LGPL-2.1-or-later
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::section::{elevation_at, sections, SampleLines};
use civil_engine::surface::Tin;
use civil_engine::Point;

fn plane(n: f64, e: f64) -> f64 {
    100.0 + 0.01 * n + 0.02 * e
}

fn tin() -> Tin {
    let mut pts = Vec::new();
    for i in 0..=20 {
        for j in 0..=20 {
            let (n, e) = (i as f64 * 10.0 - 20.0, j as f64 * 10.0 - 60.0);
            pts.push((Point::new(n, e), plane(n, e)));
        }
    }
    Tin::build(&pts, &[], 500.0, 180.0).unwrap().0
}

fn alignment(pis: &[Pi]) -> Alignment {
    Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(500.0), coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
}

#[test]
fn straight_north_alignment() {
    // Heading north: right is east.
    let a = alignment(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)]);
    let mut sl = SampleLines::new("S", "A");
    sl.inc_tangent = 25.0;
    sl.left = 15.0;
    sl.right = 30.0;
    sl.extra = vec![512.5];
    let lines = sl.lines(&a).unwrap();
    let st: Vec<_> = lines.iter().map(|l| l.station).collect();
    assert_eq!(st, [500.0, 512.5, 525.0, 550.0, 575.0, 600.0]);
    let l = lines[1];
    assert!(l.left.distance(Point::new(12.5, -15.0)) < 1e-9 && l.right.distance(Point::new(12.5, 30.0)) < 1e-9);
    let t = tin();
    let secs = sections(&lines, &[("EG", &t)]);
    for (line, sec) in lines.iter().zip(&secs) {
        let runs = &sec[0].1;
        assert_eq!(runs.len(), 1);
        let r = &runs[0];
        assert!((r[0].0 + 15.0).abs() < 1e-9 && (r.last().unwrap().0 - 30.0).abs() < 1e-9, "{r:?}");
        assert!(r.windows(2).all(|w| w[1].0 > w[0].0));
        let n = line.station - 500.0;
        for &(o, z) in r {
            assert!((z - plane(n, o)).abs() < 1e-9, "sta {} o {o} z {z} want {}", line.station, plane(n, o));
        }
        assert!((elevation_at(runs, 7.3).unwrap() - plane(n, 7.3)).abs() < 1e-9);
    }
}

#[test]
fn curved_alignment_and_edges() {
    // Runs off the east edge of the surface (e = 140) on the right.
    let a = alignment(&[Pi::new(Point::new(0.0, 100.0), None), Pi::new(Point::new(80.0, 110.0), Some(60.0)), Pi::new(Point::new(170.0, 60.0), None)]);
    let mut sl = SampleLines::new("S", "A");
    sl.right = 60.0;
    let lines = sl.lines(&a).unwrap();
    assert!((lines.last().unwrap().station - a.sta_end()).abs() < 1e-9);
    let t = tin();
    let secs = sections(&lines, &[("EG", &t)]);
    let first = &secs[0][0].1;
    // Station 500 heads roughly north at e = 100: 40 m right is the edge.
    assert!((first[0].last().unwrap().0 - 40.0 / (10f64.atan2(80.0)).cos()).abs() < 1e-6, "{first:?}");
    for (line, sec) in lines.iter().zip(&secs) {
        for r in &sec[0].1 {
            for &(o, z) in r {
                // The point at offset o on the line.
                let (l, rr) = (line.center.distance(line.left), line.center.distance(line.right));
                let p = if o < 0.0 {
                    let k = -o / l;
                    Point::new(line.center.n + (line.left.n - line.center.n) * k, line.center.e + (line.left.e - line.center.e) * k)
                } else {
                    let k = o / rr;
                    Point::new(line.center.n + (line.right.n - line.center.n) * k, line.center.e + (line.right.e - line.center.e) * k)
                };
                assert!((z - plane(p.n, p.e)).abs() < 1e-9);
            }
        }
    }
    sl.left = -1.0;
    assert!(sl.lines(&a).is_err());
}

#[test]
fn areas_and_volumes() {
    use civil_engine::section::{area_between, average_end_area};
    // A 10 m wide road 1 m above flat ground: fill 10 m², no cut.
    let road = vec![vec![(-5.0, 1.0), (5.0, 1.0)]];
    let ground = vec![vec![(-20.0, 0.0), (20.0, 0.0)]];
    assert!((area_between(&road, &ground) - 10.0).abs() < 1e-12);
    assert_eq!(area_between(&ground, &road), 0.0);
    // Ground rising 5 % through the road at offset 0: triangles of ½·5·0.25 m² each way.
    let slope = vec![vec![(-20.0, 0.0), (20.0, 2.0)]];
    assert!((area_between(&road, &slope) - 0.625).abs() < 1e-12);
    assert!((area_between(&slope, &road) - 0.625).abs() < 1e-12);
    // A gap in the ground: only the covered part counts.
    let gappy = vec![vec![(-20.0, 0.0), (-1.0, 0.0)], vec![(1.0, 0.0), (20.0, 0.0)]];
    assert!((area_between(&road, &gappy) - 8.0).abs() < 1e-12);
    let v = average_end_area(&[(0.0, 2.0, 10.0), (20.0, 4.0, 0.0), (30.0, 0.0, 0.0)]);
    assert_eq!((v[1].cut, v[1].fill), (60.0, 100.0));
    assert_eq!((v[2].cum_cut, v[2].cum_fill), (80.0, 100.0));
}

/// edge.xml's Edge with its LandXML length rounded up to 220.05: the line
/// is 220.044 long, so the stated end is 6 mm past the geometry. A default
/// group (no FROM/TO) must end on the geometry, not fail at 220.05.
#[test]
fn default_group_on_length_rounded_up() {
    use civil_engine::alignment::data::{ElementData, LineData};
    let line = LineData { name: None, desc: None, sta_start: None, start: Point::new(3.3, -10.0), end: Point::new(7.7, 210.0), length: None, dir: None };
    let a = Alignment::new(&AlignmentData { name: Some("Edge".into()), length: Some(220.05), sta_start: Some(0.0), coord_geom: vec![ElementData::Line(line)], ..Default::default() }).unwrap();
    assert!((a.sta_end() - 220.05).abs() < 1e-9, "stated length kept");
    let lines = SampleLines::new("S", "Edge").lines(&a).unwrap();
    let last = lines.last().unwrap();
    assert!((last.station - 220.0f64.hypot(4.4)).abs() < 1e-9, "ends on the geometry: {}", last.station);
    assert!(last.center.distance(Point::new(7.7, 210.0)) < 1e-9);
    assert_eq!(lines.iter().filter(|l| l.station > 220.0).count(), 1, "one end line, not two");
}
