// SPDX-License-Identifier: LGPL-2.1-or-later
//! Subassemblies ("pieces") and the assemblies that stack them.
//!
//! A subassembly is a reusable cross-section component: the composer's
//! Subassembly window draws it with CAD tools, and the file keeps both the
//! drawing ([`Entity`], the drawn lines, polylines, arcs and circles) and
//! the bones derived from it: points placed from one another by a
//! [`RuleTemplate`], links between them, and codes. Curves are turned into
//! straight segments when the bones are made ([`DEFAULT_CURVE_SEGMENTS`]
//! per curve, adjustable per entity), because a corridor section is
//! straight-line work.
//!
//! Each drawn segment becomes one of the user's two auto-detected rules: a
//! vertical segment is a [`RuleTemplate::Depth`] (positive downwards), and
//! every other segment is a [`RuleTemplate::WidthSlope`] (horizontal width
//! and slope in percent). Any point's rule can be changed afterwards. A
//! rule value may be a number or a named number; a named number may carry a
//! sign (`"-AX"`), as Civil 3D's PKT files write them. A rule value is never
//! an expression. A named number's own value may be a number or an
//! arithmetic expression over the piece's other named numbers
//! ([`ParameterValue`], RP5 part 1), worked out when the piece resolves; a
//! cycle, an unknown name or a result that is not finite is refused, naming
//! the parameter.
//!
//! **Codes (the agreed Q4/Q5 answers).** Points pick their codes from the
//! shared P-code library ([`PCodeLibrary`], `codes.json` in the library
//! folder): `EOP`, `CL`, `LOG_TOP`, and any the user adds; a code is never
//! typed free. The code names the feature line, and the side the piece is
//! assigned on in an assembly makes it `EOP_L` or `EOP_R` (Mirror swaps
//! it); a code with no side, such as the centreline's `CL`, takes no
//! suffix. A second use on the same side gets a number (`EOP_R2`). A point
//! can be ticked to name its line by its own point name instead of a code
//! ([`PointTemplate::line_by_name`]). A point with no code, or a code the
//! library does not hold, is a warning listed at Save, never a refusal
//! ([`Subassembly::code_warnings`], #1489). A link picks its code from the
//! same library: `TOP`, `DATUM` or the user's own, each naming a corridor
//! surface (Q5); a link may stay with no code, in no surface and no
//! warning. A point on no `TOP` link (and on at least one link) is `below`
//! in the corridor's terms: out of the finished top surface, like a
//! pavement bottom. A shape's code is its
//! quantity material.
//!
//! **Generic targets.** A piece declares target slots without naming an
//! actual alignment, profile or surface: [`TargetKind::Offset`] ("this point
//! follows a line for its offset"), [`TargetKind::Elevation`] ("… for its
//! elevation") or [`TargetKind::Surface`] (a daylight finds the ground). The
//! corridor window binds a real line per station range later. A point names
//! the slot it uses; the slot's kind must fit the point's rule. A point may
//! use an offset and an elevation slot together ([`PointTemplate::target`]
//! and [`PointTemplate::elevation_target`]), as Civil 3D's PKT points do
//! when a width follows a line and the elevation follows a profile.
//!
//! **Cut or fill.** A point or link may be marked [`Mark::CutOnly`] or
//! [`Mark::FillOnly`] (Civil 3D's cut/fill conditions). The mark is kept in
//! the file, and the corridor's placement honours it: see
//! [`Mark`] and `Component::link_marks`.
//!
//! **Logic.** A version 3 file may carry a `logic` block ([`Logic`]): points
//! placed only where a condition holds. A file with logic this build does
//! not understand is refused with a message, never ignored: `null` or an
//! empty object/array counts as no logic. Version 2 files load unchanged.
//!
//! **Assembly file (version 1).** [`AssemblyFile`] stacks pieces from the
//! centreline: each [`Piece`] names a subassembly, the side it is assigned
//! to ([`Piece::side`], or the subassembly's own side when absent), the
//! point it attaches to (a feature-line name already placed, or `Origin`),
//! values for that piece's named numbers, and [`Piece::mirror`], which
//! places a mirrored copy on the other side (attached to the mirrored copy
//! of its attach point
//! when that copy exists, so marking every piece on a side mirrors the whole
//! side). Both files resolve to the same [`Assembly`] the corridor already
//! places: sections, quantities and feature lines keep working.
//!
//! ```json
//! {
//!   "version": 2,
//!   "name": "Lane",
//!   "side": "Right",
//!   "parameters": [{ "name": "Width", "value": 3.5 }],
//!   "targets": [{ "name": "Edge", "kind": "offset" }],
//!   "geometry": [
//!     { "type": "Polyline", "vertices": [[0.0, 0.0], [3.5, 0.0], [3.5, -0.07]] }
//!   ],
//!   "points": [
//!     { "name": "P1", "code": "ETW", "rule": { "type": "WidthSlope", "width": "Width", "slope": -2.0 } },
//!     { "name": "P2", "code": "ETWB", "from": "P1", "mark": "cut_only",
//!       "rule": { "type": "Depth", "depth": 0.07 } },
//!     { "name": "P3", "from": "P1", "line_by_name": true,
//!       "rule": { "type": "WidthSlope", "width": 0.5, "slope": -10.0 } }
//!   ],
//!   "links": [
//!     { "from": "Origin", "to": "P1", "code": "Top" },
//!     { "from": "P1", "to": "P2", "code": "Datum" }
//!   ],
//!   "shapes": [{ "name": "Pave", "code": "Pavement", "points": ["Origin", "P1", "P2"] }]
//! }
//! ```
//!
//! The shared library beside the subassembly files:
//!
//! ```json
//! {
//!   "version": 1,
//!   "points": [
//!     { "name": "EOP", "side": true },
//!     { "name": "CL", "side": false },
//!     { "name": "LOG_TOP", "side": true }
//!   ],
//!   "links": ["TOP", "DATUM"]
//! }
//! ```
//!
//! Road's Component Designer (`modules/component_designer`) is a node graph;
//! this follows the Land Desktop way the user chose instead. The component
//! model is Road's `freecad/road/objects/component*.py`, as in
//! [`crate::corridor`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::corridor::{Assembly, Component, ComponentPoint, Condition, Rule, Shape, Side, ORIGIN, POINT_ATTRIBUTES};
use crate::{err, Result};

mod assembly_edit;
mod clip_edit;
mod condition_edit;
mod intersect;
mod param_type;
mod point_edit;
mod rule_edit;
mod shape_edit;
mod value_expr;
pub use assembly_edit::{AssemblyEdit, HandleKind, ParamHandle, PieceGeometry, PieceNames, PiecePoint, Unmatched};
pub use clip_edit::{Clip, ClipPoint, SelectionEdit};
pub use intersect::{IntersectLine, LineBy};
pub use param_type::{yes_no_word, NumberUnit, ParamType, SideValue};
pub use condition_edit::{condition_rows, condition_text, CmpOp, ConditionReading, ConditionRow, Join, ReadingKind};
pub use shape_edit::{point_in_polygon, polygon_area, triangulate, Measure, PointMove};
pub use value_expr::check_value_syntax;
pub use point_edit::{parameter_like, parameter_named, PointEdit};
pub use rule_edit::{RuleKind, RuleSwitch};

/// The subassembly file format this build reads and writes.
pub const VERSION: u32 = 2;

/// The subassembly file version that carries a `logic` block (see
/// [`Logic`]). A file without logic stays version [`VERSION`] and a build
/// reads both; [`Subassembly::set_logic`] moves a file to this version.
pub const LOGIC_VERSION: u32 = 3;

/// The version of the `logic` block itself.
pub const LOGIC_BLOCK_VERSION: u32 = 1;

/// The assembly file format this build reads and writes.
pub const ASSEMBLY_VERSION: u32 = 1;

/// The P-code library file format this build reads and writes.
pub const CODES_VERSION: u32 = 1;

/// The warning the composer shows when points have no usable P-code (the
/// user's words, #1482). It never blocks saving or use in an assembly.
pub const CODE_WARNING: &str = "Without proper P-codes, feature lines may not work properly.";

/// The starter link code for the finished top surface; a point on no link
/// with this code (and on at least one link) is `below` it.
pub const TOP_LINK: &str = crate::corridor::TOP_CODE;

/// The starter link code for the datum (subgrade) surface.
pub const DATUM_LINK: &str = crate::corridor::DATUM_CODE;

/// Vertices this close (in metres) are the same point when geometry is
/// converted, and a vertex this close to the origin is `Origin`.
pub const MERGE_TOLERANCE: f64 = 1e-6;

/// Straight segments a curve is turned into unless its entity says more.
pub const DEFAULT_CURVE_SEGMENTS: u32 = 8;

/// The most segments one curve may ask for.
pub const MAX_CURVE_SEGMENTS: u32 = 1000;

fn default_segments() -> u32 {
    DEFAULT_CURVE_SEGMENTS
}

/// A rule value: a number, the name of a named number, possibly signed
/// (`"Width"`, `"-AX"`; any case), or an expression over them and over
/// earlier points (`"Width-0.1"`, `"P4.Y - 0.13"`; see `value_expr.rs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    Number(f64),
    Name(String),
}

impl ParamValue {
    /// The number this value stands for.
    fn value(&self, parameters: &HashMap<&str, f64>, point: &str) -> Result<f64> {
        match self {
            Self::Number(v) => {
                if v.is_finite() {
                    Ok(*v)
                } else {
                    err(format!("Point '{point}' has a value that is not a finite number"))
                }
            }
            Self::Name(text) => {
                let text = text.trim();
                if let Ok(v) = text.parse::<f64>() {
                    return if v.is_finite() {
                        Ok(v)
                    } else {
                        err(format!("Point '{point}' has the value '{text}', which is not a finite number"))
                    };
                }
                let (sign, name) = match text.strip_prefix('-') {
                    Some(rest) => (-1.0, rest),
                    None => (1.0, text.strip_prefix('+').unwrap_or(text)),
                };
                let plain = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.');
                if plain {
                    if let Some(v) = value_expr::parameter_value(parameters, name) {
                        return Ok(sign * v);
                    }
                    if !name.contains('.') {
                        return err(format!("Point '{point}' uses parameter '{name}', which is not defined"));
                    }
                }
                // An expression over the parameters. One that reads points
                // is worked out at each section instead (`resolve_rule`).
                let lookup = |used: &str, _depth: usize| value_expr::parameter_value(parameters, used);
                crate::pkt::expr::evaluate(text, 0, &lookup).map_err(|e| crate::Error(format!("Point '{point}', value '{text}': {}", e.0)))
            }
        }
    }
}

/// A named value the composer can change (the user's "Width=3.5"), of one
/// of Civil 3D Subassembly Composer's input types (`param_type.rs`).
///
/// `type` is written only when it is not a Number, and `unit` and
/// `choices` only when set, so old files (`{ "name", "value" }`) load and
/// write unchanged. An assembly piece's values and a corridor region's
/// overrides carry only the name and value: the subassembly's definition
/// says how the value reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub name: String,
    #[serde(rename = "type", default, skip_serializing_if = "ParamType::is_number")]
    pub kind: ParamType,
    /// What a Number measures; a label only (a slope stays in %).
    #[serde(default, skip_serializing_if = "NumberUnit::is_none")]
    pub unit: NumberUnit,
    /// A Choice's values, in order; its value is one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    /// A number, or an expression over the piece's other named numbers; a
    /// Yes/No is `true`/`false`; a Text, Choice or Side is its text.
    pub value: ParameterValue,
}

/// A named number's value: a number, or an arithmetic expression over the
/// piece's other named numbers (`"Width*2"`, `"-(Width+0.5)"`), read by
/// the pkt expression reader (`crate::pkt::expr`) when the piece resolves.
/// The names may come in any order in the file; a cycle, an unknown name or
/// a result that is not finite is refused when the piece resolves, naming
/// the parameter. Old files store plain numbers and load unchanged.
///
/// The expression grammar is the PKT one: `+ - * /`, parentheses and
/// unary signs over numbers and names of ASCII letters, digits and `_`
/// (a name may start with a letter or `_`). A parameter whose name has any
/// other character (`.` and non-ASCII letters are allowed by the window)
/// can still be used as a rule value, but cannot be named by an expression.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParameterValue {
    Number(f64),
    /// An expression, or the text of a Text, Choice or Side parameter.
    Expression(String),
    /// A Yes/No parameter's value.
    Bool(bool),
}

impl From<f64> for ParameterValue {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

impl From<bool> for ParameterValue {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<&str> for ParameterValue {
    fn from(v: &str) -> Self {
        Self::Expression(v.to_owned())
    }
}

impl From<String> for ParameterValue {
    fn from(v: String) -> Self {
        Self::Expression(v)
    }
}

impl ParameterValue {
    /// The plain number, when the value is one rather than an expression.
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(*v),
            Self::Expression(_) | Self::Bool(_) => None,
        }
    }

    /// Whether the value names `name`: an expression names it as a whole
    /// parameter word, exactly as the resolver matches names (case
    /// matters); a number never does.
    pub fn uses(&self, name: &str) -> bool {
        match self {
            Self::Number(_) | Self::Bool(_) => false,
            Self::Expression(text) => crate::pkt::expr::names(text).iter().any(|(_, word)| *word == name),
        }
    }

