// SPDX-License-Identifier: GPL-3.0-or-later
//! Sample line and section view grips (`section_grips.rs`) on the corridor
//! hunt's project and fake host: only a selected group has them; a square
//! at a line's end sets the group's swath width, a triangle on a hand-added
//! line moves its station, the corner square moves the views; each drag is
//! one version-history save and one undo step, and `RD_RESTORE LAST` takes
//! it back and redraws.

use super::*;
use ocs_plugin_api::host::{CustomGripEvent, CustomGripPhase as Ph, PluginGrip, PluginGripShape};

/// "Main Road" (100 m, running north along x = 0) with the group "Main
/// Road - SL 1": a line every 25 m, 10 m left (west) and 15 m right, and
/// one added by hand at 12.5. Drawn; nothing selected.
fn section_project(tag: &str) -> (Project, TestHost, PiGrips) {
    let p = hunt_project(tag, 99.0);
    let mut host = TestHost::new();
    with_config(&p, || super::super::sample_lines(&mut host, "INC=25 LEFT=10 RIGHT=15 ADD=12.5 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    host.infos.clear();
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    (p, host, grips)
}

/// The drawn entities tagged `kind`.
fn tagged(host: &TestHost, kind: &str) -> Vec<Handle> {
    host.doc.entities().map(|e| e.common().handle).filter(|h| host.records.get(&u64::from(*h)).and_then(Tag::from_record).is_some_and(|t| t.kind == kind)).collect()
}

/// Select one piece of the group's sample lines (`SAMP`) or views
/// (`SVIEW`), as a click does, and let the grips follow.
fn select(p: &Project, host: &mut TestHost, grips: &PiGrips, kind: &str) {
    host.selected = vec![*tagged(host, kind).first().unwrap_or_else(|| panic!("nothing drawn is tagged {kind}"))];
    with_config(p, || grips.refresh(host));
}

/// The grips off the alignment's own (its two end squares sit on x = 0 at
/// y = 0 and 100): the sample line squares, and the triangles.
fn squares(host: &TestHost) -> Vec<PluginGrip> {
    let mut out: Vec<PluginGrip> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Square && g.point[0].abs() > 0.5).cloned().collect();
    // By station (to the micrometre: a north-running line's ends carry
    // rounding noise in y), then west before east.
    out.sort_by(|a, b| ((a.point[1] * 1e6).round() + 0.0).total_cmp(&((b.point[1] * 1e6).round() + 0.0)).then(a.point[0].total_cmp(&b.point[0])));
    out
}

fn triangles(host: &TestHost) -> Vec<PluginGrip> {
    host.grips.iter().filter(|g| g.shape == PluginGripShape::Triangle).cloned().collect()
}

fn square_at(host: &TestHost, station: f64, right: bool) -> PluginGrip {
    squares(host).into_iter().find(|g| (g.point[1] - station).abs() < 1e-6 && (g.point[0] > 0.0) == right).unwrap_or_else(|| panic!("no end square at {station}: {:?}", host.grips))
}

fn event(g: &PluginGrip, phase: Ph, to: [f64; 3]) -> CustomGripEvent {
    CustomGripEvent { grip_id: g.grip_id, phase, point: to, anchor: g.anchor }
}

fn drag(grips: &PiGrips, p: &Project, host: &mut TestHost, g: &PluginGrip, to: [f64; 3]) {
    with_config(p, || {
        grips.on_event(host, event(g, Ph::Begin, g.point));
        grips.on_event(host, event(g, Ph::Move, to));
        grips.on_event(host, event(g, Ph::Settle, to));
    });
}

fn group(p: &Project) -> civil_engine::section::SampleLines {
    reloaded(p).sample_groups("Main Road").remove(0)
}

fn saves(p: &Project) -> usize {
    civil_engine::history::saves(&p.core()).len()
}

/// The x of the drawn sample lines' ends at `station`: (west, east).
fn drawn_ends(host: &TestHost, station: f64) -> Option<(f64, f64)> {
    host.on_layer(crate::sview::LAYER_SECT_SAMP).into_iter().find_map(|e| match e {
        EntityType::LwPolyline(pl) if pl.vertices.len() == 3 && (pl.vertices[1].location.y - station).abs() < 1e-6 => Some((pl.vertices[0].location.x, pl.vertices[2].location.x)),
        _ => None,
    })
}

#[test]
fn only_a_selected_group_has_grips_a_square_per_end_and_a_triangle_per_hand_added_line() {
    let (p, mut host, grips) = section_project("sectgrip-declare");
    assert!(squares(&host).is_empty() && triangles(&host).is_empty(), "nothing selected: {:?}", host.grips);
    select(&p, &mut host, &grips, "SAMP");
    // Lines at 0, 12.5 (by hand), 25, 50, 75 and 100.
    let sq = squares(&host);
    assert_eq!(sq.len(), 12, "{sq:?}");
    for (pair, station) in sq.chunks(2).zip([0.0, 12.5, 25.0, 50.0, 75.0, 100.0]) {
        assert!((pair[0].point[1] - station).abs() < 1e-6 && (pair[0].point[0] + 10.0).abs() < 1e-6, "left end 10 m west at {station}: {pair:?}");
        assert!((pair[1].point[1] - station).abs() < 1e-6 && (pair[1].point[0] - 15.0).abs() < 1e-6, "right end 15 m east at {station}: {pair:?}");
        // Held to the line: each end slides out from the alignment.
        assert_eq!(pair[0].axis.map(|a| a[0].round()), Some(-1.0));
        assert_eq!(pair[1].axis.map(|a| a[0].round()), Some(1.0));
    }
    // One triangle, on the alignment, at the line added by hand.
    let tri = triangles(&host);
    assert_eq!(tri.len(), 1, "{tri:?}");
    assert!(tri[0].point[0].abs() < 1e-6 && (tri[0].point[1] - 12.5).abs() < 1e-6 && tri[0].axis.is_none());
    // Deselected: they go.
    host.selected.clear();
    with_config(&p, || grips.refresh(&mut host));
    assert!(squares(&host).is_empty() && triangles(&host).is_empty());
}

#[test]
fn an_end_drag_sets_the_groups_width_in_one_save_and_one_undo_step_and_restore_takes_it_back() {
    let (p, mut host, grips) = section_project("sectgrip-width");
    select(&p, &mut host, &grips, "SAMP");
    let before = saves(&p);
    let g = square_at(&host, 50.0, true);
    // The preview is the whole group at the new width, with the value.
    let preview = with_config(&p, || {
        grips.on_event(&mut host, event(&g, Ph::Begin, g.point));
        grips.on_event(&mut host, event(&g, Ph::Move, [22.304, 47.0, 0.0])).preview
    });
    let ends: Vec<f64> = preview.iter().filter_map(|w| match w { PreviewWire::Polyline { points, .. } if points.len() == 2 && (points[0][0] + 10.0).abs() < 1e-6 => Some(points[1][0]), _ => None }).collect();
    assert_eq!(ends.len(), 6, "every line of the group: {preview:?}");
    assert!(ends.iter().all(|x| (x - 22.3).abs() < 1e-6), "{ends:?}");
    assert!(preview.len() > 6, "and the readout");
    with_config(&p, || grips.on_event(&mut host, event(&g, Ph::Settle, [22.304, 47.0, 0.0])));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!((group(&p).left, group(&p).right), (10.0, 22.3));
    assert_eq!(saves(&p), before + 1, "one version-history save");
    assert_eq!(host.undo.len(), 1, "one undo step: {:?}", host.undo);
    assert!(host.infos.iter().any(|l| l.contains("22.3 m right") && l.contains("Take Back Last Save takes it back") && !l.contains("RD_")), "{:?}", host.infos);
    assert_eq!(drawn_ends(&host, 50.0), Some((-10.0, 22.3)), "redrawn");
    // Still selected, so the grips are there for the next drag, moved.
    assert!((square_at(&host, 75.0, true).point[0] - 22.3).abs() < 1e-6);
    // The left end, from another line.
    let g = square_at(&host, 0.0, false);
    drag(&grips, &p, &mut host, &g, [-7.5, 3.0, 0.0]);
    assert_eq!((group(&p).left, group(&p).right), (7.5, 22.3));
    // RD_RESTORE LAST: the project and the drawing go back together.
    host.undo.clear();
    with_config(&p, || super::super::restore(&mut host, "LAST"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(group(&p).left, 10.0);
    assert_eq!(drawn_ends(&host, 50.0), Some((-10.0, 22.3)));
    assert_eq!(host.undo.len(), 1, "the restore's redraw is one undo step");
}

#[test]
fn a_triangle_drag_moves_a_hand_added_line_along_the_alignment() {
    let (p, mut host, grips) = section_project("sectgrip-station");
    select(&p, &mut host, &grips, "SAMP");
    let before = saves(&p);
    let g = triangles(&host).remove(0);
    // Dropped 3 m off the alignment beside station 37.2: it projects on.
    drag(&grips, &p, &mut host, &g, [3.0, 37.2, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(group(&p).extra, [37.2]);
    assert_eq!(saves(&p), before + 1);
    assert_eq!(host.undo.len(), 1);
    assert!(drawn_ends(&host, 37.2).is_some() && drawn_ends(&host, 12.5).is_none());
    let tri = triangles(&host);
    assert!(tri.len() == 1 && (tri[0].point[1] - 37.2).abs() < 1e-6, "the triangle moved with its line: {tri:?}");
    // Onto another line: refused, in red, said once, nothing saved.
    let g = tri[0].clone();
    let (first, second) = with_config(&p, || {
        grips.on_event(&mut host, event(&g, Ph::Begin, g.point));
        host.infos.clear();
        let first = grips.on_event(&mut host, event(&g, Ph::Move, [0.0, 50.0, 0.0])).preview;
        let second = grips.on_event(&mut host, event(&g, Ph::Move, [0.0, 50.0, 0.0])).preview;
        grips.on_event(&mut host, event(&g, Ph::Settle, [0.0, 50.0, 0.0]));
        (first, second)
    });
    let red = |w: &PreviewWire| matches!(w, PreviewWire::Polyline { color: Some(c), .. } if *c == crate::station_pick::REFUSED);
    assert!(!first.is_empty() && first.iter().all(red) && second.iter().all(red));
    assert_eq!(host.infos.iter().filter(|l| l.contains("Can't drop here: the group already has a line at")).count(), 1, "{:?}", host.infos);
    assert!(host.errors.iter().any(|e| e.contains("was not changed")), "{:?}", host.errors);
    assert_eq!((group(&p).extra, saves(&p)), (vec![37.2], before + 1));
}

#[test]
fn an_end_dragged_across_the_alignment_is_refused_and_nothing_is_written() {
    let (p, mut host, grips) = section_project("sectgrip-refuse");
    select(&p, &mut host, &grips, "SAMP");
    let before = saves(&p);
    let g = square_at(&host, 25.0, false);
    drag(&grips, &p, &mut host, &g, [4.0, 25.0, 0.0]);
    assert!(host.infos.iter().any(|l| l.contains("Can't drop here: the left end stays on the left")), "{:?}", host.infos);
    assert_eq!((group(&p).left, saves(&p), host.undo.len()), (10.0, before, 0));
    // A drag that ends where it began writes nothing either.
    host.errors.clear();
    drag(&grips, &p, &mut host, &g, g.point);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!((saves(&p), host.undo.len()), (before, 0));
}

#[test]
fn a_group_changed_behind_the_grips_is_refused_and_refreshed() {
    let (p, mut host, grips) = section_project("sectgrip-stale");
    select(&p, &mut host, &grips, "SAMP");
    let g = square_at(&host, 50.0, true);
    let mut changed = group(&p);
    changed.right = 30.0;
    p.save_sample_group(&changed).unwrap();
    drag(&grips, &p, &mut host, &g, [20.0, 50.0, 0.0]);
    assert!(host.errors.iter().any(|e| e.contains("that grip was out of date (sample line group 'Main Road - SL 1' changed")), "{:?}", host.errors);
    assert_eq!(group(&p).right, 30.0, "nothing guessed");
    // Refreshed at once: the squares are where the group has them now.
    assert!((square_at(&host, 50.0, true).point[0] - 30.0).abs() < 1e-6);
}

#[test]
fn the_views_corner_square_moves_the_section_views() {
    let (p, mut host, grips) = section_project("sectgrip-views");
    with_config(&p, || super::super::section_views(&mut host, "AT=200,-300 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    let origin = |p: &Project| reloaded(p).section_views()[0].origin;
    assert_eq!(origin(&p), [200.0, -300.0]);
    with_config(&p, || grips.refresh(&mut host));
    assert!(!host.grips.iter().any(|g| g.point == [200.0, -300.0, 0.0]), "not selected: no corner grip");
    select(&p, &mut host, &grips, "SVIEW");
    let corner = host.grips.iter().find(|g| g.point == [200.0, -300.0, 0.0]).cloned().expect("the corner square");
    assert_eq!(corner.shape, PluginGripShape::Square);
    assert!(squares(&host).len() == 1 && triangles(&host).is_empty(), "the views alone: no sample line grips");
    let before = saves(&p);
    // The preview is the first view's bottom edge (25 m: left + right), as
    // when the views are placed.
    let preview = with_config(&p, || {
        grips.on_event(&mut host, event(&corner, Ph::Begin, corner.point));
        grips.on_event(&mut host, event(&corner, Ph::Move, [260.0, -280.0, 0.0])).preview
    });
    assert!(preview.iter().any(|w| matches!(w, PreviewWire::Polyline { points, .. } if points.len() == 3 && points[0] == [260.0, -280.0, 0.0] && points[1] == [285.0, -280.0, 0.0])), "{preview:?}");
    with_config(&p, || grips.on_event(&mut host, event(&corner, Ph::Settle, [260.0, -280.0, 0.0])));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(origin(&p), [260.0, -280.0]);
    assert_eq!(saves(&p), before + 1);
    // One step: RD_MOVE's undo group (the host counts the group, and the
    // push inside it, as one).
    assert!(!host.undo.is_empty() && host.undo.iter().all(|u| u == "Move Object"), "{:?}", host.undo);
    assert!(host.infos.iter().any(|l| l.contains("moved the section views") && l.contains("Take Back Last Save takes it back") && !l.contains("RD_")), "{:?}", host.infos);
    // Still selected: the square is at the new corner.
    assert!(host.grips.iter().any(|g| g.point == [260.0, -280.0, 0.0]), "{:?}", host.grips);
    with_config(&p, || super::super::restore(&mut host, "LAST"));
    assert_eq!(origin(&p), [200.0, -300.0]);
}

#[test]
fn a_long_group_keeps_its_first_last_and_hand_added_lines_within_the_cap() {
    let p = hunt_project("sectgrip-cap", 99.0);
    let mut host = TestHost::new();
    with_config(&p, || super::super::sample_lines(&mut host, "INC=0.1 GEOM=NO ADD=33.33 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let grips = PiGrips::new();
    select(&p, &mut host, &grips, "SAMP");
    let sq = squares(&host);
    assert!(sq.len() <= super::super::section_grips::MAX_SECTION_GRIPS && sq.len() > 100, "{}", sq.len());
    for station in [0.0, 33.33, 100.0] {
        assert!(sq.iter().any(|g| (g.point[1] - station).abs() < 1e-6), "no squares at {station}");
    }
    assert_eq!(triangles(&host).len(), 1);
}

// ── Review of round 3 (docs/review-ux3.md) ──────────────────────────────

/// A drag settles on the centimetre as it is written: 1.13, not
/// 1.1300000000000001 (which the message, the dialog's fields and every
/// later typed line would then show).
#[test]
fn a_drag_stores_clean_centimetres() {
    let (p, mut host, grips) = section_project("sectgrip-cm");
    select(&p, &mut host, &grips, "SAMP");
    let g = square_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [1.13, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(group(&p).right.to_string(), "1.13");
    assert!(host.infos.iter().any(|l| l.contains(", 1.13 m right")), "{:?}", host.infos);
    let g = square_at(&host, 50.0, false);
    drag(&grips, &p, &mut host, &g, [-0.7, 50.0, 0.0]);
    assert_eq!(group(&p).left.to_string(), "0.7");
    let g = triangles(&host).remove(0);
    drag(&grips, &p, &mut host, &g, [0.0, 5.1, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(group(&p).extra.iter().map(f64::to_string).collect::<Vec<_>>(), ["5.1"]);
}

/// A group whose name the typed line cannot carry back to it (here two
/// spaces, which `NAME=` would read as a new group's name): the drag
/// changes that group and makes no other.
#[test]
fn a_drag_on_an_oddly_named_group_changes_that_group_and_makes_no_other() {
    let p = hunt_project("sectgrip-oddname", 99.0);
    let mut host = TestHost::new();
    with_config(&p, || super::super::sample_lines(&mut host, "NAME=Wide__lines INC=25 LEFT=10 RIGHT=15 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let names = |p: &Project| reloaded(p).sample_groups("Main Road").into_iter().map(|g| (g.name, g.right)).collect::<Vec<_>>();
    assert_eq!(names(&p), [("Wide  lines".to_owned(), 15.0)]);
    let grips = PiGrips::new();
    select(&p, &mut host, &grips, "SAMP");
    let g = square_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [20.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(names(&p), [("Wide  lines".to_owned(), 20.0)]);
}

/// Two groups whose names differ only by `_` and a space: `NAME=` cannot
/// tell them apart, so the drag on the one it would not reach is refused
/// (and says why) instead of changing the other.
#[test]
fn a_drag_the_typed_line_would_send_to_another_group_is_refused() {
    let p = hunt_project("sectgrip-twins", 99.0);
    let mut host = TestHost::new();
    with_config(&p, || super::super::sample_lines(&mut host, "NAME=SL_1 INC=50 LEFT=10 RIGHT=15 Main Road"));
    let mut twin = reloaded(&p).sample_groups("Main Road").remove(0);
    assert_eq!(twin.name, "SL 1");
    twin.name = "SL_1".into();
    twin.right = 12.0;
    p.save_sample_group(&twin).unwrap();
    let rights = |p: &Project| {
        let mut v: Vec<(String, f64)> = reloaded(p).sample_groups("Main Road").into_iter().map(|g| (g.name, g.right)).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    assert_eq!(rights(&p), [("SL 1".to_owned(), 15.0), ("SL_1".to_owned(), 12.0)]);
    // Only "SL 1" is drawn: its grips are the ones selected.
    let grips = PiGrips::new();
    select(&p, &mut host, &grips, "SAMP");
    let g = square_at(&host, 50.0, true);
    assert!((g.point[0] - 15.0).abs() < 1e-6);
    drag(&grips, &p, &mut host, &g, [20.0, 50.0, 0.0]);
    let after = rights(&p);
    assert_eq!(after[1], ("SL_1".to_owned(), 12.0), "the other group was changed: {:?}", host.infos);
    assert!(after[0].1 == 20.0 || host.errors.iter().any(|e| e.contains("SL_1")), "changed, or refused with the reason: {after:?} {:?}", host.errors);
}

/// Sample lines, their views and the alignment selected together, two
/// groups on one alignment: every grip id in the batch is different (the
/// host refuses the whole batch for one duplicate).
#[test]
fn the_grip_ids_of_a_mixed_selection_are_all_different() {
    let (p, mut host, grips) = section_project("sectgrip-ids");
    with_config(&p, || {
        super::super::sample_lines(&mut host, "NAME=Second INC=25 LEFT=10 RIGHT=15 ADD=12.5 Main Road");
        super::super::section_views(&mut host, "AT=200,-300 GROUP=Second Main Road");
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.selected = host.doc.entities().map(|e| e.common().handle).collect();
    with_config(&p, || grips.refresh(&mut host));
    assert_eq!(triangles(&host).len(), 2, "both groups' hand-added lines");
    let mut ids: Vec<u64> = host.grips.iter().map(|g| g.grip_id).collect();
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), n, "duplicate grip ids in one batch");
}

/// A deleted group's grips do nothing but say so, and a renamed
/// alignment's old grips are refused the same way.
#[test]
fn grips_left_over_from_a_deleted_group_are_refused() {
    let (p, mut host, grips) = section_project("sectgrip-deleted");
    select(&p, &mut host, &grips, "SAMP");
    let g = square_at(&host, 50.0, true);
    let core = p.core();
    std::fs::remove_file(core.sample_group_path("Main Road", "Main Road - SL 1")).unwrap();
    let before = saves(&p);
    drag(&grips, &p, &mut host, &g, [20.0, 50.0, 0.0]);
    assert!(host.errors.iter().any(|e| e.contains("out of date")), "{:?}", host.errors);
    assert!(reloaded(&p).sample_groups("Main Road").is_empty(), "no group came back");
    assert_eq!(saves(&p), before);
}

/// Many drags: the version history keeps the last saves of that group,
/// not every one for ever.
#[test]
fn many_drags_do_not_grow_the_history_without_bound() {
    let (p, mut host, grips) = section_project("sectgrip-history");
    select(&p, &mut host, &grips, "SAMP");
    for k in 0..(civil_engine::history::KEEP + 8) {
        let g = square_at(&host, 50.0, true);
        drag(&grips, &p, &mut host, &g, [16.0 + k as f64, 50.0, 0.0]);
        assert!(host.errors.is_empty(), "{:?}", host.errors);
    }
    assert!(saves(&p) <= civil_engine::history::KEEP + 1, "{} saves kept", saves(&p));
    // The last one is still there to take back.
    with_config(&p, || super::super::restore(&mut host, "LAST"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(group(&p).right, 16.0 + (civil_engine::history::KEEP + 6) as f64);
}

/// A drawing as a request sender reads and changes it: a copy of what
/// `host` has drawn, each entity with its tag record.
struct DrawingFake {
    entities: std::sync::Mutex<Vec<EntityType>>,
    infos: std::sync::Mutex<Vec<String>>,
    groups: std::sync::Mutex<usize>,
    selected: std::sync::Mutex<Vec<Handle>>,
}

impl DrawingFake {
    fn of(host: &TestHost) -> std::sync::Arc<Self> {
        let entities = host
            .doc
            .entities()
            .cloned()
            .map(|mut e| {
                if let Some(r) = host.records.get(&u64::from(e.common().handle)) {
                    e.common_mut().extended_data.upsert_record(r.clone());
                }
                e
            })
            .collect();
        std::sync::Arc::new(Self { entities: std::sync::Mutex::new(entities), infos: Default::default(), groups: Default::default(), selected: Default::default() })
    }

    /// The tagged entities, as a selection of everything gives them.
    fn tagged(&self) -> Vec<(Handle, Tag)> {
        self.entities.lock().unwrap().iter().filter_map(|e| Some((e.common().handle, e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record)?))).collect()
    }
}

impl ocs_plugin_api::host::PluginRequestSender for DrawingFake {
    fn request(&self, req: ocs_plugin_api::ipc::protocol::PluginRequest) -> Result<ocs_plugin_api::ipc::protocol::PluginResponse, ocs_plugin_api::host::PluginRequestError> {
        use ocs_plugin_api::ipc::protocol::{PluginRequest as Rq, PluginResponse as Rs};
        Ok(match req {
            Rq::QueryEntities { query } => {
                let query: serde_json::Value = serde_json::from_str(&query).unwrap_or_default();
                let all = self.entities.lock().unwrap();
                let entities: Vec<EntityType> = all
                    .iter()
                    .filter(|e| query["layer"].as_str().is_none_or(|l| e.common().layer.eq_ignore_ascii_case(l)))
                    .filter(|e| query["type"].as_str().is_none_or(|t| t == "Text" && matches!(e, EntityType::Text(_))))
                    .filter(|e| query["xdata_app"].as_str().is_none_or(|app| e.common().extended_data.get_record(app).is_some()))
                    .cloned()
                    .collect();
                Rs::EntityPage(Ok(ocs_plugin_api::host::EntityPage { count: entities.len() as u64, entities, next_offset: None }))
            }
            Rq::GetEntitiesBatch { handles } => {
                let all = self.entities.lock().unwrap();
                Rs::GetEntitiesBatchResult(Ok(handles.iter().map(|h| all.iter().find(|e| e.common().handle == *h).cloned()).collect()))
            }
            Rq::AddEntities(new) => {
                let mut all = self.entities.lock().unwrap();
                let mut next = all.iter().map(|e| u64::from(e.common().handle)).max().unwrap_or(0).max(90_000);
                let mut handles = Vec::new();
                for mut e in new {
                    next += 1;
                    e.common_mut().handle = Handle::new(next);
                    handles.push(Handle::new(next));
                    all.push(e);
                }
                Rs::Handles(handles)
            }
            Rq::RemoveEntity { handle } => {
                self.entities.lock().unwrap().retain(|e| e.common().handle != handle);
                Rs::Ok
            }
            Rq::BeginUndoGroup { .. } => {
                *self.groups.lock().unwrap() += 1;
                Rs::Ok
            }
            Rq::SetSelection { handles } => {
                *self.selected.lock().unwrap() = handles;
                Rs::SelectionResult(Ok(()))
            }
            Rq::PushInfo(line) => {
                self.infos.lock().unwrap().push(line);
                Rs::Ok
            }
            _ => Rs::Ok,
        })
    }
}

/// User-choices B5, on the real drawing code: a group as its command drew
/// it (sample lines and section views) is in step with the project, so
/// nothing is redrawn for nothing. With the project at another width (a
/// grip drag whose drawing Ctrl+Z took back) both are out of step, one
/// redraw through the sender puts them in step again and selects the
/// lines; views the project has moved are found and redrawn alone.
#[test]
fn a_group_out_of_step_with_the_project_is_found_and_redrawn_through_the_sender() {
    use super::super::section_grips::{chosen, follow_project, grips_for, out_of_step};
    let (p, mut host, _grips) = section_project("sectgrip-follow");
    with_config(&p, || super::super::section_views(&mut host, "AT=200,-300 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let fake = DrawingFake::of(&host);
    let sender: std::sync::Arc<dyn ocs_plugin_api::host::PluginRequestSender> = fake.clone();
    // The grips of the selected group, as a selection of its lines and
    // its views declares them.
    let declared = |p: &Project| {
        let (lines, views) = chosen(fake.tagged().into_iter());
        grips_for(p, lines, views, 4096).1
    };
    let stale = |p: &Project| out_of_step(sender.as_ref(), p, &declared(p)).unwrap();
    assert!(!declared(&p).is_empty());
    assert_eq!(stale(&p), [], "as drawn: in step, lines and views");
    // The project has the dragged width; the drawing went back.
    let mut g = group(&p);
    g.right = 18.0;
    p.save_sample_group(&g).unwrap();
    let q = reloaded(&p);
    let found = stale(&q);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].plan && found[0].views && found[0].group == "Main Road - SL 1", "{found:?}");
    follow_project(&sender, &q, &found).unwrap();
    assert_eq!(*fake.groups.lock().unwrap(), 1, "one undo group");
    assert_eq!(stale(&q), [], "in step again: the lines and the views are the project's");
    assert!(!fake.selected.lock().unwrap().is_empty(), "the redrawn lines are selected again");
    let infos = fake.infos.lock().unwrap().clone();
    assert!(infos.len() == 1 && infos[0].contains("'Main Road - SL 1' was redrawn from the project") && infos[0].contains("Take Back Last Save takes the project back too") && !infos[0].contains("RD_"), "{infos:?}");
    // The views alone: the project has them somewhere else.
    let mut views = q.section_views();
    views[0].origin = [260.0, -280.0];
    q.save_section_views(&views).unwrap();
    let q = reloaded(&p);
    let found = stale(&q);
    assert!(found.len() == 1 && !found[0].plan && found[0].views, "{found:?}");
    follow_project(&sender, &q, &found).unwrap();
    assert_eq!(stale(&q), []);
    // A sample line erased by hand is the user's: not out of step.
    let first = fake.tagged().into_iter().find(|(h, t)| t.kind == "SAMP" && matches!(fake.entities.lock().unwrap().iter().find(|e| e.common().handle == *h), Some(EntityType::LwPolyline(_)))).unwrap().0;
    fake.entities.lock().unwrap().retain(|e| e.common().handle != first);
    assert_eq!(stale(&q), []);
}
