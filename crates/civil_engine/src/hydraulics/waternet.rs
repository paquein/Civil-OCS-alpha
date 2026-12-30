// SPDX-License-Identifier: GPL-3.0-or-later
//! Water (pressure) networks (U2) on the U1 utility model: a
//! [`PipeNetwork`] of kind WATER whose structures are nodes carrying a
//! [`WaterNode`] (fitting, demand, source) and whose pipes follow the
//! ground at cover with a vertical profile.
//!
//! Not from Road. What is here:
//! - **Layout** ([`lay_water`]): each node's centre at the rim less the
//!   cover (to the outside crown of its largest pipe); each pipe sampled
//!   every `step` m against the ground (the finished surface where given,
//!   else the existing one; the plugin composes them) and fitted by
//!   [`fit_profile`]: it follows the ground less the cover, turning at each
//!   vertex by no more than its material's joint deflection, or by a
//!   standard bend (11.25°, 22.5°, 45°, 90°) ± that deflection where the
//!   ground turns faster. The pipe never rises above the cover line (cover
//!   is a minimum); where the ground rises faster than the joints follow,
//!   it runs deeper by up to `extra_cover` before a bend takes it up. The
//!   target is the lowest of each sample and its neighbours, so crests are
//!   rounded rather than met by a bend pair.
//! - **Bends** are derived from the geometry ([`vertical_bends`],
//!   [`horizontal_bend`]): a vertex (or a node between two pipes) turning
//!   by more than the joint deflection is a bend of the nearest standard
//!   angle; one more than the joint deflection off that angle is flagged.
//! - **Fittings** ([`Fitting`]) are nodes: tees, crosses, reducers, bends
//!   and caps follow from the pipes at a node (`auto`), valves, hydrants,
//!   air valves, drains, PRVs and pumps are placed by RD_WATERFIT /
//!   RD_WATERSOURCE. Air valves at high points and drains at low points
//!   are also found from the profile ([`high_low_points`]) without
//!   splitting the pipe.
//! - **Lowering** ([`lower_pipe`]): a pipe passes under (or over) a
//!   crossing between two distances along it, with a pair of bends at each
//!   end of that range (the ramps lie outside it).
//! - **Hydraulics** ([`run`]): a [`super::water::Model`] built from the
//!   network (valves, check valves, PRVs and pumps become links between
//!   the node and an extra node on their downstream pipe), solved by the
//!   gradient method, checked (pressure, velocity, fire flow) and returned
//!   as [`WaterResults`].

use serde::{Deserialize, Serialize};

use super::pipecalc::{NetResults, PipeResult, StructResult, Violation};
use super::pipenet::{profile_z, PipeNetwork, StructKind};
use super::water::{self, HeadLoss, Link, LinkKind, LinkState, Model, PumpCurve};

/// Standard bend angles (degrees).
pub const BENDS: [f64; 4] = [11.25, 22.5, 45.0, 90.0];

fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}
fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

/// The standard bend nearest `angle` (degrees, magnitude).
pub fn standard_bend(angle: f64) -> f64 {
    let a = angle.abs();
    BENDS.into_iter().min_by(|x, y| (x - a).abs().total_cmp(&(y - a).abs())).unwrap_or(90.0)
}

/// A bend's typical minor loss K (flanged regular bends; the values are
/// typical, set K= on the fitting for a supplier's).
pub fn bend_k(angle: f64) -> f64 {
    match standard_bend(angle) {
        a if a < 15.0 => 0.05,
        a if a < 30.0 => 0.10,
        a if a < 60.0 => 0.20,
        _ => 0.30,
    }
}

/// What a water node is.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Fitting {
    /// A plain node (a coupling, a manifold).
    #[default]
    Junction,
    Tee,
    Cross,
    Reducer,
    /// A horizontal bend at a node (degrees).
    Bend { angle: f64 },
    Cap,
    GateValve,
    ButterflyValve,
    /// One way: flow only into the node's downstream pipe.
    CheckValve,
    /// Pressure reducing valve: `setting` is the pressure (m) it holds
    /// on its downstream pipe.
    Prv { setting: f64 },
    /// A pump discharging into the node's downstream pipe.
    Pump { curve: PumpCurve },
    Hydrant,
    AirValve,
    Drain,
}

impl Fitting {
    pub fn label(&self) -> String {
        match self {
            Fitting::Junction => "junction".into(),
            Fitting::Tee => "tee".into(),
            Fitting::Cross => "cross".into(),
            Fitting::Reducer => "reducer".into(),
            Fitting::Bend { angle } => format!("{} bend", deg(*angle)),
            Fitting::Cap => "cap".into(),
            Fitting::GateValve => "gate valve".into(),
            Fitting::ButterflyValve => "butterfly valve".into(),
            Fitting::CheckValve => "check valve".into(),
            Fitting::Prv { setting } => format!("PRV {setting:.1} m"),
            Fitting::Pump { .. } => "pump".into(),
            Fitting::Hydrant => "hydrant".into(),
            Fitting::AirValve => "air valve".into(),
            Fitting::Drain => "drain".into(),
        }
    }

    /// The type's name without settings (quantities, reports).
    pub fn kind_label(&self) -> String {
        match self {
            Fitting::Bend { angle } => format!("{} bend (horizontal)", deg(*angle)),
            Fitting::Prv { .. } => "PRV".into(),
            f => f.label(),
        }
    }

    /// The short glyph text drawn at the node.
    pub fn code(&self) -> &'static str {
        match self {
            Fitting::Junction => "J",
            Fitting::Tee => "T",
            Fitting::Cross => "X",
            Fitting::Reducer => "R",
            Fitting::Bend { .. } => "B",
            Fitting::Cap => "C",
            Fitting::GateValve => "GV",
            Fitting::ButterflyValve => "BV",
            Fitting::CheckValve => "CV",
            Fitting::Prv { .. } => "PRV",
            Fitting::Pump { .. } => "P",
            Fitting::Hydrant => "H",
            Fitting::AirValve => "AV",
            Fitting::Drain => "BO",
        }
    }

    /// The typed word (`TYPE=`).
    pub fn word(&self) -> &'static str {
        match self {
            Fitting::Junction => "junction",
            Fitting::Tee => "tee",
            Fitting::Cross => "cross",
            Fitting::Reducer => "reducer",
            Fitting::Bend { .. } => "bend",
            Fitting::Cap => "cap",
            Fitting::GateValve => "gate",
            Fitting::ButterflyValve => "butterfly",
            Fitting::CheckValve => "check",
            Fitting::Prv { .. } => "prv",
            Fitting::Pump { .. } => "pump",
            Fitting::Hydrant => "hydrant",
            Fitting::AirValve => "air",
            Fitting::Drain => "drain",
        }
    }

    /// A fitting from its typed word (`angle` for a bend, `setting` for a
    /// PRV; a pump comes from RD_WATERSOURCE).
    pub fn parse(word: &str, angle: Option<f64>, setting: Option<f64>) -> Result<Self, String> {
        Ok(match word.trim().to_ascii_lowercase().replace([' ', '_', '-'], "").as_str() {
            "junction" | "node" | "coupling" => Fitting::Junction,
            "tee" | "t" => Fitting::Tee,
            "cross" | "x" => Fitting::Cross,
            "reducer" | "red" => Fitting::Reducer,
            "bend" | "elbow" => {
                let a = angle.ok_or("TYPE=bend needs ANGLE= (11.25, 22.5, 45 or 90)")?;
                if !(a.is_finite() && a > 0.0 && a <= 90.0) {
                    return Err(format!("ANGLE={a}: a bend turns by more than 0 and up to 90 degrees"));
                }
                Fitting::Bend { angle: a }
            }
            "cap" | "plug" | "end" => Fitting::Cap,
            "gate" | "gatevalve" | "valve" | "gv" => Fitting::GateValve,
            "butterfly" | "butterflyvalve" | "bv" => Fitting::ButterflyValve,
            "check" | "checkvalve" | "cv" | "nonreturn" => Fitting::CheckValve,
            "prv" | "pressurereducing" | "prvalve" => {
                let s = setting.ok_or("TYPE=prv needs SETTING=<pressure, m> (the pressure it holds downstream)")?;
                if !(s.is_finite() && s > 0.0) {
                    return Err(format!("SETTING={s}: a pressure above 0 m"));
                }
                Fitting::Prv { setting: s }
            }
            "hydrant" | "fh" | "h" => Fitting::Hydrant,
            "air" | "airvalve" | "av" | "arv" => Fitting::AirValve,
            "drain" | "blowoff" | "washout" | "bo" => Fitting::Drain,
            "pump" => return Err("a pump is placed with RD_WATERSOURCE <network> AT=<node> PUMP CURVE=<l/s>:<m>[,…]".into()),
            w => return Err(format!("TYPE={w}: tee, cross, reducer, bend, cap, gate, butterfly, check, prv, hydrant, air, drain, junction or auto")),
        })
    }

    /// Valves, PRVs and pumps sit on a link of the model.
    pub fn is_link(&self) -> bool {
        matches!(self, Fitting::GateValve | Fitting::ButterflyValve | Fitting::CheckValve | Fitting::Prv { .. } | Fitting::Pump { .. })
    }

    /// A valve that can be shut.
    pub fn is_valve(&self) -> bool {
        matches!(self, Fitting::GateValve | Fitting::ButterflyValve | Fitting::CheckValve | Fitting::Prv { .. })
    }

    /// The typical minor loss K (open). Tees and crosses: 0 (branch losses
    /// depend on the split and are not modelled).
    pub fn default_k(&self) -> f64 {
        match self {
            Fitting::Bend { angle } => bend_k(*angle),
            Fitting::Reducer => 0.1,
            Fitting::GateValve => 0.2,
            Fitting::ButterflyValve => 0.3,
            Fitting::CheckValve => 2.0,
            Fitting::Prv { .. } => 2.0,
            _ => 0.0,
        }
    }

    /// The structure kind it is drawn and listed as.
    pub fn struct_kind(&self) -> StructKind {
        match self {
            Fitting::Hydrant => StructKind::Hydrant,
            f if f.is_valve() => StructKind::Valve,
            _ => StructKind::Fitting,
        }
    }
}

