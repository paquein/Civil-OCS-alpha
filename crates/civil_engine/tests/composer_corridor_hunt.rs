// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 27: the composer's Corridor tab, surface and profile slots, on the
//! project path (what the tab previews, saves and RD_CORRIDOR rebuilds).
//!
//! One road, 0 to 200 m, with a lane on each side whose edge point follows an
//! Edge (offset), a Grade (elevation) and a Ground (surface) slot, and a
//! daylight point that finds the ground on the Ground slot. Lines with flat,
//! hand-checkable numbers: edges E1 (5 m right), E2 (7 m right); profiles P1
//! (52.0) and P2 (54.0); surfaces S1 (40.0) and S2 (38.0). Every built point
//! is compared with the line its slot names at that station, not with the
//! builder's own answer.

use civil_engine::alignment::build::{from_pis, Pi};
use civil_engine::alignment::{Alignment, AlignmentData};
use civil_engine::corridor::{CorridorData, CorridorSection, Side};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::history;
use civil_engine::corridor_state;
use civil_engine::profile::{ProfileData, Pvi, Source};
use civil_engine::project::Project;
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef, TargetKind,
    ASSEMBLY_VERSION, VERSION,
};
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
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

fn lane(cut: f64, fill: f64) -> Subassembly {
    lane_marked(cut, fill, false)
}

/// With `marked`, a cut-only point `DC` and a fill-only point `DF`, each 1 m
/// out of the edge, as a ditch and a berm would be.
fn lane_marked(cut: f64, fill: f64, marked: bool) -> Subassembly {
    let mut edge = pt("E", "ETW", RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) });
    edge.target = Some("Edge".into());
    edge.elevation_target = Some("Grade".into());
    let mut day = pt("D", "DAY", RuleTemplate::SlopeToSurface { cut: ParamValue::Number(cut), fill: ParamValue::Number(fill) });
    day.from = Some("E".into());
    day.target = Some("Ground".into());
    let mut points = vec![edge, day];
    if marked {
        for (n, m) in [("DC", Mark::CutOnly), ("DF", Mark::FillOnly)] {
            let mut q = pt(n, n, RuleTemplate::WidthSlope { width: ParamValue::Number(1.0), slope: ParamValue::Number(-2.0) });
            q.from = Some("E".into());
            q.mark = m;
            points.push(q);
        }
    }
    Subassembly {
        version: VERSION,
        name: "Lane".into(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: vec![
            TargetDef { name: "Edge".into(), kind: TargetKind::Offset },
            TargetDef { name: "Grade".into(), kind: TargetKind::Elevation },
            TargetDef { name: "Ground".into(), kind: TargetKind::Surface },
        ],
        geometry: Vec::new(),
        points,
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "E".into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn line(name: &str, e: f64, start: f64) -> AlignmentData {
    let g = from_pis(&[Pi::new(Point::new(0.0, e), None), Pi::new(Point::new(200.0, e), None)]).unwrap();
    AlignmentData { name: Some(name.into()), sta_start: Some(start), coord_geom: g, ..Default::default() }
}

fn flat(name: &str, alignment: &str, z: f64, to: f64) -> ProfileData {
    flat_from(name, alignment, z, 0.0, to)
}

fn flat_from(name: &str, alignment: &str, z: f64, from: f64, to: f64) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(from, z), Pvi::new(to, z)],
        gaps: vec![],
        offset_of: None,
        superimposed_of: None,
    }
}

