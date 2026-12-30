// SPDX-License-Identifier: GPL-3.0-or-later
//! Parcels in the drawing (Civil 3D's parcel styles and labels): a site's
//! segments as lines and arcs on `C-PROP-LINE`; each parcel's area label
//! (name, m², ha, use) at its seed and, when the site asks for them,
//! segment labels on `C-PROP-LABL`: a line's bearing over its distance,
//! an arc's R, L and Δ over its chord, or the table tag (`L1`, `C1`); and
//! parcel area, line and curve tables on `C-PROP`. Every entity is tagged
//! with its site (`PARCEL`, tables `PTABLE`), so a redraw replaces it.

use civil_engine::parcel::bearing::{azimuth_text, dms_deg, of_course, quadrant};
use civil_engine::parcel::geom::{self, Seg, P2};
use civil_engine::parcel::{SegStyle, Site};
use ocs_plugin_api::host::codec::entities::{Arc, Line, Text, TextHorizontalAlignment, TextVerticalAlignment};
use ocs_plugin_api::host::codec::types::Vector3;
use ocs_plugin_api::host::EntityType;

use crate::draw::Tag;

/// Parcel tables (area, line, curve).
pub const LAYER_PROP: &str = "C-PROP";
/// Area and segment labels.
pub const LAYER_PROP_LABL: &str = "C-PROP-LABL";
/// Parcel segments (lot lines).
pub const LAYER_PROP_LINE: &str = "C-PROP-LINE";

/// The tag of a site's lines and labels.
pub fn tag(site: &str) -> Tag {
    Tag::bare("PARCEL", site)
}

/// The tag of one of a site's tables (`AREA`, `LINE`, `CURVE`).
pub fn table_tag(site: &str, kind: &str) -> Tag {
    Tag::bare("PTABLE", &format!("{site}/{kind}"))
}

fn v3(p: P2) -> Vector3 {
    Vector3::new(p[0], p[1], 0.0)
}

/// A segment as a line or arc entity on `layer`.
pub fn segment_entity(s: &Seg, layer: &str) -> EntityType {
    if s.is_arc() {
        let c = s.center();
        // The host's arcs run counter-clockwise from start to end.
        let (from, to) = if s.sweep() > 0.0 { (s.a, s.b) } else { (s.b, s.a) };
        let ang = |p: P2| (p[1] - c[1]).atan2(p[0] - c[0]);
        let mut a = Arc::from_center_radius_angles(v3(c), s.radius(), ang(from), ang(to));
        a.common.layer = layer.into();
        EntityType::Arc(a)
    } else {
        let mut l = Line::from_points(v3(s.a), v3(s.b));
        l.common.layer = layer.into();
        EntityType::Line(l)
    }
}

/// A centred text at `at`, turned `rot` radians, on `layer`.
fn text(value: String, at: P2, h: f64, rot: f64, layer: &str) -> EntityType {
    let p = v3(at);
    let mut t = Text::with_value(value, p).with_height(h).with_rotation(rot);
    t.horizontal_alignment = TextHorizontalAlignment::Center;
    t.vertical_alignment = TextVerticalAlignment::Middle;
    t.alignment_point = Some(p);
    t.common.layer = layer.into();
    EntityType::Text(t)
}

/// The angle a label along direction `d` reads at, kept upright.
fn upright(d: P2) -> f64 {
    let mut a = d[1].atan2(d[0]);
    if a > std::f64::consts::FRAC_PI_2 + 1e-9 {
        a -= std::f64::consts::PI;
    } else if a <= -std::f64::consts::FRAC_PI_2 + 1e-9 {
        a += std::f64::consts::PI;
    }
    a
}

/// The two lines of a segment's label: above and below it.
pub fn segment_label_text(s: &Seg, style: SegStyle, tag: Option<&str>) -> (String, Option<String>) {
    if style == SegStyle::Tag {
        if let Some(t) = tag {
            return (t.to_owned(), None);
        }
    }
    let bearing = |az: f64| if style == SegStyle::Azimuth { azimuth_text(az) } else { quadrant(az) };
    let az = of_course(s.a, s.b);
    if s.is_arc() {
        (format!("R={:.3} L={:.3} Δ={}", s.radius(), s.length(), dms_deg(s.sweep().abs().to_degrees())), Some(format!("Ch {} {:.3}", bearing(az), s.chord())))
    } else {
        (bearing(az), Some(format!("{:.3}", s.chord())))
    }
}