    /// Rewrite whole-word uses of `old` to `new` in an expression, as the
    /// resolver reads names: `Width * 2` follows, `WidthExtra` does not,
    /// and `width` is another name. A number is unchanged. Callers refuse a
    /// rename when [`expression_name`] cannot write `new`.
    pub fn follow_rename(&mut self, old: &str, new: &str) {
        let Self::Expression(text) = self else { return };
        let mut updated = String::with_capacity(text.len());
        let mut last = 0;
        for (range, word) in crate::pkt::expr::names(text) {
            if word == old {
                updated.push_str(&text[last..range.start]);
                updated.push_str(new);
                last = range.end;
            }
        }
        updated.push_str(&text[last..]);
        if updated != *text {
            *text = updated;
        }
    }
}

/// Whether a rule can write `name` as a parameter name: an ASCII letter or
/// `_`, then ASCII letters, digits and `_`, and not one of the words the
/// expression reader reads as logic (`and`, `or`, `not`), which it never
/// reads back as a name. A Subassembly Parameter with any other character in
/// its name can still be a rule value, but an expression cannot name it.
pub fn expression_name(name: &str) -> bool {
    if matches!(name, "and" | "or" | "not") {
        return false;
    }
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(c) if c.is_ascii_alphabetic() || c == b'_' => {}
        _ => return false,
    }
    bytes.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

impl std::fmt::Display for ParameterValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(v) => write!(f, "{v}"),
            Self::Expression(text) => f.write_str(text),
            Self::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// A point's rule with parameter-capable values. [`Self::Depth`] and
/// [`Self::WidthSlope`] are the two the composer detects from drawn
/// geometry; the rest are Road's rules, for PKT import and for editing a
/// point by hand.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum RuleTemplate {
    DeltaXY { dx: ParamValue, dy: ParamValue },
    DeltaXAngle { dx: ParamValue, angle: ParamValue },
    DeltaYAngle { dy: ParamValue, angle: ParamValue },
    DeltaXSlope { dx: ParamValue, slope: ParamValue },
    DeltaYSlope { dy: ParamValue, slope: ParamValue },
    DeltaXOnSurface { dx: ParamValue },
    SlopeToSurface { cut: ParamValue, fill: ParamValue },
    DistanceAngle { distance: ParamValue, angle: ParamValue },
    /// A vertical segment: `depth` metres straight down (negative is up).
    Depth { depth: ParamValue },
    /// Any other segment: `width` metres outwards at `slope` percent.
    WidthSlope { width: ParamValue, slope: ParamValue },
    /// A daylight with a ditch in cut ([`Rule::SideSlope`]): slopes as
    /// ratios (`2` is 2:1), widths and depth in metres.
    SideSlope {
        cut: ParamValue,
        fill: ParamValue,
        max_width: ParamValue,
        ditch_width: ParamValue,
        ditch_depth: ParamValue,
        foreslope: ParamValue,
    },
    /// Where two lines meet (Civil 3D's IntersectionPoint): each through
    /// an earlier point (or `Origin`) at a slope or an angle, or through
    /// two earlier points. The point's start is not used to place it.
    Intersection { a: IntersectLine, b: IntersectLine },
}

impl RuleTemplate {
    /// The rule with every named number replaced by its value.
    fn rule(&self, parameters: &HashMap<&str, f64>, point: &str) -> Result<Rule> {
        let v = |x: &ParamValue| x.value(parameters, point);
        Ok(match self {
            Self::DeltaXY { dx, dy } => Rule::DeltaXY { dx: v(dx)?, dy: v(dy)? },
            Self::DeltaXAngle { dx, angle } => Rule::DeltaXAngle { dx: v(dx)?, angle: v(angle)? },
            Self::DeltaYAngle { dy, angle } => Rule::DeltaYAngle { dy: v(dy)?, angle: v(angle)? },
            Self::DeltaXSlope { dx, slope } => Rule::DeltaXSlope { dx: v(dx)?, slope: v(slope)? },
            Self::DeltaYSlope { dy, slope } => Rule::DeltaYSlope { dy: v(dy)?, slope: v(slope)? },
            Self::DeltaXOnSurface { dx } => Rule::DeltaXOnSurface { dx: v(dx)? },
            Self::SlopeToSurface { cut, fill } => Rule::SlopeToSurface { cut: v(cut)?, fill: v(fill)? },
            Self::DistanceAngle { distance, angle } => Rule::DistanceAngle { distance: v(distance)?, angle: v(angle)? },
            Self::SideSlope { cut, fill, max_width, ditch_width, ditch_depth, foreslope } => Rule::SideSlope {
                cut: v(cut)?,
                fill: v(fill)?,
                max_width: v(max_width)?,
                ditch_width: v(ditch_width)?,
                ditch_depth: v(ditch_depth)?,
                foreslope: v(foreslope)?,
            },
            Self::Depth { depth } => {
                let depth = v(depth)?;
                if depth.abs() <= MERGE_TOLERANCE {
                    return err(format!("Point '{point}' has a depth of 0; a vertical segment needs a depth"));
                }
                Rule::DeltaXY { dx: 0.0, dy: -depth }
            }
            Self::Intersection { a, b } => {
                let (a, b) = intersect::resolve_lines(a, b, parameters, point)?;
                Rule::Intersection { a, b }
            }
            Self::WidthSlope { width, slope } => {
                let width = v(width)?;
                if width.abs() <= MERGE_TOLERANCE {
                    return err(format!("Point '{point}' has a width of 0; use a depth for a vertical segment"));
                }
                Rule::DeltaXSlope { dx: width, slope: v(slope)? }
            }
        })
    }
}

/// What a point or link does in cut and in fill. [`Self::Always`] (no mark)
/// is left out of the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    #[default]
    Always,
    CutOnly,
    FillOnly,
}

impl Mark {
    pub(crate) fn is_always(&self) -> bool {
        *self == Self::Always
    }
}

/// What a generic target feeds. The actual line is chosen in the corridor
/// window, per station range (Q4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetKind {
    /// The point follows an alignment for its offset (a width target).
    Offset,
    /// The point follows a profile or surface for its elevation.
    Elevation,
    /// The point finds the ground (a daylight or an "on terrain" point).
    Surface,
}

/// A target slot the piece declares, with no fixed line: "Edge", "Surface".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDef {
    pub name: String,
    pub kind: TargetKind,
}

fn side_by_default() -> bool {
    true
}

/// A point code the shared library offers: the feature-line code a point
/// picks (never typed free, #1477). The library holds the bare code
/// (`EOP`); the side the piece is assigned on in an assembly makes it
/// `EOP_L` or `EOP_R`. A code with `side` false is a centreline code
/// (`CL`): it takes no suffix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PCode {
    pub name: String,
    /// Whether the assigned side is appended (`EOP_L`); `CL` has none.
    #[serde(default = "side_by_default")]
    pub side: bool,
}

/// The starter link codes, also used for a library file written before
/// links were part of it.
fn starter_links() -> Vec<String> {
    vec![TOP_LINK.to_owned(), DATUM_LINK.to_owned()]
}

/// The shared P-code library in the library folder (`codes.json`): the
/// codes points and links pick from (Q4, Q5). A new library starts with
/// `EOP`, `CL` and `LOG_TOP` for points and `TOP` and `DATUM` for links;
/// the user adds, renames and deletes codes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PCodeLibrary {
    pub version: u32,
    /// Point codes: they name feature lines, with the assignment side.
    pub points: Vec<PCode>,
    /// Link codes (`TOP`, `DATUM`, the user's own): each names a corridor
    /// surface (Q5). A file written before links were in the library has
    /// no `links`; it loads with the starter links.
    #[serde(default = "starter_links")]
    pub links: Vec<String>,
    /// Shape codes (`Pavement`, `Concrete`): a shape's code is its quantity
    /// material. Absent in a file with none, so a library that never took a
    /// shape code stays as it was written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<String>,
}

impl Default for PCodeLibrary {
    /// The starter lists: `EOP` and `LOG_TOP` take the assignment side,
    /// `CL` (the centreline) takes none; links start with `TOP` and
    /// `DATUM`.
    fn default() -> Self {
        Self {
            version: CODES_VERSION,
            points: vec![
                PCode { name: "EOP".to_owned(), side: true },
                PCode { name: "CL".to_owned(), side: false },
                PCode { name: "LOG_TOP".to_owned(), side: true },
            ],
            links: starter_links(),
            shapes: Vec::new(),
        }
    }
}

impl PCodeLibrary {
    /// The library file's name in the library folder.
    pub const FILE_NAME: &str = "codes.json";

    /// Where the library sits in `folder` (the composer's library folder).
    pub fn path(folder: &Path) -> PathBuf {
        folder.join(Self::FILE_NAME)
    }

    /// The point code called `name`, ignoring case and surrounding spaces.
    pub fn find_point(&self, name: &str) -> Option<&PCode> {
        let name = name.trim();
        self.points.iter().find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// The link code called `name`, ignoring case and surrounding spaces.
    pub fn find_link(&self, name: &str) -> Option<&str> {
        let name = name.trim();
        self.links.iter().find(|c| c.eq_ignore_ascii_case(name)).map(String::as_str)
    }

    /// The shape code called `name`, ignoring case and surrounding spaces.
    pub fn find_shape(&self, name: &str) -> Option<&str> {
        let name = name.trim();
        self.shapes.iter().find(|c| c.eq_ignore_ascii_case(name)).map(String::as_str)
    }

    /// Add a shape code (a quantity material). An empty name or one already
    /// in the library (ignoring case) is refused.
    pub fn add_shape(&mut self, name: &str) -> Result<()> {
        check_name(name)?;
        if self.find_shape(name).is_some() {
            return err(format!("The shape code '{}' is already in the library", name.trim()));
        }
        self.shapes.push(name.to_owned());
        Ok(())
    }

    /// Add a point code. An empty name or one already in the library
    /// (ignoring case) is refused.
    pub fn add_point(&mut self, code: PCode) -> Result<()> {
        check_name(&code.name)?;
        if self.find_point(&code.name).is_some() {
            return err(format!("The point code '{}' is already in the library", code.name.trim()));
        }
        self.points.push(code);
        Ok(())
    }

    /// Add a link code. An empty name or one already in the library
    /// (ignoring case) is refused.
    pub fn add_link(&mut self, name: &str) -> Result<()> {
        check_name(name)?;
        if self.find_link(name).is_some() {
            return err(format!("The link code '{}' is already in the library", name.trim()));
        }
        self.links.push(name.to_owned());
        Ok(())
    }

    /// Delete a point code and return it. A name the library does not hold
    /// is refused.
    pub fn remove_point(&mut self, name: &str) -> Result<PCode> {
        let Some(i) = self.points.iter().position(|c| c.name.eq_ignore_ascii_case(name.trim())) else {
            return err(format!("The point code '{}' is not in the library", name.trim()));
        };
        Ok(self.points.remove(i))
    }

    /// Delete a link code and return it. A name the library does not hold
    /// is refused.
    pub fn remove_link(&mut self, name: &str) -> Result<String> {
        let Some(i) = self.links.iter().position(|c| c.eq_ignore_ascii_case(name.trim())) else {
            return err(format!("The link code '{}' is not in the library", name.trim()));
        };
        Ok(self.links.remove(i))
    }

    /// Rename a point code, keeping its side setting. The old name is found
    /// ignoring case; an empty new name, or one another point code already
    /// has (ignoring case), is refused.
    pub fn rename_point(&mut self, old: &str, new: &str) -> Result<()> {
        check_name(new)?;
        let Some(i) = self.points.iter().position(|c| c.name.eq_ignore_ascii_case(old.trim())) else {
            return err(format!("The point code '{}' is not in the library", old.trim()));
        };
        if self.points.iter().enumerate().any(|(k, c)| k != i && c.name.eq_ignore_ascii_case(new.trim())) {
            return err(format!("The point code '{}' is already in the library", new.trim()));
        }
        self.points[i].name = new.to_owned();
        Ok(())
    }

    /// Rename a link code. The old name is found ignoring case; an empty new
    /// name, or one another link code already has (ignoring case), is
    /// refused.
    pub fn rename_link(&mut self, old: &str, new: &str) -> Result<()> {
        check_name(new)?;
        let Some(i) = self.links.iter().position(|c| c.eq_ignore_ascii_case(old.trim())) else {
            return err(format!("The link code '{}' is not in the library", old.trim()));
        };
        if self.links.iter().enumerate().any(|(k, c)| k != i && c.eq_ignore_ascii_case(new.trim())) {
            return err(format!("The link code '{}' is already in the library", new.trim()));
        }
        self.links[i] = new.to_owned();
        Ok(())
    }

    /// Check the library: its version, and each code's name and uniqueness
    /// in its list.
    pub fn validate(&self) -> Result<()> {
        if self.version != CODES_VERSION {
            return err(format!(
                "P-code library version {} is not supported (this build reads version {CODES_VERSION})",
                self.version
            ));
        }
        let mut seen: Vec<&str> = Vec::new();
        for code in &self.points {
            check_name(&code.name)?;
            if seen.iter().any(|s| s.eq_ignore_ascii_case(code.name.trim())) {
                return err(format!("The point code '{}' is in the library twice", code.name.trim()));
            }
            seen.push(code.name.trim());
        }
        let mut seen: Vec<&str> = Vec::new();
        for name in &self.links {
            check_name(name)?;
            if seen.iter().any(|s| s.eq_ignore_ascii_case(name.trim())) {
                return err(format!("The link code '{}' is in the library twice", name.trim()));
            }
            seen.push(name.trim());
        }
        let mut seen: Vec<&str> = Vec::new();
        for name in &self.shapes {
            check_name(name)?;
            if seen.iter().any(|s| s.eq_ignore_ascii_case(name.trim())) {
                return err(format!("The shape code '{}' is in the library twice", name.trim()));
            }
            seen.push(name.trim());
        }
        Ok(())
    }

    /// Write the library as pretty JSON, making the folder if needed.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| crate::Error(format!("Cannot create {}: {e}", dir.display())))?;
        }
        let text = crate::finite::json(self, true, &path.display().to_string()).map_err(crate::Error)?;
        // A failed write (disk full, read-only file) must leave the file as
        // it was: saving a page of a library over a half file would lose the
        // piece for the composer and every corridor that places it.
        crate::project::write_atomic(path, text).map_err(crate::Error)
    }

    /// Read and check a library file. The version is read first, as for a
    /// subassembly, so a newer build's file is refused as an unsupported
    /// version rather than with a parse error.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).map_err(|e| crate::Error(format!("Cannot read {}: {e}", path.display())))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(CODES_VERSION) => {}
            Some(v) => {
                return err(format!(
                    "{}: P-code library version {v} is not supported (this build reads version {CODES_VERSION})",
                    path.display()
                ))
            }
            None => return err(format!("{}: the P-code library has no version number", path.display())),
        }
        let library: Self =
            serde_json::from_value(value).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        library.validate().map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        Ok(library)
    }
}

