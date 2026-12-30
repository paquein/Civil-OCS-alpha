// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// What an analysis colours triangles by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisKind {
    /// Mean elevation of the triangle.
    Elevation,
    /// Steepest slope, in percent.
    Slope,
    /// Downhill direction (aspect), as an azimuth in degrees.
    Direction,
    /// Cut and fill depth on a volume surface (its elevation: the
    /// comparison's minus the base's, negative in cut, positive in fill).
    /// Ranges never straddle zero: it is always a break, so each range is
    /// all cut or all fill. Classified and clipped like `Elevation`.
    CutFill,
}

impl AnalysisKind {
    /// Whether the value is the surface's elevation (`Elevation`, or the
    /// depth of `CutFill`): ranges run between the surface's lowest and
    /// highest points and triangles are clipped at the range bounds, so
    /// banding and range-coloured contours apply.
    pub fn by_elevation(self) -> bool {
        matches!(self, AnalysisKind::Elevation | AnalysisKind::CutFill)
    }
}

/// The smallest of 1, 2, 2.5, 5 × 10ⁿ that is at least `raw`; `raw` at
/// or below zero gives 0.
pub fn nice_step(raw: f64) -> f64 {
    if !(raw > 0.0) || !raw.is_finite() {
        return 0.0;
    }
    let exp = raw.log10().floor();
    let base = 10f64.powf(exp);
    [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * base).find(|s| *s >= raw * (1.0 - 1e-9)).unwrap_or(10.0 * base)
}

/// How a cut/fill analysis is coloured (`RD_SURFSTYLE CUTFILLCOLOR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CutFillColors {
    /// Depth ranges, deeper darker ([`cut_fill_bounds`]).
    #[default]
    Ranges,
    /// Two plain colours: one range for all cut, one for all fill, split
    /// exactly at zero ([`two_tone_bounds`]); `ranges` and `breaks` are
    /// not used.
    Two,
}

impl CutFillColors {
    fn is_ranges(&self) -> bool {
        *self == CutFillColors::Ranges
    }
}

/// The two-colour cut/fill ranges over depths `lo` to `hi`: all cut (to
/// zero) and all fill (from zero), each only where the surface reaches
/// that side; a surface all on one side (or flat) is one range.
pub fn two_tone_bounds(lo: f64, hi: f64) -> Vec<(f64, f64)> {
    if lo < 0.0 && hi > 0.0 {
        vec![(lo, 0.0), (0.0, hi)]
    } else {
        vec![(lo, hi)]
    }
}

/// The legend label of a two-colour cut/fill range: `Cut (to 1.23 m)`,
/// `Fill (to 0.80 m)`, the deepest depth on that side; a range holding
/// both reads as [`cut_fill_label`] does.
pub fn two_tone_label(lo: f64, hi: f64) -> String {
    if hi <= 0.0 {
        format!("Cut (to {:.2} m)", -lo)
    } else if lo >= 0.0 {
        format!("Fill (to {hi:.2} m)")
    } else {
        cut_fill_label(lo, hi)
    }
}

/// The range bounds of a cut/fill analysis over depths `lo` to `hi`:
/// user-defined breaks as given, or depth steps of a round size
/// ([`nice_step`] of the depth span over `ranges`) on multiples of that
/// size, with zero always a break where the depth crosses it, so no range
/// holds both cut and fill. The outer bounds reach the surface's lowest
/// and highest depth (widened to the breaks, as the elevation ranges are).
/// A single depth (a flat difference) is one range. With two-colour
/// colours ([`CutFillColors::Two`]) it is [`two_tone_bounds`].
pub fn cut_fill_bounds(lo: f64, hi: f64, a: &Analysis) -> Vec<(f64, f64)> {
    if a.cut_fill_colors == CutFillColors::Two {
        return two_tone_bounds(lo, hi);
    }
    let inside = |b: f64| lo < b && b < hi;
    let mut breaks: Vec<f64> = match a.breaks.as_deref().filter(|b| !b.is_empty()) {
        Some(b) => b.to_vec(),
        None => {
            let step = nice_step((hi - lo) / a.ranges.max(1) as f64);
            if step > 0.0 {
                let (k0, k1) = ((lo / step).floor() as i64, (hi / step).ceil() as i64);
                (k0..=k1).map(|k| k as f64 * step).filter(|b| inside(*b)).collect()
            } else {
                Vec::new()
            }
        }
    };
    if inside(0.0) && !breaks.iter().any(|b| *b == 0.0) {
        breaks.push(0.0);
    }
    breaks.sort_by(|a, b| a.partial_cmp(b).unwrap());
    breaks.dedup();
    let mut edges = vec![breaks.first().map_or(lo, |b| lo.min(*b))];
    edges.extend(breaks.iter().copied());
    edges.push(breaks.last().map_or(hi, |b| hi.max(*b)));
    edges.windows(2).map(|w| (w[0], w[1])).collect()
}

