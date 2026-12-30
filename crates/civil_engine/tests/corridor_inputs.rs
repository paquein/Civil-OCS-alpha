// SPDX-License-Identifier: GPL-3.0-or-later
//! A corridor's inputs load every line its slot maps name. A profile slot
//! loads the profile's alignment too: the builder reads an elevation target
//! through it, so a profile slot whose alignment no offset slot names used
//! to be refused with "No alignment ..." (#1789).

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{CorridorData, Side};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::project::Project;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef, TargetKind,
    ASSEMBLY_VERSION, VERSION,
};
use civil_engine::test_support::TempDir;
use civil_engine::Point;

fn pt(name: &str, code: &str, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: vec![code.to_owned()],
        line_by_name: false,
        from: None,
        rule,
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: None,
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    }
}

/// A lane whose edge follows only the "Grade" elevation slot: its width has
/// no offset slot and stays as designed.
fn lane() -> Subassembly {
    let mut edge = pt("E", "ETW", RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) });
    edge.elevation_target = Some("Grade".to_owned());
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: vec![TargetDef { name: "Grade".to_owned(), kind: TargetKind::Elevation }],
        geometry: Vec::new(),
        points: vec![edge],
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".to_owned(), to: "E".to_owned(), codes: vec!["Top".to_owned()], mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn line(name: &str, e: f64) -> AlignmentData {
    let g = from_pis(&[Pi::new(Point::new(0.0, e), None), Pi::new(Point::new(200.0, e), None)]).unwrap();
    AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }
}

fn flat(name: &str, alignment: &str, z: f64) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, z), Pvi::new(200.0, z)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

#[test]
fn a_profile_slot_loads_its_alignment_without_an_offset_slot() {
    let root = TempDir::new("ci_profile_align");
    let lib = root.path().join("lib");
    let p = Project::new("P", root.path().join("proj"));
    p.save_alignment(&line("Main", 0.0)).unwrap();
    p.save_alignment(&line("E1", 5.0)).unwrap();
    p.write_profile(&flat("FG", "Main", 50.0)).unwrap();
    p.write_profile(&flat("P1", "E1", 52.0)).unwrap();
    lane().save(&lib.join("Lane.json")).unwrap();
    let piece = Piece { subassembly: "Lane".to_owned(), side: None, attach: None, values: Vec::new(), mirror: true };
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".to_owned(), pieces: vec![piece] }
        .save(&lib.join("assemblies").join("Road.json"))
        .unwrap();
    p.save_assembly_copy(&lib, "Road").unwrap();

    // Only the elevation slot is mapped: E1 is no offset slot's alignment.
    // Before #1789 E1 was not loaded and the build stopped with
    // "No alignment 'E1' for the slot of point 'ETW_R'".
    let grade = SlotRange {
        piece: 1,
        slot: "Grade".to_owned(),
        mirrored: false,
        start: 0.0,
        end: 200.0,
        line: SlotLine::Profile { alignment: "E1".to_owned(), profile: "P1".to_owned() },
    };
    let c = CorridorData {
        name: "C".into(),
        alignment: "Main".into(),
        profile: "FG".into(),
        assembly: "Road".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 50.0,
        targets: vec![],
        elevation_targets: vec![],
        regions: vec![],
        slots: SlotMap { ranges: vec![grade] },
        curve_frequency: None,
    };
    let inp = p.corridor_inputs(&c, &[]).unwrap();
    let a = Alignment::new(&p.alignment_stored("Main").unwrap()).unwrap();
    let secs = inp.build(&a, &c).unwrap();
    assert_eq!(secs.iter().map(|s| s.station).collect::<Vec<_>>(), [0.0, 50.0, 100.0, 150.0, 200.0]);
    for s in &secs {
        // P1 is 2 m over the corridor's grade; the right edge has no offset
        // slot and keeps its designed 3.5 m at -2 % (0.07 m below grade).
        let right = s.placed.get("ETW_R").unwrap();
        assert!(near(right, (3.5, 2.0)), "{}: right edge {right:?}", s.station);
        let left = s.placed.get("ETW_L").unwrap();
        assert!(near(left, (-3.5, -0.07)), "{}: left edge {left:?}", s.station);
    }
}
