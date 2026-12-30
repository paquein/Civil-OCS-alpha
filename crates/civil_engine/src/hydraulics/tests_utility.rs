// SPDX-License-Identifier: GPL-3.0-or-later
//! U1 utility networks: the parts catalog (lookups, the project override),
//! old files reading as storm, Harmon and Babbitt by hand, sanitary flows
//! accumulated downstream, DESIGN under the sanitary rules (least slope by
//! diameter, d/D, least diameter, self-cleansing velocity), the 0.8·D drop
//! rule, cover to the outside of the pipe, water networks (loops allowed,
//! laid at cover, analysis refused) and the quantity report's sums.

use super::catalog::{load_catalog, Catalog};
use super::pipe_out::*;
use super::pipecalc::*;
use super::pipenet::*;
use super::sanitary::*;
use crate::test_support::TempDir;

macro_rules! assert_close {
    ($a:expr, $b:expr, $tol:expr) => {{
        let (a, b): (f64, f64) = ($a, $b);
        assert!((a - b).abs() <= $tol, "{} = {a}, expected {b} ± {}", stringify!($a), $tol);
    }};
}

#[test]
fn the_shipped_catalog_is_valid_and_answers_inside_and_outside_diameters() {
    let c = Catalog::shipped();
    c.check().unwrap();
    for name in ["Concrete", "PVC", "HDPE", "HDPE smooth", "Ductile iron", "Steel", "Vitrified clay"] {
        let m = c.material(name).unwrap_or_else(|| panic!("{name}"));
        assert!(!m.sizes.is_empty() && !m.note.is_empty(), "{name}");
    }
    // RCP Wall B: 600 mm inside, 3 in (76 mm) wall.
    let rcp = c.material("rcp").unwrap();
    assert_eq!(rcp.name, "Concrete");
    let (i, o, w) = rcp.size(0.6).unwrap();
    assert_close!(i, 0.600, 1e-12);
    assert_close!(w, 0.076, 1e-12);
    assert_close!(o, 0.752, 1e-12);
    // PVC SDR 35, 200 mm: OD 213.4, ID 201.2.
    let (i, o, w) = c.material("PVC").unwrap().size(0.2).unwrap();
    assert_close!(i, 0.2012, 1e-12);
    assert_close!(o, 0.2134, 1e-12);
    assert_close!(w, 0.0061, 1e-12);
    // Ductile iron DN150: OD 170, K9 wall 6.0, so ID 158.
    let (i, o, _) = c.material("DI").unwrap().size(0.15).unwrap();
    assert_close!(o, 0.170, 1e-12);
    assert_close!(i, 0.158, 1e-12);
    // PE SDR 17: nominal = OD.
    let (i, o, _) = c.material("pe100").unwrap().size(0.315).unwrap();
    assert_close!(o, 0.315, 1e-12);
    assert_close!(i, 0.2776, 1e-12);
    assert!(c.material("PVC").unwrap().size(0.123).is_none());
    // A sanitary network is offered PVC (its default), not steel.
    let parts = c.parts_for(NetKind::Sanitary);
    assert_eq!(parts.default_material, "PVC");
    assert!(parts.material("Steel").is_none() && parts.material("Vitrified clay").is_some());
    assert!(parts.structures.iter().any(|s| s.kind == StructKind::Cleanout));
    assert_eq!(c.parts_for(NetKind::Water).default_material, "Ductile iron");
    // Structures: 1.2, 1.5 and 1.8 m manholes.
    let mh: Vec<f64> = c.structures_of(StructKind::Manhole).filter(|s| s.kinds.contains(&NetKind::Storm)).map(|s| s.inside).collect();
    assert_eq!(mh, vec![1.2, 1.5, 1.8]);
    // Steps: the network's nominal sizes in the material, by inside size.
    let steps = parts.steps("PVC", 0.2);
    assert_eq!(steps.first().map(|s| s.0), Some(0.2));
    assert!(steps.windows(2).all(|w| w[0].1 < w[1].1));
}