/// A code name: not empty, and no spaces at its ends.
fn check_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return err("A code name is empty");
    }
    if name.trim() != name {
        return err(format!("The code '{}' has spaces at its ends", name.trim()));
    }
    Ok(())
}

/// A code warning for a point or a link: it has no code, or a code the
/// library does not hold. The composer lists these at Save as warnings
/// only (#1489): they never block saving, and an assembly can still use the
/// subassembly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CodeWarning {
    /// A point's feature line.
    Point {
        /// The point's name in the subassembly.
        point: String,
        /// The unknown code; `None` when the point has no code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// A link.
    Link {
        /// The link's number in the file (1 for the first).
        link: usize,
        /// The unknown code. `None` is a link with no code, which is not a
        /// warning, so [`Subassembly::code_warnings`] never gives it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    /// A shape with a code the library does not hold, once the library
    /// lists any shape code. A shape with no code is not a warning: it
    /// counts under its name.
    Shape {
        /// The shape's name.
        shape: String,
        code: String,
    },
}

impl CodeWarning {
    /// The line the composer lists for this point or link.
    pub fn message(&self) -> String {
        match self {
            Self::Point { point, code: None } => format!("Point '{point}' has no P-code"),
            Self::Point { point, code: Some(code) } => {
                format!("Point '{point}' has the P-code '{code}', which is not in the library")
            }
            Self::Link { link, code: None } => format!("Link {link} has no link code"),
            Self::Link { link, code: Some(code) } => {
                format!("Link {link} has the link code '{code}', which is not in the library")
            }
            Self::Shape { shape, code } => {
                format!("Shape '{shape}' has the shape code '{code}', which is not in the library")
            }
        }
    }
}

/// A subassembly's bones placed for the composer's window, by the points'
/// own names (the corridor names them by code and side).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bones {
    /// The placed points, `Origin` first: name, x (outwards) and y (up).
    pub points: Vec<(String, f64, f64)>,
    /// Links by point name: from, to, and the link's codes as a label
    /// (`TOP, DATUM`; `None`: no code).
    pub links: Vec<(String, String, Option<String>)>,
    /// Points a surface rule could not place without a ground, and the
    /// points that started from one. They are the corridor's missing
    /// points too.
    pub unplaced: Vec<String>,
    /// Points a rule could not place, with the reason: two Intersection
    /// lines that do not meet. They are in `unplaced` too.
    pub missed: Vec<(String, String)>,
}

impl Bones {
    /// Where a point was placed, if it was.
    pub fn get(&self, name: &str) -> Option<(f64, f64)> {
        self.points.iter().find(|p| p.0 == name).map(|p| (p.1, p.2))
    }
}

/// A point of the bones: where it is placed from, by which rule, and what
/// it means.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointTemplate {
    /// Unique in the subassembly; the window's label for the point.
    pub name: String,
    /// The P-codes (`ETW`) picked from the library, none or several: the
    /// feature line is named code and assigned side (`ETW_L`, `ETW_R`), or
    /// code alone for a code with no side (`CL`); each further code makes
    /// a feature line of its own along the same point. Written `code`: one
    /// string for one code (as older files have it), a list for several.
    #[serde(rename = "code", default, with = "code_list", skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    /// Name the feature line by the point's own name instead of its code
    /// (the composer's tick).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub line_by_name: bool,
    /// Start point name; the origin when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub rule: RuleTemplate,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reverse: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superelevation: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shoulder: bool,
    /// The declared target slot this point uses, if any. For a point that
    /// follows both an offset and an elevation this is the offset slot;
    /// [`Self::elevation_target`] is the elevation slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The declared elevation target slot this point uses, if any. A Civil
    /// 3D PKT point can carry both: a width to an offset and an elevation
    /// from a profile. Absent for a point that follows one or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_target: Option<String>,
    #[serde(default, skip_serializing_if = "Mark::is_always")]
    pub mark: Mark,
    /// An auxiliary point (Civil 3D's AP1, AP2...): construction geometry.
    /// It is placed by its rule and later points may start from it or read
    /// it (`AP1.Y`), but the corridor outputs nothing for it: no feature
    /// line, no section point, and the links and shapes that touch it are
    /// left out too. Older files have no such field: false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auxiliary: bool,
    /// RME codes (SPEC F5): the estimate items this point is measured for,
    /// free text (`CON-19`). The corridor measures it at every station and
    /// Export to RME sends every measure it has. Not written when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rme: Vec<String>,
}

/// A link of the bones, with a code: `Top`, `Datum` or the user's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkTemplate {
    pub from: String,
    pub to: String,
    /// The link codes picked from the library: `TOP`, `DATUM` or the
    /// user's own; none leaves the link in no surface, several put it in
    /// each code's surface. Written `code`: one string for one code (as
    /// older files have it), a list for several.
    #[serde(rename = "code", default, with = "code_list", skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Mark::is_always")]
    pub mark: Mark,
    /// An auxiliary link (Civil 3D's AL1...): drawn in the composer, never
    /// output to the corridor. A link with an auxiliary point at either end
    /// is left out of the corridor as well. Older files: false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auxiliary: bool,
    /// RME codes (SPEC F5): the estimate items this link is measured for,
    /// free text (`CON-19`). The corridor measures it at every station and
    /// Export to RME sends every measure it has. Not written when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rme: Vec<String>,
}

/// A point's or a link's codes in the file: one string when there is one
/// (older files, and older builds read it), a list when there are more;
/// `null` reads as none.
mod code_list {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(codes: &[String], s: S) -> Result<S::Ok, S::Error> {
        match codes {
            [one] => s.serialize_str(one),
            many => many.serialize(s),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OneOrMany {
            One(String),
            Many(Vec<String>),
        }
        Ok(match Option::<OneOrMany>::deserialize(d)? {
            None => Vec::new(),
            Some(OneOrMany::One(one)) => vec![one],
            Some(OneOrMany::Many(many)) => many,
        })
    }
}

/// The first code of a list that is not blank, trimmed.
fn first_code(codes: &[String]) -> Option<&str> {
    codes.iter().map(|c| c.trim()).find(|c| !c.is_empty())
}

impl PointTemplate {
    /// The point's first code, trimmed (its main feature line's).
    pub fn code(&self) -> Option<&str> {
        first_code(&self.codes)
    }

    /// Whether the point carries `code` (any of its codes, ignoring case).
    pub fn has_code(&self, code: &str) -> bool {
        self.codes.iter().any(|c| c.trim().eq_ignore_ascii_case(code.trim()))
    }
}

impl LinkTemplate {
    /// The link's first code, trimmed.
    pub fn code(&self) -> Option<&str> {
        first_code(&self.codes)
    }

    /// Whether the link carries `code` (any of its codes, ignoring case).
    pub fn has_code(&self, code: &str) -> bool {
        self.codes.iter().any(|c| c.trim().eq_ignore_ascii_case(code.trim()))
    }
}

/// Codes as a table shows them: `A, B`.
pub fn codes_text(codes: &[String]) -> String {
    codes.join(", ")
}

/// A closed area through points; its code is its quantity material.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeTemplate {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub points: Vec<String>,
    /// Colour and fill in plan hatches and section views (user,
    /// 2026-11-19: colours live on the subassembly). Not written when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<crate::corridor::ShapeLook>,
    /// RME codes (SPEC F5): the estimate items this shape is measured for,
    /// free text (`CON-19`). The corridor measures it at every station and
    /// Export to RME sends every measure it has. Not written when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rme: Vec<String>,
}

/// RME codes as typed in one box (`CON-19, SUB-2`): split at commas and
/// semicolons, trimmed, blanks and repeats (ignoring case) dropped.
pub fn parse_rme_codes(text: &str) -> Vec<String> {
    clean_rme_codes(&text.split([',', ';']).map(str::to_owned).collect::<Vec<_>>())
}

/// Stored RME codes as the corridor reads them: trimmed, no blanks, no
/// repeats (ignoring case).
pub fn clean_rme_codes(codes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(c)) {
            out.push(c.to_owned());
        }
    }
    out
}

/// A link's name for an RME line: its two points, `P1-P2`.
pub fn rme_link_name(from: &str, to: &str) -> String {
    format!("{from}-{to}")
}

/// The component names [`AssemblyFile::resolve_slots`] gives piece `n`
/// (from 1) of subassembly `sub`: the piece and its mirrored copy.
pub fn piece_component_names(sub: &str, n: usize) -> (String, String) {
    (format!("{sub} #{n}"), format!("{sub} #{n} mirrored"))
}

/// One drawn entity the composer keeps in the file, in coordinates relative
/// to the subassembly origin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Entity {
    Line {
        start: [f64; 2],
        end: [f64; 2],
    },
    Polyline {
        vertices: Vec<[f64; 2]>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        closed: bool,
    },
    /// A counter-clockwise arc from `start_angle` to `end_angle` (degrees).
    Arc {
        center: [f64; 2],
        radius: f64,
        start_angle: f64,
        end_angle: f64,
        /// Straight segments the corridor sees it as.
        #[serde(default = "default_segments")]
        segments: u32,
    },
    Circle {
        center: [f64; 2],
        radius: f64,
        /// Straight segments the corridor sees it as.
        #[serde(default = "default_segments")]
        segments: u32,
    },
}

/// One subassembly file: its side, values, targets, geometry, bones and
/// shapes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subassembly {
    pub version: u32,
    pub name: String,
    /// The side the piece is drawn for; the corridor mirrors `Left` pieces.
    pub side: Side,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<Parameter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetDef>,
    /// The drawn geometry, kept as drawn (Q5).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub geometry: Vec<Entity>,
    pub points: Vec<PointTemplate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<LinkTemplate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<ShapeTemplate>,
    /// Reserved for the if/then logic creator (Q3). Anything but `null` or
    /// an empty block is refused by this build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logic: Option<serde_json::Value>,
}

/// The `logic` block of a version 3 file: which points are placed only when
/// a condition holds. One optional condition per point, read at every
/// section; a point with no entry is always placed.
///
/// ```json
/// "logic": { "version": 1, "when": [ { "point": "P2", "condition": "P1.CUT > 0" } ] }
/// ```
///
/// A condition is one or several comparisons (`<` `<=` `>` `>=` `=` `==`
/// `!=`) joined by `and`, `or`, `not`, over numbers, `+ - * /`, `abs`, `min`,
/// `max`, `if`, and these names:
///
/// - a parameter of the file (`MaxCut`); one named `side`, `left` or `right`
///   cannot be read here, because those words are the side, so a condition
///   that writes such a name is refused rather than read as the side;
/// - `Pn.Y`, `Pn.OFFSET`: a point placed earlier in the file (or `Origin`),
///   its elevation and its offset from the centreline;
/// - `Pn.CUT`, `Pn.FILL`: the ground above that point, or below it (see
///   `Condition::holds` in the corridor);
/// - `Slot.OFFSET`: the offset a declared offset target gives the point that
///   follows that slot;
/// - `side`, and the words `left` and `right` to compare it with
///   (`side == left`). `side` is also the number -1 on the left and 1 on the
///   right, so `side == -1` reads the same; [`Subassembly::set_logic`] stores
///   it as the keyword.
///
/// A condition that fails, or cannot be worked out at a section, leaves its
/// point out; the corridor then drops the links and shapes that use it, and
/// the points started from it. A file whose condition names an unknown
/// name, a point that comes later in the file, or is not a condition, is
/// refused when read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logic {
    pub version: u32,
    #[serde(default)]
    pub when: Vec<WhenEntry>,
}

/// What kind of name a condition's word is: a point or a target (written
/// before a dot, `P1.Y`) or a parameter (written alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionName {
    Point,
    Target,
    Parameter,
}

/// Does a condition word read `name` as a `what`? A word `X.attr` is a
/// point when `X` is the origin or a point of the file (the resolver lets a
/// point win over a target), so it is a target only when `X` is neither.
fn condition_name_matches(what: ConditionName, word: &str, name: &str, point_names: &[&str]) -> bool {
    match (what, word.split_once('.')) {
        (ConditionName::Parameter, None) => word == name,
        (ConditionName::Point, Some((base, _))) => base == name,
        (ConditionName::Target, Some((base, _))) => {
            base == name && base != ORIGIN && !point_names.contains(&base)
        }
        _ => false,
    }
}

