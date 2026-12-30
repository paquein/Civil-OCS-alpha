// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing a point's rule by hand (the composer's Properties window): the
//! rule kinds with their fields, and switching a point to another kind or
//! another start point while it stays where it is drawn, as nearly as the
//! new rule allows. The rules themselves are Road's (Hakan Seven's FreeCAD
//! Road workbench); see `corridor.rs` for their formulas.

use super::{IntersectLine, ParamValue, RuleTemplate, Subassembly, MERGE_TOLERANCE};
use crate::corridor::ORIGIN;
use crate::{err, Result};

/// A rule's kind, without its values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    DeltaXY,
    WidthSlope,
    Depth,
    DeltaXSlope,
    DeltaYSlope,
    DeltaXAngle,
    DeltaYAngle,
    DistanceAngle,
    DeltaXOnSurface,
    SlopeToSurface,
    SideSlope,
    Intersection,
}

impl RuleKind {
    /// Every kind, in the order a picker lists them.
    pub const ALL: [Self; 12] = [
        Self::DeltaXY,
        Self::WidthSlope,
        Self::Depth,
        Self::DeltaXSlope,
        Self::DeltaYSlope,
        Self::DeltaXAngle,
        Self::DeltaYAngle,
        Self::DistanceAngle,
        Self::DeltaXOnSurface,
        Self::SlopeToSurface,
        Self::SideSlope,
        Self::Intersection,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::DeltaXY => "ΔX and ΔY",
            Self::WidthSlope => "Width and slope",
            Self::Depth => "Depth (vertical)",
            Self::DeltaXSlope => "ΔX and slope",
            Self::DeltaYSlope => "ΔY and slope",
            Self::DeltaXAngle => "ΔX and angle",
            Self::DeltaYAngle => "ΔY and angle",
            Self::DistanceAngle => "Distance and angle",
            Self::DeltaXOnSurface => "ΔX on the surface",
            Self::SlopeToSurface => "Daylight to surface",
            Self::SideSlope => "Side slope to surface",
            Self::Intersection => "Intersection of two lines",
        }
    }

    /// The kind's fields, in the order of [`RuleTemplate::values`]. Lengths
    /// are metres, slopes percent, angles degrees, and a side slope's
    /// slopes are ratios (`2` is 2:1).
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            Self::DeltaXY => &["ΔX", "ΔY"],
            Self::WidthSlope => &["Width", "Slope %"],
            Self::Depth => &["Depth"],
            Self::DeltaXSlope => &["ΔX", "Slope %"],
            Self::DeltaYSlope => &["ΔY", "Slope %"],
            Self::DeltaXAngle => &["ΔX", "Angle °"],
            Self::DeltaYAngle => &["ΔY", "Angle °"],
            Self::DistanceAngle => &["Distance", "Angle °"],
            Self::DeltaXOnSurface => &["ΔX"],
            Self::SlopeToSurface => &["Cut %", "Fill %"],
            Self::SideSlope => &["Cut :1", "Fill :1", "Max width", "Ditch width", "Ditch depth", "Foreslope :1"],
            // Each line's slope or angle; a line through two points has
            // none, so a rule may have fewer values (see `values`).
            Self::Intersection => &["Line 1", "Line 2"],
        }
    }

    /// Whether the ground places the point (it has no fixed place in the
    /// piece's own drawing).
    pub fn needs_ground(self) -> bool {
        matches!(self, Self::DeltaXOnSurface | Self::SlopeToSurface | Self::SideSlope)
    }
}

fn n(v: f64) -> ParamValue {
    // Drop the float noise of a subtraction of placed coordinates.
    let v = (v * 1e9).round() / 1e9;
    ParamValue::Number(if v == 0.0 { 0.0 } else { v })
}

impl RuleTemplate {
    pub fn kind(&self) -> RuleKind {
        match self {
            Self::DeltaXY { .. } => RuleKind::DeltaXY,
            Self::DeltaXAngle { .. } => RuleKind::DeltaXAngle,
            Self::DeltaYAngle { .. } => RuleKind::DeltaYAngle,
            Self::DeltaXSlope { .. } => RuleKind::DeltaXSlope,
            Self::DeltaYSlope { .. } => RuleKind::DeltaYSlope,
            Self::DeltaXOnSurface { .. } => RuleKind::DeltaXOnSurface,
            Self::SlopeToSurface { .. } => RuleKind::SlopeToSurface,
            Self::DistanceAngle { .. } => RuleKind::DistanceAngle,
            Self::Depth { .. } => RuleKind::Depth,
            Self::WidthSlope { .. } => RuleKind::WidthSlope,
            Self::SideSlope { .. } => RuleKind::SideSlope,
            Self::Intersection { .. } => RuleKind::Intersection,
        }
    }

