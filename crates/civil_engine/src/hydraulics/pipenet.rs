// SPDX-License-Identifier: GPL-3.0-or-later
//! Gravity pipe networks (H4), Civil 3D Pipe Networks style: structures
//! (manholes, junctions, inlets, outfalls, headwalls) joined by pipes
//! (circular, or box), a parts list (standard sizes, materials, structure
//! defaults) and design rules (cover, slope, velocity, drop across a
//! structure, length, fill). Saved in
//! `<project>/hydraulics/pipes/<network>.json`; results of
//! [`super::pipecalc`] in `<network>.results.json`.
//!
//! Not from Road. Geometry:
//! - **Length** is 2D, between the structures' inside faces: the distance
//!   between the centres minus half of each structure's inside diameter
//!   (Civil 3D's "2D length - to inside edges"; outfalls and headwalls have
//!   no inside diameter). The inverts are at those faces.
//! - **Cover** is ground minus crown (invert + rise); the pipe wall is not
//!   counted.
//! - Flow runs from a pipe's `from` structure to its `to` structure. A
//!   structure has at most one outlet pipe (a gravity network branches
//!   upstream only), so each network is a set of trees ending at
//!   structures with no outlet (its outfalls).
//!
//! Layout ([`lay_inverts`]) works downstream: each pipe's upstream invert
//! is the highest that keeps the minimum cover at its upstream structure
//! and the drop rule against the pipes coming in there; its downstream
//! invert the highest that keeps the minimum cover there and the minimum
//! slope. A slope over the maximum lowers the upstream invert; ground
//! along the pipe (the surface, where it has one) lowers both ends
//! together until the minimum cover holds everywhere.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::alignment::{Alignment, Side};
use crate::project::Project;

// ── Parts ───────────────────────────────────────────────────────────────

/// What a structure is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StructKind {
    #[default]
    Manhole,
    Junction,
    InletGrate,
    InletCurb,
    Outfall,
    Headwall,
    /// A sanitary cleanout (U1).
    Cleanout,
    /// Water network parts: placeholders until U2 (pressure networks).
    Valve,
    Fitting,
    Hydrant,
}

impl StructKind {
    pub const ALL: [StructKind; 10] = [
        StructKind::Manhole,
        StructKind::Junction,
        StructKind::InletGrate,
        StructKind::InletCurb,
        StructKind::Outfall,
        StructKind::Headwall,
        StructKind::Cleanout,
        StructKind::Valve,
        StructKind::Fitting,
        StructKind::Hydrant,
    ];

    pub fn label(self) -> &'static str {
        match self {
            StructKind::Manhole => "manhole",
            StructKind::Junction => "junction",
            StructKind::InletGrate => "grate inlet",
            StructKind::InletCurb => "curb inlet",
            StructKind::Outfall => "outfall",
            StructKind::Headwall => "headwall",
            StructKind::Cleanout => "cleanout",
            StructKind::Valve => "valve",
            StructKind::Fitting => "fitting",
            StructKind::Hydrant => "hydrant",
        }
    }

    /// The typed word (`KIND=`).
    pub fn word(self) -> &'static str {
        match self {
            StructKind::Manhole => "manhole",
            StructKind::Junction => "junction",
            StructKind::InletGrate => "grate",
            StructKind::InletCurb => "curb",
            StructKind::Outfall => "outfall",
            StructKind::Headwall => "headwall",
            StructKind::Cleanout => "cleanout",
            StructKind::Valve => "valve",
            StructKind::Fitting => "fitting",
            StructKind::Hydrant => "hydrant",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "manhole" | "mh" => StructKind::Manhole,
            "junction" | "jct" | "junctionbox" => StructKind::Junction,
            "grate" | "inlet" | "grateinlet" => StructKind::InletGrate,
            "curb" | "curbinlet" => StructKind::InletCurb,
            "outfall" | "out" => StructKind::Outfall,
            "headwall" | "hw" => StructKind::Headwall,
            "cleanout" | "co" => StructKind::Cleanout,
            "valve" | "gatevalve" => StructKind::Valve,
            "fitting" | "bend" | "tee" | "reducer" => StructKind::Fitting,
            "hydrant" => StructKind::Hydrant,
            _ => return None,
        })
    }

    /// An end structure (outfall, headwall) or a water fitting: no inside
    /// diameter, no sump; pipes meet at its centre.
    pub fn is_end(self) -> bool {
        matches!(self, StructKind::Outfall | StructKind::Headwall | StructKind::Fitting | StructKind::Valve | StructKind::Hydrant)
    }
}

/// What a network carries (U1): storm and sanitary networks are gravity
/// networks (H4's hydraulics); water networks are pressure networks, whose
/// parts and drawing exist now and whose analysis comes in U2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NetKind {
    #[default]
    Storm,
    Sanitary,
    Water,
}

impl NetKind {
    pub const ALL: [NetKind; 3] = [NetKind::Storm, NetKind::Sanitary, NetKind::Water];

    /// The typed word (`KIND=`).
    pub fn word(self) -> &'static str {
        match self {
            NetKind::Storm => "STORM",
            NetKind::Sanitary => "SANITARY",
            NetKind::Water => "WATER",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            NetKind::Storm => "storm",
            NetKind::Sanitary => "sanitary",
            NetKind::Water => "water (pressure)",
        }
    }

    /// The layer code: `C-<code>-PIPE` and so on.
    pub fn code(self) -> &'static str {
        match self {
            NetKind::Storm => "STRM",
            NetKind::Sanitary => "SANI",
            NetKind::Water => "WATR",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "storm" | "strm" | "stormwater" | "drainage" => NetKind::Storm,
            "sanitary" | "sani" | "sewer" | "sanitarysewer" | "wastewater" => NetKind::Sanitary,
            "water" | "watr" | "pressure" | "potable" => NetKind::Water,
            _ => return None,
        })
    }

    /// Flows by gravity (storm, sanitary).
    pub fn gravity(self) -> bool {
        self != NetKind::Water
    }

    pub fn is_storm(&self) -> bool {
        *self == NetKind::Storm
    }

    /// The default pipe material of a new network of this kind.
    pub fn default_material(self) -> &'static str {
        match self {
            NetKind::Storm => "Concrete",
            NetKind::Sanitary => "PVC",
            NetKind::Water => "Ductile iron",
        }
    }

    /// The standard nominal sizes (m) of a new network of this kind.
    pub fn default_sizes(self) -> Vec<f64> {
        let mm: &[f64] = match self {
            NetKind::Storm => &[300.0, 375.0, 450.0, 525.0, 600.0, 675.0, 750.0, 825.0, 900.0, 1050.0, 1200.0, 1350.0, 1500.0],
            NetKind::Sanitary => &[200.0, 250.0, 300.0, 375.0, 450.0, 525.0, 600.0, 675.0],
            NetKind::Water => &[100.0, 150.0, 200.0, 250.0, 300.0, 400.0, 500.0, 600.0],
        };
        mm.iter().map(|d| d / 1000.0).collect()
    }
}

/// Which 3D polylines a network draws (`3D=`): each pipe's centre line,
/// or also its invert and crown lines, or none. Structures always draw a
/// vertical line from rim to sump unless `Off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Draw3D {
    #[default]
    Center,
    All,
    Off,
}