#[test]
fn a_project_catalog_replaces_and_adds_parts() {
    let t = TempDir::new("pipe-catalog");
    let dir = t.path().join("hydraulics").join("pipes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("catalog.json"),
        r#"{"materials": [
            {"name": "PVC", "n": 0.011, "sizes": [{"nominal": 200, "inside": 190, "outside": 210}]},
            {"name": "GRP", "n": 0.010, "kinds": ["sanitary"], "sizes": [{"nominal": 600, "inside": 600, "wall": 15}]}
        ], "structures": [{"name": "Manhole 1.2 m", "kind": "manhole", "inside": 1.2, "wall": 0.2}]}"#,
    )
    .unwrap();
    let c = load_catalog(t.path()).unwrap();
    let pvc = c.material("PVC").unwrap();
    assert_eq!((pvc.n, pvc.sizes.len()), (0.011, 1));
    assert_close!(c.material("GRP").unwrap().size(0.6).unwrap().1, 0.63, 1e-12);
    assert_eq!(c.structures.iter().find(|s| s.name == "Manhole 1.2 m").unwrap().wall, 0.2);
    assert_eq!(c.materials.len(), Catalog::shipped().materials.len() + 1);
    // The catalog's file is not a network, and no network may take its name.
    assert!(network_names(t.path()).is_empty());
    assert!(check_network_name("catalog").is_err());
    // A bad override is refused with its path.
    std::fs::write(dir.join("catalog.json"), r#"{"materials": [{"name": "X", "n": 0.01, "sizes": [{"nominal": 100}]}]}"#).unwrap();
    assert!(load_catalog(t.path()).unwrap_err().contains("catalog.json"));
}

#[test]
fn an_old_network_file_reads_as_storm_with_no_parts() {
    let old = r#"{"surface": "", "alignment": "", "parts": {"name": "Standard", "sizes": [0.3, 0.45], "materials": [{"name": "Concrete", "n": 0.013}], "defaultMaterial": "Concrete", "structureDiameter": 1.2, "inletDiameter": 0.9, "sump": 0.15, "k": 0.5},
        "rules": {"minCover": 0.9, "maxCover": 6.0, "minSlope": 0.005, "maxSlope": 0.1, "minVelocity": 0.6, "maxVelocity": 5.0, "drop": {"kind": "matchCrowns"}, "maxLength": 120.0, "maxFill": 0.8, "freeboard": 0.3},
        "tailwater": {"kind": "free"},
        "structures": [{"id": "S1", "kind": "manhole", "x": 0.0, "y": 0.0, "rim": 100.0, "sump": 0.15, "diameter": 1.2},
                       {"id": "O", "kind": "outfall", "x": 50.0, "y": 0.0, "rim": 99.0}],
        "pipes": [{"id": "P1", "from": "S1", "to": "O", "shape": {"kind": "circular", "d": 0.45}, "material": "Concrete", "n": 0.013, "invStart": 98.0, "invEnd": 97.7}]}"#;
    let net = PipeNetwork::from_json(old).unwrap();
    assert_eq!((net.kind, net.draw3d), (NetKind::Storm, Draw3D::Center));
    let p = &net.pipes[0];
    assert_eq!((p.nominal, p.wall, p.min_slope), (None, None, None));
    assert_close!(p.outside_rise(), 0.45, 1e-12);
    assert_eq!(p.size_label(), "450 mm");
    assert_eq!(net.structures[0].wall, 0.0);
    assert!(net.rules.min_slope_by_d.is_empty() && net.rules.min_diameter == 0.0 && net.sanitary.is_none());
    // Saved again, it writes no U1 fields it does not use (same hash).
    let text = net.to_json();
    for k in ["\"kind\": \"storm\"", "draw3d", "nominal", "wall", "minSlopeByD", "sanitary"] {
        assert!(!text.contains(k), "{k} in {text}");
    }
    // Old results read as storm, with no outside size (the rise stands in).
    let r: NetResults = serde_json::from_str(r#"{"network": "Old", "pipes": [{"id": "P1", "from": "S1", "to": "O", "size": "450 mm", "rise": 0.45, "span": 0.45, "material": "Concrete", "n": 0.013, "length": 50.0, "slope": 0.006, "invUp": 98.0, "invDn": 97.7, "coverUp": 1.0, "coverDn": 1.0, "q": 0.1, "qFull": 0.2, "qRatio": 0.5, "normalDepth": 0.2, "criticalDepth": 0.2, "fill": 0.4, "velocity": 1.0, "vFull": 0.6, "froude": 0.8, "depthUp": 0.2, "depthDn": 0.2, "hglUp": 98.2, "hglDn": 97.9, "eglUp": 98.3, "eglDn": 98.0, "surcharged": false, "flags": []}]}"#).unwrap();
    assert_eq!(r.kind, NetKind::Storm);
    assert_close!(outside(&r.pipes[0]), 0.45, 1e-12);
}

