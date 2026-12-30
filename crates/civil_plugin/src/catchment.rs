// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil 3D's catchment in the drawing (WS12): the closed outline of the
//! triangles that drain to one low point, on [`LAYER_WATER_DROP`]. Nothing
//! is saved in the project.

use civil_engine::surface::Catchment;
use ocs_plugin_api::host::codec::entities::Polyline3D;
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::EntityType;

use crate::waterdrop::LAYER_WATER_DROP;

/// A catchment's outline as closed 3D polylines on the water layer (x =
/// easting, y = northing, z = elevation). A ring ends where it began; an
/// open run (only on a non-manifold border) is drawn as it is.
pub fn outline_entities(catchment: &Catchment) -> Vec<EntityType> {
    catchment
        .outlines
        .iter()
        .map(|ring| {
            let closed = ring.len() > 3 && ring.first() == ring.last();
            let mut pl = Polyline3D::new();
            for p in if closed { &ring[..ring.len() - 1] } else { ring } {
                pl.add_vertex(Vector3::new(p[1], p[0], p[2]));
            }
            pl.flags.closed = closed;
            pl.common.layer = LAYER_WATER_DROP.into();
            EntityType::Polyline3D(pl)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::{Catchment, WaterDrop, WaterDropStop};

    fn catchment(outlines: Vec<Vec<[f64; 3]>>) -> Catchment {
        Catchment {
            drop: WaterDrop { path: vec![[0.0, 0.0, 0.0]], stop: WaterDropStop::LowPoint, stop_vertex: None },
            triangles: vec![0],
            outlines,
            area: 1.0,
        }
    }

    #[test]
    fn an_outline_is_a_closed_polyline_on_the_water_layer() {
        // Ring points are (northing, easting, z); the drawing is x = e, y = n.
        let c = catchment(vec![vec![[0.0, 10.0, 5.0], [0.0, 0.0, 5.0], [10.0, 0.0, 5.0], [10.0, 10.0, 5.0], [0.0, 10.0, 5.0]]]);
        let ents = outline_entities(&c);
        assert_eq!(ents.len(), 1);
        let EntityType::Polyline3D(pl) = &ents[0] else { panic!("not a 3D polyline") };
        assert!(pl.flags.closed, "closed");
        assert_eq!(pl.common.layer, LAYER_WATER_DROP);
        let pts: Vec<(f64, f64, f64)> = pl.vertices.iter().map(|v| (v.position.x, v.position.y, v.position.z)).collect();
        assert_eq!(pts, [(10.0, 0.0, 5.0), (0.0, 0.0, 5.0), (0.0, 10.0, 5.0), (10.0, 10.0, 5.0)], "the repeated last point is dropped");
    }

    #[test]
    fn an_open_run_is_drawn_open() {
        let c = catchment(vec![vec![[0.0, 0.0, 1.0], [0.0, 1.0, 1.0]]]);
        let ents = outline_entities(&c);
        let EntityType::Polyline3D(pl) = &ents[0] else { panic!("not a 3D polyline") };
        assert!(!pl.flags.closed);
        assert_eq!(pl.vertices.len(), 2);
    }

    #[test]
    fn no_outline_draws_nothing() {
        assert!(outline_entities(&catchment(Vec::new())).is_empty());
    }
}
