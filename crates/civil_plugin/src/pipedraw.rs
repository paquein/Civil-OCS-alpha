// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing a pipe network (H4, U1), on layers by the network's kind
//! (`C-STRM-*`, `C-SANI-*`, `C-WATR-*`; suffixes PIPE, STRC, LABL, HGL,
//! 3D):
//!
//! - **plan**: pipes as double lines at their true outside diameter with a
//!   centre line and (gravity kinds) a flow arrow; structures at true size
//!   (outside and inside circles; outfalls and headwalls as triangles);
//!   labels (pipe id, size, material, slope, length; structure id, kind,
//!   rim, inverts); parts with violations in red;
//! - **3D polylines**: each pipe's centre line at its real elevations
//!   (invert + inside radius), with `3D=ALL` its invert and crown lines
//!   too, and a vertical line per structure from rim to floor (sump);
//!   tagged with the plan (`PIPENET`, the network's name) and redrawn with
//!   it;
//! - **profile views** of the network's alignment: pipes by their inside
//!   and outside walls, structures as rectangles at true (outside) width,
//!   labels, HGL and EGL; pipes of other networks crossing the alignment
//!   as ellipses at true size at their crossing elevation (the view's
//!   vertical exaggeration applies, so an ellipse is OD / sin θ wide and
//!   OD × exaggeration tall);
//! - **section views**: every network's pipes crossing a sample line as
//!   circles (boxes) at the outside and inside size, at their offset and
//!   elevation, with a size and material label.
//!
//! Water networks (U2) draw their nodes as fitting glyphs (valves as a
//! bow tie along the downstream pipe, hydrants as a circle with a riser
//! tick, pumps as a circle with a triangle, other fittings as a small
//! square, plain junctions as a dot) with the fitting's code, vertical
//! bends as ticks across the pipe, air valves and drains found at high
//! and low points as small circles with AV / BO, and node labels with the
//! pressure of the last run. Their pipes follow their profiles in the 3D
//! polylines and profile views; each fitting and bend gets a short 3D
//! marker (a vertical tick at the centre line; valves and hydrants a line
//! up to the rim).
//!
//! Drawings before U1 used `C-PIPE`, `C-PIPE-STRC`, `C-PIPE-LABL` (plan)
//! and `C-PIPE-VIEW`, `C-PIPE-HGL`, `C-PIPE-EGL` (views): a redraw erases
//! those too, so an old drawing moves to the new layers when it is next
//! drawn. The view drawings are part of the views (redrawn with them, from
//! the saved `hydraulics/pipes/<network>.json` and its results).

use civil_engine::alignment::{Alignment, Side};
use civil_engine::hydraulics::pipecalc::NetResults;
use civil_engine::hydraulics::pipenet::{self, Draw3D, NetKind, PipeNetwork, PipeShape};
use civil_engine::hydraulics::waternet::{self, Fitting};
use civil_engine::section::SampleLine;
use civil_engine::Point;
use ocs_plugin_api::host::codec::entities::{Circle, LwPolyline, Polyline3D, TextHorizontalAlignment as H, TextVerticalAlignment as V};
use ocs_plugin_api::host::codec::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;

use crate::project::Project;
use crate::pview::{clip_run, Frame, ProfileView};
use crate::sview::{line, text};

/// Layers before U1 (still erased by a redraw, so old drawings migrate).
pub const LAYER_PIPE: &str = "C-PIPE";
pub const LAYER_PIPE_STRC: &str = "C-PIPE-STRC";
pub const LAYER_PIPE_LABL: &str = "C-PIPE-LABL";
pub const LAYER_PIPE_HGL: &str = "C-PIPE-HGL";
pub const LAYER_PIPE_EGL: &str = "C-PIPE-EGL";
pub const LAYER_PIPE_VIEW: &str = "C-PIPE-VIEW";

/// The layers by kind ([`NetKind::ALL`] order) and suffix ([`Lay`]).
pub const LAYER_STRM_PIPE: &str = "C-STRM-PIPE";
pub const LAYER_STRM_STRC: &str = "C-STRM-STRC";
pub const LAYER_STRM_LABL: &str = "C-STRM-LABL";
pub const LAYER_STRM_HGL: &str = "C-STRM-HGL";
pub const LAYER_STRM_3D: &str = "C-STRM-3D";
pub const LAYER_SANI_PIPE: &str = "C-SANI-PIPE";
pub const LAYER_SANI_STRC: &str = "C-SANI-STRC";
pub const LAYER_SANI_LABL: &str = "C-SANI-LABL";
pub const LAYER_SANI_HGL: &str = "C-SANI-HGL";
pub const LAYER_SANI_3D: &str = "C-SANI-3D";
pub const LAYER_WATR_PIPE: &str = "C-WATR-PIPE";
pub const LAYER_WATR_STRC: &str = "C-WATR-STRC";
pub const LAYER_WATR_LABL: &str = "C-WATR-LABL";
pub const LAYER_WATR_HGL: &str = "C-WATR-HGL";
pub const LAYER_WATR_3D: &str = "C-WATR-3D";
pub const KIND_LAYERS: [[&str; 5]; 3] = [
    [LAYER_STRM_PIPE, LAYER_STRM_STRC, LAYER_STRM_LABL, LAYER_STRM_HGL, LAYER_STRM_3D],
    [LAYER_SANI_PIPE, LAYER_SANI_STRC, LAYER_SANI_LABL, LAYER_SANI_HGL, LAYER_SANI_3D],
    [LAYER_WATR_PIPE, LAYER_WATR_STRC, LAYER_WATR_LABL, LAYER_WATR_HGL, LAYER_WATR_3D],
];

