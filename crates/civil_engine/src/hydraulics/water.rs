// SPDX-License-Identifier: GPL-3.0-or-later
//! Pressure network hydraulics (U2), EPANET-style: the gradient method of
//! Todini and Pilati (1988) for steady state, head loss by Hazen-Williams
//! or Darcy-Weisbach (Swamee-Jain friction factor), minor losses K·V²/2g,
//! fixed-head nodes (reservoirs, tanks at their level), pumps as head
//! curves, closed links, check valves and pressure reducing valves.
//!
//! Not from Road. This module is the bare solver: nodes and links with
//! numbers only. [`super::waternet`] builds a [`Model`] from a pipe network
//! (fittings, valves, demands, scenarios) and reads the [`Solution`] back.
//!
//! The method (Rossman, *EPANET 2 Users Manual*, 2000, appendix D):
//! - Each link from node a to node b carries Q (positive a → b) with head
//!   loss h(Q) = H_a − H_b. Linearised at the current Q:
//!   Q' = Q − y + p·(H_a − H_b), p = 1 / h'(Q), y = p·h(Q).
//! - Mass balance at each node of unknown head (inflow − outflow =
//!   demand) with that Q' gives a symmetric positive-definite system
//!   A·H = F: A_ii = Σp, A_ij = −p, F_i = Σ(Q − y)_in − Σ(Q − y)_out −
//!   demand + Σp·H_fixed. Its solution gives the heads, then Q'. Repeat
//!   until Σ|ΔQ| / Σ|Q| is under the accuracy and no status changes.
//! - Because Q' is taken from the very heads that solve the balance, the
//!   mass balance holds at every iteration to the precision of the linear
//!   solve (the tests check 1e-6 m³/s and better).
//! - Gradients are floored at 1e-6 m per m³/s (Hazen-Williams has a zero
//!   gradient at Q = 0), which only slows the Newton steps near zero flow,
//!   never moves the answer. A closed link has a resistance of 1e8
//!   (p = 1e-8): its flow is under 1e-6 m³/s for any head difference a
//!   network has.
//! - Hazen-Williams (SI, as EPANET): h = 10.667·L·Q^1.852 / (C^1.852 ·
//!   D^4.871). Darcy-Weisbach: h = f·(L/D)·V²/2g; f = 64/Re below Re 2000,
//!   Swamee-Jain f = 0.25 / log10(ε/3.7D + 5.74/Re^0.9)² above 4000, a
//!   straight line between (EPANET uses a cubic there); ν = 1.0e-6 m²/s
//!   (water at 20 °C). Its gradient is taken by a central difference.
//! - Check valves and pumps close when their flow would reverse and open
//!   again when the heads would drive flow forwards (a pump: when the rise
//!   across it is under its shutoff head). A PRV (pressure reducing valve)
//!   is ACTIVE (its downstream head held at the setting, its flow whatever
//!   the downstream side takes), OPEN (upstream head under the setting:
//!   an open valve) or CLOSED (flow would reverse), as EPANET's.
//! - A pump's curve is h = a + b·Q + c·Q²: from one design point (Qd, Hd)
//!   EPANET's h = 4/3·Hd − 1/3·Hd·(Q/Qd)², from three points the parabola
//!   through them (it must fall over its range).

use serde::{Deserialize, Serialize};

/// g, m/s² (as the rest of the hydraulics).
pub const G: f64 = 9.81;
/// Kinematic viscosity of water at 20 °C, m²/s.
pub const NU: f64 = 1.0e-6;
/// Least gradient dh/dQ (m per m³/s).
const G_MIN: f64 = 1e-6;
/// A closed link's resistance (m per m³/s).
const R_CLOSED: f64 = 1e8;

/// How pipe friction is computed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeadLoss {
    #[default]
    HazenWilliams,
    DarcyWeisbach,
}

impl HeadLoss {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "hw" | "hazen" | "hazenwilliams" => HeadLoss::HazenWilliams,
            "dw" | "darcy" | "darcyweisbach" => HeadLoss::DarcyWeisbach,
            _ => return None,
        })
    }
    pub fn word(self) -> &'static str {
        match self {
            HeadLoss::HazenWilliams => "HW",
            HeadLoss::DarcyWeisbach => "DW",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            HeadLoss::HazenWilliams => "Hazen-Williams",
            HeadLoss::DarcyWeisbach => "Darcy-Weisbach (Swamee-Jain)",
        }
    }
    pub fn is_hw(&self) -> bool {
        *self == HeadLoss::HazenWilliams
    }
}