fn deg(a: f64) -> String {
    let s = format!("{a:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}°")
}

/// A fixed-head node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Source {
    /// Total head (m).
    Reservoir { head: f64 },
    /// Bottom elevation and water level above it (m); steady state holds
    /// the level. `min`/`max` levels and the diameter are for reports.
    Tank {
        base: f64,
        level: f64,
        #[serde(default)]
        min: f64,
        #[serde(default)]
        max: f64,
        #[serde(default)]
        diameter: f64,
    },
}

impl Source {
    pub fn head(&self) -> f64 {
        match self {
            Source::Reservoir { head } => *head,
            Source::Tank { base, level, .. } => base + level,
        }
    }
    pub fn label(&self) -> String {
        match self {
            Source::Reservoir { head } => format!("reservoir, head {head:.2}"),
            Source::Tank { base, level, .. } => format!("tank, base {base:.2} level {level:.2} (head {:.2})", base + level),
        }
    }
}

/// A water node's data (on [`super::pipenet::Structure::water`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaterNode {
    #[serde(default)]
    pub fitting: Fitting,
    /// The fitting follows the pipes (tee, cross, bend, reducer, cap);
    /// false once placed by RD_WATERFIT.
    #[serde(default = "yes")]
    pub auto: bool,
    /// A valve's status.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub open: bool,
    /// A valve's, PRV's or pump's downstream (discharge) pipe; empty: the
    /// pipe leaving the node (its first), else its last pipe.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pipe: String,
    /// Base demand (m³/s).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub demand: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pattern: String,
    /// A hydrant's fire flow (m³/s), the FIRE scenario's default.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fire_flow: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// The elevation pressure is taken at; `None`: the pipe centre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<f64>,
    /// Minor loss K; `None`: the fitting's typical one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k: Option<f64>,
}

impl Default for WaterNode {
    fn default() -> Self {
        WaterNode { fitting: Fitting::Junction, auto: true, open: true, pipe: String::new(), demand: 0.0, pattern: String::new(), fire_flow: 0.0, source: None, elevation: None, k: None }
    }
}

impl WaterNode {
    pub fn k(&self) -> f64 {
        self.k.unwrap_or_else(|| self.fitting.default_k())
    }
}

/// A demand pattern: multipliers by hour (steady state takes one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pattern {
    pub name: String,
    pub factors: Vec<f64>,
}

/// A water network's setup (on [`PipeNetwork::water`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WaterSetup {
    pub method: HeadLoss,
    /// The finished surface pipes follow first (else the network's
    /// surface).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub finished: String,
    /// Sample spacing along each pipe (m).
    pub step: f64,
    /// How much deeper than the cover a pipe may run before a bend takes
    /// it up (m).
    pub extra_cover: f64,
    /// Demand factors of the scenarios (typical values).
    pub max_day: f64,
    pub peak_hour: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub patterns: Vec<Pattern>,
    /// Checks (m of pressure, m/s).
    pub min_pressure: f64,
    pub max_pressure: f64,
    pub min_velocity: f64,
    pub max_velocity: f64,
    pub fire_residual: f64,
}

impl Default for WaterSetup {
    fn default() -> Self {
        WaterSetup {
            method: HeadLoss::HazenWilliams,
            finished: String::new(),
            step: 5.0,
            extra_cover: 0.3,
            max_day: 1.5,
            peak_hour: 2.5,
            patterns: Vec::new(),
            min_pressure: 14.0,
            max_pressure: 70.0,
            min_velocity: 0.3,
            max_velocity: 3.0,
            fire_residual: 14.0,
        }
    }
}

impl WaterSetup {
    pub fn check(&self) -> Result<(), String> {
        let pos = [self.step, self.max_day, self.peak_hour, self.max_velocity];
        if !pos.iter().all(|v| v.is_finite() && *v > 0.0) || ![self.extra_cover, self.min_pressure, self.max_pressure, self.min_velocity, self.fire_residual].iter().all(|v| v.is_finite() && *v >= 0.0) {
            return Err("water setup: the step, factors and limits must be numbers (step, factors and the velocity limit above 0)".into());
        }
        if self.min_pressure > self.max_pressure || self.min_velocity > self.max_velocity {
            return Err("water setup: a minimum is above its maximum (pressure or velocity)".into());
        }
        for p in &self.patterns {
            if p.name.trim().is_empty() || p.factors.is_empty() || p.factors.iter().any(|f| !(f.is_finite() && *f >= 0.0)) {
                return Err(format!("pattern '{}': give it a name and multipliers of 0 or more", p.name));
            }
        }
        Ok(())
    }
    pub fn pattern(&self, name: &str) -> Option<&Pattern> {
        self.patterns.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }
}

/// The network's water setup (the defaults when it has none).
pub fn setup(net: &PipeNetwork) -> WaterSetup {
    net.water.clone().unwrap_or_default()
}

/// The water parts of [`PipeNetwork::check`].
pub fn check_water(net: &PipeNetwork) -> Result<(), String> {
    let w = setup(net);
    w.check()?;
    for (k, s) in net.structures.iter().enumerate() {
        let Some(n) = &s.water else { continue };
        let bad = |what: &str| Err(format!("Node {}: {what}", s.id));
        if !(n.demand.is_finite() && n.fire_flow.is_finite() && n.fire_flow >= 0.0) || n.elevation.is_some_and(|e| !e.is_finite()) || n.k.is_some_and(|k| !(k.is_finite() && k >= 0.0)) {
            return bad("its demand, fire flow, elevation or K is not a number (or is negative)");
        }
        match &n.source {
            Some(Source::Reservoir { head }) if !head.is_finite() => return bad("the reservoir head is not a number"),
            Some(Source::Tank { base, level, min, max, diameter }) => {
                if ![base, level, min, max, diameter].iter().all(|v| v.is_finite()) || *level < 0.0 {
                    return bad("the tank's base, level, limits or diameter is not a number (or the level is negative)");
                }
                if max > min && (level < min || level > max) {
                    return bad("the tank level is outside its minimum and maximum");
                }
            }
            _ => {}
        }
        match &n.fitting {
            Fitting::Prv { setting } if !(setting.is_finite() && *setting > 0.0) => return bad("the PRV setting must be above 0 m"),
            Fitting::Pump { curve } => curve.coeffs().map(|_| ()).map_err(|e| format!("Node {}: {e}", s.id))?,
            Fitting::Bend { angle } if !(angle.is_finite() && *angle > 0.0 && *angle <= 90.0) => return bad("a bend angle is over 0 and up to 90 degrees"),
            _ => {}
        }
        if !n.pipe.is_empty() && !pipes_at(net, k).iter().any(|&i| net.pipes[i].id.eq_ignore_ascii_case(&n.pipe)) {
            return bad(&format!("its downstream pipe {} does not end at it", n.pipe));
        }
        if !n.pattern.is_empty() && w.pattern(&n.pattern).is_none() {
            return bad(&format!("no demand pattern '{}' (RD_WATERDEMAND <network> PATTERN={} FACTORS=…)", n.pattern, n.pattern));
        }
    }
    Ok(())
}

