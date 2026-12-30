// SPDX-License-Identifier: LGPL-2.1-or-later
//! Assemblies and corridors. Ported from Road `freecad/road/objects/`
//! `structure.py`, `component*.py` and `road.py` (© Hakan Seven).
//!
//! An assembly is Road's Structure: components on the left or right, each a
//! list of points placed from a start point (the assembly origin when none)
//! by one of Road's eight rules, and lines between points. A corridor is
//! Road's Road object: the assembly placed at each station of an alignment,
//! at the elevation of a profile, square to the alignment.
//!
//! Section coordinates: x is the offset (right positive), y the elevation
//! above the profile grade. A left component mirrors its x values.
//!
//! Differences from Road:
//! - "Delta X on Terrain" and "Slope to Terrain" are implemented (Road
//!   leaves them empty and fails). They follow Civil 3D's subassemblies:
//!   the first takes the surface elevation at the offset; the second is a
//!   daylight, going up at the cut slope where the ground is above the start
//!   point and down at the fill slope where it is below, until it meets the
//!   ground. Without a surface, or when the ground is never met, the point is
//!   left out with its lines (Civil 3D omits a failed daylight).
//! - "Delta X and Angle" at 90° or 270° and "Delta Y and Angle" at 0° or
//!   180° can't be solved; Road places the point on its start point, here
//!   it is an error.
//! - Superelevation (not in Road): a "Delta X and Slope" point marked
//!   `superelevation` takes its side's cross slope from the corridor's
//!   superelevation, as a Civil 3D lane that uses superelevation does.
//! - Road lofts the lines into a solid; here the corridor is a set of
//!   sections and feature lines (Civil 3D's corridor feature lines, one per
//!   point name).
//! - Link codes name corridor surfaces (Q5): one surface per code (`TOP`,
//!   `DATUM`, the user's own), each from the feature lines of the points on
//!   its links; a link with no code is in no surface.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::alignment::{fmt_station, Alignment, Increments, Side as AlignSide};
use crate::profile::Profile;
use crate::corridor_slots::{SlotMap, SlotTargets};
use crate::subassembly::{Mark, SlotUse, TargetKind};
use crate::superelevation::{cross_slopes, CurveSuper, SuperelevationSettings};
use crate::{err, Point, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Left,
    Right,
}

/// How a point is placed from its start point (Road's `Type`). Angles in
/// degrees from the outward horizontal, slopes in percent (rise / run).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Rule {
    DeltaXY { dx: f64, dy: f64 },
    DeltaXAngle { dx: f64, angle: f64 },
    DeltaYAngle { dy: f64, angle: f64 },
    DeltaXSlope { dx: f64, slope: f64 },
    DeltaYSlope { dy: f64, slope: f64 },
    DeltaXOnSurface { dx: f64 },
    SlopeToSurface { cut: f64, fill: f64 },
    DistanceAngle { distance: f64, angle: f64 },
    /// A daylight with a ditch in cut and a search limit (not in Road, which
    /// has no daylight formula: Civil 3D's BasicSideSlopeCutDitch and
    /// DaylightBasic). Slopes are ratios, run per unit of rise (`2.0` is
    /// 2:1). At the start point (the hinge) the ground decides: below it is
    /// fill, and the point is where a line falling at `fill`:1 meets the
    /// ground; at or above it is cut. In cut with `ditch_depth` above 0, a
    /// foreslope falls at `foreslope`:1 to `ditch_depth` below the hinge,
    /// the ditch bottom runs `ditch_width` outwards, and from its outer end
    /// a backslope rises at `cut`:1 to the ground; without a ditch the
    /// backslope rises from the hinge. The ditch's corners are placed as
    /// points of their own, `<name>_DitchIn` and `<name>_DitchOut` (one point
    /// for a V ditch of width 0), and the link from the start to this point
    /// runs through them. The search runs `max_width` metres outwards from
    /// where the slope starts (the hinge in fill, the ditch's outer corner
    /// in cut); a slope that never meets the ground stops there, on its
    /// slope (Civil 3D's maximum width). Without ground at the hinge, or
    /// where the ground runs out before the slope meets it, the point is
    /// left out, as a `SlopeToSurface` is.
    SideSlope { cut: f64, fill: f64, max_width: f64, ditch_width: f64, ditch_depth: f64, foreslope: f64 },
    /// Where two lines meet (Civil 3D's IntersectionPoint): each line runs
    /// through an earlier point at a slope or an angle, or through two
    /// earlier points (a link's line). The lines are endless. The point's
    /// own start is not used. Lines that are parallel, or meet more than
    /// 1 km away, leave the point out, with the reason in
    /// [`Placed::missed`].
    Intersection { a: CrossLine, b: CrossLine },
}

/// One line of a [`Rule::Intersection`], with its points by placed name.
/// Slopes are percent outwards, angles degrees from the outward
/// horizontal (as the other rules read them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "by")]
pub enum CrossLine {
    Slope { point: String, slope: f64 },
    Angle { point: String, angle: f64 },
    Points { from: String, to: String },
}

impl CrossLine {
    /// The points the line reads.
    pub fn points(&self) -> Vec<&str> {
        match self {
            Self::Slope { point, .. } | Self::Angle { point, .. } => vec![point.as_str()],
            Self::Points { from, to } => vec![from.as_str(), to.as_str()],
        }
    }

    /// The line with each point renamed by `f`.
    pub fn renamed(&self, f: impl Fn(&str) -> String) -> Self {
        match self {
            Self::Slope { point, slope } => Self::Slope { point: f(point), slope: *slope },
            Self::Angle { point, angle } => Self::Angle { point: f(point), angle: *angle },
            Self::Points { from, to } => Self::Points { from: f(from), to: f(to) },
        }
    }

    fn number_mut(&mut self) -> Option<&mut f64> {
        match self {
            Self::Slope { slope, .. } => Some(slope),
            Self::Angle { angle, .. } => Some(angle),
            Self::Points { .. } => None,
        }
    }

    /// A point on the line and its direction, in section coordinates
    /// (`side` is -1 on the left); `None` when a point is not placed.
    fn ray(&self, side: f64, at: &HashMap<&str, (f64, f64)>) -> Option<((f64, f64), (f64, f64))> {
        Some(match self {
            Self::Slope { point, slope } => (*at.get(point.as_str())?, (side, slope / 100.0)),
            Self::Angle { point, angle } => (*at.get(point.as_str())?, (side * angle.to_radians().cos(), angle.to_radians().sin())),
            Self::Points { from, to } => {
                let p = *at.get(from.as_str())?;
                let q = *at.get(to.as_str())?;
                (p, (q.0 - p.0, q.1 - p.1))
            }
        })
    }

    fn describe(&self) -> String {
        match self {
            Self::Slope { point, slope } => format!("the line through {point} at {slope}%"),
            Self::Angle { point, angle } => format!("the line through {point} at {angle}°"),
            Self::Points { from, to } => format!("the line through {from} and {to}"),
        }
    }
}

/// Where two lines meet, in section coordinates: `Ok(None)` when a point
/// they read is not placed, `Err(reason)` when they do not meet (parallel,
/// a line with no direction, or more than 1 km away).
pub(crate) fn intersection_at(a: &CrossLine, b: &CrossLine, side: f64, at: &HashMap<&str, (f64, f64)>) -> std::result::Result<Option<(f64, f64)>, String> {
    let (Some((p, d)), Some((q, e))) = (a.ray(side, at), b.ray(side, at)) else { return Ok(None) };
    for (line, dir) in [(a, d), (b, e)] {
        if dir.0.hypot(dir.1) <= 1e-12 {
            return Err(format!("{} has no direction (its points are at one place)", line.describe()));
        }
    }
    let cross = d.0 * e.1 - d.1 * e.0;
    if cross.abs() <= 1e-12 * d.0.hypot(d.1) * e.0.hypot(e.1) {
        return Err(format!("{} and {} are parallel", a.describe(), b.describe()));
    }
    let t = ((q.0 - p.0) * e.1 - (q.1 - p.1) * e.0) / cross;
    let xy = (p.0 + t * d.0, p.1 + t * d.1);
    if !(xy.0.is_finite() && xy.1.is_finite()) || xy.0.hypot(xy.1) > 1000.0 {
        return Err(format!("{} and {} meet more than 1 km away", a.describe(), b.describe()));
    }
    Ok(Some(xy))
}

/// The suffixes of the ditch points a [`Rule::SideSlope`] adds in cut: the
/// foreslope's foot (the ditch's inner bottom corner) and the ditch's outer
/// bottom corner, after the daylight point's own name.
pub const DITCH_IN: &str = "_DitchIn";
pub const DITCH_OUT: &str = "_DitchOut";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentPoint {
    /// Unique in the assembly; feature lines are named after it.
    pub name: String,
    /// Start point name; the assembly origin when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub rule: Rule,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    /// Under the finished top (a pavement bottom, say): left out of the
    /// corridor top, its surface and its top in sections (Civil 3D's points
    /// without a Top link).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub below: bool,
    /// A lane that uses superelevation (Civil 3D): where the section has
    /// superelevation, a "Delta X and Slope" rule takes its side's cross
    /// slope instead of its own. Other rules ignore it. The slope stays the
    /// outward slope of the segment, so a `reverse` point (placed inwards
    /// from its start) lies on the same superelevated plane. Width and
    /// elevation targets still apply on top; an elevation target wins.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superelevation: bool,
    /// A shoulder (Civil 3D's shoulder superelevation behaviour): where the
    /// section has superelevation, a "Delta X and Slope" rule rolls over.
    /// On the high side its slope stays unless it differs from the lane's
    /// by more than the maximum rollover (then lane − rollover); on the low
    /// side it takes the lane slope when that is steeper.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shoulder: bool,
    /// Cut or fill only (see [`Mark`]): left out of a section on the other
    /// side of the ground. Points built from it are left out too.
    #[serde(default, skip_serializing_if = "Mark::is_always")]
    pub mark: Mark,
    /// Placed only where this condition holds (a subassembly's `logic`
    /// block). A condition that fails, or cannot be worked out here (a point
    /// it names is not placed, no ground), leaves the point out, and so the
    /// points started from it, their links and their shapes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<Condition>,
    /// Rule values that are expressions over other points (`P4.Y - 0.13`),
    /// worked out at each section once those points are placed; `rule`
    /// holds a stand-in number for each. A value that reads a point this
    /// section has not placed leaves the point out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<ValueExpr>,
    /// Construction geometry (a subassembly's auxiliary point): placed, so
    /// later points can start from it and read it, but left out of the
    /// placed section: no feature line, no section point, no link or shape.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auxiliary: bool,
}

/// One rule value read from other points at each section.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValueExpr {
    /// Which number of the rule it is, in the rule's own field order.
    pub field: usize,
    /// What the expression's result is multiplied by to give that number
    /// (-1 for a depth, which the rule holds as a ΔY).
    pub scale: f64,
    /// The text with the parameters and points it names. `points` also
    /// binds [`ORIGIN`] to the point the piece is attached at: a point is
    /// read relative to it.
    pub expr: Condition,
}

/// What a rule value may read from a point: `X` (or `OFFSET`), metres
/// outwards from the piece's origin, and `Y` (or `ELEVATION`), metres above
/// it.
pub(crate) const VALUE_ATTRIBUTES: [&str; 4] = ["X", "Y", "OFFSET", "ELEVATION"];

impl ValueExpr {
    /// The value at this section: `Ok(None)` when a point it reads is not
    /// placed here, an error (naming `point`) when the arithmetic fails (a
    /// division by zero, a result that is not finite).
    pub(crate) fn value(&self, point: &str, side: f64, at: &HashMap<&str, (f64, f64)>) -> Result<Option<f64>> {
        let missing = std::cell::Cell::new(false);
        let placed = |local: &str| -> Option<(f64, f64)> {
            let found = self
                .expr
                .points
                .iter()
                .find(|(name, _)| name == local)
                .or_else(|| self.expr.points.iter().find(|(name, _)| name.eq_ignore_ascii_case(local)))
                .and_then(|(_, placed)| at.get(placed.as_str()).copied());
            if found.is_none() {
                missing.set(true);
            }
            found
        };
        let lookup = |name: &str, _depth: usize| -> Option<f64> {
            if let Some((base, attr)) = name.rsplit_once('.') {
                let (x, y) = placed(base)?;
                let (x0, y0) = placed(ORIGIN)?;
                return match attr.to_ascii_uppercase().as_str() {
                    "X" | "OFFSET" => Some((x - x0) * side),
                    "Y" | "ELEVATION" => Some(y - y0),
                    _ => None,
                };
            }
            self.expr.params.iter().find(|(n, _)| n == name).or_else(|| self.expr.params.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))).map(|(_, v)| *v)
        };
        match crate::pkt::expr::evaluate_condition(&self.expr.text, &lookup) {
            Ok(v) => Ok(Some(v * self.scale)),
            Err(_) if missing.get() => Ok(None),
            Err(e) => err(format!("Point '{point}': {}", e.0.replace("the condition", "the value"))),
        }
    }
}

impl Rule {
    /// The rule with the points it reads (an Intersection's lines) renamed
    /// by `f`; any other rule as it is.
    pub fn renamed(&self, f: impl Fn(&str) -> String) -> Self {
        match self {
            Self::Intersection { a, b } => Self::Intersection { a: a.renamed(&f), b: b.renamed(&f) },
            other => other.clone(),
        }
    }

    /// Put `value` in the rule's `field`-th number, in the order the kind
    /// declares them.
    pub(crate) fn set_field(&mut self, field: usize, value: f64) {
        let slots: Vec<&mut f64> = match self {
            Self::DeltaXY { dx, dy } => vec![dx, dy],
            Self::DeltaXAngle { dx, angle } => vec![dx, angle],
            Self::DeltaYAngle { dy, angle } => vec![dy, angle],
            Self::DeltaXSlope { dx, slope } => vec![dx, slope],
            Self::DeltaYSlope { dy, slope } => vec![dy, slope],
            Self::DeltaXOnSurface { dx } => vec![dx],
            Self::SlopeToSurface { cut, fill } => vec![cut, fill],
            Self::DistanceAngle { distance, angle } => vec![distance, angle],
            Self::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => {
                vec![cut, fill, max_width, ditch_width, ditch_depth, foreslope]
            }
            Self::Intersection { a, b } => [a.number_mut(), b.number_mut()].into_iter().flatten().collect(),
        };
        if let Some(slot) = slots.into_iter().nth(field) {
            *slot = value;
        }
    }
}

/// A placement condition, with everything it needs to be read at a section
/// except the section itself: its text, the parameter values it names, and
/// which assembly point each local name it uses stands for.
///
/// The text is read by the condition reader (`pkt::expr::evaluate_condition`):
/// `P1.Y` (elevation), `P1.OFFSET`, `P1.CUT` / `P1.FILL` (see
/// [`Condition::holds`]), `Slot.OFFSET` (a target's offset), `side` / `left` /
/// `right`, `Slot.FOUND` (1 where the slot's target is found, 0 where not),
/// `SE.LANE` / `SE.SHOULDER` (the side's superelevation slopes, %), and
/// parameters, in one comparison or several joined by `and`/`or`/`not`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    pub text: String,
    /// Parameter name and value, for the plain names in the text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<(String, f64)>,
    /// The file's point name and the assembly point it was named into.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<(String, String)>,
    /// A target slot's name and the assembly point that follows it: the
    /// slot's offset is the offset that point is asked to reach.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<(String, String)>,
    /// `Slot.FOUND` readings: the slot's name, the assembly point that
    /// follows it and the slot's kind (which target tells "found"). Absent
    /// from older files, which never read it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<(String, String, TargetKind)>,
}

/// The attributes a condition may read from a point.
pub(crate) const POINT_ATTRIBUTES: [&str; 4] = ["Y", "OFFSET", "CUT", "FILL"];

/// The base word of the superelevation readings (`SE.LANE`, `SE.SHOULDER`).
pub(crate) const SUPER_BASE: &str = "SE";
/// The superelevation readings' attributes.
pub(crate) const SUPER_ATTRIBUTES: [&str; 2] = ["LANE", "SHOULDER"];