/// Full-bore area of inside diameter `d`.
pub fn area(d: f64) -> f64 {
    std::f64::consts::PI * d * d / 4.0
}

/// Hazen-Williams resistance r of a pipe: h = r·|Q|^1.852 (SI).
pub fn hw_r(length: f64, d: f64, c: f64) -> f64 {
    10.667 * length / (c.powf(1.852) * d.powf(4.871))
}

/// Hazen-Williams head loss (m, positive) at flow `q` (m³/s).
pub fn hw_loss(length: f64, d: f64, c: f64, q: f64) -> f64 {
    hw_r(length, d, c) * q.abs().powf(1.852)
}

/// Swamee-Jain friction factor (turbulent).
pub fn swamee_jain(eps: f64, d: f64, re: f64) -> f64 {
    let t = (eps / (3.7 * d) + 5.74 / re.powf(0.9)).log10();
    0.25 / (t * t)
}

/// Darcy friction factor at Reynolds number `re`: laminar 64/Re under
/// 2000, Swamee-Jain from 4000, a straight line between.
pub fn friction_factor(eps: f64, d: f64, re: f64) -> f64 {
    if re <= 1e-9 {
        return 0.0;
    }
    if re < 2000.0 {
        64.0 / re
    } else if re < 4000.0 {
        let (f0, f1) = (64.0 / 2000.0, swamee_jain(eps, d, 4000.0));
        f0 + (f1 - f0) * (re - 2000.0) / 2000.0
    } else {
        swamee_jain(eps, d, re)
    }
}

/// Reynolds number of flow `q` in a pipe of inside diameter `d`.
pub fn reynolds(d: f64, q: f64) -> f64 {
    q.abs() / area(d) * d / NU
}

/// Darcy-Weisbach head loss (m, positive), roughness `eps` in metres.
pub fn dw_loss(length: f64, d: f64, eps: f64, q: f64) -> f64 {
    let v = q.abs() / area(d);
    let f = friction_factor(eps, d, reynolds(d, q));
    f * length / d * v * v / (2.0 * G)
}

/// Minor loss K·V²/2g (m, positive).
pub fn minor_loss(k: f64, d: f64, q: f64) -> f64 {
    let v = q / area(d);
    k * v * v / (2.0 * G)
}

/// A pump's head curve: one design point or three points, (Q m³/s, H m).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PumpCurve {
    pub points: Vec<[f64; 2]>,
}

impl PumpCurve {
    /// h = a + b·Q + c·Q², or why the points make no pump.
    pub fn coeffs(&self) -> Result<[f64; 3], String> {
        let ok = |p: &[f64; 2]| p[0].is_finite() && p[1].is_finite() && p[0] >= 0.0 && p[1] > 0.0;
        if !self.points.iter().all(ok) {
            return Err("pump curve points need a flow of 0 or more and a head above 0".into());
        }
        match self.points.as_slice() {
            [[q, h]] => {
                if *q <= 0.0 {
                    return Err("a one-point pump curve needs its design flow above 0".into());
                }
                Ok([4.0 / 3.0 * h, 0.0, -h / (3.0 * q * q)])
            }
            [p1, p2, p3] => {
                let mut p = [*p1, *p2, *p3];
                p.sort_by(|a, b| a[0].total_cmp(&b[0]));
                if p[1][0] - p[0][0] < 1e-12 || p[2][0] - p[1][0] < 1e-12 {
                    return Err("a three-point pump curve needs three different flows".into());
                }
                // Newton's divided differences, then expanded.
                let d1 = (p[1][1] - p[0][1]) / (p[1][0] - p[0][0]);
                let d2 = (p[2][1] - p[1][1]) / (p[2][0] - p[1][0]);
                let c = (d2 - d1) / (p[2][0] - p[0][0]);
                let b = d1 - c * (p[0][0] + p[1][0]);
                let a = p[0][1] - b * p[0][0] - c * p[0][0] * p[0][0];
                // The head must fall with flow over the curve's range.
                let slope = |q: f64| b + 2.0 * c * q;
                if slope(0.0) > 1e-9 || slope(p[2][0]) > 1e-9 || p[0][1] < p[1][1] || p[1][1] < p[2][1] {
                    return Err("the pump curve's head must fall as the flow rises (check the three points)".into());
                }
                Ok([a, b, c])
            }
            _ => Err("a pump curve has one design point or three points".into()),
        }
    }

