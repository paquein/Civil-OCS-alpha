// SPDX-License-Identifier: LGPL-2.1-or-later
//! Stored form of an alignment: the dictionary layout Road's `Alignment`
//! takes (and the LandXML reader produces). This is what `align/<name>.json`
//! holds in a project. Optional values are filled in by `Alignment::new`.

use serde::{Deserialize, Serialize};

use crate::Point;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AlignmentData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(rename = "staStart", default, skip_serializing_if = "Option::is_none")]
    pub sta_start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Point>,
    #[serde(rename = "StaEquation", default, skip_serializing_if = "Vec::is_empty")]
    pub sta_equations: Vec<StaEquationData>,
    #[serde(rename = "CoordGeom", default)]
    pub coord_geom: Vec<ElementData>,
    /// Set on an offset alignment that follows its parent (rebuilt whenever
    /// the parent changes, like Civil 3D's dynamic offset alignments).
    #[serde(rename = "offsetOf", default, skip_serializing_if = "Option::is_none")]
    pub offset_of: Option<OffsetOf>,
    /// Civil 3D's design speed table: each speed applies from its station
    /// to the next entry's (the last to the end). No speed before the first.
    #[serde(rename = "designSpeeds", default, skip_serializing_if = "Vec::is_empty")]
    pub design_speeds: Vec<DesignSpeed>,
    /// Civil 3D's alignment type. Unset: see [`AlignmentData::kind`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AlignmentKind>,
}

impl AlignmentData {
    /// The alignment's type: as set, else Offset for an alignment that
    /// follows a parent and Centerline for any other.
    pub fn kind(&self) -> AlignmentKind {
        self.kind.unwrap_or(if self.offset_of.is_some() { AlignmentKind::Offset } else { AlignmentKind::Centerline })
    }
}

/// Civil 3D's alignment types.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlignmentKind {
    #[default]
    Centerline,
    Offset,
    CurbReturn,
    Rail,
    Miscellaneous,
}

impl AlignmentKind {
    pub const ALL: [AlignmentKind; 5] = [Self::Centerline, Self::Offset, Self::CurbReturn, Self::Rail, Self::Miscellaneous];

    /// The name Civil 3D shows.
    pub fn label(self) -> &'static str {
        match self {
            Self::Centerline => "Centerline",
            Self::Offset => "Offset",
            Self::CurbReturn => "Curb Return",
            Self::Rail => "Rail",
            Self::Miscellaneous => "Miscellaneous",
        }
    }

    /// From a label or the variant name, any case, spaces or `_` ignored
    /// ("curb_return", "CurbReturn", "Curb Return"); "Misc" too.
    pub fn parse(s: &str) -> Option<Self> {
        let key: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        Self::ALL.into_iter().find(|k| k.label().replace(' ', "").eq_ignore_ascii_case(&key) || (key == "misc" && *k == Self::Miscellaneous))
    }
}

/// One row of the design speed table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesignSpeed {
    /// Displayed station.
    pub station: f64,
    #[serde(rename = "speed")]
    pub speed_kmh: f64,
}

/// The alignment an offset alignment follows, and its distance from it
/// (right positive). Like Civil 3D's offset alignments, it may cover only
/// a station range of the parent and have widenings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OffsetOf {
    pub parent: String,
    pub offset: f64,
    /// Parent's displayed stations the offset runs between; none: the
    /// parent's start or end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widenings: Vec<Widening>,
}

/// A widening (Civil 3D's Add Widening): between `start` and `end` (the
/// parent's displayed stations of the full-width part) the offset is
/// `offset` (total, same sign as `OffsetOf::offset`); it changes over the
/// `entry` transition before and the `exit` transition after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Widening {
    pub start: f64,
    pub end: f64,
    pub offset: f64,
    pub entry: Transition,
    pub exit: Transition,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    /// Along the parent, metres.
    pub length: f64,
    pub kind: TransitionKind,
}

/// How the offset changes over a transition. Civil 3D offers a linear
/// taper or curve-tangent-curve; ours are a linear taper and a smooth
/// S-curve (the cubic y = 3t² − 2t³, tangent to both offsets).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitionKind {
    #[default]
    Linear,
    SCurve,
}

impl TransitionKind {
    /// Share of the offset change at `t` (0..1) through the transition.
    pub fn blend(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::SCurve => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaEquationData {
    #[serde(rename = "staBack")]
    pub sta_back: f64,
    #[serde(rename = "staAhead")]
    pub sta_ahead: f64,
    #[serde(rename = "staInternal", default, skip_serializing_if = "Option::is_none")]
    pub sta_internal: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
}

/// Curve rotation as LandXML writes it. Road treats anything but `ccw` as `cw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Rotation {
    Cw,
    Ccw,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "Type")]