/// Whether `base.attr` is a superelevation reading (`SE.LANE`,
/// `SE.SHOULDER`, any case). It is one whatever points or slots the file
/// names, since no point or slot reading has those attributes.
pub(crate) fn is_super_reading(base: &str, attr: &str) -> bool {
    base.eq_ignore_ascii_case(SUPER_BASE) && SUPER_ATTRIBUTES.iter().any(|a| a.eq_ignore_ascii_case(attr))
}

/// What a condition reads at one section, besides its own parameters
/// (see [`Condition::evaluate_at`]).
#[derive(Clone, Copy)]
pub struct ConditionInputs<'a> {
    /// The placed offset and elevation of an assembly point.
    pub point_at: &'a dyn Fn(&str) -> Option<(f64, f64)>,
    /// The ground's elevation for an assembly point at an offset.
    pub ground_at: &'a dyn Fn(&str, f64) -> Option<f64>,
    /// The offset an offset target gives the point that follows it.
    pub target_offset: &'a dyn Fn(&str) -> Option<f64>,
    /// Whether the slot of this kind that the assembly point follows found
    /// its target here.
    pub target_found: &'a dyn Fn(&str, TargetKind) -> bool,
    /// The side's superelevation (lane %, shoulder %), or `None` where the
    /// section has none: both read 0 then.
    pub superelevation: Option<(f64, f64)>,
}

impl Condition {
    /// Whether the condition holds for a point placed on `side` at this
    /// section. `at` holds the points placed so far. A condition that cannot
    /// be worked out (a point not placed, no ground where one is asked for, a
    /// formula that fails) does not hold.
    ///
    /// - `P.Y`: the placed elevation; `P.OFFSET`: the placed offset (negative
    ///   on the left).
    /// - `P.CUT`: the ground's elevation at the point's offset minus the
    ///   point's elevation, positive where the point is below the ground (in
    ///   cut); `P.FILL`: the opposite sign, positive above the ground (in
    ///   fill). Both are signed, so `CUT` is negative in fill and `FILL`
    ///   negative in cut, and neither exists without ground.
    /// - `Slot.OFFSET`: the offset the target slot gives the point that
    ///   follows it, unknown when no target is bound.
    /// - `Slot.FOUND`: 1 where the slot's target is found at this section,
    ///   0 where not: an offset or elevation slot whose line the section
    ///   line reaches, a surface slot bound to a surface that covers the
    ///   section line.
    /// - `SE.LANE`, `SE.SHOULDER`: the side's superelevation lane slope and
    ///   shoulder slope (%, negative down away from the centreline); both
    ///   0 where the section has no superelevation.
    fn holds(&self, side: Side, ctx: &PlaceCtx, at: &HashMap<&str, (f64, f64)>) -> bool {
        let point_at = |name: &str| at.get(name).copied();
        let ground_at = |name: &str, x: f64| ctx.grounds.get(name).copied().or(ctx.ground).and_then(|g| g(x));
        let target_offset = |name: &str| ctx.targets.get(name).copied();
        let target_found = |name: &str, kind: TargetKind| match kind {
            TargetKind::Offset => ctx.targets.contains_key(name),
            TargetKind::Elevation => ctx.elevations.contains_key(name),
            TargetKind::Surface => ctx.grounds.contains_key(name) && !ctx.bare.contains(name),
        };
        let inputs = ConditionInputs {
            point_at: &point_at,
            ground_at: &ground_at,
            target_offset: &target_offset,
            target_found: &target_found,
            superelevation: ctx.superelevation,
        };
        self.evaluate_at(side, &inputs).unwrap_or(false)
    }

    /// Work the condition out for a point placed on `side`, as
    /// [`Self::holds`] does in the corridor, from values the caller gives
    /// (the composer's live check): `point_at` the placed offset and
    /// elevation of an assembly point, `ground_at` the ground's elevation for
    /// that point at an offset, `target_offset` the offset a target gives the
    /// point following it. `Err` says why the condition cannot be worked out
    /// (a point not placed, no ground, no target, a formula that fails); the
    /// corridor reads that as "does not hold".
    ///
    /// Here an offset slot is found where `target_offset` gives an offset,
    /// any other slot is not found, and there is no superelevation; see
    /// [`Self::evaluate_at`] for the rest.
    pub fn evaluate(
        &self,
        side: Side,
        point_at: &dyn Fn(&str) -> Option<(f64, f64)>,
        ground_at: &dyn Fn(&str, f64) -> Option<f64>,
        target_offset: &dyn Fn(&str) -> Option<f64>,
    ) -> std::result::Result<bool, String> {
        let target_found = |name: &str, kind: TargetKind| kind == TargetKind::Offset && target_offset(name).is_some();
        self.evaluate_at(side, &ConditionInputs { point_at, ground_at, target_offset, target_found: &target_found, superelevation: None })
    }

    /// As [`Self::evaluate`], with every reading the corridor gives:
    /// whether each slot found its target and the side's superelevation.
    pub fn evaluate_at(&self, side: Side, inputs: &ConditionInputs) -> std::result::Result<bool, String> {
        let ConditionInputs { point_at, ground_at, target_offset, target_found, superelevation } = *inputs;
        let sign = match side {
            Side::Left => -1.0,
            Side::Right => 1.0,
        };
        // The first name that could not be read, for the reason.
        let missing: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        let miss = |why: String| -> Option<f64> {
            missing.borrow_mut().get_or_insert(why);
            None
        };
        let lookup = |name: &str, _depth: usize| -> Option<f64> {
            if let Some((base, attr)) = name.rsplit_once('.') {
                let attr = attr.to_ascii_uppercase();
                if is_super_reading(base, &attr) {
                    let (lane, shoulder) = superelevation.unwrap_or((0.0, 0.0));
                    return Some(if attr == "LANE" { lane } else { shoulder });
                }
                if attr == "FOUND" {
                    if let Some((_, point, kind)) = self.found.iter().find(|(slot, _, _)| slot == base) {
                        return Some(f64::from(u8::from(target_found(point, *kind))));
                    }
                }
                if let Some((_, placed)) = self.points.iter().find(|(local, _)| local == base) {
                    let Some((x, y)) = point_at(placed.as_str()) else {
                        return miss(format!("point '{base}' is not placed"));
                    };
                    return match attr.as_str() {
                        "Y" => Some(y),
                        "OFFSET" => Some(x),
                        "CUT" | "FILL" => {
                            let Some(z) = ground_at(placed.as_str(), x) else {
                                return miss(format!("there is no ground at point '{base}' to read '{name}'"));
                            };
                            Some(if attr == "CUT" { z - y } else { y - z })
                        }
                        _ => miss(format!("'{name}' is not a point reading")),
                    };
                }
                if attr == "OFFSET" {
                    if let Some((_, point)) = self.targets.iter().find(|(slot, _)| slot == base) {
                        return target_offset(point).or_else(|| miss(format!("target '{base}' is not found")));
                    }
                }
                return miss(format!("'{name}' cannot be read"));
            }
            match name {
                "side" => Some(sign),
                "left" => Some(-1.0),
                "right" => Some(1.0),
                _ => self.params.iter().find(|(n, _)| n == name).map(|(_, v)| *v).or_else(|| miss(format!("'{name}' is not a parameter"))),
            }
        };
        match crate::pkt::expr::evaluate_condition(&self.text, &lookup) {
            Ok(v) => Ok(v != 0.0),
            Err(e) => Err(missing.into_inner().unwrap_or(e.0)),
        }
    }
}

/// A section's superelevation: cross slopes (%, negative down away from
/// the centreline) and, for shoulder rollover, the normal crown (%) and
/// the maximum rollover (%). `rollover: None` leaves shoulders as designed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionSlopes {
    pub left: f64,
    pub right: f64,
    pub rollover: Option<(f64, f64)>,
}

/// A shoulder's slope (%) next to a lane at `lane` %, given its own slope,
/// the normal crown and the maximum rollover.
pub fn rollover_slope(lane: f64, shoulder: f64, normal_crown: f64, max_rollover: f64) -> f64 {
    if lane > -normal_crown + 1e-9 {
        // High side: lane rotated above normal crown.
        if lane - shoulder > max_rollover { lane - max_rollover } else { shoulder }
    } else if lane < -normal_crown - 1e-9 && lane < shoulder {
        // Low side: use the lane slope when it is steeper.
        lane
    } else {
        shoulder
    }
}

/// Road's ComponentShape: a closed area through points (Road closes a wire
/// of component lines into a face). `material` groups shapes in quantity
/// takeoffs (Civil 3D's shape code); the shape's name when absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    pub points: Vec<String>,
    /// Its colour and fill in plan and section views; `None` uses the
    /// material palette. Not written when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<ShapeLook>,
}

/// A shape's colour (ACI 1–255) and fill: solid, or a hatch pattern name
/// (`ANSI31`, `AR-CONC`, `GRAVEL`, `EARTH`, `DOTS`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeLook {
    pub color: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// Hatch patterns a shape fill may name, besides solid.
pub const SHAPE_PATTERNS: [&str; 5] = ["ANSI31", "AR-CONC", "GRAVEL", "EARTH", "DOTS"];

/// The colours offered for a shape (composer swatches, F3.4): ACI index,
/// its RGB in AutoCAD's colour table, and a name. A shape with no look
/// takes its material's colour instead.
pub const SHAPE_SWATCHES: [(i16, [u8; 3], &str); 15] = [
    (1, [255, 0, 0], "Red"),
    (30, [255, 127, 0], "Orange"),
    (40, [255, 191, 0], "Amber"),
    (2, [255, 255, 0], "Yellow"),
    (3, [0, 255, 0], "Green"),
    (4, [0, 255, 255], "Cyan"),
    (5, [0, 0, 255], "Blue"),
    (6, [255, 0, 255], "Magenta"),
    (9, [192, 192, 192], "Light grey"),
    (8, [128, 128, 128], "Grey"),
    (254, [190, 190, 190], "Pale grey"),
    (253, [130, 130, 130], "Mid grey"),
    (252, [105, 105, 105], "Dim grey"),
    (251, [80, 80, 80], "Dark grey"),
    (250, [51, 51, 51], "Charcoal"),
];

/// A swatch's RGB, `None` for an index not among [`SHAPE_SWATCHES`].
pub fn swatch_rgb(index: i16) -> Option<[u8; 3]> {
    SHAPE_SWATCHES.iter().find(|(i, ..)| *i == index).map(|(_, rgb, _)| *rgb)
}

/// Which placed piece a placed shape came from, parallel to
/// [`Placed::shapes`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlacedShape {
    /// The component (piece) it belongs to: tells the left lane from the right.
    pub piece: String,
    pub look: Option<ShapeLook>,
    /// Some point of it is on the finished top (not under it).
    pub top: bool,
}

impl Shape {
    pub fn material(&self) -> &str {
        self.material.as_deref().unwrap_or(&self.name)
    }
}

/// What an RME code sits on (SPEC F5): a shape, a link or a point of a
/// subassembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RmeKind {
    Shape,
    Link,
    Point,
}

impl RmeKind {
    pub fn word(self) -> &'static str {
        match self {
            RmeKind::Shape => "shape",
            RmeKind::Link => "link",
            RmeKind::Point => "point",
        }
    }
}

/// An element of a piece that carries RME codes (SPEC F5): the designer
/// typed `CON-19` on a shape, link or point in the composer. The corridor
/// measures it at every station ([`Placed::rme`]); nothing else reads it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RmeTag {
    pub kind: RmeKind,
    /// The element as the subassembly names it: the shape's name, the
    /// point's name, a link as `P1-P2`.
    pub name: String,
    /// Placed point names: a shape's outline, a link's two ends, the point.
    pub points: Vec<String>,
    /// The RME codes, trimmed, none blank, none twice.
    pub codes: Vec<String>,
    /// A link's cut/fill mark (the link is measured only where it is drawn).
    #[serde(default, skip_serializing_if = "Mark::is_always")]
    pub mark: Mark,
}

/// A coded element as one section placed it: what the RME quantities are
/// integrated from. Offsets are from the centreline, right positive.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedRme {
    /// The component (piece) it belongs to.
    pub piece: String,
    pub side: Side,
    pub kind: RmeKind,
    pub name: String,
    pub codes: Vec<String>,
    /// A shape's section area (m²); 0 for a link or point.
    pub area: f64,
    /// Its extent in plan: least and greatest offset (equal for a point).
    pub x0: f64,
    pub x1: f64,
    /// A link's length in the section, along its slope (m); a shape's is
    /// its plan width, a point's 0.
    pub slope_width: f64,
}

impl PlacedRme {
    /// An element measured from its placed points (a shape's outline, a
    /// link's chain, the point); the piece and codes are the caller's to
    /// fill in. `None` without points.
    pub fn measured(kind: RmeKind, pts: &[(f64, f64)]) -> Option<Self> {
        if pts.is_empty() {
            return None;
        }
        let x0 = pts.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let x1 = pts.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let (area, slope_width) = match kind {
            RmeKind::Shape => (polygon_area(pts), x1 - x0),
            RmeKind::Link => (0.0, pts.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum()),
            RmeKind::Point => (0.0, 0.0),
        };
        Some(Self { piece: String::new(), side: Side::Right, kind, name: String::new(), codes: Vec::new(), area, x0, x1, slope_width })
    }

    /// Plan width (m): a shape's or link's extent across the section.
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    /// The offset its plan lengths are measured along: its middle.
    pub fn offset(&self) -> f64 {
        (self.x0 + self.x1) / 2.0
    }

    /// A shape's mean thickness (m): area over plan width.
    pub fn thickness(&self) -> f64 {
        if self.width() > 1e-9 { self.area / self.width() } else { 0.0 }
    }