impl Draw3D {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "center" | "centre" | "centerline" | "on" | "yes" => Draw3D::Center,
            "all" => Draw3D::All,
            "off" | "no" | "none" => Draw3D::Off,
            _ => return None,
        })
    }
    pub fn word(self) -> &'static str {
        match self {
            Draw3D::Center => "CENTER",
            Draw3D::All => "ALL",
            Draw3D::Off => "OFF",
        }
    }
    pub fn is_center(&self) -> bool {
        *self == Draw3D::Center
    }
}

fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

/// How a structure's head loss is found.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "camelCase")]
pub enum LossMethod {
    /// No loss.
    None,
    /// The standard method: h = K·V²/2g, V the outlet pipe's velocity at
    /// its upstream end.
    Standard { k: f64 },
}

impl LossMethod {
    pub fn k(self) -> f64 {
        match self {
            LossMethod::None => 0.0,
            LossMethod::Standard { k } => k,
        }
    }
    pub fn label(self) -> String {
        match self {
            LossMethod::None => "none".into(),
            LossMethod::Standard { k } => format!("K {k}"),
        }
    }
}

impl Default for LossMethod {
    fn default() -> Self {
        LossMethod::Standard { k: 0.5 }
    }
}

fn yes() -> bool {
    true
}

/// A manhole, junction, inlet, outfall or headwall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Structure {
    pub id: String,
    #[serde(default)]
    pub kind: StructKind,
    pub x: f64,
    pub y: f64,
    /// Rim (top) elevation.
    #[serde(default)]
    pub rim: f64,
    /// The rim follows the network's surface (layout, RD_PIPERUN).
    #[serde(default = "yes")]
    pub rim_auto: bool,
    /// Sump depth below the lowest connected invert.
    #[serde(default)]
    pub sump: f64,
    /// Inside diameter (0 for outfalls and headwalls).
    #[serde(default)]
    pub diameter: f64,
    #[serde(default)]
    pub loss: LossMethod,
    /// Direct inflow (m³/s), accumulated downstream.
    #[serde(default)]
    pub inflow: f64,
    /// Wall thickness (m): the structure's outside is `diameter + 2·wall`
    /// (drawing, clearances). 0 in files before U1.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub wall: f64,
    /// Sanitary load (U1): population served here.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub population: f64,
    /// Sanitary load: units (dwellings, lots…) of the setup's unit flow.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub units: f64,
    /// A water network node's fitting, demand and source (U2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<super::waternet::WaterNode>,
}

impl Structure {
    /// Outside width (inside diameter plus both walls).
    pub fn outside(&self) -> f64 {
        (self.diameter + 2.0 * self.wall).max(0.0)
    }
}

/// A pipe's cross section.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PipeShape {
    Circular { d: f64 },
    /// A box culvert pipe: inside span (width) and rise (height).
    Box { span: f64, rise: f64 },
}

impl PipeShape {
    /// Inside height.
    pub fn rise(&self) -> f64 {
        match *self {
            PipeShape::Circular { d } => d,
            PipeShape::Box { rise, .. } => rise,
        }
    }
    /// Inside width.
    pub fn span(&self) -> f64 {
        match *self {
            PipeShape::Circular { d } => d,
            PipeShape::Box { span, .. } => span,
        }
    }
    pub fn label(&self) -> String {
        match *self {
            PipeShape::Circular { d } => format!("{:.0} mm", d * 1000.0),
            PipeShape::Box { span, rise } => format!("{:.0}x{:.0} box", span * 1000.0, rise * 1000.0),
        }
    }
    /// Flow area, wetted perimeter and top width at depth `y` (free
    /// surface, `y` below the crown); at or above the crown, the full
    /// section with no top width.
    pub fn geometry(&self, y: f64) -> (f64, f64, f64) {
        let h = self.rise();
        if y >= h {
            let (a, p) = self.full();
            return (a, p, 0.0);
        }
        let y = y.max(0.0);
        match *self {
            PipeShape::Circular { d } => {
                let (a, p, t, _) = super::Shape::Circular { d }.geometry(y);
                (a, p, t)
            }
            PipeShape::Box { span, .. } => (span * y, span + 2.0 * y, span),
        }
    }
    /// Full area and perimeter.
    pub fn full(&self) -> (f64, f64) {
        match *self {
            PipeShape::Circular { d } => (std::f64::consts::PI * d * d / 4.0, std::f64::consts::PI * d),
            PipeShape::Box { span, rise } => (span * rise, 2.0 * (span + rise)),
        }
    }
    pub fn valid(&self) -> bool {
        match *self {
            PipeShape::Circular { d } => d.is_finite() && d > 0.0,
            PipeShape::Box { span, rise } => span.is_finite() && rise.is_finite() && span > 0.0 && rise > 0.0,
        }
    }
}

/// A gravity pipe from structure `from` (upstream) to `to`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipe {
    pub id: String,
    pub from: String,
    pub to: String,
    pub shape: PipeShape,
    #[serde(default)]
    pub material: String,
    pub n: f64,
    /// Inverts at the upstream and downstream structures' inside faces.
    #[serde(default)]
    pub inv_start: f64,
    #[serde(default)]
    pub inv_end: f64,
    /// Inverts set by hand: layout and design keep them.
    #[serde(default)]
    pub locked: bool,
    /// Size set by hand: design keeps it.
    #[serde(default)]
    pub fixed_size: bool,
    /// Nominal size (m) of the catalog part the pipe uses (U1); `None`:
    /// no catalog part (the shape's inside size is the nominal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nominal: Option<f64>,
    /// Wall thickness (m) of its part; `None`: unknown (drawn and
    /// checked at the inside size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<f64>,
    /// The least slope DESIGN gave it to keep the self-cleansing velocity
    /// (sanitary); layout keeps at least this slope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_slope: Option<f64>,
    /// A water pipe's vertical profile (U2): `[s, invert]`, s the 2D
    /// distance from its start face, from 0 to its length; empty: straight
    /// from `inv_start` to `inv_end`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile: Vec<[f64; 2]>,
    /// Minor loss K of its own (U2, added to its bends' and fittings').
    #[serde(default, skip_serializing_if = "is_zero")]
    pub minor_k: f64,
}

impl Pipe {
    /// Wall thickness (0 when unknown).
    pub fn wall_t(&self) -> f64 {
        self.wall.unwrap_or(0.0).max(0.0)
    }
    /// Outside height: rise + two walls (the outside diameter).
    pub fn outside_rise(&self) -> f64 {
        self.shape.rise() + 2.0 * self.wall_t()
    }
    /// Outside width.
    pub fn outside_span(&self) -> f64 {
        self.shape.span() + 2.0 * self.wall_t()
    }
    /// The nominal size (m): the catalog part's, else the inside rise.
    pub fn nominal_size(&self) -> f64 {
        self.nominal.unwrap_or_else(|| self.shape.rise())
    }
    /// "450 mm" (the nominal size) or the box's label.
    pub fn size_label(&self) -> String {
        match (self.shape, self.nominal) {
            (PipeShape::Circular { .. }, Some(n)) => format!("{:.0} mm", n * 1000.0),
            _ => self.shape.label(),
        }
    }
}

