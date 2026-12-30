// SPDX-License-Identifier: LGPL-2.1-or-later
//! Horizontal alignment: a chain of lines and curves with station equations.
//! Ported from Road `freecad/road/geometry/alignment/alignment.py` (© Hakan Seven).

pub mod best_fit;
pub mod build;
mod curve;
pub mod design;
pub mod fresnel;
pub mod layout_entities;
pub mod data;
pub mod tangent_rebuild;
mod line;
mod spiral;
mod stations;
pub mod warnings;

pub use curve::Curve;
pub use data::{AlignmentData, AlignmentKind, DesignSpeed, ElementData, OffsetOf, Rotation, SpiralData, Transition, TransitionKind, Widening};
pub use line::Line;
pub use spiral::{integrate_heading, Spiral, SpiralKind};
pub use stations::{restation, EquationAt, Increments, StaEquation};

use crate::{err, Point, Result};

/// Most pieces one element is cut into when drawn or sampled. A length from a
/// damaged file, or a radius near zero, would otherwise ask for billions.
pub const MAX_STROKE_PIECES: f64 = 1e6;

/// Road lets a distance overrun an element by up to 1 mm and snaps it to the end.
pub(crate) const OVERRUN_TOLERANCE: f64 = 0.001;

/// Side of the alignment as seen by someone travelling up-station in the
/// real world.
///
/// Road computes `left` as direction + 90° in its (N, E) frame. That frame is
/// mirrored, so Road's "left" is the real-world right, and its station/offset
/// gives right-side points a negative offset. We use the real-world sides, so
/// left is negative and right positive, as Road's documentation says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Line(Line),
    Curve(Curve),
    Spiral(Spiral),
}

impl Element {
    fn new(d: &ElementData) -> Result<Self> {
        Ok(match d {
            ElementData::Line(l) => Element::Line(Line::new(l)?),
            ElementData::Curve(c) => Element::Curve(Curve::new(c)?),
            ElementData::Spiral(c) => Element::Spiral(Spiral::new(c)?),
        })
    }