/// A site's drawing: segments, area labels and (when asked) segment labels.
pub fn site_entities(site: &Site, h: f64) -> Vec<EntityType> {
    let mut out: Vec<EntityType> = site.segments.iter().map(|s| segment_entity(s, LAYER_PROP_LINE)).collect();
    let shapes = site.shapes();
    if site.labels.area {
        for sh in &shapes {
            let mut lines = vec![sh.parcel.display_name(), format!("{:.2} m²", sh.area), format!("{:.4} ha", sh.area / 10_000.0)];
            if !sh.parcel.use_.is_empty() {
                lines.push(sh.parcel.use_.clone());
            }
            let n = lines.len() as f64;
            for (k, l) in lines.into_iter().enumerate() {
                let y = sh.parcel.seed[1] + (n - 1.0) / 2.0 * 1.6 * h - k as f64 * 1.6 * h;
                out.push(text(l, [sh.parcel.seed[0], y], if k == 0 { 1.2 * h } else { h }, 0.0, LAYER_PROP_LABL));
            }
        }
    }
    if site.labels.segments {
        let tags = site.tags();
        for (s, t) in &tags {
            out.extend(segment_label(s, site.labels.style, Some(t), h));
        }
    }
    out
}

/// One segment's label entities at its middle, above and below it.
pub fn segment_label(s: &Seg, style: SegStyle, tag: Option<&str>, h: f64) -> Vec<EntityType> {
    let m = s.mid();
    let d = if s.is_arc() { geom::unit(geom::sub(s.point_at(0.5 + 1e-3), s.point_at(0.5 - 1e-3))) } else { geom::unit(geom::sub(s.b, s.a)) };
    let rot = upright(d);
    let up = [-rot.sin(), rot.cos()];
    let (top, bottom) = segment_label_text(s, style, tag);
    let mut out = Vec::new();
    match bottom {
        Some(b) => {
            out.push(text(top, geom::add(m, geom::scale(up, 0.9 * h)), h, rot, LAYER_PROP_LABL));
            out.push(text(b, geom::sub(m, geom::scale(up, 0.9 * h)), h, rot, LAYER_PROP_LABL));
        }
        None => out.push(text(top, geom::add(m, geom::scale(up, 0.9 * h)), h, rot, LAYER_PROP_LABL)),
    }
    out
}

/// What a parcel table holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Area,
    Line,
    Curve,
}

impl TableKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "AREA" | "AREAS" => Some(Self::Area),
            "LINE" | "LINES" => Some(Self::Line),
            "CURVE" | "CURVES" | "ARC" | "ARCS" => Some(Self::Curve),
            _ => None,
        }
    }
    pub fn word(self) -> &'static str {
        match self {
            Self::Area => "AREA",
            Self::Line => "LINE",
            Self::Curve => "CURVE",
        }
    }
    pub const ALL: [TableKind; 3] = [Self::Area, Self::Line, Self::Curve];

    /// Where `site` keeps this table (its upper-left corner), once placed.
    pub fn place(self, site: &Site) -> Option<P2> {
        match self {
            Self::Area => site.tables.area,
            Self::Line => site.tables.line,
            Self::Curve => site.tables.curve,
        }
    }

    /// Write this table's place down in `site`.
    pub fn set_place(self, site: &mut Site, at: P2) {
        match self {
            Self::Area => site.tables.area = Some(at),
            Self::Line => site.tables.line = Some(at),
            Self::Curve => site.tables.curve = Some(at),
        }
    }
}

/// A table's title, headings and rows.
pub fn table_rows(site: &Site, kind: TableKind) -> (String, Vec<&'static str>, Vec<Vec<String>>) {
    match kind {
        TableKind::Area => {
            let rows = site
                .shapes()
                .iter()
                .map(|s| vec![s.parcel.number.to_string(), s.parcel.display_name(), s.parcel.use_.clone(), format!("{:.2}", s.area), format!("{:.4}", s.area / 10_000.0), format!("{:.3}", s.perimeter)])
                .collect();
            (format!("Parcel Area Table — {}", site.name), vec!["Parcel", "Name", "Use", "Area (m²)", "Area (ha)", "Perimeter (m)"], rows)
        }
        TableKind::Line => {
            let rows = site.tags().into_iter().filter(|(s, _)| !s.is_arc()).map(|(s, t)| vec![t, quadrant(of_course(s.a, s.b)), format!("{:.3}", s.chord())]).collect();
            (format!("Line Table — {}", site.name), vec!["Line", "Bearing", "Distance (m)"], rows)
        }
        TableKind::Curve => {
            let rows = site
                .tags()
                .into_iter()
                .filter(|(s, _)| s.is_arc())
                .map(|(s, t)| vec![t, format!("{:.3}", s.radius()), format!("{:.3}", s.length()), dms_deg(s.sweep().abs().to_degrees()), quadrant(of_course(s.a, s.b)), format!("{:.3}", s.chord())])
                .collect();
            (format!("Curve Table — {}", site.name), vec!["Curve", "Radius (m)", "Length (m)", "Delta", "Chord Bearing", "Chord (m)"], rows)
        }
    }
}

