// SPDX-License-Identifier: GPL-3.0-or-later
//! Pipe network hydraulics (H4): flows accumulated downstream, Manning
//! capacity full and partly full, normal and critical depth, velocity and
//! Froude, the HGL/EGL computed upstream from the outfall tailwater with
//! friction and structure losses, rule checks, and design (sizing).
//!
//! Not from Road. The method:
//! - **Flows**: each structure's direct inflow (plus a hook, `extra`, for
//!   H5's runoff), summed down the tree. A pipe carries everything that
//!   reaches its upstream structure.
//! - **In a pipe** the energy equation is stepped upstream from the
//!   downstream end (8–100 steps): H = z + y + V²/2g, H_up = H_dn +
//!   avg(Sf)·dx, Sf = (Q n / (A R^(2/3)))². While H is below the full-pipe
//!   energy the pipe flows partly full (open channel, subcritical branch);
//!   above it, it is surcharged (pressure flow, full-pipe Sf, HGL = H −
//!   V_full²/2g above the crown). Where the energy falls to critical (a
//!   steep pipe, or a free drop at the outlet) the depth is critical depth
//!   and the step goes on from there; a steep pipe therefore carries
//!   critical depth to its upstream end (the supercritical profile itself
//!   is not traced, which puts the HGL at or above the real one).
//! - **Downstream end**: the water level at the downstream structure, or
//!   critical depth when that is lower (a free drop).
//! - **Outfalls**: a free outfall gives no level (critical depth at the
//!   pipe end), `Normal` the outlet pipe's normal depth (full when it has
//!   none), `KnownWs` the given elevation.
//! - **Structures** (HEC-22 / K-method): the structure's energy level is
//!   EGL at the outlet pipe's upstream end + K·V²/2g, V the outlet's
//!   velocity there. The structure is a pool (velocity head ~0), so its
//!   water level (HGL) is that energy level. Each inlet pipe's downstream
//!   HGL is max(that level, its own critical depth), so its EGL there is
//!   never below the structure's. An EGL that still rises across a
//!   structure (a real anomaly) is flagged and clamped to the inlet EGL.

use serde::{Deserialize, Serialize};

use super::pipenet::*;

fn g() -> f64 {
    super::Units::si().g
}

/// Flow area and hydraulic radius at depth `y` (full above the crown).
fn area_radius(shape: &PipeShape, y: f64) -> (f64, f64) {
    let (a, p, _) = shape.geometry(y);
    (a, if p > 0.0 { a / p } else { 0.0 })
}

/// Manning discharge at depth `y` (partly full below the crown, full at
/// or above it) on slope `s`.
pub fn q_at(shape: &PipeShape, n: f64, s: f64, y: f64) -> f64 {
    if s <= 0.0 || y <= 0.0 {
        return 0.0;
    }
    let (a, r) = area_radius(shape, y);
    a * r.powf(2.0 / 3.0) * s.sqrt() / n
}

/// Full-pipe Manning capacity.
pub fn q_full(shape: &PipeShape, n: f64, s: f64) -> f64 {
    q_at(shape, n, s, shape.rise())
}

/// The largest open-channel discharge (a circle peaks near 0.938 D).
pub fn q_max_open(shape: &PipeShape, n: f64, s: f64) -> f64 {
    let h = shape.rise();
    (1..=400).map(|k| q_at(shape, n, s, h * k as f64 / 400.0 * (1.0 - 1e-9))).fold(0.0, f64::max)
}

/// The lowest normal depth for `q` partly full; `None` when the pipe
/// cannot carry it with a free surface (or the slope is not downhill).
pub fn normal_depth(shape: &PipeShape, n: f64, s: f64, q: f64) -> Option<f64> {
    if q <= 0.0 {
        return Some(0.0);
    }
    if s <= 0.0 {
        return None;
    }
    let h = shape.rise() * (1.0 - 1e-9);
    let steps = 400;
    let mut prev = 0.0;
    for k in 1..=steps {
        let y = h * k as f64 / steps as f64;
        if q_at(shape, n, s, y) >= q {
            let (mut lo, mut hi) = (prev, y);
            for _ in 0..80 {
                let mid = 0.5 * (lo + hi);
                if q_at(shape, n, s, mid) >= q { hi = mid } else { lo = mid }
            }
            return Some(0.5 * (lo + hi));
        }
        prev = y;
    }
    None
}