    /// Road's `get_type()`: the class name.
    pub fn type_name(&self) -> &'static str {
        match self {
            Element::Line(_) => "Line",
            Element::Curve(_) => "Curve",
            Element::Spiral(_) => "Spiral",
        }
    }

    pub fn length(&self) -> f64 {
        match self {
            Element::Line(l) => l.length,
            Element::Curve(c) => c.length,
            Element::Spiral(c) => c.length,
        }
    }

    pub fn sta_start(&self) -> f64 {
        match self {
            Element::Line(l) => l.sta_start,
            Element::Curve(c) => c.sta_start,
            Element::Spiral(c) => c.sta_start,
        }
    }

    fn sta_start_mut(&mut self) -> &mut f64 {
        match self {
            Element::Line(l) => &mut l.sta_start,
            Element::Curve(c) => &mut c.sta_start,
            Element::Spiral(c) => &mut c.sta_start,
        }
    }

    pub fn start(&self) -> Point {
        match self {
            Element::Line(l) => l.start,
            Element::Curve(c) => c.start,
            Element::Spiral(c) => c.start,
        }
    }

    pub fn end(&self) -> Point {
        match self {
            Element::Line(l) => l.end,
            Element::Curve(c) => c.end,
            Element::Spiral(c) => c.end,
        }
    }

    pub fn point_at(&self, s: f64) -> Result<Point> {
        match self {
            Element::Line(l) => l.point_at(s),
            Element::Curve(c) => c.point_at(s),
            Element::Spiral(c) => c.point_at(s),
        }
    }

    /// Point at `s` and the unit vector normal to the element on `side`.
    pub fn orthogonal(&self, s: f64, side: Side) -> Result<(Point, Point)> {
        match self {
            Element::Line(l) => l.orthogonal(s, side),
            Element::Curve(c) => c.orthogonal(s, side),
            Element::Spiral(c) => c.orthogonal(s, side),
        }
    }

    pub fn project(&self, p: Point) -> Option<f64> {
        self.project_within(p, 0.0)
    }

    /// As [`Self::project`], with `tol` metres of slack at the ends (a
    /// spiral already clamps).
    pub fn project_within(&self, p: Point, tol: f64) -> Option<f64> {
        match self {
            Element::Line(l) => l.project_within(p, tol),
            Element::Curve(c) => c.project_within(p, tol),
            Element::Spiral(c) => c.project(p),
        }
    }

    /// The element as a plan polyline, with chords no more than `sagitta`
    /// metres off a curve or spiral; a line is its two ends. The element's
    /// own ends are exact.
    pub fn stroke(&self, sagitta: f64) -> Vec<Point> {
        let mut points = match self {
            Element::Line(l) => vec![l.start, l.end],
            Element::Curve(c) => {
                let mut stations = c.stroke_stations(sagitta);
                stations.push(c.length);
                stations.into_iter().map(|s| c.point_at(s).expect("stroke station within the curve")).collect()
            }
            Element::Spiral(sp) => {
                let mut stations = sp.stroke_stations(sagitta);
                stations.push(sp.length);
                stations.into_iter().map(|s| sp.point_at(s).expect("stroke station within the spiral")).collect()
            }
        };
        *points.last_mut().expect("an element has at least its end") = self.end();
        points
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alignment {
    pub name: Option<String>,
    pub desc: Option<String>,
    /// Geometric length (not adjusted by station equations).
    pub length: f64,
    /// Displayed start station.
    pub sta_start: f64,
    pub start: Point,
    pub elements: Vec<Element>,
    /// Sorted by internal station.
    pub station_equations: Vec<StaEquation>,
    /// Design speeds as (internal station, km/h), sorted by station.
    pub design_speeds: Vec<(f64, f64)>,
    pub kind: AlignmentKind,
}

/// A station for messages, in the one station format: `0+220.05`
/// (workflow pass A7; it used to be the plain number, `220.05`).
pub(crate) fn fmt_station(s: f64) -> String {
    crate::format::format_station(s, 2)
}

/// A length for messages: at most 3 decimals, trailing zeros dropped
/// (220.05, not 220.04399560087978).
pub(crate) fn fmt_length(s: f64) -> String {
    let t = format!("{s:.3}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" { "0".into() } else { t.into() }
}

impl Alignment {
    pub fn new(d: &AlignmentData) -> Result<Self> {
        // A hand-edited project file can carry anything; non-finite values
        // here would make every station, point and report value NaN.
        if let Some(s) = d.sta_start {
            if !s.is_finite() {
                return err(format!("Start station {s} is not a finite number"));
            }
        }
        if let Some(l) = d.length {
            if !l.is_finite() {
                return err(format!("Alignment length {l} is not a finite number"));
            }
            if l < 0.0 {
                return err("Alignment length must be positive");
            }
        }
        for (i, s) in d.design_speeds.iter().enumerate() {
            if !(s.station.is_finite() && s.speed_kmh.is_finite()) {
                return err(format!("Design speed {} (station {}, {} km/h) needs finite numbers", i + 1, s.station, s.speed_kmh));
            }
        }
        let station_equations = stations::parse_equations(&d.sta_equations)?;
        let elements = d
            .coord_geom
            .iter()
            .enumerate()
            .map(|(i, e)| {
                Element::new(e).map_err(|x| {
                    crate::Error(format!("Error parsing geometry element {i} ({}): {x}", type_of(e)))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let Some(first) = elements.first() else {
            return err("Alignment has no elements");
        };
        let length = d.length.unwrap_or_else(|| elements.iter().map(Element::length).sum());
        if !length.is_finite() {
            return err(format!("Alignment length {length} is not a finite number"));
        }
        let mut a = Self {
            name: d.name.clone(),
            desc: d.desc.clone(),
            length,
            sta_start: d.sta_start.unwrap_or(0.0),
            start: d.start.unwrap_or(first.start()),
            elements,
            station_equations,
            design_speeds: Vec::new(),
            kind: d.kind(),
        };
        let mut speeds: Vec<(f64, f64)> = d.design_speeds.iter().map(|s| (a.station_to_internal(s.station), s.speed_kmh)).collect();
        speeds.sort_by(|x, y| x.0.total_cmp(&y.0));
        a.design_speeds = speeds;

        // Give each element a start station, or resync on the one it has.
        let mut internal = a.sta_start;
        for i in 0..a.elements.len() {
            let given = a.elements[i].sta_start();
            if given.is_nan() {
                *a.elements[i].sta_start_mut() = a.internal_to_station(internal);
            } else {
                internal = a.station_to_internal(given);
            }
            internal += a.elements[i].length();
        }
        // A stated length is often rounded (LandXML length="220.044" on a
        // 220.043996 line), which puts the end station past the last element
        // and makes the end unbuildable. Within half a millimetre (a
        // 3-decimal length's rounding) the geometry's end wins; a bigger
        // mismatch keeps the stated length, as Road does. Within locate's
        // nanometre slack it is kept as is, so a full-precision length
        // round-trips unchanged.
        if d.length.is_some() {
            let geometric = internal - a.internal_start();
            let diff = (a.length - geometric).abs();
            if diff > 1e-9 && diff <= 5e-4 {
                a.length = geometric;
            }
        }
        Ok(a)
    }

    pub fn end(&self) -> Point {
        self.elements.last().map(Element::end).unwrap_or(self.start)
    }

    /// The design speed (km/h) at an internal station: the last table entry
    /// at or before it; `None` before the first entry.
    pub fn speed_at(&self, internal: f64) -> Option<f64> {
        self.design_speeds.iter().rev().find(|(s, _)| *s <= internal + 1e-9).map(|&(_, v)| v)
    }

    /// The design speeds as distances from the start: (at, km/h), sorted.
    pub fn speeds_along(&self) -> Vec<(f64, f64)> {
        let s0 = self.internal_start();
        self.design_speeds.iter().map(|&(s, v)| (s - s0, v)).collect()
    }

    /// Displayed end station.
    pub fn sta_end(&self) -> f64 {
        self.internal_to_station(self.station_to_internal(self.sta_start) + self.length)
    }

    /// Displayed station where the geometry ends: the last element's end.
    /// It differs from `sta_end` when the stated length is rounded more
    /// than `new` absorbs (LandXML length="220.05" on a 220.044 line).
    pub fn geometry_sta_end(&self) -> f64 {
        match self.elements.last() {
            Some(e) => self.internal_to_station(self.station_to_internal(e.sta_start()) + e.length()),
            None => self.sta_end(),
        }
    }

    /// Displayed station a whole-alignment build ends on: the earlier of
    /// `sta_end` and `geometry_sta_end` (compared as internal stations), so
    /// a stated length rounded either way stays inside both.
    pub fn built_sta_end(&self) -> f64 {
        let (s, g) = (self.sta_end(), self.geometry_sta_end());
        if self.station_to_internal(g) < self.station_to_internal(s) { g } else { s }
    }

    /// Element at a displayed station, with the distance into it.
    fn locate(&self, internal: f64) -> Option<(&Element, f64)> {
        self.elements.iter().find_map(|e| {
            let s0 = self.station_to_internal(e.sta_start());
            // A nanometre of slack for stations that are the sum of rounded lengths.
            (s0 - 1e-9 <= internal && internal <= s0 + e.length() + 1e-9).then(|| (e, (internal - s0).clamp(0.0, e.length())))
        })
    }

    /// Point at an internal station.
    pub fn point_at_internal(&self, internal: f64) -> Result<Point> {
        match self.locate(internal) {
            Some((e, s)) => e.point_at(s),
            None => err(format!("Internal station {internal:.3} is off the alignment")),
        }
    }

    /// Internal station of the alignment's start.
    pub fn internal_start(&self) -> f64 {
        self.station_to_internal(self.sta_start)
    }

    /// Plan points along the alignment, `offset` to the right (negative:
    /// left), as (internal station, point): element ends exactly, curves and
    /// spirals in chords of at most `step`.
    pub fn chords(&self, offset: f64, step: f64) -> Result<Vec<(f64, Point)>> {
        let mut out: Vec<(f64, Point)> = Vec::new();
        for e in &self.elements {
            let s0 = self.station_to_internal(e.sta_start());
            let n = match e {
                Element::Line(_) => 1,
                _ => ((e.length() / step).ceil().max(1.0).min(MAX_STROKE_PIECES)) as usize,
            };
            for k in 0..=n {
                let s = e.length() * k as f64 / n as f64;
                let (p, normal) = e.orthogonal(s, Side::Right)?;
                let q = Point::new(p.n + normal.n * offset, p.e + normal.e * offset);
                if out.last().is_none_or(|l| (l.0 - (s0 + s)).abs() > 1e-9) {
                    out.push((s0 + s, q));
                }
            }
        }
        Ok(out)
    }

    pub fn element_at_station(&self, station: f64) -> Option<&Element> {
        let internal = self.station_to_internal(station);
        let s0 = self.station_to_internal(self.sta_start);
        if internal < s0 - 1e-9 || internal > s0 + self.length + 1e-9 {
            return None;
        }
        self.locate(internal).map(|(e, _)| e)
    }

    pub fn point_at_station(&self, station: f64) -> Result<Point> {
        let internal = self.station_to_internal(station);
        let s0 = self.station_to_internal(self.sta_start);
        if internal < s0 {
            return err(format!(
                "Station {station} (internal: {internal:.2}) before alignment start {} (internal: {s0:.2})",
                self.sta_start
            ));
        }
        if internal > s0 + self.length + 1e-9 {
            return err(format!(
                "Station {station} (internal: {internal:.2}) beyond alignment end (internal: {:.2})",
                s0 + self.length
            ));
        }
        match self.locate(internal) {
            Some((e, s)) => e.point_at(s),
            None => err(format!("No element found at station {}", fmt_station(station))),
        }
    }

    /// Point and unit normal on `side` at a displayed station.
    /// Point and direction of travel (azimuth in the (N, E) frame) at a
    /// displayed station.
    pub fn direction_at_station(&self, station: f64) -> Result<(Point, f64)> {
        let (p, left) = self.orthogonal_at_station(station, Side::Left)?;
        Ok((p, left.e.atan2(left.n) + std::f64::consts::FRAC_PI_2))
    }

    pub fn orthogonal_at_station(&self, station: f64, side: Side) -> Result<(Point, Point)> {
        match self.locate(self.station_to_internal(station)) {
            Some((e, s)) => e.orthogonal(s, side),
            None => err(format!("No element found at station {}", fmt_station(station))),
        }
    }

    /// Displayed station and signed offset of `p` (left negative, right
    /// positive), from the nearest element `p` projects onto. `None` when it
    /// projects onto none of them.
    pub fn station_offset(&self, p: Point) -> Option<(f64, f64)> {
        self.station_offset_within(p, 0.0)
    }

    /// As [`Self::station_offset`], but a point that projects onto no element
    /// (it lies in the wedge outside a kink between two elements, such as
    /// the end of a widening's taper) takes the nearest element end: its
    /// station and its distance, signed by the side of that element's end.
    /// The signed distance stays continuous across the wedge, which a search
    /// along a section line needs.
    pub fn station_offset_or_vertex(&self, p: Point) -> Option<(f64, f64)> {
        if let Some(r) = self.station_offset(p) {
            return Some(r);
        }
        let mut best: Option<(f64, f64, f64)> = None; // (distance, station, offset)
        for e in &self.elements {
            for along in [0.0, e.length()] {
                let Ok(foot) = e.point_at(along) else { continue };
                let (dn, de) = (p.n - foot.n, p.e - foot.e);
                let dist = dn.hypot(de);
                if best.is_some_and(|(d, _, _)| dist >= d) {
                    continue;
                }
                let Ok((_, left)) = e.orthogonal(along, Side::Left) else { continue };
                let offset = if dist < 1e-3 {
                    0.0
                } else if dn * left.n + de * left.e > 0.0 {
                    -dist
                } else {
                    dist
                };
                let station = self.internal_to_station(self.station_to_internal(e.sta_start()) + along);
                best = Some((dist, station, offset));
            }
        }
        best.map(|(_, s, o)| (s, o))
    }

    /// As [`Self::station_offset`], but a point whose foot lies up to `tol`
    /// metres past an element's end still projects onto it.
    pub fn station_offset_within(&self, p: Point, tol: f64) -> Option<(f64, f64)> {
        let mut best: Option<(f64, f64, f64)> = None; // (distance, station, offset)
        for e in &self.elements {
            let Some(along) = e.project_within(p, tol) else { continue };
            let Ok(foot) = e.point_at(along) else { continue };
            let (dn, de) = (p.n - foot.n, p.e - foot.e);
            let dist = dn.hypot(de);
            if best.is_some_and(|(d, _, _)| dist >= d) {
                continue;
            }
            let station = self.internal_to_station(self.station_to_internal(e.sta_start()) + along);
            let offset = if dist < 1e-3 {
                0.0
            } else {
                let Ok((_, left)) = e.orthogonal(along, Side::Left) else { continue };
                if dn * left.n + de * left.e > 0.0 {
                    -dist
                } else {
                    dist
                }
            };
            best = Some((dist, station, offset));
        }
        best.map(|(_, s, o)| (s, o))
    }
}

fn type_of(d: &ElementData) -> &'static str {
    match d {
        ElementData::Line(_) => "Line",
        ElementData::Curve(_) => "Curve",
        ElementData::Spiral(_) => "Spiral",
    }
}

#[cfg(test)]
mod tests {
    use super::data::{CurveData, LineData};
    use super::*;

    /// A quarter circle a million kilometres across asks for 1.7 million
    /// chords at 0.1 mm; it gets the capped number, not more.
    #[test]
    fn a_huge_curve_is_cut_into_a_capped_number_of_pieces() {
        let r = 1e9;
        let d = CurveData {
            name: None, desc: None, sta_start: None, rot: Rotation::Cw,
            start: Point::new(0.0, 0.0), center: Point::new(0.0, r), end: Point::new(r, r),
            pi: None, crv_type: None, length: None, delta: None, dir_start: None, dir_end: None,
            chord: None, tangent: None, mid_ord: None, external: None,
        };
        let curve = Curve::new(&d).or_else(|_| Curve::new(&CurveData { rot: Rotation::Ccw, ..d.clone() })).unwrap();
        let st = curve.stroke_stations(1e-4);
        assert!(st.len() as f64 <= MAX_STROKE_PIECES, "{} pieces", st.len());
        assert!(st.len() > 1000);
    }

    #[test]
    fn right_of_a_northbound_line_is_positive() {
        // Points are (northing, easting): this line runs due north.
        let line = LineData {
            name: None,
            desc: None,
            sta_start: None,
            start: Point::new(0.0, 0.0),
            end: Point::new(100.0, 0.0),
            length: None,
            dir: None,
        };
        let a = Alignment::new(&AlignmentData {
            coord_geom: vec![ElementData::Line(line)],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(a.station_offset(Point::new(40.0, 5.0)), Some((40.0, 5.0))); // east
        assert_eq!(a.station_offset(Point::new(40.0, -5.0)), Some((40.0, -5.0))); // west
        let (_, left) = a.orthogonal_at_station(40.0, Side::Left).unwrap();
        assert!((left.e + 1.0).abs() < 1e-12 && left.n.abs() < 1e-12, "left must point west: {left:?}");
    }

    /// edge.xml's Edge: LandXML length="220.044" is rounded; the line is
    /// 220.043996 long. The end station must still be on the alignment.
    #[test]
    fn rounded_stated_length_ends_on_the_geometry() {
        let line = LineData {
            name: None,
            desc: None,
            sta_start: None,
            start: Point::new(3.3, -10.0),
            end: Point::new(7.7, 210.0),
            length: None,
            dir: None,
        };
        let a = Alignment::new(&AlignmentData {
            length: Some(220.044),
            sta_start: Some(0.0),
            coord_geom: vec![ElementData::Line(line)],
            ..Default::default()
        })
        .unwrap();
        let geom = 220.0f64.hypot(4.4);
        assert!((a.sta_end() - geom).abs() < 1e-9, "end {} vs geometry {geom}", a.sta_end());
        let end = a.sta_end();
        assert!(a.orthogonal_at_station(end, Side::Left).is_ok());
        assert!(a.point_at_station(end).is_ok());
        assert!(a.element_at_station(end).is_some());
        // Truly past the end still errors.
        assert!(a.orthogonal_at_station(220.05, Side::Left).is_err());
        assert!(a.point_at_station(220.05).is_err());
    }

    /// A stated length far from the geometry is kept, as Road does.
    #[test]
    fn stated_length_far_off_is_kept() {
        let line = LineData { name: None, desc: None, sta_start: None, start: Point::new(0.0, 0.0), end: Point::new(0.0, 100.0), length: None, dir: None };
        let a = Alignment::new(&AlignmentData { length: Some(100.5), coord_geom: vec![ElementData::Line(line)], ..Default::default() }).unwrap();
        assert_eq!(a.length, 100.5);
    }
}