/// A layer suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lay {
    Pipe = 0,
    Strc = 1,
    Labl = 2,
    Hgl = 3,
    ThreeD = 4,
}

fn kind_index(kind: NetKind) -> usize {
    match kind {
        NetKind::Storm => 0,
        NetKind::Sanitary => 1,
        NetKind::Water => 2,
    }
}

/// `C-<kind>-<suffix>`.
pub fn layer(kind: NetKind, l: Lay) -> &'static str {
    KIND_LAYERS[kind_index(kind)][l as usize]
}

/// Layer colours (ACI): storm blue, sanitary brown-orange, water cyan;
/// labels white; HGL light blue; 3D as the pipes.
pub const LAYER_COLORS: [(&str, i16); 15] = [
    (KIND_LAYERS[0][0], 5),
    (KIND_LAYERS[0][1], 5),
    (KIND_LAYERS[0][2], 7),
    (KIND_LAYERS[0][3], 150),
    (KIND_LAYERS[0][4], 5),
    (KIND_LAYERS[1][0], 32),
    (KIND_LAYERS[1][1], 32),
    (KIND_LAYERS[1][2], 7),
    (KIND_LAYERS[1][3], 150),
    (KIND_LAYERS[1][4], 32),
    (KIND_LAYERS[2][0], 4),
    (KIND_LAYERS[2][1], 4),
    (KIND_LAYERS[2][2], 7),
    (KIND_LAYERS[2][3], 150),
    (KIND_LAYERS[2][4], 4),
];

/// The layers a view (profile or section) draws pipes on: PIPE, STRC,
/// LABL and HGL of each kind.
pub const VIEW_LAYERS: [&str; 12] = [
    KIND_LAYERS[0][0],
    KIND_LAYERS[0][1],
    KIND_LAYERS[0][2],
    KIND_LAYERS[0][3],
    KIND_LAYERS[1][0],
    KIND_LAYERS[1][1],
    KIND_LAYERS[1][2],
    KIND_LAYERS[1][3],
    KIND_LAYERS[2][0],
    KIND_LAYERS[2][1],
    KIND_LAYERS[2][2],
    KIND_LAYERS[2][3],
];

/// The plan drawing's tag kind (`PIPENET`, the network's name).
pub const TAG_KIND: &str = "PIPENET";
/// Every layer a network's plan and 3D drawing may sit on (the old
/// `C-PIPE*` plan layers included, so a redraw migrates them).
pub const PLAN_LAYERS: [&str; 18] = [
    KIND_LAYERS[0][0],
    KIND_LAYERS[0][1],
    KIND_LAYERS[0][2],
    KIND_LAYERS[0][3],
    KIND_LAYERS[0][4],
    KIND_LAYERS[1][0],
    KIND_LAYERS[1][1],
    KIND_LAYERS[1][2],
    KIND_LAYERS[1][3],
    KIND_LAYERS[1][4],
    KIND_LAYERS[2][0],
    KIND_LAYERS[2][1],
    KIND_LAYERS[2][2],
    KIND_LAYERS[2][3],
    KIND_LAYERS[2][4],
    LAYER_PIPE,
    LAYER_PIPE_STRC,
    LAYER_PIPE_LABL,
];
/// Violations (ACI red).
pub const FLAG_COLOR: i16 = 1;
/// The EGL in profile views (ACI green), on the HGL layer.
pub const EGL_COLOR: i16 = 3;

/// A saved network with its saved results (`None`: not computed).
pub type Drawn = (String, PipeNetwork, Option<NetResults>);

/// Every network whose profile alignment is `alignment` (case ignored).
pub fn networks_on(p: &Project, alignment: &str) -> Vec<Drawn> {
    all_networks(p).into_iter().filter(|(_, net, _)| on(net, alignment)).collect()
}

/// Every network whose profile alignment is not `alignment`: those whose
/// pipes may cross it.
pub fn networks_off(p: &Project, alignment: &str) -> Vec<Drawn> {
    all_networks(p).into_iter().filter(|(_, net, _)| !on(net, alignment)).collect()
}

fn on(net: &PipeNetwork, alignment: &str) -> bool {
    !net.alignment.trim().is_empty() && net.alignment.eq_ignore_ascii_case(alignment)
}

/// Every saved network.
pub fn all_networks(p: &Project) -> Vec<Drawn> {
    pipenet::network_names(&p.dir)
        .into_iter()
        .filter_map(|n| {
            let (real, net) = pipenet::load_network(&p.dir, &n).ok()?;
            let r = pipenet::load_results(&p.dir, &real);
            Some((real, net, r))
        })
        .collect()
}

/// The alignments (by name) whose plan line one of `net`'s pipes crosses.
pub fn crossed_alignments(p: &Project, net: &PipeNetwork) -> Vec<String> {
    let mut out = Vec::new();
    for data in p.alignments() {
        let Some(name) = data.name.clone() else { continue };
        let Ok(a) = Alignment::new(&data) else { continue };
        if (0..net.pipes.len()).any(|i| crossing(&a, net, i).is_some()) {
            out.push(name);
        }
    }
    out
}

fn polyline(pts: impl IntoIterator<Item = (f64, f64)>, closed: bool, layer: &str, color: Option<i16>) -> Option<EntityType> {
    let mut pl = LwPolyline::new();
    for (x, y) in pts {
        pl.add_point(Vector2::new(x, y));
    }
    if pl.vertices.len() < 2 {
        return None;
    }
    pl.is_closed = closed;
    pl.common.layer = layer.into();
    if let Some(c) = color {
        pl.common.color = Color::from_index(c);
    }
    Some(EntityType::LwPolyline(pl))
}