    /// The live rates the composer shows under a code, per metre of road:
    /// `0.325 m³/m · 6.50 m²/m · 0.050 m thick` (shape), `2.40 m²/m · 1 m/m`
    /// (link), `1 m/m` (point).
    pub fn rate_text(&self) -> String {
        match self.kind {
            RmeKind::Shape => format!("{:.3} m³/m · {:.2} m²/m · {:.3} m thick", self.area, self.width(), self.thickness()),
            RmeKind::Link => format!("{:.2} m²/m · 1 m/m", self.width()),
            RmeKind::Point => "1 m/m".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub name: String,
    pub side: Side,
    pub points: Vec<ComponentPoint>,
    /// Lines between point names ("Origin" is the assembly origin).
    #[serde(default)]
    pub links: Vec<[String; 2]>,
    /// The link code of each entry in `links`, in the same order: the
    /// composer's `TOP`, `DATUM` or the user's own; `None` is a link with
    /// no code, in no corridor surface. Files written before link codes
    /// have no list at all: every link counts as `TOP` there. An empty
    /// list is not written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_codes: Vec<Option<String>>,
    /// The cut/fill mark of each entry in `links`, in the same order; a
    /// missing entry counts as [`Mark::Always`]. Not written when empty.
    #[serde(default, skip_serializing_if = "all_always")]
    pub link_marks: Vec<Mark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<Shape>,
    /// More feature lines for a point with several codes: (the extra
    /// feature-line name, the point's name). The point is placed once;
    /// each name makes a feature line of its own along it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<(String, String)>,
    /// The codes after the first of each entry in `links` (the first is
    /// in `link_codes`), in the same order; a missing entry has none.
    #[serde(default, skip_serializing_if = "no_more_codes")]
    pub link_more_codes: Vec<Vec<String>>,
    /// The shapes, links and points that carry RME codes (SPEC F5). Not
    /// written when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rme: Vec<RmeTag>,
}

fn no_more_codes(codes: &[Vec<String>]) -> bool {
    codes.iter().all(Vec::is_empty)
}

fn all_always(marks: &[Mark]) -> bool {
    marks.iter().all(|m| *m == Mark::Always)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Assembly {
    pub name: String,
    pub components: Vec<Component>,
}

pub const ORIGIN: &str = "Origin";

/// The link code of the finished top surface (the composer's starter code).
pub const TOP_CODE: &str = "TOP";

/// The least spacing between corridor sections a command takes for `FREQ=`
/// and `CURVEFREQ=`, in metres (DEFAULT, leader 2026-12-02; hunt 2:
/// `CURVEFREQ=0.01` was taken and built 2215 sections on 283 m). Change the
/// number to move the bound. A corridor saved with a smaller one still
/// builds: only a new value is checked.
pub const MIN_FREQUENCY: f64 = 0.5;

/// The link code of the datum (subgrade) surface.
pub const DATUM_CODE: &str = "DATUM";

/// Where the ground is: elevation above grade at an offset, if known.
pub type Ground<'a> = &'a dyn Fn(f64) -> Option<f64>;

/// A placed assembly: points by name (x, y), and lines between them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Placed {
    pub points: Vec<(String, f64, f64)>,
    pub links: Vec<(usize, usize)>,
    /// Per link: its code; `None` is a link with no code.
    pub link_codes: Vec<Option<String>>,
    /// Per point: under the finished top.
    pub below: Vec<bool>,
    /// Per side, left then right: the cut or fill state its first daylight
    /// found, `Some(true)` = fill, `Some(false)` = cut, `None` = unknown
    /// (no ground, or no daylight to tell by). Unlike `below`, which is per
    /// point, this answers "is this side in cut?" for a whole side.
    pub sides: [Option<bool>; 2],
    /// Shapes whose points were all placed: (name, material, outline).
    pub shapes: Vec<(String, String, Vec<(f64, f64)>)>,
    /// Per entry of `shapes`, in the same order: its piece, look and
    /// whether it reaches the finished top.
    pub shape_info: Vec<PlacedShape>,
    /// Points a rule could not place, with the reason (two intersection
    /// lines that do not meet).
    pub missed: Vec<(String, String)>,
    /// More feature-line names for a placed point (its second and later
    /// codes): (extra name, the point's name).
    pub also: Vec<(String, String)>,
    /// Per link, the codes after its first (`link_codes`); may be shorter
    /// than `links` (missing entries have none).
    pub link_more_codes: Vec<Vec<String>>,
    /// The elements with RME codes this section placed (SPEC F5), with
    /// their area and extent here. An element left out of the section (a
    /// condition, a cut/fill mark, no ground) is not listed.
    pub rme: Vec<PlacedRme>,
}

impl Placed {
    pub fn get(&self, name: &str) -> Option<(f64, f64)> {
        self.points.iter().find(|p| p.0 == name).map(|p| (p.1, p.2))
    }

    /// A point's name with the names of its further codes, for a label:
    /// `EOP_R, SW_R`.
    pub fn label(&self, name: &str) -> String {
        let mut out = name.to_owned();
        for (also, _) in self.also.iter().filter(|a| a.1 == name) {
            out.push_str(", ");
            out.push_str(also);
        }
        out
    }

    /// Area of each material in this section (shoelace, summed by material).
    pub fn material_areas(&self) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = Vec::new();
        for (_, m, pts) in &self.shapes {
            let a = polygon_area(pts);
            match out.iter_mut().find(|x| &x.0 == m) {
                Some(x) => x.1 += a,
                None => out.push((m.clone(), a)),
            }
        }
        out
    }
}

/// Area of a closed polygon (either winding).
pub fn polygon_area(pts: &[(f64, f64)]) -> f64 {
    let n = pts.len();
    let Some(&o) = pts.first() else { return 0.0 };
    (0..n).map(|i| (pts[i].0 - o.0) * (pts[(i + 1) % n].1 - o.1) - (pts[(i + 1) % n].0 - o.0) * (pts[i].1 - o.1)).sum::<f64>().abs() / 2.0
}

/// Road's displacement for a rule, before mirroring and `reverse`; `None`
/// for the surface rules, which need the start point.
fn displacement(rule: &Rule) -> Result<Option<(f64, f64)>> {
    let tan = |a: f64| a.to_radians().tan();
    Ok(Some(match *rule {
        Rule::DeltaXY { dx, dy } => (dx, dy),
        Rule::DeltaXAngle { dx, angle } => {
            let a = angle.rem_euclid(360.0);
            if a == 90.0 || a == 270.0 {
                return err(format!("Delta X and Angle: no point at {angle}°"));
            }
            let dir = if 90.0 < a && a < 270.0 { -1.0 } else { 1.0 };
            (dir * dx, dir * dx * tan(a))
        }
        Rule::DeltaYAngle { dy, angle } => {
            let a = angle.rem_euclid(360.0);
            if a == 0.0 || a == 180.0 {
                return err(format!("Delta Y and Angle: no point at {angle}°"));
            }
            let dir = if 0.0 < a && a < 180.0 { 1.0 } else { -1.0 };
            (dir * dy / tan(a), dir * dy)
        }
        Rule::DeltaXSlope { dx, slope } => (dx, dx * slope / 100.0),
        Rule::DeltaYSlope { dy, slope } => {
            if slope == 0.0 {
                return err("Delta Y and Slope: the slope can't be 0");
            }
            (dy / (slope / 100.0), dy)
        }
        Rule::DistanceAngle { distance, angle } => (distance * angle.to_radians().cos(), distance * angle.to_radians().sin()),
        Rule::DeltaXOnSurface { .. } | Rule::SlopeToSurface { .. } | Rule::Intersection { .. } => return Ok(None),
        Rule::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => {
            if cut <= 0.0 || fill <= 0.0 {
                return err(format!("Side slope: the cut ({cut}:1) and fill ({fill}:1) slopes must be above 0"));
            }
            if max_width <= 0.0 {
                return err(format!("Side slope: the maximum width ({max_width} m) must be above 0"));
            }
            if ditch_width < 0.0 || ditch_depth < 0.0 {
                return err("Side slope: the ditch width and depth can't be negative");
            }
            if ditch_depth > 0.0 && foreslope <= 0.0 {
                return err(format!("Side slope: a ditch needs a foreslope above 0 ({foreslope}:1)"));
            }
            return Ok(None);
        }
    }))
}

/// Whether every number a rule reads is finite: a NaN or an infinity would
/// place a point that can't be drawn or triangulated, so [`Assembly::validate`]
/// refuses it with the point's name.
fn rule_is_finite(rule: &Rule) -> bool {
    match rule {
        Rule::DeltaXY { dx, dy } => dx.is_finite() && dy.is_finite(),
        Rule::DeltaXAngle { dx, angle } => dx.is_finite() && angle.is_finite(),
        Rule::DeltaYAngle { dy, angle } => dy.is_finite() && angle.is_finite(),
        Rule::DeltaXSlope { dx, slope } => dx.is_finite() && slope.is_finite(),
        Rule::DeltaYSlope { dy, slope } => dy.is_finite() && slope.is_finite(),
        Rule::DeltaXOnSurface { dx } => dx.is_finite(),
        Rule::SlopeToSurface { cut, fill } => cut.is_finite() && fill.is_finite(),
        Rule::DistanceAngle { distance, angle } => distance.is_finite() && angle.is_finite(),
        Rule::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => {
            [cut, fill, max_width, ditch_width, ditch_depth, foreslope].iter().all(|v| v.is_finite())
        }
        Rule::Intersection { a, b } => [a, b].into_iter().all(|l| match l {
            CrossLine::Slope { slope, .. } => slope.is_finite(),
            CrossLine::Angle { angle, .. } => angle.is_finite(),
            CrossLine::Points { .. } => true,
        }),
    }
}

/// A rule with its horizontal distance replaced by `dx` (rules without one
/// are kept as they are).
fn retarget(rule: &Rule, dx: f64) -> Rule {
    match *rule {
        Rule::DeltaXY { dy, .. } => Rule::DeltaXY { dx, dy },
        Rule::DeltaXAngle { angle, .. } => Rule::DeltaXAngle { dx, angle },
        Rule::DeltaXSlope { slope, .. } => Rule::DeltaXSlope { dx, slope },
        Rule::DeltaXOnSurface { .. } => Rule::DeltaXOnSurface { dx },
        ref r => r.clone(),
    }
}

/// A rule with its vertical distance replaced by `dy`.
fn elevate(rule: &Rule, dy: f64) -> Result<Rule> {
    Ok(match *rule {
        Rule::DeltaYSlope { slope, .. } => Rule::DeltaYSlope { dy, slope },
        Rule::DeltaYAngle { angle, .. } => Rule::DeltaYAngle { dy, angle },
        Rule::DeltaXOnSurface { dx } => Rule::DeltaXY { dx, dy },
        Rule::SlopeToSurface { .. } | Rule::SideSlope { .. } | Rule::Intersection { .. } => rule.clone(),
        ref r => Rule::DeltaXY { dx: displacement(r)?.map_or(0.0, |d| d.0), dy },
    })
}

/// How far past a target line's end the section line's foot may fall and
/// still count as meeting it (metres).
const TARGET_END_SLACK: f64 = 0.1;

/// Where the section line through `c` (unit vector `right` to the right)
/// crosses `target`: the offset along it, right positive. Secant search on
/// the target's signed offset; `None` if it doesn't converge within 1 km.
pub fn target_offset(c: Point, right: Point, target: &Alignment) -> Option<f64> {
    secant_offset(c, right, target).or_else(|| end_extension_offset(c, right, target))
}

fn secant_offset(c: Point, right: Point, target: &Alignment) -> Option<f64> {
    let g = |o: f64| target.station_offset_or_vertex(Point::new(c.n + right.n * o, c.e + right.e * o)).map(|(_, off)| off);
    let (mut o0, mut o1) = (0.0, 1.0);
    let (mut g0, mut g1) = (g(o0)?, g(o1)?);
    for _ in 0..50 {
        if (g1 - g0).abs() < 1e-15 {
            return None;
        }
        let o2 = o1 - g1 * (o1 - o0) / (g1 - g0);
        if !o2.is_finite() || o2.abs() > 1000.0 {
            return None;
        }
        (o0, g0) = (o1, g1);
        o1 = o2;
        g1 = g(o1)?;
        if g1.abs() < 1e-9 {
            return Some(o1);
        }
    }
    None
}

/// A range "from the start" on a line that starts there: the section line at
/// that station meets the target at, or a little past, its first or last
/// point (a line drawn a hair off parallel to the baseline is centimetres
/// off the perpendicular at its end). The secant search finds nothing there
/// because the target has no ground under the probes, so the target's first
/// or last element is extended past its end by up to [`TARGET_END_SLACK`]:
/// a line along its own direction, an arc along its circle, a spiral along
/// its end tangent.
fn end_extension_offset(c: Point, right: Point, target: &Alignment) -> Option<f64> {
    use crate::alignment::Element;
    for e in [target.elements.first()?, target.elements.last()?] {
        let l = match e {
            Element::Line(l) => l,
            Element::Curve(cv) => {
                if let Some(o) = arc_end_offset(c, right, cv) {
                    return Some(o);
                }
                continue;
            }
            Element::Spiral(sp) => {
                // The secant search finds nothing here either (the signed
                // offset to a spiral's clamped end jumps at its normal), so
                // use the tangent at each end; a centimetre-short miss
                // crosses it within a hair of the end.
                let ends = [(0.0, -TARGET_END_SLACK, 0.0), (sp.length, 0.0, TARGET_END_SLACK)];
                for (s_at, lo, hi) in ends {
                    let (Ok(p), dir) = (sp.point_at(s_at), sp.direction_at(s_at)) else { continue };
                    if let Some(o) = tangent_offset(c, right, p, dir, lo, hi) {
                        return Some(o);
                    }
                }
                continue;
            }
        };
        if let Some(o) = tangent_offset(c, right, l.start, l.direction, -TARGET_END_SLACK, l.length + TARGET_END_SLACK) {
            return Some(o);
        }
    }
    None
}

/// Where the section line through `c` crosses the straight line through
/// `from` along `dir`, when the crossing lies between `lo` and `hi` metres
/// along it (and within 1 km of `c`).
fn tangent_offset(c: Point, right: Point, from: Point, dir: f64, lo: f64, hi: f64) -> Option<f64> {
    let (s, cs) = dir.sin_cos();
    let slope = right.n * s - right.e * cs; // d(side distance)/d(offset)
    if slope.abs() < 1e-12 {
        return None;
    }
    let side0 = (c.n - from.n) * s - (c.e - from.e) * cs;
    let o = -side0 / slope;
    let along = (c.n + right.n * o - from.n) * cs + (c.e + right.e * o - from.e) * s;
    (o.abs() <= 1000.0 && (lo..=hi).contains(&along)).then_some(o)
}

/// The same for an arc that is the target's first or last element: the
/// section line meets its circle at, or up to [`TARGET_END_SLACK`] past, one
/// end of the arc. (A spiral needs nothing: it projects every point onto
/// itself, so it is met on the tangent at its end instead.)
fn arc_end_offset(c: Point, right: Point, arc: &crate::alignment::Curve) -> Option<f64> {
    // |c - centre + right * o|^2 = radius^2, with |right| = 1.
    let (dn, de) = (c.n - arc.center.n, c.e - arc.center.e);
    let b = dn * right.n + de * right.e;
    let disc = b * b - (dn * dn + de * de - arc.radius * arc.radius);
    if disc < 0.0 {
        return None;
    }
    let root = disc.sqrt();
    [-b - root, -b + root]
        .into_iter()
        .filter(|o| o.abs() <= 1000.0)
        .filter(|&o| arc.project_within(Point::new(c.n + right.n * o, c.e + right.e * o), TARGET_END_SLACK).is_some())
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
}

/// Whether something marked `mark` stays in a section whose side is in
/// `fill` (Some(true)), cut (Some(false)), or has no state (None: all stay).
fn keeps(mark: Mark, state: Option<bool>) -> bool {
    match (mark, state) {
        (Mark::Always, _) | (_, None) => true,
        (Mark::CutOnly, Some(fill)) => !fill,
        (Mark::FillOnly, Some(fill)) => fill,
    }
}

/// What `place_component` reads, the same for every point of a component.
struct PlaceCtx<'a, 'g> {
    ground: Option<Ground<'g>>,
    targets: &'a HashMap<String, f64>,
    elevations: &'a HashMap<String, f64>,
    /// Points that find the ground on their own surface (a surface slot).
    grounds: &'a HashMap<String, Ground<'g>>,
    /// The side's cross slope where the section has superelevation.
    cross: Option<f64>,
    roll: Option<(f64, f64)>,
    /// The side's superelevation as a condition reads it
    /// ([`Component::super_readings`]).
    superelevation: Option<(f64, f64)>,
    /// Points of `grounds` whose surface does not cover this section line:
    /// their surface slot's target is not found.
    bare: &'a HashSet<String>,
}

impl Component {
    /// The superelevation a condition of this component reads (`SE.LANE`,
    /// `SE.SHOULDER`: lane %, shoulder %), or `None` where the section has
    /// none. The lane is its side's cross slope; the shoulder is the
    /// component's first shoulder point's design slope (a "Delta X and
    /// Slope" point marked shoulder) rolled over as placement rolls it, or,
    /// with no such point, a shoulder that follows the lane.
    pub fn super_readings(&self, slopes: Option<SectionSlopes>) -> Option<(f64, f64)> {
        let s = slopes?;
        let lane = match self.side {
            Side::Left => s.left,
            Side::Right => s.right,
        };
        let design = self.points.iter().find(|p| p.shoulder).and_then(|p| match p.rule {
            Rule::DeltaXSlope { slope, .. } => Some(slope),
            _ => None,
        });
        let shoulder = match (design, s.rollover) {
            (Some(design), Some((nc, max))) => rollover_slope(lane, design, nc, max),
            (Some(design), None) => design,
            (None, _) => lane,
        };
        Some((lane, shoulder))
    }
}

/// Place one component's points into `at` and `out`. A point whose mark
/// `state` rules out is left out, and so is every point started from it
/// (its start is not in `at`). Returns the start point of the first
/// `SlopeToSurface` point placed from a known start, even when it finds
/// no ground (and that point's name): the point whose height above ground
/// tells cut from fill, on the ground it finds (`PlaceCtx::grounds`).
fn place_component<'p>(
    c: &'p Component,
    ctx: &PlaceCtx,
    state: Option<bool>,
    at: &mut HashMap<&'p str, (f64, f64)>,
    out: &mut Placed,
) -> Result<Option<(f64, f64, &'p str)>> {
    let side = match c.side {
        Side::Left => -1.0,
        Side::Right => 1.0,
    };
    let (ground, cross, roll) = (ctx.ground, ctx.cross, ctx.roll);
    let mut first_daylight = None;
    for p in &c.points {
        if !keeps(p.mark, state) {
            continue;
        }
        let from = p.from.as_deref().unwrap_or(ORIGIN);
        let Some(&(x0, y0)) = at.get(from) else { continue };
        if p.when.as_ref().is_some_and(|w| !w.holds(c.side, ctx, at)) {
            continue;
        }
        let rev = if p.reverse { -1.0 } else { 1.0 };
        // Values read from other points are worked out now they are placed.
        let mut own = None;
        if !p.values.is_empty() {
            let mut worked = p.rule.clone();
            let mut placed = true;
            for value in &p.values {
                match value.value(&p.name, side, at)? {
                    Some(v) => worked.set_field(value.field, v),
                    None => placed = false,
                }
            }
            if !placed {
                continue;
            }
            own = Some(worked);
        }
        let base = own.as_ref().unwrap_or(&p.rule);
        let mut rule = match (base, cross) {
            (&Rule::DeltaXSlope { dx, .. }, Some(slope)) if p.superelevation => Rule::DeltaXSlope { dx, slope },
            (&Rule::DeltaXSlope { dx, slope }, Some(lane)) if p.shoulder => match roll {
                Some((nc, max)) => Rule::DeltaXSlope { dx, slope: rollover_slope(lane, slope, nc, max) },
                None => base.clone(),
            },
            (r, _) => r.clone(),
        };
        if let Some(&t) = ctx.targets.get(&p.name) {
            rule = retarget(&rule, (t - x0) * side * rev);
        }
        if let Some(&z) = ctx.elevations.get(&p.name) {
            rule = elevate(&rule, (z - y0) * rev)?;
        }
        let xy = match (displacement(&rule)?, &rule) {
            (Some((dx, dy)), _) => Some((x0 + side * rev * dx, y0 + rev * dy)),
            (None, Rule::DeltaXOnSurface { dx }) => {
                let x = x0 + side * rev * dx;
                ctx.grounds.get(&p.name).copied().or(ground).and_then(|g| g(x)).map(|y| (x, y))
            }
            (None, Rule::SlopeToSurface { cut, fill }) => {
                first_daylight.get_or_insert((x0, y0, p.name.as_str()));
                ctx.grounds.get(&p.name).copied().or(ground).and_then(|g| {
                    let below = g(x0)? < y0;
                    let slope = if below { -fill.abs() } else { cut.abs() };
                    daylight(x0, y0, side * rev, slope, g)
                })
            }
            (None, &Rule::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope }) => {
                first_daylight.get_or_insert((x0, y0, p.name.as_str()));
                let shape = SideSlopeShape { cut, fill, max_width, ditch_width, ditch_depth, foreslope };
                ctx.grounds.get(&p.name).copied().or(ground).and_then(|g| side_slope(x0, y0, side * rev, &shape, g)).map(|hit| {
                    for (suffix, xy) in hit.ditch {
                        out.points.push((format!("{}{suffix}", p.name), xy.0, xy.1));
                        out.below.push(false);
                    }
                    hit.end
                })
            }
            (None, Rule::Intersection { a, b }) => match intersection_at(a, b, side, at) {
                Ok(None) => continue,
                Ok(found) => found,
                Err(reason) => {
                    out.missed.push((p.name.clone(), reason));
                    continue;
                }
            },
            _ => unreachable!(),
        };
        if let Some(xy) = xy {
            at.insert(&p.name, xy);
            out.points.push((p.name.clone(), xy.0, xy.1));
            out.below.push(p.below);
        }
    }
    Ok(first_daylight)
}

