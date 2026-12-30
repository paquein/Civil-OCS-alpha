// SPDX-License-Identifier: GPL-3.0-or-later
//! A water network's run as reports (U2): the node table, the link table,
//! the fittings and valves takeoff and the fire-flow result.

use super::pipecalc::NetResults;
use super::pipenet::PipeNetwork;
use super::waternet::{fittings_list, WaterResults};
use crate::report::{Cell, ColKind, Report};
use crate::report_sources::Meta;

fn header(m: &Meta, title: &str, r: &NetResults, w: &WaterResults, stale: bool) -> Report {
    let mut rep = m
        .report(title, Some(("Network", &r.network)))
        .header("Kind", r.kind.label())
        .header("Scenario", format!("{}{}", w.scenario, w.hour.map_or(String::new(), |h| format!(", pattern hour {h}"))))
        .header("Head loss", w.method.clone())
        .header("Computed", r.date.clone())
        .header("Solution", if w.converged { format!("converged in {} iterations, largest node imbalance {:.1e} m³/s", w.iterations, w.imbalance) } else { format!("DID NOT CONVERGE ({} iterations)", w.iterations) });
    if stale {
        rep = rep.header("Status", "OUT OF DATE: the surface or the network changed since; run RD_WATERRUN again");
    }
    rep
}

fn flags(f: &[String]) -> Cell {
    f.join("; ").into()
}

/// One row per node: elevation, demand, head, pressure (m and kPa).
pub fn node_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let w = r.water.clone().unwrap_or_default();
    let mut rep = header(m, "Water Network Nodes", r, &w, stale)
        .col("Node", ColKind::Text)
        .col("Fitting", ColKind::Text)
        .col("Source", ColKind::Text)
        .col("Elevation", ColKind::metres())
        .col_total("Demand", ColKind::num(3, "l/s"))
        .col("Head", ColKind::metres())
        .col("Pressure", ColKind::num(2, "m"))
        .col("Pressure kPa", ColKind::num(1, "kPa"))
        .col("Flags", ColKind::Text);
    for n in &w.nodes {
        rep.row(vec![n.id.clone().into(), n.fitting.clone().into(), n.source.clone().into(), n.elevation.into(), (n.demand * 1000.0).into(), n.head.into(), n.pressure.into(), n.kpa().into(), flags(&n.flags)]);
    }
    for t in &w.warnings {
        rep.note(t.clone());
    }
    rep.note("Pressure is head less the node's elevation (the pipe centre unless set), 1 m of water = 9.81 kPa. Demand: base × pattern × scenario factor; a negative demand is an inflow.");
    rep
}

/// One row per link: pipes, then valves, PRVs and pumps.
pub fn link_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let w = r.water.clone().unwrap_or_default();
    let mut rep = header(m, "Water Network Links", r, &w, stale)
        .col("Link", ColKind::Text)
        .col("Kind", ColKind::Text)
        .col("From", ColKind::Text)
        .col("To", ColKind::Text)
        .col("Size", ColKind::Text)
        .col("D", ColKind::num(0, "mm"))
        .col("Material", ColKind::Text)
        .col_total("Length", ColKind::metres())
        .col("C", ColKind::num(0, ""))
        .col("Q", ColKind::num(3, "l/s"))
        .col("V", ColKind::num(3, "m/s"))
        .col("Headloss", ColKind::num(3, "m"))
        .col("Headloss/km", ColKind::num(3, "m/km"))
        .col("Status", ColKind::Text)
        .col("Flags", ColKind::Text);
    for l in &w.links {
        let q = if l.q.abs() < 1e-6 { 0.0 } else { l.q * 1000.0 };
        rep.row(vec![
            l.id.clone().into(),
            l.kind.clone().into(),
            l.from.clone().into(),
            l.to.clone().into(),
            l.size.clone().into(),
            (l.d * 1000.0).into(),
            l.material.clone().into(),
            l.length.into(),
            l.c.into(),
            q.into(),
            l.v.into(),
            l.headloss.into(),
            l.per_km.into(),
            l.status.clone().into(),
            flags(&l.flags),
        ]);
    }
    rep.note("Q is positive from → to; a pump's head loss is negative (the head it adds). Valves, PRVs and pumps are at their node, on its downstream pipe (To).");
    rep
}

/// Fittings, valves and appurtenances by type and size (no run needed).
pub fn fittings_table(m: &Meta, name: &str, net: &PipeNetwork) -> Report {
    let mut rep = m.report("Water Network Fittings", Some(("Network", name))).header("Kind", net.kind.label()).col("Item", ColKind::Text).col("Size", ColKind::Text).col_total("Count", ColKind::num(0, "")).col("Where", ColKind::Text);
    for f in fittings_list(net) {
        let mut at = f.at.iter().take(12).cloned().collect::<Vec<_>>().join(", ");
        if f.at.len() > 12 {
            at.push_str(&format!(", … {} more", f.at.len() - 12));
        }
        rep.row(vec![f.item.into(), f.size.into(), f.count.into(), at.into()]);
    }
    rep.note("Tees, crosses, reducers, horizontal bends and caps follow from the pipes at each node; vertical bends from each pipe's profile (turns beyond the material's joint deflection, at the nearest standard angle); air valves and drains at the profile's high and low points. Sizes are nominal (a reducer or branch: larger x smaller).");
    rep
}

/// The fire-flow result (empty without a FIRE run).
pub fn fire_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let w = r.water.clone().unwrap_or_default();
    let mut rep = header(m, "Water Network Fire Flow", r, &w, stale).col("Hydrant", ColKind::Text).col("Fire Flow", ColKind::num(1, "l/s")).col("Residual", ColKind::num(2, "m")).col("Required", ColKind::num(2, "m")).col("Result", ColKind::Text).col("Lowest Node", ColKind::Text).col("Lowest Pressure", ColKind::num(2, "m"));
    match &w.fire {
        Some(f) => rep.row(vec![
            f.hydrant.clone().into(),
            (f.flow * 1000.0).into(),
            f.residual.into(),
            f.required.into(),
            if f.ok { "OK".into() } else { "FAILS: residual under the required pressure".into() },
            f.lowest_node.clone().into(),
            f.lowest_pressure.into(),
        ]),
        None => rep.note("No fire-flow run: RD_WATERRUN <network> SCENARIO=FIRE HYDRANT=<node> [FLOW=<l/s>]."),
    }
    rep
}