fn poly3d(pts: &[[f64; 3]], layer: &str) -> EntityType {
    let mut pl = Polyline3D::new();
    for p in pts {
        pl.add_vertex(Vector3::new(p[0], p[1], p[2]));
    }
    pl.common.layer = layer.into();
    EntityType::Polyline3D(pl)
}

fn colored(mut e: EntityType, color: Option<i16>) -> EntityType {
    if let Some(c) = color {
        match &mut e {
            EntityType::Text(t) => t.common.color = Color::from_index(c),
            EntityType::Line(l) => l.common.color = Color::from_index(c),
            EntityType::LwPolyline(l) => l.common.color = Color::from_index(c),
            EntityType::Circle(l) => l.common.color = Color::from_index(c),
            _ => {}
        }
    }
    e
}

fn flagged(r: Option<&NetResults>, pipe: Option<&str>, structure: Option<&str>) -> bool {
    let Some(r) = r else { return false };
    pipe.and_then(|id| r.pipe(id)).is_some_and(|p| !p.flags.is_empty()) || structure.and_then(|id| r.structure(id)).is_some_and(|s| !s.flags.is_empty())
}

fn circle(x: f64, y: f64, r: f64, layer: &str, color: Option<i16>) -> EntityType {
    let mut c = Circle::from_center_radius(Vector3::new(x, y, 0.0), r);
    c.common.layer = layer.into();
    colored(EntityType::Circle(c), color)
}

/// A pipe's plan label: id, size, material, slope (gravity) and length.
pub fn pipe_label(net: &PipeNetwork, i: usize) -> String {
    let p = &net.pipes[i];
    let mut s = format!("{} {} {}", p.id, p.size_label(), p.material);
    if net.kind.gravity() {
        s.push_str(&format!(" @ {:.2}%", net.slope(i) * 100.0));
    }
    s.push_str(&format!(" L {:.2} m", net.length(i)));
    s
}

/// The plan drawing of network `net` on its kind's layers; parts with
/// violations in the results in red.
pub fn plan_entities(net: &PipeNetwork, r: Option<&NetResults>, h: f64) -> Vec<EntityType> {
    let (lp, ls, ll) = (layer(net.kind, Lay::Pipe), layer(net.kind, Lay::Strc), layer(net.kind, Lay::Labl));
    let mut out = Vec::new();
    for (i, p) in net.pipes.iter().enumerate() {
        let Some((a, b)) = net.pipe_points(i) else { continue };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        if len < 1e-9 {
            continue;
        }
        let (ux, uy) = (dx / len, dy / len);
        let (nx, ny) = (-uy, ux);
        // The true outside width.
        let w = p.outside_span() / 2.0;
        let color = flagged(r, Some(&p.id), None).then_some(FLAG_COLOR);
        for side in [-1.0, 1.0] {
            let (ox, oy) = (nx * w * side, ny * w * side);
            out.push(colored(line((a[0] + ox, a[1] + oy), (b[0] + ox, b[1] + oy), lp), color));
        }
        out.push(colored(line((a[0], a[1]), (b[0], b[1]), lp), color));
        let (mx, my) = ((a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0);
        if net.kind.gravity() {
            // Flow arrow at the middle, pointing downstream.
            let s = h.min(len / 4.0);
            out.extend(polyline(
                [(mx - ux * s + nx * s / 2.0, my - uy * s + ny * s / 2.0), (mx, my), (mx - ux * s - nx * s / 2.0, my - uy * s - ny * s / 2.0)],
                false,
                lp,
                color,
            ));
        }
        // Label above the pipe, reading left to right.
        let mut rot = uy.atan2(ux);
        let mut up = 1.0;
        if rot > std::f64::consts::FRAC_PI_2 + 1e-9 || rot < -std::f64::consts::FRAC_PI_2 - 1e-9 {
            rot += std::f64::consts::PI;
            up = -1.0;
        }
        let at = (mx + nx * up * (w + h / 2.0), my + ny * up * (w + h / 2.0));
        let mut t = text(pipe_label(net, i), at, h, H::Center, V::Bottom, ll);
        if let EntityType::Text(tt) = &mut t {
            tt.rotation = rot;
        }
        out.push(colored(t, color));
    }
    if !net.kind.gravity() {
        out.extend(water_plan(net, r, h));
        return out;
    }
    for (k, s) in net.structures.iter().enumerate() {
        let color = flagged(r, None, Some(&s.id)).then_some(FLAG_COLOR);
        let triangle = matches!(s.kind, pipenet::StructKind::Outfall | pipenet::StructKind::Headwall);
        let rad = if triangle { 0.6_f64.max(h) } else if s.outside() > 0.0 { s.outside() / 2.0 } else { 0.25 };
        if triangle {
            let pts = (0..3).map(|j| {
                let t = std::f64::consts::FRAC_PI_2 + j as f64 * 2.0 * std::f64::consts::PI / 3.0;
                (s.x + rad * t.cos(), s.y + rad * t.sin())
            });
            out.extend(polyline(pts, true, ls, color));
        } else {
            out.push(circle(s.x, s.y, rad, ls, color));
            if s.wall > 0.0 && s.diameter > 0.0 {
                out.push(circle(s.x, s.y, s.diameter / 2.0, ls, color));
            }
        }
        let size = if s.diameter > 0.0 { format!(" {:.2} m", s.diameter) } else { String::new() };
        let mut lines = vec![format!("{} ({}{size})", s.id, s.kind.label()), format!("Rim {:.2}", s.rim)];
        for i in net.inlets(k) {
            lines.push(format!("Inv In {:.2} ({})", net.pipes[i].inv_end, net.pipes[i].id));
        }
        if let Some(i) = net.outlet(k) {
            lines.push(format!("Inv Out {:.2} ({})", net.pipes[i].inv_start, net.pipes[i].id));
        }
        let x = s.x + rad + h / 2.0;
        for (j, l) in lines.into_iter().enumerate() {
            out.push(colored(text(l, (x, s.y + rad - j as f64 * 1.4 * h), h, H::Left, V::Top, ll), color));
        }
    }
    out
}

/// Unit vector of pipe `i` in plan (from its start), when it has length.
fn pipe_dir(net: &PipeNetwork, i: usize) -> Option<(f64, f64)> {
    let (a, b) = net.pipe_points(i)?;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy);
    (l > 1e-9).then(|| (dx / l, dy / l))
}

