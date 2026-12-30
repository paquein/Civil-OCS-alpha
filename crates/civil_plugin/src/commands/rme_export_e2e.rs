// SPDX-License-Identifier: GPL-3.0-or-later
//! Civil-OCS → RME, end to end, the Civil-OCS half: a synthetic project
//! with four coded corridor regions goes through the real `RD_CORRIDOR`
//! and `RD_RMEEXPORT`, and the file they write is compared with
//! `tests/golden/rme_e2e_export.json`. RME's half
//! (`tests/ocs_e2e.test.js` there) feeds a copy of that same file through
//! its import and checks the estimate lines: parents by their measures,
//! children by RME's own formulas. `tools/rme_e2e.sh` runs both halves and
//! checks the two copies are the same file.
//!
//! After a deliberate change to the export: `RME_BLESS=1` writes the golden
//! file again; then copy it to RME (`tools/rme_e2e.sh --bless` does both).
//!
//! The design under test (user, 2026-11-21): Civil-OCS sends only the
//! parent item with its area, length and width; RME adds the children.

use super::corridors_hunt::save_assembly;
use super::profiles_hunt::{hunt_project, save_design, with_config, TestHost};
use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::profile::Pvi;
use civil_engine::rme::Export;
use civil_engine::Point;
use ocs_plugin_api::host::BuiltinPlugin;

/// The RME items on assembly `name`'s lane: on its pavement shape, its
/// edge point `E` and (when it has a shoulder) its `E-S` link.
fn code(p: &crate::project::Project, name: &str, shape: &[&str], point: &[&str], link: &[&str]) {
    let path = p.dir.join("composer").join("subassemblies").join(format!("{name} Lane.json"));
    let mut sub = civil_engine::subassembly::Subassembly::load(&path).unwrap();
    let own = |codes: &[&str]| codes.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
    sub.shapes[0].rme = own(shape);
    sub.points.iter_mut().find(|q| q.name == "E").unwrap().rme = own(point);
    if let Some(l) = sub.links.iter_mut().find(|l| l.from == "E" && l.to == "S") {
        l.rme = own(link);
    }
    sub.save(&path).unwrap();
}

/// The synthetic project: "Main Road" runs 240 m north, turns 90° on a
/// 60 m radius (0+240 to 0+334.25) and runs on east, over flat ground at
/// 10 m. The profile falls from 11 m to 8.7 m (it meets the ground at
/// 0+200), so there is fill, then cut. Four regions, each lane mirrored:
///
/// | Region | Assembly | Coded |
/// |---|---|---|
/// | 0–100 | Road: 3.5 m lane 0.2 deep, 1.5 m shoulder | lane `CALC-02`, edge `CON-10`, shoulder link `LAN-3` |
/// | 100–220 | Walk: 1.5 m, 0.1 deep | slab `CON-22` |
/// | 220–360 (the curve) | Apron: 2 m, 0.15 deep | slab `CON-18`, edge `CON-10` |
/// | 360–460 | Overlay: 3.5 m, 0.05 deep | mat `PAV-9`, edge `LAN-3` (an area item on a point) |
fn exported() -> Export {
    let p = hunt_project("rme-e2e", 400.0, false, 10.0);
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 0.0), Some(60.0)), Pi::new(Point::new(300.0, 200.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Main Road".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(460.0, 8.7)]);
    save_assembly(&p, "Road", 3.5, 1.5, 0.2, None);
    save_assembly(&p, "Walk", 1.5, 0.0, 0.1, None);
    save_assembly(&p, "Apron", 2.0, 0.0, 0.15, None);
    save_assembly(&p, "Overlay", 3.5, 0.0, 0.05, None);
    code(&p, "Road", &["CALC-02"], &["CON-10"], &["LAN-3"]);
    code(&p, "Walk", &["CON-22"], &[], &[]);
    code(&p, "Apron", &["CON-18"], &["CON-10"], &[]);
    code(&p, "Overlay", &["PAV-9"], &["LAN-3"], &[]);
    let mut host = TestHost::new();
    let run = |host: &mut TestHost, line: &str| with_config(&p, || assert!(crate::CivilPlugin::new().dispatch(host, line), "{line} is not dispatched"));
    run(&mut host, "RD_CORRIDOR PROFILE=FG ASSEMBLY=Road SURF=EG FREQ=20 REGION=0:100:Road REGION=100:220:Walk REGION=220:360:Apron REGION=360:460:Overlay NAME=Main Main Road");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    run(&mut host, "RD_RMEEXPORT");
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.started.is_empty(), "nothing loose in the drawing: no dialog");
    let mut e = Export::read(&p.dir).expect("the export");
    // The one thing that differs from run to run.
    e.exported = "2026-11-23T00:00:00Z".into();
    e.project = "Synthetic E2E".into();
    e
}