/// The legend label of a cut/fill range: `Cut 0.50–1.00 m` (shallow depth
/// first, as a positive number), `Fill 0.00–0.25 m`, or, for a range that
/// somehow holds both, `Cut 0.50 to fill 0.25 m`.
pub fn cut_fill_label(lo: f64, hi: f64) -> String {
    if hi <= 0.0 {
        format!("Cut {:.2}–{:.2} m", -hi, -lo)
    } else if lo >= 0.0 {
        format!("Fill {lo:.2}–{hi:.2} m")
    } else {
        format!("Cut {:.2} to fill {hi:.2} m", -lo)
    }
}

/// Civil 3D's surface analysis: equal-interval ranges over the surface's
/// values (directions over the whole circle), one colour per range, or
/// user-defined ranges split at `breaks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    pub kind: AnalysisKind,
    pub ranges: usize,
    /// User-defined range bounds (Civil 3D's user-defined ranges), strictly
    /// ascending: n values give n + 1 ranges, from the surface's lowest value
    /// to the first break, …, from the last break to the highest. They
    /// override `ranges` while set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breaks: Option<Vec<f64>>,
    /// How a cut/fill analysis is coloured; nothing for the other kinds.
    #[serde(default, skip_serializing_if = "CutFillColors::is_ranges")]
    pub cut_fill_colors: CutFillColors,
}

impl Analysis {
    /// `ranges` equal-interval ranges.
    pub fn equal(kind: AnalysisKind, ranges: usize) -> Self {
        Self { kind, ranges, breaks: None, cut_fill_colors: CutFillColors::Ranges }
    }

    /// Whether this is a two-colour cut/fill analysis.
    pub fn two_tone(&self) -> bool {
        self.kind == AnalysisKind::CutFill && self.cut_fill_colors == CutFillColors::Two
    }

    /// Number of ranges the analysis has.
    pub fn range_count(&self) -> usize {
        match &self.breaks {
            Some(b) => b.len() + 1,
            None => self.ranges.max(1),
        }
    }
}

/// Checks user-defined breaks: at least one, finite, strictly ascending.
pub fn check_breaks(breaks: &[f64]) -> std::result::Result<(), String> {
    if breaks.is_empty() {
        return Err("give at least one break value".into());
    }
    if breaks.iter().any(|b| !b.is_finite()) {
        return Err("break values must be numbers".into());
    }
    if let Some(w) = breaks.windows(2).find(|w| w[1] <= w[0]) {
        return Err(format!("break values must go up: {} then {}", w[0], w[1]));
    }
    Ok(())
}

/// Plan (2D) area of each analysis range, as Civil 3D's analysis table
/// lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct AnalysisAreas {
    /// (low, high, plan area) per range.
    pub ranges: Vec<(f64, f64, f64)>,
    /// Area of triangles in no range (flat triangles, for direction).
    pub unclassified: f64,
    /// Plan area of the whole surface.
    pub total: f64,
}

/// Plan area of a polygon of (n, e, …) points.
fn plan_area(poly: &[[f64; 3]]) -> f64 {
    let n = poly.len();
    if n == 0 {
        return 0.0;
    }
    // From the first corner: coordinates near E 500000, N 5000000 would lose
    // their last digits in the products (Hunt 52).
    let o = poly[0];
    (0..n).map(|k| { let (a, b) = (poly[k], poly[(k + 1) % n]); (a[1] - o[1]) * (b[0] - o[0]) - (b[1] - o[1]) * (a[0] - o[0]) }).sum::<f64>().abs() / 2.0
}

/// The range of `bounds` holding `z`: the upper range on a bound, exactly
/// as [`Tin::analysis`] classifies a value there. Values below or above the
/// bounds take the lowest or highest range; no ranges gives `None`.
pub fn range_index(bounds: &[(f64, f64)], z: f64) -> Option<usize> {
    if bounds.is_empty() {
        return None;
    }
    Some(bounds.iter().position(|&(_, hi)| z < hi).unwrap_or(bounds.len() - 1))
}