/// A water network's nodes, bends and high/low points in plan (U2).
fn water_plan(net: &PipeNetwork, r: Option<&NetResults>, h: f64) -> Vec<EntityType> {
    let (ls, ll) = (layer(net.kind, Lay::Strc), layer(net.kind, Lay::Labl));
    let w = r.and_then(|r| r.water.as_ref());
    let mut out = Vec::new();
    let g = h.max(0.2);
    for (k, s) in net.structures.iter().enumerate() {
        let color = flagged(r, None, Some(&s.id)).then_some(FLAG_COLOR);
        let fit = s.water.as_ref().map(|n| n.fitting.clone()).unwrap_or_default();
        // Along the downstream pipe (valves), else the first pipe.
        let dir = waternet::downstream_pipe(net, k).or_else(|| waternet::pipes_at(net, k).first().copied()).and_then(|i| pipe_dir(net, i)).unwrap_or((1.0, 0.0));
        let (ux, uy) = dir;
        let (nx, ny) = (-uy, ux);
        let at = |a: f64, b: f64| (s.x + ux * a + nx * b, s.y + uy * a + ny * b);
        match &fit {
            f if f.is_valve() => {
                let q = g / 2.0;
                out.extend(polyline([at(-q, -q), at(-q, q), at(q, -q), at(q, q)], true, ls, color));
                if s.water.as_ref().is_some_and(|n| !n.open) {
                    // A closed valve: filled look, a bar across.
                    out.push(colored(line(at(0.0, -q), at(0.0, q), ls), color));
                }
            }
            Fitting::Hydrant => {
                out.push(circle(s.x, s.y, g / 2.0, ls, color));
                out.push(colored(line(at(0.0, g / 2.0), at(0.0, g), ls), color));
                out.push(colored(line(at(-g / 3.0, g), at(g / 3.0, g), ls), color));
            }
            Fitting::Pump { .. } => {
                out.push(circle(s.x, s.y, g / 2.0, ls, color));
                out.extend(polyline([at(-g / 4.0, -g / 4.0), at(g / 3.0, 0.0), at(-g / 4.0, g / 4.0)], true, ls, color));
            }
            Fitting::Junction => out.push(circle(s.x, s.y, g / 8.0, ls, color)),
            _ => {
                let q = g / 4.0;
                out.extend(polyline([at(-q, -q), at(q, -q), at(q, q), at(-q, q)], true, ls, color));
            }
        }
        if let Some(src) = s.water.as_ref().and_then(|n| n.source.as_ref()) {
            // A reservoir or tank: a square around the node.
            let q = g;
            out.extend(polyline([at(-q, -q), at(q, -q), at(q, q), at(-q, q)], true, ls, color));
            let _ = src;
        }
        let mut lines = vec![format!("{} {}", s.id, fit.code()), format!("{} Rim {:.2} CL {:.2}", fit.label(), s.rim, waternet::node_centre(net, k))];
        if let Some(src) = s.water.as_ref().and_then(|n| n.source.as_ref()) {
            lines.push(src.label());
        }
        if let Some(n) = w.and_then(|w| w.node(&s.id)) {
            if let Some(pr) = n.pressure.filter(|_| n.source.is_empty()) {
                lines.push(format!("P {pr:.1} m ({:.0} kPa)", pr * 9.81));
            }
        }
        let x = s.x + g;
        for (j, l) in lines.into_iter().enumerate() {
            out.push(colored(text(l, (x, s.y + g / 2.0 - j as f64 * 1.4 * h), h, H::Left, V::Top, ll), color));
        }
    }
    for b in waternet::all_bends(net).into_iter().filter(|b| b.vertical) {
        let Some(i) = net.pipe_index(&b.at) else { continue };
        let Some((ux, uy)) = pipe_dir(net, i) else { continue };
        let (nx, ny) = (-uy, ux);
        let wd = net.pipes[i].outside_span() / 2.0 + g / 4.0;
        let color = b.flagged.then_some(FLAG_COLOR);
        out.push(colored(line((b.x - nx * wd, b.y - ny * wd), (b.x + nx * wd, b.y + ny * wd), ls), color));
        out.push(colored(text(format!("{} {}", fmt_deg(b.standard), if b.angle > 0.0 { "VB up" } else { "VB dn" }), (b.x + nx * (wd + h / 4.0), b.y + ny * (wd + h / 4.0)), h * 0.8, H::Left, V::Bottom, ll), color));
    }
    for a in waternet::high_low_points(net) {
        out.push(circle(a.x, a.y, g / 4.0, ls, None));
        out.push(text(a.fitting.code().to_owned(), (a.x, a.y - g / 2.0), h * 0.8, H::Center, V::Top, ll));
    }
    out
}

fn fmt_deg(a: f64) -> String {
    let s = format!("{a:.2}");
    format!("{}°", s.trim_end_matches('0').trim_end_matches('.'))
}

