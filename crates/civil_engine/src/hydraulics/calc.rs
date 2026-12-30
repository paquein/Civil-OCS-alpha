// SPDX-License-Identifier: GPL-3.0-or-later
//! The HCanales-style calculator (phase H2): one saved calculation
//! ([`Calc`]: what to compute, the section and the inputs) and what it
//! gives ([`compute`] → [`Output`]: the results table, a drawing of the
//! section with the water level and the yn / yc lines, a chart for the
//! calculation and, for gradually varied flow, the profile table).
//!
//! The editor window (`civil-editor --hydraulics`) is a thin view over this
//! module, so a saved calculation reads the same in the window, in its
//! export and in the Report Creator's `Hydraulic calcs` source. Files,
//! reports and SVG pictures are in [`super::calc_out`].

use serde::{Deserialize, Serialize};

use super::{
    alternate_depths, conjugate_depth, critical_depths, critical_slope, design_bottom_width, design_for_ratio, design_for_velocity, best_section_ratio,
    best_triangle, circular_diameter, energy_of, freeboard_usbr, froude_of, friction_slope, hydraulic_jump, manning_discharge, minimum_energy, normal_depth,
    pick_pipe, regime, specific_energy, specific_force, velocity, ChannelDesign, Direction, FlowSection, HydError, HydProps, IrregularSection, PrismaticReach,
    PrismaticSection, ProfilePoint, Section, Shape, Units,
};
use super::culvert::{Culvert, InletType, Zone, C_ROAD};
use super::pipenet::PipeShape;
use super::transition::TransitionType;
use super::weir::{villemonte, Weir, WeirKind};

/// What the calculator computes (HCanales' menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalcKind {
    #[default]
    NormalDepth,
    CriticalDepth,
    Design,
    SpecificEnergy,
    Jump,
    Gvf,
    Properties,
    Transition,
    Culvert,
    Weir,
}

impl CalcKind {
    pub const ALL: [CalcKind; 10] = [
        CalcKind::NormalDepth,
        CalcKind::CriticalDepth,
        CalcKind::Design,
        CalcKind::SpecificEnergy,
        CalcKind::Jump,
        CalcKind::Gvf,
        CalcKind::Properties,
        CalcKind::Transition,
        CalcKind::Culvert,
        CalcKind::Weir,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CalcKind::NormalDepth => "Normal depth",
            CalcKind::CriticalDepth => "Critical depth",
            CalcKind::Design => "Channel design",
            CalcKind::SpecificEnergy => "Specific energy",
            CalcKind::Jump => "Hydraulic jump",
            CalcKind::Gvf => "Gradually varied flow",
            CalcKind::Properties => "Section properties",
            CalcKind::Transition => "Transition",
            CalcKind::Culvert => "Culvert",
            CalcKind::Weir => "Weir",
        }
    }

    /// One line on what it gives, for the picker's hint.
    pub fn hint(self) -> &'static str {
        match self {
            CalcKind::NormalDepth => "Manning: the uniform-flow depth for Q, n and S",
            CalcKind::CriticalDepth => "the depth of minimum specific energy (Fr = 1)",
            CalcKind::Design => "best section, b for a depth or b/y, a velocity, a pipe diameter",
            CalcKind::SpecificEnergy => "E at a depth, the E–y curve and the alternate depth",
            CalcKind::Jump => "conjugate depths, length and energy loss",
            CalcKind::Gvf => "water surface profile by direct or standard step",
            CalcKind::Properties => "A, P, R, T, D, K at any depth",
            CalcKind::Transition => "contraction or expansion loss (Hinds), length by the 12.5° rule",
            CalcKind::Culvert => "headwater of a culvert for Q (HDS-5 inlet and outlet control, road overtopping)",
            CalcKind::Weir => "Q for a head, or the head for Q, with submergence",
        }
    }
}

/// The section kinds the calculator offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Rectangular,
    #[default]
    Trapezoidal,
    Triangular,
    Circular,
    Parabolic,
    Irregular,
}

impl ShapeKind {
    pub const ALL: [ShapeKind; 6] = [
        ShapeKind::Rectangular,
        ShapeKind::Trapezoidal,
        ShapeKind::Triangular,
        ShapeKind::Circular,
        ShapeKind::Parabolic,
        ShapeKind::Irregular,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ShapeKind::Rectangular => "Rectangular",
            ShapeKind::Trapezoidal => "Trapezoidal",
            ShapeKind::Triangular => "Triangular",
            ShapeKind::Circular => "Circular",
            ShapeKind::Parabolic => "Parabolic",
            ShapeKind::Irregular => "Irregular",
        }
    }
}

/// Channel design modes (HCanales / Villón ch. 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignMode {
    #[default]
    BestSection,
    BottomWidth,
    Ratio,
    Velocity,
    PipeDiameter,
}

impl DesignMode {
    pub const ALL: [DesignMode; 5] = [DesignMode::BestSection, DesignMode::BottomWidth, DesignMode::Ratio, DesignMode::Velocity, DesignMode::PipeDiameter];

    pub fn label(self) -> &'static str {
        match self {
            DesignMode::BestSection => "Best hydraulic section",
            DesignMode::BottomWidth => "Bottom width for a depth",
            DesignMode::Ratio => "Section for a b/y ratio",
            DesignMode::Velocity => "Section for a velocity",
            DesignMode::PipeDiameter => "Pipe diameter at a fill ratio",
        }
    }
}

/// How a gradually varied flow profile is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GvfMethod {
    #[default]
    StandardStep,
    DirectStep,
}

impl GvfMethod {
    pub const ALL: [GvfMethod; 2] = [GvfMethod::StandardStep, GvfMethod::DirectStep];

    pub fn label(self) -> &'static str {
        match self {
            GvfMethod::StandardStep => "Standard step (fixed Δx)",
            GvfMethod::DirectStep => "Direct step (depth steps)",
        }
    }
}

/// What the weir page computes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeirMode {
    #[default]
    QForH,
    HForQ,
}

impl WeirMode {
    pub const ALL: [WeirMode; 2] = [WeirMode::QForH, WeirMode::HForQ];

    pub fn label(self) -> &'static str {
        match self {
            WeirMode::QForH => "Q for a head H",
            WeirMode::HForQ => "Head H for a discharge Q",
        }
    }
}

/// Where an irregular section's points were sampled from: a project cross
/// section (a sample line of a group on an alignment, cut on a surface).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct XsSource {
    pub alignment: String,
    pub group: String,
    /// The sample line's displayed station.
    pub station: f64,
    pub surface: String,
}

/// One calculation, as saved in `hydraulics/calcs/<name>.json`. Every
/// number is SI (m, m³/s); a missing field reads as its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Calc {
    pub kind: CalcKind,
    pub shape: ShapeKind,
    pub design: DesignMode,
    pub method: GvfMethod,
    /// Discharge Q (m³/s).
    pub q: f64,
    /// Manning n (the main channel's, for an irregular section).
    pub n: f64,
    /// Bed slope S (m/m).
    pub s: f64,
    /// Bottom width b.
    pub b: f64,
    /// Side slopes (H:1V), left and right.
    pub zl: f64,
    pub zr: f64,
    /// Circle diameter.
    pub d: f64,
    /// Parabola: top width `top` at depth `y_ref`.
    pub top: f64,
    pub y_ref: f64,
    /// The given depth: section properties, specific energy, jump y1,
    /// and the design depth for a bottom width.
    pub y: f64,
    /// b/y for the ratio design.
    pub by_ratio: f64,
    /// y/D for the pipe design.
    pub fill: f64,
    /// Velocity for the velocity design.
    pub v: f64,
    /// GVF: control depth, end depth (direct step), reach length and Δx
    /// (standard step), number of depth steps (direct step).
    pub y_control: f64,
    pub y_end: f64,
    pub length: f64,
    pub dx: f64,
    pub steps: u32,
    /// Irregular section: (station, elevation) from left to right.
    pub points: Vec<[f64; 2]>,
    /// Bank stations; `None` takes the ends (all channel).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank_left: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bank_right: Option<f64>,
    pub n_lob: f64,
    pub n_rob: f64,
    /// The project cross section the points were taken from, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xs: Option<XsSource>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// Transition: the downstream section (trapezoid b2, z2), the bed drop
    /// through it, its type and a length set by hand.
    pub b2: f64,
    pub z2: f64,
    pub dz: f64,
    pub transition: TransitionType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trans_length: Option<f64>,
    /// Culvert: inlet, barrels, box rise (span is `b`), length, inverts,
    /// Ke (`None`: the inlet's), tailwater, road crest (`None`: no road),
    /// road weir length and C.
    pub inlet: InletType,
    pub barrels: u32,
    pub rise: f64,
    pub barrel_length: f64,
    pub inv_up: f64,
    pub inv_dn: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ke: Option<f64>,
    pub tw: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crest: Option<f64>,
    /// Weir length (the weir page's crest, the culvert's road).
    pub weir_len: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cw: Option<f64>,
    /// Weir: kind, mode, head, height P, end contractions, downstream head.
    pub weir_kind: WeirKind,
    pub weir_mode: WeirMode,
    pub head: f64,
    pub p: f64,
    pub ends: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub h2: Option<f64>,
}