/// Where a line from (x0, y0) going outwards (`dir` ±1) at `slope` % meets
/// the ground, searched in 0.5 m steps over 1 km and refined by bisection.
fn daylight(x0: f64, y0: f64, dir: f64, slope: f64, ground: Ground) -> Option<(f64, f64)> {
    match daylight_within(x0, y0, dir, slope, ground, 1000.0) {
        Search::Hit(xy) => Some(xy),
        Search::Missed | Search::NoGround => None,
    }
}

/// What a daylight search found.
enum Search {
    Hit((f64, f64)),
    /// The line stayed on one side of the ground over the whole search.
    Missed,
    /// The ground ran out (off the surface) before the line met it.
    NoGround,
}

/// A [`Rule::SideSlope`]'s numbers.
struct SideSlopeShape {
    cut: f64,
    fill: f64,
    max_width: f64,
    ditch_width: f64,
    ditch_depth: f64,
    foreslope: f64,
}

/// What a side slope placed: the ditch corners in cut (suffix, point) and
/// the daylight point.
struct SideSlopeHit {
    ditch: Vec<(&'static str, (f64, f64))>,
    end: (f64, f64),
}

/// The ditch points a link from `a` to `b` runs through, in order from `a`:
/// those of a [`Rule::SideSlope`] point at one end whose start is the other.
fn ditch_between(c: &Component, a: &str, b: &str) -> Vec<String> {
    let starts = |p: &ComponentPoint, other: &str| p.from.as_deref().unwrap_or(ORIGIN) == other && matches!(p.rule, Rule::SideSlope { .. });
    let names = |n: &str| vec![format!("{n}{DITCH_IN}"), format!("{n}{DITCH_OUT}")];
    if c.points.iter().any(|p| p.name == b && starts(p, a)) {
        names(b)
    } else if c.points.iter().any(|p| p.name == a && starts(p, b)) {
        let mut v = names(a);
        v.reverse();
        v
    } else {
        Vec::new()
    }
}

/// Civil 3D's BasicSideSlopeCutDitch from the hinge (x0, y0) going outwards
/// (`dir` ±1); see [`Rule::SideSlope`]. `None` without ground at the hinge
/// or where the ground runs out first.
fn side_slope(x0: f64, y0: f64, dir: f64, s: &SideSlopeShape, ground: Ground) -> Option<SideSlopeHit> {
    let fill = ground(x0)? < y0;
    let mut ditch = Vec::new();
    let (start, slope) = if fill {
        ((x0, y0), -100.0 / s.fill)
    } else {
        let mut start = (x0, y0);
        if s.ditch_depth > 0.0 {
            let foot = (x0 + dir * s.ditch_depth * s.foreslope, y0 - s.ditch_depth);
            ditch.push((DITCH_IN, foot));
            start = foot;
            if s.ditch_width > 0.0 {
                start = (foot.0 + dir * s.ditch_width, foot.1);
                ditch.push((DITCH_OUT, start));
            }
        }
        (start, 100.0 / s.cut)
    };
    let end = match daylight_within(start.0, start.1, dir, slope, ground, s.max_width) {
        Search::Hit(xy) => xy,
        // Civil 3D's maximum width: the slope stops at the limit.
        Search::Missed => (start.0 + dir * s.max_width, start.1 + s.max_width * slope / 100.0),
        Search::NoGround => return None,
    };
    Some(SideSlopeHit { ditch, end })
}

/// [`daylight`] searched over `limit` metres (the last step ends on it).
fn daylight_within(x0: f64, y0: f64, dir: f64, slope: f64, ground: Ground, limit: f64) -> Search {
    let f = |d: f64| ground(x0 + dir * d).map(|g| y0 + d * slope / 100.0 - g);
    let Some(v0) = f(0.0) else { return Search::NoGround };
    let mut prev = (0.0, v0);
    let mut d = 0.5_f64.min(limit);
    loop {
        let Some(v) = f(d) else { return Search::NoGround };
        if v == 0.0 || v.signum() != prev.1.signum() {
            let (mut a, mut b, mut fa) = (prev.0, d, prev.1);
            for _ in 0..60 {
                let m = (a + b) / 2.0;
                let Some(fm) = f(m) else { return Search::NoGround };
                if fm.signum() == fa.signum() {
                    (a, fa) = (m, fm);
                } else {
                    b = m;
                }
            }
            let d = (a + b) / 2.0;
            return Search::Hit((x0 + dir * d, y0 + d * slope / 100.0));
        }
        prev = (d, v);
        if d >= limit {
            return Search::Missed;
        }
        d = (d + 0.5).min(limit);
    }
}

impl Assembly {
    /// Whether any point finds the ground (a daylight or an "on surface"
    /// point): without one, a corridor's daylight surface is not used.
    pub fn finds_ground(&self) -> bool {
        self.components.iter().flat_map(|c| &c.points).any(|p| matches!(p.rule, Rule::DeltaXOnSurface { .. } | Rule::SlopeToSurface { .. } | Rule::SideSlope { .. }))
    }

    /// Check names and references.
    pub fn validate(&self) -> Result<()> {
        let mut seen = vec![ORIGIN.to_owned()];
        for c in &self.components {
            for p in &c.points {
                if seen.iter().any(|s| s.eq_ignore_ascii_case(&p.name)) {
                    return err(format!("Point name '{}' is used twice", p.name));
                }
                if !rule_is_finite(&p.rule) {
                    return err(format!("Point '{}' has a value that is not a finite number", p.name));
                }
                if let Some(f) = &p.from {
                    if !seen.iter().any(|s| s == f) {
                        return err(format!("Point '{}' starts from '{f}', which is not defined before it", p.name));
                    }
                }
                displacement(&p.rule)?;
                if let Rule::Intersection { a, b } = &p.rule {
                    if let Some(n) = a.points().into_iter().chain(b.points()).find(|n| !seen.iter().any(|s| s == n)) {
                        return err(format!("Point '{}' meets a line through '{n}', which is not defined before it", p.name));
                    }
                }
                seen.push(p.name.clone());
            }
        }
        // A side slope's ditch points are named after it: no other point
        // may have those names.
        for p in self.components.iter().flat_map(|c| &c.points).filter(|p| matches!(p.rule, Rule::SideSlope { .. })) {
            for n in [format!("{}{DITCH_IN}", p.name), format!("{}{DITCH_OUT}", p.name)] {
                if seen.iter().any(|s| s.eq_ignore_ascii_case(&n)) {
                    return err(format!("Point '{n}' is a name side slope '{}' gives its ditch; rename one", p.name));
                }
            }
        }
        for c in &self.components {
            if !c.link_codes.is_empty() && c.link_codes.len() != c.links.len() {
                return err(format!(
                    "Component '{}' has {} links but {} link codes",
                    c.name,
                    c.links.len(),
                    c.link_codes.len()
                ));
            }
            for [a, b] in &c.links {
                for n in [a, b] {
                    if !seen.iter().any(|s| s == n) {
                        return err(format!("Component '{}' links to an unknown point '{n}'", c.name));
                    }
                }
            }
            for sh in &c.shapes {
                if sh.points.len() < 3 {
                    return err(format!("Shape '{}' needs at least three points", sh.name));
                }
                if let Some(n) = sh.points.iter().find(|n| !seen.iter().any(|s| s == *n)) {
                    return err(format!("Shape '{}' uses an unknown point '{n}'", sh.name));
                }
            }
        }
        Ok(())
    }

    /// Place every point; points the surface rules can't place are left out.
    pub fn place(&self, ground: Option<Ground>) -> Result<Placed> {
        self.place_targeted(ground, &HashMap::new(), &HashMap::new())
    }

    /// As `place`, with the offsets some points must reach (Civil 3D width
    /// targets): such a point keeps its rule but its horizontal distance
    /// becomes whatever reaches the target offset. `elevations` are the
    /// heights above grade some points must reach (Civil 3D elevation
    /// targets): a "Delta Y" rule keeps its slope or angle and its width
    /// follows; any other rule keeps its width and its slope follows. A
    /// daylight ignores an elevation target.
    pub fn place_targeted(&self, ground: Option<Ground>, targets: &HashMap<String, f64>, elevations: &HashMap<String, f64>) -> Result<Placed> {
        self.place_super(ground, targets, elevations, None)
    }

    /// As `place_targeted`, with the section's superelevation cross slopes
    /// (left %, right %; negative goes down away from the centreline) for
    /// the points marked `superelevation`. `None`: no superelevation here.
    pub fn place_super(
        &self,
        ground: Option<Ground>,
        targets: &HashMap<String, f64>,
        elevations: &HashMap<String, f64>,
        slopes: Option<(f64, f64)>,
    ) -> Result<Placed> {
        self.place_section(ground, targets, elevations, slopes.map(|(left, right)| SectionSlopes { left, right, rollover: None }))
    }

    /// As `place_super`, with shoulder rollover when `slopes.rollover` is set.
    pub fn place_section(
        &self,
        ground: Option<Ground>,
        targets: &HashMap<String, f64>,
        elevations: &HashMap<String, f64>,
        slopes: Option<SectionSlopes>,
    ) -> Result<Placed> {
        self.place_section_on(ground, &HashMap::new(), targets, elevations, slopes)
    }

    /// As `place_section`, where the points in `grounds` find the ground on
    /// their own surface instead of `ground` (surface slots). Cut or fill is
    /// still decided by `ground`.
    pub fn place_section_on(
        &self,
        ground: Option<Ground>,
        grounds: &HashMap<String, Ground>,
        targets: &HashMap<String, f64>,
        elevations: &HashMap<String, f64>,
        slopes: Option<SectionSlopes>,
    ) -> Result<Placed> {
        self.place_section_found(ground, grounds, &HashSet::new(), targets, elevations, slopes)
    }