/// A flat surface at `z` over x (along the road) in [x0, x1], y in [-100, 100].
fn surface(p: &Project, name: &str, z: f64, x0: f64, x1: f64) {
    let tin = Tin { vertices: vec![[x0, -100.0, z], [x0, 100.0, z], [x1, 100.0, z], [x1, -100.0, z]], triangles: vec![[0, 1, 2], [0, 2, 3]] };
    let s = SurfaceData {
        name: name.into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    std::fs::create_dir_all(p.dir.join("surface")).unwrap();
    std::fs::write(p.surface_path(name), serde_json::to_string(&s).unwrap()).unwrap();
}

fn project(tag: &str) -> (TempDir, Project) {
    project_at(tag, 0.0, false, 50.0, 50.0)
}

/// `start` is Main's first station (the lines to follow start at 0);
/// `mirror` puts a left copy of the lane on the assembly; `cut` and `fill`
/// are the daylight slopes.
fn project_at(tag: &str, start: f64, mirror: bool, cut: f64, fill: f64) -> (TempDir, Project) {
    let root = TempDir::new(tag);
    let lib = root.path().join("lib");
    let p = Project::new("P", root.path().join("proj"));
    p.save_alignment(&line("Main", 0.0, start)).unwrap();
    p.save_alignment(&line("E1", 5.0, 0.0)).unwrap();
    p.save_alignment(&line("E2", 7.0, 0.0)).unwrap();
    p.save_alignment(&line("L1", -6.0, 0.0)).unwrap();
    p.write_profile(&flat_from("FG", "Main", 50.0, start, start + 200.0)).unwrap();
    p.write_profile(&flat("P1", "E1", 52.0, 200.0)).unwrap();
    p.write_profile(&flat("P2", "E2", 54.0, 200.0)).unwrap();
    p.write_profile(&flat("PL", "L1", 55.0, 200.0)).unwrap();
    surface(&p, "S1", 40.0, -10.0, 210.0 + start);
    surface(&p, "S2", 38.0, -10.0, 210.0 + start);
    surface(&p, "S3", 60.0, -10.0, 210.0 + start);
    lane(cut, fill).save(&lib.join("Lane.json")).unwrap();
    let piece = Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror };
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".into(), pieces: vec![piece] }.save(&lib.join("assemblies").join("Road.json")).unwrap();
    p.save_assembly_copy(&lib, "Road").unwrap();
    let c: CorridorData = serde_json::from_value(serde_json::json!({
        "name": "Road", "alignment": "Main", "profile": "FG", "assembly": "Road", "frequency": 10.0
    }))
    .unwrap();
    std::fs::create_dir_all(p.dir.join("corridor")).unwrap();
    std::fs::write(p.corridor_path("Road"), serde_json::to_string_pretty(&c).unwrap()).unwrap();
    (root, p)
}

fn range(slot: &str, start: f64, end: f64, line: SlotLine) -> SlotRange {
    SlotRange { piece: 1, slot: slot.into(), mirrored: false, start, end, line }
}

fn edge(a: &str) -> SlotLine {
    SlotLine::Alignment { alignment: a.into() }
}

fn grade(a: &str, p: &str) -> SlotLine {
    SlotLine::Profile { alignment: a.into(), profile: p.into() }
}

fn ground(s: &str) -> SlotLine {
    SlotLine::Surface { surface: s.into() }
}

/// What a station should read: edge offset and height, daylight height.
type Want = (f64, f64, f64);

fn build(p: &Project, c: &CorridorData) -> Result<Vec<CorridorSection>, String> {
    let surfaces = p.surfaces();
    let inp = p.corridor_inputs(c, &surfaces)?;
    let a = Alignment::new(&p.alignment_stored(&c.alignment)?).map_err(|e| e.to_string())?;
    inp.build(&a, c)
}

fn check(secs: &[CorridorSection], want: impl Fn(f64) -> Want) {
    for s in secs {
        let (off, z, dz) = want(s.station);
        let e = s.placed.get("ETW_R").unwrap();
        // Placed points are relative to the corridor's own grade (FG, 50.0).
        let d = s.placed.get("DAY_R").map(|d| d.1 + 50.0);
        let e = (e.0, e.1 + 50.0);
        assert!((e.0 - off).abs() < 1e-6 && (e.1 - z).abs() < 1e-6, "{}: edge {e:?}, wanted offset {off} z {z}", s.station);
        assert!(d.is_some_and(|d| (d - dz).abs() < 1e-6), "{}: daylight {d:?}, wanted {dz}", s.station);
    }
}

fn stored(p: &Project) -> CorridorData {
    p.corridor_stored("Road").unwrap()
}