#[test]
fn the_export_of_a_coded_corridor_is_the_file_rme_is_tested_with() {
    let e = exported();
    // Only parents: one line per region x coded element (left and right),
    // then the region's cut and fill. No child item is ever sent.
    let got: Vec<(&str, &str, f64)> = e.lines.iter().map(|l| (l.element.as_str(), l.unit.as_str(), l.quantity)).collect();
    assert_eq!(got, [
        ("CALC-02", "m3", 70.0), ("LAN-3", "m2", 150.0), ("CON-10", "m", 100.0),
        ("CALC-02", "m3", 70.0), ("LAN-3", "m2", 150.0), ("CON-10", "m", 100.0),
        ("EARTHWORK-FILL", "m3", 525.5),
        ("CON-22", "m3", 18.0), ("CON-22", "m3", 18.0),
        ("EARTHWORK-CUT", "m3", 14.25), ("EARTHWORK-FILL", "m3", 44.85),
        ("CON-18", "m3", 42.0), ("CON-10", "m", 143.1416), ("CON-18", "m3", 42.0), ("CON-10", "m", 136.8584),
        ("EARTHWORK-CUT", "m3", 347.2),
        ("PAV-9", "m3", 17.5), ("LAN-3", "m", 100.0), ("PAV-9", "m3", 17.5), ("LAN-3", "m", 100.0),
        ("EARTHWORK-CUT", "m3", 794.5),
    ]);
    let m = |i: usize, k: &str| e.lines[i].measures[k].as_f64().unwrap_or_else(|| panic!("line {i} has no {k}"));
    // The walk: area, length and width, all three.
    assert_eq!((m(7, "plan_area_m2"), m(7, "length_m"), m(7, "own_length_m"), m(7, "avg_width_m"), m(7, "avg_thickness_m")), (180.0, 120.0, 120.0, 1.5, 0.1));
    // The apron on the 90° curve: 140 m of alignment, but the slab's middle
    // line (1 m off) is π/2 longer outside and shorter inside, and the edge
    // (2 m off) π. `length_m` stays the alignment's; `own_length_m` is the
    // element's own.
    let quarter = std::f64::consts::FRAC_PI_2;
    let near = |got: f64, want: f64| assert!((got - want).abs() < 6e-5, "{got} vs {want}");
    assert_eq!((m(11, "length_m"), m(13, "length_m")), (140.0, 140.0));
    near(m(11, "own_length_m"), 140.0 + quarter);
    near(m(13, "own_length_m"), 140.0 - quarter);
    near(m(11, "plan_area_m2"), 2.0 * (140.0 + quarter));
    near(m(12, "own_length_m"), 140.0 + 2.0 * quarter);
    near(m(14, "own_length_m"), 140.0 - 2.0 * quarter);
    // A point has a length and nothing else: an area item coded on one
    // (LAN-3, lines 17 and 19) reaches RME with no area. RME reports it.
    assert_eq!(e.lines[17].measures.keys().map(String::as_str).collect::<Vec<_>>(), ["length_m", "own_length_m"]);
    let text = e.to_json();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/rme_e2e_export.json");
    if std::env::var_os("RME_BLESS").is_some() {
        std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
        std::fs::write(path, &text).unwrap();
    }
    let want = std::fs::read_to_string(path).expect("tests/golden/rme_e2e_export.json (RME_BLESS=1 writes it)");
    assert_eq!(text, want, "the export changed: if meant, RME_BLESS=1 and tools/rme_e2e.sh --bless");
}
