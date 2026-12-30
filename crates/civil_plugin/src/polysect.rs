// SPDX-License-Identifier: GPL-3.0-or-later
//! Surface sections along any drawn line, arc or polyline (WS14): the path
//! is sampled on one surface and drawn as a station/elevation view on the
//! section layers. Unlike a quick profile, the section is saved in the
//! project (`polysections.json`), so `RD_POLYSECTION REDRAW` draws it again
//! from the project's own copy of the path.
//!
//! Civil 3D has no section along an arbitrary polyline: sections come from
//! sample lines on an alignment, and `RD_QUICKPROFILE` is the transient way
//! to sample any path. This command keeps its conventions where they apply:
//! stations run from 0 along the path in plan (arcs by their length), the
//! axis is a section view's station/elevation, elevations are absolute, and
//! the vertical exaggeration defaults to 1 (Civil 3D's Section View Style
//! default, not Quick Profile's 10).

use civil_engine::Point;
use ocs_plugin_api::host::codec::entities::{LwPolyline, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::Vector2;
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

use crate::sview::{line, text, LAYER_SECT_EG, LAYER_SECT_GRID, LAYER_SECT_TEXT};

/// The layers a polyline section draws on: the grid, its labels and the
/// surface line (the section-view layers; no new ones).
pub const POLYSECTION_LAYERS: [&str; 3] = [LAYER_SECT_GRID, LAYER_SECT_TEXT, LAYER_SECT_EG];

/// One sampled point of the path: its station and plan point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathPoint {
    /// Distance along the path in plan, metres; arcs by their length.
    pub station: f64,
    /// Northing.
    pub n: f64,
    /// Easting.
    pub e: f64,
}

/// A surface section along a drawn path, as the project stores it
/// (`polysections.json`). The drawing's object is only the source: the path
/// is copied here, so the section redraws without it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolylineSection {
    /// The drawn path's handle in hex (upper case): the section's name, so
    /// running the command again for the same path replaces it.
    pub handle: String,
    /// The surface sampled, as stored.
    pub surface: String,
    /// The path as sampled: its vertices and arc chords.
    pub path: Vec<PathPoint>,
    /// Lower-left corner of the view.
    pub origin: [f64; 2],
    /// Vertical exaggeration: drawing metres per ground metre.
    pub vexag: f64,
    /// Station grid spacing, metres.
    pub hgrid: f64,
    /// Elevation grid spacing, metres.
    pub vgrid: f64,
}

impl PolylineSection {
    /// The path's plan length: the last station.
    pub fn length(&self) -> f64 {
        self.path.last().map_or(0.0, |p| p.station)
    }

    /// The stored path as (station, point), what [`civil_engine::surface::sample_chords`] samples.
    pub fn chords(&self) -> Vec<(f64, Point)> {
        self.path.iter().map(|p| (p.station, Point::new(p.n, p.e))).collect()
    }

    /// The elevation extent of the runs that lie on the surface.
    fn sampled_range(runs: &[Vec<(f64, f64)>]) -> (f64, f64) {
        let mut it = runs.iter().flatten().map(|p| p.1).filter(|z| z.is_finite());
        let first = it.next().unwrap_or(0.0);
        it.fold((first, first), |(lo, hi), z| (lo.min(z), hi.max(z)))
    }
}

/// (datum, top) of a section view: a grid line of margin, at least five
/// lines tall, rounded to the elevation grid.
pub fn elevation_range(runs: &[Vec<(f64, f64)>], vgrid: f64) -> (f64, f64) {
    let vgrid = vgrid.max(1e-6);
    let (mut lo, mut hi) = (f64::MAX, f64::MIN);
    for &(_, z) in runs.iter().flatten().filter(|(_, z)| z.is_finite()) {
        lo = lo.min(z);
        hi = hi.max(z);
    }
    if lo > hi {
        (lo, hi) = (0.0, 5.0 * vgrid);
    }
    let datum = ((lo - vgrid) / vgrid).floor() * vgrid;
    let top = (((hi + vgrid) / vgrid).ceil() * vgrid).max(datum + 5.0 * vgrid);
    (datum, top)
}