/// Pipe `i`'s line at `dz` above its invert in 3D: one vertex per
/// profile vertex.
fn pipe_line_3d(net: &PipeNetwork, i: usize, dz: f64) -> Vec<[f64; 3]> {
    net.profile_points(i).into_iter().filter_map(|v| waternet::point_along(net, i, v[0]).map(|p| [p[0], p[1], v[1] + dz])).collect()
}

/// The 3D polylines of network `net` on `C-<kind>-3D` (see the module
/// notes); none with `3D=OFF`.
pub fn entities_3d(net: &PipeNetwork) -> Vec<EntityType> {
    if net.draw3d == Draw3D::Off {
        return Vec::new();
    }
    let l3 = layer(net.kind, Lay::ThreeD);
    let mut out = Vec::new();
    for (i, p) in net.pipes.iter().enumerate() {
        if net.pipe_points(i).is_none() {
            continue;
        }
        let rise = p.shape.rise();
        out.push(poly3d(&pipe_line_3d(net, i, rise / 2.0), l3));
        if net.draw3d == Draw3D::All {
            out.push(poly3d(&pipe_line_3d(net, i, 0.0), l3));
            out.push(poly3d(&pipe_line_3d(net, i, rise), l3));
        }
    }
    if !net.kind.gravity() {
        // Short markers: a tick through each fitting's centre (valves and
        // hydrants up to the rim) and each bend.
        for k in 0..net.structures.len() {
            let s = &net.structures[k];
            let zc = waternet::node_centre(net, k);
            let fit = s.water.as_ref().map(|n| n.fitting.clone()).unwrap_or_default();
            let top = if fit.is_valve() || fit == Fitting::Hydrant { s.rim.max(zc + 0.25) } else { zc + 0.25 };
            out.push(poly3d(&[[s.x, s.y, zc - 0.25], [s.x, s.y, top]], l3));
        }
        for b in waternet::all_bends(net).into_iter().filter(|b| b.vertical) {
            out.push(poly3d(&[[b.x, b.y, b.z - 0.25], [b.x, b.y, b.z + 0.25]], l3));
        }
        return out;
    }
    for k in 0..net.structures.len() {
        let s = &net.structures[k];
        let floor = net.bottom(k).unwrap_or(s.rim - s.sump);
        if (s.rim - floor).abs() > 1e-9 {
            out.push(poly3d(&[[s.x, s.y, s.rim], [s.x, s.y, floor]], l3));
        }
    }
    out
}

/// Internal station of plan point (x, y) on `a`.
fn station(a: &Alignment, x: f64, y: f64) -> Option<f64> {
    a.station_offset(Point::new(y, x)).map(|(s, _)| a.station_to_internal(s))
}

/// Where pipe `i` crosses `a`'s plan line: the fraction along it (from its
/// upstream face), the internal station, and sin θ of the angle between
/// pipe and alignment. `None` when it does not cross (or runs nearly along
/// it: sin θ under 0.05).
pub fn crossing(a: &Alignment, net: &PipeNetwork, i: usize) -> Option<(f64, f64, f64)> {
    let (p0, p1) = net.pipe_points(i)?;
    let at = |u: f64| (p0[0] + (p1[0] - p0[0]) * u, p0[1] + (p1[1] - p0[1]) * u);
    let off = |u: f64| {
        let (x, y) = at(u);
        a.station_offset(Point::new(y, x)).map(|(_, o)| o)
    };
    const N: usize = 32;
    let mut prev: Option<(f64, f64)> = None;
    for k in 0..=N {
        let u = k as f64 / N as f64;
        let Some(o) = off(u) else {
            prev = None;
            continue;
        };
        if let Some((u0, o0)) = prev {
            if o0 == 0.0 || o0.signum() != o.signum() || o == 0.0 {
                let (mut lo, mut hi, mut olo) = (u0, u, o0);
                for _ in 0..60 {
                    let mid = (lo + hi) / 2.0;
                    let Some(om) = off(mid) else { break };
                    if om == 0.0 {
                        lo = mid;
                        hi = mid;
                        break;
                    }
                    if om.signum() == olo.signum() {
                        lo = mid;
                        olo = om;
                    } else {
                        hi = mid;
                    }
                }
                let u = (lo + hi) / 2.0;
                let (x, y) = at(u);
                let (st, _) = a.station_offset(Point::new(y, x))?;
                let (_, left) = a.orthogonal_at_station(st, Side::Left).ok()?;
                let len = (p1[0] - p0[0]).hypot(p1[1] - p0[1]).max(1e-12);
                let (ux, uy) = ((p1[0] - p0[0]) / len, (p1[1] - p0[1]) / len);
                let sin = (left.e * ux + left.n * uy).abs();
                return (sin >= 0.05).then(|| (u, a.station_to_internal(st), sin));
            }
        }
        prev = Some((u, o));
    }
    None
}