/// One entry of [`Logic::when`]: the point and the condition it needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenEntry {
    pub point: String,
    pub condition: String,
}

impl Logic {
    /// A block of version [`LOGIC_BLOCK_VERSION`] with these entries.
    pub fn new(when: Vec<WhenEntry>) -> Self {
        Self { version: LOGIC_BLOCK_VERSION, when }
    }
}

/// Where the numbers a condition gives texts start (`CurbType = Mountable`
/// compares two of them): far from the numbers a condition writes.
const TEXT_CODE_BASE: f64 = 1.0e9;

/// A point's condition with its parameters worked out, before naming.
struct ResolvedCondition {
    text: String,
    params: Vec<(String, f64)>,
    /// The file's point names the text reads (`Origin` included).
    points: Vec<String>,
    /// Target slot and the file's point that follows it.
    targets: Vec<(String, String)>,
    /// `Slot.FOUND` readings: slot, the file's point that follows it, kind.
    found: Vec<(String, String, TargetKind)>,
}

/// A point with its rule and values resolved, before naming.
struct ResolvedPoint {
    name: String,
    codes: Vec<String>,
    line_by_name: bool,
    from: Option<String>,
    rule: Rule,
    reverse: bool,
    superelevation: bool,
    shoulder: bool,
    mark: Mark,
    target: Option<String>,
    elevation_target: Option<String>,
    when: Option<ResolvedCondition>,
    /// The rule values that wait for other points (`value_expr.rs`).
    values: Vec<value_expr::LaterValue>,
    auxiliary: bool,
}

/// A subassembly checked and resolved, before assembly-wide naming.
struct CheckedSubassembly {
    points: Vec<ResolvedPoint>,
    links: Vec<LinkTemplate>,
    shapes: Vec<Shape>,
    /// The elements with RME codes, by the file's point names.
    rme: Vec<crate::corridor::RmeTag>,
}

/// The expression reader's depth budget, shared here so that following a
/// parameter chain spends the same one: a long chain and deep nesting
/// cannot multiply into their own limits and overflow the stack.
const MAX_DEPTH: usize = crate::pkt::expr::MAX_DEPTH;

/// Works out one piece's named numbers once each, following the expressions
/// over them. The names being worked out are kept so a cycle is named, and
/// the first problem met inside an expression's lookup is kept, because the
/// expression reader would otherwise report a failed dependency as an
/// unknown name.
struct ParameterResolver<'a> {
    defs: &'a HashMap<String, ParameterValue>,
    /// The piece's definitions, for each name's type.
    types: &'a [Parameter],
    values: std::cell::RefCell<HashMap<String, f64>>,
    path: std::cell::RefCell<Vec<String>>,
    problem: std::cell::RefCell<Option<String>>,
}

impl ParameterResolver<'_> {
    /// The value of `name`, working out its expression (and the expressions
    /// it uses) on the way.
    fn value(&self, name: &str) -> Result<f64> {
        self.value_at(name, 0)
    }

    /// The value of `name` when the expression reader is already `depth`
    /// levels into the expressions that led here. Following one more
    /// expression spends one level of the reader's one [`MAX_DEPTH`]
    /// budget, so a chain and its nesting share it.
    fn value_at(&self, name: &str, depth: usize) -> Result<f64> {
        if let Some(v) = self.values.borrow().get(name) {
            return Ok(*v);
        }
        let Some(def) = self.defs.get(name) else {
            return err(format!("Parameter '{name}' is not defined"));
        };
        let definition = self.types.iter().find(|p| p.name == name);
        let value = match (definition.and_then(|p| p.typed_number(def)), def) {
            (Some(typed), _) => typed.map_err(crate::Error)?,
            (None, ParameterValue::Number(v)) => *v,
            (None, ParameterValue::Bool(b)) => f64::from(u8::from(*b)),
            (None, ParameterValue::Expression(text)) => {
                if depth >= MAX_DEPTH {
                    return err(format!(
                        "Parameter '{name}': the expressions it follows and their nesting are more than {MAX_DEPTH} levels deep"
                    ));
                }
                self.path.borrow_mut().push(name.to_owned());
                let outcome = crate::pkt::expr::evaluate(text, depth + 1, &|used, at| self.lookup(used, at));
                self.path.borrow_mut().pop();
                match outcome {
                    Ok(v) if definition.is_some_and(|p| p.kind == ParamType::Integer) && v.fract() != 0.0 => {
                        return err(format!("Parameter '{name}' is an Integer, but '{text}' gives {v}, not a whole number"));
                    }
                    Ok(v) => v,
                    Err(inner) => {
                        let problem = self.problem.borrow_mut().take();
                        return Err(problem.map_or_else(|| crate::Error(format!("Parameter '{name}': {inner}")), crate::Error));
                    }
                }
            }
        };
        if !value.is_finite() {
            return err(format!("Parameter '{name}' is not a finite number"));
        }
        self.values.borrow_mut().insert(name.to_owned(), value);
        Ok(value)
    }

    /// A name inside an expression, at the reader's `depth`: its value, or
    /// `None` with the reason kept, since the reader reports every miss as
    /// an unknown name.
    fn lookup(&self, used: &str, depth: usize) -> Option<f64> {
        if !self.defs.contains_key(used) {
            return None;
        }
        if self.path.borrow().iter().any(|name| name == used) {
            let mut chain = self.path.borrow().clone();
            chain.push(used.to_owned());
            self.keep(format!("Parameter '{used}' is in a cycle: {}", chain.join(" -> ")));
            return None;
        }
        match self.value_at(used, depth) {
            Ok(v) => Some(v),
            Err(e) => {
                self.keep(e.0);
                None
            }
        }
    }

    /// Keep `problem` unless an earlier, deeper one is already kept.
    fn keep(&self, problem: String) {
        let mut slot = self.problem.borrow_mut();
        if slot.is_none() {
            *slot = Some(problem);
        }
    }
}

impl Subassembly {
    /// The whole piece under a new `name` (the Composer's Copy
    /// subassembly…). With `other_side` the copy is for the other side.
    ///
    /// A piece is authored outward-positive and the corridor mirrors a
    /// `Left` one when it places it (see `pkt.rs` `mirrored()`, which turns
    /// a PKT drawn leftward into that frame). So the other side's copy keeps
    /// every point, rule, slope and condition as they are and only its side
    /// flips: placed, it is the mirror image of the piece. Negating its X
    /// values as well would mirror it twice and place it on the piece's own
    /// side.
    pub fn copied(&self, name: &str, other_side: bool) -> Subassembly {
        let mut copy = self.clone();
        copy.name = name.to_owned();
        if other_side {
            copy.side = match self.side {
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            };
        }
        copy
    }

    /// Build a subassembly from geometry drawn in CAD around `origin`.
    ///
    /// The geometry is stored relative to the origin (so the piece can be
    /// placed in any drawing), and turned into bones: every consecutive
    /// pair of vertices is a link, and the point at the end of it is placed
    /// from the point before by [`RuleTemplate::Depth`] (a vertical segment)
    /// or [`RuleTemplate::WidthSlope`] (any other). Vertices within
    /// [`MERGE_TOLERANCE`] of each other (across and within entities) are
    /// one point; one that close to the origin is `Origin` and is not
    /// stored as a point. Points are named `P1`, `P2`, ... in first-seen
    /// order; codes are added in the window. A segment drawn twice, by two
    /// entities or back along itself, is one link. Curves are flattened
    /// into straight segments (`segments` per curve; arcs and circles
    /// default to [`DEFAULT_CURVE_SEGMENTS`]).
    pub fn from_geometry(name: &str, side: Side, origin: [f64; 2], geometry: &[Entity]) -> Result<Self> {
        if !origin[0].is_finite() || !origin[1].is_finite() {
            return err("The origin is not a finite point");
        }
        if geometry.is_empty() {
            return err("The subassembly has no geometry");
        }
        let local: Vec<Entity> = geometry
            .iter()
            .enumerate()
            .map(|(i, e)| local_entity(e, origin, i + 1))
            .collect::<Result<_>>()?;
        let polylines: Vec<Vec<[f64; 2]>> = local.iter().map(entity_polyline).collect();

        // The origin first, then the first point seen at each other location.
        let mut at: Vec<([f64; 2], String)> = vec![([0.0, 0.0], ORIGIN.to_owned())];
        let mut points: Vec<PointTemplate> = Vec::new();
        let mut links: Vec<LinkTemplate> = Vec::new();
        for (pi, polyline) in polylines.iter().enumerate() {
            let pno = pi + 1;
            // The vertex before this one in the polyline: position and name.
            let mut previous: Option<([f64; 2], String)> = None;
            for (vi, vertex) in polyline.iter().enumerate() {
                let vno = vi + 1;
                let xy = *vertex;
                if let Some((prev, _)) = &previous {
                    if near(xy, *prev) {
                        return err(format!("Polyline {pno} has the same point twice at vertex {vno}"));
                    }
                }
                let name = match at.iter().find(|(p, _)| near(*p, xy)) {
                    Some((_, n)) => n.clone(),
                    None => {
                        let n = format!("P{}", points.len() + 1);
                        let (from, rule) = match &previous {
                            // After another vertex: from it, by their difference.
                            Some((prev, prev_name)) => (
                                if prev_name == ORIGIN { None } else { Some(prev_name.clone()) },
                                segment_rule(xy[0] - prev[0], xy[1] - prev[1], pno, vno)?,
                            ),
                            // The first vertex: from the origin, by its position.
                            None => (None, segment_rule(xy[0], xy[1], pno, vno)?),
                        };
                        points.push(PointTemplate { rme: Vec::new(),
                            name: n.clone(),
                            codes: Vec::new(),
                            line_by_name: false,
                            from,
                            rule,
                            reverse: false,
                            superelevation: false,
                            shoulder: false,
                            target: None,
                            elevation_target: None,
                            mark: Mark::Always,
                            auxiliary: false,
                        });
                        at.push((xy, n.clone()));
                        n
                    }
                };
                if let Some((_, prev_name)) = &previous {
                    // Two entities can share a segment, drawn in either
                    // direction; it is one link.
                    let repeated = links.iter().any(|l| {
                        (l.from == *prev_name && l.to == name) || (l.from == name && l.to == *prev_name)
                    });
                    if !repeated {
                        links.push(LinkTemplate { rme: Vec::new(),
                            from: prev_name.clone(),
                            to: name.clone(),
                            codes: Vec::new(),
                            mark: Mark::Always,
                            auxiliary: false,
                        });
                    }
                }
                previous = Some((xy, name));
            }
        }
        Ok(Self {
            version: VERSION,
            name: name.to_owned(),
            side,
            parameters: Vec::new(),
            targets: Vec::new(),
            geometry: local,
            points,
            links,
            shapes: Vec::new(),
            logic: None,
        })
    }

    /// Check the file and return the [`Assembly`] the corridor places: one
    /// component on the subassembly's side, every named number replaced by
    /// its value, feature lines named by code and side. The built-in P-code
    /// library names them; use [`Self::resolve_with`] for a loaded one.
    pub fn resolve(&self) -> Result<Assembly> {
        self.resolve_with(&PCodeLibrary::default())
    }

    /// [`Self::resolve`] with the shared P-code library: a code the library
    /// marks as having no side (`CL`) takes no suffix, and a code's library
    /// spelling is used. A code the library does not hold keeps the file's
    /// spelling and takes a side; it is a warning, not a refusal.
    pub fn resolve_with(&self, codes: &PCodeLibrary) -> Result<Assembly> {
        let checked = self.checked(&[])?;
        let mut used = vec![ORIGIN.to_owned()];
        let (component, _) = build_component(&self.name, &checked, self.side, ORIGIN, &mut used, codes);
        let assembly = Assembly { name: self.name.clone(), components: vec![component] };
        assembly.validate()?;
        Ok(assembly)
    }

