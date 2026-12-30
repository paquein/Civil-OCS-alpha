// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 49 (#2575): non-finite numbers reaching project files.
//!
//! `serde_json` writes a NaN as `null`, and a plain `f64` field then fails to
//! load, so one bad number made a whole surface or profile unreadable (the
//! old file already replaced). Every writer now refuses first, names the
//! object and keeps the old file. See `docs/speed-hunt.md`.

use super::profiles_hunt::{flat_surface, hunt_project};
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::alignment::data::AlignmentData;
use civil_engine::profile::{ProfileData, Pvi};

fn point(number: u32, n: f64) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: 2.0, elevation: Some(3.0), desc: String::new(), layer: None, ..serde_json::from_str(r#"{"number":1,"northing":0,"easting":0}"#).unwrap() }
}

#[test]
fn a_surface_with_a_nan_vertex_is_refused_and_the_old_file_kept() {
    let p = crate::project::tests::temp_project("nonfinite-surface");
    p.save_surface(&flat_surface("EG", 5.0)).unwrap();
    let path = p.core().surface_path("EG");
    let before = std::fs::read(&path).unwrap();
    let mut bad = flat_surface("EG", 6.0);
    bad.tin.vertices[1][2] = f64::NAN;
    let e = p.save_surface(&bad).unwrap_err();
    assert!(e.contains("surface 'EG'") && e.contains("not finite"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), before, "the old file is untouched");
    assert!(p.surface("EG").is_ok(), "and still loads");
}

#[test]
fn a_profile_with_an_infinite_pvi_is_refused_and_the_old_file_kept() {
    let p = hunt_project("nonfinite-profile", 400.0, false, 10.0);
    let good = ProfileData { name: "FG".into(), alignment: "Main Road".into(), pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 2.0)], ..Default::default() };
    p.save_profile(&good).unwrap();
    let before = std::fs::read(p.core().profile_path("Main Road", "FG")).unwrap();
    let mut bad = good.clone();
    bad.pvis[1].elevation = f64::INFINITY;
    let e = p.save_profile(&bad).unwrap_err();
    assert!(e.contains("profile 'FG'") && e.contains("pvis"), "{e}");
    assert_eq!(std::fs::read(p.core().profile_path("Main Road", "FG")).unwrap(), before);
}

#[test]
fn points_with_a_nan_coordinate_are_refused_and_points_json_kept() {
    let p = crate::project::tests::temp_project("nonfinite-points");
    let mut store = PointStore::default();
    store.points.push(point(1, 10.0));
    p.save_points(&store).unwrap();
    let before = std::fs::read(p.dir.join("points.json")).unwrap();
    store.points.push(point(2, f64::NAN));
    let e = p.save_points(&store).unwrap_err();
    assert!(e.contains("points.json") && e.contains("points"), "{e}");
    assert_eq!(std::fs::read(p.dir.join("points.json")).unwrap(), before);
    assert_eq!(p.points().unwrap().points.len(), 1);
}

#[test]
fn a_setting_with_a_nan_is_refused() {
    let p = crate::project::tests::temp_project("nonfinite-criteria");
    let e = p.save_criteria(&crate::project::ProfileCriteria { max_grade: Some(f64::NAN), rail: None }).unwrap_err();
    assert!(e.contains("criteria.json") && e.contains("maxGrade"), "{e}");
    assert!(!p.dir.join("criteria.json").exists());
}

