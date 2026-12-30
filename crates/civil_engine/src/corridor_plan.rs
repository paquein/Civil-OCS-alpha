//! Corridor shapes seen in plan (F3, user 2026-11-19): each shape instance's
//! footprint, its offset range at each corridor station joined station to
//! station into one closed outline along the alignment, for the plan hatch.

use crate::corridor::{CorridorSection, ShapeLook};
use crate::Point;

/// One shape instance's outline in plan over a run of stations.
#[derive(Debug, Clone, PartialEq)]
pub struct Footprint {
    /// The piece (component) it belongs to: the left and right lanes are
    /// separate pieces, so separate footprints.
    pub piece: String,
    /// The shape's name in its subassembly.
    pub shape: String,
    /// Its shape code (material).
    pub code: String,
    pub look: Option<ShapeLook>,
    /// Reaches the finished top at some station of the run.
    pub top: bool,
    /// First and last station of the run.
    pub from: f64,
    pub to: f64,
    /// The closed outline (first point not repeated): the shape's left
    /// edge forward, then its right edge back.
    pub ring: Vec<Point>,
}

struct Run {
    piece: String,
    shape: String,
    code: String,
    look: Option<ShapeLook>,
    top: bool,
    from: f64,
    to: f64,
    left: Vec<Point>,
    right: Vec<Point>,
    /// Index of the last section that added to it.
    last: usize,
    /// Ended at `last` although the shape goes on (its code or look
    /// changed there): it takes no more stations.
    closed: bool,
}

/// A ring's signed area (shoelace).
fn ring_area(ring: &[Point]) -> f64 {
    let n = ring.len();
    (0..n).map(|i| ring[i].e * ring[(i + 1) % n].n - ring[(i + 1) % n].e * ring[i].n).sum::<f64>() / 2.0
}

impl Run {
    fn finish(self) -> Option<Footprint> {
        // One station has no area: nothing to fill.
        if self.left.len() < 2 {
            return None;
        }
        let mut ring = self.left;
        ring.extend(self.right.into_iter().rev());
        // A taper from or to nothing meets itself at its end: no
        // zero-length edges in the outline.
        let same = |a: &Point, b: &Point| (a.n - b.n).abs() < 1e-9 && (a.e - b.e).abs() < 1e-9;
        ring.dedup_by(|a, b| same(a, b));
        while ring.len() > 1 && same(&ring[0], &ring[ring.len() - 1]) {
            ring.pop();
        }
        // A shape with no width all along has nothing to fill either.
        if ring.len() < 3 || ring_area(&ring).abs() < 1e-9 {
            return None;
        }
        Some(Footprint { piece: self.piece, shape: self.shape, code: self.code, look: self.look, top: self.top, from: self.from, to: self.to, ring })
    }
}

/// The plan footprint of every shape instance in a built corridor, in the
/// order runs end. A run breaks at a gap between regions and where a
/// station lacks the shape (it stops, or a region's assembly has no such
/// piece); it carries on through a region change that keeps the piece,
/// unless the shape's code or look changes there: then the run ends on that
/// station and the next one starts on it, so each has its own colour and no
/// stretch is left unfilled.
pub fn shape_footprints(sections: &[CorridorSection]) -> Vec<Footprint> {
    let mut open: Vec<Run> = Vec::new();
    let mut out = Vec::new();
    for (si, sec) in sections.iter().enumerate() {
        if sec.gap_before {
            out.extend(open.drain(..).filter_map(Run::finish));
        }
        let Some((c, left)) = frame(sec) else {
            out.extend(open.drain(..).filter_map(Run::finish));
            continue;
        };
        // Offsets are to the right, so a point at offset x is c - left·x.
        let at = |x: f64| Point::new(c.n - left.n * x, c.e - left.e * x);
        for (i, (name, code, outline)) in sec.placed.shapes.iter().enumerate() {
            let info = sec.placed.shape_info.get(i);
            let piece = info.map(|s| s.piece.as_str()).unwrap_or("");
            let (lo, hi) = outline.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &(x, _)| (lo.min(x), hi.max(x)));
            if !lo.is_finite() {
                continue;
            }
            let look = info.and_then(|s| s.look.clone());
            let top = info.is_some_and(|s| s.top);
            let carried = match open.iter_mut().find(|r| !r.closed && r.piece == piece && r.shape == *name && r.last + 1 == si) {
                Some(r) => {
                    r.left.push(at(lo));
                    r.right.push(at(hi));
                    r.to = sec.station;
                    r.last = si;
                    // Another region's assembly may give the same piece's
                    // shape another code or look: this run ends here.
                    r.closed = !r.code.eq_ignore_ascii_case(code) || r.look != look;
                    if !r.closed {
                        r.top |= top;
                    }
                    !r.closed
                }
                None => false,
            };
            if !carried {
                open.push(Run {
                    piece: piece.to_owned(),
                    shape: name.clone(),
                    code: code.clone(),
                    look,
                    top,
                    from: sec.station,
                    to: sec.station,
                    left: vec![at(lo)],
                    right: vec![at(hi)],
                    last: si,
                    closed: false,
                });
            }
        }
        // Runs this station did not reach, or that closed on it, have ended.
        let (keep, done): (Vec<Run>, Vec<Run>) = open.drain(..).partition(|r| r.last == si && !r.closed);
        open = keep;
        out.extend(done.into_iter().filter_map(Run::finish));
    }
    out.extend(open.into_iter().filter_map(Run::finish));
    out
}

