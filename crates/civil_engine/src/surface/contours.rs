// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// Civil 3D's contour weeding defaults: 15 m and 4°.
pub const WEED_DEFAULT: (f64, f64) = (15.0, 4.0);
/// Civil 3D's contour supplementing defaults: 100 m and a 1 m mid-ordinate.
pub const SUPPLEMENT_DEFAULT: (f64, f64) = (100.0, 1.0);

/// Contour elevations of a surface at its style's minor interval, each
/// with whether it is a major contour; none when the interval is 0.
pub fn contour_levels(tin: &Tin, style: &SurfaceStyle) -> Vec<(f64, bool)> {
    let mut out = Vec::new();
    if style.minor_interval <= 0.0 || tin.vertices.is_empty() {
        return out;
    }
    let (lo, hi) = tin.z_range();
    let start = (lo / style.minor_interval).ceil();
    if !start.is_finite() || start > i64::MAX as f64 {
        return out; // a range or interval this extreme makes no levels
    }
    let mut k = start as i64;
    // A tiny interval over a tall surface would make billions of levels and
    // draw them until the process dies; stop at a sane maximum.
    const MAX_LEVELS: usize = 100_000;
    while (k as f64) * style.minor_interval <= hi && out.len() < MAX_LEVELS {
        let z = k as f64 * style.minor_interval;
        out.push((z, style.major_interval > 0.0 && is_multiple(z, style.major_interval)));
        k += 1;
    }
    out
}

fn is_multiple(s: f64, step: f64) -> bool {
    ((s / step).round() * step - s).abs() < 1e-6
}

/// A contour added to a surface (Civil 3D's Add Contour Data): one polyline
/// of (northing, easting, elevation) at its elevation (closed ones repeat
/// their first vertex), with its weeding (distance, angle °) and
/// supplementing (distance, mid-ordinate) factors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContourData {
    pub points: Vec<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weed: Option<(f64, f64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplement: Option<(f64, f64)>,
}

impl ContourData {
    /// The vertices the surface gets: weeded, then supplemented.
    pub fn vertices(&self) -> Vec<[f64; 3]> {
        let v = match self.weed {
            Some((d, a)) => weed(&self.points, d, a),
            None => self.points.clone(),
        };
        match self.supplement {
            Some((d, _)) => supplement(&v, d),
            None => v,
        }
    }
}

fn plan_dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// Contour weeding: drop a vertex closer than `distance` to the last kept
/// one when the direction changes there (between its two segments) by less
/// than `angle` degrees. The first and last vertices always stay.
pub fn weed(line: &[[f64; 3]], distance: f64, angle: f64) -> Vec<[f64; 3]> {
    if line.len() <= 2 {
        return line.to_vec();
    }
    let mut out = vec![line[0]];
    for i in 1..line.len() - 1 {
        let (kept, prev, here, next) = (*out.last().unwrap(), line[i - 1], line[i], line[i + 1]);
        let a1 = (here[1] - prev[1]).atan2(here[0] - prev[0]);
        let a2 = (next[1] - here[1]).atan2(next[0] - here[0]);
        let mut turn = (a2 - a1).abs() % std::f64::consts::TAU;
        if turn > std::f64::consts::PI {
            turn = std::f64::consts::TAU - turn;
        }
        if !(plan_dist(kept, here) < distance && turn.to_degrees() < angle) {
            out.push(here);
        }
    }
    out.push(line[line.len() - 1]);
    out
}

/// Most vertices `supplement` adds to one line. A distance far under the
/// line's length (a typo, or a damaged file) would otherwise make billions
/// of them and run the process out of memory; past this the distance is
/// raised to fit.
pub const MAX_SUPPLEMENT_VERTICES: f64 = 1e6;

/// Most chords `flatten_arc` makes of one arc (a tiny mid-ordinate).
pub const MAX_ARC_CHORDS: f64 = 1e5;

/// Contour supplementing: add vertices (elevations interpolated) so no
/// segment is longer than `distance` (raised when that would add more than
/// [`MAX_SUPPLEMENT_VERTICES`]).
pub fn supplement(line: &[[f64; 3]], distance: f64) -> Vec<[f64; 3]> {
    let Some(&first) = line.first() else { return vec![] };
    let total: f64 = line.windows(2).map(|w| plan_dist(w[0], w[1])).sum();
    let distance = distance.max(total / MAX_SUPPLEMENT_VERTICES);
    let mut out = vec![first];
    for w in line.windows(2) {
        let (a, b) = (w[0], w[1]);
        let n = (plan_dist(a, b) / distance).ceil().max(1.0).min(MAX_SUPPLEMENT_VERTICES) as usize;
        for k in 1..=n {
            let t = k as f64 / n as f64;
            out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]), a[2] + t * (b[2] - a[2])]);
        }
    }
    out
}

