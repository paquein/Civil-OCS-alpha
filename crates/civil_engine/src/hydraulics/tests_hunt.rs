// SPDX-License-Identifier: GPL-3.0-or-later
//! Regressions from the hydraulics bug hunt on copies of real projects
//! (2026-11-15), each on synthetic data: a spurious critical depth on a
//! rippled overbank, a normal-depth boundary on a rising end pair, a weir
//! crest typed below the bed, a structure headwater under critical energy,
//! and gradually varied flow on an irregular section at a real elevation.

use super::calc::{compute, Calc, CalcKind, ShapeKind};
use super::river::*;
use super::tests_river::{model, river_project, trapezoid, TRAP_COLS};
use super::weir::*;
use super::*;
use crate::project::Project;
use crate::Point;

const SI: Units = Units::si();

/// A narrow channel at the left end and a wide, rippled right overbank
/// whose far end is low (water above it soon stands on the extended wall):
/// the shape of a road sample line cut short by the surface edge. E(y) has
/// a dip at 0.0395 m (the water reaching the first ridge vertex) where
/// Fr is about 630; the real critical depth, near 0.61 m, is on the
/// extended wall. The old pick discarded every extended minimum and so
/// took the dip, which sent a river run's WS to 1 197 024 m.
fn rippled() -> IrregularSection {
    let pts = vec![
        (0.0, 0.08),
        (0.05, 0.0),
        (0.45, 0.04),
        (9.09, 0.0395),
        (16.468, 0.0476),
        (17.609, 0.0605),
        (24.308, 0.0477),
        (32.504, 0.0189),
        (39.504, 0.0156),
        (42.413, 0.0481),
        (44.413, 0.0564),
    ];
    IrregularSection::new(pts, 0.0, 0.45, 0.06, 0.035, 0.06).unwrap()
}

#[test]
fn a_spurious_energy_dip_is_not_taken_for_critical_depth() {
    let s = rippled();
    let q = 60.0;
    let c = critical_depths(&s, q, &SI).unwrap();
    // The dip is found (so the case is exercised) and is far from critical.
    let dip = c.depths.iter().copied().find(|&y| y < 0.1).expect("the dip is a minimum of E");
    assert!(!s.props(dip, &SI).extended);
    assert!(froude(&s, q, dip, &SI) > 100.0);
    // The pick is the near-critical minimum, on the extended wall.
    assert!(c.primary > 0.5, "{c:?}");
    assert!(s.props(c.primary, &SI).extended);
    assert!((froude(&s, q, c.primary, &SI) - 1.0).abs() < 0.01);
    assert!(near_critical(froude(&s, q, c.primary, &SI)));
    assert!(!near_critical(froude(&s, q, dip, &SI)));
    assert_eq!(critical_depth(&s, q, &SI).unwrap(), c.primary);
}

/// The surface of `river_project`, but with z = 100 − s0·s + trapezoid +
/// `bump(s)`.
fn save_bumped(p: &Project, len: f64, s0: f64, bump: &dyn Fn(f64) -> f64) {
    use crate::surface::{Definition, SurfaceData, Tin};
    let mut pts = Vec::new();
    let mut s = -25.0;
    while s <= len + 25.0 + 1e-9 {
        for &o in &TRAP_COLS {
            pts.push((Point::new(-o, s), 100.0 - s0 * s + trapezoid(o) + bump(s)));
        }
        s += 25.0;
    }
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    let surf = SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin };
    crate::project::write_json(&p.surface_path("EG"), &surf).unwrap();
}