impl Default for Calc {
    fn default() -> Self {
        Calc {
            kind: CalcKind::NormalDepth,
            shape: ShapeKind::Trapezoidal,
            design: DesignMode::BestSection,
            method: GvfMethod::StandardStep,
            q: 1.0,
            n: 0.015,
            s: 0.001,
            b: 1.0,
            zl: 1.0,
            zr: 1.0,
            d: 1.0,
            top: 2.0,
            y_ref: 1.0,
            y: 0.5,
            by_ratio: 2.0,
            fill: 0.75,
            v: 1.0,
            y_control: 1.5,
            y_end: 1.0,
            length: 500.0,
            dx: 10.0,
            steps: 10,
            points: vec![[0.0, 2.0], [2.0, 0.5], [4.0, 0.0], [6.0, 0.5], [8.0, 2.0]],
            bank_left: None,
            bank_right: None,
            n_lob: 0.035,
            n_rob: 0.035,
            xs: None,
            notes: String::new(),
            b2: 2.0,
            z2: 1.0,
            dz: 0.0,
            transition: TransitionType::StraightLine,
            trans_length: None,
            inlet: InletType::ConcreteSquareHeadwall,
            barrels: 1,
            rise: 1.0,
            barrel_length: 20.0,
            inv_up: 100.0,
            inv_dn: 99.8,
            ke: None,
            tw: 100.5,
            crest: None,
            weir_len: 10.0,
            cw: None,
            weir_kind: WeirKind::Broad,
            weir_mode: WeirMode::QForH,
            head: 0.5,
            p: 1.0,
            ends: 0,
            h2: None,
        }
    }
}

/// One typed input of the calculator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Input {
    Q,
    N,
    S,
    B,
    Zl,
    Zr,
    D,
    Top,
    YRef,
    Y,
    ByRatio,
    Fill,
    V,
    YControl,
    YEnd,
    Length,
    Dx,
    Steps,
    NLob,
    NRob,
    BankLeft,
    BankRight,
    B2,
    Z2,
    Dz,
    TransLength,
    Barrels,
    Rise,
    BarrelLength,
    InvUp,
    InvDn,
    Ke,
    Tw,
    Crest,
    WeirLen,
    Cw,
    Head,
    P,
    Ends,
    H2,
}

impl Input {
    pub const ALL: [Input; 40] = [
        Input::Q,
        Input::N,
        Input::S,
        Input::B,
        Input::Zl,
        Input::Zr,
        Input::D,
        Input::Top,
        Input::YRef,
        Input::Y,
        Input::ByRatio,
        Input::Fill,
        Input::V,
        Input::YControl,
        Input::YEnd,
        Input::Length,
        Input::Dx,
        Input::Steps,
        Input::NLob,
        Input::NRob,
        Input::BankLeft,
        Input::BankRight,
        Input::B2,
        Input::Z2,
        Input::Dz,
        Input::TransLength,
        Input::Barrels,
        Input::Rise,
        Input::BarrelLength,
        Input::InvUp,
        Input::InvDn,
        Input::Ke,
        Input::Tw,
        Input::Crest,
        Input::WeirLen,
        Input::Cw,
        Input::Head,
        Input::P,
        Input::Ends,
        Input::H2,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Input::Q => "Discharge Q",
            Input::N => "Manning n",
            Input::S => "Slope S",
            Input::B => "Bottom width b",
            Input::Zl => "Side slope zl (H:1V)",
            Input::Zr => "Side slope zr (H:1V)",
            Input::D => "Diameter D",
            Input::Top => "Top width T",
            Input::YRef => "at depth",
            Input::Y => "Depth y",
            Input::ByRatio => "Ratio b/y",
            Input::Fill => "Fill ratio y/D",
            Input::V => "Velocity V",
            Input::YControl => "Control depth",
            Input::YEnd => "End depth",
            Input::Length => "Reach length",
            Input::Dx => "Step Δx",
            Input::Steps => "Depth steps",
            Input::NLob => "n left overbank",
            Input::NRob => "n right overbank",
            Input::BankLeft => "Left bank station",
            Input::BankRight => "Right bank station",
            Input::B2 => "Bottom width b2 (downstream)",
            Input::Z2 => "Side slope z2 (downstream)",
            Input::Dz => "Bed drop Δz (z1 − z2)",
            Input::TransLength => "Length L",
            Input::Barrels => "Barrels",
            Input::Rise => "Rise H",
            Input::BarrelLength => "Barrel length",
            Input::InvUp => "Inlet invert",
            Input::InvDn => "Outlet invert",
            Input::Ke => "Entrance loss Ke",
            Input::Tw => "Tailwater elevation",
            Input::Crest => "Road crest elevation",
            Input::WeirLen => "Crest length L",
            Input::Cw => "Weir coefficient C (SI)",
            Input::Head => "Head H",
            Input::P => "Weir height P",
            Input::Ends => "End contractions",
            Input::H2 => "Downstream head H2",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Input::Q => "m³/s",
            Input::S => "m/m",
            Input::V => "m/s",
            Input::N | Input::Zl | Input::Zr | Input::ByRatio | Input::Fill | Input::Steps | Input::NLob | Input::NRob | Input::Z2 | Input::Barrels | Input::Ke | Input::Cw | Input::Ends => "",
            _ => "m",
        }
    }

    /// May the field be left blank (a bank: the section's end)?
    pub fn optional(self) -> bool {
        matches!(self, Input::BankLeft | Input::BankRight | Input::TransLength | Input::Ke | Input::Crest | Input::Cw | Input::H2)
    }

    /// What a blank optional field means.
    pub fn blank_hint(self) -> &'static str {
        match self {
            Input::BankLeft | Input::BankRight => "the end",
            Input::TransLength => "12.5° rule",
            Input::Ke => "the inlet's",
            Input::Crest => "no road",
            Input::Cw => "the default",
            Input::H2 => "free flow",
            _ => "",
        }
    }

    /// Why `v` is not a value this input takes; `None` when it is.
    pub fn check(self, v: f64) -> Option<String> {
        if !v.is_finite() {
            return Some("not a number".into());
        }
        let pos = v > 0.0;
        let bad = match self {
            Input::Q | Input::B | Input::Zl | Input::Zr | Input::ByRatio | Input::B2 | Input::Z2 | Input::Ke => (v < 0.0).then_some("must be zero or more"),
            Input::Barrels => (!(v >= 1.0 && v <= 50.0 && v.fract() == 0.0)).then_some("a whole number from 1 to 50"),
            Input::Ends => (!(v >= 0.0 && v <= 2.0 && v.fract() == 0.0)).then_some("0, 1 or 2"),
            Input::Dz | Input::InvUp | Input::InvDn | Input::Tw | Input::Crest | Input::H2 => None,
            Input::N | Input::NLob | Input::NRob => (!(pos && v < 1.0)).then_some("must be between 0 and 1"),
            Input::Fill => (!(pos && v <= 1.0)).then_some("must be over 0 and at most 1"),
            Input::Steps => (!(v >= 1.0 && v <= 5000.0 && v.fract() == 0.0)).then_some("a whole number from 1 to 5000"),
            Input::S | Input::BankLeft | Input::BankRight => None,
            _ => (!pos).then_some("must be more than 0"),
        };
        bad.map(str::to_owned)
    }

    /// Text for a field, the way the window first shows it.
    pub fn text(self, c: &Calc) -> String {
        match c.get(self) {
            Some(v) => trim_num(v),
            None => String::new(),
        }
    }
}