    /// As `place_section_on`, where the points in `bare` have a surface slot
    /// whose surface misses this section line (`Slot.FOUND` reads 0).
    pub fn place_section_found(
        &self,
        ground: Option<Ground>,
        grounds: &HashMap<String, Ground>,
        bare: &HashSet<String>,
        targets: &HashMap<String, f64>,
        elevations: &HashMap<String, f64>,
        slopes: Option<SectionSlopes>,
    ) -> Result<Placed> {
        let mut at: HashMap<&str, (f64, f64)> = HashMap::from([(ORIGIN, (0.0, 0.0))]);
        let mut out = Placed { points: vec![(ORIGIN.into(), 0.0, 0.0)], below: vec![false], ..Default::default() };
        let ctx_for = |c: &Component| {
            let cross = slopes.map(|s| match c.side {
                Side::Left => s.left,
                Side::Right => s.right,
            });
            let superelevation = c.super_readings(slopes);
            PlaceCtx { ground, targets, elevations, grounds, cross, roll: slopes.and_then(|s| s.rollover), superelevation, bare }
        };
        // Per side: Some(true) = fill, Some(false) = cut, None = not known
        // (no ground, or no daylight to tell it by).
        // A side with cut/fill marks is decided by trial placements: the
        // marks change which points are placed, so both states are tried and
        // the one that agrees with the ground at its first daylight kept.
        // That first daylight may itself hang on marked points, so try cut,
        // then fill, and keep the first state that agrees with what it
        // produces; if neither does, cut.
        let mut side_state = [None, None];
        let mut marked_side = [false, false];
        for (si, side) in [Side::Left, Side::Right].into_iter().enumerate() {
            let comps: Vec<&Component> = self.components.iter().filter(|c| c.side == side).collect();
            let marked = comps.iter().any(|c| c.points.iter().any(|p| p.mark != Mark::Always) || c.link_marks.iter().any(|m| *m != Mark::Always));
            marked_side[si] = marked;
            if !marked || (ground.is_none() && grounds.is_empty()) {
                continue;
            }
            let mut seen = false;
            for fill in [false, true] {
                let (mut at2, mut out2) = (at.clone(), out.clone());
                let mut start = None;
                for c in &comps {
                    let first = place_component(c, &ctx_for(c), Some(fill), &mut at2, &mut out2)?;
                    start = start.or(first);
                }
                let Some((x0, y0, pt)) = start else { continue };
                // The ground the daylight finds, its own when a surface
                // slot gave it one, so the marks agree with its slope.
                let Some(g) = grounds.get(pt).copied().or(ground).and_then(|g| g(x0)) else { continue };
                seen = true;
                if (g < y0) == fill {
                    side_state[si] = Some(fill);
                    break;
                }
            }
            if side_state[si].is_none() && seen {
                side_state[si] = Some(false);
            }
        }
        // A side with no marks places the same points whatever its state,
        // so its state is read from this one placement rather than a trial:
        // ground above the daylight's start is cut, below it is fill.
        let side_of = |c: &Component| usize::from(c.side == Side::Right);
        let mut daylight_start: [Option<(f64, f64, &str)>; 2] = [None, None];
        for c in &self.components {
            let first = place_component(c, &ctx_for(c), side_state[side_of(c)], &mut at, &mut out)?;
            let si = side_of(c);
            if let Some(xy) = first.filter(|_| !marked_side[si]) {
                daylight_start[si].get_or_insert(xy);
            }
        }
        for (si, start) in daylight_start.iter().enumerate() {
            let Some((x0, y0, pt)) = *start else { continue };
            if let Some(z) = grounds.get(pt).copied().or(ground).and_then(|g| g(x0)) {
                side_state[si] = Some(z < y0);
            }
        }
        out.sides = side_state;
        // Auxiliary points were placed for the points that read them; they
        // are not part of the section (nor the ditch points of one).
        let auxiliary: Vec<&str> = self.components.iter().flat_map(|c| &c.points).filter(|p| p.auxiliary).map(|p| p.name.as_str()).collect();
        if !auxiliary.is_empty() {
            let is_aux = |n: &str| {
                auxiliary.iter().any(|a| n == *a || n.strip_prefix(*a).is_some_and(|rest| rest == DITCH_IN || rest == DITCH_OUT))
            };
            let keep: Vec<bool> = out.points.iter().map(|p| !is_aux(&p.0)).collect();
            let mut k = keep.iter();
            out.points.retain(|_| *k.next().unwrap_or(&true));
            let mut k = keep.iter();
            out.below.retain(|_| *k.next().unwrap_or(&true));
        }
        let index = |n: &str| out.points.iter().position(|p| p.0 == n);
        let mut links = Vec::new();
        let mut link_codes = Vec::new();
        let mut link_more_codes = Vec::new();
        for c in &self.components {
            for (k, [a, b]) in c.links.iter().enumerate() {
                if !keeps(c.link_marks.get(k).copied().unwrap_or_default(), side_state[side_of(c)]) {
                    continue;
                }
                if let (Some(i), Some(j)) = (index(a), index(b)) {
                    // A component with no list is an older file: every link is `TOP`.
                    let code = if c.link_codes.is_empty() { Some(TOP_CODE.to_owned()) } else { c.link_codes.get(k).cloned().flatten() };
                    // A side slope's link from its start runs through the
                    // ditch it dug, with the link's code.
                    let mut chain = vec![i];
                    chain.extend(ditch_between(c, a, b).into_iter().filter_map(|n| index(&n)));
                    chain.push(j);
                    let more = c.link_more_codes.get(k).cloned().unwrap_or_default();
                    for w in chain.windows(2) {
                        links.push((w[0], w[1]));
                        link_codes.push(code.clone());
                        link_more_codes.push(more.clone());
                    }
                }
            }
        }
        out.links = links;
        out.link_codes = link_codes;
        out.link_more_codes = link_more_codes;
        for c in &self.components {
            for (name, point) in &c.also {
                if index(point).is_some() {
                    out.also.push((name.clone(), point.clone()));
                }
            }
        }
        for c in &self.components {
            for sh in &c.shapes {
                if let Some(pts) = sh.points.iter().map(|n| at.get(n.as_str()).copied()).collect::<Option<Vec<_>>>() {
                    let top = sh.points.iter().any(|n| out.points.iter().position(|p| p.0 == *n).is_some_and(|i| !out.below.get(i).copied().unwrap_or(false)));
                    out.shapes.push((sh.name.clone(), sh.material().to_owned(), pts));
                    out.shape_info.push(PlacedShape { piece: c.name.clone(), look: sh.look.clone(), top });
                }
            }
        }
        // The coded elements (SPEC F5), measured where this section has them.
        let mut rme = Vec::new();
        for c in &self.components {
            for t in &c.rme {
                let placed = |n: &String| out.points.iter().find(|p| p.0 == *n).map(|p| (p.1, p.2));
                let pts: Option<Vec<(f64, f64)>> = match t.kind {
                    RmeKind::Shape => t.points.iter().map(|n| at.get(n.as_str()).copied()).collect(),
                    RmeKind::Link => match t.points.as_slice() {
                        [a, b] if keeps(t.mark, side_state[side_of(c)]) && placed(a).is_some() && placed(b).is_some() => {
                            // Through the ditch a side slope dug, as its link is drawn.
                            let mut chain = vec![a.clone()];
                            chain.extend(ditch_between(c, a, b));
                            chain.push(b.clone());
                            Some(chain.iter().filter_map(placed).collect())
                        }
                        _ => None,
                    },
                    RmeKind::Point => t.points.first().and_then(placed).map(|p| vec![p]),
                };
                let Some(m) = pts.and_then(|p| PlacedRme::measured(t.kind, &p)) else { continue };
                rme.push(PlacedRme { piece: c.name.clone(), side: c.side, name: t.name.clone(), codes: t.codes.clone(), ..m });
            }
        }
        out.rme = rme;
        Ok(out)
    }

    /// A symmetric road (Civil 3D's basic lane, shoulder and side slope):
    /// lanes of `lane` m at `lane_slope` %, shoulders of `shoulder` m at
    /// `shoulder_slope` %, and a daylight at `cut` % / `fill` %. The lanes
    /// use superelevation; the shoulders (`EPS_*`) roll over.
    pub fn basic(name: &str, lane: f64, lane_slope: f64, shoulder: f64, shoulder_slope: f64, cut: f64, fill: f64) -> Self {
        Self::basic_with_depth(name, lane, lane_slope, shoulder, shoulder_slope, cut, fill, 0.0)
    }

    /// As `basic`, with pavement `depth` m deep under the lanes (Civil 3D's
    /// basic lane depth): bottom points `PB_*` under the origin and `ETWB_*`
    /// under the lane edges, and a "Pavement" shape per lane. No pavement
    /// for a depth of 0.
    #[allow(clippy::too_many_arguments)]
    pub fn basic_with_depth(name: &str, lane: f64, lane_slope: f64, shoulder: f64, shoulder_slope: f64, cut: f64, fill: f64, depth: f64) -> Self {
        let pt = |name: String, from: Option<String>, rule: Rule| ComponentPoint { name, from, rule, reverse: false, below: false, superelevation: false, shoulder: false, mark: Mark::Always, when: None, values: Vec::new(), auxiliary: false };
        let side = |s: Side, t: &str| {
            let n = |k: &str| format!("{k}_{t}");
            let mut points = vec![ComponentPoint { superelevation: true, ..pt(n("ETW"), None, Rule::DeltaXSlope { dx: lane, slope: lane_slope }) }];
            let mut links = vec![[ORIGIN.to_owned(), n("ETW")]];
            let top = || Some(TOP_CODE.to_owned());
            let mut link_codes: Vec<Option<String>> = vec![top()];
            let mut last = n("ETW");
            if shoulder > 0.0 {
                points.push(ComponentPoint { shoulder: true, ..pt(n("EPS"), Some(last.clone()), Rule::DeltaXSlope { dx: shoulder, slope: shoulder_slope }) });
                links.push([last, n("EPS")]);
                link_codes.push(top());
                last = n("EPS");
            }
            points.push(pt(n("DL"), Some(last.clone()), Rule::SlopeToSurface { cut, fill }));
            links.push([last, n("DL")]);
            link_codes.push(top());
            let mut shapes = Vec::new();
            if depth > 0.0 {
                let down = Rule::DeltaXY { dx: 0.0, dy: -depth };
                points.push(ComponentPoint { below: true, ..pt(n("ETWB"), Some(n("ETW")), down.clone()) });
                points.push(ComponentPoint { below: true, ..pt(n("PB"), None, down) });
                links.extend([[n("ETW"), n("ETWB")], [n("ETWB"), n("PB")], [ORIGIN.to_owned(), n("PB")]]);
                // The pavement bottom is the Datum link (Civil 3D's Datum
                // code); the vertical links at its edges are `TOP`.
                link_codes.extend([top(), Some(DATUM_CODE.to_owned()), top()]);
                shapes.push(Shape { name: n("Pave"), material: Some("Pavement".into()), points: vec![ORIGIN.to_owned(), n("ETW"), n("ETWB"), n("PB")], look: None });
            }
            Component { rme: Vec::new(), name: format!("Road {t}"), side: s, points, links, link_codes, link_marks: Vec::new(), shapes, also: Vec::new(), link_more_codes: Vec::new() }
        };
        Self { name: name.into(), components: vec![side(Side::Left, "L"), side(Side::Right, "R")] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CorridorData {
    pub name: String,
    pub alignment: String,
    pub profile: String,
    pub assembly: String,
    /// Target surface for the surface rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    /// Frequency along tangents, curves and spirals (Road: 10 m).
    pub frequency: f64,
    /// Frequency along curves and spirals when it differs from
    /// `frequency` (Civil 3D's "along curves" increment; user, 2026-11-25).
    /// A region's own frequency sets its tangents only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve_frequency: Option<f64>,
    /// Points whose width follows an alignment (Civil 3D targets).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<Target>,
    /// Points whose elevation follows a profile (Civil 3D elevation targets).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elevation_targets: Vec<ElevationTarget>,
    /// Civil 3D corridor regions: an assembly per station range. When there
    /// are any, they replace `assembly`, `start` and `end`; stations between
    /// regions have no corridor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<Region>,
    /// Which line each generic target slot of the assembly follows, per
    /// station range ([`crate::corridor_slots`]). Used when there are no
    /// `regions`; a region carries its own.
    #[serde(default, skip_serializing_if = "SlotMap::is_empty")]
    pub slots: SlotMap,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Region {
    /// Displayed stations.
    pub start: f64,
    pub end: f64,
    pub assembly: String,
    /// The region's own frequency; the corridor's when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<f64>,
    /// This region's slot choices (its assembly's slots).
    #[serde(default, skip_serializing_if = "SlotMap::is_empty")]
    pub slots: SlotMap,
    /// This region's own values for Subassembly Parameters of its assembly
    /// (Civil 3D's region parameter overrides): a lane width, a slope.
    /// Constant over the region. Not written when empty, so files without
    /// any load and save unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<ParamOverride>,
}

/// One region's value for a Subassembly Parameter of one piece of its
/// assembly. It replaces the assembly's value for that piece (and the
/// piece's mirrored copy, which shares its values) in that region only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParamOverride {
    /// The piece, counted from 1 as the assembly file lists them.
    pub piece: usize,
    /// The Subassembly Parameter's name, as the subassembly spells it.
    pub name: String,
    /// A number as before (old files load and write unchanged), or the
    /// value of a typed parameter: `true`/`false` for a Yes/No, the text of
    /// a Text, Choice or Side. The subassembly's definition reads it.
    pub value: crate::subassembly::ParameterValue,
}

/// Whether two override lists say the same, in any order.
pub fn same_overrides(a: &[ParamOverride], b: &[ParamOverride]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| y.piece == x.piece && y.name == x.name && y.value == x.value))
}

/// What is wrong with each of `regions` on alignment `a` with the corridor
/// frequency `frequency`, as the build would refuse it: (index into
/// `regions`, reason). Checks each range on the alignment and its geometry,
/// out of station equation gaps, the end after the start, a positive
/// frequency, its overrides finite and once each, and that no two regions
/// overlap (they may touch). The assembly and its slots are the project's
/// to check.
pub fn region_problems(a: &Alignment, regions: &[Region], frequency: f64) -> Vec<(usize, String)> {
    let i = |s: f64| a.station_to_internal(s);
    let mut out = Vec::new();
    let (lo, hi, geo) = (a.sta_start, a.built_sta_end(), a.geometry_sta_end());
    for (k, r) in regions.iter().enumerate() {
        let end = snap_end(a, r.end);
        let twice = r.overrides.iter().enumerate().find(|(n, o)| r.overrides[..*n].iter().any(|p| p.piece == o.piece && p.name == o.name)).map(|(_, o)| o);
        let why: Option<String> = if !r.start.is_finite() || !r.end.is_finite() {
            Some("its stations must be numbers".into())
        } else if i(end) <= i(r.start) + 1e-9 {
            Some("the end must be after the start".into())
        } else if i(r.start) < i(lo) - 1e-9 {
            Some(format!("the start is before the alignment's start ({})", fmt_station(lo)))
        } else if i(end) > i(hi) + 1e-9 || i(end) > i(geo) + 1e-6 {
            Some(format!("the end is past the end of the alignment ({})", fmt_station(hi.min(geo))))
        } else if let Some(e) = [r.start, end].into_iter().find_map(|s| a.equation_gap(s)) {
            Some(format!("an end is in the gap of a station equation ({} to {})", fmt_station(e.sta_back), fmt_station(e.sta_ahead)))
        } else if !(r.frequency.unwrap_or(frequency) > 0.0) {
            Some("the frequency must be positive".into())
        } else if r.assembly.trim().is_empty() {
            Some("it has no assembly".into())
        } else if let Some(o) = r.overrides.iter().find(|o| o.value.as_number().is_some_and(|v| !v.is_finite()) || o.piece == 0 || o.name.trim().is_empty()) {
            Some(format!("the override of '{}' (piece {}) is not a number for a named parameter", o.name, o.piece))
        } else if let Some(o) = twice {
            Some(format!("'{}' of piece {} is overridden twice", o.name, o.piece))
        } else {
            regions.iter().enumerate().filter(|(m, q)| *m != k && q.start.is_finite() && q.end.is_finite()).find_map(|(_, q)| {
                let qe = snap_end(a, q.end);
                (i(r.start) < i(qe) - 1e-6 && i(q.start) < i(end) - 1e-6).then(|| format!("it overlaps the region {} to {}", fmt_station(q.start), fmt_station(qe)))
            })
        };
        if let Some(w) = why {
            out.push((k, w));
        }
    }
    out
}

/// An end typed as the displayed end (220.044 on a 220.0439956 line) is up
/// to half a millimetre past the built end: it means that end. Further past
/// is kept, and `build` refuses it.
fn snap_end(a: &Alignment, end: f64) -> f64 {
    let b = a.built_sta_end();
    let past = a.station_to_internal(end) - a.station_to_internal(b);
    if past > 0.0 && past <= 5e-4 + 1e-9 { b } else { end }
}

impl CorridorData {
    /// The corridor's slot map and every region's, for what names a line.
    pub fn slot_maps(&self) -> impl Iterator<Item = &SlotMap> {
        std::iter::once(&self.slots).chain(self.regions.iter().map(|r| &r.slots))
    }

    /// As [`CorridorData::slot_maps`], to rewrite a name.
    pub fn slot_maps_mut(&mut self) -> impl Iterator<Item = &mut SlotMap> {
        std::iter::once(&mut self.slots).chain(self.regions.iter_mut().map(|r| &mut r.slots))
    }

    /// The regions in station order: the stored ones, or one region of the
    /// whole corridor (`assembly` from `start` to `end`).
    pub fn effective_regions(&self, a: &Alignment) -> Vec<Region> {
        if self.regions.is_empty() {
            return vec![Region {
                start: self.start.unwrap_or(a.sta_start),
                end: snap_end(a, self.end.unwrap_or_else(|| a.built_sta_end())),
                assembly: self.assembly.clone(),
                frequency: None,
                slots: self.slots.clone(),
                overrides: Vec::new(),
            }];
        }
        let mut r: Vec<Region> = self.regions.iter().map(|r| Region { end: snap_end(a, r.end), ..r.clone() }).collect();
        r.sort_by(|x, y| a.station_to_internal(x.start).total_cmp(&a.station_to_internal(y.start)));
        r
    }

