// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_CORRSTYLE` at the command level, on the corridor hunt's temporary
//! project and fake host: the style is saved, the drawn corridor is redrawn
//! with it, and undraw, rename and the panel's Drawn column still find
//! every entity, on a code's own layer too.

use super::*;
use crate::corrstyle::{LAYER_CORR_RGN, LAYER_CORR_RGN_LBL};
use crate::sview::{LAYER_CORR_FEAT, LAYER_CORR_SECT};
use ocs_plugin_api::host::codec::types::Color;

const ETW_LAYER: &str = "C-CORR-FEAT-ETW";

/// A corridor of two regions with a gap (0 to 40 and 60 to 100), drawn.
fn styled_project(tag: &str) -> (Project, TestHost) {
    let p = hunt_project(tag, 99.0);
    save_assembly(&p, "Road", 3.5, 1.5, 0.0, None);
    save_assembly(&p, "Wide", 5.0, 0.0, 0.0, None);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, "PROFILE=FG ASSEMBLY=Road FREQ=20 REGION=0:40:Road REGION=40:60:- REGION=60:100:Wide Main Road"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    (p, host)
}

fn count(host: &TestHost, layer: &str) -> usize {
    host.on_layer(layer).len()
}

fn tagged_everywhere(host: &mut TestHost, p: &Project, name: &str) -> usize {
    let layers = crate::corrstyle::project_layers(p);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    draw::count_tagged(host, &layers, &Tag::corridor(name))
}

#[test]
fn a_new_corridor_draws_with_the_built_in_styles_and_its_regions() {
    let (p, mut host) = styled_project("corrstyle-default");
    assert!(!p.dir.join(civil_engine::corridor_style::FILE_NAME).exists(), "drawing writes no style file");
    // Feature lines stay on C-CORR-FEAT, coloured by code: ETW white, EPS orange.
    let feats = host.on_layer(LAYER_CORR_FEAT);
    assert!(!feats.is_empty());
    let colors: Vec<Color> = feats.iter().map(|e| e.common().color.clone()).collect();
    assert!(colors.contains(&Color::from_index(7)) && colors.contains(&Color::from_index(30)), "{colors:?}");
    // Two regions: a boundary at 0, 40, 60 and 100 and a label each.
    assert_eq!(rgn_lines(&host), 4);
    let labels: Vec<String> = host.on_layer(LAYER_CORR_RGN_LBL).into_iter().filter_map(|e| match e { EntityType::MText(t) => Some(t.value.clone()), _ => None }).collect();
    assert_eq!(labels.len(), 2);
    assert!(labels[0].starts_with("R1 · Road") && labels[1].starts_with("R2 · Wide"), "{labels:?}");
    let ys: Vec<f64> = host.on_layer(LAYER_CORR_RGN).into_iter().filter_map(|e| match e { EntityType::Line(l) => Some(l.start.y), _ => None }).collect();
    // The alignment runs north: a boundary's northing is its station.
    assert_eq!(ys.len(), 4);
    assert!(ys.iter().zip([0.0, 40.0, 60.0, 100.0]).all(|(y, s)| (y - s).abs() < 1e-9), "{ys:?}");
    // Every entity carries the corridor's tag.
    let all = [LAYER_CORR_FEAT, LAYER_CORR_SECT, LAYER_CORR_RGN, LAYER_CORR_RGN_LBL].iter().map(|l| count(&host, l)).sum::<usize>();
    assert_eq!(tagged_everywhere(&mut host, &p, "Main Road"), all);
    assert!(host.layers.iter().any(|l| l == LAYER_CORR_RGN) && host.layers.iter().any(|l| l == LAYER_CORR_RGN_LBL));
}