/// Critical depth (Q²T = gA³) below the crown; the rise when the flow is
/// still subcritical full (a box with a large flow).
pub fn critical_depth(shape: &PipeShape, q: f64) -> f64 {
    let h = shape.rise();
    if q <= 0.0 {
        return 0.0;
    }
    let f = |y: f64| {
        let (a, _, t) = shape.geometry(y);
        q * q * t / (g() * a * a * a) - 1.0
    };
    let (mut lo, mut hi) = (h * 1e-7, h * (1.0 - 1e-9));
    if f(hi) > 0.0 {
        return h;
    }
    if f(lo) <= 0.0 {
        return lo;
    }
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if f(mid) > 0.0 { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// Velocity at normal depth, or full when there is none.
pub fn design_velocity(shape: &PipeShape, n: f64, s: f64, q: f64) -> f64 {
    if q <= 0.0 {
        return 0.0;
    }
    let y = normal_depth(shape, n, s, q).unwrap_or(shape.rise());
    q / shape.geometry(y).0
}

/// The water at both ends of one pipe.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PipeFlow {
    pub h_up: f64,
    pub h_dn: f64,
    pub v_up: f64,
    pub v_dn: f64,
    /// Some step flowed full (pressure flow).
    pub pressurised: bool,
    /// The upstream end is at critical depth.
    pub critical_up: bool,
}

impl PipeFlow {
    pub fn egl_up(&self) -> f64 {
        self.h_up + self.v_up * self.v_up / (2.0 * g())
    }
    pub fn egl_dn(&self) -> f64 {
        self.h_dn + self.v_dn * self.v_dn / (2.0 * g())
    }
}

struct Stepper<'a> {
    shape: &'a PipeShape,
    n: f64,
    q: f64,
    yc: f64,
}

impl Stepper<'_> {
    fn area(&self, h: f64, z: f64) -> (f64, f64) {
        area_radius(self.shape, (h - z).max(self.shape.rise() * 1e-9))
    }
    fn velocity(&self, h: f64, z: f64) -> f64 {
        self.q / self.area(h, z).0
    }
    fn energy(&self, h: f64, z: f64) -> f64 {
        let v = self.velocity(h, z);
        h + v * v / (2.0 * g())
    }
    fn sf(&self, h: f64, z: f64) -> f64 {
        let (a, r) = self.area(h, z);
        (self.q * self.n / (a * r.powf(2.0 / 3.0))).powi(2)
    }
    /// The level with energy `e` at invert `z` on the subcritical branch:
    /// (h, at critical, pressurised).
    fn solve(&self, e: f64, z: f64) -> (f64, bool, bool) {
        let d = self.shape.rise();
        let (af, _) = self.shape.full();
        let vf = self.q / af;
        let e_full = z + d + vf * vf / (2.0 * g());
        if e >= e_full {
            return (e - vf * vf / (2.0 * g()), false, true);
        }
        let yc = self.yc.min(d);
        if e <= self.energy(z + yc, z) {
            return (z + yc, true, false);
        }
        let (mut lo, mut hi) = (yc, d);
        for _ in 0..80 {
            let mid = 0.5 * (lo + hi);
            if self.energy(z + mid, z) < e { lo = mid } else { hi = mid }
        }
        (z + 0.5 * (lo + hi), false, false)
    }
}

/// Step the energy equation up one pipe from the downstream level `tail`
/// (`None`: free; critical depth when the level is lower).
pub fn pipe_flow(shape: &PipeShape, n: f64, len: f64, inv_up: f64, inv_dn: f64, q: f64, tail: Option<f64>) -> PipeFlow {
    let d = shape.rise();
    if q <= 1e-12 {
        let h_dn = tail.unwrap_or(inv_dn).max(inv_dn);
        let h_up = h_dn.max(inv_up);
        return PipeFlow { h_up, h_dn, v_up: 0.0, v_dn: 0.0, pressurised: h_dn > inv_dn + d || h_up > inv_up + d, critical_up: false };
    }
    let st = Stepper { shape, n, q, yc: critical_depth(shape, q) };
    let len = len.max(1e-3);
    let steps = ((len / 2.0).ceil() as usize).clamp(8, 100);
    let dx = len / steps as f64;
    let z = |x: f64| inv_dn + (inv_up - inv_dn) * x / len;
    let mut h = tail.map_or(inv_dn + st.yc.min(d), |t| t.max(inv_dn + st.yc.min(d)));
    let mut pressurised = h > inv_dn + d + 1e-9;
    let h_dn = h;
    let v_dn = st.velocity(h, inv_dn);
    let mut e = st.energy(h, inv_dn);
    let mut sf = st.sf(h, inv_dn);
    let mut critical = false;
    for k in 1..=steps {
        let zk = z(k as f64 * dx);
        let mut sf_up = sf;
        let mut state = (h, false, false);
        for _ in 0..40 {
            let target = e + 0.5 * (sf + sf_up) * dx;
            state = st.solve(target, zk);
            let next = st.sf(state.0, zk);
            let done = (next - sf_up).abs() <= 1e-12 + 1e-9 * next.abs();
            sf_up = next;
            if done {
                break;
            }
        }
        h = state.0;
        critical = state.1;
        pressurised |= state.2;
        e = st.energy(h, zk);
        sf = sf_up;
    }
    PipeFlow { h_up: h, h_dn, v_up: st.velocity(h, inv_up), v_dn, pressurised, critical_up: critical }
}