/// Why nothing of network `drawn` shows in profile view `v`, and how far
/// off it is; `None` when some of it is drawn there (or it has nothing to
/// draw). Hunt 3: a network far from its `ALIGN=` alignment drew nothing
/// in the view, and the command still said `1 profile view redrawn`.
/// `sta` writes an internal station as the alignment's labels do.
pub fn out_of_view(v: &ProfileView, f: &Frame, a: &Alignment, drawn: &Drawn, h: f64, sta: &dyn Fn(f64) -> String) -> Option<String> {
    let net = &drawn.1;
    if net.structures.is_empty() || !profile_view_entities(v, f, a, std::slice::from_ref(drawn), &[], h).is_empty() {
        return None;
    }
    let at = |s: &civil_engine::hydraulics::pipenet::Structure| Point::new(s.y, s.x);
    // (internal station, distance from the alignment) of what projects.
    let on: Vec<(f64, f64)> = net.structures.iter().filter_map(|s| a.station_offset(at(s)).map(|(st, o)| (a.station_to_internal(st), o.abs()))).collect();
    if on.is_empty() {
        let near = net.structures.iter().filter_map(|s| a.station_offset_or_vertex(at(s)).map(|(_, o)| (o.abs(), s.id.as_str()))).min_by(|x, y| x.0.total_cmp(&y.0));
        return Some(match near {
            Some((d, id)) => format!("it lies past the ends of the alignment, {d:.1} m from it at the nearest structure ({id})"),
            None => "it lies past the ends of the alignment".to_owned(),
        });
    }
    let (lo, hi) = on.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (s, _)| (lo.min(*s), hi.max(*s)));
    let off = on.iter().map(|(_, o)| *o).fold(f64::MAX, f64::min);
    if hi < f.sta0 - 1e-9 || lo > f.sta1 + 1e-9 {
        let gap = if hi < f.sta0 { f.sta0 - hi } else { lo - f.sta1 };
        return Some(format!("it lies at stations {} to {}, {gap:.1} m outside the view's {} to {} ({off:.1} m off the alignment)", sta(lo), sta(hi), sta(f.sta0), sta(f.sta1)));
    }
    let gh = f.top - f.datum;
    let (zlo, zhi) = net.structures.iter().enumerate().fold((f64::MAX, f64::MIN), |(lo, hi), (k, s)| (lo.min(net.bottom(k).unwrap_or(s.rim)), hi.max(s.rim)));
    let (vlo, vhi) = f.columns.iter().fold((f64::MAX, f64::MIN), |(lo, hi), c| (lo.min(c.datum), hi.max(c.datum + gh)));
    let gap = if zhi < vlo { vlo - zhi } else { (zlo - vhi).max(0.0) };
    Some(format!("it lies at elevations {zlo:.2} to {zhi:.2} m, {gap:.2} m outside the view's {vlo:.2} to {vhi:.2} m ({off:.1} m off the alignment)"))
}

