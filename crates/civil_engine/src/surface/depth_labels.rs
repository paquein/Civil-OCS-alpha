// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.
//! Depth labels on a volume surface (Civil 3D's spot elevation grid on a
//! volume surface): the cut or fill depth at each point of a regular grid
//! (`RD_SURFSTYLE DEPTHLABELS=on DEPTHGRID=<m>`).

use super::*;

/// The most labels one surface may carry; a finer grid is refused.
pub const DEPTH_LABEL_CAP: usize = 2000;
/// About how many grid points the automatic step aims at over the
/// surface's plan extent.
pub const DEPTH_LABEL_AIM: usize = 300;
/// Depths this close to zero (would read `0.00`) get no label.
pub const DEPTH_LABEL_ZERO: f64 = 0.005;

/// One depth label: the grid point and the volume surface's elevation
/// there (negative in cut, positive in fill).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthLabel {
    pub at: Point,
    pub depth: f64,
}

impl DepthLabel {
    /// Whether this is cut (a depth below zero).
    pub fn is_cut(&self) -> bool {
        self.depth < 0.0
    }

    /// The label's text: `C0.35` in cut, `F0.20` in fill (metres, two
    /// decimals, the depth as a positive number).
    pub fn text(&self) -> String {
        depth_label_text(self.depth)
    }
}

/// `C0.35` for a depth of −0.35, `F0.20` for 0.20.
pub fn depth_label_text(depth: f64) -> String {
    if depth < 0.0 {
        format!("C{:.2}", -depth)
    } else {
        format!("F{depth:.2}")
    }
}

/// The automatic grid step over a plan extent (lowest and highest
/// northing/easting corners): the round step ([`nice_step`]) nearest
/// above the one giving [`DEPTH_LABEL_AIM`] points over the extent's
/// rectangle; 1 m on an extent with no area.
pub fn depth_label_auto_step(extent: (Point, Point)) -> f64 {
    let (lo, hi) = extent;
    let area = (hi.n - lo.n).max(0.0) * (hi.e - lo.e).max(0.0);
    let step = nice_step((area / DEPTH_LABEL_AIM as f64).sqrt());
    if step > 0.0 { step } else { 1.0 }
}

/// The grid lines of `step` on one axis crossing `lo..=hi`: the multiples
/// of `step` from the first at or above `lo` to the last at or below `hi`.
fn grid_lines(lo: f64, hi: f64, step: f64) -> std::ops::RangeInclusive<i64> {
    let k0 = (lo / step).ceil() as i64;
    let k1 = (hi / step).floor() as i64;
    k0..=k1
}

/// How many grid points of `step` (multiples of it on both axes, as
/// Civil 3D grids them) lie in the extent's rectangle, before any check
/// against the surface. `step` at or below zero gives 0.
pub fn depth_label_count(extent: (Point, Point), step: f64) -> usize {
    if !(step > 0.0) || !step.is_finite() {
        return 0;
    }
    let (lo, hi) = extent;
    let n = |r: std::ops::RangeInclusive<i64>| (r.end() - r.start() + 1).max(0) as usize;
    n(grid_lines(lo.n, hi.n, step)) * n(grid_lines(lo.e, hi.e, step))
}

impl Tin {
    /// The lowest and highest (northing, easting) of the vertices; `None`
    /// with no vertices.
    pub fn plan_extent(&self) -> Option<(Point, Point)> {
        if self.vertices.is_empty() {
            return None;
        }
        let (lo, hi) = self.vertices.iter().fold(((f64::MAX, f64::MAX), (f64::MIN, f64::MIN)), |(lo, hi), v| ((lo.0.min(v[0]), lo.1.min(v[1])), (hi.0.max(v[0]), hi.1.max(v[1]))));
        Some((Point::new(lo.0, lo.1), Point::new(hi.0, hi.1)))
    }