    /// The rule's values, in the order of [`RuleKind::fields`].
    pub fn values(&self) -> Vec<&ParamValue> {
        match self {
            Self::DeltaXY { dx, dy } => vec![dx, dy],
            Self::DeltaXAngle { dx, angle } => vec![dx, angle],
            Self::DeltaYAngle { dy, angle } => vec![dy, angle],
            Self::DeltaXSlope { dx, slope } => vec![dx, slope],
            Self::DeltaYSlope { dy, slope } => vec![dy, slope],
            Self::DeltaXOnSurface { dx } => vec![dx],
            Self::SlopeToSurface { cut, fill } => vec![cut, fill],
            Self::DistanceAngle { distance, angle } => vec![distance, angle],
            Self::Depth { depth } => vec![depth],
            Self::WidthSlope { width, slope } => vec![width, slope],
            Self::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => {
                vec![cut, fill, max_width, ditch_width, ditch_depth, foreslope]
            }
            Self::Intersection { a, b } => [a.value(), b.value()].into_iter().flatten().collect(),
        }
    }

    /// [`Self::values`], to change in place.
    pub fn values_mut(&mut self) -> Vec<&mut ParamValue> {
        match self {
            Self::DeltaXY { dx, dy } => vec![dx, dy],
            Self::DeltaXAngle { dx, angle } => vec![dx, angle],
            Self::DeltaYAngle { dy, angle } => vec![dy, angle],
            Self::DeltaXSlope { dx, slope } => vec![dx, slope],
            Self::DeltaYSlope { dy, slope } => vec![dy, slope],
            Self::DeltaXOnSurface { dx } => vec![dx],
            Self::SlopeToSurface { cut, fill } => vec![cut, fill],
            Self::DistanceAngle { distance, angle } => vec![distance, angle],
            Self::Depth { depth } => vec![depth],
            Self::WidthSlope { width, slope } => vec![width, slope],
            Self::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => {
                vec![cut, fill, max_width, ditch_width, ditch_depth, foreslope]
            }
            Self::Intersection { a, b } => {
                let mut out = Vec::new();
                for line in [a, b] {
                    match line {
                        IntersectLine::Slope { slope: v, .. } | IntersectLine::Angle { angle: v, .. } => out.push(v),
                        IntersectLine::Points { .. } => {}
                    }
                }
                out
            }
        }
    }

    /// The rule of `kind` with `values` in the order of
    /// [`RuleKind::fields`]; `None` when their count is not the kind's.
    /// An Intersection is never made here (its lines name points): use
    /// [`Self::with_values`] on one.
    pub fn from_values(kind: RuleKind, values: Vec<ParamValue>) -> Option<Self> {
        if kind == RuleKind::Intersection || values.len() != kind.fields().len() {
            return None;
        }
        let mut v = values.into_iter();
        let mut next = || v.next().expect("the count was checked");
        Some(match kind {
            RuleKind::DeltaXY => Self::DeltaXY { dx: next(), dy: next() },
            RuleKind::WidthSlope => Self::WidthSlope { width: next(), slope: next() },
            RuleKind::Depth => Self::Depth { depth: next() },
            RuleKind::DeltaXSlope => Self::DeltaXSlope { dx: next(), slope: next() },
            RuleKind::DeltaYSlope => Self::DeltaYSlope { dy: next(), slope: next() },
            RuleKind::DeltaXAngle => Self::DeltaXAngle { dx: next(), angle: next() },
            RuleKind::DeltaYAngle => Self::DeltaYAngle { dy: next(), angle: next() },
            RuleKind::DistanceAngle => Self::DistanceAngle { distance: next(), angle: next() },
            RuleKind::DeltaXOnSurface => Self::DeltaXOnSurface { dx: next() },
            RuleKind::SlopeToSurface => Self::SlopeToSurface { cut: next(), fill: next() },
            RuleKind::SideSlope => Self::SideSlope {
                cut: next(),
                fill: next(),
                max_width: next(),
                ditch_width: next(),
                ditch_depth: next(),
                foreslope: next(),
            },
            RuleKind::Intersection => unreachable!("refused above"),
        })
    }

