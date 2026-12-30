// SPDX-License-Identifier: GPL-3.0-or-later
//! Report Creator sources for survey traverses: every observation as read
//! and reduced, and every adjusted station and sideshot.

use super::*;
use crate::survey::angles::format_angle;
use crate::survey::reduce::reduce_obs;
use crate::survey::{survey_out, Traverse, VertKind};

/// One row per observation of every traverse.
pub fn observation_rows(list: &[Traverse]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Traverse"),
        Field::text("Setup"),
        Field::text("Backsight"),
        Field::m("HI"),
        Field::text("Target"),
        Field::text("Role"),
        Field::text("Horizontal Kind"),
        Field::text("Horizontal"),
        Field::text("Vertical"),
        Field::m("Distance"),
        Field::m("HT"),
        Field::m("Horizontal Distance"),
        Field::m("Height Difference"),
        Field::text("Description"),
    ]);
    for t in list {
        let u = t.options.unit;
        for (i, s) in t.setups.iter().enumerate() {
            for (k, o) in s.observations.iter().enumerate() {
                let (hd, dz) = reduce_obs(o, s.hi, &t.options);
                let vert = o.vert.map(|v| format!("{} {}", if o.vert_kind == VertKind::Zenith { "ZA" } else { "VA" }, format_angle(v, u)));
                r.push(vec![
                    t.name.clone().into(),
                    s.station.clone().into(),
                    s.backsight.clone().into(),
                    s.hi.into(),
                    o.target.clone().into(),
                    survey_out::role(t, i, k).into(),
                    o.horiz_kind.label().into(),
                    format_angle(o.horiz, u).into(),
                    vert.unwrap_or_default().into(),
                    o.dist.into(),
                    o.ht.into(),
                    hd.into(),
                    dz.into(),
                    o.desc.clone().into(),
                ]);
            }
        }
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no traverse observations (RD_TRAVERSE).".into());
    }
    r
}

/// One row per adjusted station and sideshot of every adjusted traverse.
pub fn station_rows(list: &[Traverse]) -> RowSet {
    let mut r = RowSet::with(vec![
        Field::text("Traverse"),
        Field::text("Point"),
        Field::text("Kind"),
        Field::text("Method"),
        Field::m("Northing"),
        Field::m("Easting"),
        Field::m("Elevation"),
        Field::m("Unadjusted Northing"),
        Field::m("Unadjusted Easting"),
        Field::num("Std Dev N", 4, "m"),
        Field::num("Std Dev E", 4, "m"),
        Field::text("Description"),
        Field::text("Precision"),
    ]);
    for t in list {
        let Some(a) = &t.result else { continue };
        for s in &a.stations {
            r.push(vec![
                t.name.clone().into(),
                s.name.clone().into(),
                (if s.control { "Control" } else { "Station" }).into(),
                a.method.label().into(),
                s.n.into(),
                s.e.into(),
                s.z.into(),
                s.raw_n.into(),
                s.raw_e.into(),
                s.sn.into(),
                s.se.into(),
                Cell::Empty,
                a.precision_text().into(),
            ]);
        }
        for s in &a.sideshots {
            r.push(vec![
                t.name.clone().into(),
                s.target.clone().into(),
                "Sideshot".into(),
                a.method.label().into(),
                s.n.into(),
                s.e.into(),
                s.z.into(),
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                Cell::Empty,
                s.desc.clone().into(),
                a.precision_text().into(),
            ]);
        }
    }
    if r.rows.is_empty() {
        r.notes.push("The project has no adjusted traverses (RD_TRAVADJUST).".into());
    }
    r
}
