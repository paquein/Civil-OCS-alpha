// SPDX-License-Identifier: GPL-3.0-or-later
//! Quick profile along a picked line or polyline (Civil 3D's Quick Profile,
//! WS13): every selected surface sampled along the path and drawn as a
//! temporary-style view of plain lines and text on [`LAYER_QUICK_PROFILE`].
//! Nothing is saved as a profile or an alignment; running the command again
//! for the same path replaces the view.

use ocs_plugin_api::host::codec::entities::{Line, LwPolyline, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::{Color, Vector2, Vector3};
use ocs_plugin_api::host::EntityType;

/// The layer the quick profile view is drawn on.
pub const LAYER_QUICK_PROFILE: &str = "C-QUICKPROF";

/// Vertical exaggeration of the view (Civil 3D's Quick Profile uses 10).
pub const EXAGGERATION: f64 = 10.0;

/// One surface sampled along the path: its name and the runs of
/// (distance along the path, elevation), split where the path is off it.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceProfile {
    pub name: String,
    pub runs: Vec<Vec<(f64, f64)>>,
}

impl SurfaceProfile {
    /// The lowest and highest elevation sampled, when the path touched it.
    pub fn z_range(&self) -> Option<(f64, f64)> {
        let mut it = self.runs.iter().flatten().map(|p| p.1);
        let first = it.next()?;
        Some(it.fold((first, first), |(lo, hi), z| (lo.min(z), hi.max(z))))
    }
}

fn line(a: (f64, f64), b: (f64, f64)) -> EntityType {
    let mut line = Line::from_points(Vector3::new(a.0, a.1, 0.0), Vector3::new(b.0, b.1, 0.0));
    line.common.layer = LAYER_QUICK_PROFILE.into();
    EntityType::Line(line)
}

fn text(s: String, at: (f64, f64), h: f64, ha: TextHorizontalAlignment, va: TextVerticalAlignment) -> EntityType {
    let p = Vector3::new(at.0, at.1, 0.0);
    let mut t = Text::with_value(s, p).with_height(h);
    t.horizontal_alignment = ha;
    t.vertical_alignment = va;
    t.alignment_point = Some(p);
    t.common.layer = LAYER_QUICK_PROFILE.into();
    EntityType::Text(t)
}

/// A round interval giving about `count` steps over `span`. Shared with the
/// saved polyline section's grid.
pub(crate) fn nice_step(span: f64, count: f64) -> f64 {
    const STEPS: [f64; 12] = [1.0, 2.0, 2.5, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0];
    let target = (span / count.max(1.0)).max(1.0);
    STEPS.into_iter().find(|s| *s >= target).unwrap_or(1000.0)
}

/// A round elevation interval giving about `count` steps over `span`, down
/// to centimetres: unlike [`nice_step`] it follows a low-relief surface, so
/// 0.4 m of relief still gets grid lines and labels.
fn elevation_step(span: f64, count: f64) -> f64 {
    let target = (span / count.max(1.0)).max(0.01);
    let decade = 10f64.powf(target.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * decade).find(|s| *s >= target - 1e-12).unwrap_or(10.0 * decade)
}