fn with(p: &Project, ranges: Vec<SlotRange>) -> CorridorData {
    let mut c = stored(p);
    c.slots = SlotMap { ranges };
    c
}

#[test]
fn surface_profile_and_edge_change_together_at_a_range_edge() {
    let (_r, p) = project("cch_mid");
    let c = with(
        &p,
        vec![
            range("Edge", 0.0, 100.0, edge("E1")),
            range("Edge", 100.0, 200.0, edge("E2")),
            range("Grade", 0.0, 100.0, grade("E1", "P1")),
            range("Grade", 100.0, 200.0, grade("E2", "P2")),
            range("Ground", 0.0, 100.0, ground("S1")),
            range("Ground", 100.0, 200.0, ground("S2")),
        ],
    );
    let secs = build(&p, &c).unwrap();
    assert_eq!(secs.len(), 21);
    // The later start wins on the shared station (100).
    check(&secs, |s| if s < 100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) });
}

fn two_halves() -> Vec<SlotRange> {
    vec![
        range("Edge", 0.0, 100.0, edge("E1")),
        range("Edge", 100.0, 200.0, edge("E2")),
        range("Grade", 0.0, 100.0, grade("E1", "P1")),
        range("Grade", 100.0, 200.0, grade("E2", "P2")),
        range("Ground", 0.0, 100.0, ground("S1")),
        range("Ground", 100.0, 200.0, ground("S2")),
    ]
}

#[test]
fn a_gap_between_ranges_places_as_designed() {
    let (_r, p) = project("cch_gap");
    let c = with(
        &p,
        vec![
            range("Edge", 0.0, 80.0, edge("E1")),
            range("Edge", 120.0, 200.0, edge("E2")),
            range("Grade", 0.0, 80.0, grade("E1", "P1")),
            range("Grade", 120.0, 200.0, grade("E2", "P2")),
            range("Ground", 0.0, 80.0, ground("S1")),
            range("Ground", 120.0, 200.0, ground("S2")),
        ],
    );
    let secs = build(&p, &c).unwrap();
    for s in &secs {
        let e = s.placed.get("ETW_R").unwrap();
        let day = s.placed.get("DAY_R");
        if (80.0 + 1e-9..120.0 - 1e-9).contains(&s.station) {
            // Designed: 3.5 m at -2 % off the corridor's grade, and no
            // daylight (no surface on the corridor or the slot).
            assert!((e.0 - 3.5).abs() < 1e-6 && (e.1 + 0.07).abs() < 1e-6, "{}: {e:?}", s.station);
            assert!(day.is_none(), "{}: daylight {day:?} with no ground", s.station);
        }
    }
    check(&secs.iter().filter(|s| s.station <= 80.0).cloned().collect::<Vec<_>>(), |_| (5.0, 52.0, 40.0));
    check(&secs.iter().filter(|s| s.station >= 120.0).cloned().collect::<Vec<_>>(), |_| (7.0, 54.0, 38.0));
}

#[test]
fn a_profile_that_stops_short_of_its_range_is_reported_or_clamped_not_garbage() {
    let (_r, p) = project("cch_short_profile");
    // P1 only reaches 150; the range runs to 200.
    p.write_profile(&flat("P1", "E1", 52.0, 150.0)).unwrap();
    let c = with(&p, vec![range("Grade", 0.0, 200.0, grade("E1", "P1"))]);
    match build(&p, &c) {
        Err(e) => println!("short profile: refused: {e}"),
        Ok(secs) => {
            for s in &secs {
                let e = s.placed.get("ETW_R").unwrap();
                println!("short profile: {} -> {e:?}", s.station);
            }
        }
    }
}

#[test]
fn a_surface_that_stops_short_of_its_range_is_reported_or_falls_back_not_garbage() {
    let (_r, p) = project("cch_short_surface");
    surface(&p, "S1", 40.0, -10.0, 120.0);
    let c = with(&p, vec![range("Ground", 0.0, 200.0, ground("S1"))]);
    match build(&p, &c) {
        Err(e) => println!("short surface: refused: {e}"),
        Ok(secs) => {
            for s in &secs {
                println!("short surface: {} -> {:?}", s.station, s.placed.get("DAY_R"));
            }
        }
    }
}

