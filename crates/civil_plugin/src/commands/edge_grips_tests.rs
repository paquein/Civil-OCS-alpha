// SPDX-License-Identifier: GPL-3.0-or-later
//! Edge grips (`edge_grips.rs`) on the corridor hunt's project and fake
//! host: a triangle at the corridor's edge at each station and side; a drag
//! stores an edge line, splits the regions at its ends, sets the slot's
//! line (or a width override) and rebuilds; `RD_CORREDGE` removes it again.

use super::*;
use civil_engine::corridor::Side as RoadSide;
use civil_engine::corridor_edge as edge;
use civil_engine::corridor_slots::SlotLine;
use ocs_plugin_api::host::{CustomGripEvent, CustomGripPhase as Ph, PluginGrip, PluginGripShape};

/// A composer copy of a half-road, mirrored: a lane `Width` wide (3.5 m, a
/// parameter) at -2 %, and a 1.5 m shoulder when `shoulder`. With `slot`
/// the lane's edge follows the offset slot "Edge".
fn save_road(p: &Project, name: &str, slot: bool, shoulder: bool) {
    use civil_engine::subassembly::*;
    let pt = |name: &str, code: &str, from: Option<&str>, width: ParamValue, slope: f64, target: Option<&str>| PointTemplate {
        rme: Vec::new(),
        name: name.into(),
        codes: vec![code.into()],
        line_by_name: false,
        from: from.map(str::to_owned),
        rule: RuleTemplate::WidthSlope { width, slope: ParamValue::Number(slope) },
        reverse: false,
        superelevation: false,
        shoulder: false,
        target: target.map(str::to_owned),
        elevation_target: None,
        mark: Mark::Always,
        auxiliary: false,
    };
    let link = |from: &str, to: &str| LinkTemplate { rme: Vec::new(), from: from.into(), to: to.into(), codes: vec!["Top".into()], mark: Mark::Always, auxiliary: false };
    let mut points = vec![pt("E", "ETW", None, ParamValue::Name("Width".into()), -2.0, slot.then_some("Edge"))];
    let mut links = vec![link("Origin", "E")];
    if shoulder {
        points.push(pt("S", "EPS", Some("E"), ParamValue::Number(1.5), -4.0, None));
        links.push(link("E", "S"));
    }
    let sub = Subassembly {
        version: VERSION,
        name: format!("{name} Lane"),
        side: RoadSide::Left,
        parameters: vec![Parameter::new("Width", 3.5)],
        targets: if slot { vec![TargetDef { name: "Edge".into(), kind: TargetKind::Offset }] } else { Vec::new() },
        geometry: Vec::new(),
        points,
        links,
        shapes: Vec::new(),
        logic: None,
    };
    let file = AssemblyFile { version: ASSEMBLY_VERSION, name: name.into(), pieces: vec![Piece { subassembly: sub.name.clone(), side: None, attach: None, values: Vec::new(), mirror: true }] };
    let dir = p.dir.join("composer");
    sub.save(&dir.join("subassemblies").join(format!("{name} Lane.json"))).unwrap();
    file.save(&dir.join("assemblies").join(format!("{name}.json"))).unwrap();
}

/// "Main Road" (100 m, running north) with one region, every 10 m, drawn.
fn edge_project(tag: &str, slot: bool, shoulder: bool) -> (Project, TestHost, PiGrips) {
    let p = hunt_project(tag, 99.0);
    save_road(&p, "Road", slot, shoulder);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=10 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    host.infos.clear();
    // Only a selected corridor has edge grips.
    select(&mut host, &["Main Road"]);
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    (p, host, grips)
}

/// Select the corridors `names` as a pick does: each one's region tints.
fn select(host: &mut TestHost, names: &[&str]) {
    let mut all = Vec::new();
    for name in names {
        host.selected.clear();
        super::super::edge_grips::reselect(host, name);
        assert!(!host.selected.is_empty(), "corridor {name} has nothing to select");
        all.append(&mut host.selected);
    }
    host.selected = all;
}

/// The declared edge grips (the triangles off the alignment), as (station,
/// offset right positive, grip), by station then offset.
fn edge_grips(host: &TestHost) -> Vec<(f64, f64, PluginGrip)> {
    // The alignment runs north along x = 0: y is the station, x the offset.
    let mut out: Vec<(f64, f64, PluginGrip)> = host.grips.iter().filter(|g| g.shape == PluginGripShape::Triangle && g.point[0].abs() > 0.5).map(|g| ((g.point[1] * 1e6).round() / 1e6 + 0.0, g.point[0], g.clone())).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    out
}