/// One shape code a corridor places, for the plan hatch picker.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeCode {
    /// As the first shape with it spells it.
    pub code: String,
    /// Each look its shapes have, once (`None`: no look set); more than one
    /// is a code coloured differently in two subassemblies.
    pub looks: Vec<Option<ShapeLook>>,
    /// Some shape with it reaches the finished top.
    pub top: bool,
}

/// The shape codes of a built corridor, in the order met (codes match
/// ignoring case).
pub fn shape_codes(sections: &[CorridorSection]) -> Vec<ShapeCode> {
    placed_shape_codes(sections.iter().map(|s| &s.placed))
}

/// As [`shape_codes`], over placed sections (an assembly placed on its own,
/// as the composer's Corridor tab lists a corridor's codes before a build).
pub fn placed_shape_codes<'a>(placed: impl IntoIterator<Item = &'a crate::corridor::Placed>) -> Vec<ShapeCode> {
    let mut out: Vec<ShapeCode> = Vec::new();
    for placed in placed {
        for (i, (_, code, _)) in placed.shapes.iter().enumerate() {
            let info = placed.shape_info.get(i);
            let look = info.and_then(|s| s.look.clone());
            let top = info.is_some_and(|s| s.top);
            match out.iter_mut().find(|c| c.code.eq_ignore_ascii_case(code)) {
                Some(c) => {
                    c.top |= top;
                    if !c.looks.contains(&look) {
                        c.looks.push(look);
                    }
                }
                None => out.push(ShapeCode { code: code.clone(), looks: vec![look], top }),
            }
        }
    }
    out
}