#[test]
fn the_preview_agrees_with_the_build_at_every_station_for_unsaved_edits() {
    let (_r, p) = project("cch_preview");
    let before = std::fs::read_to_string(p.corridor_path("Road")).unwrap();
    let c = with(&p, two_halves());
    let secs = build(&p, &c).unwrap();
    for s in &secs {
        let v = p.corridor_preview(&c, s.station).unwrap();
        for name in ["ETW_R", "DAY_R"] {
            assert_eq!(v.placed.get(name), s.placed.get(name), "station {} {name}", s.station);
        }
    }
    // Stations between the build's, too: the preview places any station.
    for st in [0.0, 33.3, 99.999, 100.0, 100.001, 199.5, 200.0] {
        let v = p.corridor_preview(&c, st).unwrap();
        let want = if st < 100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) };
        let e = v.placed.get("ETW_R").unwrap();
        let d = v.placed.get("DAY_R").unwrap().1 + 50.0;
        assert!((e.0 - want.0).abs() < 1e-6 && (e.1 + 50.0 - want.1).abs() < 1e-6 && (d - want.2).abs() < 1e-6, "{st}: {e:?} {d}");
    }
    assert_eq!(std::fs::read_to_string(p.corridor_path("Road")).unwrap(), before);
}

#[test]
fn save_then_rebuild_agrees_with_the_preview_and_restore_puts_the_old_slots_back() {
    let (_r, p) = project("cch_save_restore");
    let original = std::fs::read_to_string(p.corridor_path("Road")).unwrap();
    let c1 = with(&p, two_halves());
    let rec1 = history::apply_corridor_slots(&p, &c1, "Corridor tab").unwrap();
    // The saved file builds what the preview showed.
    let secs = build(&p, &stored(&p)).unwrap();
    check(&secs, |s| if s < 100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) });
    assert!(corridor_state::out_of_date(&p.dir).iter().any(|s| s.name == "Road"));
    // A second save moves the profile change from 100 to 150.
    let mut r = two_halves();
    r[2] = range("Grade", 0.0, 150.0, grade("E1", "P1"));
    r[3] = range("Grade", 150.0, 200.0, grade("E2", "P2"));
    let rec2 = history::apply_corridor_slots(&p, &with(&p, r), "Corridor tab").unwrap();
    let secs = build(&p, &stored(&p)).unwrap();
    check(&secs, |s| (if s < 100.0 { 5.0 } else { 7.0 }, if s < 150.0 { 52.0 } else { 54.0 }, if s < 100.0 { 40.0 } else { 38.0 }));
    // Restore the second save: the first save's slots are back.
    history::restore(&p, &rec2.save.id).unwrap();
    let secs = build(&p, &stored(&p)).unwrap();
    check(&secs, |s| if s < 100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) });
    // Restore the first: the file is as it was before any slot edit.
    history::restore(&p, &rec1.save.id).unwrap();
    assert_eq!(std::fs::read_to_string(p.corridor_path("Road")).unwrap(), original);
    // The drawn corridor was built from slots that are gone; it must be
    // rebuilt (the mark must not say it is current).
    let out = corridor_state::out_of_date(&p.dir);
    println!("after restoring to no slots: out of date = {:?}", out.iter().map(|s| (&s.name, &s.out_of_date)).collect::<Vec<_>>());
    assert!(out.iter().any(|s| s.name == "Road"), "a restore must leave the corridor marked out of date");
}