    /// Head added at flow `q` (m).
    pub fn head(&self, q: f64) -> f64 {
        match self.coeffs() {
            Ok([a, b, c]) => a + b * q + c * q * q,
            Err(_) => 0.0,
        }
    }

    /// The head at zero flow.
    pub fn shutoff(&self) -> f64 {
        self.coeffs().map_or(0.0, |c| c[0])
    }

    /// The flow at which the head falls to 0 (`None`: never, in range).
    pub fn max_flow(&self) -> Option<f64> {
        let [a, b, c] = self.coeffs().ok()?;
        if c.abs() < 1e-15 {
            return (b < 0.0).then(|| -a / b);
        }
        let disc = b * b - 4.0 * a * c;
        if disc < 0.0 {
            return None;
        }
        let r = [(-b + disc.sqrt()) / (2.0 * c), (-b - disc.sqrt()) / (2.0 * c)];
        r.into_iter().filter(|q| *q > 0.0).reduce(f64::min)
    }
}

/// A node of the model.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: String,
    pub elev: f64,
    /// Outflow (m³/s); negative: an inflow.
    pub demand: f64,
    /// Fixed head (reservoir, tank level).
    pub fixed: Option<f64>,
}

/// What a link is.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkKind {
    /// Inside diameter `d`, Hazen-Williams `c`, roughness `eps` (m).
    Pipe { length: f64, d: f64, c: f64, eps: f64 },
    /// A valve: minor loss only, at diameter `d`.
    Valve { d: f64 },
    /// A pump (one way, a → b); `d` gives its minor loss velocity.
    Pump { curve: PumpCurve, d: f64 },
}

impl LinkKind {
    pub fn diameter(&self) -> f64 {
        match self {
            LinkKind::Pipe { d, .. } | LinkKind::Valve { d } | LinkKind::Pump { d, .. } => *d,
        }
    }
}

/// A link of the model from node `a` to node `b`.
#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub id: String,
    pub a: usize,
    pub b: usize,
    pub kind: LinkKind,
    /// Minor loss coefficient (sum of the fittings).
    pub k: f64,
    /// Closed for good (a closed valve).
    pub closed: bool,
    /// One way, a → b (check valve).
    pub check: bool,
    /// A PRV: the head held at `b` when active.
    pub prv: Option<f64>,
}

impl Link {
    pub fn pipe(id: &str, a: usize, b: usize, length: f64, d: f64, c: f64, eps: f64) -> Self {
        Link { id: id.into(), a, b, kind: LinkKind::Pipe { length, d, c, eps }, k: 0.0, closed: false, check: false, prv: None }
    }
}

/// A link's state in the solution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkState {
    Open,
    Closed,
    /// A PRV holding its setting.
    Active,
}

impl LinkState {
    pub fn label(self) -> &'static str {
        match self {
            LinkState::Open => "open",
            LinkState::Closed => "closed",
            LinkState::Active => "active",
        }
    }
}

/// The network to solve.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub method: HeadLoss,
    pub max_iter: usize,
    /// Σ|ΔQ| / Σ|Q| to stop at.
    pub accuracy: f64,
}

impl Model {
    pub fn new(method: HeadLoss) -> Self {
        Model { nodes: Vec::new(), links: Vec::new(), method, max_iter: 200, accuracy: 1e-8 }
    }
    pub fn node(&mut self, id: &str, elev: f64, demand: f64, fixed: Option<f64>) -> usize {
        self.nodes.push(Node { id: id.into(), elev, demand, fixed });
        self.nodes.len() - 1
    }
}

/// The solved network.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    /// `None`: a node no open link joins to a fixed head (no demand).
    pub heads: Vec<Option<f64>>,
    pub flows: Vec<f64>,
    pub states: Vec<LinkState>,
    pub iterations: usize,
    /// The last Σ|ΔQ| / Σ|Q|.
    pub change: f64,
    pub converged: bool,
    /// The largest |inflow − outflow − demand| at a node of unknown head.
    pub imbalance: f64,
    pub notes: Vec<String>,
}

