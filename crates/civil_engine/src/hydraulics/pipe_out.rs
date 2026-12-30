// SPDX-License-Identifier: GPL-3.0-or-later
//! A pipe network's results as reports (H4): the pipe table, the
//! structure table and the violations list.

use super::pipecalc::NetResults;
use crate::report::{Cell, ColKind, Report};
use crate::report_sources::Meta;

fn header(m: &Meta, title: &str, r: &NetResults, stale: bool) -> Report {
    let mut rep = m
        .report(title, Some(("Network", &r.network)))
        .header("Kind", r.kind.label())
        .header("Surface", if r.surface.is_empty() { "none (rims as set)".to_owned() } else { r.surface.clone() })
        .header("Tailwater", r.tailwater.clone())
        .header("Computed", format!("{}{}", r.date, if r.design { " (design: sized and inverts reset)" } else { "" }));
    if stale {
        rep = rep.header("Status", "OUT OF DATE: the surface or the network changed since; run RD_PIPERUN again");
    }
    rep
}

/// A result's outside height (results before U1: the rise).
pub fn outside(p: &super::pipecalc::PipeResult) -> f64 {
    if p.outside > 0.0 { p.outside } else { p.rise }
}

fn notes(rep: &mut Report, r: &NetResults) {
    for w in &r.warnings {
        rep.note(w.clone());
    }
}

/// One row per pipe.
pub fn pipe_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let mut rep = header(m, "Pipe Network Pipes", r, stale);
    for (h, k) in [
        ("Pipe", ColKind::Text),
        ("From", ColKind::Text),
        ("To", ColKind::Text),
        ("Size", ColKind::Text),
        ("Material", ColKind::Text),
        ("ID", ColKind::num(0, "mm")),
        ("OD", ColKind::num(0, "mm")),
        ("Length", ColKind::metres()),
        ("Slope", ColKind::num(3, "%")),
        ("Inv Up", ColKind::metres()),
        ("Inv Down", ColKind::metres()),
        ("Q", ColKind::num(4, "m³/s")),
        ("Q Full", ColKind::num(4, "m³/s")),
        ("Q/Qfull", ColKind::num(3, "")),
        ("Normal Depth", ColKind::metres()),
        ("Critical Depth", ColKind::metres()),
        ("Velocity", ColKind::num(3, "m/s")),
        ("Froude", ColKind::num(3, "")),
        ("HGL Up", ColKind::metres()),
        ("HGL Down", ColKind::metres()),
        ("EGL Up", ColKind::metres()),
        ("EGL Down", ColKind::metres()),
        ("Cover Up", ColKind::metres()),
        ("Cover Down", ColKind::metres()),
        ("Flags", ColKind::Text),
    ] {
        rep = rep.col(h, k);
    }
    for p in &r.pipes {
        rep.row(vec![
            p.id.clone().into(),
            p.from.clone().into(),
            p.to.clone().into(),
            p.size.clone().into(),
            p.material.clone().into(),
            (p.rise * 1000.0).into(),
            (outside(p) * 1000.0).into(),
            p.length.into(),
            (p.slope * 100.0).into(),
            p.inv_up.into(),
            p.inv_dn.into(),
            p.q.into(),
            p.q_full.into(),
            p.q_ratio.into(),
            p.normal_depth.into(),
            p.critical_depth.into(),
            p.velocity.into(),
            p.froude.into(),
            p.hgl_up.into(),
            p.hgl_dn.into(),
            p.egl_up.into(),
            p.egl_dn.into(),
            p.cover_up.into(),
            p.cover_dn.into(),
            p.flags.join("; ").into(),
        ]);
    }
    notes(&mut rep, r);
    rep
}

/// One row per structure.
pub fn structure_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let mut rep = header(m, "Pipe Network Structures", r, stale);
    for (h, k) in [
        ("Structure", ColKind::Text),
        ("Kind", ColKind::Text),
        ("Easting", ColKind::metres()),
        ("Northing", ColKind::metres()),
        ("Rim", ColKind::metres()),
        ("Inv In", ColKind::metres()),
        ("Inv Out", ColKind::metres()),
        ("Floor", ColKind::metres()),
        ("Depth", ColKind::metres()),
        ("Q", ColKind::num(4, "m³/s")),
        ("HGL", ColKind::metres()),
        ("EGL", ColKind::metres()),
        ("K", ColKind::num(2, "")),
        ("Loss", ColKind::num(3, "m")),
        ("Flags", ColKind::Text),
    ] {
        rep = rep.col(h, k);
    }
    for s in &r.structures {
        rep.row(vec![
            s.id.clone().into(),
            s.kind.clone().into(),
            s.x.into(),
            s.y.into(),
            s.rim.into(),
            s.inv_in.into(),
            s.inv_out.into(),
            s.bottom.into(),
            s.depth.into(),
            s.q.into(),
            s.hgl.into(),
            s.egl.into(),
            s.k.into(),
            s.loss.into(),
            s.flags.join("; ").into(),
        ]);
    }
    notes(&mut rep, r);
    rep
}