    /// The points with no code, and the points and links with a code the
    /// library does not hold (a link may stay with no code), listed by the
    /// composer at Save ([`CODE_WARNING`]). Warnings
    /// only (#1489): saving and use in an assembly never block. A point
    /// ticked to make a line by its name needs no code and is not listed.
    pub fn code_warnings(&self, codes: &PCodeLibrary) -> Vec<CodeWarning> {
        let mut out = Vec::new();
        // Auxiliary points and links are never output, so need no code.
        for p in self.points.iter().filter(|p| !p.line_by_name && !p.auxiliary) {
            if p.code().is_none() {
                out.push(CodeWarning::Point { point: p.name.clone(), code: None });
            }
            for code in p.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty() && codes.find_point(c).is_none()) {
                out.push(CodeWarning::Point { point: p.name.clone(), code: Some(code.to_owned()) });
            }
        }
        for (i, l) in self.links.iter().enumerate().filter(|(_, l)| !l.auxiliary) {
            // A link may stay with no code: no warning.
            for code in l.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty() && codes.find_link(c).is_none()) {
                out.push(CodeWarning::Link { link: i + 1, code: Some(code.to_owned()) });
            }
        }
        // A library with no shape codes yet does not track them (older
        // libraries and the starters): nothing to be missing from.
        for s in self.shapes.iter().filter(|_| !codes.shapes.is_empty()) {
            if let Some(code) = s.code.as_deref().map(str::trim).filter(|c| !c.is_empty() && codes.find_shape(c).is_none()) {
                out.push(CodeWarning::Shape { shape: s.name.clone(), code: code.to_owned() });
            }
        }
        out
    }

    /// Rename point `old` to `new`, and every name that refers to it: the
    /// From of the points after it, both ends of the links, and the shapes
    /// that name it. Target slots (`Edge`, `Road`) are names of their own,
    /// not points, so a point rename leaves them as they are.
    ///
    /// The new name must not be empty, must not be the origin's, and must
    /// not be another point's (ignoring case), as the file's checks require.
    /// Returns the stored (trimmed) name.
    pub fn rename_point(&mut self, old: &str, new: &str) -> Result<String> {
        let new = new.trim();
        if new.is_empty() {
            return err("A point name is empty");
        }
        if new.eq_ignore_ascii_case(ORIGIN) {
            return err(format!("'{ORIGIN}' is the origin's name, so it cannot name a point"));
        }
        let Some(index) = self.points.iter().position(|point| point.name == old) else {
            return err(format!("No point '{old}' is in this piece"));
        };
        if old == new {
            return Ok(new.to_owned());
        }
        if self.points.iter().enumerate().any(|(i, point)| i != index && point.name.eq_ignore_ascii_case(new)) {
            return err(format!("Point name '{new}' is used twice"));
        }
        if !expression_name(new) {
            if let Some(reader) = self.condition_readers(ConditionName::Point, old).first() {
                return err(format!(
                    "The condition of point '{reader}' reads '{old}', and a condition can only name ASCII letters, digits and '_', starting with a letter or '_'; '{new}' is not one"
                ));
            }
        }
        if self.targets.iter().any(|t| t.name == new) {
            if let Some(reader) = self.condition_readers(ConditionName::Target, new).first() {
                return err(format!(
                    "The condition of point '{reader}' reads target '{new}'; a point named '{new}' would take that reading over"
                ));
            }
        }
        self.points[index].name = new.to_owned();
        for point in &mut self.points {
            if point.from.as_deref() == Some(old) {
                point.from = Some(new.to_owned());
            }
        }
        for link in &mut self.links {
            if link.from == old {
                link.from = new.to_owned();
            }
            if link.to == old {
                link.to = new.to_owned();
            }
        }
        for shape in &mut self.shapes {
            for point in &mut shape.points {
                if point == old {
                    *point = new.to_owned();
                }
            }
        }
        self.rename_in_conditions(ConditionName::Point, old, new);
        // Rule values that read the point (`P4.Y - 0.13`) follow too.
        for point in &mut self.points {
            let mut values: Vec<ParamValue> = point.rule.values().into_iter().cloned().collect();
            let mut changed = false;
            for value in &mut values {
                changed |= value.follow_rename(old, new, true);
            }
            if changed {
                point.rule = point.rule.with_values(values).expect("the rule's own count");
            }
            // And an Intersection's lines through it.
            point.rule.rename_point(old, new);
        }
        Ok(new.to_owned())
    }

    /// Follow a rename through the logic block: the entry of point `old`
    /// (for [`ConditionName::Point`]) and every condition text that reads
    /// the name. A block this build cannot read is left as it is.
    pub fn rename_in_conditions(&mut self, what: ConditionName, old: &str, new: &str) {
        let Ok(Some(mut logic)) = self.logic() else { return };
        let point_names: Vec<&str> = self.points.iter().map(|p| p.name.as_str()).collect();
        let mut renamed = Vec::new();
        for entry in &mut logic.when {
            if what == ConditionName::Point && entry.point == old {
                entry.point = new.to_owned();
            }
            let spans = crate::pkt::expr::condition_name_spans(&entry.condition);
            let mut text = entry.condition.clone();
            for span in spans.into_iter().rev() {
                if condition_name_matches(what, &entry.condition[span.clone()], old, &point_names) {
                    let whole = &entry.condition[span.clone()];
                    let rewritten = match whole.split_once('.') {
                        Some((_, attr)) => format!("{new}.{attr}"),
                        None => new.to_owned(),
                    };
                    text.replace_range(span, &rewritten);
                }
            }
            renamed.push(text);
        }
        for (entry, text) in logic.when.iter_mut().zip(renamed) {
            entry.condition = text;
        }
        self.set_logic(logic);
    }

    /// The points whose condition reads `name` (a point, a parameter or a
    /// target, as `what` says), in the logic block's order.
    pub fn condition_readers(&self, what: ConditionName, name: &str) -> Vec<String> {
        let Ok(Some(logic)) = self.logic() else { return Vec::new() };
        let point_names: Vec<&str> = self.points.iter().map(|p| p.name.as_str()).collect();
        logic
            .when
            .iter()
            .filter(|entry| {
                crate::pkt::expr::condition_name_spans(&entry.condition)
                    .into_iter()
                    .any(|span| condition_name_matches(what, &entry.condition[span], name, &point_names))
            })
            .map(|entry| entry.point.clone())
            .collect()
    }

    /// Drop the logic entries of the points in `gone`.
    pub fn drop_conditions_of(&mut self, gone: &[String]) {
        let Ok(Some(mut logic)) = self.logic() else { return };
        let before = logic.when.len();
        logic.when.retain(|entry| !gone.contains(&entry.point));
        if logic.when.len() != before {
            self.set_logic(logic);
        }
    }

    /// The bones as the composer's window draws them: each point placed
    /// from its start by its rule with the file's named numbers, in the
    /// coordinates the file stores (a `Left` piece is drawn as drawn, not
    /// mirrored; the corridor mirrors it when placed). Links keep their
    /// codes and point names.
    ///
    /// A `Delta X on Surface` or `Slope to Surface` point needs the ground,
    /// which the window has not got: it is listed in [`Bones::unplaced`],
    /// and so are the points that start from it, as in the corridor.
    pub fn bones(&self) -> Result<Bones> {
        let checked = self.checked(&[])?;
        // The corridor's placement with the template names kept: the
        // window labels the points as the file does, not by code and side.
        let component = Component { rme: Vec::new(),
            name: self.name.clone(),
            side: Side::Right,
            points: checked
                .points
                .iter()
                .map(|p| ComponentPoint {
                    name: p.name.clone(),
                    from: p.from.clone(),
                    rule: p.rule.clone(),
                    reverse: p.reverse,
                    below: false,
                    superelevation: false,
                    shoulder: false,
                    mark: Mark::Always,
                    when: None,
                    values: p.values.iter().map(|v| v.placed(str::to_owned)).collect(),
                    auxiliary: false,
                })
                .collect(),
            links: checked.links.iter().map(|l| [l.from.clone(), l.to.clone()]).collect(),
            link_codes: checked.links.iter().map(|l| l.code().map(str::to_owned)).collect(),
            link_marks: Vec::new(),
            shapes: Vec::new(),
            also: Vec::new(),
            link_more_codes: Vec::new(),
        };
        let placed = Assembly { name: self.name.clone(), components: vec![component] }.place(None)?;
        let unplaced = checked
            .points
            .iter()
            .map(|p| p.name.clone())
            .filter(|name| placed.get(name).is_none())
            .collect();
        let links = checked
            .links
            .iter()
            .filter(|l| placed.get(&l.from).is_some() && placed.get(&l.to).is_some())
            .map(|l| (l.from.clone(), l.to.clone(), (!l.codes.is_empty()).then(|| codes_text(&l.codes))))
            .collect();
        Ok(Bones { points: placed.points, links, unplaced, missed: placed.missed })
    }

    /// [`Self::resolve`] for a caller that only wants the file checked.
    pub fn validate(&self) -> Result<()> {
        self.resolve().map(|_| ())
    }

    /// Why the point's generic target slots are refused, as [`Self::resolve`]
    /// refuses them, or `None` when they are fine, absent, or the point is
    /// not in the file. The composer uses this to mark a target assignment
    /// the engine would not accept (an offset target on a daylight, say)
    /// without having to rebuild the whole piece.
    pub fn target_problem(&self, point: &str) -> Option<String> {
        let p = self.points.iter().find(|p| p.name == point)?;
        let mut kinds: HashMap<&str, TargetKind> = HashMap::new();
        for t in &self.targets {
            kinds.entry(t.name.as_str()).or_insert(t.kind);
        }
        point_target_problem(p, &kinds)
    }

    /// The value `name` takes when its stored value is replaced by `value`,
    /// with `overrides` (an assembly piece's values) kept on top, or the
    /// resolver's reason it cannot be worked out. The composer uses this to
    /// mark a value cell as it is typed without changing the piece.
    ///
    /// The new value can break another parameter (`A = 10/B` with `B` typed
    /// `0`), so the piece's parameters are resolved with it in place, in the
    /// piece's own order, and the reason names the broken one. A parameter
    /// that was already broken before the edit does not count: a file with
    /// `A = 1/X` and `B = 1/Y`, `X` and `Y` both `0`, can still have `X`
    /// fixed — `B`'s trouble is not `X`'s.
    pub fn parameter_problem(&self, name: &str, value: &ParameterValue, overrides: &[Parameter]) -> Option<String> {
        let mut now: HashMap<String, ParameterValue> =
            self.parameters.iter().map(|p| (p.name.clone(), p.value.clone())).collect();
        if !now.contains_key(name) {
            return Some(format!("No Subassembly Parameter '{name}' is in this piece"));
        }
        for p in overrides {
            if let Some(slot) = now.get_mut(&p.name) {
                *slot = p.value.clone();
            }
        }
        // The file as it stands: its broken parameters are not this edit's.
        let already_broken: Vec<String> = {
            let resolver = ParameterResolver {
                defs: &now,
                types: &self.parameters,
                values: std::cell::RefCell::new(HashMap::new()),
                path: std::cell::RefCell::new(Vec::new()),
                problem: std::cell::RefCell::new(None),
            };
            self.parameters
                .iter()
                .filter(|parameter| resolver.value(&parameter.name).is_err())
                .map(|parameter| parameter.name.clone())
                .collect()
        };
        now.insert(name.to_owned(), value.clone());
        let resolver = ParameterResolver {
            defs: &now,
            types: &self.parameters,
            values: std::cell::RefCell::new(HashMap::new()),
            path: std::cell::RefCell::new(Vec::new()),
            problem: std::cell::RefCell::new(None),
        };
        // The edited cell's own reason first: it is the one being typed in.
        if let Some(problem) = resolver.value(name).err() {
            return Some(problem.0);
        }
        self.parameters
            .iter()
            .filter(|parameter| parameter.name != name && !already_broken.contains(&parameter.name))
            .find_map(|parameter| resolver.value(&parameter.name).err().map(|error| error.0))
    }

    /// The file's checks and its bones with values resolved, ready to be
    /// named into an assembly. `overrides` replace named numbers by name
    /// (an assembly piece's values).
    fn checked(&self, overrides: &[Parameter]) -> Result<CheckedSubassembly> {
        if self.version != VERSION && self.version != LOGIC_VERSION {
            return err(format!(
                "Subassembly version {} is not supported (this build reads versions {VERSION} and {LOGIC_VERSION})",
                self.version
            ));
        }
        if self.name.trim().is_empty() {
            return err("The subassembly name is empty");
        }
        let logic = self.logic()?;
        if logic.as_ref().is_some_and(|l| !l.when.is_empty()) && self.version < LOGIC_VERSION {
            return err(format!(
                "The subassembly has a logic block, which needs file version {LOGIC_VERSION}; this file is version {}",
                self.version
            ));
        }
        let parameters = self.parameters_by_name(overrides)?;

        let mut target_kinds: HashMap<&str, TargetKind> = HashMap::new();
        for t in &self.targets {
            if t.name.trim().is_empty() {
                return err("A target name is empty");
            }
            if target_kinds.insert(t.name.as_str(), t.kind).is_some() {
                return err(format!("Target '{}' is defined twice", t.name));
            }
        }

        let mut seen = vec![ORIGIN.to_owned()];
        let mut points = Vec::with_capacity(self.points.len());
        for p in &self.points {
            if p.name.trim().is_empty() {
                return err("A point name is empty");
            }
            if seen.iter().any(|s| s.eq_ignore_ascii_case(&p.name)) {
                return err(format!("Point name '{}' is used twice", p.name));
            }
            let from = p.from.as_deref().unwrap_or(ORIGIN);
            if !seen.iter().any(|s| s == from) {
                return err(format!("Point '{}' starts from '{from}', which is not defined before it", p.name));
            }
            check_codes(&p.codes, || format!("Point '{}'", p.name))?;
            self.check_intersection(points.len(), &p.name, &p.rule)?;
            let (rule, values) = self.resolve_rule(points.len(), p, &parameters)?;
            if let Some(problem) = point_target_problem(p, &target_kinds) {
                return err(problem);
            }
            seen.push(p.name.clone());
            points.push(ResolvedPoint {
                name: p.name.clone(),
                codes: p.codes.iter().map(|c| c.trim().to_owned()).collect(),
                line_by_name: p.line_by_name,
                from: p.from.clone(),
                rule,
                reverse: p.reverse,
                superelevation: p.superelevation,
                shoulder: p.shoulder,
                mark: p.mark,
                target: p.target.clone(),
                elevation_target: p.elevation_target.clone(),
                when: None,
                values,
                auxiliary: p.auxiliary,
            });
        }

        if let Some(logic) = &logic {
            self.attach_conditions(logic, &parameters, &self.parameter_words(overrides), &target_kinds, &mut points)?;
        }

        for (i, l) in self.links.iter().enumerate() {
            let lno = i + 1;
            if l.from.trim().is_empty() || l.to.trim().is_empty() {
                return err(format!("Link {lno} has an empty point name"));
            }
            if l.from == l.to {
                return err(format!("Link {lno} joins point '{}' to itself", l.from));
            }
            if let Some(n) = [&l.from, &l.to].into_iter().find(|n| !seen.iter().any(|s| s == *n)) {
                return err(format!("Link {lno} uses an unknown point '{n}'"));
            }
            check_codes(&l.codes, || format!("Link {lno}"))?;
        }

        let mut shapes = Vec::with_capacity(self.shapes.len());
        for s in &self.shapes {
            if s.name.trim().is_empty() {
                return err("A shape name is empty");
            }
            if let Some(code) = &s.code {
                if code.trim().is_empty() {
                    return err(format!("Shape '{}' has an empty code", s.name));
                }
            }
            if s.points.len() < 3 {
                return err(format!("Shape '{}' needs at least three points", s.name));
            }
            if let Some(n) = s.points.iter().find(|n| !seen.iter().any(|s| s == *n)) {
                return err(format!("Shape '{}' uses an unknown point '{n}'", s.name));
            }
            if let Some(n) = s.points.iter().find(|n| self.points.iter().any(|p| p.auxiliary && p.name == **n)) {
                return err(format!(
                    "Shape '{}' uses auxiliary point '{n}'; a shape is corridor output, and an auxiliary point never is",
                    s.name
                ));
            }
            shapes.push(Shape { name: s.name.clone(), material: s.code.clone(), points: s.points.clone(), look: s.look.clone() });
        }

        // The kept drawing must be sound too, as far as this build reads it.
        for (i, e) in self.geometry.iter().enumerate() {
            local_entity(e, [0.0, 0.0], i + 1)?;
        }

        Ok(CheckedSubassembly { points, links: self.links.clone(), shapes, rme: self.rme_tags() })
    }

    /// The shapes, links and points that carry RME codes (SPEC F5), by the
    /// file's own point names. Auxiliary geometry is never output, so its
    /// codes measure nothing and are left out.
    pub fn rme_tags(&self) -> Vec<crate::corridor::RmeTag> {
        use crate::corridor::{RmeKind, RmeTag};
        let auxiliary = |n: &str| self.points.iter().any(|p| p.auxiliary && p.name == n);
        let mut out = Vec::new();
        for s in &self.shapes {
            let codes = clean_rme_codes(&s.rme);
            if !codes.is_empty() {
                out.push(RmeTag { kind: RmeKind::Shape, name: s.name.clone(), points: s.points.clone(), codes, mark: Mark::Always });
            }
        }
        for l in self.links.iter().filter(|l| !l.auxiliary && !auxiliary(&l.from) && !auxiliary(&l.to)) {
            let codes = clean_rme_codes(&l.rme);
            if !codes.is_empty() {
                out.push(RmeTag { kind: RmeKind::Link, name: rme_link_name(&l.from, &l.to), points: vec![l.from.clone(), l.to.clone()], codes, mark: l.mark });
            }
        }
        for p in self.points.iter().filter(|p| !p.auxiliary) {
            let codes = clean_rme_codes(&p.rme);
            if !codes.is_empty() {
                out.push(RmeTag { kind: RmeKind::Point, name: p.name.clone(), points: vec![p.name.clone()], codes, mark: Mark::Always });
            }
        }
        out
    }

    /// The file's `logic` block, if it has one. `null` or an empty object or
    /// array is no block; a block this build cannot read (an unknown shape or
    /// block version) is an error, not something to ignore.
    pub fn logic(&self) -> Result<Option<Logic>> {
        let value = match &self.logic {
            None | Some(serde_json::Value::Null) => return Ok(None),
            Some(serde_json::Value::Object(m)) if m.is_empty() => return Ok(None),
            Some(serde_json::Value::Array(a)) if a.is_empty() => return Ok(None),
            Some(v) => v,
        };
        let logic: Logic = serde_json::from_value(value.clone()).map_err(|e| {
            crate::Error(format!(
                "The subassembly has a logic block this build does not understand ({e}); only geometry, points, links, codes, values and conditions are supported"
            ))
        })?;
        if logic.version != LOGIC_BLOCK_VERSION {
            return err(format!(
                "The subassembly's logic block is version {}, which this build does not understand (it reads version {LOGIC_BLOCK_VERSION})",
                logic.version
            ));
        }
        Ok(Some(logic))
    }

    /// Put `logic` in the file, which becomes file version [`LOGIC_VERSION`]
    /// (an older build refuses it with its version message). An empty block
    /// clears the logic and returns a file with none to its old version.
    pub fn set_logic(&mut self, mut logic: Logic) {
        // The side is kept as its keyword: `side == -1` is stored
        // `side == left`. Not in a file with a parameter of that name,
        // where the word could not be read as the side.
        if !self.parameters.iter().any(|p| matches!(p.name.as_str(), "side" | "left" | "right")) {
            for entry in &mut logic.when {
                entry.condition = crate::pkt::expr::side_keywords(&entry.condition);
            }
        }
        if logic.when.is_empty() {
            self.logic = None;
            self.version = VERSION;
        } else {
            self.logic = serde_json::to_value(&logic).ok();
            self.version = LOGIC_VERSION;
        }
    }

    /// Check each entry of `logic` and hang its condition on its point.
    fn attach_conditions(
        &self,
        logic: &Logic,
        parameters: &HashMap<&str, f64>,
        words: &HashMap<&str, String>,
        target_kinds: &HashMap<&str, TargetKind>,
        points: &mut [ResolvedPoint],
    ) -> Result<()> {
        for entry in &logic.when {
            let Some(index) = self.points.iter().position(|p| p.name == entry.point) else {
                return err(format!("The logic block gives a condition to '{}', which is not a point of the file", entry.point));
            };
            if points[index].when.is_some() {
                return err(format!("The logic block gives point '{}' two conditions; join them with 'and' or 'or'", entry.point));
            }
            match self.check_condition(index, &entry.condition, parameters, words, target_kinds) {
                Ok(resolved) => points[index].when = Some(resolved),
                Err(what) => return err(format!("Condition of point '{}' ('{}'): {what}", entry.point, entry.condition)),
            }
        }
        Ok(())
    }

    /// Check `text` as the condition of the point at `index` and work its
    /// parameters out: the reason it is refused, without the point's name.
    fn check_condition(
        &self,
        index: usize,
        text: &str,
        parameters: &HashMap<&str, f64>,
        words: &HashMap<&str, String>,
        target_kinds: &HashMap<&str, TargetKind>,
    ) -> std::result::Result<ResolvedCondition, String> {
        if text.trim().is_empty() {
            return Err("the condition is empty; leave the point out of the logic block to place it always".into());
        }
        if let Err(e) = crate::pkt::expr::check_condition_syntax(text) {
            return Err(e.0);
        }
        let mut resolved = ResolvedCondition { text: text.to_owned(), params: Vec::new(), points: Vec::new(), targets: Vec::new(), found: Vec::new() };
        let names = crate::pkt::expr::condition_names(text);
        // Text and Choice values and the words compared with them read as
        // numbers that are equal exactly when the texts are (any case), so
        // `=` and `!=` compare them; `<` and `>` mean nothing for them.
        let reads_text = names.iter().any(|n| words.contains_key(n));
        let choice_word = |word: &str| self.parameters.iter().any(|p| p.kind == ParamType::Choice && p.choices.iter().any(|c| c.trim().eq_ignore_ascii_case(word)));
        let mut texts: Vec<String> = Vec::new();
        let mut code = |t: &str| -> f64 {
            let t = t.trim().to_lowercase();
            let at = texts.iter().position(|x| *x == t).unwrap_or_else(|| {
                texts.push(t);
                texts.len() - 1
            });
            TEXT_CODE_BASE + at as f64
        };
        for name in names {
            if let Some((base, attr)) = name.rsplit_once('.') {
                let attr = attr.to_ascii_uppercase();
                if crate::corridor::is_super_reading(base, &attr) {
                    // The side's superelevation: 0 where the corridor has none.
                } else if base == ORIGIN || self.points.iter().position(|p| p.name == base).is_some_and(|i| i < index) {
                    if !POINT_ATTRIBUTES.contains(&attr.as_str()) {
                        return Err(format!("'{name}' is not a point reading; use .Y, .OFFSET, .CUT or .FILL"));
                    }
                    if !resolved.points.iter().any(|b| b == base) {
                        resolved.points.push(base.to_owned());
                    }
                } else if self.points.iter().any(|p| p.name == base) {
                    return Err(format!(
                        "'{name}' reads point '{base}', which is not placed before '{}'; a condition can read only earlier points",
                        self.points[index].name
                    ));
                } else if let Some(kind) = target_kinds.get(base) {
                    if attr == "FOUND" {
                        let follows = |p: &PointTemplate| p.target.as_deref() == Some(base) || p.elevation_target.as_deref() == Some(base);
                        let Some(follower) = self.points.iter().find(|p| follows(p)) else {
                            return Err(format!("target '{base}' is followed by no point, so it is never looked for"));
                        };
                        if !resolved.found.iter().any(|(slot, _, _)| slot == base) {
                            resolved.found.push((base.to_owned(), follower.name.clone(), *kind));
                        }
                        continue;
                    }
                    if *kind != TargetKind::Offset || attr != "OFFSET" {
                        return Err(format!(
                            "'{name}': a target is read as '{base}.FOUND', or '{base}.OFFSET' for an offset target"
                        ));
                    }
                    let Some(follower) = self.points.iter().find(|p| p.target.as_deref() == Some(base)) else {
                        return Err(format!("target '{base}' is followed by no point, so it has no offset to read"));
                    };
                    if !resolved.targets.iter().any(|(slot, _)| slot == base) {
                        resolved.targets.push((base.to_owned(), follower.name.clone()));
                    }
                } else {
                    return Err(format!("'{name}' names '{base}', which is neither an earlier point nor a target"));
                }
            } else if matches!(name, "side" | "left" | "right") {
                // The word is the side here, so a parameter of that name
                // can never be read: refusing says why instead of
                // silently reading one meaning for the other.
                if parameters.contains_key(name) {
                    return Err(format!("'{name}' is both a parameter of this file and the side word; rename the parameter"));
                }
            } else if let Some(&value) = parameters.get(name) {
                let value = words.get(name).map_or(value, |t| code(t));
                if !resolved.params.iter().any(|(n, _)| n == name) {
                    resolved.params.push((name.to_owned(), value));
                }
            } else if self.points.iter().any(|p| p.name == name) || name == ORIGIN {
                return Err(format!("'{name}' is a point; read its '.Y', '.OFFSET', '.CUT' or '.FILL'"));
            } else if let Some(b) = matches!(name, "true" | "false").then(|| name == "true") {
                resolved.params.push((name.to_owned(), f64::from(u8::from(b))));
            } else if name == "none" {
                resolved.params.push((name.to_owned(), 0.0));
            } else if reads_text || choice_word(name) {
                let value = code(name);
                resolved.params.push((name.to_owned(), value));
            } else {
                return Err(format!(
                    "'{name}' is not a parameter, 'side', 'left' or 'right', nor a choice of a Choice parameter"
                ));
            }
        }
        Ok(resolved)
    }

    /// Named numbers, refusing an empty, duplicated or non-finite one, with
    /// `overrides` (an assembly piece's values) put on top. Each name is
    /// worked out once, following expressions over the others, so a cycle,
    /// an unknown name or a result that is not finite is refused, naming
    /// the parameter.
    fn parameters_by_name(&self, overrides: &[Parameter]) -> Result<HashMap<&str, f64>> {
        let mut defs: HashMap<String, ParameterValue> = HashMap::new();
        for p in &self.parameters {
            if p.name.trim().is_empty() {
                return err("A parameter name is empty");
            }
            if let ParameterValue::Number(v) = &p.value {
                if !v.is_finite() {
                    return err(format!("Parameter '{}' is not a finite number", p.name));
                }
            }
            if let Some(problem) = p.type_problem() {
                return err(problem);
            }
            if defs.insert(p.name.clone(), p.value.clone()).is_some() {
                return err(format!("Parameter '{}' is defined twice", p.name));
            }
        }
        for p in overrides {
            if p.name.trim().is_empty() {
                return err("A value name is empty");
            }
            if let ParameterValue::Number(v) = &p.value {
                if !v.is_finite() {
                    return err(format!("The value for '{}' is not a finite number", p.name));
                }
            }
            let Some(slot) = defs.get_mut(&p.name) else {
                return err(format!(
                    "The assembly gives '{}' a value, but subassembly '{}' has no Subassembly Parameter '{}'",
                    p.name, self.name, p.name
                ));
            };
            *slot = p.value.clone();
        }
        let resolver = ParameterResolver {
            defs: &defs,
            types: &self.parameters,
            values: std::cell::RefCell::new(HashMap::new()),
            path: std::cell::RefCell::new(Vec::new()),
            problem: std::cell::RefCell::new(None),
        };
        let mut map = HashMap::new();
        for p in &self.parameters {
            let value = resolver.value(&p.name)?;
            map.insert(p.name.as_str(), value);
        }
        Ok(map)
    }

    /// The text of each Text and Choice parameter, with `overrides` on top,
    /// as a condition compares it (`CurbType = Mountable`).
    fn parameter_words(&self, overrides: &[Parameter]) -> HashMap<&str, String> {
        self.parameters
            .iter()
            .filter_map(|p| {
                let value = overrides.iter().find(|o| o.name == p.name).map_or(&p.value, |o| &o.value);
                p.typed_text(value).map(|t| (p.name.as_str(), t))
            })
            .collect()
    }

    /// Every Subassembly Parameter's value, in the file's order, with
    /// `overrides` (an assembly piece's values) on top: what the piece
    /// places with. Refused as resolving the piece refuses it.
    pub fn parameter_values(&self, overrides: &[Parameter]) -> Result<Vec<(String, f64)>> {
        let map = self.parameters_by_name(overrides)?;
        Ok(self.parameters.iter().map(|p| (p.name.clone(), map[p.name.as_str()])).collect())
    }

    /// Write the subassembly as pretty JSON, making the folder if needed.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| crate::Error(format!("Cannot create {}: {e}", dir.display())))?;
        }
        let text = crate::finite::json(self, true, &path.display().to_string()).map_err(crate::Error)?;
        // A failed write (disk full, read-only file) must leave the file as
        // it was: saving a page of a library over a half file would lose the
        // piece for the composer and every corridor that places it.
        crate::project::write_atomic(path, text).map_err(crate::Error)
    }

    /// Read and check a subassembly file. The version is read before the
    /// rest, so a file from a newer build (whose shape this build may not
    /// parse) is refused as an unsupported version, not with a parse error.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).map_err(|e| crate::Error(format!("Cannot read {}: {e}", path.display())))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(VERSION) || v == u64::from(LOGIC_VERSION) => {}
            Some(v) => {
                return err(format!(
                    "{}: Subassembly version {v} is not supported (this build reads versions {VERSION} and {LOGIC_VERSION})",
                    path.display()
                ))
            }
            None => return err(format!("{}: the subassembly file has no version number", path.display())),
        }
        let sub: Self =
            serde_json::from_value(value).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        sub.validate().map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        Ok(sub)
    }
}

