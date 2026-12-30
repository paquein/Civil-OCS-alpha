// SPDX-License-Identifier: GPL-3.0-or-later
//! Workflow polish batch 14, through the commands: a point style's colour
//! (U3), List Points and List Profiles as table dialogs (U4, A14), and the
//! closing line of Ground Profile from Surface made without a view (U6).

use super::profiles_hunt::*;
use super::*;
use civil_engine::points::{CogoPoint, DescKey, Marker, PointColor, PointGroup, PointStore, PointStyle, ALL_POINTS_GROUP};
use ocs_plugin_api::host::codec::types::Color;

fn run(p: &Project, f: fn(&mut dyn HostApi, &str), args: &str) -> TestHost {
    let mut host = TestHost::new();
    with_config(p, || f(&mut host, args));
    host
}

fn point(number: u32, desc: &str) -> CogoPoint {
    CogoPoint { number, name: None, northing: 10.0 * number as f64, easting: 5.0, elevation: Some(100.0), desc: desc.into(), layer: None }
}

/// "Main Road", the surface "EG", three points and the groups Edge (1, 2)
/// and All Points.
fn points_project(tag: &str) -> Project {
    let p = hunt_project(tag, 200.0, false, 10.0);
    let groups = vec![PointGroup { name: "Edge".into(), points: vec![1, 2], ..Default::default() }, PointGroup { name: ALL_POINTS_GROUP.into(), ..Default::default() }];
    p.save_points(&PointStore { points: vec![point(1, "EP"), point(2, "EP"), point(3, "TOPO")], groups, ..Default::default() }).unwrap();
    p
}

fn edge_color(p: &Project) -> Option<PointColor> {
    p.points().unwrap().group("Edge").and_then(|g| g.style.clone()).and_then(|s| s.color)
}