/// A number without trailing zeros (`0.015`, `2`, `1e-5` written in full).
pub fn trim_num(v: f64) -> String {
    let s = format!("{v}");
    if s.contains('e') {
        let t = format!("{v:.12}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        s
    }
}

impl Calc {
    /// The section-shape inputs for the current shape and calculation.
    pub fn shape_inputs(&self) -> Vec<Input> {
        match (self.kind, self.shape) {
            (CalcKind::Weir, _) => return vec![],
            (CalcKind::Culvert, ShapeKind::Rectangular) => return vec![Input::B, Input::Rise],
            (CalcKind::Culvert, _) => return vec![Input::D],
            _ => {}
        }
        let designed = self.kind == CalcKind::Design;
        match self.shape {
            ShapeKind::Rectangular if designed => vec![],
            ShapeKind::Rectangular => vec![Input::B],
            ShapeKind::Trapezoidal if designed => vec![Input::Zl, Input::Zr],
            ShapeKind::Trapezoidal => vec![Input::B, Input::Zl, Input::Zr],
            ShapeKind::Triangular if designed && self.design == DesignMode::BestSection => vec![],
            ShapeKind::Triangular => vec![Input::Zl, Input::Zr],
            ShapeKind::Circular if designed => vec![],
            ShapeKind::Circular => vec![Input::D],
            ShapeKind::Parabolic => vec![Input::Top, Input::YRef],
            ShapeKind::Irregular => vec![Input::NLob, Input::NRob, Input::BankLeft, Input::BankRight],
        }
    }

    /// The flow inputs for the current calculation.
    pub fn flow_inputs(&self) -> Vec<Input> {
        use Input::*;
        match self.kind {
            CalcKind::NormalDepth => vec![Q, N, S],
            CalcKind::CriticalDepth => vec![Q, N],
            CalcKind::Design => match self.design {
                DesignMode::BestSection => vec![Q, N, S],
                DesignMode::BottomWidth => vec![Q, N, S, Y],
                DesignMode::Ratio => vec![Q, N, S, ByRatio],
                DesignMode::Velocity => vec![Q, N, S, V],
                DesignMode::PipeDiameter => vec![Q, N, S, Fill],
            },
            CalcKind::SpecificEnergy | CalcKind::Jump => vec![Q, N, Y],
            CalcKind::Gvf => match self.method {
                GvfMethod::StandardStep => vec![Q, N, S, YControl, Length, Dx],
                GvfMethod::DirectStep => vec![Q, N, S, YControl, YEnd, Steps],
            },
            CalcKind::Properties => vec![Y, Q, N, S],
            CalcKind::Transition => vec![Q, Y, B2, Z2, Dz, TransLength],
            CalcKind::Culvert => vec![Q, N, Barrels, BarrelLength, InvUp, InvDn, Ke, Tw, Crest, WeirLen, Cw],
            CalcKind::Weir => {
                let mut v = match self.weir_mode {
                    WeirMode::QForH => vec![Head, WeirLen],
                    WeirMode::HForQ => vec![Q, WeirLen],
                };
                match self.weir_kind {
                    WeirKind::SharpRehbock => v.push(P),
                    WeirKind::SharpFrancis => v.push(Ends),
                    WeirKind::Broad => {}
                }
                v.extend([Cw, H2]);
                v
            }
        }
    }

    /// Every input the calculation reads, the shape's first.
    pub fn inputs(&self) -> Vec<Input> {
        let mut v = self.shape_inputs();
        v.extend(self.flow_inputs());
        v
    }

    /// The label an input reads under in this calculation.
    pub fn input_label(&self, i: Input) -> &'static str {
        match (self.kind, i) {
            (CalcKind::Jump, Input::Y) => "Depth y1 (either side)",
            (CalcKind::Design, Input::Y) => "Flow depth y",
            (CalcKind::Properties, Input::Q) => "Discharge Q (0: geometry only)",
            (CalcKind::Properties, Input::S) => "Slope S (for yn)",
            (CalcKind::Gvf, Input::S) => "Bed slope S0",
            (CalcKind::Gvf, Input::YControl) => "Control depth (at station 0)",
            (CalcKind::Transition, Input::Y) => "Depth y2 (downstream)",
            (CalcKind::Transition, Input::B) => "Bottom width b1 (upstream)",
            (CalcKind::Transition, Input::Zl) => "Side slope zl1 (upstream)",
            (CalcKind::Transition, Input::Zr) => "Side slope zr1 (upstream)",
            (CalcKind::Culvert, Input::Q) => "Total discharge Q",
            (CalcKind::Culvert, Input::B) => "Span B",
            (CalcKind::Culvert, Input::N) => "Barrel Manning n",
            (CalcKind::Culvert, Input::WeirLen) => "Road weir length",
            (CalcKind::Culvert, Input::Cw) => "Road weir C (SI)",
            _ => i.label(),
        }
    }

    pub fn get(&self, i: Input) -> Option<f64> {
        Some(match i {
            Input::Q => self.q,
            Input::N => self.n,
            Input::S => self.s,
            Input::B => self.b,
            Input::Zl => self.zl,
            Input::Zr => self.zr,
            Input::D => self.d,
            Input::Top => self.top,
            Input::YRef => self.y_ref,
            Input::Y => self.y,
            Input::ByRatio => self.by_ratio,
            Input::Fill => self.fill,
            Input::V => self.v,
            Input::YControl => self.y_control,
            Input::YEnd => self.y_end,
            Input::Length => self.length,
            Input::Dx => self.dx,
            Input::Steps => f64::from(self.steps),
            Input::NLob => self.n_lob,
            Input::NRob => self.n_rob,
            Input::BankLeft => return self.bank_left,
            Input::BankRight => return self.bank_right,
            Input::B2 => self.b2,
            Input::Z2 => self.z2,
            Input::Dz => self.dz,
            Input::TransLength => return self.trans_length,
            Input::Barrels => f64::from(self.barrels),
            Input::Rise => self.rise,
            Input::BarrelLength => self.barrel_length,
            Input::InvUp => self.inv_up,
            Input::InvDn => self.inv_dn,
            Input::Ke => return self.ke,
            Input::Tw => self.tw,
            Input::Crest => return self.crest,
            Input::WeirLen => self.weir_len,
            Input::Cw => return self.cw,
            Input::Head => self.head,
            Input::P => self.p,
            Input::Ends => f64::from(self.ends),
            Input::H2 => return self.h2,
        })
    }

    /// Set an input (`None` blanks a bank; it is ignored elsewhere).
    pub fn set(&mut self, i: Input, v: Option<f64>) {
        let Some(x) = v else {
            match i {
                Input::BankLeft => self.bank_left = None,
                Input::BankRight => self.bank_right = None,
                Input::TransLength => self.trans_length = None,
                Input::Ke => self.ke = None,
                Input::Crest => self.crest = None,
                Input::Cw => self.cw = None,
                Input::H2 => self.h2 = None,
                _ => {}
            }
            return;
        };
        match i {
            Input::Q => self.q = x,
            Input::N => self.n = x,
            Input::S => self.s = x,
            Input::B => self.b = x,
            Input::Zl => self.zl = x,
            Input::Zr => self.zr = x,
            Input::D => self.d = x,
            Input::Top => self.top = x,
            Input::YRef => self.y_ref = x,
            Input::Y => self.y = x,
            Input::ByRatio => self.by_ratio = x,
            Input::Fill => self.fill = x,
            Input::V => self.v = x,
            Input::YControl => self.y_control = x,
            Input::YEnd => self.y_end = x,
            Input::Length => self.length = x,
            Input::Dx => self.dx = x,
            Input::Steps => self.steps = x.round().clamp(1.0, 5000.0) as u32,
            Input::NLob => self.n_lob = x,
            Input::NRob => self.n_rob = x,
            Input::BankLeft => self.bank_left = Some(x),
            Input::BankRight => self.bank_right = Some(x),
            Input::B2 => self.b2 = x,
            Input::Z2 => self.z2 = x,
            Input::Dz => self.dz = x,
            Input::TransLength => self.trans_length = Some(x),
            Input::Barrels => self.barrels = x.round().clamp(1.0, 50.0) as u32,
            Input::Rise => self.rise = x,
            Input::BarrelLength => self.barrel_length = x,
            Input::InvUp => self.inv_up = x,
            Input::InvDn => self.inv_dn = x,
            Input::Ke => self.ke = Some(x),
            Input::Tw => self.tw = x,
            Input::Crest => self.crest = Some(x),
            Input::WeirLen => self.weir_len = x,
            Input::Cw => self.cw = Some(x),
            Input::Head => self.head = x,
            Input::P => self.p = x,
            Input::Ends => self.ends = x.round().clamp(0.0, 2.0) as u32,
            Input::H2 => self.h2 = Some(x),
        }
    }

    /// The first input whose value it does not take, with why.
    pub fn bad_input(&self) -> Option<(Input, String)> {
        self.inputs().into_iter().find_map(|i| self.get(i).and_then(|v| i.check(v)).map(|e| (i, e)))
    }

    /// The section the calculation (other than a design) works on.
    pub fn section(&self) -> Result<Section, String> {
        let shape = match self.shape {
            ShapeKind::Rectangular => Shape::Rectangular { b: self.b },
            ShapeKind::Trapezoidal => Shape::Trapezoidal { b: self.b, zl: self.zl, zr: self.zr },
            ShapeKind::Triangular => Shape::Triangular { zl: self.zl, zr: self.zr },
            ShapeKind::Circular => Shape::Circular { d: self.d },
            ShapeKind::Parabolic => {
                if !(self.top > 0.0 && self.y_ref > 0.0) {
                    return Err("the parabola needs a top width and its depth above 0".into());
                }
                Shape::parabolic_from_top_width(self.top, self.y_ref)
            }
            ShapeKind::Irregular => return self.irregular().map(Section::Irregular),
        };
        PrismaticSection::new(shape, self.n).map(Section::Prismatic).map_err(|e| e.to_string())
    }

    fn irregular(&self) -> Result<IrregularSection, String> {
        if self.points.len() < 3 {
            return Err("an irregular section needs at least three station, elevation points".into());
        }
        let pts: Vec<(f64, f64)> = self.points.iter().map(|p| (p[0], p[1])).collect();
        let (x0, x1) = (pts[0].0, pts[pts.len() - 1].0);
        let bl = self.bank_left.unwrap_or(x0);
        let br = self.bank_right.unwrap_or(x1);
        IrregularSection::new(pts, bl, br, self.n_lob, self.n, self.n_rob).map_err(|e| e.to_string())
    }

    /// A short name of the section: `Trapezoidal b=1 zl=1 zr=1`.
    pub fn section_text(&self) -> String {
        let n = trim_num;
        match self.shape {
            _ if self.kind == CalcKind::Weir => format!("{} weir, L={}", self.weir_kind.label(), n(self.weir_len)),
            ShapeKind::Rectangular if self.kind == CalcKind::Culvert => format!("{} x box {}x{}", self.barrels, n(self.b), n(self.rise)),
            _ if self.kind == CalcKind::Culvert => format!("{} x circular D={}", self.barrels, n(self.d)),
            ShapeKind::Rectangular if self.kind == CalcKind::Transition => format!("Rectangular b={} to trapezoidal b2={} z2={}", n(self.b), n(self.b2), n(self.z2)),
            ShapeKind::Trapezoidal if self.kind == CalcKind::Transition => format!("Trapezoidal b={} zl={} zr={} to b2={} z2={}", n(self.b), n(self.zl), n(self.zr), n(self.b2), n(self.z2)),
            _ if self.kind == CalcKind::Design && self.design == DesignMode::PipeDiameter => "Circular (designed)".into(),
            ShapeKind::Rectangular if self.kind == CalcKind::Design => "Rectangular (designed)".into(),
            ShapeKind::Trapezoidal if self.kind == CalcKind::Design => format!("Trapezoidal zl={} zr={} (designed)", n(self.zl), n(self.zr)),
            ShapeKind::Rectangular => format!("Rectangular b={}", n(self.b)),
            ShapeKind::Trapezoidal => format!("Trapezoidal b={} zl={} zr={}", n(self.b), n(self.zl), n(self.zr)),
            ShapeKind::Triangular => format!("Triangular zl={} zr={}", n(self.zl), n(self.zr)),
            ShapeKind::Circular => format!("Circular D={}", n(self.d)),
            ShapeKind::Parabolic => format!("Parabolic T={} at y={}", n(self.top), n(self.y_ref)),
            ShapeKind::Irregular => match &self.xs {
                Some(x) => format!("Irregular, {} points ({} {} at {} on {})", self.points.len(), x.alignment, x.group, crate::format::format_station(x.station, 2), x.surface),
                None => format!("Irregular, {} points", self.points.len()),
            },
        }
    }

    /// The shapes this calculation offers.
    pub fn kind_shapes(&self) -> Vec<ShapeKind> {
        match self.kind {
            CalcKind::Design => Self::design_shapes(self.design).to_vec(),
            CalcKind::Transition => vec![ShapeKind::Rectangular, ShapeKind::Trapezoidal],
            CalcKind::Culvert => vec![ShapeKind::Circular, ShapeKind::Rectangular],
            CalcKind::Weir => vec![],
            _ => ShapeKind::ALL.to_vec(),
        }
    }

    /// A shape's name in this calculation (a culvert's rectangle is a box).
    pub fn shape_label(&self, s: ShapeKind) -> &'static str {
        match (self.kind, s) {
            (CalcKind::Culvert, ShapeKind::Rectangular) => "Box",
            _ => s.label(),
        }
    }

    /// The culvert of a culvert calculation.
    pub fn culvert(&self) -> Culvert {
        let shape = match self.shape {
            ShapeKind::Rectangular => PipeShape::Box { span: self.b, rise: self.rise },
            _ => PipeShape::Circular { d: self.d },
        };
        Culvert {
            shape,
            barrels: self.barrels,
            length: self.barrel_length,
            inv_up: self.inv_up,
            inv_dn: self.inv_dn,
            n: self.n,
            ke: self.ke.unwrap_or(self.inlet.coef().ke),
            inlet: self.inlet,
            road: self.crest.map(|z| Weir::broad(z, self.weir_len, self.cw.unwrap_or(C_ROAD))),
        }
    }

    /// The weir of a weir calculation (crest at 0: heads are elevations).
    pub fn weir(&self) -> Weir {
        Weir {
            kind: self.weir_kind,
            crest: 0.0,
            length: self.weir_len,
            c: self.cw,
            height: (self.weir_kind == WeirKind::SharpRehbock).then_some(self.p),
            contractions: if self.weir_kind == WeirKind::SharpFrancis { self.ends } else { 0 },
        }
    }

    /// The shapes a design mode accepts.
    pub fn design_shapes(mode: DesignMode) -> &'static [ShapeKind] {
        match mode {
            DesignMode::PipeDiameter => &[ShapeKind::Circular],
            DesignMode::BestSection => &[ShapeKind::Rectangular, ShapeKind::Trapezoidal, ShapeKind::Triangular],
            DesignMode::Velocity => &[ShapeKind::Rectangular, ShapeKind::Trapezoidal, ShapeKind::Triangular],
            DesignMode::BottomWidth | DesignMode::Ratio => &[ShapeKind::Rectangular, ShapeKind::Trapezoidal],
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a calc serializes") + "\n"
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("not a hydraulics calculation: {e}"))
    }
}

