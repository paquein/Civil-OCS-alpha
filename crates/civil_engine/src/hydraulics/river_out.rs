// SPDX-License-Identifier: GPL-3.0-or-later
//! A river's results as reports (HEC-RAS's standard tables): the profile
//! output table (one row per section per profile: Q, min channel
//! elevation, WS, critical WS, EGL, EG slope, channel velocity, area, top
//! width, Froude) and the cross section table (every column of
//! [`super::river::XsResult`], with the flow split and the warnings).

use super::river::{RiverModel, RiverResults};
use crate::report::{Cell, ColKind, Report};
use crate::report_sources::Meta;

fn header(m: &Meta, title: &str, name: &str, model: &RiverModel, r: &RiverResults, stale: bool) -> Report {
    let mut rep = m
        .report(title, Some(("River", name)))
        .header("Alignment", r.alignment.clone())
        .header("Cross sections", format!("{} on {}", r.group, r.surface))
        .header("Regime", r.regime.label())
        .header("Stationing", format!("stations grow {}", model.stationing.label()))
        .header("Computed", r.date.clone());
    if stale {
        rep = rep.header("Status", "OUT OF DATE: the surface, sample lines, alignment or model changed since; run RD_RIVERRUN again");
    }
    rep
}

fn notes(rep: &mut Report, r: &RiverResults) {
    for w in &r.warnings {
        rep.note(w.clone());
    }
    for p in &r.profiles {
        if let Some(e) = &p.error {
            rep.note(format!("{}: not computed ({e}).", p.name));
        }
        for j in &p.jumps {
            rep.note(format!(
                "{}: hydraulic jump at {} (between {} and {}), WS {:.3} → {:.3} m.",
                p.name,
                crate::format::format_station(j.station, 2),
                crate::format::format_station(j.from_station, 2),
                crate::format::format_station(j.to_station, 2),
                j.ws_before,
                j.ws_after
            ));
        }
    }
}

/// HEC-RAS's Profile Output Table (Standard Table 1).
pub fn profile_table(m: &Meta, name: &str, model: &RiverModel, r: &RiverResults, stale: bool) -> Report {
    let mut rep = header(m, "River Profile Output Table", name, model, r, stale)
        .col("River Sta", ColKind::station())
        .col("Profile", ColKind::Text)
        .col("Q Total", ColKind::num(3, "m³/s"))
        .col("Min Ch El", ColKind::metres())
        .col("W.S. Elev", ColKind::metres())
        .col("Crit W.S.", ColKind::metres())
        .col("E.G. Elev", ColKind::metres())
        .col("E.G. Slope", ColKind::num(6, "m/m"))
        .col("Vel Chnl", ColKind::num(3, "m/s"))
        .col("Flow Area", ColKind::num(3, "m²"))
        .col("Top Width", ColKind::metres())
        .col("Froude # Chl", ColKind::num(3, ""));
    for p in &r.profiles {
        rep.group(p.name.clone());
        for x in &p.xs {
            rep.row(vec![
                x.station.into(),
                p.name.clone().into(),
                x.q.into(),
                x.min_el.into(),
                x.ws.into(),
                x.crit_ws.into(),
                x.egl.into(),
                x.eg_slope.into(),
                x.v_split[1].into(),
                x.area.into(),
                x.top_width.into(),
                x.froude.into(),
            ]);
        }
    }
    notes(&mut rep, r);
    rep
}

