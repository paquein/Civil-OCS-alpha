// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D's Water Drop in the drawing (WS12): each flow path as a 3D
//! polyline on [`LAYER_WATER_DROP`], with an X at its start and a circle at
//! its stop when marks are on. Nothing is saved in the project.

use civil_engine::surface::WaterDrop;
use ocs_plugin_api::host::codec::entities::{Circle, Line, Polyline3D};
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::EntityType;

/// The layer water drop paths are drawn on.
pub const LAYER_WATER_DROP: &str = "C-SURF-WATER";

/// A path's 3D polyline in the drawing (x = easting, y = northing, z =
/// elevation), with an X at its start and a circle at its stop when `mark`.
/// A path of one point (flat ground at the start) has no polyline.
pub fn path_entities(drop: &WaterDrop, mark: bool, size: f64) -> Vec<EntityType> {
    let mut out = Vec::new();
    if drop.path.len() >= 2 {
        let pts: Vec<Vector3> = drop.path.iter().map(|p| Vector3::new(p[1], p[0], p[2])).collect();
        let mut pl = Polyline3D::from_points(pts);
        pl.common.layer = LAYER_WATER_DROP.into();
        out.push(EntityType::Polyline3D(pl));
    }
    if mark {
        if let Some(p) = drop.path.first() {
            let (k, (x, y, z)) = (size * 0.5, (p[1], p[0], p[2]));
            for ((ax, ay), (bx, by)) in [((-k, -k), (k, k)), ((-k, k), (k, -k))] {
                let mut l = Line::from_points(Vector3::new(x + ax, y + ay, z), Vector3::new(x + bx, y + by, z));
                l.common.layer = LAYER_WATER_DROP.into();
                out.push(EntityType::Line(l));
            }
        }
        if let Some(p) = drop.path.last() {
            let mut c = Circle::from_center_radius(Vector3::new(p[1], p[0], p[2]), size * 0.5);
            c.common.layer = LAYER_WATER_DROP.into();
            out.push(EntityType::Circle(c));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::WaterDropStop;

    fn drop(path: Vec<[f64; 3]>) -> WaterDrop {
        WaterDrop { path, stop: WaterDropStop::LowPoint, stop_vertex: None }
    }

    #[test]
    fn a_path_is_a_3d_polyline_on_the_layer() {
        let d = drop(vec![[50.0, 30.0, 13.0], [55.0, 50.0, 4.5], [100.0, 50.0, 0.0]]);
        let ents = path_entities(&d, false, 2.0);
        assert_eq!(ents.len(), 1);
        let EntityType::Polyline3D(pl) = &ents[0] else { panic!("not a 3D polyline") };
        assert_eq!(pl.common.layer, LAYER_WATER_DROP);
        let pts: Vec<(f64, f64, f64)> = pl.vertices.iter().map(|v| (v.position.x, v.position.y, v.position.z)).collect();
        // Drawing x = easting, y = northing, z = elevation.
        assert_eq!(pts, [(30.0, 50.0, 13.0), (50.0, 55.0, 4.5), (50.0, 100.0, 0.0)]);
    }

    #[test]
    fn marks_put_an_x_at_the_start_and_a_circle_at_the_stop() {
        let d = drop(vec![[50.0, 30.0, 13.0], [100.0, 50.0, 0.0]]);
        let ents = path_entities(&d, true, 2.0);
        let lines: Vec<_> = ents.iter().filter_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).collect();
        assert_eq!(lines.len(), 2, "the X's two strokes");
        assert_eq!((lines[0].start.x, lines[0].start.y, lines[0].start.z), (29.0, 49.0, 13.0));
        let circle = ents.iter().find_map(|e| if let EntityType::Circle(c) = e { Some(c) } else { None }).expect("a stop circle");
        assert_eq!((circle.center.x, circle.center.y, circle.center.z), (50.0, 100.0, 0.0));
        assert_eq!(circle.radius, 1.0);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_WATER_DROP));
    }

    #[test]
    fn a_one_point_path_has_only_marks() {
        let d = drop(vec![[50.0, 50.0, 5.0]]);
        let ents = path_entities(&d, true, 2.0);
        assert!(ents.iter().all(|e| !matches!(e, EntityType::Polyline3D(_))), "no polyline to draw");
        assert_eq!(ents.len(), 3, "an X and a circle");
    }
}
