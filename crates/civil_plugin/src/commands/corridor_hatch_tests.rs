// SPDX-License-Identifier: GPL-3.0-or-later
//! Plan hatches (F3) at the command level, on the corridor hunt's temporary
//! project and fake host: a corridor with shapes draws them on
//! `C-CORR-HATCH`, `RD_CORRHATCH` stores the choice and redraws only the
//! hatches, and a subassembly's shape colour reaches the plan.

use super::*;
use crate::corrstyle::LAYER_CORR_HATCH;
use crate::sview::{LAYER_CORR_FEAT, LAYER_CORR_SECT};
use civil_engine::corridor_style::HatchShow;
use ocs_plugin_api::host::codec::types::Color;

/// Two regions with a gap (0 to 40 and 60 to 100), each with a 0.3 m deep
/// pavement on both sides, drawn.
fn paved_project(tag: &str) -> (Project, TestHost) {
    let p = hunt_project(tag, 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.3, None);
    save_assembly(&p, "Wide", 5.0, 0.0, 0.3, None);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=20 REGION=0:40:Road REGION=40:60:- REGION=60:100:Wide Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    (p, host)
}

fn hatches(host: &TestHost) -> Vec<Color> {
    host.on_layer(LAYER_CORR_HATCH).into_iter().filter_map(|e| match e { EntityType::Hatch(h) => Some(h.common.color.clone()), _ => None }).collect()
}

#[test]
fn a_corridor_with_shapes_draws_their_hatches_tagged() {
    let (p, mut host) = paved_project("corrhatch-draw");
    // Left and right pavement in each of the two regions.
    assert_eq!(hatches(&host).len(), 4);
    assert_eq!(host.on_layer(LAYER_CORR_HATCH).len(), 8, "each hatch has its edge");
    assert!(host.layers.iter().any(|l| l == LAYER_CORR_HATCH));
    assert!(hatches(&host).iter().all(|c| *c == Color::from_index(crate::sview::material_color("Pavement"))), "no look: the palette");
    let layers = crate::corrstyle::project_layers(&p);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    let all: usize = layers.iter().map(|l| host.on_layer(l).len()).sum();
    assert_eq!(draw::count_tagged(&mut host, &layers, &Tag::corridor("Main Road")), all, "hatches carry the corridor's tag");
}

#[test]
fn the_command_stores_the_choice_and_redraws_only_hatches() {
    let (p, mut host) = paved_project("corrhatch-cmd");
    let (feat, sect) = (host.on_layer(LAYER_CORR_FEAT).len(), host.on_layer(LAYER_CORR_SECT).len());
    host.undo.clear();
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=none Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Plan Hatch"]);
    assert!(hatches(&host).is_empty());
    assert_eq!((host.on_layer(LAYER_CORR_FEAT).len(), host.on_layer(LAYER_CORR_SECT).len()), (feat, sect), "the lines are left alone");
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("main road"), HatchShow::None);
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=Pavement *"));
    assert_eq!(hatches(&host).len(), 4);
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("Main Road"), HatchShow::Custom(vec!["PAVEMENT".into()]));
    // A rebuild keeps the choice.
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=BASE Main Road"));
    with_config(&p, || super::super::corridor(&mut host, "Main Road"));
    assert!(hatches(&host).is_empty(), "no shape has code BASE");
    // Refusals change nothing.
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=all Nope"));
    assert!(host.errors.last().unwrap().contains("No corridor 'Nope'"), "{:?}", host.errors);
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("Main Road"), HatchShow::Custom(vec!["BASE".into()]));
}