/// Every rule a part breaks.
pub fn violations_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let mut rep = header(m, "Pipe Network Violations", r, stale).col("Object", ColKind::Text).col("Id", ColKind::Text).col("Violation", ColKind::Text);
    for v in &r.violations {
        rep.row(vec![Cell::from(v.object.clone()), v.id.clone().into(), v.text.clone().into()]);
    }
    if r.violations.is_empty() {
        rep.note("No violations.");
    }
    notes(&mut rep, r);
    rep
}

/// The storm sewer design table (rational method, H5): one row per pipe
/// in flow order, with its upstream structure.
pub fn storm_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let mut rep = header(m, "Storm Sewer Design", r, stale);
    if !r.rational.is_empty() {
        rep = rep.header("Runoff", r.rational.clone());
    }
    for (h, k) in [
        ("Structure", ColKind::Text),
        ("Pipe", ColKind::Text),
        ("A", ColKind::num(4, "ha")),
        ("C", ColKind::num(3, "")),
        ("C·A", ColKind::num(4, "ha")),
        ("ΣA", ColKind::num(4, "ha")),
        ("ΣC·A", ColKind::num(4, "ha")),
        ("Tc", ColKind::num(2, "min")),
        ("i", ColKind::num(1, "mm/h")),
        ("Base Q", ColKind::num(4, "m³/s")),
        ("Q", ColKind::num(4, "m³/s")),
        ("Size", ColKind::Text),
        ("Length", ColKind::metres()),
        ("Slope", ColKind::num(3, "%")),
        ("Capacity", ColKind::num(4, "m³/s")),
        ("V", ColKind::num(3, "m/s")),
        ("Travel", ColKind::num(2, "min")),
    ] {
        rep = rep.col(h, k);
    }
    for s in &r.storm {
        rep.row(vec![
            Cell::from(s.structure.clone()),
            s.pipe.clone().into(),
            s.area.into(),
            s.c.into(),
            s.ca.into(),
            s.sum_area.into(),
            s.sum_ca.into(),
            s.tc.into(),
            s.intensity.into(),
            s.base.into(),
            s.q.into(),
            s.size.clone().into(),
            s.length.into(),
            (s.slope * 100.0).into(),
            s.capacity.into(),
            s.velocity.into(),
            s.travel.into(),
        ]);
    }
    if r.storm.is_empty() {
        rep.note("The network's flows are not from the rational method (RD_PIPEFLOW <network> RATIONAL RP=<years>).");
    } else {
        rep.note("Q = ΣC·A·i(Tc)/360 + base flow; Tc = the largest of the structure's own catchments' Tc and the upstream Tc plus the pipe travel time; travel time at the normal-depth velocity.");
    }
    notes(&mut rep, r);
    rep
}

/// The sanitary design table (U1): one row per pipe in flow order, with
/// its upstream structure; flows in l/s.
pub fn sanitary_table(m: &Meta, r: &NetResults, stale: bool) -> Report {
    let mut rep = header(m, "Sanitary Sewer Design", r, stale);
    if !r.sanitary_setup.is_empty() {
        rep = rep.header("Flows", r.sanitary_setup.clone());
    }
    for (h, k) in [
        ("Structure", ColKind::Text),
        ("Pipe", ColKind::Text),
        ("Population", ColKind::num(0, "")),
        ("ΣPopulation", ColKind::num(0, "")),
        ("ΣUnits", ColKind::num(0, "")),
        ("Qavg", ColKind::num(3, "l/s")),
        ("Peak Factor", ColKind::num(3, "")),
        ("Qpeak", ColKind::num(3, "l/s")),
        ("Qmin", ColKind::num(3, "l/s")),
        ("Infiltration", ColKind::num(3, "l/s")),
        ("Illicit Inflow", ColKind::num(3, "l/s")),
        ("Direct", ColKind::num(3, "l/s")),
        ("Qdesign", ColKind::num(3, "l/s")),
        ("D", ColKind::Text),
        ("Length", ColKind::metres()),
        ("Slope", ColKind::num(3, "%")),
        ("V", ColKind::num(3, "m/s")),
        ("d/D", ColKind::num(3, "")),
    ] {
        rep = rep.col(h, k);
    }
    for s in &r.sanitary {
        rep.row(vec![
            Cell::from(s.structure.clone()),
            s.pipe.clone().into(),
            s.population.into(),
            s.sum_population.into(),
            s.sum_units.into(),
            s.q_avg.into(),
            s.peak.into(),
            s.q_peak.into(),
            s.q_min.into(),
            s.q_infil.into(),
            s.q_illicit.into(),
            s.q_direct.into(),
            s.q_design.into(),
            s.size.clone().into(),
            s.length.into(),
            (s.slope * 100.0).into(),
            s.velocity.into(),
            s.fill.into(),
        ]);
    }
    if r.sanitary.is_empty() {
        rep.note("The network's flows are not from sanitary loads (RD_PIPEFLOW <network> SANITARY).");
    } else {
        rep.note("Qavg = (ΣP·q·R + ΣU·qu)/86400; Qpeak = M·Qavg (M by the peaking method for the equivalent population); Qdesign = Qpeak + infiltration + illicit inflow + direct inflows, at least the least design flow; V and d/D at normal depth under Qdesign.");
    }
    notes(&mut rep, r);
    rep
}