/// Grid spacings for a path `length` metres long whose surface runs span
/// `zlo`…`zhi`: round steps giving about eight station columns and six
/// elevation rows.
pub fn auto_grids(length: f64, zlo: f64, zhi: f64) -> (f64, f64) {
    (crate::quickprof::nice_step(length, 8.0), crate::quickprof::nice_step((zhi - zlo).max(0.0), 6.0))
}

/// Where a new view goes: its lower-left corner, under the path and clear of
/// it and of its title, `h` being the text height.
pub fn auto_origin(path: &[PathPoint], datum: f64, top: f64, vexag: f64, h: f64) -> [f64; 2] {
    let min_e = path.iter().map(|p| p.e).fold(f64::MAX, f64::min);
    let min_n = path.iter().map(|p| p.n).fold(f64::MAX, f64::min);
    [min_e, min_n - 5.0 * h - (top - datum) * vexag]
}

/// The view's entities: station and elevation grid, their labels, the
/// surface runs (one polyline each, so a gap on the surface is a gap) and
/// the title. Stations run left to right from the stored origin; the
/// elevations are drawn `vexag` times their height above the datum.
pub fn view_entities(section: &PolylineSection, runs: &[Vec<(f64, f64)>], h: f64, fmt: crate::draw::StationFormat) -> Vec<EntityType> {
    use TextHorizontalAlignment as H;
    use TextVerticalAlignment as Va;
    let length = section.length();
    let (datum, top) = elevation_range(runs, section.vgrid);
    let (x0, y0) = (section.origin[0], section.origin[1]);
    let xy = |s: f64, z: f64| (x0 + s, y0 + (z - datum) * section.vexag);
    let mut out = Vec::new();

    // Station grid lines, and their labels under the view.
    let mut stations = vec![0.0];
    if section.hgrid > 0.0 {
        let mut s = section.hgrid;
        while s < length - 1e-9 {
            stations.push(s);
            s += section.hgrid;
        }
    }
    if length > 1e-9 && stations.last().is_some_and(|l| length - l > 1e-9) {
        stations.push(length);
    }
    for st in stations {
        out.push(line(xy(st, datum), xy(st, top), LAYER_SECT_GRID));
        let (x, y) = xy(st, datum);
        out.push(text(fmt.format(st), (x, y - h / 2.0), h, H::Center, Va::Top, LAYER_SECT_TEXT));
    }

    // Elevation grid lines, labelled on both sides.
    if section.vgrid > 0.0 {
        let mut z = datum;
        while z <= top + 1e-9 {
            let (a, b) = (xy(0.0, z), xy(length, z));
            out.push(line(a, b, LAYER_SECT_GRID));
            let label = if section.vgrid < 1.0 { format!("{z:.1}") } else { format!("{z:.0}") };
            out.push(text(label.clone(), (a.0 - h / 2.0, a.1), h * 0.8, H::Right, Va::Middle, LAYER_SECT_TEXT));
            out.push(text(label, (b.0 + h / 2.0, b.1), h * 0.8, H::Left, Va::Middle, LAYER_SECT_TEXT));
            z += section.vgrid;
        }
    }

    // The surface: one polyline per run.
    for run in runs {
        let mut pl = LwPolyline::new();
        for &(s, z) in run.iter().filter(|(s, z)| s.is_finite() && z.is_finite()) {
            pl.add_point(Vector2::new(x0 + s, y0 + (z - datum) * section.vexag));
        }
        if pl.vertices.len() >= 2 {
            pl.common.layer = LAYER_SECT_EG.into();
            out.push(EntityType::LwPolyline(pl));
        }
    }

    // The title above the view.
    let (_, ytop) = xy(0.0, top);
    out.push(text(format!("Section - {}", section.surface), (x0, ytop + h * 0.5), h, H::Left, Va::Bottom, LAYER_SECT_TEXT));
    out
}

