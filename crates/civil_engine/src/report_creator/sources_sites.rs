// SPDX-License-Identifier: GPL-3.0-or-later
//! Report Creator sources for site objects: feature line vertices,
//! feature-line gradings (criteria and volumes), parcels and parcel
//! segments.

use super::*;
use crate::featgrade::{self, FeatGrading};
use crate::featureline::{FeatureLine, NodeKind};
use crate::parcel::{self, text::Course, Site};

/// One row per feature line node (PIs and elevation points): station,
/// plan point, elevation and grade to the next node.
pub fn feature_line_rows(lines: &[FeatureLine]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Feature Line"),
        Field::text("Site"),
        Field::int("Point"),
        Field::text("Kind"),
        Field::sta("Station"),
        Field::m("X (Easting)"),
        Field::m("Y (Northing)"),
        Field::m("Elevation"),
        Field::pct("Grade"),
    ]);
    for fl in lines {
        let nodes = fl.profile_nodes();
        for (k, n) in nodes.iter().enumerate() {
            let grade = (k + 1 < nodes.len()).then(|| FeatureLine::grade(&nodes, k, k + 1)).flatten();
            let kind = match n.kind {
                NodeKind::Pi(_) => "PI",
                NodeKind::Elev(_) => "Elevation point",
            };
            r.push(vec![fl.name.clone().into(), fl.site_name().to_owned().into(), (k + 1).into(), kind.into(), n.station.into(), n.e.into(), n.n.into(), n.z.into(), grade.into()]);
        }
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no feature lines (RD_FEATLINE).".into());
    }
    r
}

/// One row per feature-line grading: its line, side, criteria and, with a
/// ground surface, cut, fill and net volumes (with its factors).
pub fn feat_grading_rows(p: &Project, list: &[FeatGrading]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Grading"),
        Field::text("Feature Line"),
        Field::text("Side"),
        Field::text("Criteria"),
        Field::text("Surface"),
        Field::num("Cut", 2, "m³"),
        Field::num("Fill", 2, "m³"),
        Field::num("Net", 2, "m³"),
        Field::num("Area", 2, "m²"),
        Field::text("Problem"),
    ]);
    for g in list {
        let mut row: Vec<Cell> = vec![g.name.clone().into(), g.feature_line.clone().into(), g.side.word().into(), g.target.text().into(), opt_text(g.surface.as_deref())];
        match grading_volumes(p, g) {
            Ok(Some((cut, fill, area))) => {
                let (c, f, net) = featgrade::adjusted(cut, fill, g.cut_factor, g.fill_factor);
                row.extend([c.into(), f.into(), net.into(), area.into(), Cell::Empty]);
            }
            Ok(None) => row.extend([Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, "no ground surface".into()]),
            Err(e) => row.extend([Cell::Empty, Cell::Empty, Cell::Empty, Cell::Empty, e.into()]),
        }
        r.push(row);
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no feature-line gradings (RD_FEATGRADE).".into());
    }
    r
}

/// A grading's (cut, fill, area) against its ground, graded as the project
/// is now; `None` without a ground.
fn grading_volumes(p: &Project, g: &FeatGrading) -> Result<Option<(f64, f64, f64)>, String> {
    let Some(sn) = &g.surface else { return Ok(None) };
    let fl = crate::featureline::find(&p.dir, &g.feature_line)?;
    let ground = p.surface_stored(sn)?;
    let gr = featgrade::build_on(&fl.points3d(0.05), fl.closed, &g.options(), Some(&ground.tin)).map_err(|e| e.to_string())?;
    Ok(Some(featgrade::volumes(&gr, &ground.tin)))
}

/// One row per parcel: site, number, name, kind, use, area (m², ha),
/// perimeter, frontage on right-of-way parcels and centroid.
pub fn parcel_rows(sites: &[Site]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Site"),
        Field::int("Number"),
        Field::text("Name"),
        Field::text("Kind"),
        Field::text("Use"),
        Field::text("Description"),
        Field::num("Area", 2, "m²"),
        Field::num("Area (ha)", 4, "ha"),
        Field::m("Perimeter"),
        Field::m("Frontage"),
        Field::m("Centroid X"),
        Field::m("Centroid Y"),
        Field::int("Segments"),
    ]);
    for s in sites {
        let rows = s.row_rings();
        for sh in s.shapes() {
            let front = if sh.parcel.kind == parcel::Kind::Lot { parcel::geom::ring_perimeter(&parcel::frontage(&sh.ring, &|x| parcel::on_rows(&rows, x))) } else { 0.0 };
            r.push(vec![
                s.name.clone().into(),
                (sh.parcel.number as usize).into(),
                sh.parcel.display_name().into(),
                (if sh.parcel.kind == parcel::Kind::Row { "Right of way" } else { "Lot" }).into(),
                sh.parcel.use_.clone().into(),
                sh.parcel.description.clone().into(),
                sh.area.into(),
                (sh.area / 10_000.0).into(),
                sh.perimeter.into(),
                front.into(),
                sh.centroid[0].into(),
                sh.centroid[1].into(),
                sh.ring.len().into(),
            ]);
        }
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no parcels (RD_PARCEL).".into());
    }
    r
}

/// One row per parcel course (from the north-west corner, clockwise): its
/// bearing and distance, or for an arc radius, length, Δ and chord.
pub fn parcel_segment_rows(sites: &[Site]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Site"),
        Field::int("Parcel"),
        Field::int("Course"),
        Field::text("Kind"),
        Field::new("Bearing", Format::Bearing, 0, None),
        Field::m("Distance"),
        Field::m("Radius"),
        Field::m("Arc Length"),
        Field::new("Delta", Format::Angle, 0, None),
        Field::m("Start X"),
        Field::m("Start Y"),
    ]);
    for s in sites {
        for sh in s.shapes() {
            for (k, c) in parcel::text::courses(&sh.ring).iter().enumerate() {
                let start = c.from();
                let mut row: Vec<Cell> = vec![s.name.clone().into(), (sh.parcel.number as usize).into(), (k + 1).into()];
                match *c {
                    Course::Line { bearing, distance, .. } => row.extend(["Line".into(), bearing.into(), distance.into(), Cell::Empty, Cell::Empty, Cell::Empty]),
                    Course::Arc { radius, length, delta, chord_bearing, chord, .. } => row.extend(["Curve".into(), chord_bearing.into(), chord.into(), radius.into(), length.into(), delta.to_degrees().into()]),
                }
                row.extend([start[0].into(), start[1].into()]);
                r.push(row);
            }
        }
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no parcels (RD_PARCEL).".into());
    }
    r
}
