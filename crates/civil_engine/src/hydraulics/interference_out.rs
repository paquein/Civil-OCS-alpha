// SPDX-License-Identifier: GPL-3.0-or-later
//! The interference check (U3) as reports: the conflicts (one row per
//! finding with its suggested fix) and the crossings (every crossing of two
//! networks' pipes with both elevations, OK or not).

use super::interference::{ConflictSet, PartRef};
use crate::report::{Cell, ColKind, Report};
use crate::report_sources::Meta;

fn header(m: &Meta, title: &str, s: &ConflictSet, stale: bool) -> Report {
    let mut rep = m
        .report(title, Some(("Networks", &s.networks.join(", "))))
        .header("Surface", if s.options.surface.is_empty() { "none (cover not checked)".to_owned() } else { s.options.surface.clone() })
        .header("Alignment", if s.options.alignment.is_empty() { "none".to_owned() } else { s.options.alignment.clone() })
        .header("Checked", s.date.clone())
        .header("Rules", s.rules_note.clone());
    if stale {
        rep = rep.header("Status", "OUT OF DATE: a network, the surface or the rules changed since; run RD_CONFLICTS again");
    }
    rep
}

fn part(p: Option<&PartRef>) -> Cell {
    p.map_or(Cell::Empty, |p| p.label().into())
}

/// One row per conflict.
pub fn conflicts_table(m: &Meta, s: &ConflictSet, stale: bool) -> Report {
    let mut rep = header(m, "Utility Conflicts", s, stale);
    for (h, k) in [
        ("Id", ColKind::Text),
        ("Type", ColKind::Text),
        ("What", ColKind::Text),
        ("Networks", ColKind::Text),
        ("Part A", ColKind::Text),
        ("Part B", ColKind::Text),
        ("Station", ColKind::station()),
        ("Offset", ColKind::metres()),
        ("X", ColKind::metres()),
        ("Y", ColKind::metres()),
        ("Z", ColKind::metres()),
        ("Direction", ColKind::Text),
        ("Measured", ColKind::metres()),
        ("Required", ColKind::metres()),
        ("Fix", ColKind::Text),
    ] {
        rep = rep.col(h, k);
    }
    for c in &s.conflicts {
        rep.row(vec![
            c.id.clone().into(),
            c.kind.word().into(),
            c.what.clone().into(),
            c.networks().into(),
            part(Some(&c.a)),
            part(c.b.as_ref()),
            c.station.into(),
            c.offset.into(),
            c.x.into(),
            c.y.into(),
            c.z.into(),
            c.direction.clone().into(),
            c.measured.into(),
            c.required.into(),
            c.fix.text.clone().into(),
        ]);
    }
    for n in &s.notes {
        rep.note(n.clone());
    }
    if s.conflicts.is_empty() {
        rep.note("No conflicts.");
    }
    rep
}

/// One row per crossing between networks.
pub fn crossings_table(m: &Meta, s: &ConflictSet, stale: bool) -> Report {
    let mut rep = header(m, "Utility Crossings", s, stale);
    for (h, k) in [
        ("Network A", ColKind::Text),
        ("Pipe A", ColKind::Text),
        ("OD A", ColKind::num(0, "mm")),
        ("Invert A", ColKind::metres()),
        ("Centre A", ColKind::metres()),
        ("Network B", ColKind::Text),
        ("Pipe B", ColKind::Text),
        ("OD B", ColKind::num(0, "mm")),
        ("Invert B", ColKind::metres()),
        ("Centre B", ColKind::metres()),
        ("Station", ColKind::station()),
        ("X", ColKind::metres()),
        ("Y", ColKind::metres()),
        ("Angle", ColKind::num(1, "°")),
        ("Clear", ColKind::metres()),
        ("Required", ColKind::metres()),
        ("Status", ColKind::Text),
    ] {
        rep = rep.col(h, k);
    }
    for c in &s.crossings {
        rep.row(vec![
            c.a.network.clone().into(),
            c.a.id.clone().into(),
            (c.a.od * 1000.0).into(),
            c.inv_a.into(),
            c.a.z.into(),
            c.b.network.clone().into(),
            c.b.id.clone().into(),
            (c.b.od * 1000.0).into(),
            c.inv_b.into(),
            c.b.z.into(),
            c.station.into(),
            c.x.into(),
            c.y.into(),
            c.angle.into(),
            c.clear.into(),
            c.required.into(),
            if c.ok { "OK".to_owned() } else { format!("conflict {}", c.conflict) }.into(),
        ]);
    }
    if s.crossings.is_empty() {
        rep.note("No crossings between the networks checked.");
    }
    rep
}