/// How a pipe leaving a structure sits against the pipes coming in.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DropRule {
    /// The outlet crown at or below the lowest inlet crown.
    MatchCrowns,
    /// The outlet invert at or below the lowest inlet invert.
    MatchInverts,
    /// The outlet invert at least `drop` below the lowest inlet invert.
    Fixed { drop: f64 },
    /// Sanitary practice: the outlet's level at `fill`·D (0.8·D) at or
    /// below the lowest inlet's level at `fill`·D.
    MatchFill { fill: f64 },
}

impl DropRule {
    pub fn label(self) -> String {
        match self {
            DropRule::MatchCrowns => "match crowns".into(),
            DropRule::MatchInverts => "match inverts".into(),
            DropRule::Fixed { drop } => format!("drop {drop} m"),
            DropRule::MatchFill { fill } => format!("match {fill}·D levels"),
        }
    }
    /// `crowns`, `inverts`, `<f>D` (match the f·D levels, as `0.8D`) or a
    /// drop in metres.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "crowns" | "crown" => Some(DropRule::MatchCrowns),
            "inverts" | "invert" => Some(DropRule::MatchInverts),
            v if v.ends_with('d') => v.trim_end_matches('d').trim_end_matches('*').parse::<f64>().ok().filter(|f| f.is_finite() && *f > 0.0 && *f <= 1.0).map(|fill| DropRule::MatchFill { fill }),
            v => v.parse::<f64>().ok().filter(|d| d.is_finite() && *d >= 0.0).map(|drop| DropRule::Fixed { drop }),
        }
    }
}

/// Design rules (Civil 3D's pipe and structure rules), metric.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Rules {
    pub min_cover: f64,
    pub max_cover: f64,
    /// m/m.
    pub min_slope: f64,
    pub max_slope: f64,
    /// At the design flow, m/s.
    pub min_velocity: f64,
    pub max_velocity: f64,
    pub drop: DropRule,
    /// Between structure centres.
    pub max_length: f64,
    /// Design: the largest normal depth / rise.
    pub max_fill: f64,
    /// HGL this far below a rim is flagged.
    pub freeboard: f64,
    /// Least slope by diameter (sanitary, U1): `[d (m), slope (m/m)]`
    /// ascending; a pipe takes the entry of the largest diameter not above
    /// its nominal size (the first entry below them all). Empty: none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub min_slope_by_d: Vec<[f64; 2]>,
    /// Least nominal diameter (m); 0: none.
    #[serde(skip_serializing_if = "is_zero")]
    pub min_diameter: f64,
}

impl Default for Rules {
    fn default() -> Self {
        Rules {
            min_cover: 0.9,
            max_cover: 6.0,
            min_slope: 0.005,
            max_slope: 0.10,
            min_velocity: 0.6,
            max_velocity: 5.0,
            drop: DropRule::MatchCrowns,
            max_length: 120.0,
            max_fill: 0.8,
            freeboard: 0.3,
            min_slope_by_d: Vec::new(),
            min_diameter: 0.0,
        }
    }
}

impl Rules {
    /// The rules a new network of `kind` starts with: storm H4's; sanitary
    /// [`super::sanitary::sanitary_rules`]; water no slope rules (pressure).
    pub fn for_kind(kind: NetKind) -> Self {
        match kind {
            NetKind::Storm => Rules::default(),
            NetKind::Sanitary => super::sanitary::sanitary_rules(),
            NetKind::Water => Rules { min_cover: 1.0, min_slope: 0.0, max_slope: 1.0, min_velocity: 0.0, max_velocity: 3.0, ..Rules::default() },
        }
    }

    /// The least slope for a pipe of nominal size `d` (m) by the table
    /// alone (0 when the table is empty).
    pub fn table_slope(&self, d: f64) -> f64 {
        let Some(first) = self.min_slope_by_d.first() else { return 0.0 };
        self.min_slope_by_d.iter().filter(|e| e[0] <= d + 1e-9).last().unwrap_or(first)[1]
    }
}

/// One size of a catalog material (millimetres): its nominal size and two
/// of inside diameter, outside diameter and wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipeSize {
    pub nominal: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outside: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall: Option<f64>,
}

impl PipeSize {
    /// (inside, outside, wall) in metres; `None` when fewer than two are
    /// given or they make no pipe.
    pub fn resolve(&self) -> Option<(f64, f64, f64)> {
        let (i, o, w) = match (self.inside, self.outside, self.wall) {
            (Some(i), Some(o), _) => (i, o, (o - i) / 2.0),
            (Some(i), None, Some(w)) => (i, i + 2.0 * w, w),
            (None, Some(o), Some(w)) => (o - 2.0 * w, o, w),
            _ => return None,
        };
        (i.is_finite() && o.is_finite() && i > 0.0 && w >= -1e-9 && self.nominal.is_finite() && self.nominal > 0.0).then_some((i / 1000.0, o / 1000.0, w.max(0.0) / 1000.0))
    }
}

/// A pipe material: Manning n (gravity), Hazen-Williams C and roughness ε
/// (mm, pressure: U2), and its catalog sizes (U1; none in files before).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Material {
    pub name: String,
    pub n: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hazen_c: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f64>,
    /// Other names it answers to (`RCP` for Concrete).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The kinds of network it is offered for (empty: all).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<NetKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<PipeSize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Largest deflection a joint takes (degrees, U2): beyond it a water
    /// pipe gets a bend. `None`: 1°.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_deflection: Option<f64>,
}

impl Material {
    pub fn plain(name: &str, n: f64) -> Self {
        Material { name: name.into(), n, hazen_c: None, roughness: None, aliases: Vec::new(), kinds: Vec::new(), sizes: Vec::new(), note: String::new(), max_deflection: None }
    }
    /// Whether `name` names it (its name or an alias, case ignored, `_`
    /// as a space).
    pub fn answers(&self, name: &str) -> bool {
        let n = name.trim().replace('_', " ");
        self.name.eq_ignore_ascii_case(&n) || self.aliases.iter().any(|a| a.eq_ignore_ascii_case(&n))
    }
    /// Its size of nominal `nominal` (m): (inside, outside, wall) in m.
    pub fn size(&self, nominal: f64) -> Option<(f64, f64, f64)> {
        self.sizes.iter().find(|z| (z.nominal / 1000.0 - nominal).abs() < 5e-4).and_then(PipeSize::resolve)
    }
    /// Its sizes as (nominal, inside, wall) in m, by inside diameter.
    pub fn steps(&self) -> Vec<(f64, f64, f64)> {
        let mut v: Vec<(f64, f64, f64)> = self.sizes.iter().filter_map(|z| z.resolve().map(|(i, _, w)| (z.nominal / 1000.0, i, w))).collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v
    }
}

/// A catalog structure (U1): its kind, inside size and wall (m).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructPart {
    pub name: String,
    pub kind: StructKind,
    pub inside: f64,
    #[serde(default)]
    pub wall: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<NetKind>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// The parts a network is built from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PartsList {
    pub name: String,
    /// Standard inside diameters (m), ascending.
    pub sizes: Vec<f64>,
    pub materials: Vec<Material>,
    pub default_material: String,
    /// New manholes' and junctions' inside diameter.
    pub structure_diameter: f64,
    /// New inlets' inside size.
    pub inlet_diameter: f64,
    /// New structures' sump depth.
    pub sump: f64,
    /// New structures' K (outfalls and headwalls get none).
    pub k: f64,
    /// Catalog structures (U1): their walls, and the sizes offered.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub structures: Vec<StructPart>,
}