fn grip_at(host: &TestHost, station: f64, right: bool) -> (f64, PluginGrip) {
    edge_grips(host).into_iter().find(|(s, o, _)| (s - station).abs() < 1e-6 && (*o > 0.0) == right).map(|(_, o, g)| (o, g)).unwrap_or_else(|| panic!("no edge grip at {station}: {:?}", host.grips))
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

fn spans(p: &Project) -> Vec<(f64, f64)> {
    corridor_of(&reloaded(p), "Main Road").regions.iter().map(|r| (r.start, r.end)).collect()
}

/// The rebuilt corridor's offsets of point `name` and of its outermost
/// point, right side, at `station`.
fn built_right(p: &Project, station: f64, name: &str) -> (f64, f64) {
    let p = reloaded(p);
    let sections = super::super::corridor_sections(&p, &corridor_of(&p, "Main Road")).unwrap();
    let s = sections.iter().find(|s| (s.station - station).abs() < 1e-6).unwrap();
    let outer = s.placed.points.iter().map(|q| q.1).fold(0.0, f64::max);
    let named = s.placed.points.iter().filter(|q| q.0.starts_with(name) && q.1 > 0.0).map(|q| q.1).fold(0.0, f64::max);
    (named, outer)
}

fn saves(p: &Project) -> usize {
    civil_engine::history::saves(&p.core()).len()
}

/// A triangle at the outer end of the outermost links at every corridor
/// station, on each side, held to its section line; the region squares and
/// the alignment's grips are as they were.
#[test]
fn a_drawn_corridor_with_a_targeted_piece_gets_an_edge_grip_per_station_and_side() {
    let (p, mut host, grips) = edge_project("edgegrip-declare", true, true);
    let declared = edge_grips(&host);
    assert_eq!(declared.len(), 22, "11 stations, two sides: {:?}", host.grips);
    for (k, pair) in declared.chunks(2).enumerate() {
        let station = k as f64 * 10.0;
        assert!((pair[0].0 - station).abs() < 1e-6 && (pair[1].0 - station).abs() < 1e-6);
        // The shoulder's outer end: 3.5 + 1.5 m each side, not the lane's.
        assert!((pair[0].1 + 5.0).abs() < 1e-6 && (pair[1].1 - 5.0).abs() < 1e-6, "{pair:?}");
        for (_, _, g) in pair {
            let axis = g.axis.expect("held to the section line");
            assert!((axis[0].abs() - 1.0).abs() < 1e-9 && axis[1].abs() < 1e-9, "{axis:?}");
            assert!(g.anchor.is_some());
        }
    }
    let ids: std::collections::HashSet<u64> = host.grips.iter().map(|g| g.grip_id).collect();
    assert_eq!(ids.len(), host.grips.len(), "every grip has its own id");
    assert!(host.grips.iter().any(|g| g.shape == PluginGripShape::Square && g.point[0].abs() > 1.0), "the region squares are still there");
    // The switch hides only the triangles; undrawn, the corridor has none.
    with_config(&p, || {
        super::super::corr_grips(&mut host, "EDGE OFF");
        grips.refresh(&mut host);
        assert!(edge_grips(&host).is_empty());
        assert!(host.grips.iter().any(|g| g.shape == PluginGripShape::Square));
        super::super::corr_grips(&mut host, "EDGE ON");
        grips.refresh(&mut host);
        assert_eq!(edge_grips(&host).len(), 22);
        super::super::corr_grips(&mut host, "EDGE MAYBE");
        assert!(host.errors.last().is_some_and(|e| e.contains("ON or OFF")), "{:?}", host.errors);
        host.errors.clear();
        super::super::corr_undraw(&mut host, "Main Road");
        grips.refresh(&mut host);
        assert!(edge_grips(&host).is_empty(), "{:?}", host.grips);
    });
}

/// Dragging one grip at a mid-region station: a new edge line is stored,
/// the region is split at the edge line's ends, the slot follows it and
/// the rebuilt section has its edge at the dragged offset; dragging it
/// again moves the point; `RD_CORREDGE REMOVE` puts everything back.
#[test]
fn a_drag_stores_an_edge_line_splits_the_region_and_rebuilds() {
    let (p, mut host, grips) = edge_project("edgegrip-drag", true, true);
    let before = corridor_of(&reloaded(&p), "Main Road");
    assert!(before.regions.is_empty());
    let n = saves(&p);
    let (offset, g) = grip_at(&host, 50.0, true);
    assert!((offset - 5.0).abs() < 1e-6);
    // The preview: the new edge from the neighbouring grips' edge points
    // through the cursor, and the offset.
    with_config(&p, || {
        grips.on_event(&mut host, event(&g, Ph::Begin, g.point));
        let r = grips.on_event(&mut host, event(&g, Ph::Move, [7.0, 50.0, 0.0]));
        let PreviewWire::Polyline { points, color } = &r.preview[0] else { panic!("{:?}", r.preview) };
        let want = [[5.0, 40.0, 0.0], [7.0, 50.0, 0.0], [5.0, 60.0, 0.0]];
        assert!(points.len() == 3 && points.iter().zip(&want).all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-6)), "{points:?}");
        assert_eq!(*color, Some(crate::station_pick::TICK));
        assert!(r.preview.len() > 3, "and the offset as text: {:?}", r.preview.len());
        // Across the alignment: red, and said once.
        let r = grips.on_event(&mut host, event(&g, Ph::Move, [-1.0, 50.0, 0.0]));
        assert!(r.preview.iter().all(|w| matches!(w, PreviewWire::Polyline { color: Some(c), .. } if *c == crate::station_pick::REFUSED)));
        grips.on_event(&mut host, event(&g, Ph::Move, [-2.0, 50.0, 0.0]));
        assert_eq!(host.infos.iter().filter(|l| l.contains("Can't drop here: the right edge stays on its side")).count(), 1, "{:?}", host.infos);
        grips.on_event(&mut host, event(&g, Ph::Cancel, g.point));
    });
    assert_eq!(saves(&p), n, "a cancelled drag writes nothing");
    assert_eq!(corridor_of(&reloaded(&p), "Main Road"), before);
    host.infos.clear();

    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Move corridor edge \u{2013} Main Road"], "one undo step");
    assert_eq!(saves(&p), n + 1, "one version-history save");
    let text = host.infos.join("\n");
    assert!(text.contains("corridor 'Main Road': right edge at 0+050.00 moved from 5.000 to 7.000 m (new edge line E1). Saved (Civil-OCS › Project › Take Back Last Save takes it back)."), "{text}");
    // The edge line: through the dragged point, the edge as it was at the
    // neighbouring grips. It is the slot point's line (the lane edge, 1.5 m
    // inside the dragged shoulder edge).
    let file = edge::read(&p.dir, "Main Road");
    assert_eq!(file.edges.len(), 1);
    let e = &file.edges[0];
    assert_eq!((e.name.as_str(), e.side, e.piece, e.mirrored, e.slot.as_deref()), ("E1", RoadSide::Right, 1, true, Some("Edge")));
    let pts: Vec<(f64, f64)> = e.points.iter().map(|q| (q.station, (q.offset * 1e6).round() / 1e6)).collect();
    assert_eq!(pts, [(40.0, 3.5), (50.0, 5.5), (60.0, 3.5)]);
    // Regions split where it starts and ends; only the middle one follows it.
    assert_eq!(spans(&p), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
    let c = corridor_of(&reloaded(&p), "Main Road");
    assert!(c.regions[0].slots.is_empty() && c.regions[2].slots.is_empty());
    let r = &c.regions[1].slots.ranges;
    assert_eq!((r.len(), r[0].piece, r[0].slot.as_str(), r[0].mirrored, &r[0].line), (1, 1, "Edge", true, &SlotLine::Edge { edge: "E1".into() }));
    // The rebuilt corridor: the edge is where it was dropped, the rest as designed.
    let close = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
    assert!(close(built_right(&p, 50.0, "ETW"), (5.5, 7.0)), "{:?}", built_right(&p, 50.0, "ETW"));
    assert!(close(built_right(&p, 40.0, "ETW"), (3.5, 5.0)) && close(built_right(&p, 60.0, "ETW"), (3.5, 5.0)) && close(built_right(&p, 30.0, "ETW"), (3.5, 5.0)));
    assert!(civil_engine::corridor_state::read(&p.dir, "Main Road").out_of_date.is_none(), "rebuilt: up to date");
    // The grips follow (the drag refreshed them).
    assert!((grip_at(&host, 50.0, true).0 - 7.0).abs() < 1e-6);
    assert!((grip_at(&host, 50.0, false).0 + 5.0).abs() < 1e-6, "the left side did not move");

    // Dragging the same station again moves the edge line's point.
    host.infos.clear();
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [6.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.join("\n").contains("moved from 7.000 to 6.000 m (edge line E1 follows)"), "{:?}", host.infos);
    let file = edge::read(&p.dir, "Main Road");
    assert_eq!(file.edges.len(), 1);
    let pts: Vec<(f64, f64)> = file.edges[0].points.iter().map(|q| (q.station, (q.offset * 1e6).round() / 1e6)).collect();
    assert_eq!(pts, [(40.0, 3.5), (50.0, 4.5), (60.0, 3.5)]);
    assert_eq!(spans(&p), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
    assert!(close(built_right(&p, 50.0, "ETW"), (4.5, 6.0)));
    assert_eq!(saves(&p), n + 2);
    // A drag that ends where it started writes nothing.
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, g.point);
    assert_eq!(saves(&p), n + 2);

    // The list, then the removal: the previous target (none) and one region.
    host.infos.clear();
    with_config(&p, || super::super::corr_edge(&mut host, "Main Road LIST"));
    assert!(host.infos.iter().any(|l| l.contains("1. E1 \u{b7} right \u{b7} 0+040.00 \u{2192} 0+060.00 \u{b7} 3 points \u{b7} slot 'Edge' of piece 1 (mirrored copy)")), "{:?}", host.infos);
    host.undo.clear();
    with_config(&p, || super::super::corr_edge(&mut host, "Main Road REMOVE 1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|l| l.contains("removed edge line E1") && l.contains("2 split regions merged back")), "{:?}", host.infos);
    assert_eq!(host.undo, ["Remove corridor edge \u{2013} Main Road"]);
    assert_eq!(corridor_of(&reloaded(&p), "Main Road"), before, "as before the first drag, with no stored regions");
    assert!(edge::read(&p.dir, "Main Road").edges.is_empty() && !edge::path(&p.dir, "Main Road").exists());
    assert!(close(built_right(&p, 50.0, "ETW"), (3.5, 5.0)));
    // Restore takes the removal back: the corridor's file and its edge
    // lines come back together.
    let last = civil_engine::history::saves(&p.core())[0].id.clone();
    civil_engine::history::restore(&p.core(), &last).unwrap();
    assert_eq!(edge::read(&p.dir, "Main Road").edges.len(), 1);
    assert_eq!(spans(&p), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
    with_config(&p, || super::super::corr_edge(&mut host, "Main Road REMOVE E7"));
    assert!(host.errors.last().is_some_and(|e| e.contains("no edge line 'E7'")), "{:?}", host.errors);
}

/// Removing puts back the line the slot followed before, and regions the
/// user had already split stay split.
#[test]
fn removing_restores_the_previous_target() {
    let (p, mut host, grips) = edge_project("edgegrip-previous", true, false);
    // A kerb line 4 m right of the road, followed by the right lane edge.
    let pis = [Pi::new(Point::new(0.0, 4.0), None), Pi::new(Point::new(100.0, 4.0), None)];
    p.save_alignment(&AlignmentData { name: Some("Kerb".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    let mut c = corridor_of(&p, "Main Road");
    let kerb = civil_engine::corridor_slots::SlotRange { piece: 1, slot: "Edge".into(), mirrored: true, start: 0.0, end: 100.0, line: SlotLine::Alignment { alignment: "Kerb".into() } };
    c.slots.ranges.push(kerb.clone());
    p.save_corridor(&c).unwrap();
    with_config(&p, || super::super::rebuild(&mut host, "Main Road"));
    select(&mut host, &["Main Road"]);
    with_config(&p, || grips.refresh(&mut host));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let before = corridor_of(&reloaded(&p), "Main Road");
    let (offset, g) = grip_at(&host, 30.0, true);
    assert!((offset - 4.0).abs() < 1e-6, "the edge is on the kerb line: {offset}");
    drag(&grips, &p, &mut host, &g, [6.0, 30.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let c = corridor_of(&reloaded(&p), "Main Road");
    assert_eq!(c.regions.len(), 3);
    assert_eq!(c.regions[0].slots.ranges, [kerb.clone()], "outside the edge line the kerb is still followed");
    assert_eq!(c.regions[1].slots.ranges.len(), 1);
    assert_eq!(c.regions[1].slots.ranges[0].line, SlotLine::Edge { edge: "E1".into() });
    assert!((built_right(&p, 30.0, "ETW").1 - 6.0).abs() < 1e-6 && (built_right(&p, 20.0, "ETW").1 - 4.0).abs() < 1e-6);
    with_config(&p, || super::super::corr_edge(&mut host, "REMOVE ALL"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(corridor_of(&reloaded(&p), "Main Road"), before);
    assert!((built_right(&p, 30.0, "ETW").1 - 4.0).abs() < 1e-6, "on the kerb again");
}

/// A piece with no offset slot gets a width override from the dragged
/// station to the next one: the piece's `Width` there.
#[test]
fn a_piece_with_no_offset_slot_gets_a_width_override() {
    let (p, mut host, grips) = edge_project("edgegrip-width", false, true);
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [6.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = host.infos.join("\n");
    assert!(text.contains("right edge at 0+050.00 moved from 5.000 to 6.000 m (new edge line E1)"), "{text}");
    assert!(text.contains("No offset target on this side: 'Width' of piece 1 is 4.500 from 0+050.00 (both sides: the piece is mirrored)"), "{text}");
    let file = edge::read(&p.dir, "Main Road");
    let e = &file.edges[0];
    assert_eq!((e.slot.as_deref(), e.parameter.as_deref(), e.base), (None, Some("Width"), Some(3.5)));
    assert_eq!(spans(&p), [(0.0, 50.0), (50.0, 60.0), (60.0, 100.0)]);
    let c = corridor_of(&reloaded(&p), "Main Road");
    assert_eq!(c.regions[1].overrides.len(), 1);
    assert_eq!((c.regions[1].overrides[0].piece, c.regions[1].overrides[0].name.as_str(), c.regions[1].overrides[0].value.as_number()), (1, "Width", Some(4.5)));
    assert!(c.regions[0].overrides.is_empty() && c.regions[2].overrides.is_empty());
    assert!((built_right(&p, 50.0, "ETW").1 - 6.0).abs() < 1e-6 && (built_right(&p, 60.0, "ETW").1 - 5.0).abs() < 1e-6 && (built_right(&p, 40.0, "ETW").1 - 5.0).abs() < 1e-6);
    with_config(&p, || super::super::corr_edge(&mut host, "Main Road REMOVE E1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let c = corridor_of(&reloaded(&p), "Main Road");
    assert!(c.regions.is_empty() && (built_right(&p, 50.0, "ETW").1 - 5.0).abs() < 1e-6);
}

/// User-choices A5: by width the preview's straight run from the
/// neighbouring grips through the cursor is the edge the drawing gets. A
/// width is one value per region, but the corridor is built at its
/// stations (one section each, the later region's where two meet) and its
/// lines run straight between them. Where the width steps is a cut
/// between two stations, which the plan does not show.
#[test]
fn by_width_the_preview_is_the_edge_the_drawing_gets() {
    let (p, mut host, grips) = edge_project("edgegrip-width-preview", false, false);
    let (_, g) = grip_at(&host, 50.0, true);
    let to = [5.0, 50.0, 0.0];
    let shown = with_config(&p, || {
        grips.on_event(&mut host, event(&g, Ph::Begin, g.point));
        let shown = grips.on_event(&mut host, event(&g, Ph::Move, to)).preview;
        grips.on_event(&mut host, event(&g, Ph::Settle, to));
        shown
    });
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let line = |colour: [f32; 4]| {
        shown
            .iter()
            .find_map(|w| match w {
                PreviewWire::Polyline { points, color } if points.len() == 3 && *color == Some(colour) => Some(points.iter().map(|q| ((q[0] * 1e6).round() / 1e6 + 0.0, (q[1] * 1e6).round() / 1e6 + 0.0)).collect::<Vec<_>>()),
                _ => None,
            })
            .expect("a three-point preview line")
    };
    let run = line(crate::station_pick::TICK);
    assert_eq!(run, [(3.5, 40.0), (5.0, 50.0), (3.5, 60.0)]);
    // In grey, the step: the width holds whole to the next station.
    assert_eq!(line(crate::station_pick::CONTEXT), [(5.0, 50.0), (5.0, 60.0), (3.5, 60.0)]);
    // The built corridor: one section per station, with the edge on the
    // previewed points; nothing is built between them.
    let q = reloaded(&p);
    let c = corridor_of(&q, "Main Road");
    let sections = super::super::corridor_sections(&q, &c).unwrap();
    for (x, station) in &run {
        let at: Vec<f64> = sections.iter().filter(|s| (s.station - station).abs() < 1e-6).map(|s| s.placed.points.iter().map(|q| q.1).fold(0.0, f64::max)).collect();
        assert_eq!(at.len(), 1, "one section at {station}");
        assert!((at[0] - x).abs() < 1e-6, "at {station}: built {} for a preview at {x}", at[0]);
    }
    assert!(!sections.iter().any(|s| s.station > 40.0 + 1e-6 && s.station < 60.0 - 1e-6 && (s.station - 50.0).abs() > 1e-6));
    // The step: a cut between the dragged station and the next has the
    // whole dragged width, one before it the design's.
    let outer = |station: f64| q.core().corridor_preview(&c, station).unwrap().placed.points.iter().map(|q| q.1).fold(0.0, f64::max);
    assert!((outer(55.0) - 5.0).abs() < 1e-6 && (outer(45.0) - 3.5).abs() < 1e-6, "{} {}", outer(55.0), outer(45.0));
}

/// User-choices A2: by width the last station stays refused, and the
/// refusal names a way to widen only near the end that works: split the
/// region there, and the split is a station with a grip that can be
/// dragged (no station is added that the user did not ask for).
#[test]
fn by_width_the_refusal_at_the_end_names_a_split_and_the_split_can_be_dragged() {
    let (p, mut host, grips) = edge_project("edgegrip-width-end", false, false);
    let (_, g) = grip_at(&host, 100.0, true);
    let saved = saves(&p);
    drag(&grips, &p, &mut host, &g, [5.0, 100.0, 0.0]);
    assert!(host.errors.iter().any(|e| e.contains("drag the grip one station back") && e.contains("split the region there first (RD_CORRSPLIT")), "{:?}", host.errors);
    assert_eq!(saves(&p), saved, "nothing is saved by the refused drag");
    host.errors.clear();
    with_config(&p, || super::super::corr_region(&mut host, "Main Road SPLIT AT=95"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    select(&mut host, &["Main Road"]);
    with_config(&p, || grips.refresh(&mut host));
    let (_, g) = grip_at(&host, 95.0, true);
    drag(&grips, &p, &mut host, &g, [5.0, 95.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!((built_edge(&p, 95.0, true) - 5.0).abs() < 1e-6 && (built_edge(&p, 90.0, true) - 3.5).abs() < 1e-6, "{} {}", built_edge(&p, 95.0, true), built_edge(&p, 90.0, true));
}

/// The region layer of a drawing, as the grips' watcher reads and writes
/// it through a request sender.
struct RegionLayerFake {
    entities: std::sync::Mutex<Vec<EntityType>>,
    infos: std::sync::Mutex<Vec<String>>,
    groups: std::sync::Mutex<usize>,
}

impl RegionLayerFake {
    /// What `host` has drawn on the region layer, each entity with its tag.
    fn of(host: &TestHost) -> std::sync::Arc<Self> {
        let entities = host
            .on_layer(crate::corrstyle::LAYER_CORR_RGN)
            .into_iter()
            .cloned()
            .map(|mut e| {
                if let Some(r) = host.records.get(&u64::from(e.common().handle)) {
                    e.common_mut().extended_data.upsert_record(r.clone());
                }
                e
            })
            .collect();
        std::sync::Arc::new(Self { entities: std::sync::Mutex::new(entities), infos: Default::default(), groups: Default::default() })
    }

    fn tints(&self) -> usize {
        self.entities.lock().unwrap().iter().filter(|e| matches!(e, EntityType::Hatch(_))).count()
    }

    /// The Delete key on the selected corridor: its tints go.
    fn delete_tints(&self) -> Vec<EntityType> {
        let mut all = self.entities.lock().unwrap();
        let (tints, rest): (Vec<EntityType>, Vec<EntityType>) = std::mem::take(&mut *all).into_iter().partition(|e| matches!(e, EntityType::Hatch(_)));
        *all = rest;
        tints
    }
}

impl ocs_plugin_api::host::PluginRequestSender for RegionLayerFake {
    fn request(&self, req: ocs_plugin_api::ipc::protocol::PluginRequest) -> Result<ocs_plugin_api::ipc::protocol::PluginResponse, ocs_plugin_api::host::PluginRequestError> {
        use ocs_plugin_api::ipc::protocol::{PluginRequest as Rq, PluginResponse as Rs};
        Ok(match req {
            Rq::QueryEntities { query } => {
                let query: serde_json::Value = serde_json::from_str(&query).unwrap_or_default();
                let on = query["layer"].as_str().is_some_and(|l| l.eq_ignore_ascii_case(crate::corrstyle::LAYER_CORR_RGN));
                let entities = if on { self.entities.lock().unwrap().clone() } else { Vec::new() };
                Rs::EntityPage(Ok(ocs_plugin_api::host::EntityPage { count: entities.len() as u64, entities, next_offset: None }))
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
            Rq::BeginUndoGroup { .. } => {
                *self.groups.lock().unwrap() += 1;
                Rs::Ok
            }
            Rq::PushInfo(line) => {
                self.infos.lock().unwrap().push(line);
                Rs::Ok
            }
            _ => Rs::Ok,
        })
    }
}

/// User-choices A1: the Delete key on a selected corridor erases only its
/// region tints (the selection is the tints). The watcher draws them again
/// at once, in one undo group, and says once what deletes a corridor. The
/// tints it put back going too (Ctrl+Z of that, or Delete again) is left
/// alone until the corridor is drawn again; a corridor erased whole is
/// never given tints.
#[test]
fn tints_the_delete_key_took_are_drawn_again_and_told_once() {
    let (p, host, grips) = edge_project("edgegrip-tints-back", true, false);
    let fake = RegionLayerFake::of(&host);
    let sender: std::sync::Arc<dyn ocs_plugin_api::host::PluginRequestSender> = fake.clone();
    let follow = || grips.follow_tints_now(&sender, 0, &p);
    let n = fake.tints();
    assert!(n > 0, "the corridor is drawn with its region tints");
    let groups = || *fake.groups.lock().unwrap();
    follow();
    assert_eq!((groups(), fake.tints()), (0, n), "all there: nothing to do");
    let original = fake.delete_tints();
    follow();
    assert_eq!((groups(), fake.tints()), (1, n), "drawn again, in one undo group");
    let infos = fake.infos.lock().unwrap().clone();
    assert_eq!(infos.len(), 1, "{infos:?}");
    assert!(infos[0].contains("erased only the region tints of corridor 'Main Road'") && infos[0].contains(" or ") && infos[0].contains(", which asks first") && !infos[0].contains("RD_"), "{infos:?}");
    // The new tints carry the corridor's tag, so a click selects it by them.
    assert!(fake.entities.lock().unwrap().iter().filter(|e| matches!(e, EntityType::Hatch(_))).all(|e| e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record).is_some_and(|t| t.kind == "CORR" && t.name == "Main Road")));
    follow();
    assert_eq!(groups(), 1);
    // Ctrl+Z of that redraw (or Delete again): the user's, left alone.
    fake.delete_tints();
    follow();
    follow();
    assert_eq!((groups(), fake.tints(), fake.infos.lock().unwrap().len()), (1, 0, 1));
    // The corridor is drawn again (other tints than the ones put back):
    // from then on a loss is a new one.
    fake.entities.lock().unwrap().extend(original);
    follow();
    fake.delete_tints();
    follow();
    assert_eq!((groups(), fake.tints(), fake.infos.lock().unwrap().len()), (2, n, 2));
    // Erased whole (no boundary left either): nothing is put back.
    fake.entities.lock().unwrap().clear();
    follow();
    assert_eq!((groups(), fake.tints()), (2, 0));
}

/// A grip whose corridor changed since it was shown is refused, never
/// guessed, and nothing is written; paused, a drag saves and only marks.
#[test]
fn a_stale_edge_grip_is_refused_and_a_paused_drag_only_marks() {
    let (p, mut host, grips) = edge_project("edgegrip-stale", true, true);
    let (_, g) = grip_at(&host, 50.0, true);
    civil_engine::update::set_auto_rebuild(&p.dir, false).unwrap();
    // Changed behind the grip's back: the regions, saved without a redraw.
    with_config(&p, || super::super::corr_region(&mut host, "Main Road SPLIT AT=45"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let n = saves(&p);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.iter().any(|e| e.contains("that grip was out of date (corridor 'Main Road' changed since it was shown). It is refreshed now: drag it again.")), "{:?}", host.errors);
    assert_eq!(saves(&p), n);
    assert!(edge::read(&p.dir, "Main Road").edges.is_empty());
    // Refreshed in the refusal: the same drag now goes through. Paused, it
    // is saved and the corridor is marked out of date, not rebuilt.
    host.errors.clear();
    host.undo.clear();
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(saves(&p), n + 1);
    assert_eq!(edge::read(&p.dir, "Main Road").edges.len(), 1);
    assert!(host.infos.iter().any(|l| l.contains("auto rebuild is paused")), "{:?}", host.infos);
    assert!(civil_engine::corridor_state::read(&p.dir, "Main Road").out_of_date.is_some());
    // The split made 45 a corridor station: it is the neighbouring grip,
    // and the user's boundary there is not the edge line's.
    assert_eq!(spans(&p), [(0.0, 45.0), (45.0, 60.0), (60.0, 100.0)]);
    assert_eq!(edge::read(&p.dir, "Main Road").edges[0].splits, [60.0]);
    with_config(&p, || super::super::corr_edge(&mut host, "REMOVE 1"));
    assert_eq!(spans(&p), [(0.0, 45.0), (45.0, 100.0)], "the user's split stays");
    // A grip that is not declared any more is refused too.
    with_config(&p, || super::super::corr_undraw(&mut host, "Main Road"));
    host.errors.clear();
    drag(&grips, &p, &mut host, &g, [8.0, 50.0, 0.0]);
    assert!(host.errors.iter().any(|e| e.contains("that grip was out of date (")), "{:?}", host.errors);
}

/// With more stations than the cap leaves room for, every n-th station
/// gets grips (the ends always), and a drag meets the edge at the
/// neighbouring grips.
#[test]
fn edge_grips_are_thinned_above_the_cap() {
    let (p, mut host, grips) = edge_project("edgegrip-thin", true, true);
    let anchor = edge_grips(&host)[0].2.anchor.unwrap();
    let (thin, declared) = with_config(&p, || super::super::edge_grips::grips_for(&p, [("Main Road".to_owned(), anchor)], 8));
    assert_eq!(thin.len(), 8, "22 would not fit in 8");
    let mut stations: Vec<f64> = thin.iter().map(|g| (g.point[1] * 1e6).round() / 1e6 + 0.0).collect();
    stations.sort_by(f64::total_cmp);
    stations.dedup();
    assert_eq!(stations, [0.0, 40.0, 80.0, 100.0], "every fourth station and the end");
    assert!(declared.values().all(|d| d.step == 4));
    assert!(with_config(&p, || super::super::edge_grips::grips_for(&p, [("Main Road".to_owned(), anchor)], 0)).0.is_empty());
    assert_eq!(with_config(&p, || super::super::edge_grips::grips_for(&p, [("Main Road".to_owned(), anchor)], 4096)).0.len(), 22);
    // A thinned grip's drag: the edge line runs to the neighbouring grips,
    // and the stations between are interpolated.
    let g = thin.iter().find(|g| (g.point[1] - 40.0).abs() < 1e-6 && g.point[0] > 0.0).unwrap().clone();
    let decl = declared[&g.grip_id].clone();
    with_config(&p, || {
        let d = super::super::edge_grips::begin(&mut host, &decl).unwrap();
        super::super::edge_grips::settle(&mut host, &d, [9.0, 40.0, 0.0]).unwrap();
        grips.refresh(&mut host);
    });
    let file = edge::read(&p.dir, "Main Road");
    assert_eq!(file.edges[0].points.iter().map(|q| q.station).collect::<Vec<_>>(), [0.0, 40.0, 80.0]);
    assert_eq!(spans(&p), [(0.0, 80.0), (80.0, 100.0)]);
    assert!((built_right(&p, 40.0, "ETW").1 - 9.0).abs() < 1e-6 && (built_right(&p, 20.0, "ETW").1 - 7.0).abs() < 1e-6 && (built_right(&p, 80.0, "ETW").1 - 5.0).abs() < 1e-6);
}

/// Civil Properties lists the selected corridor's edge lines, and the bare
/// command (its Remove Edge button) opens the dialog on them.
#[test]
fn the_remove_edge_dialog_lists_the_edge_lines_and_dispatches_the_typed_line() {
    let (p, mut host, grips) = edge_project("edgegrip-dialog", true, true);
    with_config(&p, || super::super::corr_edge(&mut host, ""));
    assert!(host.dialog.is_none() && host.infos.iter().any(|l| l.contains("no corridor has an edge line")), "{:?}", host.infos);
    let (_, g) = grip_at(&host, 50.0, false);
    drag(&grips, &p, &mut host, &g, [-6.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::super::corr_edge(&mut host, ""));
    let mut dialog = host.dialog.take().expect("the dialog");
    let def = dialog.modal_dialog().expect("a dialog");
    assert_eq!(def.title, "Remove Edge");
    let listed = format!("{def:?}");
    assert!(listed.contains("Main Road: E1 \u{b7} left \u{b7} 0+040.00 \u{2192} 0+060.00") || listed.contains("Main Road: E1 \\u{b7} left"), "{listed}");
    assert_eq!(def.submit_label, "Remove");
    let step = dialog.on_dialog_response(DialogResponse::Submitted([("edge".to_owned(), DialogValue::Choice { index: 0, text: String::new() })].into()));
    let CommandStep::Dispatch(line) = step else { panic!("expected a dispatch") };
    assert_eq!(line, "RD_CORREDGE Main Road REMOVE E1");
    // The panel's rows.
    let tag = Tag::corridor("Main Road");
    let rows = crate::panels::properties_rows(Some(&p.name), Some(&tag), crate::panels::selection_data(&reloaded(&p), &tag).as_ref());
    let at = rows.iter().position(|r| r[0] == "Edge lines").expect("the edge lines row");
    assert_eq!(rows[at][1], "1");
    assert_eq!(rows[at + 1], ["E1 \u{b7} left".to_owned(), "0+040.00 \u{2192} 0+060.00 \u{b7} 3 points".to_owned()]);
    assert!(rows[at + 2][1].contains("slot 'Edge' of piece 1"), "{:?}", rows[at + 2]);
    // Batch 10 (A15): the rows are facts; Remove Edge is a button of the
    // panel's corridor group, not a row.
    assert!(!rows.iter().any(|r| r[1].contains("Remove Edge")), "{rows:?}");
    assert!(crate::panels::EDGE_BUTTONS.iter().any(|(_, label, _)| *label == "Remove Edge"));
}

/// Only the selected corridors have edge grips: selecting one declares
/// its own, another corridor's are not declared, and deselecting removes
/// them. The region squares stay whatever is selected. After a drag's
/// rebuild the corridor is selected again, so its grips stay.
#[test]
fn only_the_selected_corridor_has_edge_grips() {
    let (p, mut host, grips) = edge_project("edgegrip-selected", true, true);
    // A second corridor on the same alignment, 6 m each side.
    save_assembly(&p, "Wide", 6.0, 0.0, 0.0, None);
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Wide FREQ=10 NAME=Second Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let offsets = |host: &TestHost| -> Vec<i64> {
        let mut o: Vec<i64> = edge_grips(host).iter().map(|(_, o, _)| o.abs().round() as i64).collect();
        o.dedup();
        o
    };
    let squares = |host: &TestHost| host.grips.iter().filter(|g| g.shape == PluginGripShape::Square).count();
    let mut refresh = |host: &mut TestHost| with_config(&p, || grips.refresh(host));
    // Nothing selected: no edge grips at all.
    host.selected.clear();
    refresh(&mut host);
    assert!(edge_grips(&host).is_empty(), "{:?}", host.grips);
    let all_squares = squares(&host);
    assert!(all_squares > 0, "the region grips do not depend on the selection");
    // One selected: its 22, and none of the other's.
    select(&mut host, &["Main Road"]);
    refresh(&mut host);
    assert_eq!((edge_grips(&host).len(), offsets(&host)), (22, vec![5]));
    select(&mut host, &["Second"]);
    refresh(&mut host);
    assert_eq!((edge_grips(&host).len(), offsets(&host)), (22, vec![6]));
    assert_eq!(squares(&host), all_squares);
    // Both, then neither.
    select(&mut host, &["Main Road", "Second"]);
    refresh(&mut host);
    assert_eq!(edge_grips(&host).len(), 44);
    host.selected.clear();
    refresh(&mut host);
    assert!(edge_grips(&host).is_empty());
    // The switch still hides them on a selected corridor.
    select(&mut host, &["Main Road"]);
    with_config(&p, || {
        super::super::corr_grips(&mut host, "EDGE OFF");
        grips.refresh(&mut host);
        assert!(edge_grips(&host).is_empty());
        super::super::corr_grips(&mut host, "EDGE ON");
        grips.refresh(&mut host);
    });
    assert_eq!(edge_grips(&host).len(), 22);
    // A drag redraws the corridor (new entities): it is selected again and
    // keeps its grips; the other corridor still has none.
    let before = host.selected.clone();
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!host.selected.is_empty() && host.selected != before, "selected again after the redraw");
    assert_eq!(edge_grips(&host).len(), 22);
    assert!((grip_at(&host, 50.0, true).0 - 7.0).abs() < 1e-6);
    // A drag in progress keeps its grips through a deselect; its end
    // declares by the selection again.
    let (_, g) = grip_at(&host, 30.0, true);
    with_config(&p, || {
        grips.on_event(&mut host, event(&g, Ph::Begin, g.point));
        host.selected.clear();
        grips.on_notification(&ocs_plugin_api::host::HostNotification::SelectionChangedV4 { tab_id: host.tab_id(), handles: Vec::new() });
        grips.refresh(&mut host);
        assert_eq!(edge_grips(&host).len(), 22, "kept while it is dragged");
        grips.on_event(&mut host, event(&g, Ph::Cancel, g.point));
    });
    assert!(edge_grips(&host).is_empty(), "deselected under the drag: gone when it ends");
}

/// Review 2026-11-21: a deleted corridor's edge lines go with it (a new
/// corridor of that name would start with them, and removing one would
/// rewrite its regions), and both ways of taking the delete back bring the
/// corridor and its edge lines back together.
#[test]
fn a_deleted_corridor_takes_its_edge_lines_and_both_come_back() {
    let (p, mut host, grips) = edge_project("edgegrip-delete", true, true);
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let file = edge::read(&p.dir, "Main Road");
    assert_eq!(file.edges.len(), 1);
    with_config(&p, || super::super::corr_delete(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(!edge::path(&p.dir, "Main Road").exists(), "the edge lines stayed behind the deleted corridor");
    // A new corridor of that name has none.
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=10 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(edge::read(&p.dir, "Main Road").edges.is_empty());
    assert!(corridor_of(&reloaded(&p), "Main Road").regions.is_empty());
    with_config(&p, || super::super::corr_delete(&mut host, "Main Road"));
    // Restore of the first delete (version history): both files.
    let core = p.core();
    let deletes: Vec<String> = civil_engine::history::saves(&core).into_iter().filter(|s| s.label.to_lowercase().contains("delete") && s.files.iter().any(|f| f.path.starts_with("corridor-edges/") && f.existed)).map(|s| s.id).collect();
    let first = deletes.last().expect("a delete that kept the edge lines").clone();
    civil_engine::history::restore(&core, &first).unwrap();
    assert_eq!(edge::read(&p.dir, "Main Road"), file);
    assert_eq!(spans(&p), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
    // RD_CORRRESTORE after a delete: the same.
    host.errors.clear();
    with_config(&p, || super::super::corr_delete(&mut host, "Main Road"));
    assert!(!edge::path(&p.dir, "Main Road").exists());
    with_config(&p, || super::super::corr_restore(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(edge::read(&p.dir, "Main Road"), file);
    assert_eq!(spans(&p), [(0.0, 40.0), (40.0, 60.0), (60.0, 100.0)]);
}

/// Review 2026-11-21: every save of a corridor keeps its edge lines too,
/// so restoring an older save (a region edit made before an edge was
/// dragged) puts back regions and edge lines that agree: no edge line that
/// nothing follows, no region following a line that is gone.
#[test]
fn restoring_an_older_corridor_save_takes_the_edge_lines_back_with_it() {
    let (p, mut host, grips) = edge_project("edgegrip-history", true, true);
    let core = p.core();
    with_config(&p, || super::super::corr_region(&mut host, "Main Road SPLIT AT=20"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let split = civil_engine::history::saves(&core)[0].id.clone();
    select(&mut host, &["Main Road"]);
    with_config(&p, || grips.refresh(&mut host));
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(edge::read(&p.dir, "Main Road").edges.len(), 1);
    // Back to before the split: no regions, so no edge line either.
    civil_engine::history::restore(&core, &split).unwrap();
    assert!(corridor_of(&reloaded(&p), "Main Road").regions.is_empty());
    assert!(edge::read(&p.dir, "Main Road").edges.is_empty(), "an edge line nothing follows was left: {:?}", edge::read(&p.dir, "Main Road").edges);
    // And forward again (the restore's own entry): the edge line is back
    // with the regions that follow it.
    let back = civil_engine::history::saves(&core)[0].id.clone();
    civil_engine::history::restore(&core, &back).unwrap();
    assert_eq!(edge::read(&p.dir, "Main Road").edges.len(), 1);
    let c = corridor_of(&reloaded(&p), "Main Road");
    assert!(c.regions.iter().any(|r| r.slots.ranges.iter().any(|q| q.line == SlotLine::Edge { edge: "E1".into() })), "{:?}", c.regions);
}

/// "Main Road" from station 100990.007: 150 m north, a 60 m curve to the
/// east, 150 m east; with `equation` its stations jump from 101100 to
/// 102000. One region, every 10 m, drawn and selected; `slot` as
/// [`save_road`].
fn curved_project(tag: &str, slot: bool, equation: bool) -> (Project, TestHost, PiGrips) {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("EG", 99.0)).unwrap();
    let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(150.0, 0.0), Some(60.0)), Pi::new(Point::new(150.0, 150.0), None)];
    let mut data = AlignmentData { name: Some("Main Road".into()), sta_start: Some(100_990.007), coord_geom: from_pis(&pis).unwrap(), ..Default::default() };
    if equation {
        data.sta_equations = vec![civil_engine::alignment::data::StaEquationData { sta_back: 101_100.0, sta_ahead: 102_000.0, sta_internal: None, desc: None }];
    }
    p.save_alignment(&data).unwrap();
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main Road".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(100_000.0, 100.0), Pvi::new(103_000.0, 100.0)], ..Default::default() }).unwrap();
    save_road(&p, "Road", slot, true);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=10 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    select(&mut host, &["Main Road"]);
    let grips = PiGrips::new();
    with_config(&p, || grips.refresh(&mut host));
    (p, host, grips)
}

/// The declared edge grips with their stations: (station, right side, grip).
fn declared_edges(p: &Project, host: &TestHost) -> Vec<(f64, bool, PluginGrip)> {
    let anchor = host.grips.iter().find(|g| g.shape == PluginGripShape::Triangle && g.axis.is_some()).and_then(|g| g.anchor).expect("an edge grip");
    let (grips, declared) = with_config(p, || super::super::edge_grips::grips_for(p, [("Main Road".to_owned(), anchor)], 4096));
    let mut out: Vec<(f64, bool, PluginGrip)> = grips.into_iter().map(|g| (declared[&g.grip_id].station, declared[&g.grip_id].side == RoadSide::Right, g)).collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out
}

/// The built corridor's outermost offset on one side at `station`.
fn built_edge(p: &Project, station: f64, right: bool) -> f64 {
    let p = reloaded(p);
    let sections = super::super::corridor_sections(&p, &corridor_of(&p, "Main Road")).unwrap();
    let s = sections.iter().find(|s| (s.station - station).abs() < 1e-6).unwrap_or_else(|| panic!("no section at {station}"));
    let offsets = s.placed.points.iter().map(|q| q.1);
    if right { offsets.fold(0.0, f64::max) } else { offsets.fold(0.0, f64::min) }
}

/// Review 2026-11-21: the edge lands where it is dropped on both sides
/// (the left piece and its mirrored copy), on a tangent, on a curve, at the
/// alignment's ends, from a start station that is no round number, and
/// across a station equation; by slot and by width.
#[test]
fn a_dragged_edge_lands_where_it_is_dropped_on_curves_ends_and_equations() {
    for (slot, equation) in [(true, false), (false, false), (true, true), (false, true)] {
        let (p, mut host, grips) = curved_project(&format!("edgegrip-curve-{slot}-{equation}"), slot, equation);
        let all = declared_edges(&p, &host);
        let stations: Vec<f64> = all.iter().filter(|g| g.1).map(|g| g.0).collect();
        assert!(stations.len() > 30, "{stations:?}");
        // The first, one on the first tangent, three on the curve (which
        // starts at 90 m), one past it, the last.
        let n = stations.len();
        for (k, right) in [(0, true), (3, false), (10, true), (12, false), (14, true), (n - 5, false), (n - 1, true)] {
            let station = stations[k];
            let now = declared_edges(&p, &host);
            let (_, _, g) = now.iter().find(|g| (g.0 - station).abs() < 1e-6 && g.1 == right).cloned().unwrap_or_else(|| panic!("slot {slot}, equation {equation}: no grip at {station} (right {right}) among {:?}", now.iter().map(|g| (g.0, g.1)).collect::<Vec<_>>()));
            let axis = g.axis.unwrap();
            let before = built_edge(&p, station, right);
            let by = if right { 1.5 } else { -1.5 };
            let to = [g.point[0] + axis[0] * by, g.point[1] + axis[1] * by, 0.0];
            host.errors.clear();
            let saved = saves(&p);
            drag(&grips, &p, &mut host, &g, to);
            if !slot && k == n - 1 {
                // By width the last station is the region's that ends
                // there: refused with what to do, and nothing saved.
                assert!(host.errors.iter().any(|e| e.contains("the corridor stops here: drag the grip one station back")), "{:?}", host.errors);
                assert_eq!(saves(&p), saved);
                assert!((built_edge(&p, station, right) - before).abs() < 1e-9);
                continue;
            }
            assert!(host.errors.is_empty(), "slot {slot}, equation {equation}, station {station}, right {right}: {:?}", host.errors);
            let after = built_edge(&p, station, right);
            assert!((after - (before + by)).abs() < 1e-6, "slot {slot}, equation {equation}, station {station}, right {right}: {before} -> {after}");
            // By slot the other side stays where it was (by width the
            // mirrored piece moves both, and the message says so).
            if slot {
                assert!((built_edge(&p, station, !right).abs() - 5.0).abs() < 1e-6, "the other side moved at {station}");
            }
        }
        // No sliver region is left where an edge line starts or ends.
        let c = corridor_of(&reloaded(&p), "Main Road");
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        for r in &c.regions {
            assert!(a.station_to_internal(r.end) - a.station_to_internal(r.start) > 0.9, "a sliver region {} to {}", r.start, r.end);
        }
    }
}

/// Review 2026-11-21: moving a point of an edge line changes only the edge
/// lines' file (the regions stay as they are). Taking that save back must
/// still name the corridor, or nothing redraws it and the drawing keeps
/// the edge where the project no longer has it.
#[test]
fn taking_back_a_moved_edge_point_names_the_corridor_to_redraw() {
    let (p, mut host, grips) = edge_project("edgegrip-restore-point", true, true);
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [6.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let core = p.core();
    let last = civil_engine::history::saves(&core)[0].id.clone();
    let changes: Vec<String> = civil_engine::history::preview_restore(&core, &last).unwrap().changes.into_iter().map(|c| c.path).collect();
    assert_eq!(changes, ["corridor-edges/Main Road.json"], "the second drag changed only the edge lines");
    let done = civil_engine::history::restore(&core, &last).unwrap();
    assert_eq!(done.save.corridors, ["Main Road"], "the watcher redraws what the entry names");
    assert_eq!(edge::read(&p.dir, "Main Road").edges[0].offset_at(&Alignment::new(&p.alignment("Main Road").unwrap()).unwrap(), 50.0), Some(5.5));
}

/// Review 2026-11-21: Remove Edge on a selected corridor that has no edge
/// line opened the dialog with another corridor's edge line chosen, one
/// Enter from removing it. It says the selected corridor has none.
#[test]
fn remove_edge_on_a_corridor_without_edge_lines_offers_no_other_corridors() {
    let (p, mut host, grips) = edge_project("edgegrip-dialog-other", true, true);
    save_assembly(&p, "Wide", 6.0, 0.0, 0.0, None);
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Wide FREQ=10 NAME=Second Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    select(&mut host, &["Main Road"]);
    with_config(&p, || grips.refresh(&mut host));
    let (_, g) = grip_at(&host, 50.0, true);
    drag(&grips, &p, &mut host, &g, [7.0, 50.0, 0.0]);
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // The other corridor selected: its own answer, no dialog.
    select(&mut host, &["Second"]);
    host.infos.clear();
    with_config(&p, || super::super::corr_edge(&mut host, ""));
    assert!(host.dialog.is_none(), "a dialog on another corridor's edge line");
    assert!(host.infos.iter().any(|l| l.contains("corridor 'Second' has no edge line")), "{:?}", host.infos);
    // The one that has it: the dialog, on its line.
    select(&mut host, &["Main Road"]);
    with_config(&p, || super::super::corr_edge(&mut host, ""));
    let dialog = host.dialog.take().expect("the dialog");
    assert!(format!("{:?}", dialog.modal_dialog().unwrap()).contains("Main Road: E1"));
    // Nothing selected: every corridor's.
    host.selected.clear();
    with_config(&p, || super::super::corr_edge(&mut host, ""));
    assert!(host.dialog.take().is_some());
}