/// Turn one checked subassembly into the corridor's component: names by
/// code and the assigned side, `below` from the link codes, the attach
/// point in place of `Origin`. Returns the component and the
/// local-name → placed-name map (the mirror pass pairs the two).
fn build_component(
    name: &str,
    checked: &CheckedSubassembly,
    side: Side,
    attach: &str,
    used: &mut Vec<String>,
    codes: &PCodeLibrary,
) -> (Component, HashMap<String, String>) {
    let suffix = match side {
        Side::Left => "L",
        Side::Right => "R",
    };
    let mut names = HashMap::new();
    let mut also = Vec::new();
    // A library code: its spelling, and whether it takes the side; an
    // unknown one (a warning elsewhere) is named as written.
    let line_name = |code: &'_ str| -> (String, bool) {
        match codes.find_point(code) {
            Some(found) => (found.name.clone(), found.side),
            None => (code.to_owned(), true),
        }
    };
    for p in &checked.points {
        let written: Vec<&str> = p.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
        let (base, with_side) = match written.first() {
            // The tick, or no code at all: the point's own name.
            _ if p.line_by_name => (p.name.clone(), true),
            None => (p.name.clone(), true),
            Some(code) => line_name(code),
        };
        let placed = unique_name(&base, with_side.then_some(suffix), used);
        // Each further code: a feature line of its own along the point
        // (auxiliary points make none).
        if !p.line_by_name && !p.auxiliary {
            for code in written.iter().skip(1) {
                let (base, with_side) = line_name(code);
                also.push((unique_name(&base, with_side.then_some(suffix), used), placed.clone()));
            }
        }
        names.insert(p.name.clone(), placed);
    }
    let placed = |local: &str| {
        if local == ORIGIN {
            attach.to_owned()
        } else {
            names.get(local).cloned().unwrap_or_else(|| local.to_owned())
        }
    };
    let mut links = Vec::with_capacity(checked.links.len());
    let mut link_codes = Vec::with_capacity(checked.links.len());
    let mut link_more_codes = Vec::with_capacity(checked.links.len());
    let mut link_marks = Vec::with_capacity(checked.links.len());
    let mut top: Vec<String> = Vec::new();
    let mut linked: Vec<String> = Vec::new();
    // Auxiliary geometry is never output: an auxiliary link, and any link
    // with an auxiliary point at an end, stays out of the corridor. (A
    // shape cannot use an auxiliary point: `checked` refuses it.)
    let auxiliary = |local: &str| checked.points.iter().any(|p| p.auxiliary && p.name == local);
    for l in checked.links.iter().filter(|l| !l.auxiliary && !auxiliary(&l.from) && !auxiliary(&l.to)) {
        let a = placed(&l.from);
        let b = placed(&l.to);
        let is_top = l.has_code(TOP_LINK);
        if is_top {
            top.push(a.clone());
            top.push(b.clone());
        }
        linked.push(a.clone());
        linked.push(b.clone());
        links.push([a, b]);
        // The library's spelling, so `Top`, `TOP` and `top` name one
        // corridor surface; an unknown code stays as written (a warning).
        let mut spelled = l.codes.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).map(|c| codes.find_link(c).unwrap_or(c).to_owned());
        link_codes.push(spelled.next());
        link_more_codes.push(spelled.collect());
        link_marks.push(l.mark);
    }
    let points = checked
        .points
        .iter()
        .map(|p| {
            let point_name = names[&p.name].clone();
            let from = match p.from.as_deref() {
                None if attach == ORIGIN => None,
                None => Some(attach.to_owned()),
                Some(local) => Some(placed(local)),
            };
            let is_linked = linked.contains(&point_name);
            let is_top = top.contains(&point_name);
            ComponentPoint {
                name: point_name,
                from,
                rule: p.rule.renamed(&placed),
                reverse: p.reverse,
                below: is_linked && !is_top,
                superelevation: p.superelevation,
                shoulder: p.shoulder,
                mark: p.mark,
                when: p.when.as_ref().map(|w| Condition {
                    text: w.text.clone(),
                    params: w.params.clone(),
                    points: w.points.iter().map(|local| (local.clone(), placed(local))).collect(),
                    targets: w.targets.iter().map(|(slot, local)| (slot.clone(), placed(local))).collect(),
                    found: w.found.iter().map(|(slot, local, kind)| (slot.clone(), placed(local), *kind)).collect(),
                }),
                values: p.values.iter().map(|v| v.placed(&placed)).collect(),
                auxiliary: p.auxiliary,
            }
        })
        .collect();
    let shapes = checked
        .shapes
        .iter()
        .map(|s| Shape {
            name: s.name.clone(),
            material: s.material.clone(),
            points: s.points.iter().map(|n| placed(n)).collect(),
            look: s.look.clone(),
        })
        .collect();
    let rme = checked.rme.iter().map(|t| crate::corridor::RmeTag { points: t.points.iter().map(|n| placed(n)).collect(), ..t.clone() }).collect();
    (Component { name: name.to_owned(), side, points, links, link_codes, link_marks, shapes, also, link_more_codes, rme }, names)
}