/// The networks' parts, HGL and EGL in profile view `v`, clipped to it,
/// and the pipes of `crossing_nets` that cross the alignment as ellipses.
pub fn profile_view_entities(v: &ProfileView, f: &Frame, a: &Alignment, nets: &[Drawn], crossing_nets: &[Drawn], h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    let gh = f.top - f.datum;
    let draw = |run: Vec<(f64, f64)>, closed: bool, layer: &str, color: Option<i16>, out: &mut Vec<EntityType>| {
        let mut run = run;
        if closed && run.len() > 2 {
            run.push(run[0]);
        }
        for c in &f.columns {
            let pieces = clip_run(&run, (c.s0, c.s1), (c.datum, c.datum + gh));
            // A run wholly inside the view stays one closed outline.
            let whole = pieces.len() == 1 && pieces[0].len() == run.len();
            for piece in pieces {
                let mut pts: Vec<(f64, f64)> = piece.iter().map(|&(s, z)| f.xy_at(v, s, z, c.datum)).collect();
                if closed && whole {
                    pts.pop();
                }
                out.extend(polyline(pts, closed && whole, layer, color));
            }
        }
    };
    let in_view = |s: f64, z: f64| f.columns.iter().find(|c| s >= c.s0 - 1e-9 && s <= c.s1 + 1e-9 && z >= c.datum - 1e-9 && z <= c.datum + gh + 1e-9).map(|c| f.xy_at(v, s, z, c.datum));
    for (_, net, r) in nets {
        let r = r.as_ref();
        let (lp, ls, ll, lh) = (layer(net.kind, Lay::Pipe), layer(net.kind, Lay::Strc), layer(net.kind, Lay::Labl), layer(net.kind, Lay::Hgl));
        let mut s_of = vec![None; net.structures.len()];
        let water = !net.kind.gravity();
        for (k, s) in net.structures.iter().enumerate() {
            let Some(st) = station(a, s.x, s.y) else { continue };
            s_of[k] = Some(st);
            let color = flagged(r, None, Some(&s.id)).then_some(FLAG_COLOR);
            if water {
                // A water node: its fitting's code at the centre line, a
                // stem to the rim for valves and hydrants.
                let zc = waternet::node_centre(net, k);
                let fit = s.water.as_ref().map(|n| n.fitting.clone()).unwrap_or_default();
                if fit.is_valve() || fit == Fitting::Hydrant {
                    draw(vec![(st, zc), (st, s.rim)], false, ls, color, &mut out);
                }
                if let Some((x, y)) = in_view(st, zc) {
                    let q = h / 3.0;
                    out.extend(polyline([(x - q, y - q), (x + q, y - q), (x + q, y + q), (x - q, y + q)], true, ls, color));
                    out.push(colored(text(format!("{} {}", s.id, fit.code()), (x, y + h), h, H::Center, V::Bottom, ll), color));
                }
                continue;
            }
            // True (outside) width; an end structure a nominal 0.5 m.
            let w = if s.outside() > 0.0 { s.outside() / 2.0 } else { 0.25 };
            let bottom = net.bottom(k).unwrap_or(s.rim - 1.0);
            draw(vec![(st - w, bottom), (st + w, bottom), (st + w, s.rim), (st - w, s.rim)], true, ls, color, &mut out);
            if let Some((x, y)) = in_view(st, s.rim) {
                out.push(colored(text(format!("{} Rim {:.2}", s.id, s.rim), (x, y + h / 2.0), h, H::Center, V::Bottom, ll), color));
            }
            if let Some(sr) = r.and_then(|r| r.structure(&s.id)) {
                if let Some(t) = sr.flags.first() {
                    if let Some((x, y)) = in_view(st, s.rim) {
                        out.push(colored(text(format!("! {t}"), (x, y + 2.0 * h), h, H::Center, V::Bottom, ll), Some(FLAG_COLOR)));
                    }
                }
            }
        }
        for (i, p) in net.pipes.iter().enumerate() {
            let (Some(ends), Some((ka, kb))) = (net.pipe_points(i), net.ends(i)) else { continue };
            let (Some(s0), Some(s1)) = (station(a, ends.0[0], ends.0[1]), station(a, ends.1[0], ends.1[1])) else { continue };
            let color = flagged(r, Some(&p.id), None).then_some(FLAG_COLOR);
            let (d, t) = (p.shape.rise(), p.wall_t());
            // Along its profile (straight unless a water pipe's), by the
            // stations of its vertices.
            let prof: Vec<(f64, f64)> = net.profile_points(i).into_iter().filter_map(|v| waternet::point_along(net, i, v[0]).and_then(|q| station(a, q[0], q[1])).map(|st| (st, v[1]))).collect();
            let run = |dz: f64| prof.iter().map(|&(st, z)| (st, z + dz)).collect::<Vec<_>>();
            // Inside walls (invert, crown), then outside walls.
            draw(run(0.0), false, lp, color, &mut out);
            draw(run(d), false, lp, color, &mut out);
            if t > 0.0 {
                draw(run(-t), false, lp, color, &mut out);
                draw(run(d + t), false, lp, color, &mut out);
            }
            if water {
                for b in waternet::vertical_bends(net, i) {
                    if let Some((x, y)) = waternet::point_along(net, i, b.s).and_then(|q| station(a, q[0], q[1])).and_then(|st| in_view(st, b.z)) {
                        let bc = b.flagged.then_some(FLAG_COLOR);
                        out.push(colored(circle(x, y, h / 4.0, ls, None), bc));
                        out.push(colored(text(fmt_deg(b.standard), (x, y - h / 2.0), h * 0.8, H::Center, V::Top, ll), bc));
                    }
                }
            }
            let mid = ((s0 + s1) / 2.0, net.invert_at(i, 0.5) + d + t);
            if let Some((x, y)) = in_view(mid.0, mid.1) {
                let slope = if net.kind.gravity() { format!(" @ {:.2}%", net.slope(i) * 100.0) } else { String::new() };
                out.push(colored(text(format!("{} {} {}{slope}", p.id, p.size_label(), p.material), (x, y + h / 2.0), h, H::Center, V::Bottom, ll), color));
            }
            let low = ((s0 + s1) / 2.0, net.invert_at(i, 0.5) - t);
            if let Some((x, y)) = in_view(low.0, low.1) {
                out.push(colored(text(format!("Inv {:.2} / {:.2}", p.inv_start, p.inv_end), (x, y - h / 2.0), h, H::Center, V::Top, ll), color));
            }
            let Some(pr) = r.and_then(|r| r.pipe(&p.id)) else { continue };
            let sa = s_of[ka];
            let (hs, es) = r.and_then(|r| r.structure(&net.structures[ka].id)).map_or((None, None), |s| (s.hgl, s.egl));
            let mut hgl = Vec::new();
            let mut egl = Vec::new();
            if let (Some(st), Some(hh), Some(ee)) = (sa, hs, es) {
                hgl.push((st, hh));
                egl.push((st, ee));
            }
            hgl.extend([(s0, pr.hgl_up), (s1, pr.hgl_dn)]);
            egl.extend([(s0, pr.egl_up), (s1, pr.egl_dn)]);
            if let Some(st) = s_of[kb].filter(|_| net.outlet(kb).is_none()) {
                hgl.push((st, pr.hgl_dn));
                egl.push((st, pr.egl_dn));
            }
            draw(hgl, false, lh, None, &mut out);
            if !water {
                draw(egl, false, lh, Some(EGL_COLOR), &mut out);
            }
            if let Some(t) = pr.flags.first() {
                if let Some((x, y)) = in_view(mid.0, mid.1) {
                    out.push(colored(text(format!("! {t}"), (x, y + 2.0 * h), h, H::Center, V::Bottom, ll), Some(FLAG_COLOR)));
                }
            }
        }
    }
    for (name, net, _) in crossing_nets {
        let (lp, ll) = (layer(net.kind, Lay::Pipe), layer(net.kind, Lay::Labl));
        for (i, p) in net.pipes.iter().enumerate() {
            let Some((u, st, sin)) = crossing(a, net, i) else { continue };
            let inv = net.invert_at(i, u);
            let zc = inv + p.shape.rise() / 2.0;
            for (wd, ht) in [(p.outside_span(), p.outside_rise()), (p.shape.span(), p.shape.rise())] {
                let (ax, bz) = (wd / 2.0 / sin, ht / 2.0);
                let run: Vec<(f64, f64)> = (0..48).map(|k| k as f64 * std::f64::consts::TAU / 48.0).map(|t| (st + ax * t.cos(), zc + bz * t.sin())).collect();
                draw(run, true, lp, None, &mut out);
                if p.wall_t() <= 0.0 {
                    break;
                }
            }
            if let Some((x, y)) = in_view(st, zc + p.outside_rise() / 2.0) {
                out.push(text(format!("{name} {} {} {} Inv {inv:.2}", p.id, p.size_label(), p.material), (x, y + h / 2.0), h, H::Center, V::Bottom, ll));
            }
        }
    }
    out
}