/// A section's plan frame from its own placed points: the baseline point
/// (offset 0) and the unit vector to the left, as `section_at` placed them
/// (a point at offset x is at c - left·x). None without the origin or a
/// point off it.
pub fn frame(sec: &CorridorSection) -> Option<(Point, Point)> {
    let n = sec.world.len().min(sec.placed.points.len());
    let o = (0..n).find(|&i| sec.placed.points[i].1 == 0.0)?;
    let c = sec.world[o].0;
    // The farthest point gives the best direction.
    let far = (0..n).max_by(|&i, &j| sec.placed.points[i].1.abs().total_cmp(&sec.placed.points[j].1.abs()))?;
    let x = sec.placed.points[far].1;
    if x.abs() < 1e-9 {
        return None;
    }
    let p = sec.world[far].0;
    let left = Point::new((c.n - p.n) / x, (c.e - p.e) / x);
    let len = (left.n * left.n + left.e * left.e).sqrt();
    (len > 1e-9 && len.is_finite()).then(|| Point::new(left.n / len, left.e / len))
        .map(|l| (c, l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alignment::build::{from_pis, Pi};
    use crate::alignment::{Alignment, AlignmentData};
    use crate::corridor::{Placed, PlacedShape};

    fn align(pis: &[Pi]) -> Alignment {
        Alignment::new(&AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: from_pis(pis).unwrap(), ..Default::default() }).unwrap()
    }

    fn east(len: f64) -> Alignment {
        align(&[Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, len), None)])
    }

    /// A section on `a` with shapes (piece, name, offset from, offset to,
    /// top), its origin and a point 5 m right placed as `section_at` does.
    fn section(a: &Alignment, station: f64, shapes: &[(&str, &str, f64, f64, bool)]) -> CorridorSection {
        let (c, left) = a.orthogonal_at_station(station, crate::alignment::Side::Left).unwrap();
        let mut placed = Placed::default();
        placed.points = vec![(crate::corridor::ORIGIN.to_owned(), 0.0, 0.0), ("R".to_owned(), 5.0, 0.0)];
        let world = placed.points.iter().map(|&(_, x, y)| (Point::new(c.n - left.n * x, c.e - left.e * x), y)).collect();
        for &(piece, name, x0, x1, top) in shapes {
            placed.shapes.push((name.to_owned(), format!("{name}Code"), vec![(x0, 0.0), (x1, 0.0), (x1, -0.2), (x0, -0.2)]));
            placed.shape_info.push(PlacedShape { piece: piece.to_owned(), look: None, top });
        }
        CorridorSection { station, grade: 0.0, placed, world, gap_before: false }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.n - b.n).abs() < 1e-6 && (a.e - b.e).abs() < 1e-6
    }

    #[test]
    fn a_lane_on_a_straight_is_a_rectangle() {
        let a = east(100.0);
        let secs: Vec<_> = [0.0, 50.0, 100.0].iter().map(|&s| section(&a, s, &[("LaneR", "Pave", 0.0, 3.5, true)])).collect();
        let f = shape_footprints(&secs);
        assert_eq!(f.len(), 1);
        let f = &f[0];
        assert_eq!((f.piece.as_str(), f.shape.as_str(), f.code.as_str(), f.top), ("LaneR", "Pave", "PaveCode", true));
        assert_eq!((f.from, f.to), (0.0, 100.0));
        assert_eq!(f.ring.len(), 6);
        // Heading east, right is south (n negative).
        assert!(close(f.ring[0], Point::new(0.0, 0.0)));
        assert!(close(f.ring[2], Point::new(0.0, 100.0)));
        assert!(close(f.ring[3], Point::new(-3.5, 100.0)));
        assert!(close(f.ring[5], Point::new(-3.5, 0.0)));
    }

    #[test]
    fn left_and_right_instances_are_separate() {
        let a = east(20.0);
        let both = [("LaneL", "Pave", -3.5, 0.0, true), ("LaneR", "Pave", 0.0, 3.5, true)];
        let secs: Vec<_> = [0.0, 10.0, 20.0].iter().map(|&s| section(&a, s, &both)).collect();
        let f = shape_footprints(&secs);
        assert_eq!(f.len(), 2);
        let l = f.iter().find(|f| f.piece == "LaneL").unwrap();
        assert!(l.ring.iter().all(|p| p.n >= -1e-9), "the left lane is north of an eastbound alignment");
        let r = f.iter().find(|f| f.piece == "LaneR").unwrap();
        assert!(r.ring.iter().all(|p| p.n <= 1e-9));
    }

    #[test]
    fn a_shape_that_stops_ends_its_run_and_one_station_is_dropped() {
        let a = east(40.0);
        let secs = vec![
            section(&a, 0.0, &[("R", "Pave", 0.0, 3.0, true), ("R", "Curb", 3.0, 3.3, true)]),
            section(&a, 10.0, &[("R", "Pave", 0.0, 3.0, true), ("R", "Curb", 3.0, 3.3, true)]),
            section(&a, 20.0, &[("R", "Pave", 0.0, 3.0, true)]),
            section(&a, 30.0, &[("R", "Pave", 0.0, 3.0, true), ("R", "Curb", 3.0, 3.3, true)]),
            section(&a, 40.0, &[("R", "Pave", 0.0, 3.0, true)]),
        ];
        let f = shape_footprints(&secs);
        let curb: Vec<_> = f.iter().filter(|f| f.shape == "Curb").collect();
        assert_eq!(curb.len(), 1, "the curb at 30 alone has no length");
        assert_eq!((curb[0].from, curb[0].to), (0.0, 10.0));
        let pave: Vec<_> = f.iter().filter(|f| f.shape == "Pave").collect();
        assert_eq!(pave.len(), 1);
        assert_eq!((pave[0].from, pave[0].to), (0.0, 40.0));
    }

    #[test]
    fn a_gap_between_regions_breaks_the_run() {
        let a = east(40.0);
        let mut secs: Vec<_> = [0.0, 10.0, 30.0, 40.0].iter().map(|&s| section(&a, s, &[("R", "Pave", 0.0, 3.0, true)])).collect();
        secs[2].gap_before = true;
        let f = shape_footprints(&secs);
        assert_eq!(f.iter().map(|f| (f.from, f.to)).collect::<Vec<_>>(), [(0.0, 10.0), (30.0, 40.0)]);
    }

    #[test]
    fn a_region_change_keeping_the_piece_carries_on() {
        let a = east(30.0);
        // Region 1 ends at 10 and region 2 starts at 10 with a wider lane.
        let secs = vec![
            section(&a, 0.0, &[("R", "Pave", 0.0, 3.0, true)]),
            section(&a, 10.0, &[("R", "Pave", 0.0, 3.0, true)]),
            section(&a, 10.0, &[("R", "Pave", 0.0, 3.6, true)]),
            section(&a, 30.0, &[("R", "Pave", 0.0, 3.6, true)]),
        ];
        let f = shape_footprints(&secs);
        assert_eq!(f.len(), 1);
        // The left edge's repeated point at 10 (offset 0 twice) is one vertex.
        assert_eq!(f[0].ring.len(), 7);
    }

    #[test]
    fn a_region_change_with_another_look_or_code_starts_a_new_run_on_the_same_station() {
        let a = east(40.0);
        let mut secs: Vec<_> = [0.0, 10.0, 20.0, 30.0, 40.0].iter().map(|&s| section(&a, s, &[("R", "Pave", 0.0, 3.0, true)])).collect();
        // From 20 on, the region's assembly colours the same piece's shape.
        let red = ShapeLook { color: 1, pattern: None };
        for s in &mut secs[2..] {
            s.placed.shape_info[0].look = Some(red.clone());
        }
        let f = shape_footprints(&secs);
        assert_eq!(f.iter().map(|f| (f.from, f.to, f.look.clone())).collect::<Vec<_>>(), [(0.0, 20.0, None), (20.0, 40.0, Some(red))], "they meet at 20, each in its own look");
        // The same with the code; a last station alone on a new code is dropped.
        let mut secs: Vec<_> = [0.0, 10.0, 20.0].iter().map(|&s| section(&a, s, &[("R", "Pave", 0.0, 3.0, true)])).collect();
        secs[2].placed.shapes[0].1 = "Concrete".into();
        let f = shape_footprints(&secs);
        assert_eq!(f.iter().map(|f| (f.from, f.to, f.code.as_str())).collect::<Vec<_>>(), [(0.0, 20.0, "PaveCode")]);
    }

    #[test]
    fn a_taper_from_nothing_has_no_doubled_vertex_and_no_width_is_no_footprint() {
        let a = east(20.0);
        // A turn lane opening from zero width at 0, beside a shape with no width.
        let secs = vec![
            section(&a, 0.0, &[("T", "Pave", 3.0, 3.0, true), ("T", "Edge", 6.0, 6.0, true)]),
            section(&a, 10.0, &[("T", "Pave", 3.0, 5.0, true), ("T", "Edge", 6.0, 6.0, true)]),
            section(&a, 20.0, &[("T", "Pave", 3.0, 6.0, true), ("T", "Edge", 6.0, 6.0, true)]),
        ];
        let f = shape_footprints(&secs);
        assert_eq!(f.len(), 1, "the zero-width shape has nothing to fill");
        let ring = &f[0].ring;
        assert_eq!(ring.len(), 5, "the point at 0 once: {ring:?}");
        assert!(!close(ring[0], ring[ring.len() - 1]));
        assert!(ring.windows(2).all(|w| !close(w[0], w[1])));
    }

    #[test]
    fn a_curve_follows_the_alignment() {
        let a = align(&[
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ]);
        let len = a.sta_end() - a.sta_start;
        let n = 40;
        let secs: Vec<_> = (0..=n).map(|i| section(&a, len * i as f64 / n as f64, &[("R", "Pave", 0.0, 3.5, true)])).collect();
        let f = shape_footprints(&secs);
        assert_eq!(f.len(), 1);
        // Every left-edge vertex is on the alignment (offset 0), every
        // right-edge vertex 3.5 m off it.
        let ring = &f[0].ring;
        assert_eq!(ring.len(), 2 * (n + 1));
        for (i, sec) in secs.iter().enumerate() {
            let on = a.point_at_station(sec.station).unwrap();
            assert!(close(ring[i], on), "left vertex {i} is on the alignment");
            let r = ring[ring.len() - 1 - i];
            let d = ((r.n - on.n).powi(2) + (r.e - on.e).powi(2)).sqrt();
            assert!((d - 3.5).abs() < 1e-6, "right vertex {i} is {d} m off");
        }
    }

    #[test]
    fn shape_codes_are_listed_once_with_their_looks() {
        let a = east(10.0);
        let mut secs: Vec<_> = [0.0, 10.0].iter().map(|&s| section(&a, s, &[("L", "Pave", -3.0, 0.0, true), ("R", "Pave", 0.0, 3.0, true), ("R", "Base", 0.0, 3.2, false)])).collect();
        secs[1].placed.shape_info[1].look = Some(ShapeLook { color: 3, pattern: None });
        let codes = shape_codes(&secs);
        assert_eq!(codes.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(), ["PaveCode", "BaseCode"]);
        assert_eq!(codes[0].looks, [None, Some(ShapeLook { color: 3, pattern: None })], "two looks: mixed");
        assert!(codes[0].top && !codes[1].top);
    }

    #[test]
    fn base_under_pavement_is_not_top() {
        let a = east(10.0);
        let secs: Vec<_> = [0.0, 10.0].iter().map(|&s| section(&a, s, &[("R", "Pave", 0.0, 3.0, true), ("R", "Base", 0.0, 3.2, false)])).collect();
        let f = shape_footprints(&secs);
        assert!(f.iter().find(|f| f.shape == "Pave").unwrap().top);
        assert!(!f.iter().find(|f| f.shape == "Base").unwrap().top);
    }
}