#[test]
fn harmon_and_babbitt_peaking_factors_by_hand() {
    // Harmon M = 1 + 14 / (4 + √P), Babbitt M = 5 / P^0.2, P in thousands.
    assert_close!(Peaking::Harmon.factor(1000.0), 1.0 + 14.0 / 5.0, 1e-12);
    assert_close!(Peaking::Harmon.factor(10_000.0), 1.0 + 14.0 / (4.0 + 10f64.sqrt()), 1e-12);
    assert_close!(Peaking::Harmon.factor(10_000.0), 2.954_685, 1e-6);
    assert_close!(Peaking::Babbitt.factor(1000.0), 5.0, 1e-12);
    assert_close!(Peaking::Babbitt.factor(10_000.0), 5.0 / 10f64.powf(0.2), 1e-12);
    assert_close!(Peaking::Babbitt.factor(10_000.0), 3.154_787, 1e-6);
    assert_close!(Peaking::Babbitt.factor(100.0), 7.924_466, 1e-6);
    assert_eq!(Peaking::Fixed { factor: 2.5 }.factor(1e6), 2.5);
    assert_eq!(Peaking::Harmon.factor(0.0), 1.0);
    assert_eq!(Peaking::parse("babbitt"), Some(Peaking::Babbitt));
    assert_eq!(Peaking::parse("3"), Some(Peaking::Fixed { factor: 3.0 }));
    assert_eq!(Peaking::parse("0.5"), None);
    let s = SanitarySetup { peaking: Peaking::Babbitt, peak_max: Some(4.0), ..Default::default() };
    assert_eq!(s.peak(100.0), 4.0, "capped");
}

/// S1 → S2 → S3 → O along x every 50 m, structures of no width (lengths
/// 50 m), flat ground at 100 m, a sanitary network of the shipped
/// catalog.
fn sanitary_net(pops: [f64; 3]) -> PipeNetwork {
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Sanitary, &Catalog::shipped());
    net.parts.structure_diameter = 0.0;
    layout_points(&mut net, &[[0.0, 0.0], [50.0, 0.0], [100.0, 0.0], [150.0, 0.0]]).unwrap();
    for (s, p) in net.structures.iter_mut().zip(pops) {
        s.population = p;
    }
    for s in &mut net.structures {
        s.rim = 100.0;
        s.rim_auto = false;
    }
    net
}