#[test]
fn a_subassembly_shape_colour_reaches_the_plan() {
    let (p, mut host) = paved_project("corrhatch-look");
    let path = p.dir.join("composer").join("subassemblies").join("Road Lane.json");
    let mut sub = civil_engine::subassembly::Subassembly::load(&path).unwrap();
    sub.shapes[0].look = Some(civil_engine::corridor::ShapeLook { color: 140, pattern: None });
    sub.save(&path).unwrap();
    with_config(&p, || super::super::corridor(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let colors = hatches(&host);
    assert_eq!(colors.iter().filter(|c| **c == Color::from_index(140)).count(), 2, "the Road region's two sides: {colors:?}");
    assert_eq!(colors.len(), 4);
}

#[test]
fn corrstyle_hatch_off_and_on() {
    let (p, mut host) = paved_project("corrhatch-style");
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=Pavement Main Road"));
    with_config(&p, || super::super::corr_style(&mut host, "Main Road HATCH=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(hatches(&host).is_empty());
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("Main Road"), HatchShow::None);
    with_config(&p, || super::super::corr_style(&mut host, "HATCH=on"));
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("Main Road"), HatchShow::Top, "on after off: the top shapes");
    assert_eq!(hatches(&host).len(), 4);
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=Pavement Main Road"));
    with_config(&p, || super::super::corr_style(&mut host, "Main Road HATCH=on"));
    assert_eq!(reloaded(&p).corridor_styles().hatch_of("Main Road"), HatchShow::Custom(vec!["PAVEMENT".into()]), "on keeps a chosen set");
    with_config(&p, || super::super::corr_style(&mut host, "Main Road LIST"));
    assert!(host.infos.iter().any(|l| l.contains("plan hatch PAVEMENT")), "{:?}", host.infos);
}

/// F3.4: Civil Properties' Plan Hatch… runs a bare RD_CORRHATCH; with a
/// corridor selected in the drawing, the dialog opens on its shapes, not
/// on the corridor list.
#[test]
fn a_bare_command_opens_on_the_selected_corridor() {
    let (p, mut host) = paved_project("corrhatch-selected");
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=20 NAME=Side_Road Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(p.corridors().len(), 2);
    let page = |host: &mut TestHost| {
        let def = host.dialog.as_ref().expect("a dialog").modal_dialog().expect("its page");
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            ocs_plugin_api::dialog::DialogControl::Choice { id, .. } => Some(id.clone()),
            _ => None,
        }).collect::<Vec<_>>()
    };
    with_config(&p, || super::super::corr_hatch(&mut host, ""));
    assert_eq!(page(&mut host), ["corridor"], "nothing selected: the corridor list");
    let h = host.on_layer(crate::sview::LAYER_CORR_FEAT)[0].common().handle;
    host.selected = vec![h];
    with_config(&p, || super::super::corr_hatch(&mut host, ""));
    assert_eq!(page(&mut host), ["show"], "a selected corridor: its shapes");
    // Civil Properties has the button, in its Corridor regions and edges group.
    fn has(c: &ocs_plugin_api::dialog::DialogControl) -> bool {
        use ocs_plugin_api::dialog::DialogControl as C;
        match c {
            C::Button { action: Some(a), .. } => a == "RD_CORRHATCH",
            C::Row { controls, .. } | C::Fields { controls, .. } => controls.iter().any(has),
            _ => false,
        }
    }
    assert!(crate::panels::properties_panel().controls.iter().any(has));
}

/// What the legend layer holds: (hatches, outlines, texts).
fn legend(host: &TestHost) -> (usize, usize, Vec<String>) {
    let on = host.on_layer(crate::corrstyle::LAYER_CORR_LEGD);
    let hatches = on.iter().filter(|e| matches!(e, EntityType::Hatch(_))).count();
    let outlines = on.iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count();
    let texts = on.iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect();
    (hatches, outlines, texts)
}

