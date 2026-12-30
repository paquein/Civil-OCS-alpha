// SPDX-License-Identifier: LGPL-2.1-or-later
//! Editing a piece point by point: delete (several at once), add a point by
//! a rule, a point on the origin, a link, a point in a link's middle, and
//! finding a Subassembly Parameter by a typed name. Synthetic pieces only.

use civil_engine::corridor::Side;
use civil_engine::subassembly::{
    parameter_like, parameter_named, LinkTemplate, Logic, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleKind, RuleTemplate, ShapeTemplate, Subassembly,
    WhenEntry, LOGIC_VERSION, VERSION,
};

fn number(v: f64) -> ParamValue {
    ParamValue::Number(v)
}

fn deltas(dx: f64, dy: f64) -> RuleTemplate {
    RuleTemplate::DeltaXY { dx: number(dx), dy: number(dy) }
}

fn point(name: &str, from: Option<&str>, rule: RuleTemplate) -> PointTemplate {
    PointTemplate { rme: Vec::new(),
        name: name.to_owned(),
        codes: Vec::new(),
        line_by_name: false,
        from: from.map(str::to_owned),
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

fn link(from: &str, to: &str, code: Option<&str>) -> LinkTemplate {
    LinkTemplate { rme: Vec::new(), from: from.to_owned(), to: to.to_owned(), codes: code.map(str::to_owned).into_iter().collect(), mark: Mark::Always, auxiliary: false }
}

/// A curb: P1 on the origin, a chain P1-P2-P3-P4 along the top (P3 by a
/// width and slope that follow parameters), P5 under P1, and a shape.
fn curb() -> Subassembly {
    Subassembly {
        version: VERSION,
        name: "Curb".to_owned(),
        side: Side::Right,
        parameters: vec![
            Parameter::new("Width".to_owned(), ParameterValue::Number(0.5)),
            Parameter::new("Slope".to_owned(), ParameterValue::Number(-2.0)),
        ],
        targets: Vec::new(),
        geometry: Vec::new(),
        points: vec![
            point("P1", None, deltas(0.0, 0.0)),
            point("P2", Some("P1"), deltas(0.3, -0.02)),
            point(
                "P3",
                Some("P2"),
                RuleTemplate::WidthSlope { width: ParamValue::Name("Width".to_owned()), slope: ParamValue::Name("Slope".to_owned()) },
            ),
            point("P4", Some("P3"), RuleTemplate::Depth { depth: number(0.2) }),
            point("P5", Some("P1"), RuleTemplate::Depth { depth: number(0.2) }),
        ],
        links: vec![
            link("P1", "P2", Some("TOP")),
            link("P2", "P3", Some("TOP")),
            link("P3", "P4", None),
            link("P4", "P5", Some("DATUM")),
            link("P5", "P1", None),
        ],
        shapes: vec![ShapeTemplate { rme: Vec::new(),
            name: "Concrete".to_owned(),
            code: None,
            points: ["P1", "P2", "P3", "P4", "P5"].map(str::to_owned).to_vec(),
            look: None,
        }],
        logic: None,
    }
}

fn at(sub: &Subassembly, name: &str) -> (f64, f64) {
    sub.bones().unwrap().get(name).unwrap()
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn deleting_a_point_restarts_its_followers_in_place_and_drops_its_links() {
    let sub = curb();
    let edit = sub.delete_items(&names(&["P2"]), &[]).unwrap();
    let new = &edit.sub;
    assert!(new.points.iter().all(|p| p.name != "P2"));
    // P3 started from P2: it starts from P1 now and has not moved; P4 follows.
    assert_eq!(new.points.iter().find(|p| p.name == "P3").unwrap().from.as_deref(), Some("P1"));
    for name in ["P1", "P3", "P4", "P5"] {
        assert!(close(at(new, name), at(&sub, name)), "{name}");
    }
    // Its two links went, the others stay with their codes.
    assert_eq!(new.links, vec![link("P3", "P4", None), link("P4", "P5", Some("DATUM")), link("P5", "P1", None)]);
    assert_eq!(new.shapes[0].points, names(&["P1", "P3", "P4", "P5"]));
    let text = edit.notes.join(" ");
    assert!(text.contains("Point 'P3' now starts from 'P1' (it started from 'P2') and stays where it was"), "{text}");
    // The slope still equals the parameter, so it keeps following it; the
    // width changed, so it is a number now.
    assert!(text.contains("no longer follows Width"), "{text}");
    assert!(text.contains("Removed 2 links that ended at a removed point."), "{text}");
    assert!(text.contains("Shape 'Concrete' no longer goes through the removed point."), "{text}");
    new.validate().unwrap();
}

#[test]
fn several_points_and_links_go_in_one_batch_and_a_chain_skips_every_removed_start() {
    let sub = curb();
    let edit = sub.delete_items(&names(&["P2", "P3", "P5"]), &[4]).unwrap();
    let new = &edit.sub;
    assert_eq!(new.points.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["P1", "P4"]);
    // P4 started from P3, which started from P2: both gone, so from P1.
    assert_eq!(new.points[1].from.as_deref(), Some("P1"));
    assert!(close(at(new, "P4"), at(&sub, "P4")));
    assert!(new.links.is_empty());
    // Two points left: the shape goes, and says so.
    assert!(new.shapes.is_empty());
    assert!(edit.notes.iter().any(|n| n == "Removed shape 'Concrete' (fewer than 3 points were left)."), "{:?}", edit.notes);
    // Link 4 was asked for itself, so it is not counted as collateral.
    assert!(edit.notes.iter().any(|n| n.starts_with("Removed 4 links")), "{:?}", edit.notes);
}

#[test]
fn deleting_the_first_point_restarts_its_followers_from_the_origin() {
    let sub = curb();
    let edit = sub.delete_items(&names(&["P1"]), &[]).unwrap();
    assert_eq!(edit.sub.points[0].name, "P2");
    assert_eq!(edit.sub.points[0].from, None);
    assert!(close(at(&edit.sub, "P5"), at(&sub, "P5")));
    assert!(edit.notes.iter().any(|n| n.contains("now starts from 'Origin'")), "{:?}", edit.notes);
}

#[test]
fn deleting_links_alone_keeps_every_point_and_shape() {
    let sub = curb();
    let edit = sub.delete_items(&[], &[1, 3]).unwrap();
    assert_eq!(edit.sub.points, sub.points);
    assert_eq!(edit.sub.shapes, sub.shapes);
    assert_eq!(edit.sub.links, vec![link("P2", "P3", Some("TOP")), link("P4", "P5", Some("DATUM")), link("P5", "P1", None)]);
    assert!(edit.notes.is_empty());
    assert!(sub.delete_items(&[], &[9]).is_err());
    assert!(sub.delete_items(&names(&["Nope"]), &[]).is_err());
}

#[test]
fn a_batch_is_refused_whole_when_a_staying_condition_reads_a_removed_point() {
    let mut sub = curb();
    sub.version = LOGIC_VERSION;
    sub.set_logic(Logic::new(vec![
        WhenEntry { point: "P4".to_owned(), condition: "P2.Y < 0".to_owned() },
        WhenEntry { point: "P5".to_owned(), condition: "Width > 0".to_owned() },
    ]));
    sub.validate().unwrap();
    let error = sub.delete_items(&names(&["P5", "P2"]), &[]).unwrap_err().to_string();
    assert_eq!(error, "Cannot remove point 'P2': the condition of 'P4' reads it. Change or remove that condition first.");
    // With the reader in the batch too it goes, and the gone points' own
    // conditions go with them.
    let edit = sub.delete_items(&names(&["P5", "P2", "P4"]), &[]).unwrap();
    assert!(edit.sub.logic().unwrap().is_none_or(|l| l.when.is_empty()));
    edit.sub.validate().unwrap();
}

#[test]
fn a_point_is_added_by_each_rule_kind_that_can_reach_the_click() {
    let sub = curb();
    for kind in [RuleKind::DeltaXY, RuleKind::WidthSlope, RuleKind::DeltaXSlope, RuleKind::DistanceAngle] {
        let edit = sub.add_point(Some("P3"), kind, 1.5, 0.1, true).unwrap();
        assert_eq!(edit.added.as_deref(), Some("P6"));
        let new = edit.sub.points.last().unwrap();
        assert_eq!((new.name.as_str(), new.from.as_deref(), new.rule.kind()), ("P6", Some("P3"), kind));
        assert!(close(at(&edit.sub, "P6"), (1.5, 0.1)), "{kind:?}");
        assert_eq!(edit.sub.links.last().unwrap(), &link("P3", "P6", None));
    }
    // From the origin, without a link.
    let edit = sub.add_point(None, RuleKind::DeltaXY, -0.4, 0.3, false).unwrap();
    assert_eq!(edit.sub.points.last().unwrap().from, None);
    assert_eq!(edit.sub.links.len(), sub.links.len());
    // A depth cannot reach a point off to the side, and says so; nothing
    // may sit on its own start.
    let error = sub.add_point(Some("P3"), RuleKind::Depth, 1.5, 0.1, true).unwrap_err().to_string();
    assert!(error.contains("rule cannot place a point"), "{error}");
    let p3 = at(&sub, "P3");
    assert!(sub.add_point(Some("P3"), RuleKind::DeltaXY, p3.0, p3.1, true).is_err());
    // A daylight takes its starting values: the click cannot say them.
    let edit = sub.add_point(Some("P4"), RuleKind::SlopeToSurface, 3.0, 0.0, true).unwrap();
    assert_eq!(edit.sub.points.last().unwrap().rule, RuleTemplate::default_for(RuleKind::SlopeToSurface));
}

#[test]
fn a_point_on_the_origin_takes_the_origins_link_ends_and_is_refused_twice() {
    let mut sub = curb();
    // As a drawn piece has it: no point on the origin, links from it.
    sub = sub.delete_items(&names(&["P1"]), &[]).unwrap().sub;
    sub.links = vec![link("Origin", "P2", Some("TOP")), link("P5", "Origin", None)];
    sub.shapes = vec![ShapeTemplate { rme: Vec::new(), name: "S".to_owned(), code: None, points: names(&["Origin", "P2", "P5"]), look: None }];
    assert!(sub.points_at((0.0, 0.0)).is_empty());
    let edit = sub.add_origin_point().unwrap();
    assert_eq!(edit.added.as_deref(), Some("P1"));
    assert_eq!(edit.sub.points[0], point("P1", None, deltas(0.0, 0.0)));
    assert_eq!(edit.sub.links, vec![link("P1", "P2", Some("TOP")), link("P5", "P1", None)]);
    assert_eq!(edit.sub.shapes[0].points, names(&["P1", "P2", "P5"]));
    assert_eq!(edit.sub.points_at((0.0, 0.0)), names(&["P1"]));
    edit.sub.validate().unwrap();
    let error = edit.sub.add_origin_point().unwrap_err().to_string();
    assert_eq!(error, "Point 'P1' already sits on the origin");
}

#[test]
fn a_link_joins_two_points_once() {
    let sub = curb();
    let edit = sub.add_link("P2", "P5").unwrap();
    assert_eq!(edit.sub.links.last().unwrap(), &link("P2", "P5", None));
    assert!(edit.sub.add_link("P5", "P2").unwrap_err().to_string().contains("linked already"));
    assert!(sub.add_link("P2", "P2").is_err());
    assert!(sub.add_link("P2", "Nope").is_err());
    assert!(sub.add_link("Origin", "P3").is_ok());
}

#[test]
fn a_point_goes_into_the_middle_of_a_link_and_the_shape_follows() {
    let sub = curb();
    let (a, b) = (at(&sub, "P2"), at(&sub, "P3"));
    let edit = sub.insert_point(2).unwrap();
    assert_eq!(edit.added.as_deref(), Some("P6"));
    assert!(close(at(&edit.sub, "P6"), ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)));
    // After its start in the file; the old ends have not moved.
    assert_eq!(edit.sub.points.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["P1", "P2", "P6", "P3", "P4", "P5"]);
    assert!(close(at(&edit.sub, "P3"), b));
    assert_eq!(edit.sub.links[1], link("P2", "P6", Some("TOP")));
    assert_eq!(edit.sub.links[2], link("P6", "P3", Some("TOP")));
    assert_eq!(edit.sub.links.len(), 6);
    assert_eq!(edit.sub.shapes[0].points, names(&["P1", "P2", "P6", "P3", "P4", "P5"]));
    // The closing edge of the shape (P5 back to P1) too.
    let edit = sub.insert_point(5).unwrap();
    assert_eq!(edit.sub.shapes[0].points, names(&["P1", "P2", "P3", "P4", "P5", "P6"]));
    edit.sub.validate().unwrap();
    assert!(sub.insert_point(0).is_err());
    assert!(sub.insert_point(6).is_err());
}

#[test]
fn a_typed_parameter_name_matches_without_case_and_a_near_miss_is_suggested() {
    let mut sub = curb();
    assert_eq!(parameter_named(&sub.parameters, "width"), Some("Width"));
    assert_eq!(parameter_named(&sub.parameters, "WIDTH"), Some("Width"));
    assert_eq!(parameter_named(&sub.parameters, "Widht"), None);
    assert_eq!(parameter_like(&sub.parameters, "Widht"), Some("Width"));
    assert_eq!(parameter_like(&sub.parameters, "wid"), Some("Width"));
    assert_eq!(parameter_like(&sub.parameters, "slop"), Some("Slope"));
    assert_eq!(parameter_like(&sub.parameters, "Depth"), None);
    // Two names that differ only in case: the exact one wins.
    sub.parameters.push(Parameter::new("width".to_owned(), ParameterValue::Number(1.0)));
    assert_eq!(parameter_named(&sub.parameters, "width"), Some("width"));
    assert_eq!(parameter_named(&sub.parameters, "Width"), Some("Width"));
}

#[test]
fn the_save_review_lists_what_is_gone_since_the_file() {
    let saved = curb();
    let now = saved.delete_items(&names(&["P2", "P3", "P5"]), &[]).unwrap().sub;
    let lines = now.removed_since(&saved);
    assert_eq!(
        lines,
        ["Point 'P2' is removed", "Point 'P3' is removed", "Point 'P5' is removed", "5 links are removed or re-ended", "Shape 'Concrete' is removed"]
    );
    assert!(saved.removed_since(&saved).is_empty());
    // A point added since is not a removal.
    assert!(saved.add_point(None, RuleKind::DeltaXY, 2.0, 0.0, true).unwrap().sub.removed_since(&saved).is_empty());
}

/// The curb with an auxiliary point AP1 that a later point starts from and
/// one reads, an auxiliary link to it, and a TOP link from it.
fn with_aux() -> Subassembly {
    let mut sub = curb();
    sub.shapes.clear();
    sub.points.push(PointTemplate { auxiliary: true, ..point("AP1", Some("P2"), deltas(1.0, 0.5)) });
    sub.points.push(point("P6", Some("AP1"), deltas(0.5, 0.0)));
    sub.points.push(point("P7", None, RuleTemplate::DeltaXY { dx: number(3.0), dy: ParamValue::Name("AP1.Y - 0.1".to_owned()) }));
    sub.links.push(LinkTemplate { auxiliary: true, ..link("P2", "AP1", None) });
    sub.links.push(link("AP1", "P6", Some("TOP")));
    sub.links.push(link("P6", "P7", Some("TOP")));
    sub
}

#[test]
fn an_auxiliary_point_is_placed_and_read_but_never_output() {
    let mut sub = with_aux();
    sub.version = LOGIC_VERSION;
    sub.set_logic(Logic::new(vec![WhenEntry { point: "P7".to_owned(), condition: "AP1.Y > 0".to_owned() }]));
    // Placed in the composer's bones, and read by From and an expression.
    let ap = at(&sub, "AP1");
    assert!(close(ap, (1.3, 0.48)), "{ap:?}");
    assert!(close(at(&sub, "P6"), (1.8, 0.48)));
    assert!(close(at(&sub, "P7"), (3.0, 0.38)));
    // The corridor places it (P6 and P7 are there) but outputs nothing of it.
    let assembly = sub.resolve().unwrap();
    let placed = assembly.place(None).unwrap();
    let names: Vec<&str> = placed.points.iter().map(|p| p.0.as_str()).collect();
    assert!(!names.iter().any(|n| n.starts_with("AP1")), "{names:?}");
    assert_eq!(placed.points.len(), placed.below.len());
    let p7 = placed.points.iter().find(|p| p.0.starts_with("P7")).expect("P7 is placed: its condition read AP1");
    assert!((p7.2 - 0.38).abs() < 1e-9);
    // The auxiliary link and the TOP link from AP1 stay out; P6-P7 stays.
    let linked: Vec<(&str, &str)> = placed.links.iter().map(|&(i, j)| (placed.points[i].0.as_str(), placed.points[j].0.as_str())).collect();
    assert!(linked.iter().any(|(a, b)| a.starts_with("P6") && b.starts_with("P7")), "{linked:?}");
    assert_eq!(placed.links.len(), 6, "the five curb links and P6-P7: {linked:?}");
    // No code warning for auxiliary geometry.
    assert!(sub.code_warnings(&Default::default()).iter().all(|w| !w.message().contains("AP1")));
}

#[test]
fn files_without_the_flag_load_and_the_flag_round_trips() {
    let sub = with_aux();
    let json = serde_json::to_string_pretty(&sub).unwrap();
    assert_eq!(json.matches("\"auxiliary\": true").count(), 2, "only set flags are written: {json}");
    let back: Subassembly = serde_json::from_str(&json).unwrap();
    assert_eq!(back, sub);
    let old = serde_json::to_string(&curb()).unwrap();
    assert!(!old.contains("auxiliary"));
    let read: Subassembly = serde_json::from_str(&old).unwrap();
    assert!(read.points.iter().all(|p| !p.auxiliary) && read.links.iter().all(|l| !l.auxiliary));
}

#[test]
fn auxiliary_edits_name_ap_and_a_shape_refuses_an_auxiliary_point() {
    let sub = curb();
    let made = sub.add_point_as(Some("P2"), RuleKind::DeltaXY, 1.0, 0.0, true, true).unwrap();
    assert_eq!(made.added.as_deref(), Some("AP1"));
    let s = made.sub;
    assert!(s.points.last().unwrap().auxiliary && s.links.last().unwrap().auxiliary);
    // A point in an auxiliary link is auxiliary too.
    let n = s.links.len();
    let ins = s.insert_point(n).unwrap();
    assert_eq!(ins.added.as_deref(), Some("AP2"));
    assert!(ins.sub.points.iter().find(|p| p.name == "AP2").unwrap().auxiliary);
    assert!(ins.sub.links[n - 1].auxiliary && ins.sub.links[n].auxiliary);
    // An auxiliary link between two points.
    let l = s.add_link_as("P3", "AP1", true).unwrap();
    assert!(l.sub.links.last().unwrap().auxiliary);
    // P1 is in the curb's shape: it cannot be auxiliary.
    let e = sub.set_auxiliary(&names(&["P1"]), &[], true).unwrap_err().to_string();
    assert!(e.contains("auxiliary point 'P1'"), "{e}");
    // P4 has no shape once the shape is gone; its links are named.
    let mut bare = sub.clone();
    bare.shapes.clear();
    let edit = bare.set_auxiliary(&names(&["P4"]), &[], true).unwrap();
    assert!(edit.sub.points[3].auxiliary);
    assert!(edit.notes[0].contains("3, 4"), "{:?}", edit.notes);
    let off = edit.sub.set_auxiliary(&names(&["P4"]), &[1], false).unwrap();
    assert!(!off.sub.points[3].auxiliary && !off.sub.links[0].auxiliary);
}

#[test]
fn a_pasted_auxiliary_point_stays_auxiliary_and_is_named_ap() {
    let sub = with_aux();
    let clip = sub.copy_selection(&names(&["AP1"]), &[], &[]).unwrap();
    let pasted = sub.paste(&clip, None).unwrap();
    let new = pasted.sub.points.last().unwrap();
    assert!(new.auxiliary && new.name == "AP2", "{}", new.name);
}