/// Pipes of one material and size: how many and how long (2D between the
/// structures' inside faces).
#[derive(Debug, Clone, PartialEq)]
pub struct PipeQty {
    pub material: String,
    pub size: String,
    /// m.
    pub inside: f64,
    pub outside: f64,
    pub count: usize,
    pub length: f64,
}

/// Structures of one kind and inside size.
#[derive(Debug, Clone, PartialEq)]
pub struct StructQty {
    pub kind: String,
    /// Inside size, m.
    pub size: f64,
    pub outside: f64,
    pub count: usize,
    /// Σ (rim − floor), m.
    pub depth: f64,
}

/// The parts of `net` summed: pipe length by material and size, structure
/// counts by kind and size (sorted by material or kind, then size).
pub fn quantities(net: &super::pipenet::PipeNetwork) -> (Vec<PipeQty>, Vec<StructQty>) {
    let mut pipes: Vec<PipeQty> = Vec::new();
    for (i, p) in net.pipes.iter().enumerate() {
        let size = p.size_label();
        let len = net.length(i);
        match pipes.iter_mut().find(|q| q.material.eq_ignore_ascii_case(&p.material) && q.size == size && (q.inside - p.shape.rise()).abs() < 1e-9) {
            Some(q) => {
                q.count += 1;
                q.length += len;
            }
            None => pipes.push(PipeQty { material: p.material.clone(), size, inside: p.shape.rise(), outside: p.outside_rise(), count: 1, length: len }),
        }
    }
    pipes.sort_by(|a, b| a.material.to_lowercase().cmp(&b.material.to_lowercase()).then(a.inside.total_cmp(&b.inside)));
    let mut structs: Vec<StructQty> = Vec::new();
    for (k, s) in net.structures.iter().enumerate() {
        let depth = net.bottom(k).map_or(0.0, |b| (s.rim - b).max(0.0));
        let kind = s.kind.label().to_owned();
        match structs.iter_mut().find(|q| q.kind == kind && (q.size - s.diameter).abs() < 1e-9) {
            Some(q) => {
                q.count += 1;
                q.depth += depth;
            }
            None => structs.push(StructQty { kind, size: s.diameter, outside: s.outside(), count: 1, depth }),
        }
    }
    structs.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.size.total_cmp(&b.size)));
    (pipes, structs)
}

/// The parts and materials quantity report of network `name` (from the
/// network, computed or not).
pub fn quantity_table(m: &Meta, name: &str, net: &super::pipenet::PipeNetwork) -> Report {
    let none = || Cell::from(None::<f64>);
    let mut rep = m
        .report("Pipe Network Quantities", Some(("Network", name)))
        .header("Kind", net.kind.label())
        .header("Parts", net.parts.name.clone())
        .col("Part", ColKind::Text)
        .col("Material / Kind", ColKind::Text)
        .col("Size", ColKind::Text)
        .col("Inside", ColKind::num(0, "mm"))
        .col("Outside", ColKind::num(0, "mm"))
        .col("Count", ColKind::num(0, ""))
        .col("Length", ColKind::metres())
        .col("Total Depth", ColKind::metres());
    let (pipes, structs) = quantities(net);
    for q in &pipes {
        rep.row(vec![Cell::from("Pipe"), q.material.clone().into(), q.size.clone().into(), (q.inside * 1000.0).into(), (q.outside * 1000.0).into(), q.count.into(), q.length.into(), none()]);
    }
    if !pipes.is_empty() {
        let total: f64 = pipes.iter().map(|q| q.length).sum();
        rep.row(vec![Cell::from("Pipes"), "all".into(), "".into(), none(), none(), pipes.iter().map(|q| q.count).sum::<usize>().into(), total.into(), none()]);
    }
    for q in &structs {
        rep.row(vec![Cell::from("Structure"), q.kind.clone().into(), format!("{:.2} m", q.size).into(), (q.size * 1000.0).into(), (q.outside * 1000.0).into(), q.count.into(), none(), q.depth.into()]);
    }
    if !structs.is_empty() {
        rep.row(vec![Cell::from("Structures"), "all".into(), "".into(), none(), none(), structs.iter().map(|q| q.count).sum::<usize>().into(), none(), structs.iter().map(|q| q.depth).sum::<f64>().into()]);
    }
    rep.note("Pipe lengths are 2D between the structures' inside faces (Civil 3D's \"to inside edges\"); structure depth is rim to floor. Outside sizes come from the catalog part (the inside size where a pipe or structure has none).");
    rep
}