impl Default for PartsList {
    fn default() -> Self {
        PartsList {
            name: "Standard".into(),
            sizes: [300.0, 375.0, 450.0, 525.0, 600.0, 675.0, 750.0, 825.0, 900.0, 1050.0, 1200.0, 1350.0, 1500.0].iter().map(|mm| mm / 1000.0).collect(),
            materials: vec![Material::plain("Concrete", 0.013), Material::plain("PVC", 0.010), Material::plain("HDPE", 0.012)],
            default_material: "Concrete".into(),
            structure_diameter: 1.2,
            inlet_diameter: 0.9,
            sump: 0.15,
            k: 0.5,
            structures: Vec::new(),
        }
    }
}

impl PartsList {
    /// The material named `name` (case ignored, `_` as a space, or one of
    /// its aliases).
    pub fn material(&self, name: &str) -> Option<&Material> {
        let n = name.trim().replace('_', " ");
        self.materials.iter().find(|m| m.name.eq_ignore_ascii_case(&n)).or_else(|| self.materials.iter().find(|m| m.answers(&n)))
    }

    /// The sizes pipe material `material` may take, as (nominal, inside,
    /// wall) in m, ascending by inside diameter, none below `min_nominal`:
    /// with catalog sizes, those whose nominal size is in [`Self::sizes`]
    /// (all of the material's when none is); without, the standard sizes
    /// as inside diameters with no wall known.
    pub fn steps(&self, material: &str, min_nominal: f64) -> Vec<(f64, f64, Option<f64>)> {
        let cat = self.material(material).map(Material::steps).unwrap_or_default();
        let mut out: Vec<(f64, f64, Option<f64>)> = if cat.is_empty() {
            self.sizes.iter().copied().filter(|d| d.is_finite() && *d > 0.0).map(|d| (d, d, None)).collect()
        } else {
            let listed: Vec<(f64, f64, Option<f64>)> = cat.iter().filter(|(n, _, _)| self.sizes.iter().any(|d| (d - n).abs() < 5e-4)).map(|&(n, i, w)| (n, i, Some(w))).collect();
            if listed.is_empty() { cat.iter().map(|&(n, i, w)| (n, i, Some(w))).collect() } else { listed }
        };
        out.retain(|(n, _, _)| *n >= min_nominal - 1e-9);
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out.dedup_by(|a, b| (a.1 - b.1).abs() < 1e-9);
        out
    }

    /// The wall of a catalog structure of `kind` and inside size `d`
    /// (0 when none matches).
    pub fn structure_wall(&self, kind: StructKind, d: f64) -> f64 {
        self.structures.iter().find(|p| p.kind == kind && (p.inside - d).abs() < 1e-3).map_or(0.0, |p| p.wall)
    }
    /// The smallest standard size.
    pub fn smallest(&self) -> f64 {
        self.sizes.iter().copied().fold(f64::INFINITY, f64::min).min(10.0)
    }
}

/// The water level at the outfalls.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Tailwater {
    /// A free outfall: critical depth at the outlet pipe's end.
    #[default]
    Free,
    /// Normal depth in the outlet pipe.
    Normal,
    /// A known water surface elevation.
    KnownWs { ws: f64 },
}

impl Tailwater {
    pub fn label(self) -> String {
        match self {
            Tailwater::Free => "free outfall".into(),
            Tailwater::Normal => "normal depth".into(),
            Tailwater::KnownWs { ws } => format!("WS {ws:.3}"),
        }
    }
    /// `free`, `normal` or an elevation.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "free" => Some(Tailwater::Free),
            "normal" => Some(Tailwater::Normal),
            v => v.trim_start_matches("ws:").parse::<f64>().ok().filter(|z| z.is_finite()).map(|ws| Tailwater::KnownWs { ws }),
        }
    }
}

/// A pipe network.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PipeNetwork {
    /// Storm, sanitary or water (U1); files before U1 read as storm.
    #[serde(skip_serializing_if = "NetKind::is_storm")]
    pub kind: NetKind,
    /// The 3D polylines drawn with the plan (U1).
    #[serde(skip_serializing_if = "Draw3D::is_center")]
    pub draw3d: Draw3D,
    /// The surface rims come from (may be empty: rims as set).
    pub surface: String,
    /// The alignment whose profile views draw the network (may be empty).
    pub alignment: String,
    pub parts: PartsList,
    pub rules: Rules,
    pub tailwater: Tailwater,
    pub structures: Vec<Structure>,
    pub pipes: Vec<Pipe>,
    /// Rational-method catchments on the structures (H5).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub catchments: Vec<super::rational::Catchment>,
    /// When set, pipe flows come from the rational method (H5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rational: Option<super::rational::RationalSetup>,
    /// When set, pipe flows come from the sanitary loads (U1).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sanitary: Option<super::sanitary::SanitarySetup>,
    /// A water network's setup (U2): head loss method, finished surface,
    /// demand factors, patterns, checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water: Option<super::waternet::WaterSetup>,
}

/// Why `id` cannot name a structure or pipe (`None`: it can). Ids live in
/// the network file, not in file names, so : * ? / spaces and the like are
/// kept as typed (a space is typed `_` on a command line, as for any
/// name). Refused only what a command line cannot carry: no id, a comma
/// (it separates ids in lists such as `STRUCT=S1,S2`), `=` (it starts an
/// option) and control characters.
pub fn id_problem(id: &str) -> Option<String> {
    let t = id.trim();
    if t.is_empty() {
        return Some("give it an id".into());
    }
    if let Some(c) = t.chars().find(|c| *c == ',' || *c == '=' || c.is_control()) {
        return Some(format!("'{}' separates ids or options on a command line; any other character may be used", c.escape_default()));
    }
    None
}

fn ok_num(v: f64) -> bool {
    v.is_finite()
}

impl PipeNetwork {
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    /// The structure `id` means: exact, then `_` read as a space, then
    /// case ignored ([`crate::names::find_named`]).
    pub fn struct_index(&self, id: &str) -> Option<usize> {
        let ids: Vec<&str> = self.structures.iter().map(|s| s.id.as_str()).collect();
        crate::names::find_named(&ids, id.trim())
    }

    pub fn pipe_index(&self, id: &str) -> Option<usize> {
        let ids: Vec<&str> = self.pipes.iter().map(|p| p.id.as_str()).collect();
        crate::names::find_named(&ids, id.trim())
    }

    fn next_id(prefix: &str, taken: impl Iterator<Item = String>) -> String {
        let taken: Vec<String> = taken.map(|s| s.to_ascii_uppercase()).collect();
        (1..).map(|k| format!("{prefix}{k}")).find(|n| !taken.contains(&n.to_ascii_uppercase())).expect("a free id")
    }

    pub fn next_struct_id(&self) -> String {
        Self::next_id("S", self.structures.iter().map(|s| s.id.clone()))
    }

    pub fn next_pipe_id(&self) -> String {
        Self::next_id("P", self.pipes.iter().map(|p| p.id.clone()))
    }

    /// The structure indices of pipe `i`'s ends.
    pub fn ends(&self, i: usize) -> Option<(usize, usize)> {
        let p = &self.pipes[i];
        Some((self.struct_index(&p.from)?, self.struct_index(&p.to)?))
    }

    /// Half the structure's inside width, where a pipe meets its face.
    pub fn face_radius(s: &Structure) -> f64 {
        if s.kind.is_end() { 0.0 } else { (s.diameter / 2.0).max(0.0) }
    }