    /// A rule of `kind` with plain starting values, for a point that has no
    /// place to keep. An Intersection's lines go through the origin, level
    /// and plumb: it meets there.
    pub fn default_for(kind: RuleKind) -> Self {
        if kind == RuleKind::Intersection {
            return Self::Intersection {
                a: IntersectLine::Slope { point: ORIGIN.to_owned(), slope: ParamValue::Number(0.0) },
                b: IntersectLine::Angle { point: ORIGIN.to_owned(), angle: ParamValue::Number(90.0) },
            };
        }
        let values: &[f64] = match kind {
            RuleKind::DeltaXY
            | RuleKind::WidthSlope
            | RuleKind::DeltaXSlope
            | RuleKind::DeltaXAngle
            | RuleKind::DistanceAngle => &[1.0, 0.0],
            RuleKind::Depth | RuleKind::DeltaXOnSurface => &[1.0],
            RuleKind::DeltaYSlope => &[1.0, 100.0],
            RuleKind::DeltaYAngle => &[1.0, 90.0],
            RuleKind::SlopeToSurface => &[50.0, 50.0],
            RuleKind::SideSlope => &[2.0, 2.0, 30.0, 0.0, 0.0, 4.0],
            RuleKind::Intersection => unreachable!("returned above"),
        };
        Self::from_values(kind, values.iter().map(|v| ParamValue::Number(*v)).collect()).expect("each kind's own count")
    }

    /// The rule of `kind` that places a point `dx` outwards and `dy` up from
    /// its start, with plain numbers. `None` when the kind cannot place a
    /// point there (a depth with a `dx`, a width of 0, a rule the ground
    /// places); [`Self::nearest_for_offset`] gives the nearest one then.
    pub fn for_offset(kind: RuleKind, dx: f64, dy: f64) -> Option<Self> {
        let (flat, level) = (dx.abs() <= MERGE_TOLERANCE, dy.abs() <= MERGE_TOLERANCE);
        // Road's angle rules take the angle in 0..360 and an unsigned
        // length along the axis.
        let angle = dy.atan2(dx).to_degrees().rem_euclid(360.0);
        Some(match kind {
            RuleKind::DeltaXY => Self::DeltaXY { dx: n(dx), dy: n(dy) },
            RuleKind::WidthSlope if !flat => Self::WidthSlope { width: n(dx), slope: n(dy / dx * 100.0) },
            RuleKind::DeltaXSlope if !flat => Self::DeltaXSlope { dx: n(dx), slope: n(dy / dx * 100.0) },
            RuleKind::Depth if flat && !level => Self::Depth { depth: n(-dy) },
            RuleKind::DeltaYSlope if !flat && !level => Self::DeltaYSlope { dy: n(dy), slope: n(dy / dx * 100.0) },
            RuleKind::DeltaXAngle if !flat => Self::DeltaXAngle { dx: n(dx.abs()), angle: n(angle) },
            RuleKind::DeltaYAngle if !level => Self::DeltaYAngle { dy: n(dy.abs()), angle: n(angle) },
            RuleKind::DistanceAngle => Self::DistanceAngle { distance: n(dx.hypot(dy)), angle: n(angle) },
            _ => return None,
        })
    }

    /// As [`Self::for_offset`], never refusing: where the kind cannot place
    /// the point at the offset, the nearest it can (a depth keeps the drop
    /// and loses the `dx`), else the kind's starting values.
    pub fn nearest_for_offset(kind: RuleKind, dx: f64, dy: f64) -> Self {
        Self::for_offset(kind, dx, dy)
            .or_else(|| (kind == RuleKind::Depth).then(|| Self::for_offset(kind, 0.0, dy)).flatten())
            .unwrap_or_else(|| Self::default_for(kind))
    }
}

/// A point's rule after a switch of kind or of start point.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleSwitch {
    pub rule: RuleTemplate,
    /// How far the point moved, in metres (0 when the rule holds its
    /// place); `None` when it had or has no fixed place (the ground places
    /// it).
    pub moved: Option<f64>,
    /// The Subassembly Parameters the old rule followed and the new one no
    /// longer does: their values became numbers.
    pub unbound: Vec<String>,
}

/// The Subassembly Parameters a rule's values name.
fn names(rule: &RuleTemplate) -> Vec<String> {
    rule.values()
        .into_iter()
        .filter_map(|v| match v {
            ParamValue::Name(text) if text.trim().parse::<f64>().is_err() => {
                Some(text.trim().trim_start_matches(['-', '+']).to_owned())
            }
            _ => None,
        })
        .collect()
}