pub enum ElementData {
    Line(LineData),
    Curve(CurveData),
    Spiral(SpiralData),
}

impl ElementData {
    /// The element's start point.
    pub fn start(&self) -> Point {
        match self {
            Self::Line(l) => l.start,
            Self::Curve(c) => c.start,
            Self::Spiral(s) => s.start,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(rename = "staStart", default, skip_serializing_if = "Option::is_none")]
    pub sta_start: Option<f64>,
    #[serde(rename = "Start")]
    pub start: Point,
    #[serde(rename = "End")]
    pub end: Point,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    /// Informational only: `Line::new` derives the direction from Start→End,
    /// because files disagree on this attribute's convention (bug #972).
    /// Kept so project files written earlier still read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CurveData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(rename = "staStart", default, skip_serializing_if = "Option::is_none")]
    pub sta_start: Option<f64>,
    pub rot: Rotation,
    #[serde(rename = "Start")]
    pub start: Point,
    #[serde(rename = "Center")]
    pub center: Point,
    #[serde(rename = "End")]
    pub end: Point,
    #[serde(rename = "PI", default, skip_serializing_if = "Option::is_none")]
    pub pi: Option<Point>,
    #[serde(rename = "crvType", default, skip_serializing_if = "Option::is_none")]
    pub crv_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<f64>,
    /// Informational only: `Curve::new` derives both tangents from Start,
    /// Center and `rot` (see `LineData::dir`).
    #[serde(rename = "dirStart", default, skip_serializing_if = "Option::is_none")]
    pub dir_start: Option<f64>,
    #[serde(rename = "dirEnd", default, skip_serializing_if = "Option::is_none")]
    pub dir_end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chord: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tangent: Option<f64>,
    #[serde(rename = "midOrd", default, skip_serializing_if = "Option::is_none")]
    pub mid_ord: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external: Option<f64>,
}

/// A clothoid as LandXML 1.2 describes it. An infinite radius (the straight
/// end) is `"INF"` in JSON, as in LandXML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpiralData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desc: Option<String>,
    #[serde(rename = "staStart", default, skip_serializing_if = "Option::is_none")]
    pub sta_start: Option<f64>,
    #[serde(rename = "spiType", default, skip_serializing_if = "Option::is_none")]
    pub spi_type: Option<String>,
    pub rot: Rotation,
    #[serde(rename = "Start")]
    pub start: Point,
    #[serde(rename = "PI")]
    pub pi: Point,
    #[serde(rename = "End")]
    pub end: Point,
    pub length: f64,
    #[serde(rename = "radiusStart", with = "radius")]
    pub radius_start: f64,
    #[serde(rename = "radiusEnd", with = "radius")]
    pub radius_end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theta: Option<f64>,
    #[serde(rename = "totalX", default, skip_serializing_if = "Option::is_none")]
    pub total_x: Option<f64>,
    #[serde(rename = "totalY", default, skip_serializing_if = "Option::is_none")]
    pub total_y: Option<f64>,
    #[serde(rename = "tanLong", default, skip_serializing_if = "Option::is_none")]
    pub tan_long: Option<f64>,
    #[serde(rename = "tanShort", default, skip_serializing_if = "Option::is_none")]
    pub tan_short: Option<f64>,
    /// Informational only: `Spiral::new` derives the entry tangent from
    /// Start→PI and the exit one from the turn (see `LineData::dir`).
    #[serde(rename = "dirStart", default, skip_serializing_if = "Option::is_none")]
    pub dir_start: Option<f64>,
    #[serde(rename = "dirEnd", default, skip_serializing_if = "Option::is_none")]
    pub dir_end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constant: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chord: Option<f64>,
}

/// A radius as a number, or `"INF"` for infinity (JSON has no infinity).
mod radius {
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(r: &f64, s: S) -> Result<S::Ok, S::Error> {
        if r.is_infinite() { s.serialize_str("INF") } else { s.serialize_f64(*r) }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum R {
            Num(f64),
            Text(String),
        }
        match R::deserialize(d)? {
            R::Num(v) => Ok(v),
            R::Text(t) if t.trim().eq_ignore_ascii_case("inf") => Ok(f64::INFINITY),
            R::Text(t) => t.trim().parse().map_err(|_| D::Error::custom(format!("bad radius '{t}'"))),
        }
    }
}