#[cfg(test)]
mod build_tests {
    use crate::corridor::{ShapeLook, ORIGIN};
    use crate::starter;
    use crate::subassembly::Subassembly;

    fn lane_with(look: Option<ShapeLook>) -> Subassembly {
        let mut s = starter::lane();
        s.shapes[0].look = look;
        s
    }

    #[test]
    fn a_shape_look_round_trips_and_old_files_are_unchanged() {
        let plain = starter::lane();
        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("look"), "an unset look is not written");
        let back: Subassembly = serde_json::from_str(&json).unwrap();
        assert_eq!(back, plain);
        let look = ShapeLook { color: 8, pattern: Some("AR-CONC".into()) };
        let coloured = lane_with(Some(look.clone()));
        let back: Subassembly = serde_json::from_str(&serde_json::to_string(&coloured).unwrap()).unwrap();
        assert_eq!(back.shapes[0].look, Some(look));
    }

    #[test]
    fn a_placed_shape_carries_its_piece_look_and_top() {
        let look = ShapeLook { color: 252, pattern: None };
        let asm = lane_with(Some(look.clone())).resolve().unwrap();
        let placed = asm.place(None).unwrap();
        assert_eq!(placed.shapes.len(), placed.shape_info.len());
        let info = &placed.shape_info[0];
        assert_eq!(info.look, Some(look));
        assert!(info.top, "the lane's pavement touches the finished top");
        assert!(!info.piece.is_empty());
        assert!(placed.points.iter().any(|p| p.0 == ORIGIN));
    }
}