// ── Output ──────────────────────────────────────────────────────────────

/// A result's value.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    /// A number and its decimals.
    Num(f64, u8),
    Text(String),
}

/// One line of the results table.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultRow {
    pub label: String,
    /// The usual symbol (`yn`, `A`, `Fr`); looked up by [`Output::value`].
    pub symbol: String,
    pub value: Val,
    pub unit: String,
}

impl ResultRow {
    /// The value as written (numbers never `-0.000`).
    pub fn text(&self) -> String {
        match &self.value {
            Val::Num(v, d) => crate::report::fixed(*v, *d),
            Val::Text(t) => t.clone(),
        }
    }
}

/// The section drawn with its water: an outline in (x, height above the
/// invert), the water depth, and labelled depth lines (yn, yc, y1, y2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Drawing {
    pub outline: Vec<[f64; 2]>,
    pub water: Option<f64>,
    pub marks: Vec<(String, f64)>,
}

impl Drawing {
    /// The wet part of the outline under depth `y`: runs of outline points
    /// at or below it, each starting and ending on the water line. Filling
    /// between each run and the water line shades the water.
    pub fn wet_runs(&self, y: f64) -> Vec<Vec<[f64; 2]>> {
        let pts = &self.outline;
        let mut runs = Vec::new();
        let mut cur: Vec<[f64; 2]> = Vec::new();
        for (i, p) in pts.iter().enumerate() {
            if p[1] <= y {
                cur.push(*p);
            }
            if let Some(q) = pts.get(i + 1) {
                if (p[1] <= y) != (q[1] <= y) {
                    let t = (y - p[1]) / (q[1] - p[1]);
                    cur.push([p[0] + t * (q[0] - p[0]), y]);
                    if p[1] <= y {
                        runs.push(std::mem::take(&mut cur));
                    }
                }
            }
        }
        if cur.len() >= 2 {
            runs.push(cur);
        }
        runs.retain(|r| r.len() >= 2);
        runs
    }

    /// The x extent of the water line at depth `y` on each wet run.
    pub fn water_lines(&self, y: f64) -> Vec<[f64; 2]> {
        self.wet_runs(y).iter().map(|r| [r[0][0], r[r.len() - 1][0]]).collect()
    }
}

/// How a chart series is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Line,
    Dashed,
    /// Marked points.
    Points,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub points: Vec<[f64; 2]>,
    pub style: Style,
}

/// A chart: the E–y curve, the M–y curve, a rating curve or a water
/// surface profile.
#[derive(Debug, Clone, PartialEq)]
pub struct Chart {
    pub title: String,
    pub x_label: String,
    pub y_label: String,
    pub series: Vec<Series>,
}

impl Chart {
    /// (x min, x max, y min, y max) over every series; `None` when empty.
    pub fn bounds(&self) -> Option<[f64; 4]> {
        let mut b = [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY];
        for p in self.series.iter().flat_map(|s| &s.points) {
            if p[0].is_finite() && p[1].is_finite() {
                b = [b[0].min(p[0]), b[1].max(p[0]), b[2].min(p[1]), b[3].max(p[1])];
            }
        }
        b[0].is_finite().then_some(b)
    }
}

/// A table of numbers (the GVF profile).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Table {
    /// (heading, unit, decimals) per column.
    pub columns: Vec<(String, String, u8)>,
    pub rows: Vec<Vec<f64>>,
}

/// What a calculation gives.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Output {
    pub rows: Vec<ResultRow>,
    pub drawing: Option<Drawing>,
    pub chart: Option<Chart>,
    pub table: Option<Table>,
    pub notes: Vec<String>,
}

impl Output {
    /// The number under `symbol`, if there is one.
    pub fn value(&self, symbol: &str) -> Option<f64> {
        self.rows.iter().find(|r| r.symbol == symbol).and_then(|r| match r.value {
            Val::Num(v, _) => Some(v),
            Val::Text(_) => None,
        })
    }

    /// The text under `symbol`.
    pub fn text(&self, symbol: &str) -> Option<String> {
        self.rows.iter().find(|r| r.symbol == symbol).map(ResultRow::text)
    }

    fn num(&mut self, label: &str, symbol: &str, v: f64, decimals: u8, unit: &str) {
        self.rows.push(ResultRow { label: label.into(), symbol: symbol.into(), value: Val::Num(v, decimals), unit: unit.into() });
    }

    fn txt(&mut self, label: &str, symbol: &str, v: impl Into<String>) {
        self.rows.push(ResultRow { label: label.into(), symbol: symbol.into(), value: Val::Text(v.into()), unit: String::new() });
    }

