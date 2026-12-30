// SPDX-License-Identifier: GPL-3.0-or-later
//! Parcel reports: the boundary as courses, the inverse / map check and the
//! legal description.
//!
//! **Courses** start at the north-west corner (the vertex with the greatest
//! northing − easting) and go clockwise, as Salvadoran and most Latin
//! American descriptions do. A line is a bearing and distance; an arc its
//! radius, length, central angle (Δ), turn (right/left) and chord bearing
//! and distance.
//!
//! **Map check** (Civil 3D's Mapcheck): the courses as written (bearings to
//! the second, distances to the millimetre; arcs by their chords) are
//! walked from the start; the gap between where the walk ends and the
//! start is the closure error, and precision is 1 : perimeter / error.
//!
//! **Legal description** ("rumbo y distancia"): one paragraph per parcel.
//! - en: `Beginning at point 1 (N …, E …); thence N 45°30'15" E a distance
//!   of 25.000 m to point 2; …; to the point of beginning.`
//! - es: `Partiendo del punto 1 (N …, E …), rumbo N 45°30'15" E, distancia
//!   25.000 m, se llega al punto 2; de este punto, …; se llega al punto de
//!   partida, cerrando así el polígono.` West is written `O` (Oeste).
//!   Numbers keep the decimal point. Areas in m² (2 decimals) and ha (4).

use super::bearing::{dms_deg, of_course, quadrant_in, Lang};
use super::geom::*;
use super::{Kind, Shape};

/// One course of a boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Course {
    Line { from: P2, to: P2, bearing: f64, distance: f64 },
    /// `right`: the curve turns clockwise.
    Arc { from: P2, to: P2, radius: f64, length: f64, delta: f64, right: bool, chord_bearing: f64, chord: f64 },
}

impl Course {
    pub fn of(s: &Seg) -> Self {
        let bearing = of_course(s.a, s.b);
        if s.is_arc() {
            Course::Arc { from: s.a, to: s.b, radius: s.radius(), length: s.length(), delta: s.sweep().abs(), right: s.sweep() < 0.0, chord_bearing: bearing, chord: s.chord() }
        } else {
            Course::Line { from: s.a, to: s.b, bearing, distance: s.chord() }
        }
    }
    pub fn from(&self) -> P2 {
        match *self {
            Course::Line { from, .. } | Course::Arc { from, .. } => from,
        }
    }
    pub fn to(&self) -> P2 {
        match *self {
            Course::Line { to, .. } | Course::Arc { to, .. } => to,
        }
    }
    /// The bearing and distance walked (an arc's chord).
    pub fn walk(&self) -> (f64, f64) {
        match *self {
            Course::Line { bearing, distance, .. } => (bearing, distance),
            Course::Arc { chord_bearing, chord, .. } => (chord_bearing, chord),
        }
    }
    pub fn length(&self) -> f64 {
        match *self {
            Course::Line { distance, .. } => distance,
            Course::Arc { length, .. } => length,
        }
    }
}

/// The ring's courses from the north-west corner, clockwise.
pub fn courses(ring: &[Seg]) -> Vec<Course> {
    let cw: Vec<Seg> = if ring_area(ring) > 0.0 { ring.iter().rev().map(Seg::reversed).collect() } else { ring.to_vec() };
    if cw.is_empty() {
        return Vec::new();
    }
    let start = (0..cw.len()).max_by(|&i, &j| {
        let (a, b) = (cw[i].a, cw[j].a);
        (a[1] - a[0]).total_cmp(&(b[1] - b[0])).then(b[0].total_cmp(&a[0]))
    });
    let start = start.unwrap_or(0);
    (0..cw.len()).map(|k| Course::of(&cw[(start + k) % cw.len()])).collect()
}

/// A bearing rounded to the second, as written.
fn written_bearing(az: f64) -> f64 {
    (super::bearing::seconds(az) as f64 / 3600.0).to_radians()
}

fn written_distance(d: f64) -> f64 {
    (d * 1000.0).round() / 1000.0
}

/// A map check's result.
#[derive(Debug, Clone, PartialEq)]
pub struct MapCheck {
    pub start: P2,
    /// Where each walked course ends.
    pub points: Vec<P2>,
    /// Closure error (start − end), x then y, and its length.
    pub error: P2,
    pub error_len: f64,
    /// Bearing of the closing course (end back to the start).
    pub error_bearing: f64,
    /// Sum of the walked lengths (arcs by their length).
    pub perimeter: f64,
    /// N of 1 : N, `None` for a closure under 0.1 mm.
    pub precision: Option<f64>,
}

/// Walk `courses` as written from `start`.
pub fn mapcheck(courses: &[Course], start: P2) -> MapCheck {
    let mut p = start;
    let mut points = Vec::new();
    let mut perimeter = 0.0;
    for c in courses {
        let (az, d) = c.walk();
        let (az, d) = (written_bearing(az), written_distance(d));
        p = add(p, scale(from_azimuth(az), d));
        points.push(p);
        perimeter += match c {
            Course::Line { .. } => d,
            Course::Arc { length, .. } => written_distance(*length),
        };
    }
    let error = sub(start, p);
    let error_len = error[0].hypot(error[1]);
    MapCheck { start, points, error, error_len, error_bearing: azimuth(error), perimeter, precision: (error_len >= 1e-4).then(|| perimeter / error_len) }
}