/// A pipe where it crosses a sample line.
#[derive(Debug, Clone, PartialEq)]
pub struct PipeCut {
    /// Right positive.
    pub offset: f64,
    pub invert: f64,
    /// Inside shape.
    pub shape: PipeShape,
    /// Wall thickness (0: unknown, drawn at the inside size).
    pub wall: f64,
    pub kind: NetKind,
    pub label: String,
    /// HGL there (computed networks), linear between the pipe's ends.
    pub hgl: Option<f64>,
    pub flagged: bool,
}

impl PipeCut {
    /// Outside bottom and top elevations.
    pub fn bottom(&self) -> f64 {
        self.invert - self.wall
    }
    pub fn top(&self) -> f64 {
        self.invert + self.shape.rise() + self.wall
    }
    /// Half the outside width.
    pub fn half_width(&self) -> f64 {
        self.shape.span() / 2.0 + self.wall
    }
}

/// The pipes crossing each of `lines`.
pub fn section_cuts(nets: &[Drawn], lines: &[SampleLine]) -> Vec<Vec<PipeCut>> {
    lines
        .iter()
        .map(|l| {
            let (lx, ly) = (l.left.e, l.left.n);
            let (rx, ry) = (l.right.e, l.right.n);
            let (dx, dy) = (rx - lx, ry - ly);
            let len = dx.hypot(dy).max(1e-12);
            let (ux, uy) = (dx / len, dy / len);
            let mut out = Vec::new();
            for (_, net, r) in nets {
                for (i, p) in net.pipes.iter().enumerate() {
                    let Some((a, b)) = net.pipe_points(i) else { continue };
                    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
                    let den = dx * ey - dy * ex;
                    if den.abs() < 1e-12 {
                        continue;
                    }
                    // l.left + t·(dx, dy) = a + u·(ex, ey)
                    let (wx, wy) = (a[0] - lx, a[1] - ly);
                    let t = (wx * ey - wy * ex) / den;
                    let u = (wx * dy - wy * dx) / den;
                    if !(-1e-9..=1.0 + 1e-9).contains(&t) || !(-1e-9..=1.0 + 1e-9).contains(&u) {
                        continue;
                    }
                    let (x, y) = (lx + t * dx, ly + t * dy);
                    let offset = (x - l.center.e) * ux + (y - l.center.n) * uy;
                    let invert = net.invert_at(i, u.clamp(0.0, 1.0));
                    let pr = r.as_ref().and_then(|r| r.pipe(&p.id));
                    out.push(PipeCut {
                        offset,
                        invert,
                        shape: p.shape,
                        wall: p.wall_t(),
                        kind: net.kind,
                        label: format!("{} {} {} Inv {:.2}", p.id, p.size_label(), p.material, invert),
                        hgl: pr.map(|q| q.hgl_up + (q.hgl_dn - q.hgl_up) * u),
                        flagged: pr.is_some_and(|q| !q.flags.is_empty()),
                    });
                }
            }
            out
        })
        .collect()
}

/// The outline of a pipe section (inside size grown by `grow`) at a cut,
/// by `xy(offset, elevation)`.
fn cut_outline(c: &PipeCut, grow: f64, xy: &dyn Fn(f64, f64) -> (f64, f64)) -> Vec<(f64, f64)> {
    let zc = c.invert + c.shape.rise() / 2.0;
    match c.shape {
        PipeShape::Circular { d } => {
            let r = d / 2.0 + grow;
            (0..48)
                .map(|k| {
                    let t = k as f64 * std::f64::consts::TAU / 48.0;
                    xy(c.offset + r * t.cos(), zc + r * t.sin())
                })
                .collect()
        }
        PipeShape::Box { span, rise } => {
            let (w, hh) = (span / 2.0 + grow, rise / 2.0 + grow);
            vec![xy(c.offset - w, zc - hh), xy(c.offset + w, zc - hh), xy(c.offset + w, zc + hh), xy(c.offset - w, zc + hh)]
        }
    }
}

/// One section view's pipe cuts, by `xy(offset, elevation)`: the outside
/// and (with a wall) the inside outline on `C-<kind>-PIPE`, the HGL on
/// `C-<kind>-HGL`, the label on `C-<kind>-LABL`. A cut outside the view's
/// offsets (`-l..r`) or elevations is left out.
pub fn section_cut_entities(cuts: &[PipeCut], xy: &dyn Fn(f64, f64) -> (f64, f64), h: f64, offsets: (f64, f64), elevations: (f64, f64)) -> Vec<EntityType> {
    let mut out = Vec::new();
    for c in cuts {
        let w = c.half_width();
        if c.offset - w < offsets.0 - 1e-9 || c.offset + w > offsets.1 + 1e-9 || c.bottom() < elevations.0 - 1e-9 || c.top() > elevations.1 + 1e-9 {
            continue;
        }
        let (lp, ll, lh) = (layer(c.kind, Lay::Pipe), layer(c.kind, Lay::Labl), layer(c.kind, Lay::Hgl));
        let color = c.flagged.then_some(FLAG_COLOR);
        out.extend(polyline(cut_outline(c, c.wall, xy), true, lp, color));
        if c.wall > 0.0 {
            out.extend(polyline(cut_outline(c, 0.0, xy), true, lp, color));
        }
        let d = c.shape.rise();
        if let Some(hg) = c.hgl.filter(|z| *z >= c.invert && *z <= c.invert + d) {
            let wi = c.shape.span() / 2.0;
            out.push(line(xy(c.offset - wi, hg), xy(c.offset + wi, hg), lh));
        }
        let (x, y) = xy(c.offset + w, c.invert + d / 2.0);
        out.push(colored(text(c.label.clone(), (x + h / 2.0, y), h, H::Left, V::Middle, ll), color));
    }
    out
}