    /// A, P, R, T, D at `p`.
    fn geometry(&mut self, p: &HydProps) {
        self.num("Area", "A", p.area, 4, "m²");
        self.num("Wetted perimeter", "P", p.wetted_perimeter, 4, "m");
        self.num("Hydraulic radius", "R", p.hydraulic_radius, 4, "m");
        self.num("Top width", "T", p.top_width, 4, "m");
        if p.hydraulic_depth.is_finite() {
            self.num("Hydraulic depth", "D", p.hydraulic_depth, 4, "m");
        }
    }

    /// V, Fr, regime and E at `p` for `q`.
    fn flow(&mut self, p: &HydProps, q: f64, u: &Units) {
        let fr = froude_of(p, q, u);
        self.num("Velocity", "V", velocity(p, q), 4, "m/s");
        self.num("Velocity head", "hv", p.alpha * velocity(p, q).powi(2) / (2.0 * u.g), 4, "m");
        self.num("Froude number", "Fr", fr, 4, "");
        self.txt("Flow regime", "regime", format!("{:?}", regime(fr)));
        self.num("Specific energy", "E", energy_of(p, q, u), 4, "m");
    }
}

fn hyd(e: HydError) -> String {
    match e {
        HydError::AboveCapacity { q_max } => format!("Q is above the section's free-surface capacity ({q_max:.4} m³/s)"),
        HydError::Invalid(s) => s,
        HydError::NoSolution(s) => format!("no solution: {s}"),
    }
}

/// Compute calculation `c` (SI units).
pub fn compute(c: &Calc) -> Result<Output, String> {
    if let Some((i, e)) = c.bad_input() {
        return Err(format!("{}: {e}", c.input_label(i)));
    }
    let u = Units::si();
    let mut o = match c.kind {
        CalcKind::NormalDepth => normal(c, &u)?,
        CalcKind::CriticalDepth => critical(c, &u)?,
        CalcKind::Design => design(c, &u)?,
        CalcKind::SpecificEnergy => energy(c, &u)?,
        CalcKind::Jump => jump(c, &u)?,
        CalcKind::Gvf => gvf(c, &u)?,
        CalcKind::Properties => properties(c, &u)?,
        CalcKind::Transition => transition_calc(c, &u)?,
        CalcKind::Culvert => culvert_calc(c)?,
        CalcKind::Weir => weir_calc(c)?,
    };
    if c.shape == ShapeKind::Irregular && !matches!(c.kind, CalcKind::Design | CalcKind::Transition | CalcKind::Culvert | CalcKind::Weir) {
        o.notes.push("Irregular section: conveyance is subdivided at the banks and n changes (HEC-RAS); α is not 1.".into());
    }
    Ok(o)
}

fn need_q(q: f64) -> Result<(), String> {
    if q > 0.0 {
        Ok(())
    } else {
        Err("Discharge Q: must be more than 0".into())
    }
}

fn need_s(s: f64) -> Result<(), String> {
    if s > 0.0 {
        Ok(())
    } else {
        Err("Slope S: must be more than 0 for uniform flow".into())
    }
}

/// The primary critical depth, and a note when there are several.
fn yc_of(sec: &Section, q: f64, u: &Units, o: &mut Output) -> Result<f64, String> {
    let cd = critical_depths(sec, q, u).map_err(hyd)?;
    if cd.depths.len() > 1 {
        let all: Vec<String> = cd.depths.iter().map(|d| format!("{d:.4}")).collect();
        o.notes.push(format!("Several critical depths (compound section): {} m; {:.4} m (the lowest specific energy, as HEC-RAS) is used.", all.join(", "), cd.primary));
    }
    Ok(cd.primary)
}

/// The outline drawn for a section, up to `h` above the invert.
pub fn outline(sec: &Section, h: f64) -> Vec<[f64; 2]> {
    match sec {
        Section::Irregular(s) => {
            let z0 = s.invert();
            s.points().iter().map(|p| [p.0, p.1 - z0]).collect()
        }
        Section::Prismatic(p) => match p.shape {
            Shape::Rectangular { b } => vec![[-b / 2.0, h], [-b / 2.0, 0.0], [b / 2.0, 0.0], [b / 2.0, h]],
            Shape::Trapezoidal { b, zl, zr } => vec![[-b / 2.0 - zl * h, h], [-b / 2.0, 0.0], [b / 2.0, 0.0], [b / 2.0 + zr * h, h]],
            Shape::Triangular { zl, zr } => vec![[-zl * h, h], [0.0, 0.0], [zr * h, h]],
            Shape::Circular { d } | Shape::UShaped { d } => {
                // From the crown round the left side to the invert and back up.
                let r = d / 2.0;
                (0..=72)
                    .map(|k| {
                        let a = std::f64::consts::PI * k as f64 / 36.0;
                        [-r * a.sin(), r + r * a.cos()]
                    })
                    .collect()
            }
            Shape::Parabolic { focal } => {
                let n = 24;
                let mut v: Vec<[f64; 2]> = (0..=n).map(|k| h * (1.0 - k as f64 / n as f64)).map(|z| [-2.0 * (focal * z).sqrt(), z]).collect();
                v.extend((1..=n).map(|k| h * k as f64 / n as f64).map(|z| [2.0 * (focal * z).sqrt(), z]));
                v
            }
        },
    }
}

/// A drawing with water at `water` and the given depth lines; open shapes
/// are drawn to 1.3 times the deepest of them.
fn drawing(sec: &Section, water: Option<f64>, marks: Vec<(String, f64)>) -> Drawing {
    let deepest = marks.iter().map(|m| m.1).chain(water).fold(0.0_f64, f64::max);
    let h = (deepest * 1.3).max(0.1);
    Drawing { outline: outline(sec, h), water, marks }
}

/// The deepest a curve's samples go: open sections `k` times `y`, a pipe
/// just under its crown.
fn depth_cap(sec: &Section, y: f64) -> f64 {
    match sec.max_depth() {
        Some(d) => (y * 1.6).min(d * 0.995),
        None => y,
    }
}

/// The E–y curve around the depths of interest (x = E, y = depth), with
/// the line E = y, yc and the marked depths.
fn energy_chart(sec: &Section, q: f64, u: &Units, yc: f64, marks: &[(&str, f64)]) -> Chart {
    let top = marks.iter().map(|m| m.1).fold(yc, f64::max);
    let hi = depth_cap(sec, top * 1.8).max(yc * 1.05);
    let lo = marks.iter().map(|m| m.1).fold(yc, f64::min) * 0.55;
    let e_max = marks.iter().map(|m| specific_energy(sec, q, m.1, u)).fold(specific_energy(sec, q, yc, u), f64::max) * 1.6;
    let curve: Vec<[f64; 2]> = super::energy_curve(sec, q, lo, hi, 160, u).into_iter().map(|(y, e)| [e, y]).filter(|p| p[0] <= e_max).collect();
    let emin = specific_energy(sec, q, yc, u);
    let mut series = vec![
        Series { name: "E–y".into(), points: curve, style: Style::Line },
        Series { name: "E = y".into(), points: vec![[0.0, 0.0], [hi, hi]], style: Style::Dashed },
        Series { name: "yc".into(), points: vec![[0.0, yc], [emin, yc]], style: Style::Dashed },
    ];
    for (name, y) in marks {
        series.push(Series { name: (*name).into(), points: vec![[specific_energy(sec, q, *y, u), *y]], style: Style::Points });
    }
    Chart { title: format!("Specific energy, Q = {} m³/s", trim_num(q)), x_label: "E (m)".into(), y_label: "y (m)".into(), series }
}

fn normal(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    need_s(c.s)?;
    let sec = c.section()?;
    let mut o = Output::default();
    let nd = normal_depth(&sec, c.q, c.s, u).map_err(hyd)?;
    let yn = nd.depth();
    let p = sec.props(yn, u);
    o.num("Normal depth", "yn", yn, 4, "m");
    o.geometry(&p);
    o.flow(&p, c.q, u);
    let yc = yc_of(&sec, c.q, u, &mut o)?;
    o.num("Critical depth", "yc", yc, 4, "m");
    let sc = critical_slope(&sec, c.q, u).map_err(hyd)?;
    o.num("Critical slope", "Sc", sc, 6, "m/m");
    o.txt("Slope", "slope", if (c.s - sc).abs() <= 1e-9 * sc { "critical" } else if c.s < sc { "mild (S < Sc)" } else { "steep (S > Sc)" });
    if let Some(d) = sec.max_depth() {
        o.num("Fill ratio", "y/D", yn / d, 4, "");
        let full = PrismaticSection::new(Shape::Circular { d }, c.n).map_err(|e| e.to_string())?;
        o.num("Full-flow discharge", "Qfull", manning_discharge(&full, d, c.s, u), 4, "m³/s");
        if let Some(cap) = super::capacity(&sec, c.s, u) {
            o.num("Largest free-surface discharge", "Qmax", cap.q, 4, "m³/s");
        }
    }
    if nd.depths.len() > 1 {
        let all: Vec<String> = nd.depths.iter().map(|d| format!("{d:.4}")).collect();
        o.notes.push(format!("Q has {} normal depths ({} m); the lowest is shown.", nd.depths.len(), all.join(", ")));
    }
    o.drawing = Some(drawing(&sec, Some(yn), vec![("yn".into(), yn), ("yc".into(), yc)]));
    // The rating curve Q(y) with yn marked.
    let hi = match sec.max_depth() {
        Some(d) => d,
        None => yn.max(yc) * 1.6,
    };
    let curve: Vec<[f64; 2]> = (1..=120).map(|k| hi * k as f64 / 120.0).map(|y| [manning_discharge(&sec, y, c.s, u), y]).collect();
    o.chart = Some(Chart {
        title: format!("Rating curve, n = {}, S = {}", trim_num(c.n), trim_num(c.s)),
        x_label: "Q (m³/s)".into(),
        y_label: "y (m)".into(),
        series: vec![
            Series { name: "Q(y)".into(), points: curve, style: Style::Line },
            Series { name: "yn".into(), points: vec![[c.q, yn]], style: Style::Points },
        ],
    });
    Ok(o)
}