/// The part of a planar polygon where z is ≥ `level` (`above`) or ≤ it,
/// with z linear along the edges (Sutherland–Hodgman on one plane).
pub(super) fn clip_z(poly: &[[f64; 3]], level: f64, above: bool) -> Vec<[f64; 3]> {
    let inside = |p: &[f64; 3]| if above { p[2] >= level } else { p[2] <= level };
    let mut out = Vec::with_capacity(poly.len() + 2);
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        if inside(&a) {
            out.push(a);
        }
        if inside(&a) != inside(&b) {
            let t = (level - a[2]) / (b[2] - a[2]);
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), level]);
        }
    }
    out
}

/// Whether a triangle (northing, easting, z corners) has next to no plan
/// area: its plan height over the longest plan edge is under 1 µm (the
/// same-point tolerance), or all three corners are at one plan position.
/// Such a triangle is vertical or a float-noise sliver along a straight
/// line of points (B1: three nearly collinear corridor points at the end
/// section gave a slope of 1e14 %). Its slope and direction mean nothing,
/// so statistics, slope analysis and slope arrows leave it out.
pub fn plan_degenerate(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> bool {
    let (u, v) = ([b[1] - a[1], b[0] - a[0]], [c[1] - a[1], c[0] - a[0]]);
    let twice_area = (u[0] * v[1] - u[1] * v[0]).abs();
    let longest = u[0].hypot(u[1]).max(v[0].hypot(v[1])).max((c[1] - b[1]).hypot(c[0] - b[0]));
    !(twice_area > super::tin_edit::ON * longest) || longest < super::tin_edit::ON
}

/// Elevation, slope (%) and downhill azimuth (degrees) of a triangle;
/// azimuth is `None` on flat triangles. A triangle with no plan area to
/// speak of ([`plan_degenerate`]) has an infinite slope and no azimuth.
pub fn triangle_values(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> (f64, f64, Option<f64>) {
    // Normal in (easting, northing, z).
    let (u, v) = ([b[1] - a[1], b[0] - a[0], b[2] - a[2]], [c[1] - a[1], c[0] - a[0], c[2] - a[2]]);
    let nx = u[1] * v[2] - u[2] * v[1];
    let ny = u[2] * v[0] - u[0] * v[2];
    let nz = u[0] * v[1] - u[1] * v[0];
    let z = (a[2] + b[2] + c[2]) / 3.0;
    if plan_degenerate(a, b, c) {
        return (z, f64::INFINITY, None);
    }
    let (de, dn) = (nx / nz, ny / nz); // downhill direction
    let slope = de.hypot(dn) * 100.0;
    let az = (slope > 1e-9).then(|| de.atan2(dn).to_degrees().rem_euclid(360.0));
    (z, slope, az)
}

/// The pieces of `tri` in each elevation range of `bounds`: one per range
/// the triangle reaches, cut at the range's bounds with z linear on the
/// triangle (the lowest and highest ranges reach below and above the
/// bounds). A flat triangle lies on one value, so it is one whole piece in
/// the range that holds that value (`k`, the upper one on a bound) exactly
/// as `analysis` classifies it; clipping would drop it from both
/// neighbouring ranges.
fn elevation_pieces(tri: &[[f64; 3]; 3], bounds: &[(f64, f64)], k: Option<usize>) -> Vec<(usize, Vec<[f64; 3]>)> {
    let (zlo, zhi) = tri.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p[2]), h.max(p[2])));
    if zlo == zhi {
        return k.map(|k| (k, tri.to_vec())).into_iter().collect();
    }
    let last = bounds.len().saturating_sub(1);
    let mut out = Vec::new();
    for (r, &(lo, hi)) in bounds.iter().enumerate() {
        if (r > 0 && zhi <= lo) || (r < last && zlo >= hi) {
            continue;
        }
        let mut poly = tri.to_vec();
        if r > 0 && zlo < lo {
            poly = clip_z(&poly, lo, true);
        }
        if r < last && zhi > hi && poly.len() >= 3 {
            poly = clip_z(&poly, hi, false);
        }
        if poly.len() >= 3 {
            out.push((r, poly));
        }
    }
    out
}