    /// The depth labels of this volume surface on a grid of `step`
    /// (multiples of it on both axes, over the plan extent): one per grid
    /// point the surface covers, in grid order (northing, then easting),
    /// with its elevation there. Points outside the surface or in a hole
    /// get none, nor do depths within [`DEPTH_LABEL_ZERO`] of zero. `step`
    /// at or below zero, or a grid over [`DEPTH_LABEL_CAP`] points, gives
    /// none: the caller checks the count first ([`depth_label_count`]).
    pub fn depth_labels(&self, step: f64) -> Vec<DepthLabel> {
        let Some(extent) = self.plan_extent() else { return Vec::new() };
        let count = depth_label_count(extent, step);
        if count == 0 || count > DEPTH_LABEL_CAP {
            return Vec::new();
        }
        let (lo, hi) = extent;
        let index = TinIndex::new(self);
        let mut out = Vec::new();
        for i in grid_lines(lo.n, hi.n, step) {
            for j in grid_lines(lo.e, hi.e, step) {
                let at = Point::new(i as f64 * step, j as f64 * step);
                if let Some(depth) = index.elevation_at(at) {
                    if depth.abs() >= DEPTH_LABEL_ZERO {
                        out.push(DepthLabel { at, depth });
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 × 20 m square sloping from z −1 at e 0 to +1 at e 20 (cut in
    /// the west, fill in the east, zero along e 10), as a volume surface.
    fn plane() -> Tin {
        Tin { vertices: vec![[0.0, 0.0, -1.0], [0.0, 20.0, 1.0], [20.0, 0.0, -1.0], [20.0, 20.0, 1.0]], triangles: vec![[0, 1, 2], [1, 3, 2]] }
    }

    #[test]
    fn text_reads_cut_and_fill_depths_as_positive_numbers() {
        assert_eq!(depth_label_text(-0.354), "C0.35");
        assert_eq!(depth_label_text(0.2), "F0.20");
        assert_eq!(depth_label_text(-1.0), "C1.00");
        let l = DepthLabel { at: Point::new(0.0, 0.0), depth: -0.5 };
        assert!(l.is_cut() && l.text() == "C0.50");
        assert!(!DepthLabel { at: Point::new(0.0, 0.0), depth: 0.5 }.is_cut());
    }

    /// Labels sit on multiples of the step over the extent, carry the
    /// depth there, and skip the zero line.
    #[test]
    fn labels_on_the_grid_with_the_depth_there() {
        let tin = plane();
        assert_eq!(tin.plan_extent(), Some((Point::new(0.0, 0.0), Point::new(20.0, 20.0))));
        assert_eq!(depth_label_count(tin.plan_extent().unwrap(), 5.0), 25);
        let labels = tin.depth_labels(5.0);
        // 5 × 5 grid points, the 5 on e = 10 (depth 0) skipped.
        assert_eq!(labels.len(), 20, "{labels:?}");
        for l in &labels {
            assert_eq!((l.at.n % 5.0, l.at.e % 5.0), (0.0, 0.0), "{l:?}");
            assert!((l.depth - (l.at.e - 10.0) / 10.0).abs() < 1e-9, "{l:?}");
            assert_eq!(l.is_cut(), l.at.e < 10.0);
            assert!(l.at.e != 10.0);
        }
        // Grid order: northing, then easting; the first is the south-west corner.
        assert_eq!((labels[0].at, labels[0].text()), (Point::new(0.0, 0.0), "C1.00".into()));
        assert_eq!(labels[1].text(), "C0.50");
        assert_eq!(labels[2].text(), "F0.50");
        assert_eq!(labels[3].text(), "F1.00");
        assert!(labels.windows(2).all(|w| (w[0].at.n, w[0].at.e) < (w[1].at.n, w[1].at.e)));
    }

    /// Depths within 0.005 m of zero get no label: on a plane with z from
    /// −0.004 to 0.004 nothing is labelled, though the grid covers it.
    #[test]
    fn near_zero_depths_are_skipped() {
        let mut tin = plane();
        for v in tin.vertices.iter_mut() {
            v[2] *= 0.004;
        }
        assert!(tin.depth_labels(5.0).is_empty());
        for v in tin.vertices.iter_mut() {
            v[2] *= 2.0; // ±0.008 at the edges: only e 0 and e 20 reach 0.005.
        }
        let labels = tin.depth_labels(5.0);
        assert_eq!(labels.len(), 10, "{labels:?}");
        assert!(labels.iter().all(|l| l.at.e == 0.0 || l.at.e == 20.0));
        assert_eq!((labels[0].text(), labels[1].text()), ("C0.01".to_string(), "F0.01".to_string()));
    }

    /// Grid points outside the surface (a half square: n + e ≤ 20) and in
    /// a hole (the middle of a ring) get no label.
    #[test]
    fn outside_and_holes_get_no_label() {
        let half = Tin { vertices: plane().vertices, triangles: vec![[0, 1, 2]] };
        let labels = half.depth_labels(5.0);
        assert!(labels.iter().all(|l| l.at.n + l.at.e <= 20.0 + 1e-9), "{labels:?}");
        assert!(labels.iter().any(|l| l.at == Point::new(0.0, 0.0)));
        assert!(!labels.iter().any(|l| l.at == Point::new(20.0, 20.0)));
        // A ring: the square with its middle 10 × 10 m (5..15) cut out, z = 1 everywhere.
        let v = |n: f64, e: f64| [n, e, 1.0];
        let ring = Tin {
            vertices: vec![v(0.0, 0.0), v(0.0, 20.0), v(20.0, 20.0), v(20.0, 0.0), v(5.0, 5.0), v(5.0, 15.0), v(15.0, 15.0), v(15.0, 5.0)],
            triangles: vec![[0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]],
        };
        let labels = ring.depth_labels(5.0);
        assert!(!labels.iter().any(|l| l.at == Point::new(10.0, 10.0)), "{labels:?}");
        assert!(labels.iter().any(|l| l.at == Point::new(5.0, 5.0)), "ring edge counts: {labels:?}");
        assert_eq!(labels.len(), 24, "25 grid points less the one in the hole: {labels:?}");
        // The extent is not the grid's origin: a surface at n, e 3..17 gets
        // the lines 5, 10 and 15 only.
        let mut shifted = plane();
        for p in shifted.vertices.iter_mut() {
            p[0] = 3.0 + p[0] * 0.7;
            p[1] = 3.0 + p[1] * 0.7;
        }
        assert_eq!(depth_label_count(shifted.plan_extent().unwrap(), 5.0), 9);
        assert!(shifted.depth_labels(5.0).iter().all(|l| [5.0, 10.0, 15.0].contains(&l.at.n) && [5.0, 10.0, 15.0].contains(&l.at.e)));
    }

    /// The automatic step aims at about 300 grid points with a round
    /// step, and a grid over the cap gives nothing.
    #[test]
    fn auto_step_and_cap() {
        let ext = |n: f64, e: f64| (Point::new(0.0, 0.0), Point::new(n, e));
        assert_eq!(depth_label_auto_step(ext(100.0, 100.0)), 10.0);
        assert_eq!(depth_label_auto_step(ext(1000.0, 500.0)), 50.0);
        assert_eq!(depth_label_auto_step(ext(20.0, 20.0)), 2.0);
        assert_eq!(depth_label_auto_step(ext(0.0, 100.0)), 1.0);
        assert!(depth_label_count(ext(100.0, 100.0), 10.0) <= 2 * DEPTH_LABEL_AIM);
        assert_eq!(depth_label_count(ext(100.0, 100.0), 1.0), 10201);
        assert_eq!(depth_label_count(ext(100.0, 100.0), 0.0), 0);
        let mut big = plane();
        for p in big.vertices.iter_mut() {
            p[0] *= 5.0;
            p[1] *= 5.0;
        }
        assert!(big.depth_labels(1.0).is_empty(), "101 × 101 is over the cap");
        assert!(!big.depth_labels(5.0).is_empty());
        assert!(big.depth_labels(0.0).is_empty() && big.depth_labels(-1.0).is_empty());
        assert!(Tin { vertices: vec![], triangles: vec![] }.depth_labels(5.0).is_empty());
    }
}