fn critical(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    let sec = c.section()?;
    let mut o = Output::default();
    let yc = yc_of(&sec, c.q, u, &mut o)?;
    let p = sec.props(yc, u);
    o.num("Critical depth", "yc", yc, 4, "m");
    o.geometry(&p);
    o.flow(&p, c.q, u);
    o.num("Minimum specific energy", "Emin", energy_of(&p, c.q, u), 4, "m");
    o.num("Critical slope", "Sc", friction_slope(&p, c.q), 6, "m/m");
    o.drawing = Some(drawing(&sec, Some(yc), vec![("yc".into(), yc)]));
    o.chart = Some(energy_chart(&sec, c.q, u, yc, &[("yc", yc)]));
    Ok(o)
}

/// Commercial pipe diameters (m) the pipe design picks from.
pub const PIPE_SIZES: [f64; 22] = [
    0.15, 0.2, 0.25, 0.3, 0.375, 0.45, 0.525, 0.6, 0.675, 0.75, 0.825, 0.9, 1.05, 1.2, 1.35, 1.5, 1.65, 1.8, 2.1, 2.4, 2.7, 3.0,
];

fn design(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    need_s(c.s)?;
    if !Calc::design_shapes(c.design).contains(&c.shape) {
        let ok: Vec<&str> = Calc::design_shapes(c.design).iter().map(|s| s.label()).collect();
        return Err(format!("{} works on {} sections", c.design.label(), ok.join(", ").to_lowercase()));
    }
    let mut o = Output::default();
    if c.design == DesignMode::PipeDiameter {
        let d = circular_diameter(c.q, c.n, c.s, c.fill, u).map_err(hyd)?;
        let sec = Section::Prismatic(PrismaticSection::new(Shape::Circular { d }, c.n).map_err(|e| e.to_string())?);
        let y = c.fill * d;
        let p = sec.props(y, u);
        o.num("Diameter", "Dpipe", d, 4, "m");
        o.num("Flow depth", "y", y, 4, "m");
        o.geometry(&p);
        o.flow(&p, c.q, u);
        let yc = yc_of(&sec, c.q, u, &mut o)?;
        o.num("Critical depth", "yc", yc, 4, "m");
        match pick_pipe(c.q, c.n, c.s, c.fill, &PIPE_SIZES, u) {
            Some(dc) => {
                let sc = PrismaticSection::new(Shape::Circular { d: dc }, c.n).map_err(|e| e.to_string())?;
                let yn = normal_depth(&sc, c.q, c.s, u).map_err(hyd)?.depth();
                o.num("Commercial diameter", "Dc", dc, 3, "m");
                o.num("Its normal depth", "ync", yn, 4, "m");
                o.num("Its fill ratio", "ync/D", yn / dc, 4, "");
            }
            None => o.notes.push(format!("No commercial size up to {} m carries Q at y/D = {}.", PIPE_SIZES[PIPE_SIZES.len() - 1], trim_num(c.fill))),
        }
        o.drawing = Some(drawing(&sec, Some(y), vec![("y".into(), y), ("yc".into(), yc)]));
        o.chart = Some(energy_chart(&sec, c.q, u, yc, &[("y", y)]));
        return Ok(o);
    }
    let (zl, zr) = match c.shape {
        ShapeKind::Rectangular => (0.0, 0.0),
        _ => (c.zl, c.zr),
    };
    let tri = c.shape == ShapeKind::Triangular;
    let found: ChannelDesign = match c.design {
        DesignMode::BestSection if tri => {
            o.notes.push("The best triangle has z = 1 on both sides (the typed slopes are not used).".into());
            best_triangle(c.q, c.n, c.s, u).map_err(hyd)?
        }
        DesignMode::BestSection => design_for_ratio(c.q, c.n, c.s, zl, zr, best_section_ratio(zl, zr), u).map_err(hyd)?,
        DesignMode::BottomWidth => design_bottom_width(c.q, c.n, c.s, zl, zr, c.y, u).map_err(hyd)?,
        DesignMode::Ratio => design_for_ratio(c.q, c.n, c.s, zl, zr, c.by_ratio, u).map_err(hyd)?,
        DesignMode::Velocity => {
            let all = design_for_velocity(c.q, c.v, c.n, c.s, zl, zr, u).map_err(hyd)?;
            let all: Vec<ChannelDesign> = if tri { all.into_iter().filter(|d| d.b <= 1e-6).collect() } else { all };
            let first = *all.first().ok_or("no triangle carries Q at that velocity; try a trapezoid")?;
            if all.len() > 1 {
                let more: Vec<String> = all[1..].iter().map(|d| format!("b = {:.4} m, y = {:.4} m", d.b, d.y)).collect();
                o.notes.push(format!("Also carries Q at that velocity: {}.", more.join("; ")));
            }
            first
        }
        DesignMode::PipeDiameter => unreachable!("handled above"),
    };
    let shape = if found.b <= 1e-9 {
        Shape::Triangular { zl: found.zl, zr: found.zr }
    } else if found.zl == 0.0 && found.zr == 0.0 {
        Shape::Rectangular { b: found.b }
    } else {
        Shape::Trapezoidal { b: found.b, zl: found.zl, zr: found.zr }
    };
    let sec = Section::Prismatic(PrismaticSection::new(shape, c.n).map_err(|e| e.to_string())?);
    let p = sec.props(found.y, u);
    o.num("Bottom width", "b", found.b, 4, "m");
    o.num("Flow depth", "y", found.y, 4, "m");
    if found.y > 0.0 {
        o.num("Ratio b/y", "b/y", found.b / found.y, 4, "");
    }
    o.geometry(&p);
    o.flow(&p, c.q, u);
    let yc = yc_of(&sec, c.q, u, &mut o)?;
    o.num("Critical depth", "yc", yc, 4, "m");
    let fb = freeboard_usbr(c.q, found.y);
    o.num("Freeboard (USBR)", "fb", fb, 3, "m");
    o.num("Total depth y + fb", "H", found.y + fb, 3, "m");
    let (_, _, t_top, _) = match shape {
        Shape::Rectangular { b } => (0.0, 0.0, b, 0.0),
        s => s.geometry(found.y + fb),
    };
    o.num("Top width at H", "TH", t_top, 3, "m");
    let mut d = drawing(&sec, Some(found.y), vec![("y".into(), found.y), ("yc".into(), yc)]);
    d.marks.push(("H".into(), found.y + fb));
    d.outline = outline(&sec, (found.y + fb) * 1.1);
    o.drawing = Some(d);
    o.chart = Some(energy_chart(&sec, c.q, u, yc, &[("y", found.y)]));
    Ok(o)
}

fn energy(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    let sec = c.section()?;
    let mut o = Output::default();
    if let Some(d) = sec.max_depth() {
        if c.y >= d {
            return Err(format!("Depth y: a pipe of D = {} runs full at that depth", trim_num(d)));
        }
    }
    let p = sec.props(c.y, u);
    let e = energy_of(&p, c.q, u);
    o.num("Depth", "y", c.y, 4, "m");
    o.geometry(&p);
    o.flow(&p, c.q, u);
    let (yc, emin) = minimum_energy(&sec, c.q, u).map_err(hyd)?;
    let alt = alternate_depths(&sec, c.q, e, u).map_err(hyd)?;
    let other = if c.y > yc { alt.supercritical } else { alt.subcritical };
    match other {
        Some(a) => o.num("Alternate depth", "y_alt", a, 4, "m"),
        None => o.notes.push("No alternate depth: the pipe runs full first.".into()),
    }
    o.num("Critical depth", "yc", yc, 4, "m");
    o.num("Minimum specific energy", "Emin", emin, 4, "m");
    let mut marks = vec![("y".to_owned(), c.y), ("yc".to_owned(), yc)];
    let mut chart_marks = vec![("y", c.y)];
    if let Some(a) = other {
        marks.push(("alternate".into(), a));
        chart_marks.push(("alternate", a));
    }
    o.drawing = Some(drawing(&sec, Some(c.y), marks));
    let mut ch = energy_chart(&sec, c.q, u, yc, &chart_marks);
    if let Some(a) = other {
        ch.series.push(Series { name: "same E".into(), points: vec![[e, c.y.min(a)], [e, c.y.max(a)]], style: Style::Dashed });
    }
    o.chart = Some(ch);
    Ok(o)
}