/// The pipes ending at node `k`.
pub fn pipes_at(net: &PipeNetwork, k: usize) -> Vec<usize> {
    let id = &net.structures[k].id;
    (0..net.pipes.len()).filter(|&i| net.pipes[i].from.eq_ignore_ascii_case(id) || net.pipes[i].to.eq_ignore_ascii_case(id)).collect()
}

/// Whether pipe `i` starts at node `k` (else it ends there).
fn starts_at(net: &PipeNetwork, i: usize, k: usize) -> bool {
    net.pipes[i].from.eq_ignore_ascii_case(&net.structures[k].id)
}

/// The joint deflection limit of pipe `i`'s material (degrees).
pub fn joint_limit(net: &PipeNetwork, i: usize) -> f64 {
    net.parts.material(&net.pipes[i].material).and_then(|m| m.max_deflection).filter(|d| d.is_finite() && *d >= 0.0).unwrap_or(1.0)
}

/// Pipe `i`'s centre-line profile `[s, z]` (invert + inside radius).
pub fn centre_profile(net: &PipeNetwork, i: usize) -> Vec<[f64; 2]> {
    let r = net.pipes[i].shape.rise() / 2.0;
    net.profile_points(i).into_iter().map(|v| [v[0], v[1] + r]).collect()
}

/// Pipe `i`'s centre elevation where it meets node `k`.
fn end_centre(net: &PipeNetwork, i: usize, k: usize) -> f64 {
    let p = &net.pipes[i];
    (if starts_at(net, i, k) { p.inv_start } else { p.inv_end }) + p.shape.rise() / 2.0
}

/// Node `k`'s centre elevation: the mean of its pipes' centres there (no
/// pipes: rim less the cover).
pub fn node_centre(net: &PipeNetwork, k: usize) -> f64 {
    let ps = pipes_at(net, k);
    if ps.is_empty() {
        return net.structures[k].rim - net.rules.min_cover;
    }
    ps.iter().map(|&i| end_centre(net, i, k)).sum::<f64>() / ps.len() as f64
}

/// The elevation node `k`'s pressure is taken at.
pub fn node_elevation(net: &PipeNetwork, k: usize) -> f64 {
    net.structures[k].water.as_ref().and_then(|w| w.elevation).unwrap_or_else(|| node_centre(net, k))
}

// ── Layout ──────────────────────────────────────────────────────────────

/// Fit a centre line to `ideal` (`[s, z]` from 0 to the length: the ground
/// less the cover and half the outside diameter) starting at `z0` and
/// landing at `z1`, turning at each vertex by at most `limit` degrees or a
/// standard bend ± `limit`, never above the ideal line (see the module
/// notes); `extra` m deeper is allowed before a bend up. Collinear
/// vertices are dropped.
pub fn fit_profile(ideal: &[[f64; 2]], z0: f64, z1: f64, limit: f64, extra: f64) -> Vec<[f64; 2]> {
    let n = ideal.len();
    if n < 2 {
        return ideal.to_vec();
    }
    let lim = limit.max(0.0).to_radians();
    let max_angle = 89.9_f64.to_radians();
    // Crests rounded: each target no higher than its neighbours' mean.
    let target: Vec<f64> = (0..n)
        .map(|j| {
            if j == 0 || j + 1 == n {
                ideal[j][1]
            } else {
                ideal[j][1].min((ideal[j - 1][1] + ideal[j + 1][1]) / 2.0)
            }
        })
        .collect();
    let mut out = vec![[ideal[0][0], z0]];
    let mut theta_in: Option<f64> = None;
    for j in 1..n {
        let [mut s_prev, mut z_prev] = out[out.len() - 1];
        let ds = (ideal[j][0] - s_prev).max(1e-9);
        let t = if j + 1 == n { z1 } else { target[j] };
        let want = ((t - z_prev) / ds).atan();
        let th = match theta_in {
            Some(ti) if j + 1 < n && want > ti + lim => {
                // Rising faster than the joints: deeper by up to `extra`,
                // then the bend that comes nearest from below.
                let joint = ti + lim;
                if t - (z_prev + joint.tan() * ds) <= extra + 1e-9 {
                    joint
                } else {
                    let mut best = joint;
                    for b in BENDS {
                        let c = ti + b.to_radians();
                        if c - lim <= want + 1e-12 {
                            best = best.max((c + lim).min(want));
                        }
                    }
                    best
                }
            }
            Some(ti) if j + 1 < n && want < ti - lim => {
                // Falling faster than the joints: the first bend whose range
                // reaches the line. In the gap between two ranges the
                // shallower one's steepest turn is taken earlier, moving the
                // vertex back along the incoming pipe so the line lands on
                // the target; with no room for that, the deeper range.
                let mut ranges = vec![(ti - lim, ti + lim)];
                ranges.extend(BENDS.iter().map(|b| (ti - b.to_radians() - lim, ti - b.to_radians() + lim)));
                let k = ranges.iter().position(|r| r.0 <= want + 1e-12).unwrap_or(ranges.len() - 1);
                if want <= ranges[k].1 + 1e-12 {
                    want
                } else {
                    let tc = ranges[k - 1].0;
                    let den = tc.tan() - ti.tan();
                    let x = if den.abs() > 1e-12 { (t - z_prev - ds * tc.tan()) / den } else { f64::INFINITY };
                    let room = if out.len() >= 2 { s_prev - out[out.len() - 2][0] } else { 0.0 };
                    if x > 0.0 && x < room - 1e-6 {
                        s_prev -= x;
                        z_prev -= x * ti.tan();
                        let last = out.len() - 1;
                        out[last] = [s_prev, z_prev];
                        tc
                    } else {
                        ranges[k].1
                    }
                }
            }
            _ => want,
        };
        let th = th.clamp(-max_angle, max_angle);
        let ds = (ideal[j][0] - s_prev).max(1e-9);
        let z = if j + 1 == n { z1 } else { (z_prev + th.tan() * ds).min(t) };
        out.push([ideal[j][0], z]);
        theta_in = Some(((z - z_prev) / ds).atan());
    }
    simplify(out)
}

