// SPDX-License-Identifier: GPL-3.0-or-later
//! Corridor slot maps: a generic target slot follows an actual line per
//! station range.

use civil_engine::corridor::{ElevationTarget, Side, Target};
use civil_engine::corridor_slots::{SlotLine, SlotMap, SlotRange};
use civil_engine::subassembly::{
    AssemblyFile, LinkTemplate, Mark, PCodeLibrary, ParamValue, Piece, PointTemplate, RuleTemplate, Subassembly, TargetDef,
    TargetKind, ASSEMBLY_VERSION, VERSION,
};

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

/// A lane whose edge follows the "Edge" offset slot and the "Grade"
/// elevation slot, and whose daylight finds the "Ground" surface slot.
fn lane() -> Subassembly {
    let mut edge = pt("E", "ETW", RuleTemplate::WidthSlope { width: ParamValue::Number(3.5), slope: ParamValue::Number(-2.0) });
    edge.target = Some("Edge".to_owned());
    edge.elevation_target = Some("Grade".to_owned());
    let mut day = pt("D", "DAY", RuleTemplate::SlopeToSurface { cut: ParamValue::Number(-2.0), fill: ParamValue::Number(-2.0) });
    day.from = Some("E".to_owned());
    day.target = Some("Ground".to_owned());
    Subassembly {
        version: VERSION,
        name: "Lane".to_owned(),
        side: Side::Right,
        parameters: Vec::new(),
        targets: vec![
            TargetDef { name: "Edge".to_owned(), kind: TargetKind::Offset },
            TargetDef { name: "Grade".to_owned(), kind: TargetKind::Elevation },
            TargetDef { name: "Ground".to_owned(), kind: TargetKind::Surface },
        ],
        geometry: Vec::new(),
        points: vec![edge, day],
        links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".to_owned(), to: "E".to_owned(), codes: vec!["Top".to_owned()], mark: Mark::Always, auxiliary: false }],
        shapes: Vec::new(),
        logic: None,
    }
}

fn file() -> AssemblyFile {
    let piece = Piece { subassembly: "Lane".to_owned(), side: None, attach: None, values: Vec::new(), mirror: true };
    AssemblyFile { version: ASSEMBLY_VERSION, name: "Road".to_owned(), pieces: vec![piece] }
}

fn uses() -> Vec<civil_engine::subassembly::SlotUse> {
    file().resolve_slots(&[lane()], &PCodeLibrary::default()).unwrap().1
}

fn range(slot: &str, start: f64, end: f64, line: SlotLine) -> SlotRange {
    SlotRange { piece: 1, slot: slot.to_owned(), mirrored: false, start, end, line }
}

fn mrange(slot: &str, start: f64, end: f64, line: SlotLine) -> SlotRange {
    SlotRange { mirrored: true, ..range(slot, start, end, line) }
}

fn al(name: &str) -> SlotLine {
    SlotLine::Alignment { alignment: name.to_owned() }
}

#[test]
fn slot_uses_name_the_placed_points_of_both_sides() {
    let u = uses();
    let edge: Vec<&str> = u.iter().filter(|u| u.slot == "Edge").map(|u| u.point.as_str()).collect();
    assert_eq!(edge, ["ETW_R", "ETW_L"]);
    let flags: Vec<bool> = u.iter().filter(|u| u.slot == "Edge").map(|u| u.mirrored).collect();
    assert_eq!(flags, [false, true], "the mirrored copy has its own slot");
    let grade = u.iter().filter(|u| u.slot == "Grade" && u.elevation).count();
    assert_eq!(grade, 2);
    assert!(u.iter().all(|u| u.piece == 1));
}

#[test]
fn resolve_picks_the_range_and_includes_its_edges() {
    let u = uses();
    let m = SlotMap {
        ranges: vec![
            range("Edge", 0.0, 100.0, al("A")),
            range("Edge", 100.0, 250.0, al("B")),
            mrange("Edge", 0.0, 100.0, al("A")),
            mrange("Edge", 100.0, 250.0, al("B")),
        ],
    };
    let at = |st: f64| m.resolve(&u, st).unwrap().width;
    let t = |p: &str, a: &str| Target { point: p.to_owned(), alignment: a.to_owned() };
    assert_eq!(at(0.0), [t("ETW_R", "A"), t("ETW_L", "A")], "the first station is in");
    assert_eq!(at(99.999), [t("ETW_R", "A"), t("ETW_L", "A")]);
    assert_eq!(at(100.0), [t("ETW_R", "B"), t("ETW_L", "B")], "a shared edge takes the later range");
    assert_eq!(at(250.0), [t("ETW_R", "B"), t("ETW_L", "B")], "the last station is in");
    assert!(at(250.001).is_empty(), "past the last range the slot is unset");
    assert!(at(-0.001).is_empty());
}