#[test]
fn sanitary_flows_accumulate_downstream_by_hand() {
    let mut net = sanitary_net([1000.0, 500.0, 0.0]);
    net.structures[1].units = 10.0;
    net.structures[2].inflow = 0.002;
    net.sanitary = Some(SanitarySetup { lpcd: 200.0, return_factor: 0.8, peaking: Peaking::Harmon, infil_km: 0.5, illicit_share: 0.1, unit_flow: 1000.0, min_design: 0.0, ..Default::default() });
    net.check().unwrap();
    let rows = super::sanitary::sanitary_table(&net).unwrap();
    assert_eq!(rows.len(), 3);
    // P1: 1000 people, 50 m.
    let q1 = 1000.0 * 200.0 * 0.8 / 86_400.0;
    let r = &rows[0];
    assert_close!(r.q_avg, q1, 1e-12);
    assert_close!(r.peak, 3.8, 1e-12);
    assert_close!(r.q_peak, 3.8 * q1, 1e-12);
    assert_close!(r.q_infil, 0.5 * 0.050, 1e-12);
    assert_close!(r.q_illicit, 0.1 * 3.8 * q1, 1e-12);
    assert_close!(r.q_min, 0.5 * q1, 1e-12);
    assert_close!(r.q_design, 1.1 * 3.8 * q1 + 0.025, 1e-12);
    // P2: 1500 people and 10 units of 1000 l/day (50 equivalent people),
    // 100 m of pipe above and in it.
    let q2 = (1500.0 * 200.0 * 0.8 + 10.0 * 1000.0) / 86_400.0;
    let m2 = 1.0 + 14.0 / (4.0 + 1.55f64.sqrt());
    let r = &rows[1];
    assert_eq!((r.sum_population, r.sum_units, r.equivalent), (1500.0, 10.0, 1550.0));
    assert_close!(r.q_avg, q2, 1e-12);
    assert_close!(r.peak, m2, 1e-12);
    assert_close!(r.q_design, 1.1 * m2 * q2 + 0.5 * 0.100, 1e-12);
    // P3: the same people, the direct 2 l/s, 150 m.
    let r = &rows[2];
    assert_close!(r.q_direct, 2.0, 1e-12);
    assert_close!(r.sum_length, 150.0, 1e-9);
    assert_close!(r.q_design, 1.1 * m2 * q2 + 0.5 * 0.150 + 2.0, 1e-12);
    // The network is analysed with these flows (m³/s).
    let (qp, _) = network_flows(&net).unwrap();
    assert_close!(qp[2], rows[2].q_design / 1000.0, 1e-15);
    // Catchments add people at the density, and the least design flow holds.
    net.catchments.push(super::rational::Catchment { name: "A".into(), structure: "S3".into(), area: 2.0, c: 0.5, ..Default::default() });
    let s = net.sanitary.as_mut().unwrap();
    s.density = 100.0;
    s.min_design = 50.0;
    let rows = super::sanitary::sanitary_table(&net).unwrap();
    assert_eq!(rows[2].sum_population, 1700.0);
    assert_eq!(rows[0].q_design, 50.0);
}