impl Solution {
    /// Head loss along link `i` (H_a − H_b; negative across a pump).
    pub fn loss(&self, m: &Model, i: usize) -> Option<f64> {
        Some(self.heads[m.links[i].a]? - self.heads[m.links[i].b]?)
    }
}

/// Head loss h(Q) a → b (signed) and its gradient, for an open link.
pub fn link_loss(method: HeadLoss, l: &Link, q: f64) -> (f64, f64) {
    let d = l.kind.diameter();
    let mk = if d > 0.0 { 8.0 * l.k / (G * std::f64::consts::PI.powi(2) * d.powi(4)) } else { 0.0 };
    let (mut h, mut g) = (mk * q * q.abs(), 2.0 * mk * q.abs());
    match &l.kind {
        LinkKind::Pipe { length, d, c, eps } => match method {
            HeadLoss::HazenWilliams => {
                let r = hw_r(*length, *d, *c);
                h += r * q.abs().powf(0.852) * q;
                g += 1.852 * r * q.abs().powf(0.852);
            }
            HeadLoss::DarcyWeisbach => {
                let f = |q: f64| dw_loss(*length, *d, *eps, q) * q.signum();
                let dq = (q.abs() * 1e-5).max(1e-10);
                h += f(q);
                g += (f(q + dq) - f(q - dq)) / (2.0 * dq);
            }
        },
        LinkKind::Valve { .. } => {}
        LinkKind::Pump { curve, .. } => {
            if let Ok([_, b, c]) = curve.coeffs() {
                h -= curve.head(q);
                g -= b + 2.0 * c * q;
            }
        }
    }
    (h, g.max(G_MIN))
}

/// Solve `x` from the dense system `a·x = f` (Gaussian elimination with
/// partial pivoting; `a` is n×n row-major).
fn dense_solve(mut a: Vec<f64>, mut f: Vec<f64>) -> Result<Vec<f64>, String> {
    let n = f.len();
    for c in 0..n {
        let piv = (c..n).max_by(|&i, &j| a[i * n + c].abs().total_cmp(&a[j * n + c].abs())).unwrap_or(c);
        if a[piv * n + c].abs() < 1e-300 {
            return Err("the network's equations are singular".into());
        }
        if piv != c {
            for k in 0..n {
                a.swap(c * n + k, piv * n + k);
            }
            f.swap(c, piv);
        }
        let d = a[c * n + c];
        for r in c + 1..n {
            let m = a[r * n + c] / d;
            if m == 0.0 {
                continue;
            }
            for k in c..n {
                a[r * n + k] -= m * a[c * n + k];
            }
            f[r] -= m * f[c];
        }
    }
    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut s = f[r];
        for k in r + 1..n {
            s -= a[r * n + k] * x[k];
        }
        x[r] = s / a[r * n + r];
    }
    Ok(x)
}