// ── Results ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipeResult {
    pub id: String,
    pub from: String,
    pub to: String,
    pub size: String,
    pub rise: f64,
    pub span: f64,
    pub material: String,
    pub n: f64,
    pub length: f64,
    pub slope: f64,
    pub inv_up: f64,
    pub inv_dn: f64,
    pub cover_up: f64,
    pub cover_dn: f64,
    pub q: f64,
    pub q_full: f64,
    /// Q / Qfull.
    pub q_ratio: Option<f64>,
    pub normal_depth: Option<f64>,
    pub critical_depth: f64,
    /// Normal depth / rise.
    pub fill: Option<f64>,
    /// At normal depth (full when there is none).
    pub velocity: f64,
    pub v_full: f64,
    pub froude: Option<f64>,
    pub depth_up: f64,
    pub depth_dn: f64,
    pub hgl_up: f64,
    pub hgl_dn: f64,
    pub egl_up: f64,
    pub egl_dn: f64,
    pub surcharged: bool,
    /// Surcharged only by the outfall tailwater backing up (not with a
    /// free outfall).
    #[serde(default)]
    pub backwater: bool,
    pub flags: Vec<String>,
    /// Nominal size (m): the catalog part's, else the inside rise (U1).
    #[serde(default)]
    pub nominal: f64,
    /// Outside height (the outside diameter of a circular pipe), m; the
    /// rise when the pipe has no catalog part (U1).
    #[serde(default)]
    pub outside: f64,
    #[serde(default)]
    pub wall: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StructResult {
    pub id: String,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub rim: f64,
    /// Lowest inlet invert.
    pub inv_in: Option<f64>,
    pub inv_out: Option<f64>,
    /// Floor: lowest invert less the sump.
    pub bottom: Option<f64>,
    /// Rim to floor.
    pub depth: Option<f64>,
    pub q: f64,
    pub hgl: Option<f64>,
    pub egl: Option<f64>,
    pub loss: f64,
    pub k: f64,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Violation {
    /// `pipe` or `structure`.
    pub object: String,
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NetResults {
    pub network: String,
    /// Storm or sanitary (U1; results before U1 read as storm).
    pub kind: NetKind,
    pub date: String,
    pub inputs_hash: String,
    pub design: bool,
    pub surface: String,
    pub alignment: String,
    pub tailwater: String,
    pub pipes: Vec<PipeResult>,
    pub structures: Vec<StructResult>,
    pub violations: Vec<Violation>,
    pub warnings: Vec<String>,
    /// The storm sewer design table (rational method, H5).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub storm: Vec<super::rational::StormRow>,
    /// The rational setup used, as text (return period, IDF, inlet time).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub rational: String,
    /// The sanitary design table (U1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sanitary: Vec<super::sanitary::SanitaryRow>,
    /// The sanitary setup used, as text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sanitary_setup: String,
    /// A water network's run (U2): nodes, links, fire flow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water: Option<super::waternet::WaterResults>,
}

impl NetResults {
    pub fn pipe(&self, id: &str) -> Option<&PipeResult> {
        self.pipes.iter().find(|p| p.id.eq_ignore_ascii_case(id))
    }
    pub fn structure(&self, id: &str) -> Option<&StructResult> {
        self.structures.iter().find(|s| s.id.eq_ignore_ascii_case(id))
    }
}

/// Flow in each pipe and total flow through each structure. `extra` adds
/// to each structure's direct inflow (H5: runoff from its catchments).
pub fn flows(net: &PipeNetwork, extra: &dyn Fn(&Structure) -> f64) -> Result<(Vec<f64>, Vec<f64>), String> {
    let order = net.order()?;
    let base: Vec<f64> = net.structures.iter().map(|s| s.inflow + extra(s)).collect();
    let mut qp = vec![0.0; net.pipes.len()];
    for i in order {
        let (a, _) = net.ends(i).ok_or("a pipe names a missing structure")?;
        qp[i] = base[a] + net.inlets(a).iter().map(|&k| qp[k]).sum::<f64>();
    }
    let qs = (0..net.structures.len()).map(|s| base[s] + net.inlets(s).iter().map(|&k| qp[k]).sum::<f64>()).collect();
    Ok((qp, qs))
}

/// The flows the network is analysed and designed with: the rational
/// method's (each pipe's storm sewer table Q) when the network has a
/// rational setup, else the direct inflows summed down the tree.
pub fn network_flows(net: &PipeNetwork) -> Result<(Vec<f64>, Vec<f64>), String> {
    let mut qp = vec![0.0; net.pipes.len()];
    if net.sanitary.is_some() {
        // Sanitary loads (U1): each pipe's design flow.
        for r in super::sanitary::sanitary_table(net)? {
            if let Some(i) = net.pipe_index(&r.pipe) {
                qp[i] = r.q_design / 1000.0;
            }
        }
    } else if net.rational.is_none() {
        return flows(net, &|_| 0.0);
    } else {
        for r in &super::rational::storm_table(net)? {
            if let Some(i) = net.pipe_index(&r.pipe) {
                qp[i] = r.q;
            }
        }
    }
    let qs = (0..net.structures.len())
        .map(|s| match net.outlet(s) {
            Some(o) => qp[o],
            None => net.structures[s].inflow + net.inlets(s).iter().map(|&k| qp[k]).sum::<f64>(),
        })
        .collect();
    Ok((qp, qs))
}

fn pct(s: f64) -> String {
    format!("{:.2}%", s * 100.0)
}

/// The EGL check at a structure: `Some((rise, inlet EGL))` when the
/// structure's EGL `e` is above the highest inlet EGL `e_in`.
pub fn egl_rise(e: Option<f64>, e_in: Option<f64>) -> Option<(f64, f64)> {
    match (e, e_in) {
        (Some(e), Some(ei)) if e > ei + 1e-6 => Some((e - ei, ei)),
        _ => None,
    }
}

/// The water through the network: each pipe's flow and each structure's
/// level, energy and loss.
struct Hgl {
    flow: Vec<PipeFlow>,
    h_s: Vec<Option<f64>>,
    e_s: Vec<Option<f64>>,
    loss_s: Vec<f64>,
}

/// Step the HGL/EGL up the network from the outfalls under `tw`.
fn hgl(net: &PipeNetwork, order: &[usize], qp: &[f64], tw: Tailwater) -> Result<Hgl, String> {
    let ns = net.structures.len();
    let mut h_s: Vec<Option<f64>> = vec![None; ns];
    let mut e_s: Vec<Option<f64>> = vec![None; ns];
    let mut loss_s = vec![0.0; ns];
    let mut flow: Vec<Option<PipeFlow>> = vec![None; net.pipes.len()];
    let gg = 2.0 * g();
    for &i in order.iter().rev() {
        let (a, b) = net.ends(i).ok_or("a pipe names a missing structure")?;
        let p = &net.pipes[i];
        let s = net.slope(i);
        let tail = if net.outlet(b).is_some() {
            h_s[b]
        } else {
            match tw {
                Tailwater::Free => None,
                Tailwater::KnownWs { ws } => Some(ws),
                Tailwater::Normal => Some(p.inv_end + normal_depth(&p.shape, p.n, s, qp[i]).unwrap_or(p.shape.rise())),
            }
        };
        let f = pipe_flow(&p.shape, p.n, net.length(i), p.inv_start, p.inv_end, qp[i], tail);
        let k = net.structures[a].loss.k();
        let loss = k * f.v_up * f.v_up / gg;
        // HEC-22: the structure's energy level is the outlet's EGL plus
        // the structure loss; the water in the structure is a pool (its
        // velocity head is ~0), so its level is that energy level. The
        // inlet pipes end in that pool: their downstream HGL is
        // max(pool level, their own critical depth), so their EGL there is
        // at or above the structure's and the EGL never rises.
        h_s[a] = Some(f.egl_up() + loss);
        e_s[a] = Some(f.egl_up() + loss);
        loss_s[a] = loss;
        flow[i] = Some(f);
    }
    // Outfalls and other ends: the highest level of the pipes coming in.
    for s in 0..ns {
        if net.outlet(s).is_none() {
            let ins = net.inlets(s);
            h_s[s] = ins.iter().filter_map(|&k| flow[k].map(|f| f.h_dn)).reduce(f64::max);
            e_s[s] = ins.iter().filter_map(|&k| flow[k].map(|f| f.egl_dn())).reduce(f64::max);
            if let (Tailwater::KnownWs { ws }, false) = (tw, ins.is_empty()) {
                h_s[s] = h_s[s].map(|h| h.max(ws));
            }
        }
    }
    let flow = flow.into_iter().collect::<Option<Vec<_>>>().ok_or("a pipe is not in the flow order")?;
    Ok(Hgl { flow, h_s, e_s, loss_s })
}

fn is_surcharged(net: &PipeNetwork, i: usize, f: &PipeFlow) -> bool {
    let p = &net.pipes[i];
    let rise = p.shape.rise();
    f.h_up > p.inv_start + rise + 1e-6 || f.h_dn > p.inv_end + rise + 1e-6
}

/// The outfall structure pipe `i` drains to, following the outlets down.
fn outfall_of(net: &PipeNetwork, i: usize) -> Option<usize> {
    let mut b = net.ends(i)?.1;
    for _ in 0..=net.pipes.len() {
        match net.outlet(b) {
            Some(o) => b = net.ends(o)?.1,
            None => return Some(b),
        }
    }
    None
}

/// Analyse network `name` as it stands (`hash`: its inputs' hash).
///
/// A pipe surcharged only because the outfall tailwater backs up into it
/// (it would not be with a free outfall) is flagged "surcharged by
/// backwater from <outfall>"; DESIGN does not upsize for it.
pub fn analyse(name: &str, net: &PipeNetwork, hash: &str) -> Result<NetResults, String> {
    net.check()?;
    pressure_refused(net)?;
    let order = net.order()?;
    let (qp, qs) = network_flows(net)?;
    let r = &net.rules;
    let Hgl { flow, h_s, mut e_s, loss_s } = hgl(net, &order, &qp, net.tailwater)?;
    let free = if net.tailwater == Tailwater::Free { None } else { Some(hgl(net, &order, &qp, Tailwater::Free)?.flow) };
    let mut out = NetResults {
        network: name.into(),
        kind: net.kind,
        date: crate::report::today(),
        inputs_hash: hash.into(),
        surface: net.surface.clone(),
        alignment: net.alignment.clone(),
        tailwater: net.tailwater.label(),
        ..Default::default()
    };
    if let Some(r) = &net.rational {
        out.storm = super::rational::storm_table(net)?;
        out.rational = format!("rational method, {}, inlet time {} min{}", r.curve.text(), r.inlet_time, if r.source.is_empty() { String::new() } else { format!(" ({})", r.source) });
    }
    if let Some(s) = &net.sanitary {
        out.sanitary = super::sanitary::sanitary_table(net)?;
        out.sanitary_setup = s.text();
    }
    for (i, p) in net.pipes.iter().enumerate() {
        let (a, b) = net.ends(i).expect("checked");
        let (sa, sb) = (&net.structures[a], &net.structures[b]);
        let rise = p.shape.rise();
        let top = rise + p.wall_t();
        let min_slope = net.min_slope_for(i);
        let s = net.slope(i);
        let q = qp[i];
        let qf = q_full(&p.shape, p.n, s);
        let yn = normal_depth(&p.shape, p.n, s, q);
        let yc = critical_depth(&p.shape, q);
        let v = design_velocity(&p.shape, p.n, s, q);
        let (af, _) = p.shape.full();
        let froude = yn.filter(|y| *y > 0.0).map(|y| {
            let (aa, _, t) = p.shape.geometry(y);
            if t > 0.0 { (q / aa) / (g() * aa / t).sqrt() } else { 0.0 }
        });
        let f = flow[i];
        // Cover to the outside of the pipe (U1: the wall counts).
        let (cover_up, cover_dn) = (sa.rim - (p.inv_start + top), sb.rim - (p.inv_end + top));
        let surcharged = is_surcharged(net, i, &f);
        let backwater = surcharged && free.as_ref().is_some_and(|fr| !is_surcharged(net, i, &fr[i]));
        let mut flags = Vec::new();
        if s <= 0.0 {
            flags.push(format!("adverse or flat slope ({})", pct(s)));
        } else if s < min_slope - 1e-9 {
            flags.push(format!("slope {} under the minimum {}", pct(s), pct(min_slope)));
        }
        if r.min_diameter > 0.0 && p.nominal_size() < r.min_diameter - 1e-9 && matches!(p.shape, PipeShape::Circular { .. }) {
            flags.push(format!("{} under the least diameter {:.0} mm", p.size_label(), r.min_diameter * 1000.0));
        }
        if s > r.max_slope + 1e-9 {
            flags.push(format!("slope {} over the maximum {}", pct(s), pct(r.max_slope)));
        }
        for (c, end) in [(cover_up, "upstream"), (cover_dn, "downstream")] {
            if c < r.min_cover - 1e-3 {
                flags.push(format!("cover {c:.2} m at the {end} end under the minimum {:.2} m", r.min_cover));
            } else if c > r.max_cover + 1e-3 {
                flags.push(format!("cover {c:.2} m at the {end} end over the maximum {:.2} m", r.max_cover));
            }
        }
        let cl = net.centre_length(i);
        if cl > r.max_length + 1e-6 {
            flags.push(format!("length {cl:.1} m over the maximum {:.1} m", r.max_length));
        }
        if q > 0.0 && q > qf * (1.0 + 1e-9) {
            flags.push(format!("over capacity: Q/Qfull {:.2}", if qf > 0.0 { q / qf } else { f64::INFINITY }));
        }
        if let Some(y) = yn.filter(|y| *y > r.max_fill * rise + 1e-9) {
            flags.push(format!("flows {:.0}% full (rule {:.0}%)", 100.0 * y / rise, 100.0 * r.max_fill));
        }
        if backwater {
            let at = outfall_of(net, i).map_or_else(|| "the outfall".to_string(), |o| net.structures[o].id.clone());
            flags.push(format!("surcharged by backwater from {at} (tailwater {})", net.tailwater.label()));
        } else if surcharged {
            flags.push("surcharged: HGL above the crown".into());
        }
        if q > 0.0 && v < r.min_velocity - 1e-9 {
            flags.push(format!("velocity {v:.2} m/s under the minimum {:.2}", r.min_velocity));
        }
        if v > r.max_velocity + 1e-9 {
            flags.push(format!("velocity {v:.2} m/s over the maximum {:.2}", r.max_velocity));
        }
        if let Some(k) = net.inlets(a).into_iter().find(|&k| net.pipes[k].shape.rise() > rise + 1e-9) {
            flags.push(format!("smaller than upstream pipe {}", net.pipes[k].id));
        }
        out.pipes.push(PipeResult {
            id: p.id.clone(),
            from: p.from.clone(),
            to: p.to.clone(),
            size: p.size_label(),
            nominal: p.nominal_size(),
            outside: p.outside_rise(),
            wall: p.wall_t(),
            rise,
            span: p.shape.span(),
            material: p.material.clone(),
            n: p.n,
            length: net.length(i),
            slope: s,
            inv_up: p.inv_start,
            inv_dn: p.inv_end,
            cover_up,
            cover_dn,
            q,
            q_full: qf,
            q_ratio: (qf > 0.0).then(|| q / qf),
            normal_depth: yn,
            critical_depth: yc,
            fill: yn.map(|y| y / rise),
            velocity: v,
            v_full: q / af,
            froude,
            depth_up: f.h_up - p.inv_start,
            depth_dn: f.h_dn - p.inv_end,
            hgl_up: f.h_up,
            hgl_dn: f.h_dn,
            egl_up: f.egl_up(),
            egl_dn: f.egl_dn(),
            surcharged,
            backwater,
            flags,
        });
    }
    for (k, s) in net.structures.iter().enumerate() {
        let ins = net.inlets(k);
        let inv_in = ins.iter().map(|&i| net.pipes[i].inv_end).reduce(f64::min);
        let inv_out = net.outlet(k).map(|i| net.pipes[i].inv_start);
        let bottom = net.bottom(k);
        let mut flags = Vec::new();
        if let Some(h) = h_s[k] {
            if h > s.rim + 1e-6 {
                flags.push(format!("flooding: HGL {:.2} m above the rim", h - s.rim));
            } else if h > s.rim - r.freeboard + 1e-6 {
                flags.push(format!("HGL within the {:.2} m freeboard ({:.2} m below the rim)", r.freeboard, s.rim - h));
            }
        }
        // The EGL never rises in the flow direction across a structure.
        // With the pool convention above it cannot for a normal network;
        // the check stays as a guard for real anomalies (a level forced
        // above the inlets, numerical trouble).
        let e_in = ins.iter().map(|&i| flow[i].egl_dn()).reduce(f64::max);
        if inv_out.is_some() {
            if let Some((rise, clamped)) = egl_rise(e_s[k], e_in) {
                flags.push(format!("EGL rises {rise:.3} m across the structure in the flow direction: clamped to the inlet EGL"));
                e_s[k] = Some(clamped);
            }
        }
        if let Some(o) = inv_out {
            for &i in &ins {
                if o > net.pipes[i].inv_end + 1e-6 {
                    flags.push(format!("outlet invert above inlet {}'s", net.pipes[i].id));
                }
            }
        }
        out.structures.push(StructResult {
            id: s.id.clone(),
            kind: s.kind.label().into(),
            x: s.x,
            y: s.y,
            rim: s.rim,
            inv_in,
            inv_out,
            bottom,
            depth: bottom.map(|b| s.rim - b),
            q: qs[k],
            hgl: h_s[k],
            egl: e_s[k],
            loss: loss_s[k],
            k: s.loss.k(),
            flags,
        });
    }
    for p in &out.pipes {
        out.violations.extend(p.flags.iter().map(|t| Violation { object: "pipe".into(), id: p.id.clone(), text: t.clone() }));
    }
    for s in &out.structures {
        out.violations.extend(s.flags.iter().map(|t| Violation { object: "structure".into(), id: s.id.clone(), text: t.clone() }));
    }
    for s in net.structures.iter().filter(|s| !s.kind.is_end()) {
        let k = net.struct_index(&s.id).expect("own id");
        if net.outlet(k).is_none() && !net.inlets(k).is_empty() {
            out.warnings.push(format!("{} ({}) has no outlet pipe: it is taken as an outfall", s.id, s.kind.label()));
        }
    }
    Ok(out)
}

/// A water (pressure) network has no gravity analysis (U2 computes it).
fn pressure_refused(net: &PipeNetwork) -> Result<(), String> {
    if net.kind.gravity() {
        Ok(())
    } else {
        Err("a water network is a pressure network: its analysis and design come with U2 (pressure networks); its parts and drawing work now".into())
    }
}

/// The sizes pipe `i` may take: (nominal, inside, wall) ascending (see
/// [`PartsList::steps`]); none below the rules' least diameter.
fn steps_of(net: &PipeNetwork, i: usize) -> Vec<(f64, f64, Option<f64>)> {
    net.parts.steps(&net.pipes[i].material, net.rules.min_diameter)
}

/// Pipe `i` in size `st` (nominal, inside, wall).
fn set_step(net: &mut PipeNetwork, i: usize, st: (f64, f64, Option<f64>)) {
    let p = &mut net.pipes[i];
    p.shape = PipeShape::Circular { d: st.1 };
    p.nominal = st.2.map(|_| st.0);
    p.wall = st.2;
}

/// The least slope at which `q` runs at `v` in pipe `i` (its size and n),
/// up to `s_max`; `None` when even `s_max` is too slow.
fn slope_for_velocity(net: &PipeNetwork, i: usize, q: f64, v: f64, s_max: f64) -> Option<f64> {
    let p = &net.pipes[i];
    let at = |s: f64| design_velocity(&p.shape, p.n, s, q);
    if at(s_max) < v - 1e-9 {
        return None;
    }
    let (mut lo, mut hi) = (1e-7_f64, s_max);
    for _ in 0..80 {
        let mid = (lo * hi).sqrt();
        if at(mid) >= v { hi = mid } else { lo = mid }
    }
    Some(hi)
}

/// Size each pipe (smallest size its material may take carrying its flow
/// at no more than the fill rule with velocity in range, never smaller
/// than a pipe upstream) and lay its inverts by the rules, downstream;
/// then analyse the HGL and upsize until no pipe surcharges with a free
/// outfall ([`relieve_surcharge`]). Pipes with a fixed size or a box shape
/// keep their size. A sanitary network takes the smallest size within the
/// fill rule and, where that runs under the self-cleansing velocity,
/// steepens the pipe to it (`Pipe::min_slope`) instead of upsizing, which
/// would slow it. Notes for what could not meet the rules.
pub fn design(net: &mut PipeNetwork, ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<Vec<String>, String> {
    pressure_refused(net)?;
    let order = net.order()?;
    let rational = net.rational.is_some() && net.sanitary.is_none();
    let sanitary = net.kind == NetKind::Sanitary;
    for p in net.pipes.iter_mut().filter(|p| !p.locked) {
        p.min_slope = None;
    }
    let (mut qp, _) = network_flows(net)?;
    if (0..net.pipes.len()).any(|i| !net.pipes[i].fixed_size && matches!(net.pipes[i].shape, PipeShape::Circular { .. }) && steps_of(net, i).is_empty()) {
        return Err("The parts list has no pipe sizes for a pipe's material (at or above the least diameter)".into());
    }
    let r = net.rules.clone();
    let mut notes = Vec::new();
    for i in order.clone() {
        let locked = net.pipes[i].locked;
        if net.pipes[i].fixed_size || matches!(net.pipes[i].shape, PipeShape::Box { .. }) {
            if !locked {
                lay_pipe(net, i, ground);
            }
            continue;
        }
        let (a, _) = net.ends(i).ok_or("a pipe names a missing structure")?;
        let min_d = net.inlets(a).iter().map(|&k| net.pipes[k].shape.rise()).fold(0.0, f64::max);
        let steps = steps_of(net, i);
        let mut cands: Vec<(f64, f64, Option<f64>)> = steps.iter().copied().filter(|s| s.1 >= min_d - 1e-9).collect();
        if cands.is_empty() {
            cands.push(steps.last().copied().filter(|s| s.1 >= min_d - 1e-9).unwrap_or((min_d, min_d, None)));
        }
        if rational {
            // The pipes above are sized: their travel times are final.
            qp = network_flows(net)?.0;
        }
        let q = qp[i];
        let (mut fill_ok, mut all_ok) = (None, None);
        for &st in &cands {
            set_step(net, i, st);
            if !locked {
                lay_pipe(net, i, ground);
            }
            let s = net.slope(i);
            let p = &net.pipes[i];
            let d = st.1;
            let fits = q <= 0.0 || normal_depth(&p.shape, p.n, s, q).is_some_and(|y| y <= r.max_fill * d + 1e-9);
            let v = design_velocity(&p.shape, p.n, s, q);
            let v_ok = q <= 0.0 || (v >= r.min_velocity - 1e-9 && v <= r.max_velocity + 1e-9);
            if fits && fill_ok.is_none() {
                fill_ok = Some(st);
            }
            if fits && (v_ok || sanitary) {
                all_ok = Some(st);
                break;
            }
        }
        let id = net.pipes[i].id.clone();
        let st = match (all_ok, fill_ok) {
            (Some(st), _) => st,
            (None, Some(st)) => {
                notes.push(format!("{id}: no standard size keeps the velocity in range; {:.0} mm carries the flow", st.0 * 1000.0));
                st
            }
            (None, None) => {
                let st = *cands.last().expect("one at least");
                notes.push(format!("{id}: even {:.0} mm does not carry {q:.3} m³/s within the {:.0}% fill rule", st.0 * 1000.0, r.max_fill * 100.0));
                st
            }
        };
        set_step(net, i, st);
        if !locked {
            lay_pipe(net, i, ground);
        }
        if sanitary && q > 0.0 && !locked {
            let p = &net.pipes[i];
            let s = net.slope(i);
            if design_velocity(&p.shape, p.n, s, q) < r.min_velocity - 1e-9 {
                match slope_for_velocity(net, i, q, r.min_velocity, r.max_slope) {
                    Some(sv) => {
                        net.pipes[i].min_slope = Some(sv);
                        lay_pipe(net, i, ground);
                        notes.push(format!("{id}: steepened to {:.2}% for the self-cleansing velocity {:.2} m/s", net.slope(i) * 100.0, r.min_velocity));
                    }
                    None => notes.push(format!("{id}: even the maximum slope {:.2}% does not reach {:.2} m/s at {:.2} l/s", r.max_slope * 100.0, r.min_velocity, q * 1000.0)),
                }
            }
        }
    }
    notes.extend(relieve_surcharge(net, &order, ground)?);
    Ok(notes)
}

/// DESIGN's second stage: analyse the HGL with a free outfall and upsize
/// whatever surcharges a pipe, until no pipe is surcharged or the culprit
/// is at the largest size (or fixed). A pipe surcharged on its own (its
/// friction or capacity: pressurised even into a free drop) gets the next
/// size; one surcharged by the pool at its downstream structure gets that
/// structure's outlet pipe upsized (crowns match, so a bigger inlet would
/// not rise above the pool; a bigger outlet runs slower and shallower and
/// lowers it). Sizes are kept from shrinking downstream and the inverts
/// relaid after each round. The outfall tailwater is left out on purpose:
/// backwater from it is flagged by the analysis, not designed away.
fn relieve_surcharge(net: &mut PipeNetwork, order: &[usize], ground: &dyn Fn(f64, f64) -> Option<f64>) -> Result<Vec<String>, String> {
    let sizable = |net: &PipeNetwork, i: usize| !net.pipes[i].fixed_size && matches!(net.pipes[i].shape, PipeShape::Circular { .. });
    let next = |net: &PipeNetwork, i: usize| {
        let d = net.pipes[i].shape.rise();
        steps_of(net, i).into_iter().find(|s| s.1 > d + 1e-9)
    };
    let most = net.pipes.iter().enumerate().map(|(i, _)| steps_of(net, i).len()).max().unwrap_or(1).max(1);
    let mut stuck: Vec<String> = Vec::new();
    for _round in 0..(4 * most * net.pipes.len().max(1)).min(400) {
        let qp = network_flows(net)?.0;
        let h = hgl(net, order, &qp, Tailwater::Free)?;
        let mut bump = vec![false; net.pipes.len()];
        stuck.clear();
        let surcharged: Vec<bool> = (0..net.pipes.len()).map(|i| is_surcharged(net, i, &h.flow[i])).collect();
        for &i in order {
            if !surcharged[i] {
                continue;
            }
            let p = &net.pipes[i];
            let own = pipe_flow(&p.shape, p.n, net.length(i), p.inv_start, p.inv_end, qp[i], None).pressurised;
            let culprit = if own { Some(i) } else { net.ends(i).and_then(|(_, b)| net.outlet(b)) }.unwrap_or(i);
            // The outlet pipe is itself surcharged: the pool here is
            // backwater from further down, which its own culprit's upsizing
            // lowers this round. Growing it too would overshoot (two sizes
            // where one downstream does): wait for the next round.
            if culprit != i && surcharged[culprit] {
                continue;
            }
            if sizable(net, culprit) && next(net, culprit).is_some() {
                bump[culprit] = true;
            } else {
                let c = &net.pipes[culprit];
                stuck.push(if culprit == i {
                    format!("{}: surcharged even at {} (no larger size it may take)", c.id, c.size_label())
                } else {
                    format!("{}: surcharged by the structure at its outlet; {} is at {} and cannot grow", net.pipes[i].id, c.id, c.size_label())
                });
            }
        }
        if !bump.contains(&true) {
            break;
        }
        for (i, b) in bump.iter().enumerate() {
            if *b {
                let st = next(net, i).expect("checked");
                set_step(net, i, st);
            }
        }
        // Never smaller than a pipe upstream, then lay again downstream.
        for &i in order {
            if let Some((a, _)) = net.ends(i) {
                let min_d = net.inlets(a).iter().map(|&k| net.pipes[k].shape.rise()).fold(0.0, f64::max);
                if sizable(net, i) && net.pipes[i].shape.rise() < min_d - 1e-9 {
                    let st = steps_of(net, i).into_iter().find(|s| s.1 >= min_d - 1e-9).unwrap_or((min_d, min_d, None));
                    set_step(net, i, st);
                }
            }
            if !net.pipes[i].locked {
                lay_pipe(net, i, ground);
            }
        }
    }
    Ok(stuck)
}