/// Drop vertices where the line does not turn.
fn simplify(pts: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    if pts.len() < 3 {
        return pts;
    }
    let mut out = vec![pts[0]];
    for j in 1..pts.len() - 1 {
        let a = out[out.len() - 1];
        let (b, c) = (pts[j], pts[j + 1]);
        let t1 = (b[1] - a[1]).atan2(b[0] - a[0]);
        let t2 = (c[1] - b[1]).atan2(c[0] - b[0]);
        if (t2 - t1).abs() > 1e-7 {
            out.push(b);
        }
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// Lay every water pipe not locked: node centres at rim − cover − half
/// the largest outside diameter there (a locked pipe's end where one
/// meets the node), each pipe's profile fitted to the ground (`ground`,
/// else the rims between its ends) at `step` m; then the auto fittings.
/// The count of pipes laid.
pub fn lay_water(net: &mut PipeNetwork, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<usize, String> {
    let setup = setup(net);
    let cover = net.rules.min_cover;
    let centres: Vec<f64> = (0..net.structures.len())
        .map(|k| {
            let ps = pipes_at(net, k);
            if let Some(&i) = ps.iter().find(|&&i| net.pipes[i].locked) {
                return end_centre(net, i, k);
            }
            let od = ps.iter().map(|&i| net.pipes[i].outside_rise()).fold(0.0, f64::max);
            net.structures[k].rim - cover - od / 2.0
        })
        .collect();
    let mut laid = 0;
    for i in 0..net.pipes.len() {
        if net.pipes[i].locked {
            continue;
        }
        let Some((a, b)) = net.ends(i) else { continue };
        let Some((p0, p1)) = net.pipe_points(i) else { continue };
        let len = net.length(i);
        let p = &net.pipes[i];
        let (rise, od) = (p.shape.rise(), p.outside_rise());
        let (ra, rb) = (net.structures[a].rim, net.structures[b].rim);
        let steps = ((len / setup.step).ceil() as usize).clamp(1, 2000);
        let ideal: Vec<[f64; 2]> = (0..=steps)
            .map(|k| {
                let u = k as f64 / steps as f64;
                let (x, y) = (p0[0] + (p1[0] - p0[0]) * u, p0[1] + (p1[1] - p0[1]) * u);
                let g = if k == 0 {
                    ra
                } else if k == steps {
                    rb
                } else {
                    ground(x, y).filter(|g| g.is_finite()).unwrap_or(ra + (rb - ra) * u)
                };
                [u * len, g - cover - od / 2.0]
            })
            .collect();
        let line = fit_profile(&ideal, centres[a], centres[b], joint_limit(net, i), setup.extra_cover);
        let prof: Vec<[f64; 2]> = line.iter().map(|v| [v[0], v[1] - rise / 2.0]).collect();
        let pm = &mut net.pipes[i];
        pm.inv_start = prof[0][1];
        pm.inv_end = prof[prof.len() - 1][1];
        pm.profile = if prof.len() > 2 { prof } else { Vec::new() };
        laid += 1;
    }
    auto_fittings(net);
    Ok(laid)
}

/// The deflection (degrees) between the two pipes at node `k`, when it
/// has exactly two: 0 straight on.
pub fn node_deflection(net: &PipeNetwork, k: usize) -> Option<f64> {
    let ps = pipes_at(net, k);
    let [i, j] = ps.as_slice() else { return None };
    let s = &net.structures[k];
    let far = |i: usize| {
        let o = if starts_at(net, i, k) { &net.pipes[i].to } else { &net.pipes[i].from };
        net.struct_index(o).map(|x| (net.structures[x].x - s.x, net.structures[x].y - s.y))
    };
    let (u, v) = (far(*i)?, far(*j)?);
    let (lu, lv) = (u.0.hypot(u.1), v.0.hypot(v.1));
    if lu < 1e-9 || lv < 1e-9 {
        return None;
    }
    let cos = ((u.0 * v.0 + u.1 * v.1) / (lu * lv)).clamp(-1.0, 1.0);
    Some(180.0 - cos.acos().to_degrees())
}

/// The auto fitting node `k` takes from its pipes (`None`: a source or a
/// node placed by hand keeps its own).
pub fn auto_fitting(net: &PipeNetwork, k: usize) -> Fitting {
    let ps = pipes_at(net, k);
    match ps.len() {
        1 => Fitting::Cap,
        2 => {
            let lim = ps.iter().map(|&i| joint_limit(net, i)).fold(f64::INFINITY, f64::min);
            match node_deflection(net, k) {
                Some(d) if d > lim + 1e-6 => Fitting::Bend { angle: standard_bend(d) },
                _ if (net.pipes[ps[0]].nominal_size() - net.pipes[ps[1]].nominal_size()).abs() > 1e-6 => Fitting::Reducer,
                _ => Fitting::Junction,
            }
        }
        3 => Fitting::Tee,
        4 => Fitting::Cross,
        _ => Fitting::Junction,
    }
}

/// Give every auto node its fitting from its pipes (a source with one
/// pipe is a plain node, not a cap).
pub fn auto_fittings(net: &mut PipeNetwork) {
    for k in 0..net.structures.len() {
        let auto = net.structures[k].water.as_ref().is_none_or(|w| w.auto);
        if !auto {
            continue;
        }
        let mut f = auto_fitting(net, k);
        let s = &mut net.structures[k];
        let w = s.water.get_or_insert_with(WaterNode::default);
        if w.source.is_some() && f == Fitting::Cap {
            f = Fitting::Junction;
        }
        if matches!(s.kind, StructKind::Fitting | StructKind::Valve | StructKind::Hydrant) {
            s.kind = f.struct_kind();
        }
        w.fitting = f;
    }
}

/// A bend: on a pipe's profile (vertical) or at a node (horizontal).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bend {
    /// The pipe (vertical bends) or the node (horizontal).
    pub at: String,
    pub vertical: bool,
    /// Distance along the pipe (vertical bends).
    pub s: f64,
    pub x: f64,
    pub y: f64,
    /// Centre elevation.
    pub z: f64,
    /// The turn (degrees; vertical: + up).
    pub angle: f64,
    /// The standard bend used.
    pub standard: f64,
    /// |angle| − standard, beyond what the joints take when flagged.
    pub off: f64,
    pub flagged: bool,
    pub size: f64,
}

/// Plan point at distance `s` along pipe `i`.
pub fn point_along(net: &PipeNetwork, i: usize, s: f64) -> Option<[f64; 2]> {
    let (a, b) = net.pipe_points(i)?;
    let len = net.length(i).max(1e-12);
    let u = (s / len).clamp(0.0, 1.0);
    Some([a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u])
}

/// The vertical bends of pipe `i` (its profile's vertices turning more
/// than the joint deflection).
pub fn vertical_bends(net: &PipeNetwork, i: usize) -> Vec<Bend> {
    let pts = centre_profile(net, i);
    let lim = joint_limit(net, i);
    let mut out = Vec::new();
    for j in 1..pts.len().saturating_sub(1) {
        let (a, b, c) = (pts[j - 1], pts[j], pts[j + 1]);
        let t1 = (b[1] - a[1]).atan2(b[0] - a[0]).to_degrees();
        let t2 = (c[1] - b[1]).atan2(c[0] - b[0]).to_degrees();
        let d = t2 - t1;
        if d.abs() <= lim + 1e-6 {
            continue;
        }
        let standard = standard_bend(d);
        let off = d.abs() - standard;
        let [x, y] = point_along(net, i, b[0]).unwrap_or([0.0, 0.0]);
        out.push(Bend { at: net.pipes[i].id.clone(), vertical: true, s: b[0], x, y, z: b[1], angle: d, standard, off, flagged: off.abs() > lim + 1e-6, size: net.pipes[i].nominal_size() });
    }
    out
}

/// The horizontal bend at node `k` (two pipes turning more than the joint
/// deflection).
pub fn horizontal_bend(net: &PipeNetwork, k: usize) -> Option<Bend> {
    let d = node_deflection(net, k)?;
    let ps = pipes_at(net, k);
    let lim = ps.iter().map(|&i| joint_limit(net, i)).fold(f64::INFINITY, f64::min);
    if d <= lim + 1e-6 {
        return None;
    }
    let standard = standard_bend(d);
    let off = d - standard;
    let s = &net.structures[k];
    let size = ps.iter().map(|&i| net.pipes[i].nominal_size()).fold(0.0, f64::max);
    Some(Bend { at: s.id.clone(), vertical: false, s: 0.0, x: s.x, y: s.y, z: node_centre(net, k), angle: d, standard, off, flagged: off.abs() > lim + 1e-6, size })
}

/// Every bend of the network.
pub fn all_bends(net: &PipeNetwork) -> Vec<Bend> {
    let mut out: Vec<Bend> = (0..net.pipes.len()).flat_map(|i| vertical_bends(net, i)).collect();
    out.extend((0..net.structures.len()).filter_map(|k| horizontal_bend(net, k)));
    out
}

/// An air valve at a high point or a drain at a low point, found from the
/// profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Appurtenance {
    /// `Fitting::AirValve` or `Fitting::Drain`.
    pub fitting: Fitting,
    /// The pipe it is on (a vertex inside it) or the node.
    pub pipe: String,
    pub node: String,
    pub s: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub size: f64,
}

/// High points (air valves) and low points (drains) of the network's
/// centre lines: interior profile vertices above (below) both
/// neighbours, and nodes above (below) the next vertex of every pipe
/// meeting there. A node whose fitting is already that is left out.
pub fn high_low_points(net: &PipeNetwork) -> Vec<Appurtenance> {
    const TOL: f64 = 1e-3;
    let mut out = Vec::new();
    for i in 0..net.pipes.len() {
        let pts = centre_profile(net, i);
        let n = pts.len();
        for j in 1..n.saturating_sub(1) {
            let b = pts[j][1];
            // The first vertex of a level run only; its neighbours the
            // first vertices off that level on each side (none: the node
            // decides).
            if (pts[j - 1][1] - b).abs() <= TOL {
                continue;
            }
            let a = pts[j - 1][1];
            let Some(c) = pts[j + 1..].iter().map(|v| v[1]).find(|z| (z - b).abs() > TOL) else { continue };
            let fit = if b > a && b > c {
                Fitting::AirValve
            } else if b < a && b < c {
                Fitting::Drain
            } else {
                continue;
            };
            let [x, y] = point_along(net, i, pts[j][0]).unwrap_or([0.0, 0.0]);
            out.push(Appurtenance { fitting: fit, pipe: net.pipes[i].id.clone(), node: String::new(), s: pts[j][0], x, y, z: b, size: net.pipes[i].nominal_size() });
        }
    }
    for k in 0..net.structures.len() {
        let ps = pipes_at(net, k);
        if ps.is_empty() || net.structures[k].water.as_ref().is_some_and(|w| w.source.is_some()) {
            continue;
        }
        let zc = node_centre(net, k);
        let next: Vec<f64> = ps
            .iter()
            .map(|&i| {
                let pts = centre_profile(net, i);
                if starts_at(net, i, k) { pts[1][1] } else { pts[pts.len() - 2][1] }
            })
            .collect();
        let fit = if next.iter().all(|z| zc > z + TOL) {
            Fitting::AirValve
        } else if next.iter().all(|z| zc < z - TOL) {
            Fitting::Drain
        } else {
            continue;
        };
        let s = &net.structures[k];
        if s.water.as_ref().is_some_and(|w| w.fitting == fit) {
            continue;
        }
        let size = ps.iter().map(|&i| net.pipes[i].nominal_size()).fold(0.0, f64::max);
        out.push(Appurtenance { fitting: fit, pipe: String::new(), node: s.id.clone(), s: 0.0, x: s.x, y: s.y, z: zc, size });
    }
    out
}

/// How [`lower_pipe`] moves the pipe over its range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lower {
    /// By this much (negative: lower).
    By(f64),
    /// To this invert, level.
    To(f64),
}

