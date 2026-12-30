// SPDX-License-Identifier: GPL-3.0-or-later
//! Steady gradually varied flow by the standard step method on a list of
//! cross sections, HEC-RAS style (Hydraulic Reference Manual, ch. 2):
//!
//! - Energy between an upstream section 1 and a downstream section 2:
//!   `WS1 + α1V1²/2g = WS2 + α2V2²/2g + he`,
//!   `he = L·S̄f + C·|α1V1²/2g − α2V2²/2g|` (eq. 2-1, 2-2).
//! - L is the discharge-weighted reach length
//!   `(Llob·Q̄lob + Lch·Q̄ch + Lrob·Q̄rob) / (Q̄lob + Q̄ch + Q̄rob)` (eq. 2-3).
//! - C is the contraction coefficient when the velocity head grows
//!   downstream, the expansion coefficient otherwise.
//! - S̄f by [`FrictionAverage`] (average conveyance by default, eq. 2-12).
//! - Subcritical runs march upstream from a downstream boundary;
//!   supercritical runs march downstream from an upstream one. Where the
//!   energy equation has no root on the right branch, the section takes
//!   critical depth and is flagged (as HEC-RAS does).
//! - Mixed (HEC-RAS): a subcritical pass, then supercritical passes from
//!   the upstream boundary and from every section where the subcritical
//!   pass took critical depth; at each section the profile with the
//!   greater specific force wins, and where the supercritical one loses a
//!   hydraulic jump is placed between the two sections at the zero of the
//!   specific force difference ([`JumpAt`]).
//!
//! Nodes are listed upstream to downstream; each node's reach lengths and
//! coefficients apply to the reach to the next node downstream, and its
//! discharge applies from it downstream (flow change points).

use super::flow::{critical_depth, critical_depths, energy_of, friction_slope, froude_of, normal_depth, velocity};
use super::section::{FlowSection, HydProps, Section};
use super::solve::brent;
use super::{invalid, HydError, HydResult, Units};

/// How the friction slope of a reach is averaged from its two ends
/// (HEC-RAS eq. 2-12 to 2-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FrictionAverage {
    /// ((Q1 + Q2) / (K1 + K2))²: the HEC-RAS default.
    #[default]
    AverageConveyance,
    /// (Sf1 + Sf2) / 2
    Arithmetic,
    /// √(Sf1·Sf2)
    Geometric,
    /// 2·Sf1·Sf2 / (Sf1 + Sf2)
    Harmonic,
}

impl FrictionAverage {
    pub fn average(self, q1: f64, k1: f64, q2: f64, k2: f64) -> f64 {
        let (s1, s2) = ((q1 / k1).powi(2), (q2 / k2).powi(2));
        match self {
            FrictionAverage::AverageConveyance => ((q1 + q2) / (k1 + k2)).powi(2),
            FrictionAverage::Arithmetic => (s1 + s2) / 2.0,
            FrictionAverage::Geometric => (s1 * s2).sqrt(),
            FrictionAverage::Harmonic => 2.0 * s1 * s2 / (s1 + s2),
        }
    }
}

/// Reach lengths from a node to the next one downstream.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ReachLengths {
    pub lob: f64,
    pub channel: f64,
    pub rob: f64,
}

impl ReachLengths {
    pub fn all(l: f64) -> Self {
        ReachLengths { lob: l, channel: l, rob: l }
    }
}

/// One cross section in a steady run.
#[derive(Debug, Clone, PartialEq)]
pub struct XsNode {
    /// River station (a label carried to the results).
    pub station: f64,
    pub section: Section,
    /// Added to the section's elevations (prismatic shapes sit at 0).
    pub bed: f64,
    /// Discharge from this node downstream.
    pub q: f64,
    /// To the next node downstream (ignored on the last node).
    pub lengths: ReachLengths,
    pub contraction: f64,
    pub expansion: f64,
}