/// HEC-RAS's cross section output, one row per section per profile.
pub fn xs_table(m: &Meta, name: &str, model: &RiverModel, r: &RiverResults, stale: bool) -> Report {
    let mut rep = header(m, "River Cross Section Table", name, model, r, stale).col("River Sta", ColKind::station()).col("Profile", ColKind::Text);
    for (h, k) in [
        ("Q Total", ColKind::num(3, "m³/s")),
        ("W.S. Elev", ColKind::metres()),
        ("Crit W.S.", ColKind::metres()),
        ("E.G. Elev", ColKind::metres()),
        ("Vel Head", ColKind::metres()),
        ("E.G. Slope", ColKind::num(6, "m/m")),
        ("Alpha", ColKind::num(3, "")),
        ("Frctn Loss", ColKind::metres()),
        ("C & E Loss", ColKind::metres()),
        ("Reach Len", ColKind::metres()),
        ("Q LOB", ColKind::num(3, "m³/s")),
        ("Q Channel", ColKind::num(3, "m³/s")),
        ("Q ROB", ColKind::num(3, "m³/s")),
        ("Area LOB", ColKind::num(3, "m²")),
        ("Area Channel", ColKind::num(3, "m²")),
        ("Area ROB", ColKind::num(3, "m²")),
        ("Vel LOB", ColKind::num(3, "m/s")),
        ("Vel Channel", ColKind::num(3, "m/s")),
        ("Vel ROB", ColKind::num(3, "m/s")),
        ("Top W LOB", ColKind::metres()),
        ("Top W Channel", ColKind::metres()),
        ("Top W ROB", ColKind::metres()),
        ("Froude", ColKind::num(3, "")),
        ("Left Edge", ColKind::metres()),
        ("Right Edge", ColKind::metres()),
        ("Regime", ColKind::Text),
        ("Warnings", ColKind::Text),
    ] {
        rep = rep.col(h, k);
    }
    for p in &r.profiles {
        rep.group(p.name.clone());
        for x in &p.xs {
            let mut row: Vec<Cell> = vec![x.station.into(), p.name.clone().into()];
            for v in [x.q, x.ws, x.crit_ws, x.egl, x.velocity_head, x.eg_slope, x.alpha, x.friction_loss, x.ce_loss, x.reach_length] {
                row.push(v.into());
            }
            for arr in [x.q_split, x.area_split, x.v_split, x.top_width_split] {
                row.extend(arr.iter().map(|v| Cell::from(*v)));
            }
            row.push(x.froude.into());
            row.push(x.edges[0].into());
            row.push(x.edges[1].into());
            row.push(if x.supercritical { "supercritical" } else { "subcritical" }.into());
            row.push(x.warnings.join(" ").into());
            rep.row(row);
        }
    }
    notes(&mut rep, r);
    rep
}

/// The culverts and weirs (H5): one row per structure per profile.
pub fn structure_table(m: &Meta, name: &str, model: &RiverModel, r: &RiverResults, stale: bool) -> Report {
    let mut rep = header(m, "River Structure Table", name, model, r, stale)
        .col("Structure", ColKind::Text)
        .col("Type", ColKind::Text)
        .col("River Sta", ColKind::station())
        .col("Profile", ColKind::Text)
        .col("Q Total", ColKind::num(3, "m³/s"))
        .col("Q Structure", ColKind::num(3, "m³/s"))
        .col("Q Road", ColKind::num(3, "m³/s"))
        .col("Headwater E.G.", ColKind::metres())
        .col("W.S. Upstream", ColKind::metres())
        .col("Tailwater", ColKind::metres())
        .col("Control", ColKind::Text)
        .col("HW Inlet", ColKind::metres())
        .col("HW Outlet", ColKind::metres())
        .col("Barrel Vel", ColKind::num(3, "m/s"))
        .col("Submergence", ColKind::num(3, ""))
        .col("Warnings", ColKind::Text);
    for p in &r.profiles {
        for s in &p.structures {
            rep.row(vec![
                s.name.clone().into(),
                s.kind.clone().into(),
                s.station.into(),
                p.name.clone().into(),
                s.q.into(),
                s.q_structure.into(),
                s.q_road.into(),
                s.hw.into(),
                s.ws_up.into(),
                s.tw.into(),
                s.control.clone().into(),
                s.hw_inlet.into(),
                s.hw_outlet.into(),
                s.velocity.into(),
                s.submergence.into(),
                s.warnings.join(" ").into(),
            ]);
        }
    }
    for s in &model.structures {
        rep.note(format!("{} '{}' at {}: {}.", s.kind_label(), s.name, crate::format::format_station(s.station, 2), s.text()));
    }
    if model.structures.is_empty() {
        rep.note("The river has no culverts or weirs (RD_RIVER <name> CULVERT ADD or WEIR ADD).");
    }
    notes(&mut rep, r);
    rep
}