/// A table drawn with its upper-left corner at `at`, on `C-PROP`.
pub fn table_entities(site: &Site, kind: TableKind, at: P2, h: f64) -> Vec<EntityType> {
    let (title, heads, rows) = table_rows(site, kind);
    crate::geotable::layout_on(&title, &heads, &rows, at, h, LAYER_PROP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::parcel::geom::Seg;

    fn site() -> Site {
        let mut s = Site::new("S");
        let q = [[0.0, 0.0], [20.0, 0.0], [20.0, 30.0], [0.0, 30.0]];
        let mut ring: Vec<Seg> = (0..4).map(|i| Seg::line(q[i], q[(i + 1) % 4])).collect();
        ring[2] = Seg::arc([20.0, 30.0], [0.0, 30.0], 1.0);
        s.add_segments(&ring);
        s.resolve();
        s
    }

    fn texts(es: &[EntityType]) -> Vec<String> {
        es.iter()
            .filter_map(|e| match e {
                EntityType::Text(t) => Some(t.value.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn segments_area_and_segment_labels() {
        let mut s = site();
        let es = site_entities(&s, 2.0);
        // Three lines, one arc, three area label lines.
        assert_eq!(es.iter().filter(|e| matches!(e, EntityType::Line(_))).count(), 3);
        let arc = es.iter().find_map(|e| if let EntityType::Arc(a) = e { Some(a.clone()) } else { None }).unwrap();
        assert!((arc.radius - 10.0).abs() < 1e-9 && arc.common.layer == LAYER_PROP_LINE);
        assert!((arc.start_angle - 0.0).abs() < 1e-9 && (arc.end_angle - std::f64::consts::PI).abs() < 1e-9, "{arc:?}");
        assert_eq!(texts(&es), ["Lot 1", "757.08 m²", "0.0757 ha"]);
        s.labels.segments = true;
        let t = texts(&site_entities(&s, 2.0));
        assert!(t.contains(&"N 90°00'00\" E".to_owned()) && t.contains(&"20.000".to_owned()), "{t:?}");
        assert!(t.contains(&"R=10.000 L=31.416 Δ=180°00'00\"".to_owned()) && t.contains(&"Ch S 90°00'00\" W 20.000".to_owned()), "{t:?}");
        s.labels.style = SegStyle::Tag;
        let t = texts(&site_entities(&s, 2.0));
        assert!(t.contains(&"L1".to_owned()) && t.contains(&"C1".to_owned()), "{t:?}");
        s.labels.style = SegStyle::Azimuth;
        assert!(texts(&site_entities(&s, 2.0)).contains(&"90°00'00\"".to_owned()));
        // Every label is upright.
        for e in site_entities(&s, 2.0) {
            if let EntityType::Text(t) = e {
                assert!(t.rotation.abs() <= std::f64::consts::FRAC_PI_2 + 1e-9, "{}", t.rotation);
            }
        }
    }

    #[test]
    fn area_line_and_curve_tables() {
        let s = site();
        let area = texts(&table_entities(&s, TableKind::Area, [100.0, 0.0], 2.0));
        assert_eq!(area[0], "Parcel Area Table — S");
        assert!(area.contains(&"757.08".to_owned()) && area.contains(&"0.0757".to_owned()), "{area:?}");
        let lines = texts(&table_entities(&s, TableKind::Line, [100.0, 0.0], 2.0));
        assert!(lines.contains(&"L3".to_owned()) && !lines.contains(&"L4".to_owned()), "{lines:?}");
        let curves = texts(&table_entities(&s, TableKind::Curve, [100.0, 0.0], 2.0));
        assert!(curves.contains(&"C1".to_owned()) && curves.contains(&"180°00'00\"".to_owned()), "{curves:?}");
        assert!(table_entities(&s, TableKind::Curve, [0.0, 0.0], 2.0).iter().all(|e| e.common().layer == LAYER_PROP));
        assert_eq!(TableKind::parse("curves"), Some(TableKind::Curve));
    }
}