/// F3.5: `RD_CORRHATCHLEGEND` draws the colour key at AT on `C-CORR-LEGD`
/// (a frame, the title, a swatch hatched as in plan and the code), tagged
/// as the corridor's, in one undo step; the corner is kept in the styles,
/// so the legend follows the shapes chosen and a rebuild; `AT=off` removes
/// it.
#[test]
fn the_legend_is_placed_follows_the_hatches_and_is_removed() {
    use crate::corrstyle::LAYER_CORR_LEGD;
    let (p, mut host) = paved_project("corrhatch-legend");
    assert_eq!(legend(&host), (0, 0, Vec::new()), "not drawn by default (C9)");
    host.undo.clear();
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=200,500 Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Plan Hatch Legend"]);
    assert_eq!(legend(&host), (1, 2, vec!["Plan hatch: Main Road".to_owned(), "Pavement".to_owned()]), "one shape code: its swatch, the frame and the swatch's edge");
    assert_eq!(reloaded(&p).corridor_styles().legend_of("main road"), Some([500.0, 200.0]));
    assert!(host.infos.last().unwrap().contains("drew its plan hatch legend (1 shape) at N 500.000 E 200.000"), "{:?}", host.infos);
    // The swatch is the plan hatch's colour and transparency, and the
    // frame hangs from the corner (easting 200, northing 500).
    let on = host.on_layer(LAYER_CORR_LEGD);
    let swatch = on.iter().find_map(|e| match e { EntityType::Hatch(h) => Some(h), _ => None }).unwrap();
    let plan_layer = host.on_layer(LAYER_CORR_HATCH);
    let plan = plan_layer.iter().find_map(|e| match e { EntityType::Hatch(h) => Some(h), _ => None }).unwrap();
    assert_eq!(swatch.common.color, plan.common.color);
    assert_eq!(swatch.common.transparency, plan.common.transparency);
    let frame = on.iter().find_map(|e| match e { EntityType::LwPolyline(l) => Some(l), _ => None }).unwrap();
    let (xs, ys): (Vec<f64>, Vec<f64>) = frame.vertices.iter().map(|v| (v.location.x, v.location.y)).unzip();
    assert_eq!((xs.iter().copied().fold(f64::INFINITY, f64::min), ys.iter().copied().fold(f64::NEG_INFINITY, f64::max)), (200.0, 500.0));
    assert_eq!(draw::count_tagged(&mut host, &[LAYER_CORR_LEGD], &Tag::corridor("Main Road")), 5, "it is the corridor's");
    // Placing again moves it: still one legend.
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=30:40 Main Road"));
    assert_eq!(legend(&host).0, 1);
    assert_eq!(reloaded(&p).corridor_styles().legend_of("Main Road"), Some([40.0, 30.0]), "a picked point is x:y");
    assert!(host.infos.last().unwrap().contains("moved its plan hatch legend"), "{:?}", host.infos);
    // No shapes shown: nothing to key, the corner is kept; shown again,
    // the legend is back where it was.
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=none Main Road"));
    assert_eq!(legend(&host), (0, 0, Vec::new()));
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=top Main Road"));
    assert_eq!(legend(&host).0, 1);
    // A rebuild redraws it once.
    with_config(&p, || super::super::corridor(&mut host, "Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(legend(&host), (1, 2, vec!["Plan hatch: Main Road".to_owned(), "Pavement".to_owned()]));
    // Off removes it, and says so when there is none.
    host.undo.clear();
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=off Main Road"));
    assert_eq!(legend(&host), (0, 0, Vec::new()));
    assert_eq!(host.undo, ["Plan Hatch Legend"]);
    assert_eq!(reloaded(&p).corridor_styles().legend_of("Main Road"), None);
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=off Main Road"));
    assert!(host.errors.last().unwrap().contains("has no plan hatch legend"), "{:?}", host.errors);
}

/// The bare command goes straight to the corner pick, with the legend's
/// frame on the cursor, when it is clear which corridor; a corridor that
/// already has a legend gets the dialog first. Refusals say what to do.
#[test]
fn the_bare_legend_command_picks_the_corner_or_asks_first() {
    let (p, mut host) = paved_project("corrhatch-legend-bare");
    with_config(&p, || super::super::corr_hatch_legend(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let pick = host.dialog.as_mut().expect("the corner pick");
    assert!(pick.modal_dialog().is_none(), "one corridor, no legend yet: no dialog");
    assert_eq!(pick.prompt(), "RD_CORRHATCHLEGEND  Plan Hatch Legend \u{2013} corridor 'Main Road': pick the upper-left corner of its legend:");
    let wires = pick.on_cursor_move([10.0, 20.0, 0.0]);
    let PreviewWire::Polyline { points, .. } = &wires[0] else { panic!("the frame") };
    assert_eq!(points.len(), 5, "the legend's frame follows the cursor");
    assert_eq!((points[0], points[2][0] > 10.0, points[2][1] < 20.0), ([10.0, 20.0, 0.0], true, true), "it hangs from the upper-left corner");
    // With a legend placed the button asks: move or remove.
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=200,500 Main Road"));
    with_config(&p, || super::super::corr_hatch_legend(&mut host, ""));
    let def = host.dialog.as_ref().expect("a dialog").modal_dialog().expect("it asks first");
    assert_eq!(def.title, "Plan Hatch Legend");
    // Nothing hatched: nothing to key, and the way out is named.
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=off Main Road"));
    with_config(&p, || super::super::corr_hatch(&mut host, "SHOW=none Main Road"));
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=1,2 Main Road"));
    assert!(host.errors.last().unwrap().contains("shows no shapes in plan") && host.errors.last().unwrap().contains("Plan Hatch"), "{:?}", host.errors);
    assert_eq!(reloaded(&p).corridor_styles().legend_of("Main Road"), None);
    with_config(&p, || super::super::corr_hatch_legend(&mut host, "AT=1,2 Nope"));
    assert!(host.errors.last().unwrap().contains("No corridor 'Nope'"), "{:?}", host.errors);
}