    /// Plan points of pipe `i`'s ends at the structures' inside faces.
    pub fn pipe_points(&self, i: usize) -> Option<([f64; 2], [f64; 2])> {
        let (a, b) = self.ends(i)?;
        let (sa, sb) = (&self.structures[a], &self.structures[b]);
        let (dx, dy) = (sb.x - sa.x, sb.y - sa.y);
        let d = dx.hypot(dy);
        if d < 1e-9 {
            return Some(([sa.x, sa.y], [sb.x, sb.y]));
        }
        let (ra, rb) = (Self::face_radius(sa), Self::face_radius(sb));
        // Faces never cross: keep at least 1% of the distance.
        let k = if ra + rb > 0.99 * d { 0.99 * d / (ra + rb) } else { 1.0 };
        let (ux, uy) = (dx / d, dy / d);
        Some(([sa.x + ux * ra * k, sa.y + uy * ra * k], [sb.x - ux * rb * k, sb.y - uy * rb * k]))
    }

    /// 2D length between the inside faces.
    pub fn length(&self, i: usize) -> f64 {
        self.pipe_points(i).map_or(0.0, |(a, b)| (b[0] - a[0]).hypot(b[1] - a[1]))
    }

    /// Pipe `i`'s profile as `[s, invert]` from 0 to its length: its own
    /// (water, U2; rescaled when its length changed since) or the straight
    /// line between its end inverts.
    pub fn profile_points(&self, i: usize) -> Vec<[f64; 2]> {
        let p = &self.pipes[i];
        let len = self.length(i);
        match (p.profile.first(), p.profile.last()) {
            (Some(_), Some(last)) if p.profile.len() >= 2 && last[0] > 1e-9 => {
                let k = len / last[0];
                p.profile.iter().map(|v| [v[0] * k, v[1]]).collect()
            }
            _ => vec![[0.0, p.inv_start], [len, p.inv_end]],
        }
    }

    /// Pipe `i`'s invert at fraction `u` (0 at its start face, 1 at its
    /// end) of its length, along its profile.
    pub fn invert_at(&self, i: usize, u: f64) -> f64 {
        let p = &self.pipes[i];
        if p.profile.len() < 2 {
            return p.inv_start + (p.inv_end - p.inv_start) * u;
        }
        let pts = self.profile_points(i);
        let s = u * pts.last().map_or(0.0, |v| v[0]);
        profile_z(&pts, s)
    }

    /// Centre-to-centre distance (the maximum length rule).
    pub fn centre_length(&self, i: usize) -> f64 {
        self.ends(i).map_or(0.0, |(a, b)| (self.structures[b].x - self.structures[a].x).hypot(self.structures[b].y - self.structures[a].y))
    }

    /// Slope (m/m, positive downhill).
    pub fn slope(&self, i: usize) -> f64 {
        let l = self.length(i);
        if l <= 1e-9 {
            return 0.0;
        }
        (self.pipes[i].inv_start - self.pipes[i].inv_end) / l
    }

    /// Pipes coming into structure `s`.
    pub fn inlets(&self, s: usize) -> Vec<usize> {
        let id = &self.structures[s].id;
        (0..self.pipes.len()).filter(|&i| self.pipes[i].to.eq_ignore_ascii_case(id)).collect()
    }

    /// The pipe leaving structure `s`.
    pub fn outlet(&self, s: usize) -> Option<usize> {
        let id = &self.structures[s].id;
        (0..self.pipes.len()).find(|&i| self.pipes[i].from.eq_ignore_ascii_case(id))
    }

    /// Pipes in flow order: each pipe after every pipe upstream of it.
    pub fn order(&self) -> Result<Vec<usize>, String> {
        let n = self.pipes.len();
        let mut done = vec![false; n];
        let mut out = Vec::with_capacity(n);
        loop {
            let mut moved = false;
            for i in 0..n {
                if done[i] {
                    continue;
                }
                let Some((a, _)) = self.ends(i) else { return Err(format!("Pipe {} names a structure the network does not have", self.pipes[i].id)) };
                if self.inlets(a).iter().all(|&k| done[k]) {
                    done[i] = true;
                    out.push(i);
                    moved = true;
                }
            }
            if out.len() == n {
                return Ok(out);
            }
            if !moved {
                let left: Vec<&str> = (0..n).filter(|&i| !done[i]).map(|i| self.pipes[i].id.as_str()).collect();
                return Err(format!("The pipes {} make a loop; a gravity network must drain to its outfalls", left.join(", ")));
            }
        }
    }

    /// Whether the network is whole: unique ids, pipes between existing
    /// distinct structures, one outlet per structure, no loops, sizes,
    /// n and coordinates valid.
    pub fn check(&self) -> Result<(), String> {
        let mut seen: Vec<String> = Vec::new();
        for s in &self.structures {
            let id = s.id.trim().to_ascii_uppercase();
            if let Some(why) = id_problem(&s.id) {
                return Err(format!("Structure id '{}': {why}", s.id));
            }
            if seen.contains(&id) {
                return Err(format!("Two structures are called {}", s.id));
            }
            seen.push(id);
            if ![s.x, s.y, s.rim, s.sump, s.diameter, s.inflow, s.loss.k()].into_iter().all(ok_num) || s.diameter < 0.0 || s.sump < 0.0 || s.loss.k() < 0.0 {
                return Err(format!("Structure {}: a value is not a number or is negative", s.id));
            }
        }
        let mut seen: Vec<String> = Vec::new();
        for (i, p) in self.pipes.iter().enumerate() {
            let id = p.id.trim().to_ascii_uppercase();
            if let Some(why) = id_problem(&p.id) {
                return Err(format!("Pipe id '{}': {why}", p.id));
            }
            if seen.contains(&id) {
                return Err(format!("Two pipes are called {}", p.id));
            }
            seen.push(id);
            let Some((a, b)) = self.ends(i) else { return Err(format!("Pipe {}: no structure {} or {}", p.id, p.from, p.to)) };
            if a == b {
                return Err(format!("Pipe {} starts and ends at {}", p.id, p.from));
            }
            if !p.shape.valid() || !(p.n.is_finite() && p.n > 0.0 && p.n < 1.0) || !ok_num(p.inv_start) || !ok_num(p.inv_end) {
                return Err(format!("Pipe {}: its size, Manning n or inverts are not valid", p.id));
            }
        }
        if self.pipes.iter().any(|p| p.wall.is_some_and(|w| !(w.is_finite() && w >= 0.0)) || p.min_slope.is_some_and(|s| !s.is_finite())) || self.structures.iter().any(|s| !(s.wall.is_finite() && s.wall >= 0.0 && s.population.is_finite() && s.population >= 0.0 && s.units.is_finite() && s.units >= 0.0)) {
            return Err("A wall, population or unit count is not a number or is negative".into());
        }
        if let Some(s) = &self.sanitary {
            s.check()?;
        }
        if !self.kind.gravity() {
            // A pressure network may loop and branch any way (U2 solves it).
            return super::waternet::check_water(self);
        }
        for s in 0..self.structures.len() {
            let id = &self.structures[s].id;
            let outs = self.pipes.iter().filter(|p| p.from.eq_ignore_ascii_case(id)).count();
            if outs > 1 {
                return Err(format!("Structure {id} has {outs} outlet pipes; a gravity network branches upstream only"));
            }
        }
        for c in &self.catchments {
            c.check()?;
            if self.struct_index(&c.structure).is_none() {
                return Err(format!("Catchment '{}' drains to {}, which the network does not have", c.name, c.structure));
            }
        }
        if let Some(r) = &self.rational {
            r.curve.check()?;
            if !(r.inlet_time.is_finite() && r.inlet_time >= 0.0) {
                return Err("the inlet time must be 0 or more".into());
            }
        }
        self.order().map(|_| ())
    }