#[test]
fn a_normal_boundary_on_a_rising_end_pair_takes_the_reach_slope() {
    // 1% over 200 m, but the last section sits 0.3 m above the one before.
    let (_t, p) = river_project("hunt-bedslope", 200.0, 0.01, &TRAP_COLS, trapezoid);
    save_bumped(&p, 200.0, 0.01, &|s| if s >= 199.0 { 0.55 } else { 0.0 });
    let mut m = model(0.035);
    m.profiles = vec![FlowProfile::new("Q", 10.0)];
    let d = river_data(&p, &m).unwrap();
    let (xs, _) = build_sections(&m, &d).unwrap();
    let (slope, note) = bed_slope(&xs, false).unwrap();
    // First to last: 2 m − 0.55 m over 200 m.
    assert!((slope - (2.0 - 0.55) / 200.0).abs() < 1e-9, "{slope}");
    assert!(note.as_deref().is_some_and(|n| n.contains("does not fall") && n.contains("NORMAL:")), "{note:?}");
    let r = run("R", &m, &d).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("does not fall")), "{:?}", r.warnings);
    let last = r.profiles[0].xs.last().unwrap();
    // Normal depth on 0.7% in the 4 m trapezoid, a few times less than on
    // the old clamped slope of 0.001%.
    let sec = &xs.last().unwrap().section;
    let yn = normal_depth(sec, 10.0, slope, &SI).unwrap().depth();
    assert!((last.ws - last.min_el - yn).abs() < 1e-6, "{} vs {yn}", last.ws - last.min_el);
    assert!(yn * 3.0 < normal_depth(sec, 10.0, 1e-5, &SI).unwrap().depth(), "{yn}");
    // A falling end pair keeps its own slope, with no note.
    save_bumped(&p, 200.0, 0.01, &|_| 0.0);
    let (xs, _) = build_sections(&m, &river_data(&p, &m).unwrap()).unwrap();
    let (s2, n2) = bed_slope(&xs, false).unwrap();
    assert!((s2 - 0.01).abs() < 1e-9 && n2.is_none(), "{s2} {n2:?}");
    // A reach that does not fall at all is refused, naming NORMAL:<slope>.
    save_bumped(&p, 200.0, 0.0, &|s| s * 0.001);
    let d = river_data(&p, &m).unwrap();
    let e = run("R", &m, &d).unwrap().profiles[0].error.clone().expect("refused");
    assert!(e.contains("does not fall") && e.contains("NORMAL:<slope>"), "{e}");
    // A typed slope is still taken as given.
    m.downstream = Bc::Normal { slope: Some(0.002) };
    assert!(run("R", &m, &d).unwrap().profiles[0].error.is_none());
}

#[test]
fn a_weir_crest_below_the_bed_is_refused_and_a_low_headwater_reads_as_critical_energy() {
    // Steep (2%): the water downstream of the weir is shallow.
    let (_t, p) = river_project("hunt-weir", 200.0, 0.02, &TRAP_COLS, trapezoid);
    let mut m = model(0.035);
    m.profiles = vec![FlowProfile::new("Q", 10.0)];
    let weir = |crest: f64, length: f64| RiverStructure { name: "W".into(), station: 110.0, kind: StructureKind::Weir(Weir { kind: WeirKind::Broad, crest, length, c: None, height: None, contractions: 0 }) };
    // Typed as 0 (an elevation, the bed is near 98): refused.
    m.structures = vec![weir(0.0, 10.0)];
    let r = run("R", &m, &river_data(&p, &m).unwrap()).unwrap();
    let e = r.profiles[0].error.clone().expect("refused");
    assert!(e.contains("below the channel bed") && e.contains("CREST="), "{e}");
    // At the bed and very long, the weir head is far below the upstream
    // section's critical energy: critical depth there, and the structure's
    // headwater is that section's energy, never under its WS.
    let bed_up = 100.0 - 0.02 * 100.0;
    m.structures = vec![weir(bed_up, 500.0)];
    let r = run("R", &m, &river_data(&p, &m).unwrap()).unwrap();
    let pf = &r.profiles[0];
    assert!(pf.error.is_none(), "{:?}", pf.error);
    let s = &pf.structures[0];
    assert!(s.warnings.iter().any(|w| w.contains("below the critical energy")), "{s:?}");
    assert!(s.hw >= s.ws_up - 1e-9, "{s:?}");
    let up = pf.xs.iter().find(|x| (x.station - s.from_station).abs() < 1e-6).unwrap();
    assert!((up.egl - s.hw).abs() < 1e-6, "{} vs {}", up.egl, s.hw);
}

#[test]
fn gradually_varied_flow_runs_on_an_irregular_section_at_its_real_elevation() {
    // A sampled cross section stands at its ground elevations (575 m);
    // the control depth is a depth above its lowest point.
    let pts: Vec<[f64; 2]> = vec![[-10.0, 577.0], [-2.0, 575.5], [0.0, 575.0], [2.0, 575.5], [10.0, 577.0]];
    let c = Calc { kind: CalcKind::Gvf, shape: ShapeKind::Irregular, points: pts.clone(), q: 2.0, s: 0.001, ..Calc::default() };
    let o = compute(&c).unwrap();
    let at0 = Calc { points: pts.iter().map(|p| [p[0], p[1] - 575.0]).collect(), ..c.clone() };
    let o0 = compute(&at0).unwrap();
    // The same profile as the section moved down to 0.
    for sym in ["yn", "yc", "y", "yend"] {
        assert_eq!(o.value(sym).map(|v| (v * 1e6).round()), o0.value(sym).map(|v| (v * 1e6).round()), "{sym}");
    }
    assert!(o.table.as_ref().is_some_and(|t| !t.rows.is_empty()));
}