/// Grade angle (radians) of the segment of `pts` just before (`after`
/// false) or after distance `s`.
fn grade_at(pts: &[[f64; 2]], s: f64, after: bool) -> f64 {
    let n = pts.len();
    let mut k = 0;
    for j in 0..n - 1 {
        let inside = if after { s >= pts[j][0] - 1e-12 && s < pts[j + 1][0] } else { s > pts[j][0] && s <= pts[j + 1][0] + 1e-12 };
        if inside {
            k = j;
            break;
        }
        k = j;
    }
    let (a, b) = (pts[k], pts[k + 1]);
    (b[1] - a[1]).atan2((b[0] - a[0]).max(1e-12))
}

/// Pass pipe `i` under (or over) something between distances `from` and
/// `to` along it: the profile there moved by `change`, joined to the
/// original line by two `bend`° bends at each end, the ramps outside the
/// range (so the whole range is clear). The pipe is then locked (layout
/// keeps it). Refused when a ramp would run past the pipe's ends. Notes:
/// the bends made, and any place the cover falls under the minimum
/// (`ground`, as for layout).
pub fn lower_pipe(net: &mut PipeNetwork, i: usize, from: f64, to: f64, change: Lower, bend: f64, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<Vec<String>, String> {
    let id = net.pipes[i].id.clone();
    let len = net.length(i);
    if !(from.is_finite() && to.is_finite() && bend.is_finite()) {
        return Err("FROM=, TO= and BENDS= need numbers".into());
    }
    if !(bend > 0.0 && bend <= 90.0) {
        return Err(format!("BENDS={bend}: a bend of more than 0 and up to 90 degrees (11.25, 22.5, 45 or 90)"));
    }
    if !(from > 0.0 && to < len && from < to) {
        return Err(format!("Pipe {id} is {len:.2} m long: FROM= and TO= are distances along it from its start ({}), FROM under TO, both inside it", net.pipes[i].from));
    }
    let pts = net.profile_points(i);
    let z = |s: f64| profile_z(&pts, s);
    let low = |s: f64| match change {
        Lower::By(dz) => z(s) + dz,
        Lower::To(e) => e,
    };
    let (d_from, d_to) = (low(from) - z(from), low(to) - z(to));
    if d_from.abs() < 1e-6 && d_to.abs() < 1e-6 {
        return Err("The pipe is there already: give DZ= other than 0 or another ELEV=".into());
    }
    if d_from.signum() != d_to.signum() || d_from.abs() < 1e-6 || d_to.abs() < 1e-6 {
        return Err("ELEV= must be below (or above) the pipe at both FROM and TO".into());
    }
    let sgn = d_from.signum();
    let b = bend.to_radians();
    let vertical = bend >= 89.99;
    // Before FROM: the ramp turns by `bend` from the grade at its start.
    let f_before = |s: f64| ((low(from) - z(s)) / (from - s)).atan() - (grade_at(&pts, s, false) + sgn * b);
    let root = |f: &dyn Fn(f64) -> f64, mut lo: f64, mut hi: f64| -> Option<f64> {
        let (flo, fhi) = (f(lo), f(hi));
        if flo.signum() == fhi.signum() {
            return None;
        }
        for _ in 0..100 {
            let mid = (lo + hi) / 2.0;
            if f(mid).signum() == flo.signum() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Some((lo + hi) / 2.0)
    };
    let eps = 1e-3;
    let s_a = if vertical { Some(from - eps) } else { root(&f_before, 1e-9, from - eps) };
    let s_a = s_a.filter(|s| *s > 0.0).ok_or_else(|| format!("No room for a {bend}° bend before FROM={from:.2}: the ramp would start before the pipe's start; use a larger bend (BENDS=90) or a smaller change"))?;
    // After TO: the ramp back.
    let f_after = |s: f64| ((z(s) - low(to)) / (s - to)).atan() - (grade_at(&pts, s, true) - sgn * b);
    let s_b = if vertical { Some(to + eps) } else { root(&f_after, to + eps, len - 1e-9) };
    let s_b = s_b.filter(|s| *s < len).ok_or_else(|| format!("No room for a {bend}° bend after TO={to:.2}: the ramp would run past the pipe's end; use a larger bend (BENDS=90) or a smaller change"))?;
    let mut prof: Vec<[f64; 2]> = pts.iter().copied().filter(|v| v[0] < s_a - 1e-9).collect();
    prof.push([s_a, z(s_a)]);
    prof.push([from, low(from)]);
    if let Lower::By(dz) = change {
        prof.extend(pts.iter().filter(|v| v[0] > from + 1e-9 && v[0] < to - 1e-9).map(|v| [v[0], v[1] + dz]));
    }
    prof.push([to, low(to)]);
    prof.push([s_b, z(s_b)]);
    prof.extend(pts.iter().copied().filter(|v| v[0] > s_b + 1e-9));
    let p = &mut net.pipes[i];
    p.profile = prof;
    p.locked = true;
    let mut notes: Vec<String> = vertical_bends(net, i)
        .into_iter()
        .filter(|bd| bd.s >= s_a - 1e-6 && bd.s <= s_b + 1e-6)
        .map(|bd| format!("{} {} bend at {:.2} m ({:+.2}°){}", if bd.angle > 0.0 { "up" } else { "down" }, deg(bd.standard), bd.s, bd.angle, if bd.flagged { ": more than the joints take off the standard angle" } else { "" }))
        .collect();
    notes.extend(cover_shortfalls(net, i, ground));
    Ok(notes)
}

/// Where pipe `i`'s cover (to its outside crown) falls under the minimum,
/// sampled at the setup's step and at its vertices.
pub fn cover_shortfalls(net: &PipeNetwork, i: usize, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Vec<String> {
    let pts = net.profile_points(i);
    let p = &net.pipes[i];
    let top = p.shape.rise() + p.wall_t();
    let len = net.length(i);
    let step = setup(net).step;
    let mut ss: Vec<f64> = pts.iter().map(|v| v[0]).collect();
    let n = ((len / step).ceil() as usize).clamp(1, 2000);
    ss.extend((0..=n).map(|k| len * k as f64 / n as f64));
    ss.sort_by(f64::total_cmp);
    let mut worst: Option<(f64, f64)> = None;
    for s in ss {
        let Some([x, y]) = point_along(net, i, s) else { continue };
        let Some(g) = ground(x, y).filter(|g| g.is_finite()) else { continue };
        let c = g - (profile_z(&pts, s) + top);
        if c < net.rules.min_cover - 1e-6 && worst.is_none_or(|w| c < w.1) {
            worst = Some((s, c));
        }
    }
    worst.map(|(s, c)| format!("Pipe {}: cover {c:.2} m at {s:.2} m along, under the minimum {:.2} m", p.id, net.rules.min_cover)).into_iter().collect()
}

/// Split pipe `i` at distance `s` along it with a new node (a plain
/// fitting) there; the new node's id. The far part is a new pipe of the
/// same part; profiles are cut at `s`.
pub fn split_pipe(net: &mut PipeNetwork, i: usize, s: f64) -> Result<String, String> {
    let len = net.length(i);
    if !(s.is_finite() && s > 0.01 && s < len - 0.01) {
        return Err(format!("Pipe {} is {len:.2} m long: the split must fall inside it", net.pipes[i].id));
    }
    let [x, y] = point_along(net, i, s).ok_or("the pipe names a missing node")?;
    let (a, b) = net.ends(i).ok_or("the pipe names a missing node")?;
    let pts = net.profile_points(i);
    let z = profile_z(&pts, s);
    let mut node = net.new_structure(StructKind::Fitting, x, y);
    let u = s / len;
    node.rim = net.structures[a].rim + (net.structures[b].rim - net.structures[a].rim) * u;
    node.water = Some(WaterNode::default());
    let nid = node.id.clone();
    let old = net.pipes[i].clone();
    let mut far = old.clone();
    far.id = net.next_pipe_id();
    far.from = nid.clone();
    far.inv_start = z;
    let had = !old.profile.is_empty();
    let mut near_prof: Vec<[f64; 2]> = pts.iter().copied().filter(|v| v[0] < s - 1e-9).collect();
    near_prof.push([s, z]);
    let mut far_prof = vec![[0.0, z]];
    far_prof.extend(pts.iter().filter(|v| v[0] > s + 1e-9).map(|v| [v[0] - s, v[1]]));
    far.profile = if had && far_prof.len() > 2 { far_prof } else { Vec::new() };
    {
        let p = &mut net.pipes[i];
        p.to = nid.clone();
        p.inv_end = z;
        p.profile = if had && near_prof.len() > 2 { near_prof } else { Vec::new() };
    }
    // A valve at the far node that named this pipe now names the far part.
    if let Some(w) = net.structures[b].water.as_mut() {
        if w.pipe.eq_ignore_ascii_case(&old.id) {
            w.pipe = far.id.clone();
        }
    }
    net.structures.push(node);
    net.pipes.push(far);
    Ok(nid)
}

// ── Hydraulics ──────────────────────────────────────────────────────────

/// A steady-state scenario.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scenario {
    Avg,
    PeakHour,
    MaxDay,
    /// Maximum-day demands plus `flow` (m³/s) at `hydrant`.
    Fire { hydrant: String, flow: Option<f64> },
}

impl Scenario {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "avg" | "average" | "avgday" => Scenario::Avg,
            "peakhour" | "peak" | "ph" => Scenario::PeakHour,
            "maxday" | "md" | "maximumday" => Scenario::MaxDay,
            "fire" | "fireflow" => Scenario::Fire { hydrant: String::new(), flow: None },
            _ => return None,
        })
    }
    pub fn label(&self, w: &WaterSetup) -> String {
        match self {
            Scenario::Avg => "average day (×1)".into(),
            Scenario::PeakHour => format!("peak hour (×{})", w.peak_hour),
            Scenario::MaxDay => format!("maximum day (×{})", w.max_day),
            Scenario::Fire { hydrant, flow } => format!("fire flow {} l/s at {hydrant} on the maximum day (×{})", flow.map_or("?".into(), |q| format!("{:.1}", q * 1000.0)), w.max_day),
        }
    }
    fn factor(&self, w: &WaterSetup) -> f64 {
        match self {
            Scenario::Avg => 1.0,
            Scenario::PeakHour => w.peak_hour,
            Scenario::MaxDay | Scenario::Fire { .. } => w.max_day,
        }
    }
}

