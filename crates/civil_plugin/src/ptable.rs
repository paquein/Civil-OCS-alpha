// SPDX-License-Identifier: GPL-3.0-or-later
//! The COGO point table (Civil 3D's Add Tables → Point Table, Land Desktop
//! style): the project's points as number, northing, easting, elevation and
//! description, drawn as plain lines and text in the drawing.

use civil_engine::points::CogoPoint;
use ocs_plugin_api::host::EntityType;

use crate::report::f3;

/// The layer the point table is drawn on.
pub const LAYER_POINT_TABLE: &str = "C-POINTS-TABL";

/// The table's header and rows, points in the order given. A point with no
/// elevation leaves that cell blank.
pub fn rows(points: &[&CogoPoint]) -> (Vec<&'static str>, Vec<Vec<String>>) {
    let heads = vec!["Point", "Northing", "Easting", "Elevation", "Description"];
    let rows = points
        .iter()
        .map(|p| {
            vec![
                p.number.to_string(),
                f3(p.northing),
                f3(p.easting),
                p.elevation.map(f3).unwrap_or_default(),
                p.desc.clone(),
            ]
        })
        .collect();
    (heads, rows)
}

/// The table's title and entities, with its upper-left corner at `origin`
/// (drawing x, y) and text height `h`, on [`LAYER_POINT_TABLE`].
pub fn table_entities(points: &[&CogoPoint], origin: [f64; 2], h: f64) -> Vec<EntityType> {
    let (heads, rows) = rows(points);
    crate::geotable::layout_on("Point Table", &heads, &rows, origin, h, LAYER_POINT_TABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(number: u32, northing: f64, easting: f64, elevation: Option<f64>, desc: &str) -> CogoPoint {
        CogoPoint { number, name: None, northing, easting, elevation, desc: desc.into(), layer: None }
    }

    /// Number, N, E, Z and description, in that order; a point with no
    /// elevation has an empty Z cell.
    #[test]
    fn rows_are_number_northing_easting_elevation_description() {
        let a = point(12, 1000.5, 2000.25, Some(100.125), "TREE");
        let b = point(13, -2.0, 3.0, None, "");
        let (heads, rows) = rows(&[&a, &b]);
        assert_eq!(heads, ["Point", "Northing", "Easting", "Elevation", "Description"]);
        assert_eq!(
            rows,
            [
                vec!["12".to_string(), "1000.500".into(), "2000.250".into(), "100.125".into(), "TREE".into()],
                vec!["13".into(), "-2.000".into(), "3.000".into(), String::new(), String::new()],
            ]
        );
    }

    /// Plain lines and text on its own layer, the upper-left corner at the
    /// origin, with the title above it.
    #[test]
    fn the_table_is_lines_and_text_on_its_own_layer() {
        let a = point(7, 1000.0, 2000.0, Some(5.0), "EDGE");
        let ents = table_entities(&[&a], [10.0, 20.0], 2.0);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_POINT_TABLE));
        let texts: Vec<&str> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.as_str()) } else { None }).collect();
        assert_eq!(texts[0], "Point Table", "the title above the table");
        assert_eq!(texts[1..], ["Point", "Northing", "Easting", "Elevation", "Description", "7", "1000.000", "2000.000", "5.000", "EDGE"]);
        let first = ents.iter().find_map(|e| if let EntityType::Line(l) = e { Some(l) } else { None }).expect("a frame line");
        assert_eq!((first.start.x, first.start.y), (10.0, 20.0), "the upper-left corner");
    }
}