    /// Put `assembly` (or nothing, for `None`) from `start` to `end`, cutting
    /// that range out of the regions there (Civil 3D's split and add region).
    /// The first call splits the whole corridor.
    pub fn set_region(&mut self, a: &Alignment, start: f64, end: f64, assembly: Option<&str>, frequency: Option<f64>) -> Result<()> {
        let i = |s: f64| a.station_to_internal(s);
        let (lo, hi) = (i(a.sta_start), i(a.built_sta_end()));
        if !(i(end) > i(start)) {
            return err(format!("Region {start}–{end}: the end must be after the start"));
        }
        if i(end) <= lo + 1e-9 || i(start) >= hi - 1e-9 {
            return err(format!("Region {start}–{end} is off the alignment"));
        }
        let mut out = Vec::new();
        for r in self.effective_regions(a) {
            if i(r.start) < i(start) - 1e-9 {
                out.push(Region { end: if i(r.end) < i(start) { r.end } else { start }, ..r.clone() });
            }
            if i(r.end) > i(end) + 1e-9 {
                out.push(Region { start: if i(r.start) > i(end) { r.start } else { end }, ..r });
            }
        }
        if let Some(asm) = assembly {
            out.push(Region { start, end, assembly: asm.to_owned(), frequency, slots: SlotMap::default(), overrides: Vec::new() });
        }
        if out.is_empty() {
            return err("That would leave the corridor with no region");
        }
        out.sort_by(|x, y| i(x.start).total_cmp(&i(y.start)));
        self.regions = out;
        Ok(())
    }

    /// Store `regions` (an editor's list, as [`Self::effective_regions`]
    /// gives them) as the corridor's. A corridor with no stored regions
    /// whose one region keeps the whole corridor's ends and has nothing of
    /// its own (no frequency, no overrides) keeps having none: only its
    /// assembly and slots change, so its ends still follow the alignment.
    /// Otherwise the regions are stored, sorted by start.
    pub fn store_regions(&mut self, a: &Alignment, mut regions: Vec<Region>) {
        if self.regions.is_empty() && regions.len() == 1 {
            let now = &self.effective_regions(a)[0];
            let r = &regions[0];
            if (r.start - now.start).abs() < 1e-9 && (r.end - now.end).abs() < 1e-9 && r.frequency.is_none() && r.overrides.is_empty() {
                self.assembly = r.assembly.clone();
                self.slots = r.slots.clone();
                return;
            }
        }
        regions.sort_by(|x, y| a.station_to_internal(x.start).total_cmp(&a.station_to_internal(y.start)));
        self.regions = regions;
    }

    /// Every assembly the corridor uses.
    pub fn assembly_names(&self) -> Vec<String> {
        let mut v = vec![self.assembly.clone()];
        for r in &self.regions {
            if !v.iter().any(|n| n.eq_ignore_ascii_case(&r.assembly)) {
                v.push(r.assembly.clone());
            }
        }
        if !self.regions.is_empty() && !self.regions.iter().any(|r| r.assembly.eq_ignore_ascii_case(&self.assembly)) {
            v.remove(0);
        }
        v
    }

    /// The assembly at a station: the region holding it (the later one where
    /// two meet), or `None` between regions and outside the corridor.
    pub fn assembly_at(&self, a: &Alignment, station: f64) -> Option<String> {
        let x = a.station_to_internal(station);
        self.effective_regions(a)
            .into_iter()
            .rev()
            .find(|r| a.station_to_internal(r.start) - 1e-6 <= x && x <= a.station_to_internal(r.end) + 1e-6)
            .map(|r| r.assembly)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElevationTarget {
    pub point: String,
    pub alignment: String,
    pub profile: String,
}

/// The loaded targets of a corridor: width targets (point, alignment) and
/// elevation targets (point, alignment, profile of that alignment), and
/// the superelevation of the corridor's alignment, if it has any.
#[derive(Default)]
pub struct Targets<'a> {
    pub width: Vec<(String, &'a Alignment)>,
    pub elevation: Vec<(String, &'a Alignment, &'a Profile)>,
    pub superelevation: Option<(&'a [CurveSuper], &'a SuperelevationSettings)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub point: String,
    pub alignment: String,
}

/// The assembly placed at one station.
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorSection {
    pub station: f64,
    pub grade: f64,
    pub placed: Placed,
    /// Plan point and elevation of each placed point.
    pub world: Vec<(Point, f64)>,
    /// A gap between regions comes before this section.
    pub gap_before: bool,
}

/// Ground section at a station: (offset, absolute elevation) runs.
pub type GroundAt<'a> = &'a dyn Fn(&crate::section::SampleLine) -> Vec<Vec<(f64, f64)>>;

/// The lines a corridor's slot map can name, already loaded (Civil 3D's
/// target objects). Names match ignoring case.
#[derive(Default)]
pub struct SlotLines<'a> {
    pub alignments: HashMap<String, &'a Alignment>,
    /// By (alignment, profile).
    pub profiles: HashMap<(String, String), &'a Profile>,
    pub surfaces: HashMap<String, GroundAt<'a>>,
    /// The corridor's own edge lines ([`crate::corridor_edge`]).
    pub edges: HashMap<String, &'a crate::corridor_edge::EdgeLine>,
}

impl<'a> SlotLines<'a> {
    pub fn edge(&mut self, e: &'a crate::corridor_edge::EdgeLine) {
        self.edges.insert(e.name.to_lowercase(), e);
    }
    pub fn alignment(&mut self, name: &str, a: &'a Alignment) {
        self.alignments.insert(name.to_lowercase(), a);
    }
    pub fn profile(&mut self, alignment: &str, name: &str, p: &'a Profile) {
        self.profiles.insert((alignment.to_lowercase(), name.to_lowercase()), p);
    }
    pub fn surface(&mut self, name: &str, g: GroundAt<'a>) {
        self.surfaces.insert(name.to_lowercase(), g);
    }
}

/// An assembly with the slots its points use, for [`build_slotted`].
/// `overrides` are the region parameter overrides it was resolved with
/// (empty for the assembly as saved): a region places the one whose name and
/// overrides match its own.
pub struct SlottedAssembly {
    pub assembly: Assembly,
    pub uses: Vec<SlotUse>,
    pub overrides: Vec<ParamOverride>,
}

/// The assembly region `r` places: its name (case ignored) resolved with its
/// overrides. An `Err` when only the name matches: the overrides were never
/// resolved, and placing the saved values instead would be wrong unseen.
fn region_assembly<'x, T>(r: &Region, assemblies: &'x [T], key: impl Fn(&T) -> (&str, &[ParamOverride])) -> Result<Option<&'x T>> {
    if let Some(x) = assemblies.iter().find(|x| {
        let (n, o) = key(x);
        n.eq_ignore_ascii_case(&r.assembly) && same_overrides(o, &r.overrides)
    }) {
        return Ok(Some(x));
    }
    if !r.overrides.is_empty() && assemblies.iter().any(|x| key(x).0.eq_ignore_ascii_case(&r.assembly)) {
        return err(format!(
            "Region {} to {} overrides parameters of '{}', which this build was not given (build it from the project)",
            fmt_station(r.start),
            fmt_station(r.end),
            r.assembly
        ));
    }
    Ok(None)
}

/// Ground runs at one section line.
type Runs = Vec<Vec<(f64, f64)>>;
type GroundFn<'a> = Box<dyn Fn(f64) -> Option<f64> + 'a>;

fn sample_line(c: Point, left: Point, station: f64) -> crate::section::SampleLine {
    // Wide enough for any daylight the 1 km search can find.
    let w = 1000.0;
    crate::section::SampleLine {
        station,
        left: Point::new(c.n + left.n * w, c.e + left.e * w),
        center: c,
        right: Point::new(c.n - left.n * w, c.e - left.e * w),
    }
}

/// The assembly at one station, or `None` where the profile has no grade.
pub fn section_at(a: &Alignment, profile: &Profile, asm: &Assembly, station: f64, ground: Option<GroundAt>, targets: &Targets) -> Result<Option<CorridorSection>> {
    section_with(a, profile, asm, station, ground, targets, None)
}

/// As `section_at`, with the slot choices at this station (`slots` and the
/// loaded `lines` they name). A slot's width or elevation target replaces
/// the corridor's target on the same point; a surface slot gives the point
/// its own ground, the corridor's `ground` otherwise.
fn section_with(
    a: &Alignment,
    profile: &Profile,
    asm: &Assembly,
    station: f64,
    ground: Option<GroundAt>,
    targets: &Targets,
    slots: Option<(&SlotTargets, &SlotLines)>,
) -> Result<Option<CorridorSection>> {
    let Some(grade) = profile.elevation_at(a.station_to_internal(station)) else { return Ok(None) };
    let (c, left) = a.orthogonal_at_station(station, AlignSide::Left)?;
    let line = sample_line(c, left, station);
    let runs = ground.map(|g| g(&line));
    let rel = |x: f64| runs.as_ref().and_then(|r| crate::section::elevation_at(r, x)).map(|z| z - grade);
    // A target the section line doesn't reach leaves the point as designed.
    let right = Point::new(-left.n, -left.e);
    let mut reach: HashMap<String, f64> = targets.width.iter().filter_map(|(pt, t)| Some((pt.clone(), target_offset(c, right, t)?))).collect();
    // An elevation target is the profile's elevation where the section line
    // crosses its alignment; one the line misses leaves the point as designed.
    let height = |t: &Alignment, prof: &Profile| -> Option<f64> {
        let o = target_offset(c, right, t)?;
        let (st, _) = t.station_offset_within(Point::new(c.n + right.n * o, c.e + right.e * o), TARGET_END_SLACK)?;
        Some(prof.elevation_at(t.station_to_internal(st))? - grade)
    };
    let mut heights: HashMap<String, f64> = targets.elevation.iter().filter_map(|(pt, t, prof)| Some((pt.clone(), height(t, prof)?))).collect();
    // Surface slots: a point's own ground, as the corridor's is.
    let mut own_runs: Vec<(String, Runs)> = Vec::new();
    if let Some((st, lines)) = slots {
        for t in &st.width {
            let Some(al) = lines.alignments.get(&t.alignment.to_lowercase()) else { return err(format!("No alignment '{}' for the slot of point '{}'", t.alignment, t.point)) };
            if let Some(o) = target_offset(c, right, al) {
                reach.insert(t.point.clone(), o);
            }
        }
        for t in &st.elevation {
            let Some(al) = lines.alignments.get(&t.alignment.to_lowercase()) else { return err(format!("No alignment '{}' for the slot of point '{}'", t.alignment, t.point)) };
            let Some(pr) = lines.profiles.get(&(t.alignment.to_lowercase(), t.profile.to_lowercase())) else {
                return err(format!("No profile '{}' of '{}' for the slot of point '{}'", t.profile, t.alignment, t.point));
            };
            if let Some(h) = height(al, pr) {
                heights.insert(t.point.clone(), h);
            }
        }
        for (pt, surf) in &st.surfaces {
            let Some(g) = lines.surfaces.get(&surf.to_lowercase()) else { return err(format!("No surface '{surf}' for the slot of point '{pt}'")) };
            own_runs.push((pt.clone(), g(&line)));
        }
        // An edge line gives the offset straight (it is stored by station
        // and offset on this alignment). A station it does not cover, or an
        // edge line that is gone, leaves the point as designed.
        for (pt, edge) in &st.edges {
            if let Some(o) = lines.edges.get(&edge.to_lowercase()).and_then(|e| e.offset_at(a, station)) {
                reach.insert(pt.clone(), o);
            }
        }
    }
    // A surface slot whose surface misses the section line is not found.
    let bare: HashSet<String> = own_runs.iter().filter(|(_, r)| r.iter().all(Vec::is_empty)).map(|(pt, _)| pt.clone()).collect();
    let own: Vec<(String, GroundFn)> = own_runs
        .iter()
        .map(|(pt, r)| (pt.clone(), Box::new(move |x: f64| crate::section::elevation_at(r, x).map(|z| z - grade)) as GroundFn))
        .collect();
    let grounds: HashMap<String, Ground> = own.iter().map(|(pt, f)| (pt.clone(), &**f as Ground)).collect();
    let slopes = targets.superelevation.map(|(curves, s)| {
        let (left, right) = cross_slopes(curves, s, a.station_to_internal(station));
        SectionSlopes { left, right, rollover: Some((s.normal_crown, s.max_rollover)) }
    });
    let placed = asm.place_section_found(runs.as_ref().map(|_| &rel as Ground), &grounds, &bare, &reach, &heights, slopes)?;
    let world = placed.points.iter().map(|&(_, x, y)| (Point::new(c.n - left.n * x, c.e - left.e * x), grade + y)).collect();
    Ok(Some(CorridorSection { station, grade, placed, world, gap_before: false }))
}

/// Build a corridor: in each region, its assembly at each station that has
/// a grade elevation (stations every `frequency` m and at geometry points,
/// as Road uses the alignment's station generator). Where two regions meet,
/// the later one's section is used. `assemblies` holds every assembly the
/// corridor uses.
pub fn build(a: &Alignment, profile: &Profile, assemblies: &[Assembly], d: &CorridorData, ground: Option<GroundAt>, targets: &Targets) -> Result<Vec<CorridorSection>> {
    build_with(a, profile, d, assemblies.iter().map(|x| (x, None, &[][..])).collect::<Vec<_>>().as_slice(), ground, targets, None)
}

/// As [`build`], with the corridor's slot maps (`d.slots`, or each region's)
/// resolved at every station against the slots `assemblies` use, onto the
/// loaded `lines`. A region with no map places exactly as `build` does.
pub fn build_slotted(
    a: &Alignment,
    profile: &Profile,
    assemblies: &[SlottedAssembly],
    d: &CorridorData,
    ground: Option<GroundAt>,
    targets: &Targets,
    lines: &SlotLines,
) -> Result<Vec<CorridorSection>> {
    let asms: Vec<(&Assembly, Option<&[SlotUse]>, &[ParamOverride])> = assemblies.iter().map(|x| (&x.assembly, Some(x.uses.as_slice()), x.overrides.as_slice())).collect();
    build_with(a, profile, d, &asms, ground, targets, Some(lines))
}

fn build_with(
    a: &Alignment,
    profile: &Profile,
    d: &CorridorData,
    assemblies: &[(&Assembly, Option<&[SlotUse]>, &[ParamOverride])],
    ground: Option<GroundAt>,
    targets: &Targets,
    lines: Option<&SlotLines>,
) -> Result<Vec<CorridorSection>> {
    let mut out: Vec<CorridorSection> = Vec::new();
    let mut prev_end: Option<f64> = None;
    for r in d.effective_regions(a) {
        let (asm, uses, _) = region_assembly(&r, assemblies, |x| (x.0.name.as_str(), x.2))?.copied().ok_or_else(|| crate::Error(format!("No assembly '{}'", r.assembly)))?;
        asm.validate()?;
        let f = r.frequency.unwrap_or(d.frequency);
        if !(f > 0.0) {
            return err("The corridor frequency must be positive");
        }
        let (s0, s1) = (a.station_to_internal(r.start), a.station_to_internal(r.end));
        // A stated length may be rounded past the last element (220.05 on a
        // 220.044 line): stations there have no geometry, whether or not
        // the profile reaches them.
        let geo_end = a.geometry_sta_end();
        if s1 > a.station_to_internal(geo_end) + 1e-6 {
            return err(format!("Station {} is past the end of the alignment's geometry ({})", fmt_station(r.end), fmt_station(geo_end)));
        }
        if let (false, Some(uses)) = (r.slots.is_empty(), uses) {
            r.slots.validate(uses)?;
        } else if !r.slots.is_empty() {
            return err("The corridor has slot choices but no slots to resolve them against");
        }
        // A stored region end (or FROM/TO) that an equation added later puts
        // in a gap names the corridor and what to change; generate_stations
        // refuses it too, without either.
        for (end, s) in [("start", r.start), ("end", r.end)] {
            let Some(e) = a.equation_gap(s) else { continue };
            let (what, how) = if d.regions.is_empty() {
                let opt = if end == "start" { "FROM" } else { "TO" };
                (opt.to_owned(), format!("change its {opt}= (RD_CORRIDOR)"))
            } else {
                (format!("region {end}"), "change its region range (RD_CORRIDOR REGION=)".to_owned())
            };
            return err(format!(
                "Corridor '{}': its {what} station {} is in the gap of a station equation ({} to {}); {how} or the equation (RD_ALIGNSTATION)",
                d.name,
                fmt_station(s),
                fmt_station(e.sta_back),
                fmt_station(e.sta_ahead)
            ));
        }
        let gap = prev_end.is_some_and(|e| s0 > e + 1e-6);
        let mut first = true;
        let fc = d.curve_frequency.unwrap_or(f);
        if !(fc > 0.0) {
            return err("The corridor's curve frequency must be positive");
        }
        for station in a.generate_stations(Some(r.start), Some(r.end), Increments { line: f, curve: fc, spiral: fc }, true)? {
            let x = a.station_to_internal(station);
            if x < s0 - 1e-6 || x > s1 + 1e-6 {
                continue;
            }
            let sec = match (r.slots.is_empty(), uses, lines) {
                (false, Some(uses), Some(lines)) => {
                    let st = r.slots.resolve(uses, station)?;
                    section_with(a, profile, asm, station, ground, targets, Some((&st, lines)))?
                }
                _ => section_at(a, profile, asm, station, ground, targets)?,
            };
            let Some(mut sec) = sec else { continue };
            if out.last().is_some_and(|l| (a.station_to_internal(l.station) - x).abs() < 1e-6) {
                let l = out.pop().unwrap();
                sec.gap_before = l.gap_before;
            } else if first && gap && !out.is_empty() {
                sec.gap_before = true;
            }
            first = false;
            out.push(sec);
        }
        prev_end = Some(s1);
    }
    if out.is_empty() {
        return err(format!("The profile '{}' covers none of the corridor's stations", d.profile));
    }
    Ok(out)
}

/// The corridor's section at one `station`, as [`build_slotted`] places it:
/// the region holding the station (the later one where two meet) with its
/// assembly and slot choices. `None` between regions, past the profile, or
/// when the region's assembly is not in `assemblies`. Used by section views
/// so they agree with the built corridor.
pub fn section_slotted(
    a: &Alignment,
    profile: &Profile,
    assemblies: &[SlottedAssembly],
    d: &CorridorData,
    station: f64,
    ground: Option<GroundAt>,
    targets: &Targets,
    lines: &SlotLines,
) -> Result<Option<CorridorSection>> {
    let x = a.station_to_internal(station);
    let Some(r) = d
        .effective_regions(a)
        .into_iter()
        .rev()
        .find(|r| a.station_to_internal(r.start) - 1e-6 <= x && x <= a.station_to_internal(r.end) + 1e-6)
    else {
        return Ok(None);
    };
    section_of_region(a, profile, assemblies, &r, station, ground, targets, lines)
}

/// Region `r`'s own section at `station`, with its assembly and slot
/// choices, whichever region the built corridor shows there: where two
/// regions meet the build keeps the later one's section, and the earlier
/// region's quantities (SPEC F5) still end on its own.
#[allow(clippy::too_many_arguments)]
pub fn section_of_region(
    a: &Alignment,
    profile: &Profile,
    assemblies: &[SlottedAssembly],
    r: &Region,
    station: f64,
    ground: Option<GroundAt>,
    targets: &Targets,
    lines: &SlotLines,
) -> Result<Option<CorridorSection>> {
    let Some(sa) = region_assembly(r, assemblies, |s| (s.assembly.name.as_str(), s.overrides.as_slice()))? else { return Ok(None) };
    if r.slots.is_empty() {
        return section_at(a, profile, &sa.assembly, station, ground, targets);
    }
    let st = r.slots.resolve(&sa.uses, station)?;
    section_with(a, profile, &sa.assembly, station, ground, targets, Some((&st, lines)))
}

/// The ground under the section line at `station`: runs of (offset,
/// absolute elevation), as the build reads them; and the azimuth of the
/// alignment there (radians, clockwise from north).
pub fn ground_and_azimuth(a: &Alignment, station: f64, ground: Option<GroundAt>) -> Result<(Vec<Vec<(f64, f64)>>, f64)> {
    let (c, left) = a.orthogonal_at_station(station, AlignSide::Left)?;
    let runs = ground.map(|g| g(&sample_line(c, left, station))).unwrap_or_default();
    Ok((runs, left.n.atan2(-left.e)))
}

/// One continuous stretch of a feature line: the plan points (with their
/// elevations) placed at consecutive corridor stations, and those stations.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FeatureLineRun {
    /// Displayed station of each point, in baseline order.
    pub stations: Vec<f64>,
    /// Plan point and elevation at each station.
    pub points: Vec<(Point, f64)>,
}