/// What a run computes.
#[derive(Debug, Clone, PartialEq)]
pub struct RunOptions {
    pub scenario: Scenario,
    /// The pattern hour (`None`: multipliers of 1).
    pub hour: Option<usize>,
}

impl Default for RunOptions {
    fn default() -> Self {
        RunOptions { scenario: Scenario::Avg, hour: None }
    }
}

/// Node `k`'s demand in the run (m³/s): base × pattern × scenario factor,
/// plus the fire flow at the scenario's hydrant.
pub fn node_demand(net: &PipeNetwork, w: &WaterSetup, k: usize, o: &RunOptions) -> f64 {
    let s = &net.structures[k];
    let Some(n) = &s.water else { return 0.0 };
    let pf = match (o.hour, n.pattern.is_empty()) {
        (Some(h), false) => w.pattern(&n.pattern).map_or(1.0, |p| p.factors[h % p.factors.len()]),
        _ => 1.0,
    };
    let mut q = n.demand * pf * o.scenario.factor(w);
    if let Scenario::Fire { hydrant, flow } = &o.scenario {
        if hydrant.eq_ignore_ascii_case(&s.id) {
            q += flow.unwrap_or(n.fire_flow);
        }
    }
    q
}

/// A link fitting's downstream pipe at node `k`: its `pipe`, else the
/// first pipe leaving the node, else its last pipe.
pub fn downstream_pipe(net: &PipeNetwork, k: usize) -> Option<usize> {
    let ps = pipes_at(net, k);
    let named = net.structures[k].water.as_ref().map(|w| w.pipe.as_str()).unwrap_or("");
    if !named.is_empty() {
        return ps.iter().copied().find(|&i| net.pipes[i].id.eq_ignore_ascii_case(named));
    }
    ps.iter().copied().find(|&i| starts_at(net, i, k)).or(ps.last().copied())
}

/// Length along a pipe's profile (3D).
pub fn length_3d(net: &PipeNetwork, i: usize) -> f64 {
    net.profile_points(i).windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum()
}

/// One node's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeResult {
    pub id: String,
    pub fitting: String,
    pub x: f64,
    pub y: f64,
    pub elevation: f64,
    /// m³/s.
    pub demand: f64,
    pub head: Option<f64>,
    /// m of water.
    pub pressure: Option<f64>,
    /// Reservoir or tank (empty: a junction).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    pub flags: Vec<String>,
}

impl NodeResult {
    /// kPa (ρg = 9.81 kPa per m of water).
    pub fn kpa(&self) -> Option<f64> {
        self.pressure.map(|p| p * 9.81)
    }
}

/// One link's result: a pipe, or a valve, PRV or pump at a node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkResult {
    pub id: String,
    /// `pipe` or the fitting.
    pub kind: String,
    pub from: String,
    pub to: String,
    pub size: String,
    /// Inside diameter (m).
    pub d: f64,
    pub material: String,
    pub length: f64,
    pub c: Option<f64>,
    /// m³/s, positive from → to.
    pub q: f64,
    pub v: f64,
    /// Head at each end.
    pub head_from: Option<f64>,
    pub head_to: Option<f64>,
    /// Head loss from → to (negative across a pump: the head it adds).
    pub headloss: f64,
    /// Pipes: m per km.
    pub per_km: Option<f64>,
    pub status: String,
    pub flags: Vec<String>,
}

/// The fire-flow check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FireResult {
    pub hydrant: String,
    /// m³/s.
    pub flow: f64,
    pub residual: Option<f64>,
    pub required: f64,
    pub ok: bool,
    /// The lowest pressure at any junction during the fire flow.
    pub lowest_node: String,
    pub lowest_pressure: Option<f64>,
}

/// A water network's run.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WaterResults {
    pub scenario: String,
    pub method: String,
    pub hour: Option<usize>,
    pub converged: bool,
    pub iterations: usize,
    pub change: f64,
    /// m³/s.
    pub imbalance: f64,
    pub total_demand: f64,
    pub nodes: Vec<NodeResult>,
    pub links: Vec<LinkResult>,
    pub fire: Option<FireResult>,
    pub warnings: Vec<String>,
}

impl WaterResults {
    pub fn node(&self, id: &str) -> Option<&NodeResult> {
        self.nodes.iter().find(|n| n.id.eq_ignore_ascii_case(id))
    }
    pub fn link(&self, id: &str) -> Option<&LinkResult> {
        self.links.iter().find(|l| l.id.eq_ignore_ascii_case(id) && l.kind == "pipe").or_else(|| self.links.iter().find(|l| l.id.eq_ignore_ascii_case(id)))
    }
}

/// The model of `net` for `o`, with each structure's model node (its own
/// index), each link fitting's link and outlet node, and each pipe's link.
pub struct Built {
    pub model: Model,
    /// Per structure: (link index, outlet node) of its valve/PRV/pump.
    pub fitting_link: Vec<Option<(usize, usize)>>,
    /// Per pipe: its link.
    pub pipe_link: Vec<usize>,
}