impl MapCheck {
    /// `1:12345`, or `closes exactly`.
    pub fn precision_text(&self) -> String {
        match self.precision {
            Some(n) => format!("1:{:.0}", n),
            None => "closes (under 0.1 mm)".into(),
        }
    }
}

/// `600.00 m² (0.0600 ha)`.
pub fn area_text(area: f64) -> String {
    format!("{:.2} m² ({:.4} ha)", area, area / 10_000.0)
}

/// What a parcel is called in `lang`: `Lot 1`, `Lote 1 (Casa)`, `Right of
/// way 2`, `Derecho de vía 2`.
pub fn title(s: &Shape, lang: Lang) -> String {
    let p = &s.parcel;
    let word = match (p.kind, lang) {
        (Kind::Lot, Lang::En) => "Lot",
        (Kind::Lot, Lang::Es) => "Lote",
        (Kind::Row, Lang::En) => "Right of way",
        (Kind::Row, Lang::Es) => "Derecho de vía",
    };
    let base = format!("{word} {}", p.number);
    match &p.name {
        Some(n) if !n.trim().is_empty() && n.trim() != p.display_name_default() => format!("{base} ({})", n.trim()),
        _ => base,
    }
}

impl super::Parcel {
    fn display_name_default(&self) -> String {
        match self.kind {
            Kind::Lot => format!("Lot {}", self.number),
            Kind::Row => format!("ROW {}", self.number),
        }
    }
}

fn point_text(p: P2) -> String {
    format!("N {:.3}, E {:.3}", p[1], p[0])
}

/// One course in `lang`, ending at point `to` (`None`: the start).
fn course_text(c: &Course, to: Option<usize>, lang: Lang) -> String {
    let dest = match (to, lang) {
        (Some(k), Lang::En) => format!("to point {k}"),
        (None, Lang::En) => "to the point of beginning".to_owned(),
        (Some(k), Lang::Es) => format!("se llega al punto {k}"),
        (None, Lang::Es) => "se llega al punto de partida".to_owned(),
    };
    match (*c, lang) {
        (Course::Line { bearing, distance, .. }, Lang::En) => format!("thence {} a distance of {:.3} m {dest}", quadrant_in(bearing, lang), distance),
        (Course::Line { bearing, distance, .. }, Lang::Es) => format!("rumbo {}, distancia {:.3} m, {dest}", quadrant_in(bearing, lang), distance),
        (Course::Arc { radius, length, delta, right, chord_bearing, chord, .. }, Lang::En) => format!(
            "thence along a curve to the {} with a radius of {:.3} m, an arc length of {:.3} m and a central angle of {} (chord {} {:.3} m) {dest}",
            if right { "right" } else { "left" },
            radius,
            length,
            dms_deg(delta.to_degrees()),
            quadrant_in(chord_bearing, lang),
            chord
        ),
        (Course::Arc { radius, length, delta, right, chord_bearing, chord, .. }, Lang::Es) => format!(
            "curva a la {} de radio {:.3} m, longitud de arco {:.3} m y ángulo central {}, con cuerda de rumbo {} y distancia {:.3} m, {dest}",
            if right { "derecha" } else { "izquierda" },
            radius,
            length,
            dms_deg(delta.to_degrees()),
            quadrant_in(chord_bearing, lang),
            chord
        ),
    }
}

/// The legal description of a parcel in `lang` (see the module notes).
pub fn legal(s: &Shape, lang: Lang) -> String {
    let cs = courses(&s.ring);
    let head = match lang {
        Lang::En => format!("{}: area {}, perimeter {:.3} m.", title(s, lang), area_text(s.area), s.perimeter),
        Lang::Es => format!("{}: área {}, perímetro {:.3} m.", title(s, lang), area_text(s.area), s.perimeter),
    };
    if cs.is_empty() {
        return head;
    }
    let n = cs.len();
    let mut parts = Vec::new();
    for (k, c) in cs.iter().enumerate() {
        let to = (k + 1 < n).then_some(k + 2);
        let t = course_text(c, to, lang);
        parts.push(if k == 0 {
            match lang {
                Lang::En => format!("Beginning at point 1 ({}); {t}", point_text(c.from())),
                Lang::Es => format!("Partiendo del punto 1 ({}), {t}", point_text(c.from())),
            }
        } else {
            match lang {
                Lang::En => t,
                Lang::Es => format!("de este punto, {t}"),
            }
        });
    }
    let end = match lang {
        Lang::En => ", closing the polygon.",
        Lang::Es => ", cerrando así el polígono.",
    };
    format!("{head} {}{end}", parts.join("; "))
}