impl FeatureLineRun {
    /// The run's plan length along its points.
    pub fn length(&self) -> f64 {
        self.points.windows(2).map(|w| w[0].0.distance(w[1].0)).sum()
    }
}

/// Feature lines with their stations: for each point name, the runs of
/// consecutive stations where it was placed, each run with the station of
/// every point. A run of one point is kept here (a code placed at a single
/// station); [`feature_lines`] drops those, as it always has.
pub fn feature_line_runs(sections: &[CorridorSection]) -> Vec<(String, Vec<FeatureLineRun>)> {
    let mut names: Vec<String> = Vec::new();
    for s in sections {
        for n in s.placed.points.iter().map(|p| &p.0).chain(s.placed.also.iter().map(|a| &a.0)) {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
    }
    names
        .into_iter()
        .map(|n| {
            let mut runs: Vec<FeatureLineRun> = vec![FeatureLineRun::default()];
            for s in sections {
                if s.gap_before && !runs.last().unwrap().points.is_empty() {
                    runs.push(FeatureLineRun::default());
                }
                // A point's second code is a name of its own along it.
                let point = s.placed.also.iter().find(|a| a.0 == n).map_or(n.as_str(), |a| a.1.as_str());
                match s.placed.points.iter().position(|p| p.0 == point) {
                    Some(i) => {
                        let run = runs.last_mut().unwrap();
                        run.stations.push(s.station);
                        run.points.push(s.world[i]);
                    }
                    None if !runs.last().unwrap().points.is_empty() => runs.push(FeatureLineRun::default()),
                    None => {}
                }
            }
            runs.retain(|r| !r.points.is_empty());
            (n, runs)
        })
        .filter(|(_, r)| !r.is_empty())
        .collect()
}

/// Feature lines: for each point name, the runs of consecutive stations
/// where it was placed, as (plan point, elevation).
pub fn feature_lines(sections: &[CorridorSection]) -> Vec<(String, Vec<Vec<(Point, f64)>>)> {
    feature_line_runs(sections)
        .into_iter()
        .map(|(n, runs)| (n, runs.into_iter().filter(|r| r.points.len() >= 2).map(|r| r.points).collect::<Vec<_>>()))
        .filter(|(_, runs)| !runs.is_empty())
        .collect()
}

/// The corridor's top in a section: (offset, elevation) along the links,
/// left to right, from the outermost points through the origin.
pub fn top_line(s: &CorridorSection) -> Vec<(f64, f64)> {
    let below = |i: usize| s.placed.below.get(i).copied().unwrap_or(false);
    let mut pts: Vec<(f64, f64)> = s.placed.points.iter().enumerate().filter(|&(i, _)| !below(i)).map(|(_, &(_, x, y))| (x, s.grade + y)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    pts
}

/// The corridor's datum in a section (Civil 3D's Datum links, the
/// subgrade earthwork is measured to): the lowest placed point at each
/// offset, left to right. Under pavement that is its bottom; elsewhere the
/// top. Without below points it is the top line.
pub fn datum_line(s: &CorridorSection) -> Vec<(f64, f64)> {
    let mut pts: Vec<(f64, f64)> = s.placed.points.iter().map(|&(_, x, y)| (x, s.grade + y)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    pts
}

/// Whether a link carries `code`; a link with no code carries none.
fn code_is(link: &Option<String>, code: &str) -> bool {
    link.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(code))
}

/// Whether link `k` of a placed section carries `code`, as its first code
/// or a later one.
pub fn link_has(placed: &Placed, k: usize, code: &str) -> bool {
    placed.link_codes.get(k).is_some_and(|c| code_is(c, code))
        || placed.link_more_codes.get(k).is_some_and(|more| more.iter().any(|c| c.eq_ignore_ascii_case(code)))
}

/// The link codes the corridor's links carry (Q5), `TOP` first: each names
/// a corridor surface. Links with no code are in none; codes match ignoring
/// case, and the first spelling seen is kept.
pub fn link_codes(sections: &[CorridorSection]) -> Vec<String> {
    let mut out = vec![TOP_CODE.to_owned()];
    for s in sections {
        for code in s.placed.link_codes.iter().flatten().chain(s.placed.link_more_codes.iter().flatten()) {
            if !out.iter().any(|c| c.eq_ignore_ascii_case(code)) {
                out.push(code.to_owned());
            }
        }
    }
    out
}

/// Whether point `i` of a section is on `code`: the top code takes the
/// points not below (as [`top_line`] does); another code takes the points
/// on links with that code.
fn on_code(s: &CorridorSection, i: usize, code: &str) -> bool {
    if code.eq_ignore_ascii_case(TOP_CODE) {
        !s.placed.below.get(i).copied().unwrap_or(false)
    } else {
        s.placed.links.iter().enumerate().any(|(k, &(a, b))| (a == i || b == i) && link_has(&s.placed, k, code))
    }
}

/// The section's line for one link code: the points on that code, left to
/// right, as (offset, elevation). [`top_line`] for the top code.
pub fn code_line(s: &CorridorSection, code: &str) -> Vec<(f64, f64)> {
    if code.eq_ignore_ascii_case(TOP_CODE) {
        return top_line(s);
    }
    let mut pts: Vec<(f64, f64)> =
        (0..s.placed.points.len()).filter(|&i| on_code(s, i, code)).map(|i| (s.placed.points[i].1, s.grade + s.placed.points[i].2)).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    pts
}

/// Civil 3D's Overhang Correction for a corridor surface: where the links
/// of a section overlap in plan (a curb folding back over a gutter, a
/// cut-under), the surface keeps the top sheet or the bottom one instead of
/// building triangles across the overhang.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OverhangCorrection {
    /// The top sheet: the highest link over each offset.
    Top,
    /// The bottom sheet: the lowest link over each offset.
    Bottom,
}

/// The link codes a corridor surface's outer boundary follows, one per side
/// (Civil 3D's corridor surface boundary from a code pair; one code may
/// name both sides).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorBoundary {
    pub left: String,
    pub right: String,
}

/// How a corridor surface is built beyond its link code: the outer boundary
/// and the overhang correction (Civil 3D's corridor surface settings). The
/// default is the surface [`code_surface`] has always made.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CorridorSurfaceOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<CorridorBoundary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhang: Option<OverhangCorrection>,
}

/// How far (m) a jump between two sheets is moved along the offsets so the
/// two points do not share a plan position (Civil 3D nudges by about 2 mm
/// for the same reason: a TIN has one elevation per plan position).
pub const OVERHANG_NUDGE: f64 = 0.002;

/// The corridor surface of one link code (Civil 3D's corridor surface per
/// link code, Q5): the feature lines of the points on the code are the
/// breaklines, clipped to the outermost of those points in each section.
/// The top code is [`surface`]; a link with no code is in no surface.
pub fn code_surface(sections: &[CorridorSection], code: &str) -> Result<crate::surface::Tin> {
    code_surface_with(sections, code, &CorridorSurfaceOptions::default())
}

/// [`code_surface`] with Civil 3D's corridor surface settings: an outer
/// boundary from a code pair, and an overhang correction (see
/// [`CorridorSurfaceOptions`]). With neither, the surface is the one
/// [`code_surface`] always made.
pub fn code_surface_with(sections: &[CorridorSection], code: &str, opts: &CorridorSurfaceOptions) -> Result<crate::surface::Tin> {
    if let Some(b) = &opts.boundary {
        let codes = link_codes(sections);
        for c in [&b.left, &b.right] {
            if !codes.iter().any(|k| k.eq_ignore_ascii_case(c)) {
                return err(format!("The corridor has no link code '{c}' for a boundary (codes: {}).", codes.join(", ")));
            }
        }
    }
    match opts.overhang {
        None => feature_line_surface(sections, code, opts),
        Some(corr) => sheet_surface(sections, code, corr, opts),
    }
}

/// The surface as Civil 3D builds it without an overhang correction: the
/// feature lines of the points on the code are the breaklines, clipped to
/// the outermost of those points in each section (or to the boundary codes'
/// points, with [`CorridorSurfaceOptions::boundary`]).
fn feature_line_surface(sections: &[CorridorSection], code: &str, opts: &CorridorSurfaceOptions) -> Result<crate::surface::Tin> {
    feature_line_surface_lines(sections, code, opts, true)
}

/// The corridor's top as [`surface`] makes it, but when its feature lines
/// cross each other (an assembly whose top is worked out rather than coded)
/// the points are triangulated without them as breaklines, still clipped to
/// the sections' outermost points. For views that only sample the top, such
/// as the Sections window's other corridors; the project's corridor
/// surface keeps refusing crossing lines.
pub fn surface_loose(sections: &[CorridorSection]) -> Result<crate::surface::Tin> {
    let opts = CorridorSurfaceOptions::default();
    feature_line_surface_lines(sections, TOP_CODE, &opts, true).or_else(|_| feature_line_surface_lines(sections, TOP_CODE, &opts, false))
}

fn feature_line_surface_lines(sections: &[CorridorSection], code: &str, opts: &CorridorSurfaceOptions, breaklines: bool) -> Result<crate::surface::Tin> {
    // A point name that is on the code at any station keeps its feature
    // line (membership comes from the assembly, so it is the same at every
    // station the point is placed). The top code keeps the points not below
    // anywhere, as `surface` always has.
    let top = code.eq_ignore_ascii_case(TOP_CODE);
    let below_any = |n: &str| sections.iter().any(|s| s.placed.points.iter().zip(&s.placed.below).any(|(p, &b)| b && p.0 == n));
    let mut names: Vec<String> = Vec::new();
    if !top {
        for s in sections {
            for (i, p) in s.placed.points.iter().enumerate() {
                if on_code(s, i, code) && !names.iter().any(|n| n.eq_ignore_ascii_case(&p.0)) {
                    names.push(p.0.clone());
                }
            }
        }
    }
    let mut pts = Vec::new();
    let mut lines = Vec::new();
    // A point's second code runs along the same points: one breakline.
    let alias = |n: &str| sections.iter().any(|s| s.placed.also.iter().any(|a| a.0 == n));
    let kept = |n: &str| !alias(n) && if top { !below_any(n) } else { names.iter().any(|x| x.eq_ignore_ascii_case(n)) };
    for (_, runs) in feature_lines(sections).into_iter().filter(|(n, _)| kept(n)) {
        for run in runs {
            let start = pts.len();
            pts.extend(run);
            lines.push((start..pts.len()).collect());
        }
    }
    if pts.len() < 3 {
        return err("The corridor has too few points for a surface");
    }
    let no_lines: Vec<Vec<usize>> = Vec::new();
    let (mut tin, _) = crate::surface::Tin::build(&pts, if breaklines { &lines } else { &no_lines }, f64::INFINITY, 180.0)?;
    let edges: Vec<(Option<Point>, Option<Point>)> = sections
        .iter()
        .map(|s| match &opts.boundary {
            Some(b) => (outermost_on_code(s, &b.left, true), outermost_on_code(s, &b.right, false)),
            None => (outermost_on_code(s, code, true), outermost_on_code(s, code, false)),
        })
        .collect();
    tin.clip_many(&boundary_polygons(sections, &edges));
    // The end sections are straight lines of points on the hull; float
    // rounding makes zero-width slivers along them (B1: a 1e14 % slope).
    tin.drop_slivers();
    Ok(tin)
}

