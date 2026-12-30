// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing the interference check (U3) on `C-UTIL-CONF`, coloured by type
//! (HARD red, ORDER magenta, CLEARANCE yellow, COVER orange):
//!
//! - **plan**: a circle round each conflict with its id and type;
//! - **3D**: a short vertical 3D polyline through the conflict point and a
//!   circle at its elevation, so it shows in orbit among the networks' 3D
//!   polylines (U1); tagged with the plan (`CONFLICTS`);
//! - **profile views** of the check's alignment: at the conflict's station
//!   each part's outline at its true outside size (an ellipse under the
//!   view's exaggeration) at its centre elevation, joined by a line, and a
//!   label with both outside diameters; drawn with the views;
//! - **section views**: a cross at the conflict's offset and elevation on
//!   every sample line within [`SECTION_NEAR`] m of it, with its id; drawn
//!   with the views.
//!
//! `RD_CONFLICTS CLEAR` erases the plan and 3D markers and marks the saved
//! check not shown, so redrawn views leave theirs out.

use civil_engine::alignment::Alignment;
use civil_engine::hydraulics::interference::{Conflict, ConflictSet};
use civil_engine::section::SampleLine;
use civil_engine::Point;
use ocs_plugin_api::host::codec::entities::{Circle, LwPolyline, Polyline3D, TextHorizontalAlignment as H, TextVerticalAlignment as V};
use ocs_plugin_api::host::codec::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;

use crate::pview::{clip_run, Frame, ProfileView};
use crate::sview::{line, text};

pub const LAYER_UTIL_CONF: &str = "C-UTIL-CONF";
/// The plan drawing's tag kind (`CONFLICTS`, `all`).
pub const TAG_KIND: &str = "CONFLICTS";
pub const TAG_NAME: &str = "all";
/// A sample line this close (m) to a conflict shows it.
pub const SECTION_NEAR: f64 = 10.0;
/// Half the 3D marker's height (m).
pub const MARK_3D: f64 = 1.0;

fn colored(mut e: EntityType, c: i16) -> EntityType {
    let col = Color::from_index(c);
    match &mut e {
        EntityType::Text(t) => t.common.color = col,
        EntityType::Line(l) => l.common.color = col,
        EntityType::LwPolyline(l) => l.common.color = col,
        EntityType::Circle(l) => l.common.color = col,
        EntityType::Polyline3D(l) => l.common.color = col,
        _ => {}
    }
    e
}

fn circle(x: f64, y: f64, z: f64, r: f64) -> EntityType {
    let mut c = Circle::from_center_radius(Vector3::new(x, y, z), r);
    c.common.layer = LAYER_UTIL_CONF.into();
    EntityType::Circle(c)
}

fn poly3d(pts: &[[f64; 3]]) -> EntityType {
    let mut pl = Polyline3D::new();
    for p in pts {
        pl.add_vertex(Vector3::new(p[0], p[1], p[2]));
    }
    pl.common.layer = LAYER_UTIL_CONF.into();
    EntityType::Polyline3D(pl)
}

/// A conflict's short label: `C3 ORDER`.
pub fn label(c: &Conflict) -> String {
    format!("{} {}", c.id, c.kind.word())
}

/// The plan circles and labels (`h` the text height).
pub fn plan_entities(set: &ConflictSet, h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    for c in &set.conflicts {
        let col = c.kind.color();
        let r = (2.0 * h).max(0.5);
        out.push(colored(circle(c.x, c.y, 0.0, r), col));
        out.push(colored(text(label(c), (c.x + r * 0.8, c.y + r * 0.8), h, H::Left, V::Bottom, LAYER_UTIL_CONF), col));
    }
    out
}

/// The 3D markers: a vertical 3D polyline ±[`MARK_3D`] through the point
/// and a circle at its elevation.
pub fn entities_3d(set: &ConflictSet) -> Vec<EntityType> {
    let mut out = Vec::new();
    for c in &set.conflicts {
        let col = c.kind.color();
        out.push(colored(poly3d(&[[c.x, c.y, c.z - MARK_3D], [c.x, c.y, c.z + MARK_3D]]), col));
        out.push(colored(circle(c.x, c.y, c.z, 0.5), col));
    }
    out
}

fn polyline(pts: Vec<(f64, f64)>, closed: bool) -> Option<EntityType> {
    let mut pl = LwPolyline::new();
    for (x, y) in pts {
        pl.add_point(Vector2::new(x, y));
    }
    if pl.vertices.len() < 2 {
        return None;
    }
    pl.is_closed = closed;
    pl.common.layer = LAYER_UTIL_CONF.into();
    Some(EntityType::LwPolyline(pl))
}

/// Whether the saved check marks the views of `alignment`.
pub fn shows_on(set: &ConflictSet, alignment: &str) -> bool {
    set.shown && !set.options.alignment.trim().is_empty() && set.options.alignment.eq_ignore_ascii_case(alignment.trim())
}