    /// A new structure of `kind` at (x, y) with the parts list's defaults.
    pub fn new_structure(&self, kind: StructKind, x: f64, y: f64) -> Structure {
        let parts = &self.parts;
        let (diameter, sump, loss) = match kind {
            StructKind::Outfall | StructKind::Headwall => (0.0, 0.0, LossMethod::None),
            StructKind::InletGrate | StructKind::InletCurb => (parts.inlet_diameter, parts.sump, LossMethod::Standard { k: parts.k }),
            StructKind::Cleanout => (0.15, 0.0, LossMethod::None),
            StructKind::Valve | StructKind::Hydrant => (0.3, 0.0, LossMethod::None),
            StructKind::Fitting => (0.0, 0.0, LossMethod::None),
            _ => (parts.structure_diameter, parts.sump, LossMethod::Standard { k: parts.k }),
        };
        let wall = parts.structure_wall(kind, diameter);
        let water = (self.kind == NetKind::Water).then(super::waternet::WaterNode::default);
        Structure { id: self.next_struct_id(), kind, x, y, rim: 0.0, rim_auto: true, sump, diameter, loss, inflow: 0.0, wall, population: 0.0, units: 0.0, water }
    }

    /// A new pipe from `from` to `to` in the smallest size its material may
    /// take (the rules' least diameter) and the default material.
    pub fn new_pipe(&self, from: &str, to: &str) -> Pipe {
        let mat = self.parts.material(&self.parts.default_material).cloned().unwrap_or_else(|| Material::plain("Concrete", 0.013));
        let mut p = Pipe {
            id: self.next_pipe_id(),
            from: from.into(),
            to: to.into(),
            shape: PipeShape::Circular { d: self.parts.smallest() },
            material: mat.name,
            n: mat.n,
            inv_start: 0.0,
            inv_end: 0.0,
            locked: false,
            fixed_size: false,
            nominal: None,
            wall: None,
            min_slope: None,
            profile: Vec::new(),
            minor_k: 0.0,
        };
        if let Some(&(nom, _, _)) = self.parts.steps(&p.material, self.rules.min_diameter).first() {
            self.size_pipe(&mut p, nom);
        }
        p
    }

    /// Give pipe `p` nominal size `nominal` (m) in its material: the
    /// catalog part's inside diameter and wall when the material has that
    /// size, else a circular pipe of that inside diameter with no part.
    pub fn size_pipe(&self, p: &mut Pipe, nominal: f64) {
        match self.parts.material(&p.material).and_then(|m| m.size(nominal)) {
            Some((inside, _, wall)) => {
                p.shape = PipeShape::Circular { d: inside };
                p.nominal = Some(nominal);
                p.wall = Some(wall);
            }
            None => {
                p.shape = PipeShape::Circular { d: nominal };
                p.nominal = None;
                p.wall = None;
            }
        }
    }

    /// Pipe `p` in material `m` (a name in the parts list): n from it and
    /// the same nominal size in it (or the size nearest by inside
    /// diameter); a box keeps its shape.
    pub fn set_material(&self, p: &mut Pipe, m: &Material) {
        p.material = m.name.clone();
        p.n = m.n;
        if let PipeShape::Circular { d } = p.shape {
            let nominal = p.nominal.unwrap_or(d);
            if m.size(nominal).is_some() || m.sizes.is_empty() {
                self.size_pipe(p, nominal);
            } else if let Some(&(nom, _, _)) = m.steps().iter().min_by(|a, b| (a.1 - d).abs().total_cmp(&(b.1 - d).abs())) {
                self.size_pipe(p, nom);
            }
        }
    }

    /// The least slope pipe `i` may have: the rule, the table by its
    /// nominal size, and what DESIGN gave it for self-cleansing.
    pub fn min_slope_for(&self, i: usize) -> f64 {
        let p = &self.pipes[i];
        if !self.kind.gravity() {
            return f64::NEG_INFINITY;
        }
        self.rules.min_slope.max(self.rules.table_slope(p.nominal_size())).max(p.min_slope.unwrap_or(0.0))
    }

    /// Make the network a `kind` network with `catalog`'s parts and that
    /// kind's rules (U1): the parts list, the rules and the flows setup
    /// start again; the structures and pipes stay, each pipe taking the
    /// catalog part of its nominal size where its material has one.
    pub fn set_kind(&mut self, kind: NetKind, catalog: &super::catalog::Catalog) {
        self.kind = kind;
        self.parts = catalog.parts_for(kind);
        self.rules = Rules::for_kind(kind);
        if kind != NetKind::Sanitary {
            self.sanitary = None;
        }
        if kind != NetKind::Storm {
            self.rational = None;
        }
        self.reparts();
    }

    /// Each pipe takes the parts list's part of its material and nominal
    /// size (material names kept; a material the list lacks keeps its n
    /// and has no part), and each structure the catalog wall of its size.
    pub fn reparts(&mut self) {
        let mut pipes = std::mem::take(&mut self.pipes);
        for p in &mut pipes {
            if let Some(m) = self.parts.material(&p.material).cloned() {
                self.set_material(p, &m);
            }
        }
        self.pipes = pipes;
        for k in 0..self.structures.len() {
            let s = &self.structures[k];
            let w = self.parts.structure_wall(s.kind, s.diameter);
            self.structures[k].wall = w;
        }
    }

    /// The lowest invert of the pipes at structure `s`.
    pub fn lowest_invert(&self, s: usize) -> Option<f64> {
        let id = &self.structures[s].id;
        self.pipes
            .iter()
            .filter_map(|p| {
                if p.from.eq_ignore_ascii_case(id) {
                    Some(p.inv_start)
                } else if p.to.eq_ignore_ascii_case(id) {
                    Some(p.inv_end)
                } else {
                    None
                }
            })
            .reduce(f64::min)
    }

    /// Structure `s`'s floor: its lowest invert less its sump.
    pub fn bottom(&self, s: usize) -> Option<f64> {
        self.lowest_invert(s).map(|z| z - self.structures[s].sump)
    }

    /// Remove structure `s` and its pipes; the removed pipe ids.
    pub fn remove_structure(&mut self, s: usize) -> Vec<String> {
        let id = self.structures.remove(s).id;
        let gone: Vec<String> = self.pipes.iter().filter(|p| p.from.eq_ignore_ascii_case(&id) || p.to.eq_ignore_ascii_case(&id)).map(|p| p.id.clone()).collect();
        self.pipes.retain(|p| !(p.from.eq_ignore_ascii_case(&id) || p.to.eq_ignore_ascii_case(&id)));
        gone
    }
}