/// The outermost point of `s` on `code` for one side: the least offset for
/// the left edge, the greatest for the right.
fn outermost_on_code(s: &CorridorSection, code: &str, left: bool) -> Option<Point> {
    let idx = (0..s.placed.points.len()).filter(|&i| on_code(s, i, code));
    let i = if left {
        idx.min_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1))
    } else {
        idx.max_by(|&i, &j| s.placed.points[i].1.total_cmp(&s.placed.points[j].1))
    }?;
    Some(s.world[i].0)
}

/// One outer boundary per run of sections between gaps: each section's left
/// edge in station order, then its right edge back. A section with no edge
/// on a side adds nothing.
fn boundary_polygons(sections: &[CorridorSection], edges: &[(Option<Point>, Option<Point>)]) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    let mut start = 0;
    for k in 1..=sections.len() {
        if k == sections.len() || sections[k].gap_before {
            let block = &edges[start..k];
            let mut b: Vec<Point> = block.iter().filter_map(|e| e.0).collect();
            b.extend(block.iter().rev().filter_map(|e| e.1));
            out.push(b);
            start = k;
        }
    }
    out
}

/// The point names on `code` (the set [`feature_line_surface`] keeps for a
/// code surface): on the code in at least one section. For the top code
/// that is the points not below.
fn kept_names(sections: &[CorridorSection], code: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for s in sections {
        for (i, p) in s.placed.points.iter().enumerate() {
            if on_code(s, i, code) && !names.iter().any(|n| n.eq_ignore_ascii_case(&p.0)) {
                names.push(p.0.clone());
            }
        }
    }
    names
}

/// The surface with overhang correction (Civil 3D's Overhang Correction,
/// Top Links or Bottom Links): each section becomes one single-valued line
/// over its offsets, keeping the top (highest) or bottom (lowest) sheet
/// where its links overlap in plan, so no triangle crosses the overhang. A
/// jump between sheets is widened by [`OVERHANG_NUDGE`] to keep the plan
/// positions apart. The TIN is built from these section lines, with each
/// section's line and the same named point from section to section as
/// breaklines, and clipped to the boundary codes' points or to the outermost
/// sheet points.
fn sheet_surface(sections: &[CorridorSection], code: &str, corr: OverhangCorrection, opts: &CorridorSurfaceOptions) -> Result<crate::surface::Tin> {
    let names = kept_names(sections, code);
    let mut pts: Vec<(Point, f64)> = Vec::new();
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut edges: Vec<(Option<Point>, Option<Point>)> = Vec::with_capacity(sections.len());
    // The named points of each section's sheet line, as (name, point in
    // `pts`), for the lines joining them across sections.
    let mut named_by_section: Vec<Vec<(String, usize)>> = Vec::with_capacity(sections.len());
    for s in sections {
        let line = sheet_line(s, code, &names, corr);
        let (first, last) = match (line.first(), line.last()) {
            (Some(&(x0, _, _)), Some(&(x1, _, _))) => (world_at_offset(s, x0), world_at_offset(s, x1)),
            _ => (None, None),
        };
        let start = pts.len();
        let mut named = Vec::new();
        for &(x, y, named_at) in &line {
            if let Some(p) = world_at_offset(s, x) {
                if let Some(i) = named_at {
                    named.push((s.placed.points[i].0.clone(), pts.len()));
                }
                pts.push((p, s.grade + y));
            }
        }
        if pts.len() - start >= 2 {
            lines.push((start..pts.len()).collect());
        }
        named_by_section.push(named);
        edges.push((first, last));
    }
    if pts.len() < 3 {
        return err("The corridor has too few points for a surface");
    }
    // The same named point joined from section to section: a breakline, so no
    // triangle cuts across the sheet's fold where the offsets change between
    // sections. A section without the point, or a gap, ends the run.
    let mut by_name: Vec<(&str, Vec<(usize, usize)>)> = Vec::new();
    for (si, named) in named_by_section.iter().enumerate() {
        for (name, idx) in named {
            match by_name.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
                Some((_, v)) => v.push((si, *idx)),
                None => by_name.push((name.as_str(), vec![(si, *idx)])),
            }
        }
    }
    for (_, points) in by_name {
        let (mut run, mut prev) = (Vec::new(), None);
        for &(si, idx) in &points {
            if prev.is_some_and(|p: usize| p + 1 != si || sections[si].gap_before) {
                if run.len() >= 2 {
                    lines.push(std::mem::take(&mut run));
                }
                run.clear();
            }
            run.push(idx);
            prev = Some(si);
        }
        if run.len() >= 2 {
            lines.push(run);
        }
    }
    let (mut tin, _) = crate::surface::Tin::build(&pts, &lines, f64::INFINITY, 180.0)?;
    let edges = match &opts.boundary {
        Some(b) => sections.iter().map(|s| (outermost_on_code(s, &b.left, true), outermost_on_code(s, &b.right, false))).collect(),
        None => edges,
    };
    tin.clip_many(&boundary_polygons(sections, &edges));
    // The end sections are straight lines of points on the hull; float
    // rounding makes zero-width slivers along them (B1: a 1e14 % slope).
    tin.drop_slivers();
    Ok(tin)
}

/// One section's line with overhang correction, as (offset, height above
/// grade, the placed point there): the links between two points on `code` are
/// segments, and where segments overlap in plan the top (highest) or bottom
/// (lowest) sheet is kept, so the line is single-valued and never folds
/// back. A jump from one sheet to another is moved [`OVERHANG_NUDGE`] m so
/// the two points are not the same plan position. A point the sheet crosses
/// with no placed point there (a crossing) has no name; a nudged jump keeps
/// the name of the point it was moved from.
fn sheet_line(s: &CorridorSection, code: &str, names: &[String], corr: OverhangCorrection) -> Vec<(f64, f64, Option<usize>)> {
    let inc = |i: usize| {
        s.placed.points.get(i).is_some_and(|p| names.iter().any(|n| n.eq_ignore_ascii_case(&p.0))) && on_code(s, i, code)
    };
    // One sheet per link between two kept points. A vertical link has no
    // plan width and adds nothing: its two points are the ends of the
    // neighbouring sheets.
    let segs: Vec<(f64, f64, f64, f64)> = s
        .placed
        .links
        .iter()
        .filter(|&&(a, b)| inc(a) && inc(b))
        .filter_map(|&(a, b)| {
            let ((xa, ya), (xb, yb)) = ((s.placed.points[a].1, s.placed.points[a].2), (s.placed.points[b].1, s.placed.points[b].2));
            ((xb - xa).abs() > 1e-9).then_some((xa, ya, xb, yb))
        })
        .collect();
    if segs.is_empty() {
        return Vec::new();
    }
    let height = |g: &(f64, f64, f64, f64), x: f64| g.1 + (g.3 - g.1) * (x - g.0) / (g.2 - g.0);
    let lo = |g: &(f64, f64, f64, f64)| g.0.min(g.2);
    let hi = |g: &(f64, f64, f64, f64)| g.0.max(g.2);
    // Every segment end splits the offsets, and so does every point where
    // two segments cross: within each piece one sheet is on top (or bottom).
    let mut xs: Vec<f64> = segs.iter().flat_map(|g| [g.0, g.2]).collect();
    for (i, g) in segs.iter().enumerate() {
        for k in &segs[i + 1..] {
            let (a, b) = (lo(g).max(lo(k)), hi(g).min(hi(k)));
            if b - a <= 1e-9 {
                continue;
            }
            let (mg, mk) = ((g.3 - g.1) / (g.2 - g.0), (k.3 - k.1) / (k.2 - k.0));
            if (mg - mk).abs() > 1e-12 {
                let x = (k.1 - g.1 + mg * g.0 - mk * k.0) / (mg - mk);
                if x > a + 1e-9 && x < b - 1e-9 {
                    xs.push(x);
                }
            }
        }
    }
    xs.sort_by(f64::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);
    // The placed point at a line point: a crossing has none, and a nudged
    // jump keeps the name of the point it was moved from.
    let named = |x: f64, y: f64| {
        (0..s.placed.points.len()).find(|&i| {
            inc(i) && (s.placed.points[i].1 - x).abs() <= 1e-9 && (s.placed.points[i].2 - y).abs() <= 1e-9
        })
    };
    let push = |line: &mut Vec<(f64, f64, Option<usize>)>, x: f64, y: f64, at: Option<usize>| {
        if line.last().is_none_or(|&(px, py, _)| (px - x).abs() > 1e-9 || (py - y).abs() > 1e-9) {
            line.push((x, y, at));
        }
    };
    let mut line: Vec<(f64, f64, Option<usize>)> = Vec::new();
    let mut prev_end: Option<f64> = None;
    for w in xs.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b - a <= 1e-9 {
            continue;
        }
        let mid = (a + b) / 2.0;
        let covering: Vec<&(f64, f64, f64, f64)> = segs.iter().filter(|g| lo(g) < mid && mid < hi(g)).collect();
        let winner = match corr {
            OverhangCorrection::Top => covering.iter().max_by(|g, k| height(g, mid).total_cmp(&height(k, mid))).copied(),
            OverhangCorrection::Bottom => covering.iter().min_by(|g, k| height(g, mid).total_cmp(&height(k, mid))).copied(),
        };
        let Some(g) = winner else { continue };
        let (ha, hb) = (height(g, a), height(g, b));
        if prev_end.is_none_or(|e| (e - a).abs() > 1e-9) {
            push(&mut line, a, ha, named(a, ha));
        } else if line.last().is_some_and(|&(_, py, _)| (py - ha).abs() > 1e-9) {
            // A jump from the last sheet: move this sheet's end in plan, so
            // the two points do not share a plan position. It is the placed
            // point there, moved, so it keeps that point's name.
            push(&mut line, a + OVERHANG_NUDGE.min((b - a) / 2.0), ha, named(a, ha));
        }
        push(&mut line, b, hb, named(b, hb));
        prev_end = Some(b);
    }
    line
}

/// The plan point at offset `x` along a section: the placed point there
/// when there is one, otherwise interpolated between two placed points (a
/// section's points all lie on its section line, so the interpolation holds
/// for the offsets between them, the nudged ones too).
fn world_at_offset(s: &CorridorSection, x: f64) -> Option<Point> {
    for (i, p) in s.placed.points.iter().enumerate() {
        if (p.1 - x).abs() <= 1e-9 {
            return s.world.get(i).map(|w| w.0);
        }
    }
    let pair = (0..s.placed.points.len())
        .flat_map(|i| (0..i).map(move |j| (j, i)))
        .find(|&(i, j)| (s.placed.points[i].1 - s.placed.points[j].1).abs() > 1e-9)?;
    let (i, j) = pair;
    let (xi, xj) = (s.placed.points[i].1, s.placed.points[j].1);
    let (wi, wj) = (*s.world.get(i)?, *s.world.get(j)?);
    let t = (x - xi) / (xj - xi);
    Some(Point::new(wi.0.n + t * (wj.0.n - wi.0.n), wi.0.e + t * (wj.0.e - wi.0.e)))
}

/// One corridor surface per link code, in [`link_codes`] order; a code
/// with too few points comes back as its error.
pub fn code_surfaces(sections: &[CorridorSection]) -> Vec<(String, Result<crate::surface::Tin>)> {
    link_codes(sections).into_iter().map(|code| (code.clone(), code_surface(sections, &code))).collect()
}

/// The corridor's top as a TIN (Civil 3D's corridor surface from its
/// feature lines): every feature line is a breakline, and the surface is
/// clipped to the outermost points of each section.
pub fn surface(sections: &[CorridorSection]) -> Result<crate::surface::Tin> {
    code_surface(sections, TOP_CODE)
}

/// One station of a quantity takeoff: per material (in `Quantities::materials`
/// order) the section area, the volume since the previous station (average
/// end area) and the running total.
#[derive(Debug, Clone, PartialEq)]
pub struct QuantityRow {
    pub station: f64,
    pub area: Vec<f64>,
    pub volume: Vec<f64>,
    pub cumulative: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quantities {
    pub materials: Vec<String>,
    pub rows: Vec<QuantityRow>,
}

/// Civil 3D's material volumes: shape areas per material at each station,
/// volumes by average end area. A material missing at a station counts as
/// zero area there.
pub fn quantities(sections: &[(f64, Vec<(String, f64)>)]) -> Quantities {
    let mut materials: Vec<String> = Vec::new();
    for (_, areas) in sections {
        for (m, _) in areas {
            if !materials.contains(m) {
                materials.push(m.clone());
            }
        }
    }
    let mut rows: Vec<QuantityRow> = Vec::new();
    for (station, areas) in sections {
        let area: Vec<f64> = materials.iter().map(|m| areas.iter().filter(|a| &a.0 == m).map(|a| a.1).sum()).collect();
        let (volume, cumulative) = match rows.last() {
            Some(p) => {
                let l = station - p.station;
                let v: Vec<f64> = area.iter().zip(&p.area).map(|(a, b)| (a + b) / 2.0 * l).collect();
                let c = v.iter().zip(&p.cumulative).map(|(v, c)| v + c).collect();
                (v, c)
            }
            None => (vec![0.0; materials.len()], vec![0.0; materials.len()]),
        };
        rows.push(QuantityRow { station: *station, area, volume, cumulative });
    }
    Quantities { materials, rows }
}

/// One corridor point picked for a COGO point (Civil 3D's Corridor Points).
#[derive(Debug, Clone, PartialEq)]
pub struct CodePoint {
    pub station: f64,
    /// The assembly point's name (its code).
    pub code: String,
    pub point: Point,
    pub z: f64,
}

/// The placed points of `sections` whose code is in `codes` (any case;
/// `None` takes every code), at stations from `from` to `to` (inclusive,
/// 1 mm tolerance; either open), in station order then left to right as
/// the assembly lists them. A code that no section has is an error listing
/// the codes there are, as is finding no points at all.
pub fn corridor_points(sections: &[CorridorSection], codes: Option<&[String]>, from: Option<f64>, to: Option<f64>) -> Result<Vec<CodePoint>> {
    let mut known: Vec<&str> = Vec::new();
    for s in sections {
        for n in s.placed.points.iter().map(|p| &p.0).chain(s.placed.also.iter().map(|a| &a.0)) {
            if !known.contains(&n.as_str()) {
                known.push(n);
            }
        }
    }
    if let Some(codes) = codes {
        if codes.is_empty() {
            return err("No codes given");
        }
        let missing: Vec<&str> = codes.iter().filter(|c| !known.iter().any(|k| k.eq_ignore_ascii_case(c))).map(String::as_str).collect();
        if !missing.is_empty() {
            let have = if known.is_empty() { "none".to_owned() } else { known.join(", ") };
            return err(format!("No code {} in the corridor (codes: {have})", missing.join(", ")));
        }
    }
    let tol = 1e-3;
    let mut out = Vec::new();
    for s in sections {
        if from.is_some_and(|f| s.station < f - tol) || to.is_some_and(|t| s.station > t + tol) {
            continue;
        }
        for ((n, _, _), &(pt, z)) in s.placed.points.iter().zip(&s.world) {
            // A point with several codes is picked by each of them.
            let names = std::iter::once(n).chain(s.placed.also.iter().filter(|a| &a.1 == n).map(|a| &a.0));
            for name in names {
                if codes.is_none_or(|c| c.iter().any(|c| c.eq_ignore_ascii_case(name))) {
                    out.push(CodePoint { station: s.station, code: name.clone(), point: pt, z });
                }
            }
        }
    }
    if out.is_empty() {
        let mm = |x: f64| format!("{}", (x * 1000.0).round() / 1000.0);
        let range = match (from, to) {
            (None, None) => String::new(),
            (f, t) => format!(" from {} to {}", f.map(mm).unwrap_or("the start".into()), t.map(mm).unwrap_or("the end".into())),
        };
        let built = match (sections.first(), sections.last()) {
            (Some(a), Some(b)) => format!(" (sections run from {} to {})", mm(a.station), mm(b.station)),
            _ => String::new(),
        };
        return err(format!("No corridor points with those codes{range}{built}"));
    }
    Ok(out)
}
