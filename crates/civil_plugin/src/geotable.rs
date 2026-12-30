// SPDX-License-Identifier: GPL-3.0-or-later
//! Alignment geometry tables (Civil 3D's Add Tables: Line, Curve, Spiral
//! and Segment tables) and the tags that stand in for segment labels while
//! a table of that type exists ("tag mode").

use civil_engine::alignment::{Alignment, Element};
use ocs_plugin_api::host::codec::entities::{TextHorizontalAlignment as H, TextVerticalAlignment as Va};
use ocs_plugin_api::host::EntityType;
use serde::{Deserialize, Serialize};

use crate::report::{bearing, dms, f3};
use crate::sview::{line, text, LAYER_TABLE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TableKind {
    Line,
    Curve,
    Spiral,
    Segment,
}

impl TableKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_uppercase().as_str() {
            "LINE" => Self::Line,
            "CURVE" => Self::Curve,
            "SPIRAL" => Self::Spiral,
            "SEGMENT" => Self::Segment,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Line => "Line",
            Self::Curve => "Curve",
            Self::Spiral => "Spiral",
            Self::Segment => "Segment",
        }
    }

    /// The name an alignment's table of this kind carries in its CIVIL tag
    /// (`<alignment>/<Kind>`).
    pub(crate) fn tag_name(self, alignment: &str) -> String {
        format!("{alignment}/{}", self.name())
    }

    /// Whether this table lists element `e` (so its label becomes a tag).
    pub fn covers(self, e: &Element) -> bool {
        matches!((self, e), (Self::Segment, _) | (Self::Line, Element::Line(_)) | (Self::Curve, Element::Curve(_)) | (Self::Spiral, Element::Spiral(_)))
    }
}

/// A drawn table: its type and upper-left corner (drawing x, y).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableDef {
    pub kind: TableKind,
    pub corner: [f64; 2],
}

/// Tag of each element: L1, L2… for lines, C1… curves, S1… spirals, numbered along the alignment.
pub fn tags(a: &Alignment) -> Vec<String> {
    let (mut l, mut c, mut s) = (0, 0, 0);
    a.elements
        .iter()
        .map(|e| match e {
            Element::Line(_) => {
                l += 1;
                format!("L{l}")
            }
            Element::Curve(_) => {
                c += 1;
                format!("C{c}")
            }
            Element::Spiral(_) => {
                s += 1;
                format!("S{s}")
            }
        })
        .collect()
}

/// The table's header and rows, values formatted as RD_ALIGNINQ shows them.
pub fn rows(a: &Alignment, kind: TableKind) -> (Vec<&'static str>, Vec<Vec<String>>) {
    let heads = match kind {
        TableKind::Line => vec!["Tag", "Length", "Bearing"],
        TableKind::Curve => vec!["Tag", "Radius", "Length", "Delta", "Tangent", "Chord", "Chord Bearing"],
        TableKind::Spiral => vec!["Tag", "Length", "A", "R In", "R Out", "Turn"],
        TableKind::Segment => vec!["Tag", "Type", "Length", "Bearing", "Radius", "Delta", "A"],
    };
    let r = |x: f64| if x.is_finite() { f3(x) } else { "∞".into() };
    let mut out = Vec::new();
    for (e, tag) in a.elements.iter().zip(tags(a)) {
        if !kind.covers(e) {
            continue;
        }
        let row = match (kind, e) {
            (TableKind::Line, Element::Line(l)) => vec![tag, f3(l.length), bearing(l.direction)],
            (TableKind::Curve, Element::Curve(c)) => {
                vec![tag, f3(c.radius), f3(c.length), dms(c.delta.to_degrees()), f3(c.tangent), f3(c.chord), bearing(c.start.angle_to(c.end))]
            }
            (TableKind::Spiral, Element::Spiral(s)) => vec![tag, f3(s.length), f3(s.constant), r(s.radius_start), r(s.radius_end), dms(s.theta.to_degrees())],
            (TableKind::Segment, Element::Line(l)) => vec![tag, "Line".into(), f3(l.length), bearing(l.direction), String::new(), String::new(), String::new()],
            (TableKind::Segment, Element::Curve(c)) => vec![tag, "Curve".into(), f3(c.length), String::new(), f3(c.radius), dms(c.delta.to_degrees()), String::new()],
            (TableKind::Segment, Element::Spiral(s)) => vec![tag, "Spiral".into(), f3(s.length), String::new(), String::new(), String::new(), f3(s.constant)],
            _ => unreachable!("covers() picked it"),
        };
        out.push(row);
    }
    (heads, out)
}

