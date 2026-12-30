// SPDX-License-Identifier: LGPL-2.1-or-later
// Part of the TIN surface module; see mod.rs.

use super::*;

/// What a surface boundary does (Civil 3D's boundary types).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BoundaryKind {
    /// Only the triangles inside are kept.
    Outer,
    /// The triangles inside are hidden (holes: buildings, ponds).
    Hide,
    /// The triangles inside an earlier hide are shown again.
    Show,
}

/// A closed polygon in plan (northing, easting) that clips the surface.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub name: String,
    pub kind: BoundaryKind,
    /// Cut the triangles along the polygon (Civil 3D's non-destructive
    /// breakline) instead of keeping or dropping whole triangles.
    #[serde(rename = "nonDestructive", default)]
    pub non_destructive: bool,
    pub points: Vec<Point>,
}

impl Boundary {
    /// A boundary through `points`, without repeated vertices (a closing
    /// vertex equal to the first included). Fails with fewer than 3.
    pub fn new(name: &str, kind: BoundaryKind, non_destructive: bool, points: &[Point]) -> Result<Self> {
        let mut pts: Vec<Point> = Vec::with_capacity(points.len());
        for &p in points {
            if !(p.n.is_finite() && p.e.is_finite()) {
                return err("A boundary point is not finite");
            }
            if pts.last().is_none_or(|q| q.distance(p) > 1e-9) {
                pts.push(p);
            }
        }
        while pts.len() > 1 && pts[0].distance(pts[pts.len() - 1]) <= 1e-9 {
            pts.pop();
        }
        if pts.len() < 3 {
            return err("A boundary needs at least 3 distinct points");
        }
        Ok(Self { name: name.to_owned(), kind, non_destructive, points: pts })
    }

    /// Whether `p` is inside the polygon (even-odd rule).
    pub fn contains(&self, p: Point) -> bool {
        in_polygon(&self.points, p)
    }

    /// Plan area of the polygon (unsigned).
    pub fn area(&self) -> f64 {
        let n = self.points.len();
        let Some(&o) = self.points.first() else { return 0.0 };
        // From the first corner, so real-world coordinates keep their digits (Hunt 52).
        (0..n).map(|k| { let (a, b) = (self.points[k], self.points[(k + 1) % n]); (a.e - o.e) * (b.n - o.n) - (b.e - o.e) * (a.n - o.n) }).sum::<f64>().abs() / 2.0
    }
}

impl std::fmt::Display for BoundaryKind {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Self::Outer => "outer",
            Self::Hide => "hide",
            Self::Show => "show",
        })
    }
}

pub(super) fn in_polygon(poly: &[Point], p: Point) -> bool {
    let mut c = false;
    for k in 0..poly.len() {
        let (a, b) = (poly[k], poly[(k + 1) % poly.len()]);
        if (a.e > p.e) != (b.e > p.e) && p.n < a.n + (p.e - a.e) / (b.e - a.e) * (b.n - a.n) {
            c = !c;
        }
    }
    c
}

/// A surface breakline (Civil 3D's Add Breaklines). A standard one is
/// stored as a bare array of (northing, easting, elevation), as before
/// breakline types existed, so old surfaces load and save unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Breakline {
    /// Vertices become points, segments triangle edges.
    Standard(Vec<[f64; 3]>),
    Typed(TypedBreakline),
    /// A feature line (`RD_FEATLINE`) added as a standard breakline: its
    /// points as they were last read from the project, so the surface
    /// builds without it; a rebuild reads them again
    /// ([`Breakline::refresh_features`]).
    Feature(FeatureBreakline),
}