fn jump(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    let sec = c.section()?;
    let mut o = Output::default();
    let fr = froude_of(&sec.props(c.y, u), c.q, u);
    let y1 = if fr > 1.0 {
        c.y
    } else {
        o.notes.push("The given depth is subcritical: it is taken as y2 and y1 is its conjugate.".into());
        conjugate_depth(&sec, c.q, c.y, u).map_err(hyd)?
    };
    let j = hydraulic_jump(&sec, c.q, y1, u).map_err(hyd)?;
    o.num("Upstream depth", "y1", j.y1, 4, "m");
    o.num("Conjugate depth", "y2", j.y2, 4, "m");
    o.num("Upstream Froude", "Fr1", j.fr1, 4, "");
    o.num("Downstream Froude", "Fr2", j.fr2, 4, "");
    o.num("Upstream velocity", "V1", j.v1, 4, "m/s");
    o.num("Downstream velocity", "V2", j.v2, 4, "m/s");
    o.num("Upstream energy", "E1", j.e1, 4, "m");
    o.num("Downstream energy", "E2", j.e2, 4, "m");
    o.num("Energy loss", "ΔE", j.energy_loss, 4, "m");
    o.num("Efficiency E2/E1", "E2/E1", j.efficiency, 4, "");
    o.num("Jump height", "hj", j.height, 4, "m");
    o.num("Length (USBR, 6.1·y2)", "Lj", j.length_usbr, 3, "m");
    if let Some(l) = j.length_silvester {
        o.num("Length (Silvester)", "Ls", l, 3, "m");
    }
    o.txt("Jump type", "kind", format!("{:?}", j.kind));
    let yc = critical_depths(&sec, c.q, u).map_err(hyd)?.primary;
    o.num("Critical depth", "yc", yc, 4, "m");
    o.drawing = Some(drawing(&sec, Some(j.y2), vec![("y1".into(), j.y1), ("y2".into(), j.y2), ("yc".into(), yc)]));
    let hi = depth_cap(&sec, j.y2 * 1.3).max(j.y2);
    let lo = j.y1 * 0.6;
    let m_max = specific_force(&sec, c.q, j.y1, u) * 1.6;
    let curve: Vec<[f64; 2]> = (0..=160).map(|k| lo + (hi - lo) * k as f64 / 160.0).map(|y| [specific_force(&sec, c.q, y, u), y]).filter(|p| p[0] <= m_max).collect();
    let m1 = specific_force(&sec, c.q, j.y1, u);
    o.num("Specific force", "M", m1, 4, "m³");
    o.chart = Some(Chart {
        title: format!("Specific force, Q = {} m³/s", trim_num(c.q)),
        x_label: "M (m³)".into(),
        y_label: "y (m)".into(),
        series: vec![
            Series { name: "M–y".into(), points: curve, style: Style::Line },
            Series { name: "same M".into(), points: vec![[m1, j.y1], [m1, j.y2]], style: Style::Dashed },
            Series { name: "y1".into(), points: vec![[m1, j.y1]], style: Style::Points },
            Series { name: "y2".into(), points: vec![[specific_force(&sec, c.q, j.y2, u), j.y2]], style: Style::Points },
        ],
    });
    Ok(o)
}

fn gvf(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    let sec = c.section()?;
    if c.method == GvfMethod::StandardStep && c.length / c.dx > 5000.0 {
        return Err("Step Δx: more than 5000 steps over the reach; take a longer step".into());
    }
    let mut reach = PrismaticReach::new(sec.clone(), c.q, c.s);
    reach.units = *u;
    let mut o = Output::default();
    let yn = reach.normal_depth().map_err(hyd)?;
    let yc = reach.critical_depth().map_err(hyd)?;
    let (slope, kind) = reach.classify(c.y_control).map_err(hyd)?;
    let (points, direction, reached): (Vec<ProfilePoint>, Direction, bool) = match c.method {
        GvfMethod::StandardStep => {
            let p = reach.profile(0.0, c.y_control, c.length, c.dx).map_err(hyd)?;
            (p.points, p.direction, p.reached_critical)
        }
        GvfMethod::DirectStep => {
            let mut pts = reach.direct_step(c.y_control, c.y_end, c.steps as usize, 0.0).map_err(hyd)?;
            let dir = if pts.last().is_some_and(|p| p.station < 0.0) { Direction::Upstream } else { Direction::Downstream };
            pts.sort_by(|a, b| a.station.total_cmp(&b.station));
            (pts, dir, false)
        }
    };
    match yn {
        Some(y) => o.num("Normal depth", "yn", y, 4, "m"),
        None => o.txt("Normal depth", "yn", "none (S0 ≤ 0)"),
    }
    o.num("Critical depth", "yc", yc, 4, "m");
    o.txt("Slope class", "slope", format!("{slope:?}"));
    o.txt("Profile type", "profile", format!("{kind:?}"));
    o.txt("Computed", "direction", match direction {
        Direction::Upstream => "upstream from the control",
        Direction::Downstream => "downstream from the control",
    });
    o.num("Control depth", "y", c.y_control, 4, "m");
    if let (Some(a), Some(b)) = (points.first(), points.last()) {
        o.num("Profile length", "L", b.station - a.station, 3, "m");
        let far = if direction == Direction::Upstream { a } else { b };
        o.num("Depth at the far end", "yend", far.depth, 4, "m");
    }
    o.num("Points", "count", points.len() as f64, 0, "");
    if reached {
        o.notes.push("The profile reached critical depth: the sections past it took yc (the flow would jump or fall there).".into());
    }
    o.table = Some(Table {
        columns: [("Station", "m", 3), ("Depth", "m", 4), ("Bed", "m", 4), ("WS", "m", 4), ("E", "m", 4), ("EGL", "m", 4), ("V", "m/s", 4), ("Fr", "", 4), ("Sf", "m/m", 6)]
            .iter()
            .map(|(a, b, d)| ((*a).to_owned(), (*b).to_owned(), *d))
            .collect(),
        rows: points.iter().map(|p| vec![p.station, p.depth, p.bed, p.ws, p.energy, p.egl, p.velocity, p.froude, p.friction_slope]).collect(),
    });
    let mut marks = vec![("yc".to_owned(), yc)];
    if let Some(y) = yn {
        marks.insert(0, ("yn".into(), y));
    }
    o.drawing = Some(drawing(&sec, Some(c.y_control), marks));
    let (x0, x1) = (points.first().map_or(0.0, |p| p.station), points.last().map_or(0.0, |p| p.station));
    let line = |off: f64| vec![[x0, reach.bed(x0) + off], [x1, reach.bed(x1) + off]];
    let mut series = vec![
        Series { name: "Bed".into(), points: line(0.0), style: Style::Line },
        Series { name: "Water surface".into(), points: points.iter().map(|p| [p.station, p.ws]).collect(), style: Style::Line },
        Series { name: "Critical depth".into(), points: line(yc), style: Style::Dashed },
        Series { name: "EGL".into(), points: points.iter().map(|p| [p.station, p.egl]).collect(), style: Style::Dashed },
    ];
    if let Some(y) = yn {
        series.insert(2, Series { name: "Normal depth".into(), points: line(y), style: Style::Dashed });
    }
    o.chart = Some(Chart { title: format!("{kind:?} profile, {slope:?} slope"), x_label: "Station (m)".into(), y_label: "Elevation (m)".into(), series });
    Ok(o)
}

fn properties(c: &Calc, u: &Units) -> Result<Output, String> {
    let sec = c.section()?;
    let mut o = Output::default();
    let p = sec.props(c.y, u);
    o.num("Depth", "y", c.y, 4, "m");
    o.geometry(&p);
    o.num("Centroid depth", "ȳ", p.centroid_depth, 4, "m");
    o.num("Conveyance", "K", p.conveyance, 4, "m³/s");
    o.num("Section factor A·R^(2/3)", "AR23", p.area * p.hydraulic_radius.powf(2.0 / 3.0), 4, "m^(8/3)");
    if p.hydraulic_depth.is_finite() {
        o.num("Section factor A·√D", "Z", p.area * p.hydraulic_depth.sqrt(), 4, "m^(5/2)");
    }
    o.num("Velocity coefficient", "α", p.alpha, 4, "");
    if p.extended {
        o.notes.push("The water is above an end of the section: that end is extended with a vertical wall.".into());
    }
    let mut marks = Vec::new();
    if c.q > 0.0 {
        o.flow(&p, c.q, u);
        o.num("Specific force", "M", specific_force(&sec, c.q, c.y, u), 4, "m³");
        o.num("Friction slope", "Sf", friction_slope(&p, c.q), 6, "m/m");
        let yc = yc_of(&sec, c.q, u, &mut o)?;
        o.num("Critical depth", "yc", yc, 4, "m");
        marks.push(("yc".to_owned(), yc));
        if c.s > 0.0 {
            match normal_depth(&sec, c.q, c.s, u) {
                Ok(nd) => {
                    o.num("Normal depth", "yn", nd.depth(), 4, "m");
                    marks.insert(0, ("yn".into(), nd.depth()));
                }
                Err(e) => o.notes.push(format!("Normal depth: {}", hyd(e))),
            }
        }
        o.chart = Some(energy_chart(&sec, c.q, u, yc, &[("y", c.y)]));
    }
    o.drawing = Some(drawing(&sec, Some(c.y), marks));
    Ok(o)
}

// ── H5 pages: transition, culvert, weir ─────────────────────────────────