/// Check a point's or link's codes: none blank, none twice (ignoring case).
fn check_codes(codes: &[String], what: impl Fn() -> String) -> Result<()> {
    for (i, code) in codes.iter().enumerate() {
        if code.trim().is_empty() {
            return err(format!("{} has an empty code", what()));
        }
        if codes[..i].iter().any(|c| c.trim().eq_ignore_ascii_case(code.trim())) {
            return err(format!("{} has the code '{}' twice", what(), code.trim()));
        }
    }
    Ok(())
}

/// `base` with `suffix`, made unique among `used` (ignoring case): a
/// second use on the same side gets a number, `ETW_R`, `ETW_R2`, ... A
/// code with no side gets no suffix: `CL`, `CL2`, ...
fn unique_name(base: &str, suffix: Option<&str>, used: &mut Vec<String>) -> String {
    let stem = match suffix {
        Some(suffix) => format!("{base}_{suffix}"),
        None => base.to_owned(),
    };
    let mut name = stem.clone();
    let mut n = 1;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
        n += 1;
        name = format!("{stem}{n}");
    }
    used.push(name.clone());
    name
}

/// Why a point's target slots are refused, if they are: an undeclared slot,
/// an elevation slot naming another kind, or a kind that cannot drive the
/// point's rule. `None` when both slots are fine or absent.
fn point_target_problem(p: &PointTemplate, kinds: &HashMap<&str, TargetKind>) -> Option<String> {
    // `target` takes any kind the rule can use; `elevation_target` is the
    // second slot a Civil 3D PKT point can carry and must be an elevation
    // slot.
    for (slot, must_be_elevation) in [(&p.target, false), (&p.elevation_target, true)] {
        let Some(slot) = slot else { continue };
        let Some(&kind) = kinds.get(slot.as_str()) else {
            return Some(format!("Point '{}' uses target '{slot}', which is not declared", p.name));
        };
        if must_be_elevation && kind != TargetKind::Elevation {
            return Some(format!(
                "Point '{}' uses '{slot}' as its elevation target, but it is declared as {} target",
                p.name,
                target_kind_name(kind)
            ));
        }
        if !target_fits(kind, &p.rule) {
            return Some(match kind {
                TargetKind::Offset => format!(
                    "Point '{}' has an offset target, but its rule has no horizontal distance to target",
                    p.name
                ),
                TargetKind::Elevation => format!(
                    "Point '{}' has an elevation target, but a daylight ignores elevation targets",
                    p.name
                ),
                TargetKind::Surface => format!(
                    "Point '{}' has a surface target, but its rule does not use the ground",
                    p.name
                ),
            });
        }
    }
    None
}

/// A target kind's name in messages, with its article.
fn target_kind_name(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Offset => "an offset",
        TargetKind::Elevation => "an elevation",
        TargetKind::Surface => "a surface",
    }
}

/// Whether a target slot of this kind can drive this rule.
fn target_fits(kind: TargetKind, rule: &RuleTemplate) -> bool {
    match kind {
        TargetKind::Surface => matches!(rule, RuleTemplate::DeltaXOnSurface { .. } | RuleTemplate::SlopeToSurface { .. } | RuleTemplate::SideSlope { .. }),
        TargetKind::Offset => matches!(
            rule,
            RuleTemplate::DeltaXY { .. }
                | RuleTemplate::DeltaXAngle { .. }
                | RuleTemplate::DeltaXSlope { .. }
                | RuleTemplate::DeltaXOnSurface { .. }
                | RuleTemplate::Depth { .. }
                | RuleTemplate::WidthSlope { .. }
        ),
        TargetKind::Elevation => !matches!(rule, RuleTemplate::SlopeToSurface { .. } | RuleTemplate::SideSlope { .. } | RuleTemplate::Intersection { .. }),
    }
}

/// The rule drawn geometry gives a segment: vertical is a depth, anything
/// else a width and slope.
fn segment_rule(dx: f64, dy: f64, polyline: usize, vertex: usize) -> Result<RuleTemplate> {
    if dx.abs() <= MERGE_TOLERANCE {
        if dy.abs() <= MERGE_TOLERANCE {
            return err(format!("Polyline {polyline} has the same point twice at vertex {vertex}"));
        }
        Ok(RuleTemplate::Depth { depth: ParamValue::Number(-dy) })
    } else {
        Ok(RuleTemplate::WidthSlope { width: ParamValue::Number(dx), slope: ParamValue::Number(dy / dx * 100.0) })
    }
}

/// Validate one entity and move it into origin-relative coordinates.
fn local_entity(e: &Entity, origin: [f64; 2], n: usize) -> Result<Entity> {
    fn shift(p: [f64; 2], origin: [f64; 2], what: &str) -> Result<[f64; 2]> {
        if !p[0].is_finite() || !p[1].is_finite() {
            err(format!("{what} is not a finite point"))
        } else {
            Ok([p[0] - origin[0], p[1] - origin[1]])
        }
    }
    fn radius(radius: f64, n: usize, what: &str) -> Result<()> {
        if !radius.is_finite() || radius <= 0.0 {
            err(format!("{what} {n} has a radius that is not a positive number"))
        } else {
            Ok(())
        }
    }
    fn segments(segments: u32, least: u32, n: usize, what: &str) -> Result<()> {
        if segments < least {
            err(format!("{what} {n} needs at least {}", crate::format::plural(least, "segment")))
        } else if segments > MAX_CURVE_SEGMENTS {
            err(format!("{what} {n} has {segments} segments; the most is {MAX_CURVE_SEGMENTS}"))
        } else {
            Ok(())
        }
    }
    match e {
        Entity::Line { start, end } => {
            let start = shift(*start, origin, &format!("Line {n}'s start"))?;
            let end = shift(*end, origin, &format!("Line {n}'s end"))?;
            if near(start, end) {
                return err(format!("Line {n} has the same point twice"));
            }
            Ok(Entity::Line { start, end })
        }
        Entity::Polyline { vertices, closed } => {
            if vertices.len() < 2 {
                return err(format!("Polyline {n} has fewer than two vertices"));
            }
            let mut local = Vec::with_capacity(vertices.len());
            for (i, p) in vertices.iter().enumerate() {
                local.push(shift(*p, origin, &format!("Polyline {n} vertex {}", i + 1))?);
            }
            for i in 1..local.len() {
                if near(local[i - 1], local[i]) {
                    return err(format!("Polyline {n} has the same point twice at vertex {}", i + 1));
                }
            }
            // A closed polyline may repeat its first vertex; keep one copy.
            if *closed && local.len() >= 2 && near(local[local.len() - 1], local[0]) {
                local.pop();
            }
            if local.len() < 2 {
                return err(format!("Polyline {n} has fewer than two vertices"));
            }
            Ok(Entity::Polyline { vertices: local, closed: *closed })
        }
        Entity::Arc { center, radius: r, start_angle, end_angle, segments: segs } => {
            let center = shift(*center, origin, &format!("Arc {n}'s centre"))?;
            radius(*r, n, "Arc")?;
            if !start_angle.is_finite() || !end_angle.is_finite() {
                return err(format!("Arc {n} has an angle that is not a finite number"));
            }
            if (end_angle - start_angle).rem_euclid(360.0) <= 1e-9 {
                return err(format!("Arc {n} starts and ends at the same angle (use a circle for a full curve)"));
            }
            segments(*segs, 1, n, "Arc")?;
            Ok(Entity::Arc {
                center,
                radius: *r,
                start_angle: *start_angle,
                end_angle: *end_angle,
                segments: *segs,
            })
        }
        Entity::Circle { center, radius: r, segments: segs } => {
            let center = shift(*center, origin, &format!("Circle {n}'s centre"))?;
            radius(*r, n, "Circle")?;
            segments(*segs, 3, n, "Circle")?;
            Ok(Entity::Circle { center, radius: *r, segments: *segs })
        }
    }
}