/// `COLOR=` takes a colour index, `r,g,b` or `BYLAYER`; `-` goes back to
/// the default; it is stored with the group's style and keeps the rest of
/// the style; a bad value changes nothing.
#[test]
fn point_style_color_is_typed_stored_and_reset() {
    let p = points_project("b14-style-color");
    let h = run(&p, super::point_style, "Edge MARKER=CIRCLE COLOR=3");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(h.infos.iter().any(|i| i.contains("colour 3")), "{:?}", h.infos);
    assert_eq!(edge_color(&p), Some(PointColor::Aci(3)));
    assert!(run(&p, super::point_style, "Edge COLOR=255,128,0").errors.is_empty());
    assert_eq!(edge_color(&p), Some(PointColor::Rgb(255, 128, 0)));
    let style = p.points().unwrap().group("Edge").unwrap().style.clone().unwrap();
    assert_eq!(style.marker, Some(Marker::Circle), "a key sets only what it names");
    for bad in ["Edge COLOR=0", "Edge COLOR=256,0,0", "Edge COLOR=1,2", "Edge COLOR=reddish"] {
        assert_err(&run(&p, super::point_style, bad), "a colour index 1 to 255, r,g,b (each 0 to 255), or BYLAYER");
        assert_eq!(edge_color(&p), Some(PointColor::Rgb(255, 128, 0)), "{bad}");
    }
    assert!(run(&p, super::point_style, "Edge COLOR=bylayer").errors.is_empty());
    assert_eq!(edge_color(&p), None);
    assert!(run(&p, super::point_style, "Edge COLOR=7").errors.is_empty());
    assert!(run(&p, super::point_style, "Edge COLOR=-").errors.is_empty());
    assert_eq!(edge_color(&p), None, "- goes back to the layer's colour");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// The group colour wins (user, 2026-12-01): a point on a layer of its
/// own is coloured with the rest, so the command has nothing to add about
/// such points.
#[test]
fn a_colour_reaches_points_on_their_own_layer_and_says_nothing_of_them() {
    let p = points_project("b14-style-color-own-layer");
    let mut store = p.points().unwrap();
    store.points[0].layer = Some("SURVEY".into());
    p.save_points(&store).unwrap();
    let h = run(&p, super::point_style, "Edge COLOR=3");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(!h.infos.iter().any(|i| i.contains("layer of") || i.contains("layer's colour")), "{:?}", h.infos);
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// The style's colour is the marker's and the labels' of every member,
/// whatever layer the point is on: a description key's layer or the
/// point's own moves the entities, not their colour.
#[test]
fn a_point_is_drawn_in_its_group_styles_color() {
    let colors = |pt: &CogoPoint, keys: &[DescKey], style: &PointStyle| -> Vec<Color> { crate::draw::cogo_point(pt, 1.0, 1.0, keys, Some(style)).iter().map(|e| e.common().color).collect() };
    let green = PointStyle { color: Some(PointColor::Aci(3)), ..Default::default() };
    let drawn = crate::draw::cogo_point(&point(1, "EP"), 1.0, 1.0, &[], Some(&green));
    assert!(drawn.iter().any(|e| matches!(e, EntityType::Text(_))) && drawn.iter().any(|e| matches!(e, EntityType::Line(_))), "a marker and labels");
    assert!(drawn.iter().all(|e| e.common().color == Color::Index(3)), "marker and labels");
    let orange = PointStyle { color: Some(PointColor::Rgb(255, 128, 0)), ..Default::default() };
    assert!(colors(&point(1, "EP"), &[], &orange).iter().all(|c| *c == Color::Rgb { r: 255, g: 128, b: 0 }));
    // No colour: as before the style had one.
    let plain = crate::draw::cogo_point(&point(1, "EP"), 1.0, 1.0, &[], None);
    assert_eq!(colors(&point(1, "EP"), &[], &PointStyle::default()), plain.iter().map(|e| e.common().color).collect::<Vec<_>>());
    assert!(plain.iter().all(|e| e.common().color != Color::Index(3)));
    // A key that only sets the marker leaves the colour to the style, and
    // so does a key with a layer, or a layer of the point's own: the
    // entities are on that layer, in the group's colour.
    let layer_of = |drawn: &[EntityType]| -> Vec<String> { drawn.iter().map(|e| e.common().layer.to_string()).collect() };
    let marker_key = [DescKey { code: "EP*".into(), marker: Some(Marker::Circle), ..Default::default() }];
    assert!(colors(&point(1, "EP"), &marker_key, &green).iter().all(|c| *c == Color::Index(3)));
    let layer_key = [DescKey { code: "EP*".into(), layer: Some("V-EP".into()), ..Default::default() }];
    let keyed = crate::draw::cogo_point(&point(1, "EP"), 1.0, 1.0, &layer_key, Some(&green));
    assert!(keyed.len() >= 3 && keyed.iter().all(|e| e.common().color == Color::Index(3)), "marker and labels on the key's layer");
    assert!(layer_of(&keyed).iter().all(|l| l == "V-EP"), "{:?}", layer_of(&keyed));
    let mut own = point(1, "EP");
    own.layer = Some("SURVEY".into());
    let drawn = crate::draw::cogo_point(&own, 1.0, 1.0, &[], Some(&green));
    assert!(drawn.len() >= 3 && drawn.iter().all(|e| e.common().color == Color::Index(3)), "the group colour wins over the point's own layer");
    assert!(layer_of(&drawn).iter().all(|l| l == "SURVEY"), "{:?}", layer_of(&drawn));
    // No colour in the style: such a point stays by layer.
    assert!(colors(&own, &[], &PointStyle::default()).iter().all(|c| *c != Color::Index(3)));
    assert_eq!(crate::draw::point_color_rgb(PointColor::Rgb(1, 2, 3)), Some([1, 2, 3]));
    assert_eq!(crate::draw::point_color_rgb(PointColor::Aci(1)), Some([255, 0, 0]), "the picker shows an index's colour");
}

/// List Points, bare: the table of every point opens, and the summary is
/// printed as before. `LIST` only prints.
#[test]
fn list_points_opens_the_table_and_list_only_prints() {
    let p = points_project("b14-list-points");
    let mut h = run(&p, super::point_list, "");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert!(h.infos.iter().any(|i| i.contains("3 points")), "{:?}", h.infos);
    assert_eq!(h.interactive, 1, "the table dialog");
    let def = h.started.pop().expect("the command").modal_dialog().expect("its dialog");
    assert_eq!(def.title, "List Points");
    let rows = def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c { ocs_plugin_api::dialog::DialogControl::Table { rows, .. } => Some(rows.clone()), _ => None }).expect("the table");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], ["1", "10.000", "5.000", "100.000", "EP", "Edge"]);
    assert_eq!(rows[2][5], "", "point 3 is in no group but the built-in one");
    let h = run(&p, super::point_list, "list");
    assert!(h.errors.is_empty() && h.interactive == 0, "{:?}", h.errors);
    assert!(h.infos.iter().any(|i| i.contains("3 points")));
    assert_err(&run(&p, super::point_list, "junk"), "takes no options but LIST");
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// List Profiles, bare: the profiles (and views) in a read-only table
/// dialog, printed too; an alignment or `*` only prints; a project with
/// none opens no empty dialog.
#[test]
fn list_profiles_opens_the_tables_and_a_name_only_prints() {
    use civil_engine::profile::{ProfileData, Pvi, Source};
    let p = hunt_project("b14-list-profiles", 200.0, false, 10.0);
    let h = run(&p, super::profile_list, "");
    assert!(h.errors.is_empty() && h.interactive == 0, "no profiles: nothing to show ({:?})", h.errors);
    p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main Road".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 5.0), Pvi::new(200.0, 7.0)], ..Default::default() }).unwrap();
    let mut h = run(&p, super::profile_list, "");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    assert_eq!(h.interactive, 1);
    let def = h.started.pop().unwrap().modal_dialog().unwrap();
    assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("List Profiles", "Close"));
    let tables: Vec<(Option<String>, Vec<Vec<String>>)> =
        def.rows.iter().flat_map(|r| &r.controls).filter_map(|c| match c { ocs_plugin_api::dialog::DialogControl::Table { label, rows, .. } => Some((label.clone(), rows.clone())), _ => None }).collect();
    assert_eq!(tables.len(), 1, "no views: the profiles' table alone");
    assert_eq!(tables[0].0.as_deref(), Some("Profiles"));
    assert_eq!(tables[0].1[0][..4], ["Main Road".to_string(), "FG".into(), "design".into(), "2".into()]);
    for typed in ["*", "main_road"] {
        let h = run(&p, super::profile_list, typed);
        assert!(h.errors.is_empty() && h.interactive == 0, "{typed}: {:?}", h.errors);
        assert!(h.infos.iter().any(|i| i.contains("1 profile.")), "{typed}: {:?}", h.infos);
    }
    let _ = std::fs::remove_dir_all(&p.dir);
}

/// U6: Ground Profile from Surface made from the dialog with the view tick
/// off (`VIEW=OFF`) says that no view was drawn and where one is made, so
/// a click with nothing waiting is not silent. Typed without it, and with
/// a view drawn, the line is not said.
#[test]
fn a_ground_profile_without_a_view_says_so() {
    let p = hunt_project("b14-profsurf-noview", 200.0, false, 10.0);
    let h = run(&p, super::profile_surf, "VIEW=OFF NAME=G1 Main Road");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let said = |h: &TestHost| h.infos.iter().any(|i| i.contains("no profile view drawn") && i.contains("Profile View"));
    assert!(said(&h), "{:?}", h.infos);
    assert!(!h.infos.iter().any(|i| i.contains("RD_PROFILEVIEW")), "the button's place, not the command: {:?}", h.infos);
    let h = run(&p, super::profile_surf, "NAME=G2 Main Road");
    assert!(h.errors.is_empty() && !said(&h), "typed without the word: as before ({:?})", h.infos);
    assert_err(&run(&p, super::profile_surf, "VIEW=MAYBE Main Road"), "VIEW=MAYBE: only VIEW=OFF is read");
    let _ = std::fs::remove_dir_all(&p.dir);
}