fn transition_calc(c: &Calc, u: &Units) -> Result<Output, String> {
    need_q(c.q)?;
    if !matches!(c.shape, ShapeKind::Rectangular | ShapeKind::Trapezoidal) {
        return Err("a transition joins a rectangular or trapezoidal channel to a trapezoidal one".into());
    }
    let s1 = c.section()?;
    let s2 = Section::Prismatic(PrismaticSection::new(Shape::Trapezoidal { b: c.b2, zl: c.z2, zr: c.z2 }, c.n).map_err(|e| format!("downstream section: {e}"))?);
    let t = super::transition::transition(&s1, &s2, c.q, c.y, c.dz, c.transition, u).map_err(hyd)?;
    let mut o = Output::default();
    o.num("Upstream depth", "y1", t.y1, 4, "m");
    o.num("Downstream depth", "y2", t.y2, 4, "m");
    o.num("Upstream velocity", "V1", t.v1, 4, "m/s");
    o.num("Downstream velocity", "V2", t.v2, 4, "m/s");
    o.num("Upstream velocity head", "hv1", t.hv1, 4, "m");
    o.num("Downstream velocity head", "hv2", t.hv2, 4, "m");
    o.txt("Transition", "flow", if t.contraction { "contraction (inlet K)" } else { "expansion (outlet K)" });
    o.num("Loss coefficient", "K", t.k, 2, "");
    o.num("Transition loss K·|Δhv|", "hL", t.loss, 4, "m");
    o.num("Water surface drop", "dWS", t.ws_drop, 4, "m");
    o.num("Top width upstream", "T1", t.t1, 3, "m");
    o.num("Top width downstream", "T2", t.t2, 3, "m");
    o.num("Length, 12.5° rule", "Lh", t.hinds_length, 3, "m");
    let len = c.trans_length.unwrap_or(t.hinds_length);
    o.num("Length used", "L", len, 3, "m");
    o.num("Critical depth upstream", "yc1", t.yc1, 4, "m");
    let (ki, ko) = c.transition.k();
    o.notes.push(format!("{} transition (Hinds/USBR): Ki = {ki}, Ko = {ko}. Energy: Δz + y1 + hv1 = y2 + hv2 + K·|hv1 − hv2|.", c.transition.label()));
    if t.hinds_length <= 1e-9 && c.trans_length.is_none() {
        o.notes.push("The water surface widths match: the 12.5° rule gives no length.".into());
    }
    o.drawing = Some(drawing(&s1, Some(t.y1), vec![("y1".into(), t.y1), ("yc".into(), t.yc1)]));
    let x1 = len.max(1e-3);
    o.chart = Some(Chart {
        title: format!("{} transition, L = {:.2} m", c.transition.label(), len),
        x_label: "Distance (m)".into(),
        y_label: "Elevation above the downstream bed (m)".into(),
        series: vec![
            Series { name: "Bed".into(), points: vec![[0.0, c.dz], [x1, 0.0]], style: Style::Line },
            Series { name: "Water surface".into(), points: vec![[0.0, c.dz + t.y1], [x1, t.y2]], style: Style::Line },
            Series { name: "EGL".into(), points: vec![[0.0, c.dz + t.y1 + t.hv1], [x1, t.y2 + t.hv2]], style: Style::Dashed },
        ],
    });
    Ok(o)
}

fn zone_text(z: Zone) -> &'static str {
    match z {
        Zone::Unsubmerged => "unsubmerged",
        Zone::Transition => "transition",
        Zone::Submerged => "submerged",
    }
}

fn culvert_calc(c: &Calc) -> Result<Output, String> {
    need_q(c.q)?;
    let cv = c.culvert();
    let f = cv.flow(c.q, c.tw)?;
    let b = f.barrels;
    let d = cv.shape.rise();
    let mut o = Output::default();
    o.num("Headwater (energy)", "HW", f.hw, 3, "m");
    o.num("Headwater depth above the inlet invert", "y", f.hw - cv.inv_up, 3, "m");
    o.num("HW/D", "HW/D", (f.hw - cv.inv_up) / d, 3, "");
    o.txt("Control", "control", format!("{}{}", b.control.label(), if f.q_weir > 0.0 { " + road overtopping" } else { "" }));
    o.num("Inlet-control headwater", "HWi", b.inlet, 3, "m");
    o.num("Outlet-control headwater", "HWo", b.outlet, 3, "m");
    o.txt("Inlet zone", "zone", zone_text(b.zone));
    o.num("Ku·Q/(A·D^0.5) per barrel", "X", cv.discharge_factor(f.q_culvert / f64::from(cv.barrels)), 3, "");
    o.num("Through the barrels", "Qc", f.q_culvert, 4, "m³/s");
    o.num("Over the road", "Qr", f.q_weir, 4, "m³/s");
    o.num("Barrel velocity (full)", "V", b.velocity, 3, "m/s");
    o.num("Barrel slope", "S", cv.slope(), 5, "m/m");
    o.num("Entrance loss Ke", "Ke", cv.ke, 2, "");
    let k = cv.inlet.coef();
    o.notes.push(format!(
        "{} (HDS-5 form {}: K {}, M {}, c {}, Y {}, Ks {}). Outlet control: full barrel, ho = max(TW, (dc + D)/2), H = (1 + Ke + Kf)·V²/2g.",
        cv.inlet.label(),
        k.form,
        k.k,
        k.m,
        k.c,
        k.y,
        k.ks
    ));
    if cv.inlet.is_box() != matches!(cv.shape, PipeShape::Box { .. }) {
        o.notes.push("The inlet type is for the other barrel shape.".into());
    }
    if f.q_weir > 0.0 {
        o.notes.push("The road overtops: the flow is split so the barrels and the road weir give the same headwater.".into());
    }
    // Performance curve: HW against Q.
    let qmax = c.q * 1.5;
    let pts: Vec<f64> = (0..=60).map(|k| qmax * k as f64 / 60.0).collect();
    let curve = |g: &dyn Fn(f64) -> Option<f64>| pts.iter().filter_map(|&q| g(q).map(|h| [q, h])).collect::<Vec<_>>();
    let mut series = vec![
        Series { name: "Inlet control".into(), points: curve(&|q| Some(cv.inlet_hw(q).0)), style: Style::Dashed },
        Series { name: "Outlet control".into(), points: curve(&|q| Some(cv.outlet_hw(q, c.tw))), style: Style::Dashed },
        Series { name: "Headwater".into(), points: curve(&|q| cv.flow(q, c.tw).ok().map(|f| f.hw)), style: Style::Line },
        Series { name: "Q".into(), points: vec![[c.q, f.hw]], style: Style::Points },
    ];
    if let Some(r) = &cv.road {
        series.push(Series { name: "Road crest".into(), points: vec![[0.0, r.crest], [qmax, r.crest]], style: Style::Dashed });
    }
    o.chart = Some(Chart { title: "Culvert performance curve".into(), x_label: "Q (m³/s)".into(), y_label: "Headwater elevation (m)".into(), series });
    Ok(o)
}

fn weir_calc(c: &Calc) -> Result<Output, String> {
    let w = c.weir();
    w.check()?;
    let h2 = c.h2.unwrap_or(0.0);
    let (h, q) = match c.weir_mode {
        WeirMode::QForH => (c.head, w.q(c.head, h2)),
        WeirMode::HForQ => {
            need_q(c.q)?;
            (w.head_for(c.q, h2)?, c.q)
        }
    };
    let mut o = Output::default();
    o.num("Head", "H", h, 4, "m");
    o.num("Discharge", "Q", q, 4, "m³/s");
    o.num("Coefficient C", "C", w.coefficient(h), 4, "");
    o.num("Effective length", "Le", w.effective_length(h), 3, "m");
    o.num("Free-flow discharge", "Qfree", w.q_free(h), 4, "m³/s");
    let k = villemonte(h, h2);
    o.num("Submergence factor (Villemonte)", "ks", k, 4, "");
    if c.h2.is_some_and(|x| x >= h) {
        o.notes.push("The downstream head is at or above the upstream head: the weir is drowned and passes nothing.".into());
    }
    o.notes.push(match w.kind {
        WeirKind::Broad => format!("Q = C·L·H^1.5; broad-crested C {} by default.", super::weir::C_BROAD),
        WeirKind::SharpRehbock => "Q = (2/3)·Cd·√(2g)·L·H^1.5, Rehbock Cd = 0.611 + 0.08·H/P.".into(),
        WeirKind::SharpFrancis => format!("Francis: Q = {}·(L − 0.1·n·H)·H^1.5.", super::weir::C_FRANCIS),
    });
    if h2 > 0.0 {
        o.notes.push("Villemonte: Q = Qfree·(1 − (H2/H)^1.5)^0.385.".into());
    }
    let hmax = (h * 1.5).max(1e-3);
    let curve: Vec<[f64; 2]> = (1..=60).map(|k| hmax * k as f64 / 60.0).map(|x| [w.q(x, h2), x]).collect();
    o.chart = Some(Chart {
        title: format!("{} rating curve", w.kind.label()),
        x_label: "Q (m³/s)".into(),
        y_label: "H (m)".into(),
        series: vec![Series { name: "Q(H)".into(), points: curve, style: Style::Line }, Series { name: "H".into(), points: vec![[q, h]], style: Style::Points }],
    });
    Ok(o)
}