impl Tin {
    /// Range index per triangle (`None`: flat, for direction) and the
    /// ranges' (low, high) bounds.
    pub fn analysis(&self, a: &Analysis) -> (Vec<Option<usize>>, Vec<(f64, f64)>) {
        let n = a.ranges.max(1);
        let vals: Vec<Option<f64>> = self
            .triangles
            .iter()
            .map(|&t| {
                let (z, slope, az) = triangle_values(self.corner(t, 0), self.corner(t, 1), self.corner(t, 2));
                match a.kind {
                    AnalysisKind::Elevation | AnalysisKind::CutFill => Some(z),
                    AnalysisKind::Slope => slope.is_finite().then_some(slope),
                    AnalysisKind::Direction => az,
                }
            })
            .collect();
        let (lo, hi) = match a.kind {
            AnalysisKind::Direction => (0.0, 360.0),
            _ => vals.iter().flatten().fold((f64::MAX, f64::MIN), |(l, h), &v| (l.min(v), h.max(v))),
        };
        if lo > hi {
            return (vec![None; vals.len()], Vec::new());
        }
        if a.kind == AnalysisKind::CutFill {
            // Depth steps with zero as a break, over the surface's lowest
            // and highest depth (clipped there like elevation ranges).
            let (zlo, zhi) = self.z_range();
            let bounds = cut_fill_bounds(zlo, zhi, a);
            let b: Vec<f64> = bounds.iter().skip(1).map(|r| r.0).collect();
            let idx = vals.iter().map(|v| v.map(|v| b.partition_point(|&x| x <= v))).collect();
            return (idx, bounds);
        }
        if let Some(b) = a.breaks.as_deref().filter(|b| !b.is_empty()) {
            // Elevation ranges run from the surface's lowest to its highest
            // point (not triangle means), as the areas are clipped there. The
            // bounds widen to the breaks, so a range outside the data is
            // empty but still in order.
            let (lo, hi) = if a.kind == AnalysisKind::Elevation { self.z_range() } else { (lo, hi) };
            let mut edges = vec![lo.min(b[0])];
            edges.extend_from_slice(b);
            edges.push(hi.max(b[b.len() - 1]));
            let bounds = edges.windows(2).map(|w| (w[0], w[1])).collect();
            let idx = vals.iter().map(|v| v.map(|v| b.partition_point(|&x| x <= v))).collect();
            return (idx, bounds);
        }
        let step = ((hi - lo) / n as f64).max(1e-12);
        let bounds = (0..n).map(|k| (lo + k as f64 * step, if k + 1 == n { hi } else { lo + (k + 1) as f64 * step })).collect();
        let idx = vals.iter().map(|v| v.map(|v| (((v - lo) / step).floor() as usize).min(n - 1))).collect();
        (idx, bounds)
    }

    /// Plan area of each analysis range, with its bounds (for elevation,
    /// the outer bounds are the surface's lowest and highest points). Elevation ranges clip every
    /// triangle at the range bounds (z linear on the triangle), the lowest
    /// and highest ranges reaching below and above them, so the areas add up
    /// to the surface's. Slope and direction have one value per triangle:
    /// the whole triangle counts in its range.
    pub fn analysis_areas(&self, a: &Analysis) -> AnalysisAreas {
        let (idx, bounds) = self.analysis(a);
        let mut areas = vec![0.0; bounds.len()];
        let (mut unclassified, mut total) = (0.0, 0.0);
        for (t, k) in self.triangles.iter().zip(&idx) {
            let tri = [self.corner(*t, 0), self.corner(*t, 1), self.corner(*t, 2)];
            let whole = plan_area(&tri);
            total += whole;
            if !a.kind.by_elevation() || bounds.is_empty() {
                match k {
                    Some(k) => areas[*k] += whole,
                    None => unclassified += whole,
                }
                continue;
            }
            for (r, poly) in elevation_pieces(&tri, &bounds, *k) {
                areas[r] += plan_area(&poly);
            }
        }
        let mut ranges: Vec<(f64, f64, f64)> = bounds.iter().zip(areas).map(|(&(l, h), ar)| (l, h, ar)).collect();
        if a.kind.by_elevation() && !ranges.is_empty() {
            // The outer ranges' areas reach the surface's lowest and highest points.
            let (zlo, zhi) = self.z_range();
            ranges[0].0 = ranges[0].0.min(zlo);
            let n = ranges.len() - 1;
            ranges[n].1 = ranges[n].1.max(zhi);
        }
        AnalysisAreas { ranges, unclassified, total }
    }