#[test]
fn elevation_and_surface_slots_resolve_to_their_own_targets() {
    let u = uses();
    let m = SlotMap {
        ranges: vec![
            range("Grade", 0.0, 50.0, SlotLine::Profile { alignment: "E1".to_owned(), profile: "FG".to_owned() }),
            mrange("Grade", 0.0, 50.0, SlotLine::Profile { alignment: "E1".to_owned(), profile: "FG".to_owned() }),
            range("Ground", 0.0, 50.0, SlotLine::Surface { surface: "EG".to_owned() }),
            mrange("Ground", 0.0, 50.0, SlotLine::Surface { surface: "EG".to_owned() }),
        ],
    };
    let r = m.resolve(&u, 50.0).unwrap();
    assert!(r.width.is_empty());
    assert_eq!(
        r.elevation,
        [
            ElevationTarget { point: "ETW_R".to_owned(), alignment: "E1".to_owned(), profile: "FG".to_owned() },
            ElevationTarget { point: "ETW_L".to_owned(), alignment: "E1".to_owned(), profile: "FG".to_owned() },
        ]
    );
    assert_eq!(r.surfaces.len(), 2);
    assert_eq!(r.surfaces[0], ("DAY_R".to_owned(), "EG".to_owned()));
}

#[test]
fn an_unset_slot_and_an_empty_map_leave_points_as_designed() {
    let u = uses();
    let r = SlotMap::default().resolve(&u, 10.0).unwrap();
    assert!(r.width.is_empty() && r.elevation.is_empty() && r.surfaces.is_empty());
}

#[test]
fn refusals_say_which_slot_and_why() {
    let u = uses();
    let msg = |m: SlotMap| m.validate(&u).unwrap_err().to_string();
    let unknown = msg(SlotMap { ranges: vec![range("Nope", 0.0, 1.0, al("A"))] });
    assert!(unknown.contains("'Nope'") && unknown.contains("not used"), "{unknown}");
    let wrong = msg(SlotMap { ranges: vec![range("Edge", 0.0, 1.0, SlotLine::Surface { surface: "EG".to_owned() })] });
    assert!(wrong.contains("'Edge'") && wrong.contains("an alignment") && wrong.contains("a surface"), "{wrong}");
    let wrong = msg(SlotMap { ranges: vec![range("Grade", 0.0, 1.0, al("A"))] });
    assert!(wrong.contains("a profile"), "{wrong}");
    let over = msg(SlotMap { ranges: vec![range("Edge", 0.0, 100.0, al("A")), range("Edge", 99.0, 200.0, al("B"))] });
    assert!(over.contains("overlapping") && over.contains("'Edge'"), "{over}");
    let backwards = msg(SlotMap { ranges: vec![range("Edge", 5.0, 5.0, al("A"))] });
    assert!(backwards.contains("below"), "{backwards}");
    let mut other_piece = range("Edge", 0.0, 1.0, al("A"));
    other_piece.piece = 2;
    assert!(msg(SlotMap { ranges: vec![other_piece] }).contains("piece 2"));
    // The same range on two different slots is fine.
    SlotMap { ranges: vec![range("Edge", 0.0, 9.0, al("A")), range("Grade", 0.0, 9.0, SlotLine::Profile { alignment: "A".to_owned(), profile: "FG".to_owned() })] }
        .validate(&u)
        .unwrap();
}

#[test]
fn the_map_round_trips_and_an_old_file_loads_empty() {
    let m = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, al("A"))] };
    let json = serde_json::to_string(&m).unwrap();
    assert!(json.contains("\"kind\":\"alignment\""), "{json}");
    assert_eq!(serde_json::from_str::<SlotMap>(&json).unwrap(), m);
    assert_eq!(serde_json::from_str::<SlotMap>("{}").unwrap(), SlotMap::default());
}

#[test]
fn left_and_right_follow_different_lines_and_one_side_may_stay_unset() {
    let u = uses();
    let t = |p: &str, a: &str| Target { point: p.to_owned(), alignment: a.to_owned() };
    let both = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, al("RIGHT")), mrange("Edge", 0.0, 100.0, al("LEFT"))] };
    assert_eq!(both.resolve(&u, 40.0).unwrap().width, [t("ETW_R", "RIGHT"), t("ETW_L", "LEFT")]);
    // Same station range on both sides is not an overlap.
    both.validate(&u).unwrap();
    // Only the piece's own side mapped: the copy stays as designed.
    let one = SlotMap { ranges: vec![range("Edge", 0.0, 100.0, al("RIGHT"))] };
    assert_eq!(one.resolve(&u, 40.0).unwrap().width, [t("ETW_R", "RIGHT")]);
    // Only the copy mapped.
    let other = SlotMap { ranges: vec![mrange("Edge", 0.0, 100.0, al("LEFT"))] };
    assert_eq!(other.resolve(&u, 100.0).unwrap().width, [t("ETW_L", "LEFT")]);
    // Overlap is judged per side.
    let over = SlotMap { ranges: vec![mrange("Edge", 0.0, 100.0, al("A")), mrange("Edge", 50.0, 150.0, al("B"))] };
    assert!(over.validate(&u).unwrap_err().to_string().contains("mirrored copy"));
}

#[test]
fn an_old_range_without_the_flag_loads_as_the_pieces_own_side() {
    let r: SlotRange = serde_json::from_str(
        r#"{"piece":1,"slot":"Edge","start":0.0,"end":5.0,"line":{"kind":"alignment","alignment":"A"}}"#,
    )
    .unwrap();
    assert!(!r.mirrored);
}