/// The view's entities: its frame, elevation grid lines, station and
/// elevation labels, the surface names, and each run as a polyline of its
/// own so a gap on the surface stays a gap. The frame's top-left corner is
/// at `top_left` (drawing x, y); text is `h` high and the elevations are
/// drawn [`EXAGGERATION`] times their height. The length runs along x.
pub fn view_entities(length: f64, surfaces: &[SurfaceProfile], top_left: [f64; 2], h: f64, fmt: crate::draw::StationFormat) -> Vec<EntityType> {
    let Some((zmin, zmax)) = surfaces.iter().filter_map(SurfaceProfile::z_range).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))) else {
        return Vec::new();
    };
    // A level surface still gets a frame a few text heights tall.
    let height = (zmax - zmin).max(h) * EXAGGERATION;
    let (x0, ytop) = (top_left[0], top_left[1]);
    let (x1, y0) = (x0 + length, ytop - height);
    let at_x = |s: f64| x0 + s;
    let at_z = |z: f64| y0 + (z - zmin) * EXAGGERATION;
    // Frame.
    let mut out = vec![
        line((x0, y0), (x1, y0)),
        line((x1, y0), (x1, ytop)),
        line((x1, ytop), (x0, ytop)),
        line((x0, ytop), (x0, y0)),
    ];

    // Elevation grid lines and labels on the left.
    let dz = elevation_step(zmax - zmin, 6.0);
    let mut z = (zmin / dz).ceil() * dz;
    while z <= zmax + 1e-9 {
        let y = at_z(z);
        out.push(line((x0, y), (x1, y)));
        out.push(text(format!("{z:.2}"), (x0 - h * 0.5, y), h, TextHorizontalAlignment::Right, TextVerticalAlignment::Middle));
        z += dz;
    }

    // Station ticks and labels under the frame.
    let ds = nice_step(length, 8.0);
    let mut s = 0.0;
    while s <= length + 1e-9 {
        let x = at_x(s);
        out.push(line((x, y0), (x, y0 - h * 0.4)));
        out.push(text(fmt.with_decimals(0).format(s), (x, y0 - h * 0.5), h, TextHorizontalAlignment::Center, TextVerticalAlignment::Top));
        s += ds;
    }

    // The title above the frame names what was sampled.
    let names = surfaces.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ");
    out.push(text(format!("Quick Profile: {length:.1} m — {names}"), (x0, ytop + h * 0.5), h, TextHorizontalAlignment::Left, TextVerticalAlignment::Bottom));

    // Each surface's runs, a polyline each; a gap is no line.
    for (i, surface) in surfaces.iter().enumerate() {
        let color = Color::from_index((i % 7) as i16 + 1);
        for run in &surface.runs {
            if run.len() < 2 {
                continue;
            }
            let mut pl = LwPolyline::new();
            for (s, z) in run {
                pl.add_point(Vector2::new(at_x(*s), at_z(*z)));
            }
            pl.elevation = 0.0;
            pl.common.layer = LAYER_QUICK_PROFILE.into();
            pl.common.color = color;
            out.push(EntityType::LwPolyline(pl));
        }
        // Its name by its first sampled point, in the same colour.
        if let Some(&(s, z)) = surface.runs.iter().flatten().next() {
            let mut t = text(surface.name.clone(), (at_x(s) + h * 0.3, at_z(z) + h * 0.4), h, TextHorizontalAlignment::Left, TextVerticalAlignment::Bottom);
            t.common_mut().color = color;
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::view_entities`] in the default station format.
    fn view_entities(length: f64, surfaces: &[SurfaceProfile], top_left: [f64; 2], h: f64) -> Vec<EntityType> {
        super::view_entities(length, surfaces, top_left, h, crate::draw::StationFormat::default())
    }

    fn surface(name: &str, runs: Vec<Vec<(f64, f64)>>) -> SurfaceProfile {
        SurfaceProfile { name: name.into(), runs }
    }

    fn texts(entities: &[EntityType]) -> Vec<&str> {
        entities.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.as_str()) } else { None }).collect()
    }

    fn polylines(entities: &[EntityType]) -> Vec<&LwPolyline> {
        entities.iter().filter_map(|e| if let EntityType::LwPolyline(p) = e { Some(p) } else { None }).collect()
    }

    #[test]
    fn low_relief_still_gets_elevation_labels() {
        let ents = view_entities(50.0, &[surface("EG", vec![vec![(0.0, 10.2), (50.0, 10.6)]])], [0.0, 0.0], 1.0);
        let labels = texts(&ents);
        assert!(labels.contains(&"10.30") && labels.contains(&"10.50"), "{labels:?}");
        assert_eq!(elevation_step(60.0, 6.0), 10.0);
        assert_eq!(elevation_step(0.0, 6.0), 0.01);
    }

    #[test]
    fn runs_are_separate_polylines_in_exaggerated_height() {
        let surfaces = [
            surface("EG", vec![vec![(0.0, 10.0), (50.0, 12.0)]]),
            surface("Rock", vec![vec![(0.0, 11.0), (20.0, 11.0)], vec![(30.0, 11.0), (50.0, 11.0)]]),
        ];
        let ents = view_entities(50.0, &surfaces, [100.0, 500.0], 1.0);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_QUICK_PROFILE));
        // A gap makes a second polyline, never a bridging segment.
        let pls = polylines(&ents);
        assert_eq!(pls.len(), 3, "one run, then two runs with a gap");
        // 2 m of relief over 1 m text: 2 * 10 drawing units over the frame.
        let first = pls[0];
        assert_eq!(first.vertices.len(), 2);
        let start = first.vertices[0].location;
        let end = first.vertices[1].location;
        assert!((start.x - 100.0).abs() < 1e-9 && (start.y - (500.0 - 20.0)).abs() < 1e-9, "{start:?}");
        assert!((end.x - 150.0).abs() < 1e-9 && (end.y - 500.0).abs() < 1e-9, "{end:?}");
        // The lower surface's line is red, the higher one yellow.
        assert_eq!(pls[0].common.color, Color::from_index(1));
        assert_eq!(pls[1].common.color, Color::from_index(2));
    }

    #[test]
    fn the_view_has_its_frame_labels_and_title() {
        let s = surface("EG", vec![vec![(0.0, 100.0), (140.0, 110.0)]]);
        let ents = view_entities(140.0, &[s], [0.0, 200.0], 2.0);
        let t = texts(&ents);
        assert!(t.iter().any(|x| x.starts_with("Quick Profile: 140.0 m")), "{t:?}");
        assert!(t.contains(&"EG"), "{t:?}");
        assert!(t.contains(&"0+000") && t.contains(&"0+020"), "station labels: {t:?}");
        assert!(t.contains(&"100.00"), "elevation labels: {t:?}");
        // Four frame sides plus an elevation grid line; ticks are extra.
        let lines = ents.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
        assert!(lines >= 4, "{lines}");
    }

    #[test]
    fn a_path_off_every_surface_has_no_view() {
        assert!(view_entities(50.0, &[surface("EG", vec![])], [0.0, 0.0], 1.0).is_empty());
    }
}