impl Subassembly {
    /// The rule that keeps `point` where the bones place it, as `kind`. Any
    /// switch is allowed: where the kind cannot hold the place, the nearest
    /// values are used and [`RuleSwitch::moved`] says how far the point
    /// went. Values that followed a Subassembly Parameter become numbers.
    pub fn rule_as(&self, point: &str, kind: RuleKind) -> Result<RuleSwitch> {
        let index = self.point_index(point)?;
        let old = &self.points[index];
        if old.rule.kind() == kind {
            return Ok(RuleSwitch { rule: old.rule.clone(), moved: Some(0.0), unbound: Vec::new() });
        }
        // To an Intersection: two lines through the point's place, one of
        // them from its start.
        if kind == RuleKind::Intersection {
            let rule = self.intersection_through(index, old.from.as_deref()).unwrap_or_else(|| RuleTemplate::default_for(kind));
            return self.switched(index, old.from.clone(), rule);
        }
        let rule = match self.placed_offset(index, old.from.as_deref()) {
            Some((dx, dy)) => RuleTemplate::nearest_for_offset(kind, dx, dy),
            None => RuleTemplate::default_for(kind),
        };
        self.switched(index, old.from.clone(), rule)
    }

    /// The rule that keeps `point` where it is when it starts from `from`
    /// (`None`: the origin) instead: the same kind with new numbers. A value
    /// that still equals the Subassembly Parameter it followed keeps
    /// following it.
    pub fn rule_from(&self, point: &str, from: Option<&str>) -> Result<RuleSwitch> {
        let index = self.point_index(point)?;
        let old = &self.points[index];
        // An Intersection is placed by its lines, not its start.
        if old.rule.kind() == RuleKind::Intersection {
            return self.switched(index, from.map(str::to_owned), old.rule.clone());
        }
        let Some((dx, dy)) = self.placed_offset(index, from) else {
            return err(format!("Point '{point}' or its new start has no fixed place without a ground"));
        };
        let mut rule = RuleTemplate::nearest_for_offset(old.rule.kind(), dx, dy);
        // Keep the names whose values did not change (a slope, usually).
        if let Ok(parameters) = self.parameters_by_name(&[]) {
            let kept: Vec<ParamValue> = rule
                .values()
                .into_iter()
                .zip(old.rule.values())
                .map(|(new, was)| match (new, was.value(&parameters, point)) {
                    (ParamValue::Number(v), Ok(w)) if (v - w).abs() <= 1e-9 => was.clone(),
                    _ => new.clone(),
                })
                .collect();
            rule = rule.with_values(kept).expect("the same kind");
        }
        self.switched(index, from.map(str::to_owned), rule)
    }

    fn point_index(&self, point: &str) -> Result<usize> {
        match self.points.iter().position(|p| p.name == point) {
            Some(index) => Ok(index),
            None => err(format!("Subassembly '{}' has no point '{point}'", self.name)),
        }
    }

    /// The point's displacement from `from` as its rule would give it
    /// (before `reverse`), from where the bones place both.
    fn placed_offset(&self, index: usize, from: Option<&str>) -> Option<(f64, f64)> {
        let bones = self.bones().ok()?;
        let point = &self.points[index];
        let (x, y) = bones.get(&point.name)?;
        let (x0, y0) = bones.get(from.unwrap_or(ORIGIN))?;
        let rev = if point.reverse { -1.0 } else { 1.0 };
        Some(((x - x0) * rev, (y - y0) * rev))
    }

    /// What putting `rule` and `from` on the point does to it.
    fn switched(&self, index: usize, from: Option<String>, rule: RuleTemplate) -> Result<RuleSwitch> {
        let old = &self.points[index];
        let name = old.name.clone();
        let still = names(&rule);
        let mut unbound: Vec<String> = Vec::new();
        for was in names(&old.rule) {
            if !still.contains(&was) && !unbound.contains(&was) {
                unbound.push(was);
            }
        }
        let before = self.bones().ok().and_then(|bones| bones.get(&name));
        let mut changed = self.clone();
        changed.points[index].rule = rule.clone();
        changed.points[index].from = from;
        let after = changed.bones()?.get(&name);
        let moved = match (before, after) {
            (Some(a), Some(b)) => {
                let d = (a.0 - b.0).hypot(a.1 - b.1);
                Some(if d <= 1e-9 { 0.0 } else { d })
            }
            _ => None,
        };
        Ok(RuleSwitch { rule, moved, unbound })
    }
}