/// Points along a polyline arc from `a` to `b` (plan (n, e), at `z`) with
/// DXF `bulge` (tan of a quarter of the angle; positive counter-clockwise
/// in (x = e, y = n)), so no chord is more than `mid_ordinate` off the arc;
/// `b` is included, `a` is not.
pub fn flatten_arc(a: [f64; 2], b: [f64; 2], bulge: f64, mid_ordinate: f64, z: f64) -> Vec<[f64; 3]> {
    let chord = (b[0] - a[0]).hypot(b[1] - a[1]);
    if bulge.abs() < 1e-12 || chord < 1e-12 {
        return vec![[b[0], b[1], z]];
    }
    let theta = 4.0 * bulge.atan(); // signed central angle
    let r = chord / (2.0 * (theta / 2.0).sin()).abs();
    // Segments: a chord of angle φ is r(1 − cos(φ/2)) off the arc.
    let phi_max = if mid_ordinate >= r { std::f64::consts::PI } else { 2.0 * (1.0 - mid_ordinate / r).acos() };
    let n = (theta.abs() / phi_max).ceil().max(1.0).min(MAX_ARC_CHORDS) as usize;
    // Centre in (x = e, y = n): from the chord midpoint along its left
    // normal, (c/2)(1 − b²)/(2b) (positive to the left for b > 0).
    let (ax, ay, bx, by) = (a[1], a[0], b[1], b[0]);
    let (ux, uy) = ((bx - ax) / chord, (by - ay) / chord);
    let off = chord / 2.0 * (1.0 - bulge * bulge) / (2.0 * bulge);
    let (cx, cy) = ((ax + bx) / 2.0 - uy * off, (ay + by) / 2.0 + ux * off);
    let start = (ay - cy).atan2(ax - cx);
    (1..=n)
        .map(|k| {
            if k == n {
                return [b[0], b[1], z];
            }
            let t = start + theta * k as f64 / n as f64;
            [cy + r * t.sin(), cx + r * t.cos(), z]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minor interval small enough to make billions of contour levels (a
    /// damaged surface style) stops at a sane maximum; an interval so small
    /// the first level is out of i64 makes none. Neither hangs.
    #[test]
    fn a_tiny_interval_stops_at_a_sane_level_count() {
        let tin = Tin { vertices: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 100.0], [0.0, 1.0, 100.0]], triangles: vec![[0, 1, 2]] };
        let style = SurfaceStyle { minor_interval: 1e-9, ..Default::default() };
        assert_eq!(contour_levels(&tin, &style).len(), 100_000, "capped");
        let style = SurfaceStyle { minor_interval: 1e-300, ..Default::default() };
        assert_eq!(contour_levels(&tin, &style).len(), 100_000, "still capped");
        let empty = Tin::default();
        assert!(contour_levels(&empty, &SurfaceStyle::default()).is_empty());
    }

    /// A supplement distance (or an arc mid-ordinate) a billionth of the line
    /// would add billions of vertices; both stop at a named cap instead.
    #[test]
    fn a_tiny_supplement_distance_or_mid_ordinate_is_capped() {
        let line = [[0.0, 0.0, 0.0], [1000.0, 0.0, 10.0]];
        let out = supplement(&line, 1e-4);
        assert!(out.len() as f64 <= MAX_SUPPLEMENT_VERTICES + 2.0, "{} vertices", out.len());
        assert_eq!(*out.last().unwrap(), [1000.0, 0.0, 10.0], "still ends on the line's end");
        let arc = flatten_arc([0.0, 0.0], [0.0, 100.0], 0.5, 1e-12, 0.0);
        assert!(arc.len() as f64 <= MAX_ARC_CHORDS, "{} chords", arc.len());
        assert_eq!(*arc.last().unwrap(), [0.0, 100.0, 0.0]);
        // Normal values are untouched.
        assert_eq!(supplement(&line, 250.0).len(), 5);
    }
}