/// The elevation range of the sampled runs, for [`auto_grids`].
pub fn runs_z_range(runs: &[Vec<(f64, f64)>]) -> (f64, f64) {
    PolylineSection::sampled_range(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section() -> PolylineSection {
        PolylineSection {
            handle: "A2".into(),
            surface: "EG".into(),
            path: vec![PathPoint { station: 0.0, n: 0.0, e: 0.0 }, PathPoint { station: 100.0, n: 0.0, e: 100.0 }],
            origin: [10.0, 5.0],
            vexag: 1.0,
            hgrid: 20.0,
            vgrid: 1.0,
        }
    }

    fn texts(entities: &[EntityType]) -> Vec<&str> {
        entities.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.as_str()) } else { None }).collect()
    }

    fn polylines(entities: &[EntityType]) -> Vec<&LwPolyline> {
        entities.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { Some(p) } else { None }).collect()
    }

    #[test]
    fn the_view_has_its_grid_labels_and_surface_line() {
        // A level surface at 100: the grid frames 99…104, so the line sits
        // 1 m above the datum at the stored origin.
        let runs = vec![vec![(0.0, 100.0), (100.0, 100.0)]];
        let ents = view_entities(&section(), &runs, 2.0, Default::default());
        let t = texts(&ents);
        assert!(t.contains(&"Section - EG"), "{t:?}");
        assert!(t.contains(&"0+000.00") && t.contains(&"0+100.00"), "station labels: {t:?}");
        assert!(t.contains(&"0+040.00"), "station grid: {t:?}");
        assert!(t.contains(&"99") && t.contains(&"104"), "elevation labels: {t:?}");
        let pls = polylines(&ents);
        assert_eq!(pls.len(), 1);
        assert_eq!(pls[0].common.layer, LAYER_SECT_EG);
        let v = &pls[0].vertices;
        assert_eq!(v.len(), 2);
        assert!((v[0].location.x - 10.0).abs() < 1e-9 && (v[0].location.y - 6.0).abs() < 1e-9, "{v:?}");
        assert!((v[1].location.x - 110.0).abs() < 1e-9 && (v[1].location.y - 6.0).abs() < 1e-9, "{v:?}");
        assert!(ents.iter().all(|e| e.common().layer.starts_with("C-SECT-")));
    }

    #[test]
    fn a_gap_is_two_polylines_and_exaggeration_scales_the_height() {
        let mut s = section();
        s.vexag = 10.0;
        let runs = vec![vec![(0.0, 100.0), (20.0, 101.0)], vec![(80.0, 101.0), (100.0, 100.0)]];
        let ents = view_entities(&s, &runs, 2.0, Default::default());
        let pls = polylines(&ents);
        assert_eq!(pls.len(), 2, "the gap is no line");
        // 1 m of rise is 10 drawing units at 10×.
        let first = &pls[0].vertices;
        assert!((first[1].location.y - first[0].location.y - 10.0).abs() < 1e-9, "{first:?}");
    }

    #[test]
    fn grids_are_round_and_fit_the_span() {
        let (h, v) = auto_grids(140.0, 4.0, 14.0);
        assert_eq!((h, v), (20.0, 2.0));
        let (h, v) = auto_grids(40.0, 100.0, 100.0);
        assert_eq!((h, v), (5.0, 1.0));
    }

    #[test]
    fn a_new_view_sits_under_the_path() {
        let path = [PathPoint { station: 0.0, n: -20.0, e: 20.0 }, PathPoint { station: 140.0, n: 120.0, e: 20.0 }];
        let o = auto_origin(&path, 2.0, 16.0, 1.0, 2.0);
        // 5 text heights below the path, then the view's 14 m of height.
        assert_eq!(o, [20.0, -20.0 - 10.0 - 14.0]);
    }
}