/// Elevation at distance `s` along `[s, z]` points (ends held).
pub fn profile_z(pts: &[[f64; 2]], s: f64) -> f64 {
    let Some(first) = pts.first() else { return 0.0 };
    if s <= first[0] {
        return first[1];
    }
    for w in pts.windows(2) {
        if s <= w[1][0] {
            let ds = w[1][0] - w[0][0];
            return if ds <= 1e-12 { w[1][1] } else { w[0][1] + (w[1][1] - w[0][1]) * (s - w[0][0]) / ds };
        }
    }
    pts[pts.len() - 1][1]
}

// ── Layout ──────────────────────────────────────────────────────────────

/// Stations from `start` to `end` every `every`, the end always included.
pub fn spaced_stations(start: f64, end: f64, every: f64) -> Result<Vec<f64>, String> {
    if !(every.is_finite() && every > 0.0) {
        return Err("EVERY= needs a positive spacing".into());
    }
    if !(start.is_finite() && end.is_finite()) || (end - start).abs() < 1e-6 {
        return Err("The layout needs a station range longer than zero".into());
    }
    let dir = (end - start).signum();
    let len = (end - start).abs();
    let mut out = Vec::new();
    let mut d = 0.0;
    while d < len - 1e-6 {
        out.push(start + dir * d);
        d += every;
    }
    out.push(end);
    if out.len() > 2000 {
        return Err(format!("{} structures: use a larger spacing", out.len()));
    }
    Ok(out)
}

/// Replace the network's parts by structures at (x, y) points joined in
/// sequence, flowing from the first to the last (an outfall).
pub fn layout_points(net: &mut PipeNetwork, pts: &[[f64; 2]]) -> Result<(), String> {
    if pts.len() < 2 {
        return Err("A layout needs two structures or more".into());
    }
    if pts.iter().flatten().any(|v| !v.is_finite()) {
        return Err("A layout point is not a number".into());
    }
    net.structures.clear();
    net.pipes.clear();
    for (k, p) in pts.iter().enumerate() {
        let kind = if !net.kind.gravity() {
            // Water: plain nodes, fitted by their pipes (tee, bend, cap…).
            StructKind::Fitting
        } else if k + 1 == pts.len() {
            StructKind::Outfall
        } else {
            StructKind::Manhole
        };
        let s = net.new_structure(kind, p[0], p[1]);
        net.structures.push(s);
    }
    for k in 1..pts.len() {
        let (a, b) = (net.structures[k - 1].id.clone(), net.structures[k].id.clone());
        let pipe = net.new_pipe(&a, &b);
        net.pipes.push(pipe);
    }
    Ok(())
}

/// Structure points along an alignment at `stations`, `offset` m to the
/// right (negative: left).
pub fn alignment_points(a: &Alignment, stations: &[f64], offset: f64) -> Result<Vec<[f64; 2]>, String> {
    stations
        .iter()
        .map(|&s| {
            let (p, left) = a.orthogonal_at_station(s, Side::Left).map_err(|e| e.to_string())?;
            Ok([p.e - left.e * offset, p.n - left.n * offset])
        })
        .collect()
}

/// Rims from the ground (`ground(x, y)`) for every structure whose rim
/// follows the surface; the ids of those off the surface (rims kept).
pub fn rims_from_ground(net: &mut PipeNetwork, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<String> {
    let mut off = Vec::new();
    for s in net.structures.iter_mut().filter(|s| s.rim_auto) {
        match ground(s.x, s.y) {
            Some(z) if z.is_finite() => s.rim = z,
            _ => off.push(s.id.clone()),
        }
    }
    off
}

/// The highest invert pipe `i` may leave its upstream structure at by the
/// drop rule against the pipes coming in (`None`: no inlets).
fn drop_limit(net: &PipeNetwork, i: usize) -> Option<f64> {
    let (a, _) = net.ends(i)?;
    let d = net.pipes[i].shape.rise();
    net.inlets(a)
        .into_iter()
        .map(|k| {
            let q = &net.pipes[k];
            match net.rules.drop {
                DropRule::MatchInverts => q.inv_end,
                DropRule::MatchCrowns => q.inv_end + q.shape.rise() - d,
                DropRule::Fixed { drop } => q.inv_end - drop,
                DropRule::MatchFill { fill } => q.inv_end + fill * (q.shape.rise() - d),
            }
        })
        .reduce(f64::min)
}

/// Lay pipe `i`'s inverts by the rules (see the module notes); its
/// upstream pipes must be laid already. Cover is to the outside of the
/// pipe (crown plus wall; the wall is 0 for a pipe with no catalog part).
/// A water (pressure) network's pipe follows the ground at the minimum
/// cover at both ends, with no slope or drop rule.
pub fn lay_pipe(net: &mut PipeNetwork, i: usize, ground: &dyn Fn(f64, f64) -> Option<f64>) {
    let Some((a, b)) = net.ends(i) else { return };
    let r = net.rules.clone();
    let d = net.pipes[i].shape.rise() + net.pipes[i].wall_t();
    let len = net.length(i).max(1e-6);
    let mut start = net.structures[a].rim - r.min_cover - d;
    let end_cover = net.structures[b].rim - r.min_cover - d;
    let mut end = end_cover;
    if net.kind.gravity() {
        if let Some(lim) = drop_limit(net, i) {
            start = start.min(lim);
        }
        end = end_cover.min(start - net.min_slope_for(i) * len);
        if (start - end) / len > r.max_slope {
            start = end + r.max_slope * len;
        }
    }
    // Cover along the pipe, where the ground is known.
    if let Some((p0, p1)) = net.pipe_points(i) {
        let mut deficit: f64 = 0.0;
        for k in 1..10 {
            let t = k as f64 / 10.0;
            let (x, y) = (p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t);
            if let Some(g) = ground(x, y).filter(|g| g.is_finite()) {
                let crown = start + (end - start) * t + d;
                deficit = deficit.max(crown - (g - r.min_cover));
            }
        }
        if deficit > 1e-9 {
            start -= deficit;
            end -= deficit;
        }
    }
    net.pipes[i].inv_start = start;
    net.pipes[i].inv_end = end;
}

/// Lay every pipe not locked, downstream from the top of each branch.
pub fn lay_inverts(net: &mut PipeNetwork, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<usize, String> {
    // A pressure network has no flow order: each pipe follows the ground
    // at cover (U2).
    if !net.kind.gravity() {
        return super::waternet::lay_water(net, ground);
    }
    let order = net.order()?;
    let mut n = 0;
    for i in order {
        if !net.pipes[i].locked {
            lay_pipe(net, i, ground);
            n += 1;
        }
    }
    Ok(n)
}

// ── Files ───────────────────────────────────────────────────────────────

/// `<project>/hydraulics/pipes`.
pub fn pipes_dir(project: &Path) -> PathBuf {
    project.join("hydraulics").join("pipes")
}

pub fn network_path(project: &Path, name: &str) -> PathBuf {
    pipes_dir(project).join(format!("{}.json", crate::names::file_stem(name.trim())))
}

pub fn results_path(project: &Path, name: &str) -> PathBuf {
    pipes_dir(project).join(format!("{}.results.json", crate::names::file_stem(name.trim())))
}

/// Files in `hydraulics/pipes/` that are not networks: the parts catalog,
/// the clearance rules and the saved conflict check (U3).
pub const RESERVED_FILES: [&str; 3] = [super::catalog::CATALOG_FILE, super::interference::CLEARANCES_FILE, super::interference::CONFLICTS_FILE];

/// The saved networks' names, sorted ignoring case.
pub fn network_names(project: &Path) -> Vec<String> {
    let mut out: Vec<String> = crate::names::sorted_paths(&pipes_dir(project))
        .into_iter()
        .filter(|p| p.is_file())
        .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
        .filter(|f| f.ends_with(".json") && !f.ends_with(".results.json") && !RESERVED_FILES.iter().any(|r| f.eq_ignore_ascii_case(r)))
        .map(|f| {
            // The name the file holds (a name with : * ? and the like is
            // saved under its escaped stem); older files: the stem.
            std::fs::read_to_string(pipes_dir(project).join(&f))
                .ok()
                .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
                .and_then(|v| v.get("name")?.as_str().map(str::to_owned))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| f.trim_end_matches(".json").to_owned())
        })
        .collect();
    out.sort_by_key(|n| n.to_lowercase());
    out
}

/// A name a network can take. Any characters: the file is named by the
/// shared escaping ([`crate::names::file_stem`]) and holds the name, as
/// other objects' files do; [`save_network`] refuses a name whose file
/// holds another network. Refused here: no name, control characters, and
/// a name whose file would be a network's results file (`X.results`).
pub fn check_network_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the pipe network a name".into());
    }
    if n.chars().any(char::is_control) {
        return Err(format!("'{}': a network name may not hold control characters", n.escape_default()));
    }
    if crate::names::file_stem(n).to_ascii_lowercase().ends_with(".results") {
        return Err(format!("'{n}': a network name may not end in .results (the file of a network's results is named so)"));
    }
    let file = format!("{}.json", crate::names::file_stem(n));
    if let Some(r) = RESERVED_FILES.iter().find(|r| file.eq_ignore_ascii_case(r)) {
        return Err(format!("'{n}': hydraulics/pipes/{r} holds the parts catalog, the clearance rules or the conflict check; pick another name"));
    }
    Ok(n.to_owned())
}