/// Build the solver's model of water network `net`.
pub fn build(net: &PipeNetwork, o: &RunOptions) -> Result<Built, String> {
    if net.kind.gravity() {
        return Err("not a water (pressure) network".into());
    }
    net.check()?;
    let w = setup(net);
    let mut m = Model::new(w.method);
    for k in 0..net.structures.len() {
        let s = &net.structures[k];
        let fixed = s.water.as_ref().and_then(|n| n.source.as_ref()).map(Source::head);
        m.node(&s.id, node_elevation(net, k), node_demand(net, &w, k, o), fixed);
    }
    let mut fitting_link = vec![None; net.structures.len()];
    let mut outlet_of_pipe: Vec<(usize, usize)> = Vec::new(); // (pipe, node it now meets at that structure)
    for k in 0..net.structures.len() {
        let Some(n) = &net.structures[k].water else { continue };
        if !n.fitting.is_link() {
            continue;
        }
        let Some(dp) = downstream_pipe(net, k) else { continue };
        let d = net.pipes[dp].shape.rise();
        let out = m.node(&format!("{}:out", net.structures[k].id), node_elevation(net, k), 0.0, None);
        let kind = match &n.fitting {
            Fitting::Pump { curve } => LinkKind::Pump { curve: curve.clone(), d },
            _ => LinkKind::Valve { d },
        };
        let prv = match n.fitting {
            Fitting::Prv { setting } => Some(node_elevation(net, k) + setting),
            _ => None,
        };
        m.links.push(Link { id: net.structures[k].id.clone(), a: k, b: out, kind, k: n.k(), closed: n.fitting.is_valve() && !n.open, check: n.fitting == Fitting::CheckValve, prv });
        fitting_link[k] = Some((m.links.len() - 1, out));
        outlet_of_pipe.push((dp, k));
    }
    let model_end = |i: usize, k: usize| -> usize {
        match fitting_link[k] {
            Some((_, out)) if outlet_of_pipe.contains(&(i, k)) => out,
            _ => k,
        }
    };
    let mut pipe_link = Vec::with_capacity(net.pipes.len());
    for i in 0..net.pipes.len() {
        let (a, b) = net.ends(i).ok_or("a pipe names a missing node")?;
        let p = &net.pipes[i];
        let mat = net.parts.material(&p.material);
        let c = mat.and_then(|m| m.hazen_c).unwrap_or(130.0);
        let eps = mat.and_then(|m| m.roughness).unwrap_or(0.1) / 1000.0;
        // Minor losses: its own K, its vertical bends, half of each end
        // node's fitting K (not valves: they are links of their own).
        let mut k = p.minor_k + vertical_bends(net, i).iter().map(|b| bend_k(b.standard)).sum::<f64>();
        for e in [a, b] {
            if let Some(n) = &net.structures[e].water {
                if !n.fitting.is_link() {
                    k += n.k() / 2.0;
                }
            }
        }
        let mut l = Link::pipe(&p.id, model_end(i, a), model_end(i, b), length_3d(net, i).max(1e-3), p.shape.rise(), c, eps);
        l.k = k;
        m.links.push(l);
        pipe_link.push(m.links.len() - 1);
    }
    Ok(Built { model: m, fitting_link, pipe_link })
}

/// Solve water network `net` for `o` and check it (see the module notes).
pub fn run(net: &PipeNetwork, o: &RunOptions) -> Result<WaterResults, String> {
    let w = setup(net);
    let mut o = o.clone();
    if let Scenario::Fire { hydrant, flow } = &mut o.scenario {
        let k = net.struct_index(hydrant).ok_or_else(|| {
            let hs: Vec<&str> = net.structures.iter().filter(|s| s.water.as_ref().is_some_and(|w| w.fitting == Fitting::Hydrant)).map(|s| s.id.as_str()).collect();
            if hydrant.is_empty() {
                format!("SCENARIO=FIRE needs HYDRANT=<node> ({})", if hs.is_empty() { "the network has no hydrants: RD_WATERFIT <network> AT=<node> TYPE=hydrant".to_owned() } else { hs.join(", ") })
            } else {
                format!("No node '{hydrant}' in the network")
            }
        })?;
        *hydrant = net.structures[k].id.clone();
        let own = net.structures[k].water.as_ref().map_or(0.0, |n| n.fire_flow);
        let q = flow.unwrap_or(own);
        if !(q.is_finite() && q > 0.0) {
            return Err(format!("Give the fire flow: FLOW=<l/s>, or FIRE=<l/s> on hydrant {hydrant} (RD_WATERDEMAND)"));
        }
        *flow = Some(q);
    }
    if !net.structures.iter().any(|s| s.water.as_ref().is_some_and(|n| n.source.is_some())) {
        return Err("The network has no reservoir or tank: give one with RD_WATERSOURCE <network> AT=<node> RESERVOIR HEAD=<m> (or TANK BASE= LEVEL=)".into());
    }
    let built = build(net, &o)?;
    let m = &built.model;
    let sol = water::solve(m)?;
    let mut res = WaterResults { scenario: o.scenario.label(&w), method: w.method.label().into(), hour: o.hour, converged: sol.converged, iterations: sol.iterations, change: sol.change, imbalance: sol.imbalance, ..Default::default() };
    res.total_demand = (0..net.structures.len()).map(|k| m.nodes[k].demand).sum();
    if sol.converged {
        res.warnings.push(format!("Converged in {} iterations (relative flow change {:.1e}; largest node imbalance {:.1e} m³/s)", sol.iterations, sol.change, sol.imbalance));
    } else {
        res.warnings.push(format!("DID NOT CONVERGE in {} iterations (relative flow change {:.1e}): the results are not reliable; check for pumps working off their curve, PRVs or check valves switching, or very short pipes", sol.iterations, sol.change));
    }
    res.warnings.extend(sol.notes.iter().cloned());
    let g = water::G;
    // Nodes.
    for k in 0..net.structures.len() {
        let s = &net.structures[k];
        let n = s.water.clone().unwrap_or_default();
        let elevation = m.nodes[k].elev;
        let head = sol.heads[k];
        let pressure = head.map(|h| h - elevation);
        let mut flags = Vec::new();
        if n.source.is_none() {
            match pressure {
                None => flags.push("isolated: no open path to a source".to_owned()),
                Some(p) if p < 0.0 => flags.push(format!("negative pressure {p:.1} m")),
                Some(p) if p < w.min_pressure => flags.push(format!("pressure {p:.1} m under the minimum {:.1} m", w.min_pressure)),
                Some(p) if p > w.max_pressure => flags.push(format!("pressure {p:.1} m over the maximum {:.1} m", w.max_pressure)),
                _ => {}
            }
        }
        res.nodes.push(NodeResult { id: s.id.clone(), fitting: n.fitting.label(), x: s.x, y: s.y, elevation, demand: m.nodes[k].demand, head, pressure, source: n.source.as_ref().map(Source::label).unwrap_or_default(), flags });
    }
    // Links: pipes, then the fittings' links.
    for (i, &li) in built.pipe_link.iter().enumerate() {
        let p = &net.pipes[i];
        let l = &m.links[li];
        let q = sol.flows[li];
        let d = p.shape.rise();
        let v = q.abs() / water::area(d);
        let (ha, hb) = (sol.heads[l.a], sol.heads[l.b]);
        let hl = match (ha, hb) {
            (Some(a), Some(b)) => a - b,
            _ => 0.0,
        };
        let len = net.length(i);
        let mut flags = Vec::new();
        if v > w.max_velocity {
            flags.push(format!("velocity {v:.2} m/s over {:.2}", w.max_velocity));
        } else if v < w.min_velocity && ha.is_some() {
            flags.push(format!("velocity {v:.2} m/s under {:.2} (stagnation)", w.min_velocity));
        }
        // Pressure at the profile's vertices (HGL straight between ends).
        if let (Some(a), Some(b)) = (ha, hb) {
            let pts = centre_profile(net, i);
            let last = pts.last().map_or(1.0, |v| v[0]).max(1e-9);
            if let Some((s, pr)) = pts[1..pts.len() - 1].iter().map(|v| (v[0], a + (b - a) * v[0] / last - v[1])).min_by(|x, y| x.1.total_cmp(&y.1)) {
                if pr < w.min_pressure {
                    flags.push(format!("pressure {pr:.1} m at {s:.1} m along (a high point), under the minimum {:.1} m", w.min_pressure));
                }
            }
        }
        let mat = net.parts.material(&p.material);
        res.links.push(LinkResult {
            id: p.id.clone(),
            kind: "pipe".into(),
            from: p.from.clone(),
            to: p.to.clone(),
            size: p.size_label(),
            d,
            material: p.material.clone(),
            length: len,
            c: w.method.is_hw().then(|| mat.and_then(|m| m.hazen_c).unwrap_or(130.0)),
            q,
            v,
            head_from: ha,
            head_to: hb,
            headloss: hl,
            per_km: (len > 1e-9).then(|| hl.abs() / len * 1000.0),
            status: if ha.is_none() { "isolated".into() } else { sol.states[li].label().into() },
            flags,
        });
    }
    for k in 0..net.structures.len() {
        let Some((li, _)) = built.fitting_link[k] else { continue };
        let l = &m.links[li];
        let n = net.structures[k].water.clone().unwrap_or_default();
        let q = sol.flows[li];
        let d = l.kind.diameter();
        let (ha, hb) = (sol.heads[l.a], sol.heads[l.b]);
        let hl = match (ha, hb) {
            (Some(a), Some(b)) => a - b,
            _ => 0.0,
        };
        let status = match (sol.states[li], &n.fitting) {
            (LinkState::Closed, Fitting::CheckValve) if !l.closed => "closed (no reverse flow)".to_owned(),
            (LinkState::Closed, Fitting::Pump { .. }) => "off (head too high)".to_owned(),
            (s, _) => s.label().to_owned(),
        };
        let mut flags = Vec::new();
        if let Fitting::Pump { curve } = &n.fitting {
            if let Some(qmax) = curve.max_flow() {
                if q > qmax {
                    flags.push(format!("pump beyond its curve ({:.1} l/s over {:.1})", q * 1000.0, qmax * 1000.0));
                }
            }
        }
        let dp = downstream_pipe(net, k).map(|i| net.pipes[i].id.clone()).unwrap_or_default();
        res.links.push(LinkResult {
            id: net.structures[k].id.clone(),
            kind: n.fitting.label(),
            from: net.structures[k].id.clone(),
            to: dp,
            size: format!("{:.0} mm", d * 1000.0),
            d,
            material: String::new(),
            length: 0.0,
            c: None,
            q,
            v: q.abs() / water::area(d.max(1e-6)),
            head_from: ha,
            head_to: hb,
            headloss: hl,
            per_km: None,
            status,
            flags,
        });
    }
    let _ = g;
    if let Scenario::Fire { hydrant, flow } = &o.scenario {
        let hr = res.node(hydrant).cloned();
        let residual = hr.as_ref().and_then(|n| n.pressure);
        let (lowest_node, lowest_pressure) = res
            .nodes
            .iter()
            .filter(|n| n.source.is_empty() && n.pressure.is_some())
            .min_by(|a, b| a.pressure.unwrap_or(0.0).total_cmp(&b.pressure.unwrap_or(0.0)))
            .map_or((String::new(), None), |n| (n.id.clone(), n.pressure));
        let ok = residual.is_some_and(|r| r >= w.fire_residual);
        if !ok {
            if let Some(n) = res.nodes.iter_mut().find(|n| n.id.eq_ignore_ascii_case(hydrant)) {
                n.flags.push(format!("fire flow residual {} m under the required {:.1} m", residual.map_or("?".into(), |r| format!("{r:.1}")), w.fire_residual));
            }
        }
        res.fire = Some(FireResult { hydrant: hydrant.clone(), flow: flow.unwrap_or(0.0), residual, required: w.fire_residual, ok, lowest_node, lowest_pressure });
    }
    Ok(res)
}