/// A feature line's breakline: its name and its 3D points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBreakline {
    pub feature_line: String,
    pub points: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypedBreakline {
    #[serde(flatten)]
    pub kind: BreaklineKind,
    pub points: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum BreaklineKind {
    /// A line in plan whose vertices take the elevation of the nearest
    /// data point (not interpolated), then a standard breakline.
    Proximity,
    /// The line is the wall's top; a second line `height` below it, 1 mm
    /// to `side`, is its foot (the tiny offset keeps the TIN 2.5D).
    Wall { height: f64, side: Side },
    /// A line in plan: the surface gets edges along it, z from the surface,
    /// without changing its shape or adding data points.
    NonDestructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Breakline {
    pub fn points(&self) -> &[[f64; 3]] {
        match self {
            Breakline::Standard(p) => p,
            Breakline::Typed(t) => &t.points,
            Breakline::Feature(f) => &f.points,
        }
    }

    /// The feature line this breakline follows, if it is one.
    pub fn feature_line(&self) -> Option<&str> {
        match self {
            Breakline::Feature(f) => Some(&f.feature_line),
            _ => None,
        }
    }

    /// Read every feature-line breakline's points again with `points_of`
    /// (`None`: the line is gone, its last points stay). Returns the names
    /// of the lines that were gone.
    pub fn refresh_features(lines: &mut [Breakline], points_of: &dyn Fn(&str) -> Option<Vec<[f64; 3]>>) -> Vec<String> {
        let mut gone = Vec::new();
        for bl in lines {
            if let Breakline::Feature(f) = bl {
                match points_of(&f.feature_line) {
                    Some(p) if p.len() >= 2 => f.points = p,
                    _ => gone.push(f.feature_line.clone()),
                }
            }
        }
        gone
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Breakline::Standard(_) => "standard",
            Breakline::Feature(_) => "feature line",
            Breakline::Typed(t) => match t.kind {
                BreaklineKind::Proximity => "proximity",
                BreaklineKind::Wall { .. } => "wall",
                BreaklineKind::NonDestructive => "non-destructive",
            },
        }
    }
}

/// A polyline of (northing, easting, elevation).
pub type Line3 = Vec<[f64; 3]>;

/// Horizontal offset of a wall's foot from its top line (Civil 3D's tiny offset).
pub const WALL_OFFSET: f64 = 0.001;

/// A wall's top (as given) and foot (`height` lower, `WALL_OFFSET` to
/// `side` of the line's direction; at a vertex, along the bisector of its
/// two segments' normals).
pub fn wall_lines(top: &[[f64; 3]], height: f64, side: Side) -> Result<(Line3, Line3)> {
    if !(height.is_finite() && height > 0.0) {
        return err("A wall's height must be above 0");
    }
    if top.len() < 2 {
        return err("A wall needs at least 2 vertices");
    }
    // In plan (x = e, y = n) the right of (dx, dy) is (dy, −dx): for a
    // direction (dn, de) that is n = −de, e = dn.
    let normal = |a: [f64; 3], b: [f64; 3]| {
        let (dn, de) = (b[0] - a[0], b[1] - a[1]);
        let l = dn.hypot(de);
        let (rn, re) = (-de / l, dn / l);
        if side == Side::Right { (rn, re) } else { (-rn, -re) }
    };
    let n = top.len();
    let foot = (0..n)
        .map(|i| {
            let (mut on, mut oe) = (0.0, 0.0);
            if i > 0 {
                let (a, b) = normal(top[i - 1], top[i]);
                on += a;
                oe += b;
            }
            if i + 1 < n {
                let (a, b) = normal(top[i], top[i + 1]);
                on += a;
                oe += b;
            }
            let l = on.hypot(oe).max(1e-12);
            [top[i][0] + WALL_OFFSET * on / l, top[i][1] + WALL_OFFSET * oe / l, top[i][2] - height]
        })
        .collect();
    Ok((top.to_vec(), foot))
}

/// A proximity breakline's vertices: each takes the elevation of the
/// nearest of `data` in plan.
pub fn proximity_line(line: &[[f64; 3]], data: &[(Point, f64)]) -> Result<Vec<[f64; 3]>> {
    if data.is_empty() {
        return err("A proximity breakline needs surface points to take its elevations from");
    }
    Ok(line
        .iter()
        .map(|v| {
            let p = Point::new(v[0], v[1]);
            let z = data.iter().min_by(|a, b| a.0.distance(p).total_cmp(&b.0.distance(p))).unwrap().1;
            [v[0], v[1], z]
        })
        .collect())
}