/// The real name of network `name` (case ignored, `_` as a space).
pub fn find_network(project: &Path, name: &str) -> Option<String> {
    let names = network_names(project);
    crate::names::find_named(&names, name.trim()).map(|i| names[i].clone())
}

/// Network `name` with its real name.
pub fn load_network(project: &Path, name: &str) -> Result<(String, PipeNetwork), String> {
    let real = find_network(project, name).ok_or_else(|| {
        let names = network_names(project);
        if names.is_empty() {
            format!("No pipe network '{}': the project has none yet (RD_PIPENET makes them)", name.trim())
        } else {
            format!("No pipe network '{}' ({})", name.trim(), names.join(", "))
        }
    })?;
    let path = network_path(project, &real);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let m = PipeNetwork::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((real, m))
}

pub fn save_network(project: &Path, name: &str, m: &PipeNetwork) -> Result<PathBuf, String> {
    let n = check_network_name(name)?;
    m.check()?;
    let dir = pipes_dir(project);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let path = network_path(project, &n);
    crate::names::check_file_free(&path, &n, "pipe network")?;
    // The file holds the name, so one escaped to its stem reads back.
    let mut v = serde_json::to_value(m).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() {
        o.insert("name".into(), serde_json::Value::String(n.clone()));
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

/// Move network `name` and its results to `hydraulics/pipes/deleted/`.
pub fn delete_network(project: &Path, name: &str) -> Result<PathBuf, String> {
    let bin = pipes_dir(project).join("deleted");
    std::fs::create_dir_all(&bin).map_err(|e| format!("Cannot create {}: {e}", bin.display()))?;
    let src = network_path(project, name);
    let dst = bin.join(src.file_name().unwrap_or_default());
    crate::history::rename(&src, &dst).map_err(|e| format!("Cannot move {}: {e}", src.display()))?;
    let r = results_path(project, name);
    if r.is_file() {
        let _ = crate::history::rename(&r, bin.join(r.file_name().unwrap_or_default()));
    }
    Ok(dst)
}

pub fn save_results(project: &Path, name: &str, r: &super::pipecalc::NetResults) -> Result<PathBuf, String> {
    let path = results_path(project, name);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Cannot create {}: {e}", d.display()))?;
    }
    let text = serde_json::to_string_pretty(r).map_err(|e| e.to_string())?;
    crate::project::write_atomic(&path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(path)
}

pub fn load_results(project: &Path, name: &str) -> Option<super::pipecalc::NetResults> {
    let text = std::fs::read_to_string(results_path(project, name)).ok()?;
    serde_json::from_str(&text).ok()
}

// ── Project data ────────────────────────────────────────────────────────

/// The surface a new network takes by default: an existing ground one
/// first (a word of its name `EG`, `EX`, `EXG`, `OG`, `OGL`, `NGL`,
/// `Existing` or `Natural`, or `existing` in its description), else the
/// first surface that is not a grading or a
/// volume surface (their elevations are a pad's or depths, not the
/// ground rims sit on). `None` when there is no such surface.
pub fn default_surface(surfaces: &[crate::surface::SurfaceData]) -> Option<String> {
    use crate::surface::Definition;
    let ground: Vec<&crate::surface::SurfaceData> = surfaces.iter().filter(|s| !matches!(s.definition, Definition::Grading { .. }) && !s.definition.is_volume()).collect();
    let existing = |s: &crate::surface::SurfaceData| {
        let n = s.name.to_lowercase();
        let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let named = words.iter().any(|w| matches!(*w, "eg" | "ex" | "exg" | "existing" | "natural" | "ogl" | "ngl" | "og"));
        let desc = s.desc.as_deref().map(str::to_lowercase).is_some_and(|d| d.contains("existing"));
        named || desc
    };
    ground.iter().find(|s| existing(s)).or(ground.first()).map(|s| s.name.clone())
}

/// The network's surface from the project (`None`: the network has none).
pub fn network_surface(p: &Project, net: &PipeNetwork) -> Result<Option<crate::surface::SurfaceData>, String> {
    if net.surface.trim().is_empty() {
        return Ok(None);
    }
    let surfaces = p.surfaces();
    let names: Vec<&str> = surfaces.iter().map(|s| s.name.as_str()).collect();
    let i = crate::names::find_named(&names, &net.surface).ok_or_else(|| format!("No surface '{}' in the project ({})", net.surface, names.join(", ")))?;
    Ok(surfaces.into_iter().nth(i))
}

/// The hash of everything a run reads: the network and its surface's file.
pub fn inputs_hash(p: &Project, net: &PipeNetwork) -> String {
    let surface = if net.surface.trim().is_empty() { None } else { super::river::surface_print(p, &net.surface, None) };
    // A water network's finished surface too (only when it has one, so
    // other networks keep their hash).
    let fg = net.water.as_ref().map(|w| w.finished.trim()).filter(|f| !f.is_empty()).map(|f| super::river::surface_print(p, f, None));
    let parts = match fg {
        Some(fg) => serde_json::json!([serde_json::to_value(net).unwrap_or_default(), surface, fg]),
        None => serde_json::json!([serde_json::to_value(net).unwrap_or_default(), surface]),
    };
    crate::datarefs::file_hash(parts.to_string().as_bytes())
}

/// Whether network `name`'s results are missing (`None`) or out of date.
pub fn out_of_date(p: &Project, name: &str) -> Option<bool> {
    let (real, net) = load_network(&p.dir, name).ok()?;
    let r = load_results(&p.dir, &real)?;
    Some(inputs_hash(p, &net) != r.inputs_hash)
}