impl XsNode {
    /// HEC-RAS default coefficients: contraction 0.1, expansion 0.3.
    pub fn new(station: f64, section: Section, bed: f64, q: f64, length: f64) -> Self {
        XsNode {
            station,
            section,
            bed,
            q,
            lengths: ReachLengths::all(length),
            contraction: 0.1,
            expansion: 0.3,
        }
    }
    pub fn min_elevation(&self) -> f64 {
        self.bed + self.section.invert()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Boundary {
    /// Water surface elevation.
    KnownWs(f64),
    /// Normal depth on this energy slope.
    NormalDepth { slope: f64 },
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowRegime {
    Subcritical,
    Supercritical,
    Mixed,
}

#[derive(Debug, Clone)]
pub struct SteadyRun {
    /// Upstream to downstream.
    pub nodes: Vec<XsNode>,
    pub regime: FlowRegime,
    /// Needed for supercritical and mixed runs.
    pub upstream: Option<Boundary>,
    /// Needed for subcritical and mixed runs.
    pub downstream: Option<Boundary>,
    pub friction: FrictionAverage,
    pub units: Units,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeResult {
    pub station: f64,
    pub q: f64,
    pub ws: f64,
    pub depth: f64,
    pub min_elevation: f64,
    pub critical_ws: f64,
    /// Energy grade line elevation WS + αV²/2g.
    pub egl: f64,
    pub velocity: f64,
    pub alpha: f64,
    pub froude: f64,
    /// (Q/K)² at this section.
    pub friction_slope: f64,
    pub area: f64,
    pub top_width: f64,
    pub conveyance: f64,
    /// The water surface was on the supercritical branch.
    pub supercritical: bool,
    /// No root on the regime's branch: critical depth was used.
    pub defaulted_to_critical: bool,
    /// The water surface is above an end of the section (vertical walls).
    pub extended: bool,
    /// Energy loss over the reach to the next node downstream (0 on the
    /// last node): `friction_loss + ce_loss`.
    pub head_loss: f64,
    /// L·S̄f over that reach.
    pub friction_loss: f64,
    /// C·|Δ(αV²/2g)| over that reach (contraction or expansion).
    pub ce_loss: f64,
    /// The discharge-weighted reach length L of that reach (eq. 2-3).
    pub reach_length: f64,
    /// Velocity head αV²/2g.
    pub velocity_head: f64,
    /// Left overbank, channel, right overbank: discharge (split by
    /// conveyance), flow area, mean velocity and top width.
    pub q_split: [f64; 3],
    pub area_split: [f64; 3],
    pub velocity_split: [f64; 3],
    pub top_width_split: [f64; 3],
    /// How many critical depths the multiple-minimum search found (more
    /// than one only in compound sections).
    pub critical_count: usize,
}

/// A hydraulic jump of a mixed-regime run: between nodes `upstream` and
/// `downstream`, at the station where the supercritical profile's
/// specific force falls to the subcritical one's (the difference taken
/// linear between the two sections).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JumpAt {
    pub upstream: usize,
    pub downstream: usize,
    pub station: f64,
    /// The supercritical water surface at the upstream section and the
    /// subcritical one at the downstream section.
    pub ws_before: f64,
    pub ws_after: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SteadyResult {
    pub nodes: Vec<NodeResult>,
    /// Indexes of nodes where a hydraulic jump ends (it lies between the
    /// node before and this one).
    pub jumps: Vec<usize>,
    /// The same jumps, placed by specific force.
    pub jump_at: Vec<JumpAt>,
}

struct St {
    p: HydProps,
    ws: f64,
    hv: f64,
    /// Subarea discharges (lob, channel, rob).
    qs: [f64; 3],
}

fn state(node: &XsNode, ws: f64, u: &Units) -> St {
    let p = node.section.props(ws - node.min_elevation(), u);
    let v = velocity(&p, node.q);
    let hv = p.alpha * v * v / (2.0 * u.g);
    let k = p.conveyance.max(1e-300);
    let qs = [
        node.q * p.lob.conveyance / k,
        node.q * p.channel.conveyance / k,
        node.q * p.rob.conveyance / k,
    ];
    St { p, ws, hv, qs }
}

/// Energy loss between `up` (at node `nu`) and `dn` (at node `nd`).
fn head_loss(nu: &XsNode, up: &St, nd: &XsNode, dn: &St, fa: FrictionAverage) -> f64 {
    let (_, f, c) = loss_parts(nu, up, nd, dn, fa);
    f + c
}

/// (weighted reach length, friction loss, contraction/expansion loss).
fn loss_parts(nu: &XsNode, up: &St, nd: &XsNode, dn: &St, fa: FrictionAverage) -> (f64, f64, f64) {
    let qb: Vec<f64> = (0..3).map(|i| (up.qs[i] + dn.qs[i]) / 2.0).collect();
    let l = &nu.lengths;
    let sum: f64 = qb.iter().sum();
    let len = if sum > 0.0 {
        (l.lob * qb[0] + l.channel * qb[1] + l.rob * qb[2]) / sum
    } else {
        l.channel
    };
    let sf = fa.average(nu.q, up.p.conveyance, nd.q, dn.p.conveyance);
    let c = if dn.hv > up.hv { nu.contraction } else { nu.expansion };
    (len, len * sf, c * (up.hv - dn.hv).abs())
}

fn critical_ws(node: &XsNode, u: &Units) -> HydResult<f64> {
    Ok(node.min_elevation() + critical_depth(&node.section, node.q, u)?)
}

/// Specific force difference M(super) − M(sub) at a node.
fn force_gap(node: &XsNode, ws_sup: f64, ws_sub: f64, u: &Units) -> f64 {
    force(node, ws_sup, u) - force(node, ws_sub, u)
}

fn boundary_ws(node: &XsNode, b: Boundary, u: &Units) -> HydResult<f64> {
    Ok(match b {
        Boundary::KnownWs(z) => {
            if !(z > node.min_elevation()) {
                return invalid("known water surface is below the section's lowest point");
            }
            z
        }
        Boundary::NormalDepth { slope } => node.min_elevation() + normal_depth(&node.section, node.q, slope, u)?.depth(),
        Boundary::Critical => critical_ws(node, u)?,
    })
}

/// Solve the upstream node `nu` from known downstream state (subcritical
/// branch). Returns (ws, defaulted to critical).
fn step_up(nu: &XsNode, nd: &XsNode, dn: &St, run: &SteadyRun, wsc: f64) -> (f64, bool) {
    let u = &run.units;
    let h_dn = dn.ws + dn.hv;
    let mut r = |ws: f64| {
        let up = state(nu, ws, u);
        ws + up.hv - h_dn - head_loss(nu, &up, nd, dn, run.friction)
    };
    if r(wsc) > 0.0 {
        return (wsc, true);
    }
    let scale = nu.section.depth_hint().max(wsc - nu.min_elevation()).max(1e-3);
    let mut d = 0.1 * scale;
    let mut hi = wsc.max(h_dn) + d;
    for _ in 0..80 {
        if r(hi) > 0.0 {
            break;
        }
        d *= 2.0;
        hi = wsc.max(h_dn) + d;
    }
    match brent(&mut r, wsc, hi, 1e-10 * scale) {
        Some(ws) => (ws, false),
        None => (wsc, true),
    }
}

/// Solve the downstream node `nd` from known upstream state (supercritical
/// branch).
fn step_down(nu: &XsNode, up: &St, nd: &XsNode, run: &SteadyRun, wsc: f64) -> (f64, bool) {
    let u = &run.units;
    let h_up = up.ws + up.hv;
    let zmin = nd.min_elevation();
    let mut r = |ws: f64| {
        let dn = state(nd, ws, u);
        ws + dn.hv + head_loss(nu, up, nd, &dn, run.friction) - h_up
    };
    if r(wsc) > 0.0 {
        return (wsc, true);
    }
    let yc = wsc - zmin;
    let mut lo = zmin + yc / 2.0;
    for _ in 0..200 {
        if r(lo) > 0.0 {
            break;
        }
        lo = zmin + (lo - zmin) / 2.0;
    }
    match brent(&mut r, lo, wsc, 1e-10 * yc.max(1e-3)) {
        Some(ws) => (ws, false),
        None => (wsc, true),
    }
}

fn force(node: &XsNode, ws: f64, u: &Units) -> f64 {
    let p = node.section.props(ws - node.min_elevation(), u);
    if p.area <= 0.0 {
        return f64::INFINITY;
    }
    node.q * node.q / (u.g * p.area) + p.area * p.centroid_depth
}

fn subcritical_pass(run: &SteadyRun, wsc: &[f64], down: Boundary) -> HydResult<Vec<(f64, bool)>> {
    let n = run.nodes.len();
    let u = &run.units;
    let mut out = vec![(0.0, false); n];
    let last = &run.nodes[n - 1];
    out[n - 1] = (boundary_ws(last, down, u)?, false);
    for i in (0..n - 1).rev() {
        let (nu, nd) = (&run.nodes[i], &run.nodes[i + 1]);
        let dn = state(nd, out[i + 1].0, u);
        out[i] = step_up(nu, nd, &dn, run, wsc[i]);
    }
    Ok(out)
}

/// Run the standard step.
pub fn standard_step(run: &SteadyRun) -> HydResult<SteadyResult> {
    let n = run.nodes.len();
    if n == 0 {
        return invalid("a steady run needs at least one cross section");
    }
    if run.nodes.iter().any(|nd| !(nd.q.is_finite() && nd.q > 0.0)) {
        return invalid("every cross section needs a positive discharge");
    }
    let u = &run.units;
    let crit: Vec<_> = run.nodes.iter().map(|nd| critical_depths(&nd.section, nd.q, u)).collect::<HydResult<_>>()?;
    let wsc: Vec<f64> = run.nodes.iter().zip(&crit).map(|(nd, c)| nd.min_elevation() + c.primary).collect();
    let need = |b: Option<Boundary>, what: &str| {
        b.ok_or_else(|| HydError::Invalid(format!("this regime needs a {what} boundary condition")))
    };
    let mut jumps = Vec::new();
    let mut jump_at = Vec::new();
    let finals: Vec<(f64, bool)> = match run.regime {
        FlowRegime::Subcritical => subcritical_pass(run, &wsc, need(run.downstream, "downstream")?)?,
        FlowRegime::Supercritical => {
            let up = need(run.upstream, "upstream")?;
            let mut out = vec![(0.0, false); n];
            out[0] = (boundary_ws(&run.nodes[0], up, u)?, false);
            for j in 1..n {
                let (nu, nd) = (&run.nodes[j - 1], &run.nodes[j]);
                let st = state(nu, out[j - 1].0, u);
                out[j] = step_down(nu, &st, nd, run, wsc[j]);
            }
            out
        }
        FlowRegime::Mixed => {
            let up = need(run.upstream, "upstream")?;
            let sub = subcritical_pass(run, &wsc, need(run.downstream, "downstream")?)?;
            // HEC-RAS's mixed flow regime (Hydraulic Reference Manual,
            // "Mixed Flow Regime Calculations"): the subcritical profile
            // first, with critical depth wherever it has no answer; then a
            // supercritical profile from the upstream boundary (when it is
            // critical or supercritical) and from every section where the
            // subcritical pass took critical depth. At each section the
            // profile with the greater specific force wins; where the
            // supercritical one loses, a jump lies between that section and
            // the one upstream, placed where the force difference is zero.
            let mut out = sub.clone();
            let tol = 1e-9;
            // The supercritical water surface kept at the node upstream.
            let mut sup_prev: Option<f64> = None;
            for i in 0..n {
                let node = &run.nodes[i];
                let cand = if i == 0 {
                    let ws = boundary_ws(node, up, u)?;
                    (ws <= wsc[0] + tol).then_some((ws.min(wsc[0]), false))
                } else {
                    sup_prev.map(|ws_up| {
                        let nu = &run.nodes[i - 1];
                        let st = state(nu, ws_up, u);
                        step_down(nu, &st, node, run, wsc[i])
                    })
                };
                // A section where the subcritical pass took critical depth
                // starts a supercritical profile of its own.
                let cand = match cand {
                    None if sub[i].1 => Some((wsc[i], true)),
                    c => c,
                };
                let came_super = sup_prev;
                sup_prev = None;
                let Some((c, defaulted)) = cand else { continue };
                // Critical depth is the force minimum: a subcritical pass
                // that took it never beats a supercritical answer.
                if sub[i].1 || force_gap(node, c, sub[i].0, u) > 0.0 {
                    out[i] = (c, defaulted);
                    sup_prev = Some(c);
                } else if let (true, Some(ws_up)) = (i > 0, came_super) {
                    jumps.push(i);
                    let nu = &run.nodes[i - 1];
                    let d0 = force_gap(nu, ws_up, sub[i - 1].0, u).max(0.0);
                    let d1 = force_gap(node, c, sub[i].0, u).min(0.0);
                    let t = if d0 - d1 > 0.0 { (d0 / (d0 - d1)).clamp(0.0, 1.0) } else { 1.0 };
                    jump_at.push(JumpAt {
                        upstream: i - 1,
                        downstream: i,
                        station: nu.station + t * (node.station - nu.station),
                        ws_before: ws_up,
                        ws_after: sub[i].0,
                    });
                }
            }
            out
        }
    };

    let mut nodes = Vec::with_capacity(n);
    for (i, node) in run.nodes.iter().enumerate() {
        let (ws, defaulted) = finals[i];
        let st = state(node, ws, u);
        let (len, fl, cl) = if i + 1 < n {
            let nd = &run.nodes[i + 1];
            let dn = state(nd, finals[i + 1].0, u);
            loss_parts(node, &st, nd, &dn, run.friction)
        } else {
            (0.0, 0.0, 0.0)
        };
        let p = &st.p;
        let subs = [p.lob, p.channel, p.rob];
        let split = |f: &dyn Fn(usize) -> f64| [f(0), f(1), f(2)];
        let v_of = |k: usize| if subs[k].area > 0.0 { st.qs[k] / subs[k].area } else { 0.0 };
        nodes.push(NodeResult {
            station: node.station,
            q: node.q,
            ws,
            depth: ws - node.min_elevation(),
            min_elevation: node.min_elevation(),
            critical_ws: wsc[i],
            egl: node.min_elevation() + energy_of(p, node.q, u),
            velocity: velocity(p, node.q),
            alpha: p.alpha,
            froude: froude_of(p, node.q, u),
            friction_slope: friction_slope(p, node.q),
            area: p.area,
            top_width: p.top_width,
            conveyance: p.conveyance,
            supercritical: ws < wsc[i] - 1e-9,
            defaulted_to_critical: defaulted,
            extended: p.extended,
            head_loss: fl + cl,
            friction_loss: fl,
            ce_loss: cl,
            reach_length: len,
            velocity_head: st.hv,
            q_split: st.qs,
            area_split: split(&|k| subs[k].area),
            velocity_split: split(&v_of),
            top_width_split: split(&|k| subs[k].top_width),
            critical_count: crit[i].depths.len(),
        });
    }
    Ok(SteadyResult { nodes, jumps, jump_at })
}