/// Column widths: the widest text in each column, measured in the label
/// face's own advances ([`crate::plabel::width`]), plus h of margin on each
/// side. A character-count estimate (0.9·h each) under-measured capitals
/// like `W` and `M` and cut into them (#2442).
pub fn column_widths(heads: &[&str], rows: &[Vec<String>], h: f64) -> Vec<f64> {
    (0..heads.len())
        .map(|j| {
            let widest = rows.iter().map(|r| r[j].as_str()).chain([heads[j]]).map(|s| crate::plabel::width(s, h)).fold(0.0, f64::max);
            widest + 2.0 * h
        })
        .collect()
}

/// A table with its upper-left corner at `origin` on `C-ANNO-TABL`: the
/// title above, a header row, the rows (2h high), and frame lines.
pub fn layout(title: &str, heads: &[&str], rows: &[Vec<String>], origin: [f64; 2], h: f64) -> Vec<EntityType> {
    layout_on(title, heads, rows, origin, h, LAYER_TABLE)
}

/// [`layout`] on `layer` (the point table has its own layer).
pub fn layout_on(title: &str, heads: &[&str], rows: &[Vec<String>], origin: [f64; 2], h: f64, layer: &str) -> Vec<EntityType> {
    let widths = column_widths(heads, rows, h);
    let width: f64 = widths.iter().sum();
    let rh = 2.0 * h;
    let [x0, y0] = origin;
    let n = rows.len() + 1;
    let mut out = vec![text(title.to_owned(), (x0 + width / 2.0, y0 + h / 2.0), 1.2 * h, H::Center, Va::Bottom, layer)];
    for k in 0..=n {
        let y = y0 - k as f64 * rh;
        out.push(line((x0, y), (x0 + width, y), layer));
    }
    let mut x = x0;
    for k in 0..=widths.len() {
        out.push(line((x, y0), (x, y0 - n as f64 * rh), layer));
        if k < widths.len() {
            x += widths[k];
        }
    }
    let all = std::iter::once(heads.iter().map(|s| s.to_string()).collect::<Vec<_>>()).chain(rows.iter().cloned());
    for (i, row) in all.enumerate() {
        let mut x = x0;
        for (j, c) in row.into_iter().enumerate() {
            if !c.is_empty() {
                out.push(text(c, (x + widths[j] / 2.0, y0 - (i as f64 + 0.5) * rh), h, H::Center, Va::Middle, layer));
            }
            x += widths[j];
        }
    }
    out
}