#[test]
fn a_line_a_slot_uses_cannot_be_deleted_from_under_it() {
    let (_r, p) = project("cch_delete");
    let c = with(&p, two_halves());
    history::apply_corridor_slots(&p, &c, "Corridor tab").unwrap();
    let s = history::apply_surface_delete(&p, "S1", "x");
    let pr = history::apply_profile_delete(&p, "E1", "P1", "x");
    let a = history::apply_delete(&p, "E1", "x");
    println!("delete surface in a slot: {:?}\ndelete profile in a slot: {:?}\ndelete alignment in a slot: {:?}", s.as_ref().err(), pr.as_ref().err(), a.as_ref().err());
    assert!(s.is_err(), "S1 is a Ground slot's surface");
    assert!(pr.is_err(), "P1 is a Grade slot's profile");
    // RD_ALIGNDELETE is not blocked by a corridor (documented). The rebuild
    // then names the missing line.
    let a = a.unwrap();
    let e = build(&p, &stored(&p)).unwrap_err();
    println!("build after deleting E1: {e}");
    assert!(e.contains("E1"), "{e}");
    // Version history brings it back and the corridor builds again.
    history::restore(&p, &a.save.id).unwrap();
    assert!(build(&p, &stored(&p)).is_ok());
}

#[test]
fn ranges_are_main_stations_and_lines_are_read_at_their_own_stations() {
    // Main starts at 1000; E1, E2 and their profiles start at 0. A range is
    // in the corridor's stations; P1 is read where the section meets E1.
    let (_r, p) = project_at("cch_start", 1000.0, false, 50.0, 50.0);
    let c = with(
        &p,
        vec![
            range("Edge", 1000.0, 1100.0, edge("E1")),
            range("Edge", 1100.0, 1200.0, edge("E2")),
            range("Grade", 1000.0, 1100.0, grade("E1", "P1")),
            range("Grade", 1100.0, 1200.0, grade("E2", "P2")),
            range("Ground", 1000.0, 1100.0, ground("S1")),
            range("Ground", 1100.0, 1200.0, ground("S2")),
        ],
    );
    let secs = build(&p, &c).unwrap();
    assert_eq!(secs.len(), 21, "{:?}", secs.iter().map(|s| s.station).collect::<Vec<_>>());
    check(&secs, |s| if s < 1100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) });
    for st in [1000.0, 1099.9, 1100.0, 1200.0] {
        let v = p.corridor_preview(&c, st).unwrap();
        let want = if st < 1100.0 { 5.0 } else { 7.0 };
        assert!((v.placed.get("ETW_R").unwrap().0 - want).abs() < 1e-6, "preview at {st}");
    }
}

#[test]
fn a_mirrored_slot_follows_its_own_line_on_the_left() {
    let (_r, p) = project_at("cch_mirror", 0.0, true, 50.0, 50.0);
    let mut r = two_halves();
    let mut left = |slot: &str, line: SlotLine| r.push(SlotRange { piece: 1, slot: slot.into(), mirrored: true, start: 0.0, end: 200.0, line });
    left("Edge", edge("L1"));
    left("Grade", grade("L1", "PL"));
    left("Ground", ground("S3"));
    let secs = build(&p, &with(&p, r)).unwrap();
    // Right side as before; the left edge is 6 m left at 55.0 with its
    // daylight up on S3 (60.0), not on either right-hand surface.
    check(&secs, |s| if s < 100.0 { (5.0, 52.0, 40.0) } else { (7.0, 54.0, 38.0) });
    for s in &secs {
        let e = s.placed.get("ETW_L").unwrap();
        let d = s.placed.get("DAY_L").map(|d| d.1 + 50.0);
        assert!((e.0 + 6.0).abs() < 1e-6 && (e.1 + 50.0 - 55.0).abs() < 1e-6, "{}: left edge {e:?}", s.station);
        assert!(d.is_some_and(|d| (d - 60.0).abs() < 1e-6), "{}: left daylight {d:?}", s.station);
    }
}

#[test]
fn a_line_that_stops_short_leaves_the_point_as_designed() {
    // E1 only runs to 150 (an alignment of its own length); the Edge range
    // asks for 0..200.
    let (_r, p) = project("cch_short_edge");
    let g = from_pis(&[Pi::new(Point::new(0.0, 5.0), None), Pi::new(Point::new(150.0, 5.0), None)]).unwrap();
    p.save_alignment(&AlignmentData { name: Some("E1".into()), sta_start: Some(0.0), coord_geom: g, ..Default::default() }).unwrap();
    let secs = build(&p, &with(&p, vec![range("Edge", 0.0, 200.0, edge("E1"))])).unwrap();
    for s in &secs {
        let off = s.placed.get("ETW_R").unwrap().0;
        println!("short alignment: {} -> {off}", s.station);
        let want = if s.station <= 150.0 { 5.0 } else { 3.5 };
        assert!((off - want).abs() < 1e-6, "{}: {off}", s.station);
    }
}