/// The markers in profile view `v` of alignment `a`, clipped to it.
pub fn profile_view_entities(v: &ProfileView, f: &Frame, a: &Alignment, set: &ConflictSet, h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    let gh = f.top - f.datum;
    let in_view = |s: f64, z: f64| f.columns.iter().find(|c| s >= c.s0 - 1e-9 && s <= c.s1 + 1e-9 && z >= c.datum - 1e-9 && z <= c.datum + gh + 1e-9).map(|c| f.xy_at(v, s, z, c.datum));
    let draw = |run: Vec<(f64, f64)>, closed: bool, col: i16, out: &mut Vec<EntityType>| {
        let mut run = run;
        if closed && run.len() > 2 {
            run.push(run[0]);
        }
        for c in &f.columns {
            for piece in clip_run(&run, (c.s0, c.s1), (c.datum, c.datum + gh)) {
                let pts: Vec<(f64, f64)> = piece.iter().map(|&(s, z)| f.xy_at(v, s, z, c.datum)).collect();
                out.extend(polyline(pts, false).map(|e| colored(e, col)));
            }
        }
    };
    for c in &set.conflicts {
        let Some((st, _)) = a.station_offset(Point::new(c.y, c.x)) else { continue };
        let s = a.station_to_internal(st);
        let col = c.kind.color();
        let parts: Vec<(f64, f64)> = std::iter::once((c.a.z, c.a.od)).chain(c.b.iter().map(|b| (b.z, b.od))).collect();
        for &(z, od) in &parts {
            let r = (od / 2.0).max(0.05);
            let run: Vec<(f64, f64)> = (0..36).map(|k| k as f64 * std::f64::consts::TAU / 36.0).map(|t| (s + r * t.cos(), z + r * t.sin())).collect();
            draw(run, true, col, &mut out);
        }
        if parts.len() == 2 {
            draw(vec![(s, parts[0].0), (s, parts[1].0)], false, col, &mut out);
        }
        let top = parts.iter().map(|p| p.0 + p.1 / 2.0).fold(f64::NEG_INFINITY, f64::max);
        if let Some((x, y)) = in_view(s, top) {
            let ods = std::iter::once(&c.a).chain(c.b.iter()).map(|p| format!("{} {} OD {:.0}", p.network, p.id, p.od * 1000.0)).collect::<Vec<_>>().join(" / ");
            out.push(colored(text(format!("{}: {ods}", label(c)), (x, y + h), h, H::Center, V::Bottom, LAYER_UTIL_CONF), col));
        }
    }
    out
}

/// A conflict seen on a sample line.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionMark {
    pub offset: f64,
    pub z: f64,
    pub label: String,
    pub color: i16,
}

/// The conflicts near each of `lines`.
pub fn section_marks(set: &ConflictSet, lines: &[SampleLine]) -> Vec<Vec<SectionMark>> {
    lines
        .iter()
        .map(|l| {
            let (dx, dy) = (l.right.e - l.left.e, l.right.n - l.left.n);
            let len = dx.hypot(dy).max(1e-12);
            let (ux, uy) = (dx / len, dy / len);
            let (l_off, r_off) = (-l.center.distance(l.left), l.center.distance(l.right));
            if !set.shown {
                return Vec::new();
            }
            set.conflicts
                .iter()
                .filter_map(|c| {
                    let (wx, wy) = (c.x - l.center.e, c.y - l.center.n);
                    let offset = wx * ux + wy * uy;
                    let across = (wx * uy - wy * ux).abs();
                    (across <= SECTION_NEAR && offset >= l_off - 1e-9 && offset <= r_off + 1e-9).then(|| SectionMark { offset, z: c.z, label: label(c), color: c.kind.color() })
                })
                .collect()
        })
        .collect()
}

/// One section view's conflict marks by `xy(offset, elevation)`; marks
/// outside the view are left out.
pub fn section_mark_entities(marks: &[SectionMark], xy: &dyn Fn(f64, f64) -> (f64, f64), h: f64, offsets: (f64, f64), elevations: (f64, f64)) -> Vec<EntityType> {
    let mut out = Vec::new();
    for m in marks {
        if m.offset < offsets.0 - 1e-9 || m.offset > offsets.1 + 1e-9 || m.z < elevations.0 - 1e-9 || m.z > elevations.1 + 1e-9 {
            continue;
        }
        let (x, y) = xy(m.offset, m.z);
        let s = h * 0.75;
        out.push(colored(line((x - s, y - s), (x + s, y + s), LAYER_UTIL_CONF), m.color));
        out.push(colored(line((x - s, y + s), (x + s, y - s), LAYER_UTIL_CONF), m.color));
        out.push(colored(text(m.label.clone(), (x + h, y - h), h, H::Left, V::Top, LAYER_UTIL_CONF), m.color));
    }
    out
}