#[test]
fn the_command_saves_the_style_and_redraws_in_one_undo_step() {
    let (p, mut host) = styled_project("corrstyle-cmd");
    let (feat, sect) = (count(&host, LAYER_CORR_FEAT), count(&host, LAYER_CORR_SECT));
    host.undo.clear();
    with_config(&p, || super::super::corr_style(&mut host, &format!("CODE=ETW COLOR=magenta LAYER={ETW_LAYER} LINETYPE=dashed CODE=EPS VISIBLE=off REGIONLABELS=off")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Corridor Styles"]);
    assert!(host.infos.last().unwrap().contains("redrew 1 corridor"), "{:?}", host.infos.last());
    // Saved, as a fresh open reads it.
    let styles = reloaded(&p).corridor_styles();
    let etw = styles.resolve("ETW");
    assert_eq!((etw.color, etw.layer.as_deref(), etw.linetype), (6, Some(ETW_LAYER), civil_engine::corridor_style::Linetype::Dashed));
    assert!(!styles.resolve("eps").visible && !styles.display.region_labels && styles.display.regions);
    // Redrawn: ETW on its own layer in magenta and dashed, EPS gone, no labels.
    let etw = host.on_layer(ETW_LAYER);
    assert!(!etw.is_empty());
    assert!(etw.iter().all(|e| e.common().color == Color::from_index(6) && e.common().linetype == "DASHED"));
    assert!(host.layers.iter().any(|l| l == ETW_LAYER), "the code's layer is made");
    assert!(count(&host, LAYER_CORR_FEAT) < feat - etw.len(), "ETW moved out and EPS is off");
    assert_eq!(count(&host, LAYER_CORR_SECT), sect);
    assert_eq!((rgn_lines(&host), count(&host, LAYER_CORR_RGN_LBL)), (4, 0));

    // The corridor's own switches: only it is touched; LIST changes nothing.
    host.undo.clear();
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road SECTIONS=off REGIONS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Corridor Styles"]);
    assert_eq!((count(&host, LAYER_CORR_SECT), count(&host, LAYER_CORR_RGN)), (0, 0));
    assert!(reloaded(&p).corridor_styles().display.sections, "the project's switch is untouched");
    host.undo.clear();
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road LIST"));
    assert!(host.errors.is_empty() && host.undo.is_empty(), "{:?} {:?}", host.errors, host.undo);

    // The Drawn column still finds it: its lines are on the code's own
    // layer and C-CORR-FEAT.
    let styles = reloaded(&p).corridor_styles();
    let drawn = crate::drawn::drawn_corridors_styled(&mut crate::drawn::HostSource(&mut host), &p.corridors(), &styles).unwrap();
    assert_eq!(drawn, ["Main Road"]);

    // Back to the layer default: the lines on the old own layer are erased
    // with the rest, though the style no longer names that layer.
    with_config(&p, || super::super::corr_style(&mut host, "DEFAULT"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(count(&host, ETW_LAYER), 0);
    assert_eq!(count(&host, LAYER_CORR_FEAT), feat);
    assert_eq!(count(&host, LAYER_CORR_SECT), 0, "the corridor's own switches survive the project's DEFAULT");
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road DEFAULT"));
    assert_eq!((count(&host, LAYER_CORR_SECT), rgn_lines(&host)), (sect, 4));
    assert!(count(&host, LAYER_CORR_RGN_LBL) >= 2);

    // Refusals change nothing.
    let before = std::fs::read_to_string(p.dir.join(civil_engine::corridor_style::FILE_NAME)).unwrap();
    for (bad, why) in [("CODE=ETW COLOR=pink", "not a colour"), ("Nowhere REGIONS=off", "No corridor"), ("COLOR=red", "needs its code first")] {
        with_config(&p, || super::super::corr_style(&mut host, bad));
        assert_err(&mut host, why);
    }
    assert_eq!(std::fs::read_to_string(p.dir.join(civil_engine::corridor_style::FILE_NAME)).unwrap(), before);
}

#[test]
fn undraw_and_rename_reach_every_layer() {
    let (p, mut host) = styled_project("corrstyle-undraw");
    with_config(&p, || super::super::corr_style(&mut host, &format!("CODE=ETW LAYER={ETW_LAYER} Main_Road SECTIONS=off")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let n = tagged_everywhere(&mut host, &p, "Main Road");
    assert!(n > 0 && count(&host, ETW_LAYER) > 0);

    // A rename carries every entity and the corridor's own switches.
    with_config(&p, || super::super::corridor_rename(&mut host, "Main Road = Ring"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(tagged_everywhere(&mut host, &p, "Ring"), n);
    assert_eq!(tagged_everywhere(&mut host, &p, "Main Road"), 0);
    assert!(!reloaded(&p).corridor_styles().display_of("Ring").sections);

    // With its frequency lines off and every code hidden, the region
    // boundaries alone still read as drawn.
    with_config(&p, || super::super::corr_style(&mut host, "CODE=ETW VISIBLE=off CODE=EPS VISIBLE=off CODE=Origin VISIBLE=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let styles = reloaded(&p).corridor_styles();
    assert_eq!(count(&host, LAYER_CORR_FEAT) + count(&host, ETW_LAYER) + count(&host, LAYER_CORR_SECT), 0);
    let drawn = crate::drawn::drawn_corridors_styled(&mut crate::drawn::HostSource(&mut host), &p.corridors(), &styles).unwrap();
    assert_eq!(drawn, ["Ring"]);
    with_config(&p, || super::super::corr_style(&mut host, "CODE=ETW VISIBLE=on"));

    // Undraw erases all of it: feature lines on both layers, boundaries, labels.
    with_config(&p, || super::super::corr_undraw(&mut host, "Ring"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(tagged_everywhere(&mut host, &p, "Ring"), 0);
    for layer in [LAYER_CORR_FEAT, LAYER_CORR_SECT, LAYER_CORR_RGN, LAYER_CORR_RGN_LBL, ETW_LAYER] {
        assert_eq!(count(&host, layer), 0, "{layer}");
    }
    // Not drawn: a style change saves and redraws nothing.
    host.undo.clear();
    with_config(&p, || super::super::corr_style(&mut host, "CODE=ETW COLOR=3"));
    assert!(host.errors.is_empty() && host.undo.is_empty(), "{:?} {:?}", host.errors, host.undo);
    assert!(host.infos.last().unwrap().contains("redrew 0 corridors"));
    assert_eq!(reloaded(&p).corridor_styles().resolve("ETW").color, 3);
}

#[test]
fn the_dialog_lists_the_corridors_codes_and_dispatches_what_changed() {
    let (p, mut host) = styled_project("corrstyle-dialog");
    with_config(&p, || super::super::corr_style(&mut host, ""));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut d = host.dialog.take().expect("the corridor styles dialog");
    let def = d.modal_dialog().expect("the dialog is offered");
    let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| &r.controls).collect();
    // The only corridor is shown; its codes fill the table.
    assert!(controls.iter().any(|c| matches!(c, DialogControl::Choice { id, default_index: 1, .. } if id == "corridor")));
    let rows = controls
        .iter()
        .find_map(|c| match c {
            DialogControl::Table { id, headers, rows, .. } if id == "codes" => {
                assert_eq!(headers, &["Code", "Colour", "Layer", "Linetype", "Visible"]);
                Some(rows.clone())
            }
            _ => None,
        })
        .expect("the codes table");
    let etw = rows.iter().position(|r| r[0] == "ETW").expect("ETW is one of the corridor's codes");
    assert_eq!(rows[etw], ["ETW", "white", "C-CORR-FEAT", "continuous", "on"]);
    let submit = |rows: &[Vec<String>], extra: &[(&str, DialogValue)]| {
        let mut v: std::collections::HashMap<String, DialogValue> = [("codes".to_string(), DialogValue::Table(rows.to_vec()))].into_iter().collect();
        v.extend(extra.iter().map(|(k, x)| ((*k).to_string(), x.clone())));
        DialogResponse::Submitted(v)
    };
    // A bad colour keeps the dialog open with the row as typed.
    let mut bad = rows.clone();
    bad[etw][1] = "pink".into();
    assert!(matches!(d.on_dialog_response(submit(&bad, &[])), CommandStep::NeedPoint));
    assert!(d.prompt().contains("'pink' is not a colour"), "{}", d.prompt());
    // A changed row, a new row and a switch: only they are dispatched.
    let mut edited = rows.clone();
    edited[etw] = ["ETW", "Red", "", "DASHED", "on"].map(String::from).to_vec();
    edited.push(["Sub Grade CL", "", "", "", "off"].map(String::from).to_vec());
    match d.on_dialog_response(submit(&edited, &[("regionlabels", DialogValue::Bool(false))])) {
        CommandStep::Dispatch(line) => assert_eq!(line, "RD_CORRSTYLE Main_Road CODE=ETW COLOR=red LINETYPE=dashed CODE=Sub_Grade_CL VISIBLE=off REGIONLABELS=off"),
        _ => panic!("expected a dispatch"),
    }
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road CODE=ETW COLOR=red LINETYPE=dashed CODE=Sub_Grade_CL VISIBLE=off REGIONLABELS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let styles = reloaded(&p).corridor_styles();
    assert_eq!(styles.resolve("ETW").color, 1);
    assert!(!styles.resolve("Sub Grade CL").visible);
    assert!(!styles.display_of("Main Road").region_labels && styles.display.region_labels);

    // Opened again it shows the saved values; untouched it dispatches LIST.
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road"));
    let mut d = host.dialog.take().expect("the dialog");
    let def = d.modal_dialog().unwrap();
    let rows = def
        .rows
        .iter()
        .flat_map(|r| &r.controls)
        .find_map(|c| match c {
            DialogControl::Table { id, rows, .. } if id == "codes" => Some(rows.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(rows[etw], ["ETW", "red", "C-CORR-FEAT", "dashed", "on"]);
    match d.on_dialog_response(submit(&rows, &[("regionlabels", DialogValue::Bool(false))])) {
        CommandStep::Dispatch(line) => assert_eq!(line, "RD_CORRSTYLE Main_Road LIST"),
        _ => panic!("expected a dispatch"),
    }
    // Choosing the project refills the fields; only a second OK saves.
    with_config(&p, || super::super::corr_style(&mut host, "Main_Road"));
    let mut d = host.dialog.take().expect("the dialog");
    let choose = submit(&rows, &[("corridor", DialogValue::Choice { index: 0, text: String::new() })]);
    assert!(matches!(d.on_dialog_response(choose), CommandStep::NeedPoint));
    assert!(d.prompt().contains("the fields now show the project's style"), "{}", d.prompt());
}

/// The region boundary lines drawn (each also has a bar, each region a tint).
fn rgn_lines(host: &TestHost) -> usize {
    host.on_layer(LAYER_CORR_RGN).into_iter().filter(|e| matches!(e, EntityType::Line(_))).count()
}
