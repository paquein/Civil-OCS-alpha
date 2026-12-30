// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing a river's results (`RD_RIVERRUN`, H3): the water surface, energy
//! grade and critical WS lines of each profile in the alignment's profile
//! views, the water surface in each section view, and the floodplain in
//! plan. The view lines are part of the views' own drawing (redrawn with
//! them, from the saved `hydraulics/rivers/<name>.results.json`); the
//! floodplain carries its own `RIVER` tag.

use civil_engine::alignment::Alignment;
use civil_engine::hydraulics::river::{self, FloodCut, RiverModel, RiverResults};
use ocs_plugin_api::host::codec::entities::{BoundaryEdge, BoundaryPath, Hatch, LwPolyline, PolylineEdge, TextHorizontalAlignment as H, TextVerticalAlignment as V};
use ocs_plugin_api::host::codec::types::{Color, Vector2};
use ocs_plugin_api::host::EntityType;

use crate::project::Project;
use crate::pview::{clip_run, Frame, ProfileView};
use crate::sview::text;

pub const LAYER_HYDR_WS: &str = "C-HYDR-WS";
pub const LAYER_HYDR_EGL: &str = "C-HYDR-EGL";
pub const LAYER_HYDR_CRIT: &str = "C-HYDR-CRIT";
pub const LAYER_HYDR_FLOOD: &str = "C-HYDR-FLOOD";
/// The floodplain's tag kind (`RIVER`, the river's name).
pub const TAG_KIND: &str = "RIVER";
pub const FLOOD_LAYERS: [&str; 1] = [LAYER_HYDR_FLOOD];
/// Profile colours (ACI), one per flow profile in turn: blues, then cyan,
/// green, magenta.
pub const PROFILE_COLORS: [i16; 6] = [5, 150, 4, 130, 3, 6];

pub fn profile_color(i: usize) -> i16 {
    PROFILE_COLORS[i % PROFILE_COLORS.len()]
}

/// The saved results of every river on `alignment` (case ignored), with
/// their models. Results that are out of date still draw; the commands
/// and the panel say they are.
pub fn results_on(p: &Project, alignment: &str) -> Vec<(String, RiverModel, RiverResults)> {
    river::river_names(&p.dir)
        .into_iter()
        .filter_map(|n| {
            let (real, m) = river::load_river(&p.dir, &n).ok()?;
            let r = river::load_results(&p.dir, &real)?;
            r.alignment.eq_ignore_ascii_case(alignment).then_some((real, m, r))
        })
        .collect()
}

fn polyline(pts: impl IntoIterator<Item = (f64, f64)>, layer: &str, color: i16) -> Option<EntityType> {
    let mut pl = LwPolyline::new();
    for (x, y) in pts {
        pl.add_point(Vector2::new(x, y));
    }
    if pl.vertices.len() < 2 {
        return None;
    }
    pl.common.layer = layer.into();
    pl.common.color = Color::from_index(color);
    Some(EntityType::LwPolyline(pl))
}

/// WS, EGL and critical WS lines of every computed profile in profile view
/// `v`, clipped to the view, with the profile's name at the WS line's
/// downstream end.
pub fn profile_view_entities(v: &ProfileView, f: &Frame, a: &Alignment, runs: &[(String, RiverModel, RiverResults)], h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    let gh = f.top - f.datum;
    for (_, _, r) in runs {
        for (k, pf) in r.profiles.iter().enumerate() {
            if pf.xs.len() < 2 {
                continue;
            }
            let color = profile_color(k);
            let mut line_of = |get: &dyn Fn(&river::XsResult) -> f64, layer: &str, label: Option<String>| {
                let mut run: Vec<(f64, f64)> = pf.xs.iter().map(|x| (a.station_to_internal(x.station), get(x))).collect();
                run.sort_by(|p, q| p.0.total_cmp(&q.0));
                let mut last: Option<(f64, f64)> = None;
                for c in &f.columns {
                    for piece in clip_run(&run, (c.s0, c.s1), (c.datum, c.datum + gh)) {
                        let pts: Vec<(f64, f64)> = piece.iter().map(|&(s, z)| f.xy_at(v, s, z, c.datum)).collect();
                        last = pts.last().copied().or(last);
                        out.extend(polyline(pts, layer, color));
                    }
                }
                if let (Some(t), Some((x, y))) = (label, last) {
                    out.push(text(t, (x + h / 2.0, y), h, H::Left, V::Middle, layer));
                }
            };
            line_of(&|x| x.ws, LAYER_HYDR_WS, Some(format!("WS {}", pf.name)));
            line_of(&|x| x.egl, LAYER_HYDR_EGL, None);
            line_of(&|x| x.crit_ws, LAYER_HYDR_CRIT, None);
        }
    }
    out
}

/// One water line in a section view: its elevation, its wet edges
/// (offsets) and its label.
#[derive(Debug, Clone, PartialEq)]
pub struct Water {
    pub ws: f64,
    pub edges: [f64; 2],
    pub label: String,
    pub color: i16,
}

/// The water lines of each sample line (`stations`, in the views' order)
/// from the rivers on that alignment and sample line group.
pub fn section_waters(runs: &[(String, RiverModel, RiverResults)], group: &str, stations: &[f64]) -> Vec<Vec<Water>> {
    stations
        .iter()
        .map(|&s| {
            let mut out = Vec::new();
            for (_, _, r) in runs.iter().filter(|(_, _, r)| r.group.eq_ignore_ascii_case(group)) {
                for (k, pf) in r.profiles.iter().enumerate() {
                    if let Some(x) = pf.xs.iter().find(|x| (x.station - s).abs() < 1e-3) {
                        out.push(Water { ws: x.ws, edges: x.edges, label: format!("WS {} {:.2}", pf.name, x.ws), color: profile_color(k) });
                    }
                }
            }
            out
        })
        .collect()
}

/// The floodplain of each profile in plan: a filled outline per profile on
/// `C-HYDR-FLOOD` (the biggest flood first, so the smaller ones show on
/// top), and with `labels`, the WS elevation at each cross section.
pub fn flood_entities(cuts: &[(usize, Vec<FloodCut>)], labels: &[(String, f64, [f64; 2])], h: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    let mut order: Vec<&(usize, Vec<FloodCut>)> = cuts.iter().collect();
    order.sort_by(|a, b| {
        let area = |c: &[FloodCut]| river::polygon_area(&river::flood_polygon(c));
        area(&b.1).total_cmp(&area(&a.1))
    });
    for (k, c) in order {
        let poly = river::flood_polygon(c);
        if poly.len() < 3 || river::polygon_area(&poly) <= 1e-9 {
            continue;
        }
        let pts: Vec<Vector2> = poly.iter().map(|p| Vector2::new(p.e, p.n)).collect();
        let mut hatch = Hatch::solid();
        let mut path = BoundaryPath::external();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(pts.clone(), true)));
        hatch.add_path(path);
        hatch.common.layer = LAYER_HYDR_FLOOD.into();
        hatch.common.color = Color::from_index(profile_color(*k));
        out.push(EntityType::Hatch(Box::new(hatch)));
        let mut pl = LwPolyline::new();
        for p in pts {
            pl.add_point(p);
        }
        pl.is_closed = true;
        pl.common.layer = LAYER_HYDR_FLOOD.into();
        pl.common.color = Color::from_index(profile_color(*k));
        out.push(EntityType::LwPolyline(pl));
    }
    for (t, _, at) in labels {
        out.push(text(t.clone(), (at[0], at[1]), h, H::Center, V::Bottom, LAYER_HYDR_FLOOD));
    }
    out
}