    /// The surface's pieces in each analysis range, for style banding:
    /// `pieces[r]` holds the plan polygons (vertices with z) of range `r`,
    /// clipped exactly as [`Tin::analysis_areas`] counts them. Slope and
    /// direction have one value per triangle, so each piece is a whole
    /// triangle; triangles with no value are left out.
    pub fn analysis_pieces(&self, a: &Analysis) -> Vec<Vec<Vec<[f64; 3]>>> {
        let (idx, bounds) = self.analysis(a);
        let mut pieces = vec![Vec::new(); bounds.len()];
        for (t, k) in self.triangles.iter().zip(&idx) {
            let tri = [self.corner(*t, 0), self.corner(*t, 1), self.corner(*t, 2)];
            if !a.kind.by_elevation() || bounds.is_empty() {
                if let Some(k) = k {
                    pieces[*k].push(tri.to_vec());
                }
                continue;
            }
            for (r, poly) in elevation_pieces(&tri, &bounds, *k) {
                pieces[r].push(poly);
            }
        }
        pieces
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 20 × 20 m square sloping from z −1 at e 0 to +1 at e 20.
    fn plane() -> Tin {
        Tin { vertices: vec![[0.0, 0.0, -1.0], [0.0, 20.0, 1.0], [20.0, 0.0, -1.0], [20.0, 20.0, 1.0]], triangles: vec![[0, 1, 2], [1, 3, 2]] }
    }

    #[test]
    fn two_tone_bounds_split_at_zero_only() {
        assert_eq!(two_tone_bounds(-1.5, 2.0), vec![(-1.5, 0.0), (0.0, 2.0)]);
        assert_eq!(two_tone_bounds(0.5, 2.0), vec![(0.5, 2.0)]);
        assert_eq!(two_tone_bounds(-2.0, -1.0), vec![(-2.0, -1.0)]);
        assert_eq!(two_tone_bounds(0.0, 0.0), vec![(0.0, 0.0)]);
        assert_eq!(two_tone_label(-1.0, 0.0), "Cut (to 1.00 m)");
        assert_eq!(two_tone_label(0.0, 0.8), "Fill (to 0.80 m)");
        assert_eq!(two_tone_label(-0.5, 0.25), "Cut 0.50 to fill 0.25 m");
    }

    /// With two colours the analysis has one cut and one fill range
    /// whatever RANGES and BREAKS say; areas and pieces split at zero.
    #[test]
    fn two_tone_analysis_classifies_by_sign() {
        let tin = plane();
        let mut a = Analysis::equal(AnalysisKind::CutFill, 5);
        assert!(!a.two_tone());
        assert!(tin.analysis(&a).1.len() > 2);
        a.cut_fill_colors = CutFillColors::Two;
        a.breaks = Some(vec![-0.5, 0.5]);
        assert!(a.two_tone());
        let (idx, bounds) = tin.analysis(&a);
        assert_eq!(bounds, vec![(-1.0, 0.0), (0.0, 1.0)]);
        // The west triangle's mean depth is −1/3 (cut), the east one's +1/3 (fill).
        assert_eq!(idx, vec![Some(0), Some(1)]);
        let areas = tin.analysis_areas(&a);
        assert_eq!(areas.ranges.len(), 2);
        assert!((areas.ranges[0].2 - 200.0).abs() < 1e-9 && (areas.ranges[1].2 - 200.0).abs() < 1e-9, "{areas:?}");
        let pieces = tin.analysis_pieces(&a);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].iter().flatten().all(|p| p[2] <= 1e-9) && pieces[1].iter().flatten().all(|p| p[2] >= -1e-9));
        // All fill: one range.
        let mut fill = plane();
        for v in fill.vertices.iter_mut() {
            v[2] += 2.0;
        }
        let (idx, bounds) = fill.analysis(&a);
        assert_eq!((bounds, idx), (vec![(1.0, 3.0)], vec![Some(0), Some(0)]));
        // Not a cut/fill analysis: the colours mean nothing.
        let mut slope = Analysis::equal(AnalysisKind::Slope, 3);
        slope.cut_fill_colors = CutFillColors::Two;
        assert!(!slope.two_tone());
        assert_eq!(tin.analysis(&slope).1.len(), 3);
    }

    /// The colours are saved only when two-tone, and a file without them
    /// reads as shaded ranges.
    #[test]
    fn cut_fill_colors_serde() {
        let mut a = Analysis::equal(AnalysisKind::CutFill, 5);
        let s = serde_json::to_string(&a).unwrap();
        assert!(!s.contains("cut_fill_colors"), "{s}");
        a.cut_fill_colors = CutFillColors::Two;
        let s = serde_json::to_string(&a).unwrap();
        assert!(s.contains("\"cut_fill_colors\":\"two\""), "{s}");
        assert_eq!(serde_json::from_str::<Analysis>(&s).unwrap(), a);
        let old: Analysis = serde_json::from_str("{\"kind\":\"cutfill\",\"ranges\":5}").unwrap();
        assert_eq!(old.cut_fill_colors, CutFillColors::Ranges);
    }
}