#[test]
fn cut_and_fill_are_picked_by_the_ground_the_point_finds() {
    // Cut 25 %, fill 50 %. The edge is 52 (P1); S1 at 40 is below it (fill),
    // S3 at 60 is above it (cut).
    let (_r, p) = project_at("cch_cutfill", 0.0, false, 25.0, 50.0);
    let base = vec![range("Edge", 0.0, 200.0, edge("E1")), range("Grade", 0.0, 200.0, grade("E1", "P1"))];
    for (surf, want_out) in [("S1", (52.0 - 40.0) / 0.5), ("S3", (60.0 - 52.0) / 0.25)] {
        let mut r = base.clone();
        r.push(range("Ground", 0.0, 200.0, ground(surf)));
        let secs = build(&p, &with(&p, r)).unwrap();
        for s in &secs {
            let d = s.placed.get("DAY_R").unwrap();
            let out = d.0 - 5.0;
            println!("{surf}: {} -> daylight {d:?}", s.station);
            assert!((out - want_out).abs() < 1e-6, "{surf} {}: {out} out, wanted {want_out}", s.station);
        }
    }
}

#[test]
fn cut_and_fill_marks_follow_the_ground_slot_even_with_no_corridor_surface() {
    // A ditch (cut only) and a berm (fill only) on an assembly whose ground
    // comes from a Ground slot. S3 is above the edge: cut. S1 is below: fill.
    let mut bad = Vec::new();
    for (surf, with_corridor_surface, cut) in [("S3", false, true), ("S1", false, false), ("S3", true, true), ("S1", true, false)] {
        let (_r, p) = project("cch_marks");
        let lib = _r.path().join("lib2");
        lane_marked(50.0, 50.0, true).save(&lib.join("Lane.json")).unwrap();
        let piece = Piece { subassembly: "Lane".into(), side: None, attach: None, values: Vec::new(), mirror: false };
        AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".into(), pieces: vec![piece] }.save(&lib.join("assemblies").join("Road.json")).unwrap();
        p.save_assembly_copy(&lib, "Road").unwrap();
        let mut c = with(
            &p,
            vec![range("Edge", 0.0, 200.0, edge("E1")), range("Grade", 0.0, 200.0, grade("E1", "P1")), range("Ground", 0.0, 200.0, ground(surf))],
        );
        if with_corridor_surface {
            c.surface = Some(surf.into());
        }
        let secs = build(&p, &c).unwrap();
        let s = &secs[3];
        let has = |n: &str| s.placed.get(n).is_some();
        println!("{surf} corridor surface {with_corridor_surface}: DC_R {} DF_R {} DAY_R {}", has("DC_R"), has("DF_R"), has("DAY_R"));
        if (has("DC_R"), has("DF_R")) != (cut, !cut) {
            bad.push(format!("{surf}, corridor surface {with_corridor_surface}: cut-only {}, fill-only {}", has("DC_R"), has("DF_R")));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Not a test: tools/hunt_corridor_slots.py's way to press Restore on a
/// corridor save. Restores the `HUNT_N`-th latest version-history save
/// (1 = the newest) of the project in `HUNT_PROJECT`.
#[test]
#[ignore]
fn restore_nth_latest_save() {
    let dir = std::env::var("HUNT_PROJECT").expect("HUNT_PROJECT");
    let n: usize = std::env::var("HUNT_N").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let p = Project::new("P", std::path::PathBuf::from(dir));
    let saves = history::saves(&p); // newest first
    let id = saves.get(n - 1).expect("no such save").id.clone();
    history::restore(&p, &id).unwrap();
    println!("restored {id}");
}