#[test]
fn a_pi_table_with_a_nan_cell_is_refused_and_the_old_table_kept() {
    use civil_engine::alignment::build::Pi;
    let p = crate::project::tests::temp_project("nonfinite-pitable");
    let path = p.dir.join("pi.csv");
    let mut pi = Pi::new(civil_engine::Point::new(10.0, 20.0), None);
    civil_engine::pi_table::write(&path, &[(pi, 0.0)]).unwrap();
    let before = std::fs::read(&path).unwrap();
    pi.point.n = f64::NAN;
    let e = civil_engine::pi_table::write(&path, &[(pi, 0.0)]).unwrap_err();
    assert!(e.contains("not a finite number") && e.contains("line 2"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

fn bad_line(layer: &str) -> ocs_plugin_api::host::EntityType {
    crate::sview::line((f64::NAN, 0.0), (1.0, 1.0), layer)
}

#[test]
fn add_tagged_says_how_many_it_left_out_and_of_what() {
    use super::profiles_hunt::TestHost;
    let mut host = TestHost::new();
    let es = vec![crate::sview::line((0.0, 0.0), (1.0, 1.0), "C-TEST"), bad_line("C-TEST"), bad_line("C-TEST")];
    let n = crate::draw::add_tagged(&mut host, es, &crate::draw::Tag::alignment("Main Road"));
    assert_eq!(n, 1);
    assert_eq!(host.infos.len(), 1, "{:?}", host.infos);
    assert!(host.infos[0].contains("2 entities") && host.infos[0].contains("Main Road"), "{:?}", host.infos);
    // Nothing bad, nothing said.
    let mut host = TestHost::new();
    crate::draw::add_tagged(&mut host, vec![crate::sview::line((0.0, 0.0), (1.0, 1.0), "C-TEST")], &crate::draw::Tag::alignment("Main Road"));
    assert!(host.infos.is_empty());
}

#[test]
fn untagged_batches_leave_out_a_bad_entity_and_say_so() {
    use super::profiles_hunt::TestHost;
    let mut host = TestHost::new();
    let es = vec![crate::sview::line((0.0, 0.0), (1.0, 1.0), "C-TEST"), bad_line("C-TEST")];
    assert_eq!(crate::draw::add_finite(&mut host, es, "catchment outline"), 1);
    assert!(host.infos[0].contains("1 entity") && host.infos[0].contains("catchment outline"), "{:?}", host.infos);
}

#[test]
fn a_lines_file_with_a_nan_is_refused() {
    let lines = vec![civil_engine::view::PlanLine { points: vec![civil_engine::Point::new(f64::NAN, 1.0)], closed: false, layer: None }];
    #[derive(serde::Serialize)]
    struct File<'a> {
        lines: &'a [civil_engine::view::PlanLine],
    }
    let e = civil_engine::finite::json(&File { lines: &lines }, false, "the drawing lines").unwrap_err();
    assert!(e.contains("the drawing lines") && e.contains("lines"), "{e}");
}

#[test]
fn a_spiral_with_an_infinite_radius_is_saved_and_reads_back() {
    use civil_engine::alignment::data::{AlignmentData, ElementData, Rotation, SpiralData};
    let p = civil_engine::Point::new(0.0, 0.0);
    let spiral = SpiralData {
        name: None, desc: None, sta_start: None, spi_type: None, rot: Rotation::Cw,
        start: p, pi: civil_engine::Point::new(0.0, 50.0), end: civil_engine::Point::new(5.0, 99.0),
        length: 100.0, radius_start: f64::INFINITY, radius_end: 300.0,
        theta: None, total_x: None, total_y: None, tan_long: None, tan_short: None, dir_start: None, dir_end: None, constant: None, chord: None,
    };
    let data = AlignmentData { name: Some("S".into()), coord_geom: vec![ElementData::Spiral(spiral)], ..Default::default() };
    let text = civil_engine::finite::json(&data, true, "alignment 'S'").expect("INF is written as text, so it is allowed");
    assert!(text.contains("INF"));
    let back: AlignmentData = serde_json::from_str(&text).unwrap();
    assert_eq!(back, data);
}

// ---- Hunt 50 (#2580): damaged project files on read ----

#[test]
fn a_damaged_settings_file_is_kept_when_a_default_would_be_saved() {
    let p = crate::project::tests::temp_project("damaged-labels");
    let f = p.dir.join("desckeys.json");
    std::fs::write(&f, "[{\"keys\": nul").unwrap();
    let keys = p.desc_keys();
    let _ = keys;
    assert_eq!(std::fs::read_to_string(civil_engine::damaged::damaged_copy(&f)).unwrap(), "[{\"keys\": nul");
    assert!(civil_engine::damaged::take_warnings().iter().any(|w| w.contains("desckeys.json")));
}

#[test]
fn a_damaged_profile_views_file_is_kept_for_the_user() {
    let p = crate::project::tests::temp_project("damaged-views");
    let f = p.dir.join("profileviews.json");
    std::fs::write(&f, "[{\"name\": null").unwrap();
    assert!(p.profile_views().is_empty());
    assert!(civil_engine::damaged::damaged_copy(&f).exists());
}

#[test]
fn an_unreadable_points_file_is_an_error_not_an_empty_store() {
    let p = crate::project::tests::temp_project("damaged-points");
    // A folder where the file belongs: it exists but cannot be read.
    std::fs::create_dir_all(p.dir.join("points.json")).unwrap();
    let e = p.core().points().unwrap_err();
    assert!(e.contains("points.json"), "{e}");
}

#[test]
fn a_damaged_corridor_state_file_is_kept() {
    let d = civil_engine::test_support::TempDir::new("damaged-corr");
    let f = d.join("corridor-state").join("C1.json");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, "{\"name\":\"C1\",\"out_of_date\": ").unwrap();
    let s = civil_engine::corridor_state::read(d.path(), "C1");
    assert_eq!(s.name, "C1");
    assert!(civil_engine::damaged::damaged_copy(&f).exists());
}

// ---- Hunt 50 review (#2582): a save never silently replaces a damaged file ----

/// The file still holds `bad`, listings skip it, and a save over it keeps a
/// copy and says so.
fn assert_kept(f: &std::path::Path, bad: &str) {
    assert_eq!(std::fs::read_to_string(civil_engine::damaged::damaged_copy(f)).unwrap(), bad, "a copy of the damaged file is kept");
    let name = f.file_name().unwrap().to_str().unwrap().to_owned();
    assert!(civil_engine::damaged::take_warnings().iter().any(|w| w.contains(&name) && w.contains("damaged")), "a message names {name}");
}

#[test]
fn saving_an_alignment_over_a_damaged_file_keeps_it() {
    let p = hunt_project("damaged-save-align", 400.0, false, 10.0);
    let f = p.core().alignment_path("Main Road");
    // A wrong type: a name-only read would not see it.
    let bad = "{\"name\":\"Main Road\",\"staStart\":\"no\",\"coord_geom\":[]}";
    std::fs::write(&f, bad).unwrap();
    let data = AlignmentData { name: Some("Main Road".into()), ..Default::default() };
    p.save_alignment(&data).unwrap();
    assert_kept(&f, bad);
}

#[test]
fn saving_a_profile_over_a_damaged_file_keeps_it() {
    let p = hunt_project("damaged-save-prof", 400.0, false, 10.0);
    let f = p.core().profile_path("Main Road", "FG");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    let bad = "{\"name\":\"FG\",\"alignment\":\"Main Road\",\"pvis\":[{\"station\":null,\"elevation\":1}]}";
    std::fs::write(&f, bad).unwrap();
    let prof = ProfileData { name: "FG".into(), alignment: "Main Road".into(), pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 2.0)], ..Default::default() };
    p.save_profile(&prof).unwrap();
    assert_kept(&f, bad);
}