#[test]
fn sanitary_design_keeps_least_slope_diameter_fill_and_self_cleansing() {
    // A large load: the pipe must grow past 200 mm to stay within 0.75 D.
    let mut net = sanitary_net([20_000.0, 0.0, 0.0]);
    net.sanitary = Some(SanitarySetup { min_design: 1.5, ..Default::default() });
    lay_inverts(&mut net, &|_, _| None).unwrap();
    // Laid at the table's least slope for 200 mm (0.4%).
    assert!(net.slope(0) >= 0.004 - 1e-9, "{}", net.slope(0));
    let notes = design(&mut net, &|_, _| None).unwrap();
    let r = analyse("San", &net, "").unwrap();
    for (i, p) in net.pipes.iter().enumerate() {
        let pr = &r.pipes[i];
        assert!(p.nominal_size() >= 0.2 - 1e-9);
        assert!(net.slope(i) >= net.rules.table_slope(p.nominal_size()) - 1e-9, "{} slope {}", p.id, net.slope(i));
        assert!(pr.fill.is_some_and(|f| f <= 0.75 + 1e-9), "{} fill {:?} ({notes:?})", p.id, pr.fill);
        assert!(pr.velocity >= 0.6 - 1e-6, "{} v {}", p.id, pr.velocity);
        assert!(p.wall.is_some() && p.nominal.is_some(), "a catalog part");
        assert!(!pr.flags.iter().any(|f| f.contains("under the minimum")), "{:?}", pr.flags);
    }
    assert!(net.pipes[0].nominal_size() > 0.2, "grew: {:?}", net.pipes[0].nominal);
    // A small load: 200 mm carries it, but too slowly at 0.4%: steepened.
    let mut net = sanitary_net([50.0, 0.0, 0.0]);
    net.sanitary = Some(SanitarySetup::default());
    let notes = design(&mut net, &|_, _| None).unwrap();
    let r = analyse("San", &net, "").unwrap();
    assert_eq!(net.pipes[0].nominal, Some(0.2));
    let s = net.pipes[0].min_slope.expect("steepened");
    assert!(s > 0.004 && net.slope(0) >= s - 1e-9);
    assert!(r.pipes[0].velocity >= 0.6 - 1e-6, "{}", r.pipes[0].velocity);
    assert!(notes.iter().any(|n| n.contains("steepened")), "{notes:?}");
    // The design table is in the results.
    assert_eq!(r.sanitary.len(), 3);
    assert_eq!(r.kind, NetKind::Sanitary);
    // The least diameter is flagged on a smaller pipe set by hand.
    let mut small = net.clone();
    let mut p = small.pipes[0].clone();
    small.size_pipe(&mut p, 0.15);
    small.pipes[0] = p;
    let r = analyse("San", &small, "").unwrap();
    assert!(r.pipes[0].flags.iter().any(|f| f.contains("least diameter")), "{:?}", r.pipes[0].flags);
}

#[test]
fn the_fill_drop_rule_matches_the_0_8_d_levels() {
    assert_eq!(DropRule::parse("0.8D"), Some(DropRule::MatchFill { fill: 0.8 }));
    assert_eq!(DropRule::parse("1.5d"), None);
    let mut net = sanitary_net([0.0; 3]);
    net.rules.drop = DropRule::MatchFill { fill: 0.8 };
    // A deep 300 into S2, a 375 out.
    let (mut a, mut b) = (net.pipes[0].clone(), net.pipes[1].clone());
    net.size_pipe(&mut a, 0.3);
    net.size_pipe(&mut b, 0.375);
    (net.pipes[0], net.pipes[1]) = (a, b);
    net.pipes[0].locked = true;
    net.pipes[0].inv_start = 98.0;
    net.pipes[0].inv_end = 97.0;
    lay_inverts(&mut net, &|_, _| None).unwrap();
    let (d_in, d_out) = (net.pipes[0].shape.rise(), net.pipes[1].shape.rise());
    assert_close!(net.pipes[1].inv_start, 97.0 + 0.8 * (d_in - d_out), 1e-9);
}

#[test]
fn cover_counts_the_wall_of_a_catalog_pipe() {
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Storm, &Catalog::shipped());
    net.parts.structure_diameter = 0.0;
    net.parts.sizes = vec![0.6];
    layout_points(&mut net, &[[0.0, 0.0], [50.0, 0.0]]).unwrap();
    for s in &mut net.structures {
        s.rim = 100.0;
    }
    assert_eq!(net.pipes[0].nominal, Some(0.6));
    lay_inverts(&mut net, &|_, _| None).unwrap();
    // Rim − cover − ID − wall.
    assert_close!(net.pipes[0].inv_start, 100.0 - 0.9 - 0.6 - 0.076, 1e-9);
    let r = analyse("S", &net, "").unwrap();
    assert_close!(r.pipes[0].cover_up, 0.9, 1e-9);
    assert_close!(r.pipes[0].outside, 0.752, 1e-12);
    // A material change keeps the nominal size and takes that part.
    let hdpe = net.parts.material("HDPE").unwrap().clone();
    let mut p = net.pipes[0].clone();
    net.set_material(&mut p, &hdpe);
    assert_eq!((p.material.as_str(), p.n, p.nominal), ("HDPE", 0.012, Some(0.6)));
    assert_close!(p.outside_rise(), 0.711, 1e-12);
    // A manhole of the catalog takes its wall.
    let s = net.new_structure(StructKind::Manhole, 0.0, 0.0);
    let s = Structure { diameter: 1.5, ..s };
    assert_eq!(net.parts.structure_wall(s.kind, s.diameter), 0.15);
}