/// Title and entities of one of an alignment's tables.
pub fn table_entities(a: &Alignment, t: &TableDef, h: f64) -> Vec<EntityType> {
    let (heads, rows) = rows(a, t.kind);
    let title = format!("{} Table — {}", t.kind.name(), a.name.as_deref().unwrap_or(""));
    layout(&title, &heads, &rows, t.corner, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use civil_engine::Point;

    /// The sample's Main Road shape: 30° tangent, R 200 turning 40° right.
    fn sample() -> Alignment {
        let p0 = Point::new(0.0, 0.0);
        let p1 = p0.polar(30f64.to_radians(), 300.0);
        let p2 = p1.polar(70f64.to_radians(), 300.0);
        Alignment::new(&AlignmentData { name: Some("Main Road".into()), coord_geom: from_pis(&[Pi::new(p0, None), Pi::new(p1, Some(200.0)), Pi::new(p2, None)]).unwrap(), ..Default::default() }).unwrap()
    }

    #[test]
    fn curve_table_of_the_sample() {
        let (heads, curves) = rows(&sample(), TableKind::Curve);
        assert_eq!(heads, ["Tag", "Radius", "Length", "Delta", "Tangent", "Chord", "Chord Bearing"]);
        assert_eq!(curves, [["C1", "200.000", "139.626", "40°00'00.0\"", "72.794", "136.808", "N 50°00'00.0\" E"]]);
        let (_, lines) = rows(&sample(), TableKind::Line);
        assert_eq!(lines.iter().map(|r| (r[0].as_str(), r[2].as_str())).collect::<Vec<_>>(), [("L1", "N 30°00'00.0\" E"), ("L2", "N 70°00'00.0\" E")]);
        let (heads, seg) = rows(&sample(), TableKind::Segment);
        assert_eq!(heads.len(), 7);
        assert_eq!(seg[1], ["C1", "Curve", "139.626", "", "200.000", "40°00'00.0\"", ""]);
    }

    #[test]
    fn tags_along_two_curves_and_a_spiral_curve() {
        let p = |n, e| Point::new(n, e);
        let pis = [Pi::new(p(0.0, 0.0), None), Pi::new(p(400.0, 0.0), Some(150.0)), Pi { point: p(400.0, 400.0), radius: Some(200.0), spiral_in: 40.0, spiral_out: 40.0, ..Default::default() }, Pi::new(p(800.0, 400.0), Some(100.0)), Pi::new(p(800.0, 900.0), None)];
        let a = Alignment::new(&AlignmentData { coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        assert_eq!(tags(&a), ["L1", "C1", "L2", "S1", "C2", "S2", "L3", "C3", "L4"]);
        let (_, sp) = rows(&a, TableKind::Spiral);
        assert_eq!(sp.iter().map(|r| r[0].as_str()).collect::<Vec<_>>(), ["S1", "S2"]);
        assert_eq!((sp[0][3].as_str(), sp[0][4].as_str(), sp[1][3].as_str(), sp[1][4].as_str()), ("∞", "200.000", "200.000", "∞"));
        assert_eq!(sp[0][2], "89.443"); // A = √(200 · 40)
    }

    #[test]
    fn layout_fits_the_columns() {
        let heads = ["Tag", "Length"];
        let rows = vec![vec!["L1".to_string(), "1234.567".to_string()], vec!["L22".to_string(), "5.000".to_string()]];
        let w = column_widths(&heads, &rows, 2.0);
        // The widest text in each column, measured in the face's advances,
        // plus h of margin on each side.
        assert_eq!(w, [crate::plabel::width("Tag", 2.0) + 4.0, crate::plabel::width("1234.567", 2.0) + 4.0]);
        // Every cell, header included, fits inside its column with its
        // margin: no text is cut off by the frame lines.
        for (j, head) in heads.iter().enumerate() {
            for s in std::iter::once(*head).chain(rows.iter().map(|r| r[j].as_str())) {
                assert!(crate::plabel::width(s, 2.0) <= w[j] - 4.0 + 1e-9, "{s:?} overflows its column");
            }
        }
        let ents = layout("Line Table — A", &heads, &rows, [100.0, 50.0], 2.0);
        let texts: Vec<String> = ents.iter().filter_map(|e| if let EntityType::Text(t) = e { Some(t.value.clone()) } else { None }).collect();
        assert_eq!(texts, ["Line Table — A", "Tag", "Length", "L1", "1234.567", "L22", "5.000"]);
        // 4 horizontal lines (3 rows) and 3 vertical.
        let lines = ents.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
        assert_eq!(lines, 4 + 3);
        assert!(ents.iter().all(|e| e.common().layer == LAYER_TABLE));
    }
}