#[test]
fn saving_a_surface_over_a_damaged_file_keeps_it() {
    let p = crate::project::tests::temp_project("damaged-save-surf");
    p.save_surface(&flat_surface("EG", 5.0)).unwrap();
    let f = p.core().surface_path("EG");
    // The name is readable, the body is not: only a full parse sees it.
    let bad = "{\"name\":\"EG\",\"tin\":{\"vertices\":[[0,0,null]]}}";
    std::fs::write(&f, bad).unwrap();
    p.save_surface(&flat_surface("EG", 6.0)).unwrap();
    assert_kept(&f, bad);
    assert!(p.surface("EG").is_ok());
}

#[test]
fn a_damaged_file_does_not_hide_that_another_name_uses_it() {
    // The shared-file refusal still works for a good file of another name.
    let p = crate::project::tests::temp_project("damaged-shared");
    p.save_surface(&flat_surface("A/B", 5.0)).unwrap();
    assert!(p.save_surface(&flat_surface("A_B", 6.0)).is_err());
}

#[test]
fn a_dispatched_command_shows_the_damaged_file_message() {
    use ocs_plugin_api::host::BuiltinPlugin;
    let d = civil_engine::test_support::TempDir::new("damaged-dispatch");
    let f = d.join("x.json");
    std::fs::write(&f, "{").unwrap();
    let plugin = crate::CivilPlugin::new();
    let mut host = super::profiles_hunt::TestHost::new();
    // A message queued on this thread by the command's reads.
    let _: Option<Vec<f64>> = civil_engine::damaged::read(&f);
    plugin.dispatch(&mut host, "RD_HELLO");
    assert!(host.infos.iter().any(|m| m.contains("x.json") && m.contains("damaged")), "{:?}", host.infos);
    // And it is shown once.
    plugin.dispatch(&mut host, "RD_HELLO");
    assert_eq!(host.infos.iter().filter(|m| m.contains("x.json")).count(), 1);
}