#[test]
fn a_water_network_may_loop_follows_the_ground_and_is_refused_by_the_gravity_analysis() {
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Water, &Catalog::shipped());
    for (x, y) in [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)] {
        let s = net.new_structure(StructKind::Fitting, x, y);
        net.structures.push(s);
    }
    for (a, b) in [("S1", "S2"), ("S2", "S3"), ("S3", "S1")] {
        let p = net.new_pipe(a, b);
        net.pipes.push(p);
    }
    net.check().unwrap();
    assert_eq!(net.pipes[0].material, "Ductile iron");
    let ground = |x: f64, _y: f64| Some(100.0 + 0.05 * x);
    assert!(rims_from_ground(&mut net, &ground).is_empty());
    lay_inverts(&mut net, &ground).unwrap();
    // Uphill pipe S1 → S2 laid at the 1.0 m water cover at both ends (no slope rule).
    let p = &net.pipes[0];
    let top = p.shape.rise() + p.wall_t();
    assert_close!(p.inv_start, 100.0 - 1.0 - top, 1e-9);
    assert_close!(p.inv_end, 105.0 - 1.0 - top, 1e-9);
    assert!(analyse("W", &net, "").unwrap_err().contains("pressure"));
    assert!(design(&mut net.clone(), &ground).is_err());
}

#[test]
fn the_quantity_report_sums_length_by_material_and_size() {
    let mut net = PipeNetwork::default();
    net.set_kind(NetKind::Storm, &Catalog::shipped());
    layout_points(&mut net, &[[0.0, 0.0], [50.0, 0.0], [100.0, 0.0], [130.0, 0.0]]).unwrap();
    // 1.2 m manholes: lengths to the inside faces, the outfall has none.
    let mut p = net.pipes[2].clone();
    net.size_pipe(&mut p, 0.45);
    net.pipes[2] = p;
    let mut p = net.pipes[1].clone();
    let pvc = net.parts.material("PVC").unwrap().clone();
    net.set_material(&mut p, &pvc);
    net.pipes[1] = p;
    let (pipes, structs) = quantities(&net);
    let len = |i: usize| net.length(i);
    assert_close!(len(0), 50.0 - 1.2, 1e-9);
    assert_eq!(pipes.len(), 3);
    let conc300 = pipes.iter().find(|q| q.material == "Concrete" && q.size == "300 mm").unwrap();
    assert_eq!(conc300.count, 1);
    assert_close!(conc300.length, len(0), 1e-9);
    assert_close!(conc300.outside, 0.402, 1e-12);
    let conc450 = pipes.iter().find(|q| q.material == "Concrete" && q.size == "450 mm").unwrap();
    assert_close!(conc450.length, 30.0 - 0.6, 1e-9);
    let pvc300 = pipes.iter().find(|q| q.material == "PVC").unwrap();
    assert_close!(pvc300.inside, 0.2993, 1e-12);
    let total: f64 = pipes.iter().map(|q| q.length).sum();
    assert_close!(total, (0..3).map(len).sum::<f64>(), 1e-9);
    let mh = structs.iter().find(|q| q.kind == "manhole").unwrap();
    assert_eq!((mh.count, mh.size), (3, 1.2));
    assert_close!(mh.outside, 1.45, 1e-12);
    assert_eq!(structs.iter().find(|q| q.kind == "outfall").unwrap().count, 1);
    let m = crate::report_sources::Meta::new("P", "2026-11-15");
    let rep = quantity_table(&m, "Storm", &net);
    // Three pipe rows, the pipe total, two structure rows, their total.
    assert_eq!(rep.len(), 3 + 1 + 2 + 1);
}