/// Solve model `m` (see the module notes). Refused: no fixed head; a
/// node with demand no open link joins to one; a node a closed check
/// valve, pump or PRV cuts off while it has demand.
pub fn solve(m: &Model) -> Result<Solution, String> {
    let (nn, nl) = (m.nodes.len(), m.links.len());
    for l in &m.links {
        if l.a >= nn || l.b >= nn || l.a == l.b {
            return Err(format!("link {} joins nodes that are not there or a node to itself", l.id));
        }
    }
    if !m.nodes.iter().any(|n| n.fixed.is_some()) {
        return Err("the network has no reservoir or tank (a fixed head): give one with RD_WATERSOURCE".into());
    }
    // Nodes an open link path joins to a fixed head.
    let mut reached = vec![false; nn];
    let mut stack: Vec<usize> = (0..nn).filter(|&i| m.nodes[i].fixed.is_some()).collect();
    for &i in &stack {
        reached[i] = true;
    }
    while let Some(i) = stack.pop() {
        for l in m.links.iter().filter(|l| !l.closed) {
            for (x, y) in [(l.a, l.b), (l.b, l.a)] {
                if x == i && !reached[y] {
                    reached[y] = true;
                    stack.push(y);
                }
            }
        }
    }
    let cut: Vec<&str> = (0..nn).filter(|&i| !reached[i] && m.nodes[i].demand.abs() > 0.0).map(|i| m.nodes[i].id.as_str()).collect();
    if !cut.is_empty() {
        let closed: Vec<&str> = m.links.iter().filter(|l| l.closed).map(|l| l.id.as_str()).collect();
        return Err(format!(
            "Disconnected network: {} carr{} demand but no open path joins {} to a reservoir or tank{}",
            cut.join(", "),
            if cut.len() == 1 { "ies" } else { "y" },
            if cut.len() == 1 { "it" } else { "them" },
            if closed.is_empty() { String::new() } else { format!(" (closed: {})", closed.join(", ")) }
        ));
    }
    let live = |l: &Link| reached[l.a] && reached[l.b];
    let mut states: Vec<LinkState> = m.links.iter().map(|l| if l.closed || !live(l) { LinkState::Closed } else { LinkState::Open }).collect();
    // Start at 0.3 m/s forwards (EPANET's 1 ft/s); pumps at their curve's
    // middle flow.
    let mut q: Vec<f64> = m
        .links
        .iter()
        .map(|l| match &l.kind {
            LinkKind::Pump { curve, .. } => curve.max_flow().map_or(0.01, |x| x / 2.0),
            k => 0.3 * area(k.diameter().max(1e-3)),
        })
        .collect();
    for (i, s) in states.iter().enumerate() {
        if *s == LinkState::Closed {
            q[i] = 0.0;
        }
    }
    let mut heads: Vec<f64> = m.nodes.iter().map(|n| n.fixed.unwrap_or(n.elev)).collect();
    let mut flips = vec![0usize; nl];
    let mut notes = Vec::new();
    let (mut iterations, mut change, mut converged) = (0, f64::INFINITY, false);
    while iterations < m.max_iter {
        iterations += 1;
        // Heads fixed this iteration: sources and active PRVs' outlets.
        let mut fixed: Vec<Option<f64>> = m.nodes.iter().map(|n| n.fixed).collect();
        for (i, l) in m.links.iter().enumerate() {
            if states[i] == LinkState::Active {
                fixed[l.b] = l.prv;
            }
        }
        let mut idx = vec![usize::MAX; nn];
        let mut n = 0;
        for i in 0..nn {
            if reached[i] && fixed[i].is_none() {
                idx[i] = n;
                n += 1;
            }
        }
        let mut a = vec![0.0; n * n];
        let mut f = vec![0.0; n];
        for i in 0..nn {
            if idx[i] != usize::MAX {
                f[idx[i]] -= m.nodes[i].demand;
            }
        }
        let mut py = vec![(0.0, 0.0); nl];
        for (i, l) in m.links.iter().enumerate() {
            if !live(l) {
                continue;
            }
            match states[i] {
                LinkState::Active => {
                    // Its flow is an outflow at a (the current estimate).
                    if idx[l.a] != usize::MAX {
                        f[idx[l.a]] -= q[i];
                    }
                    continue;
                }
                LinkState::Closed => py[i] = (1.0 / R_CLOSED, q[i]),
                LinkState::Open => {
                    let (h, g) = link_loss(m.method, l, q[i]);
                    py[i] = (1.0 / g, h / g);
                }
            }
            let (p, y) = py[i];
            let c = q[i] - y;
            let (ia, ib) = (idx[l.a], idx[l.b]);
            if ia != usize::MAX {
                a[ia * n + ia] += p;
                f[ia] -= c;
                if ib == usize::MAX {
                    f[ia] += p * fixed[l.b].unwrap_or(0.0);
                }
            }
            if ib != usize::MAX {
                a[ib * n + ib] += p;
                f[ib] += c;
                if ia == usize::MAX {
                    f[ib] += p * fixed[l.a].unwrap_or(0.0);
                }
            }
            if ia != usize::MAX && ib != usize::MAX {
                a[ia * n + ib] -= p;
                a[ib * n + ia] -= p;
            }
        }
        let x = dense_solve(a, f)?;
        for i in 0..nn {
            if idx[i] != usize::MAX {
                heads[i] = x[idx[i]];
            } else if let Some(h) = fixed[i] {
                heads[i] = h;
            }
        }
        let mut new_q = q.clone();
        for (i, l) in m.links.iter().enumerate() {
            if !live(l) || states[i] == LinkState::Active {
                continue;
            }
            let (p, y) = py[i];
            new_q[i] = q[i] - y + p * (heads[l.a] - heads[l.b]);
        }
        // An active PRV passes what its outlet node takes.
        for (i, l) in m.links.iter().enumerate() {
            if !live(l) || states[i] != LinkState::Active {
                continue;
            }
            let b = l.b;
            let mut out = m.nodes[b].demand;
            for (k, o) in m.links.iter().enumerate() {
                if k == i || !live(o) {
                    continue;
                }
                if o.a == b {
                    out += new_q[k];
                }
                if o.b == b {
                    out -= new_q[k];
                }
            }
            new_q[i] = out;
        }
        let (num, den) = (0..nl).fold((0.0, 0.0), |(s, t), i| (s + (new_q[i] - q[i]).abs(), t + new_q[i].abs()));
        change = if den > 1e-12 { num / den } else { num };
        q = new_q;
        // Status checks.
        let mut changed = false;
        let tol = 1e-4;
        for (i, l) in m.links.iter().enumerate() {
            if l.closed || !live(l) || flips[i] > 20 {
                continue;
            }
            let (ha, hb) = (heads[l.a], heads[l.b]);
            let old = states[i];
            let pump = matches!(l.kind, LinkKind::Pump { .. });
            if let Some(set) = l.prv {
                states[i] = match old {
                    LinkState::Open if q[i] < -1e-9 => LinkState::Closed,
                    LinkState::Open if hb > set + tol => LinkState::Active,
                    LinkState::Active if q[i] < -1e-9 => LinkState::Closed,
                    LinkState::Active if ha < set - tol => LinkState::Open,
                    LinkState::Closed if ha > hb + tol => {
                        if ha > set + tol {
                            LinkState::Active
                        } else {
                            LinkState::Open
                        }
                    }
                    s => s,
                };
            } else if l.check || pump {
                states[i] = match old {
                    LinkState::Open if q[i] < -1e-9 => LinkState::Closed,
                    LinkState::Closed => {
                        let push = match &l.kind {
                            LinkKind::Pump { curve, .. } => curve.shutoff() - (hb - ha),
                            _ => ha - hb,
                        };
                        if push > tol {
                            LinkState::Open
                        } else {
                            LinkState::Closed
                        }
                    }
                    s => s,
                };
            }
            if states[i] != old {
                changed = true;
                flips[i] += 1;
                if states[i] == LinkState::Closed {
                    q[i] = 0.0;
                } else if old == LinkState::Closed {
                    q[i] = 1e-6;
                }
            }
        }
        if !changed && change < m.accuracy && iterations >= 2 {
            converged = true;
            break;
        }
    }
    if flips.iter().any(|&f| f > 20) {
        notes.push("a check valve, pump or PRV kept switching between open and closed".into());
    }
    // Mass balance with the final flows.
    let mut imbalance: f64 = 0.0;
    let fixed_end: Vec<bool> = (0..nn).map(|i| m.nodes[i].fixed.is_some() || m.links.iter().enumerate().any(|(k, l)| l.b == i && states[k] == LinkState::Active)).collect();
    for i in 0..nn {
        if !reached[i] || fixed_end[i] {
            continue;
        }
        let mut bal = -m.nodes[i].demand;
        for (k, l) in m.links.iter().enumerate() {
            if !live(l) {
                continue;
            }
            if l.b == i {
                bal += q[k];
            }
            if l.a == i {
                bal -= q[k];
            }
        }
        imbalance = imbalance.max(bal.abs());
    }
    // A node a closed one-way link cuts off falls far below ground.
    let starved: Vec<&str> = (0..nn).filter(|&i| reached[i] && heads[i] < m.nodes[i].elev - 1e4).map(|i| m.nodes[i].id.as_str()).collect();
    if !starved.is_empty() {
        return Err(format!("{} cannot be supplied: a check valve, pump or PRV closes the only path to {}", starved.join(", "), if starved.len() == 1 { "it" } else { "them" }));
    }
    let heads = (0..nn).map(|i| reached[i].then_some(heads[i])).collect();
    for (i, l) in m.links.iter().enumerate() {
        // A closed link keeps its leak (under 1e-6 m³/s), so the mass
        // balance stays exact; the reports show it as 0.
        if !live(l) {
            q[i] = 0.0;
        }
    }
    Ok(Solution { heads, flows: q, states, iterations, change, converged, imbalance, notes })
}