/// The run as the network results the drawing and the Civil panel read
/// (HGL per pipe and node, flags), carrying the water results.
pub fn to_net_results(name: &str, net: &PipeNetwork, w: WaterResults, hash: &str) -> NetResults {
    let mut out = NetResults { network: name.into(), kind: net.kind, date: crate::report::today(), inputs_hash: hash.into(), surface: net.surface.clone(), alignment: net.alignment.clone(), tailwater: "pressure network".into(), ..Default::default() };
    let g = water::G;
    for (i, p) in net.pipes.iter().enumerate() {
        let Some(l) = w.links.iter().find(|l| l.kind == "pipe" && l.id == p.id) else { continue };
        let (a, b) = net.ends(i).unwrap_or((0, 0));
        let top = p.shape.rise() + p.wall_t();
        let vh = l.v * l.v / (2.0 * g);
        let hu = l.head_from.unwrap_or(f64::NAN);
        let hd = l.head_to.unwrap_or(f64::NAN);
        out.pipes.push(PipeResult {
            id: p.id.clone(),
            from: p.from.clone(),
            to: p.to.clone(),
            size: p.size_label(),
            rise: p.shape.rise(),
            span: p.shape.span(),
            material: p.material.clone(),
            n: p.n,
            length: l.length,
            slope: net.slope(i),
            inv_up: p.inv_start,
            inv_dn: p.inv_end,
            cover_up: net.structures[a].rim - (p.inv_start + top),
            cover_dn: net.structures[b].rim - (p.inv_end + top),
            q: l.q,
            q_full: 0.0,
            q_ratio: None,
            normal_depth: None,
            critical_depth: 0.0,
            fill: None,
            velocity: l.v,
            v_full: l.v,
            froude: None,
            depth_up: hu - p.inv_start,
            depth_dn: hd - p.inv_end,
            hgl_up: hu,
            hgl_dn: hd,
            egl_up: hu + vh,
            egl_dn: hd + vh,
            surcharged: false,
            backwater: false,
            flags: l.flags.clone(),
            nominal: p.nominal_size(),
            outside: p.outside_rise(),
            wall: p.wall_t(),
        });
        for f in &l.flags {
            out.violations.push(Violation { object: "pipe".into(), id: p.id.clone(), text: f.clone() });
        }
    }
    for s in &net.structures {
        let Some(n) = w.node(&s.id) else { continue };
        let mut flags = n.flags.clone();
        if let Some(l) = w.links.iter().find(|l| l.kind != "pipe" && l.id == s.id) {
            flags.extend(l.flags.iter().cloned());
        }
        out.structures.push(StructResult {
            id: s.id.clone(),
            kind: n.fitting.clone(),
            x: s.x,
            y: s.y,
            rim: s.rim,
            inv_in: None,
            inv_out: None,
            bottom: None,
            depth: None,
            q: n.demand,
            hgl: n.head,
            egl: n.head,
            loss: 0.0,
            k: s.water.as_ref().map_or(0.0, WaterNode::k),
            flags: flags.clone(),
        });
        for f in flags {
            out.violations.push(Violation { object: "structure".into(), id: s.id.clone(), text: f });
        }
    }
    out.warnings = w.warnings.clone();
    out.water = Some(w);
    out
}

// ── Quantities ──────────────────────────────────────────────────────────

/// A line of the fittings takeoff.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FittingQty {
    pub item: String,
    pub size: String,
    pub count: usize,
    /// Where (ids, distances along pipes).
    pub at: Vec<String>,
}

fn mm(d: f64) -> String {
    format!("{:.0}", d * 1000.0)
}

/// Fittings, valves and appurtenances by type and size: node fittings
/// (not plain junctions), vertical bends from the profiles, and the air
/// valves and drains found at high and low points.
pub fn fittings_list(net: &PipeNetwork) -> Vec<FittingQty> {
    let mut rows: Vec<FittingQty> = Vec::new();
    let mut add = |item: String, size: String, at: String| match rows.iter_mut().find(|r| r.item == item && r.size == size) {
        Some(r) => {
            r.count += 1;
            r.at.push(at);
        }
        None => rows.push(FittingQty { item, size, count: 1, at: vec![at] }),
    };
    for k in 0..net.structures.len() {
        let s = &net.structures[k];
        let Some(n) = &s.water else { continue };
        if n.fitting == Fitting::Junction {
            continue;
        }
        let mut sizes: Vec<f64> = pipes_at(net, k).iter().map(|&i| net.pipes[i].nominal_size()).collect();
        sizes.sort_by(|a, b| b.total_cmp(a));
        let size = match (&n.fitting, sizes.first(), sizes.last()) {
            (Fitting::Reducer | Fitting::Tee | Fitting::Cross, Some(a), Some(b)) if (a - b).abs() > 1e-6 => format!("{}x{} mm", mm(*a), mm(*b)),
            (_, Some(a), _) => format!("{} mm", mm(*a)),
            _ => "-".into(),
        };
        let size = match &n.fitting {
            f if f.is_link() => downstream_pipe(net, k).map_or(size, |i| format!("{} mm", mm(net.pipes[i].nominal_size()))),
            _ => size,
        };
        add(n.fitting.kind_label(), size, s.id.clone());
    }
    for i in 0..net.pipes.len() {
        for b in vertical_bends(net, i) {
            add(format!("{} bend (vertical)", deg(b.standard)), format!("{} mm", mm(b.size)), format!("{} @ {:.1} m", b.at, b.s));
        }
    }
    for a in high_low_points(net) {
        let what = if a.fitting == Fitting::AirValve { "air valve (high point)" } else { "drain (low point)" };
        let at = if a.pipe.is_empty() { a.node.clone() } else { format!("{} @ {:.1} m", a.pipe, a.s) };
        add(what.into(), format!("{} mm", mm(a.size)), at);
    }
    rows.sort_by(|a, b| a.item.cmp(&b.item).then(a.size.cmp(&b.size)));
    rows
}
