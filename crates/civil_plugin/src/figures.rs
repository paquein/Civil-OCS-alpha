// SPDX-License-Identifier: GPL-3.0-or-later
//! Survey figures in the drawing (WC10): each figure as a 3D polyline on
//! [`LAYER_FIGURE`]. Nothing is saved in the project; a rerun replaces
//! what was drawn from the project's points.

use civil_engine::figures::{Figure, FigurePoint};
use ocs_plugin_api::host::codec::entities::{Arc, Polyline3D};
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::EntityType;

/// The layer survey figures are drawn on.
pub const LAYER_FIGURE: &str = "C-SURV-FIG";

/// Each figure's entities (x = easting, y = northing, z = elevation). A
/// figure with no arcs is one 3D polyline, closed for `CLS`, without
/// repeating its first vertex. Arcs (`BCV` … `ECV`) are true arc entities
/// at the elevation of the curve's first point: a figure with one is drawn
/// as 3D polylines for its straight runs and an arc for each curve.
pub fn figure_entities(figures: &[Figure]) -> Vec<EntityType> {
    let polyline = |pts: &[&FigurePoint], closed: bool| {
        let mut pl = Polyline3D::new();
        for p in pts {
            pl.add_vertex(Vector3::new(p.position[1], p.position[0], p.position[2]));
        }
        pl.flags.closed = closed;
        pl.common.layer = LAYER_FIGURE.into();
        EntityType::Polyline3D(pl)
    };
    let mut out = Vec::new();
    for f in figures {
        if f.curves.is_empty() {
            out.push(polyline(&f.points.iter().collect::<Vec<_>>(), f.closed));
            continue;
        }
        let n = f.points.len();
        let segments = if f.closed { n } else { n - 1 };
        let mut run: Vec<&FigurePoint> = Vec::new();
        for i in 0..segments {
            let (a, b) = (&f.points[i], &f.points[(i + 1) % n]);
            match f.curves.iter().find(|c| c.from == i) {
                Some(c) => {
                    if run.len() >= 2 {
                        out.push(polyline(&run, false));
                    }
                    run.clear();
                    let mut arc = Arc::from_center_radius_angles(Vector3::new(c.center[1], c.center[0], a.position[2]), c.radius, c.start_angle, c.end_angle);
                    arc.common.layer = LAYER_FIGURE.into();
                    out.push(EntityType::Arc(arc));
                }
                None => {
                    if run.is_empty() {
                        run.push(a);
                    }
                    run.push(b);
                }
            }
        }
        if run.len() >= 2 {
            out.push(polyline(&run, false));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::figures::Curve;

    fn figure(closed: bool) -> Figure {
        Figure {
            code: "EP".into(),
            points: vec![
                FigurePoint { number: 1, position: [0.0, 10.0, 100.0], has_elevation: true },
                FigurePoint { number: 2, position: [30.0, 20.0, 101.5], has_elevation: true },
                FigurePoint { number: 3, position: [30.0, 50.0, 99.0], has_elevation: true },
            ],
            closed,
            curves: Vec::new(),
        }
    }

    #[test]
    fn a_figure_is_a_3d_polyline_on_its_layer() {
        let ents = figure_entities(&[figure(false), figure(true)]);
        assert_eq!(ents.len(), 2);
        let (EntityType::Polyline3D(open), EntityType::Polyline3D(closed)) = (&ents[0], &ents[1]) else { panic!("not 3D polylines") };
        for pl in [open, closed] {
            assert_eq!(pl.common.layer, LAYER_FIGURE);
            assert_eq!(
                pl.vertices.iter().map(|v| (v.position.x, v.position.y, v.position.z)).collect::<Vec<_>>(),
                [(10.0, 0.0, 100.0), (20.0, 30.0, 101.5), (50.0, 30.0, 99.0)],
                "drawing x = easting, y = northing, z = elevation"
            );
        }
        assert!(!open.flags.closed);
        assert!(closed.flags.closed, "CLS makes the polyline closed without a repeated vertex");
    }

    #[test]
    fn a_curve_is_an_arc_entity_between_polylines() {
        // Points 1 -> 2 straight, 2 -> 3 an arc (quarter turn about the
        // origin, east to north), 3 -> 4 straight.
        let pt = |number, n, e, z| FigurePoint { number, position: [n, e, z], has_elevation: true };
        let f = Figure {
            code: "CB".into(),
            points: vec![pt(1, 0.0, -10.0, 5.0), pt(2, 0.0, 10.0, 5.0), pt(4, 10.0, 0.0, 5.0), pt(5, 20.0, 0.0, 5.0)],
            closed: false,
            curves: vec![Curve {
                from: 1,
                center: [0.0, 0.0],
                radius: 10.0,
                start_angle: 0.0,
                end_angle: std::f64::consts::FRAC_PI_2,
                sweep: std::f64::consts::FRAC_PI_2,
                between: vec![3],
            }],
        };
        let ents = figure_entities(&[f]);
        assert_eq!(ents.len(), 3);
        let (EntityType::Polyline3D(a), EntityType::Arc(arc), EntityType::Polyline3D(b)) = (&ents[0], &ents[1], &ents[2]) else {
            panic!("expected polyline, arc, polyline")
        };
        assert_eq!(a.vertices.len(), 2);
        assert_eq!(b.vertices.len(), 2);
        assert_eq!((arc.center.x, arc.center.y, arc.center.z, arc.radius), (0.0, 0.0, 5.0, 10.0));
        assert_eq!((arc.start_angle, arc.end_angle), (0.0, std::f64::consts::FRAC_PI_2));
        for l in [&a.common.layer, &arc.common.layer, &b.common.layer] {
            assert_eq!(l, LAYER_FIGURE);
        }
    }
}