/// One validated entity as the vertices the bones are made from; a closed
/// entity ends on its first vertex.
fn entity_polyline(e: &Entity) -> Vec<[f64; 2]> {
    match e {
        Entity::Line { start, end } => vec![*start, *end],
        Entity::Polyline { vertices, closed } => {
            let mut v = vertices.clone();
            if *closed {
                v.push(v[0]);
            }
            v
        }
        Entity::Arc { center, radius, start_angle, end_angle, segments } => {
            let sweep = (end_angle - start_angle).rem_euclid(360.0);
            (0..=*segments)
                .map(|i| {
                    let a = (start_angle + sweep * f64::from(i) / f64::from(*segments)).to_radians();
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect()
        }
        Entity::Circle { center, radius, segments } => {
            let mut v: Vec<[f64; 2]> = (0..*segments)
                .map(|i| {
                    let a = (360.0 * f64::from(i) / f64::from(*segments)).to_radians();
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect();
            v.push(v[0]);
            v
        }
    }
}

/// Whether two points are within [`MERGE_TOLERANCE`] on both axes.
fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() <= MERGE_TOLERANCE && (a[1] - b[1]).abs() <= MERGE_TOLERANCE
}

/// One piece of an assembly: a subassembly placed at an already-placed
/// point, with values for its named numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Piece {
    /// The subassembly's name in the library or the project.
    pub subassembly: String,
    /// The side the piece is assigned to; absent uses the subassembly's own
    /// side. The assignment side names the feature lines (`EOP_L`) and the
    /// mirror copy takes the other side.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// The feature-line name to attach the piece's origin to (`ETW_R`,
    /// `Origin`); the centreline when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attach: Option<String>,
    /// Values for the subassembly's named numbers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<Parameter>,
    /// Also place a mirrored copy on the other side (the window's Mirror).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
}

/// A placed point that follows one of its piece's generic target slots.
/// A mirrored copy has its own slot: the two sides of a road follow different
/// lines, so each side is mapped separately.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotUse {
    /// The piece, counted from 1.
    pub piece: usize,
    pub slot: String,
    /// The slot of the piece's mirrored copy rather than of the piece itself.
    pub mirrored: bool,
    pub kind: TargetKind,
    /// The placed point's name in the corridor's assembly.
    pub point: String,
    /// The point's elevation slot rather than its offset or surface slot.
    pub elevation: bool,
}

/// One assembly file: pieces stacked from the centreline. Resolving it needs
/// the subassembly files it names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssemblyFile {
    pub version: u32,
    pub name: String,
    pub pieces: Vec<Piece>,
}

impl AssemblyFile {
    /// The whole assembly under a new `name` (the Composer's Copy
    /// assembly…): the same pieces, values, sides and attach points.
    pub fn copied(&self, name: &str) -> AssemblyFile {
        AssemblyFile { name: name.to_owned(), ..self.clone() }
    }

    /// Check the file's structure. Point names and values against actual
    /// subassemblies are checked by [`Self::resolve`], which has them.
    pub fn validate(&self) -> Result<()> {
        if self.version != ASSEMBLY_VERSION {
            return err(format!(
                "Assembly version {} is not supported (this build reads version {ASSEMBLY_VERSION})",
                self.version
            ));
        }
        if self.name.trim().is_empty() {
            return err("The assembly name is empty");
        }
        if self.pieces.is_empty() {
            return err("The assembly has no pieces");
        }
        for (i, p) in self.pieces.iter().enumerate() {
            let n = i + 1;
            if p.subassembly.trim().is_empty() {
                return err(format!("Piece {n} names no subassembly"));
            }
            if let Some(attach) = &p.attach {
                if attach.trim().is_empty() {
                    return err(format!("Piece {n} attaches to an empty point name"));
                }
            }
            let mut names: Vec<&str> = Vec::new();
            for v in &p.values {
                if v.name.trim().is_empty() {
                    return err(format!("Piece {n} has a value with an empty name"));
                }
                if let ParameterValue::Number(number) = &v.value {
                    if !number.is_finite() {
                        return err(format!("Piece {n}'s value '{}' is not a finite number", v.name));
                    }
                }
                if names.iter().any(|s| s.eq_ignore_ascii_case(&v.name)) {
                    return err(format!("Piece {n} gives '{}' a value twice", v.name));
                }
                names.push(v.name.as_str());
            }
        }
        Ok(())
    }

    /// Check the file and return the [`Assembly`] the corridor places, with
    /// `subassemblies` as the pieces it may use (by name, ignoring case when
    /// exactly one matches). The built-in P-code library names the feature
    /// lines; use [`Self::resolve_with`] for a loaded one.
    pub fn resolve(&self, subassemblies: &[Subassembly]) -> Result<Assembly> {
        self.resolve_with(subassemblies, &PCodeLibrary::default())
    }

    /// [`Self::resolve`] with the shared P-code library, which decides
    /// which codes take the assignment side (`CL` takes none).
    pub fn resolve_with(&self, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<Assembly> {
        self.resolve_slots(subassemblies, codes).map(|(a, _)| a)
    }

    /// [`Self::resolve_with`] and the generic target slots the placed points
    /// use, by piece, so a corridor can map each slot to an actual line.
    pub fn resolve_slots(&self, subassemblies: &[Subassembly], codes: &PCodeLibrary) -> Result<(Assembly, Vec<SlotUse>)> {
        self.validate()?;
        let mut uses = Vec::new();
        let mut components = Vec::new();
        let mut used = vec![ORIGIN.to_owned()];
        // Placed point name → the name its mirrored copy got.
        let mut mirrored: HashMap<String, String> = HashMap::new();
        for (i, piece) in self.pieces.iter().enumerate() {
            let n = i + 1;
            let sub = find_subassembly(subassemblies, &piece.subassembly)?;
            let checked =
                sub.checked(&piece.values).map_err(|e| crate::Error(format!("Piece {n} ('{}'): {e}", sub.name)))?;
            let attach = piece.attach.as_deref().unwrap_or(ORIGIN);
            if !used.iter().any(|u| u == attach) {
                return err(format!(
                    "Piece {n} ('{}') attaches to '{attach}', which is not a point before it (points so far: {})",
                    sub.name,
                    used.join(", ")
                ));
            }
            let side = piece.side.unwrap_or(sub.side);
            let (name, copy_name) = piece_component_names(&sub.name, n);
            let (component, names) = build_component(&name, &checked, side, attach, &mut used, codes);
            let mut note = |names: &HashMap<String, String>, copy: bool| {
                for p in &checked.points {
                    for (slot, elevation) in [(&p.target, false), (&p.elevation_target, true)] {
                        let Some(slot) = slot else { continue };
                        let Some(def) = sub.targets.iter().find(|t| &t.name == slot) else { continue };
                        uses.push(SlotUse { piece: n, slot: slot.clone(), mirrored: copy, kind: def.kind, point: names[&p.name].clone(), elevation });
                    }
                }
            };
            note(&names, false);
            components.push(component);
            if piece.mirror {
                let other = match side {
                    Side::Left => Side::Right,
                    Side::Right => Side::Left,
                };
                // A whole side is mirrored when every piece is marked: the
                // copy attaches to the mirrored copy of its attach point.
                let copy_attach = mirrored.get(attach).cloned().unwrap_or_else(|| attach.to_owned());
                let (copy, copy_names) =
                    build_component(&copy_name, &checked, other, &copy_attach, &mut used, codes);
                for (local, placed) in &names {
                    if let Some(copy_placed) = copy_names.get(local) {
                        mirrored.insert(placed.clone(), copy_placed.clone());
                    }
                }
                note(&copy_names, true);
                components.push(copy);
            }
        }
        let assembly = Assembly { name: self.name.clone(), components };
        assembly.validate()?;
        Ok((assembly, uses))
    }

    /// The file with a corridor region's parameter overrides put on its
    /// pieces' values (replacing a value the piece gives, adding one it does
    /// not). A piece number not in the file is refused; a name the piece's
    /// subassembly lacks is refused when the copy resolves.
    pub fn with_overrides(&self, overrides: &[crate::corridor::ParamOverride]) -> Result<Self> {
        let mut out = self.clone();
        for o in overrides {
            let Some(piece) = o.piece.checked_sub(1).and_then(|i| out.pieces.get_mut(i)) else {
                return err(format!("The override of '{}' names piece {}, but '{}' has {} pieces", o.name, o.piece, self.name, self.pieces.len()));
            };
            if o.value.as_number().is_some_and(|v| !v.is_finite()) {
                return err(format!("The override of '{}' (piece {}) is not a finite number", o.name, o.piece));
            }
            match piece.values.iter_mut().find(|v| v.name == o.name) {
                Some(v) => v.value = o.value.clone(),
                None => piece.values.push(Parameter::new(o.name.clone(), o.value.clone())),
            }
        }
        Ok(out)
    }

    /// Write the assembly as pretty JSON, making the folder if needed.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| crate::Error(format!("Cannot create {}: {e}", dir.display())))?;
        }
        let text = crate::finite::json(self, true, &path.display().to_string()).map_err(crate::Error)?;
        // A failed write (disk full, read-only file) must leave the file as
        // it was: saving a page of a library over a half file would lose the
        // piece for the composer and every corridor that places it.
        crate::project::write_atomic(path, text).map_err(crate::Error)
    }

    /// Read and check an assembly file. The version is read first, as for a
    /// subassembly.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).map_err(|e| crate::Error(format!("Cannot read {}: {e}", path.display())))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        match value.get("version").and_then(serde_json::Value::as_u64) {
            Some(v) if v == u64::from(ASSEMBLY_VERSION) => {}
            Some(v) => {
                return err(format!(
                    "{}: Assembly version {v} is not supported (this build reads version {ASSEMBLY_VERSION})",
                    path.display()
                ))
            }
            None => return err(format!("{}: the assembly file has no version number", path.display())),
        }
        let assembly: Self =
            serde_json::from_value(value).map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        assembly.validate().map_err(|e| crate::Error(format!("{}: {e}", path.display())))?;
        Ok(assembly)
    }
}

/// The one subassembly called `name`: exact spelling first, then case
/// (ignoring case only when one matches).
pub fn find_subassembly<'a>(subassemblies: &'a [Subassembly], name: &str) -> Result<&'a Subassembly> {
    let name = name.trim();
    let exact: Vec<&Subassembly> = subassemblies.iter().filter(|s| s.name == name).collect();
    match exact.len() {
        1 => return Ok(exact[0]),
        0 => {}
        _ => return err(format!("Two subassemblies are named '{name}'")),
    }
    let folded: Vec<&Subassembly> = subassemblies.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).collect();
    match folded.len() {
        1 => Ok(folded[0]),
        0 => {
            let mut names: Vec<&str> = subassemblies.iter().map(|s| s.name.as_str()).collect();
            names.sort_by_key(|n| n.to_lowercase());
            err(match names.is_empty() {
                true => format!("No subassembly named '{name}' (none were given)"),
                false => format!("No subassembly named '{name}' (available: {})", names.join(", ")),
            })
        }
        _ => err(format!("Two subassemblies are named '{name}' (ignoring case)")),
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;

    /// A copy keeps the whole piece under its new name; the other side's
    /// copy flips only the side, so it places as the mirror image.
    #[test]
    fn a_copy_keeps_the_piece_and_the_other_side_places_mirrored() {
        let lane = crate::starter::subassemblies().into_iter().find(|s| s.name == "Lane").expect("the starter lane");
        assert_eq!(lane.side, Side::Right);
        let same = lane.copied("Lane 2", false);
        assert_eq!((same.name.as_str(), same.side), ("Lane 2", Side::Right));
        assert_eq!(Subassembly { name: lane.name.clone(), ..same.clone() }, lane, "nothing else changes");

        let left = lane.copied("Lane L", true);
        assert_eq!((left.name.as_str(), left.side), ("Lane L", Side::Left));
        assert_eq!(left.points, lane.points, "drawn outward-positive: the rules stay");
        assert_eq!(left.copied("Lane R", true).side, Side::Right);
        let placed = |s: &Subassembly| s.resolve().expect("resolves").place(None).expect("places").points;
        let (right, mirrored) = (placed(&lane), placed(&left));
        assert_eq!(right.len(), mirrored.len());
        assert!(right.iter().any(|(_, x, _)| x.abs() > 0.1), "the lane has width");
        for ((_, xr, yr), (_, xl, yl)) in right.iter().zip(&mirrored) {
            assert!((xr + xl).abs() < 1e-9 && (yr - yl).abs() < 1e-9, "({xr}, {yr}) against ({xl}, {yl})");
        }

        let asm = AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".into(), pieces: vec![] };
        assert_eq!(asm.copied("Road 2"), AssemblyFile { name: "Road 2".into(), ..asm });
    }
}
