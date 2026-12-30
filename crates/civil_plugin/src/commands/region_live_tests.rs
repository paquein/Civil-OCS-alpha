// SPDX-License-Identifier: GPL-3.0-or-later
//! The composer's selected region highlighted at the corridor's real width
//! (`crate::region_live_watch`), on a synthetic copy of the case the user
//! reported (2026-11-20): an alignment from station 100990.007, an offset
//! target to a second alignment that widens the corridor to about 10 m,
//! and regions of about 290 m and 28.8 m. The live file carries a
//! preview's width (0.5 m and 3.75 m), which is what the highlight showed
//! before: the wrong place, and nothing the user could read.

use std::time::{Duration, Instant};

use super::*;
use crate::region_live_watch::tests::Drawing;
use crate::region_live_watch::{built_reach, RegionWatch, FILL_TRANSPARENCY, LAYER_CORR_LIVE, OUTLINE_WIDTH};
use civil_engine::region_live::{remove_region, write_region, LiveRegion};
use ocs_plugin_api::host::codec::types::Transparency;

const START: f64 = 100_990.007;
const LENGTH: f64 = 318.813;
/// Where the short region starts.
const SPLIT: f64 = 101_280.0;
const END: f64 = 101_308.82;

/// "Main Road" north from (0, 0) for 318.813 m, starting at 100990.007,
/// with "Edge" 4 m to its right at the start and 10 m at the end; a
/// corridor of two regions on a 3.5 m lane each side whose right edge
/// follows Edge, built and drawn.
fn widened(tag: &str) -> (Project, TestHost) {
    let p = crate::project::tests::temp_project(tag);
    let line = |name: &str, from: Point, to: Point| AlignmentData {
        name: Some(name.into()),
        sta_start: Some(START),
        coord_geom: from_pis(&[Pi::new(from, None), Pi::new(to, None)]).unwrap(),
        ..Default::default()
    };
    p.save_alignment(&line("Main Road", Point::new(0.0, 0.0), Point::new(LENGTH, 0.0))).unwrap();
    p.save_alignment(&line("Edge", Point::new(0.0, 4.0), Point::new(LENGTH, 10.0))).unwrap();
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "Main Road".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(START - 100.0, 100.0), Pvi::new(END + 100.0, 100.0)],
        ..Default::default()
    })
    .unwrap();
    save_assembly(&p, "Road", 3.5, 0.0, 0.0, None);
    let mut host = TestHost::new();
    with_config(&p, || super::super::corridor(&mut host, &format!("PROFILE=FG ASSEMBLY=Road FREQ=10 TARGET=ETW_R:Edge REGION={START}:{SPLIT}:Road REGION={SPLIT}:{END}:Road Main Road")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    (p, host)
}

/// The composer's file for the stretch `start` to `end`, at a preview's width.
fn live(start: f64, end: f64, color: [u8; 3]) -> LiveRegion {
    LiveRegion { corridor: "Main Road".into(), alignment: "Main Road".into(), number: 1, assembly: "Road".into(), start, end, left: 0.5, right: 3.75, color, pid: std::process::id(), time_ms: 0 }
}

/// How far east Edge is at northing `n`.
fn edge_at(n: f64) -> f64 {
    4.0 + 6.0 * n / LENGTH
}

/// The outline's vertices (easting, northing).
fn ring(d: &Drawing) -> Vec<(f64, f64)> {
    d.outline().expect("one outline").vertices.iter().map(|v| (v.location.x, v.location.y)).collect()
}

#[test]
fn the_built_corridor_reaches_its_target_at_every_station() {
    let (p, _host) = widened("region-live-reach");
    let reach = built_reach(&p, "main road").expect("built");
    assert!(reach.len() > 30, "a section every 10 m: {}", reach.len());
    // Internal stations from the alignment's start; 3.5 m left throughout,
    // the right edge on the target.
    assert!((reach[0].0 - START).abs() < 1e-6 && (reach[reach.len() - 1].0 - END).abs() < 1e-6, "{:?} {:?}", reach.first(), reach.last());
    for r in &reach {
        assert!((r.1 - 3.5).abs() < 1e-6, "{r:?}");
        assert!((r.2 - edge_at(r.0 - START)).abs() < 1e-3, "{r:?}");
    }
    assert!(built_reach(&p, "Nowhere").is_none());
}

#[test]
fn the_selected_region_is_highlighted_at_the_built_width_and_the_build_is_kept() {
    let (p, host) = widened("region-live-watch");
    let dir = p.dir.as_path();
    let d = Drawing::default();
    let mut w = RegionWatch::default();
    w.follow(1);
    let t0 = Instant::now();
    let me = std::process::id();

    // The 28.8 m region selected in the composer.
    write_region(dir, &live(SPLIT, END, [214, 112, 20])).unwrap();
    w.tick(&d, Some(dir), t0).unwrap();
    assert!(d.shows_one(), "a fill and an outline: {:?}", d.on_layer().len());
    let short = ring(&d);
    let (lo, hi) = (SPLIT - START, END - START);
    assert!(short.iter().all(|v| v.1 > lo - 1e-6 && v.1 < hi + 1e-6), "only this region's stretch: {short:?}");
    // Left: the lane's 3.5 m, not the preview's 0.5. Right: the target,
    // 9.46 m running out to 10, not the preview's 3.75.
    for v in &short {
        let want = if v.0 < 0.0 { -3.5 } else { edge_at(v.1) };
        assert!((v.0 - want).abs() < 1e-3, "{v:?}, wanted {want}");
    }
    let widest = short.iter().map(|v| v.0).fold(f64::MIN, f64::max);
    assert!(widest > 9.99 && widest < 10.01, "about 10 m at the far end: {widest}");
    // The fill: the region's colour, solid, see-through but there.
    let fill = d.hatch().expect("one fill");
    assert!(fill.is_solid && fill.is_associative);
    assert_eq!(fill.common.transparency, Transparency::from_percent(FILL_TRANSPARENCY / 100.0));
    assert!(FILL_TRANSPARENCY >= 20.0 && FILL_TRANSPARENCY <= 70.0, "translucent");
    assert_ne!(fill.common.transparency, Transparency::from_percent(1.0), "a percent handed over as a fraction is invisible");
    assert_ne!(fill.common.transparency, Transparency::from_percent(FILL_TRANSPARENCY), "which is what 45 would be");
    let outline = d.outline().unwrap();
    assert_eq!(outline.constant_width, OUTLINE_WIDTH);
    assert_eq!(outline.common.color, fill.common.color);
    assert_eq!(fill.common.layer, LAYER_CORR_LIVE);
    // More opaque than the corridor's own region tints under it.
    let tints: Vec<_> = host.on_layer(crate::corrstyle::LAYER_CORR_RGN).into_iter().filter(|e| crate::objsel::is_region_tint(e)).collect();
    assert_eq!(tints.len(), 2, "the drawn corridor has a tint per region");
    assert!(FILL_TRANSPARENCY < crate::corrstyle::REGION_TINT_TRANSPARENCY);

    // The 290 m region selected: the same two entities, reshaped, and the
    // corridor is not built again.
    assert_eq!(w.builds(), 1);
    let handles: Vec<_> = d.on_layer().iter().map(|e| e.common().handle).collect();
    write_region(dir, &live(START, SPLIT, [46, 134, 222])).unwrap();
    w.tick(&d, Some(dir), t0 + Duration::from_millis(100)).unwrap();
    assert_eq!(w.builds(), 1, "another region of the same corridor: no new build");
    assert_eq!(d.on_layer().iter().map(|e| e.common().handle).collect::<Vec<_>>(), handles, "updated in place");
    let long = ring(&d);
    assert!(long.iter().all(|v| v.1 > -1e-6 && v.1 < lo + 1e-6), "{long:?}");
    for v in &long {
        let want = if v.0 < 0.0 { -3.5 } else { edge_at(v.1) };
        assert!((v.0 - want).abs() < 1e-3, "{v:?}, wanted {want}");
    }
    // Still within the second: the files are not even looked at.
    w.tick(&d, Some(dir), t0 + Duration::from_millis(900)).unwrap();
    assert_eq!(w.builds(), 1);
    // Later, with nothing changed: checked, and kept.
    w.tick(&d, Some(dir), t0 + Duration::from_secs(2)).unwrap();
    assert_eq!(w.builds(), 1, "unchanged files keep the build");

    // The corridor loses its target (saved from the composer): built again,
    // and the highlight follows to the lane's 3.5 m.
    let mut c = p.corridors().into_iter().find(|c| c.name == "Main Road").unwrap();
    c.targets.clear();
    p.save_corridor(&c).unwrap();
    w.tick(&d, Some(dir), t0 + Duration::from_secs(4)).unwrap();
    assert_eq!(w.builds(), 2, "a changed project file: built again");
    assert!(ring(&d).iter().all(|v| (v.0.abs() - 3.5).abs() < 1e-3), "{:?}", ring(&d));

    // A corridor that cannot be built (it names a profile the project does
    // not have) is shown at the live file's constant width, not left out.
    c.profile = "Gone".into();
    p.save_corridor(&c).unwrap();
    w.tick(&d, Some(dir), t0 + Duration::from_secs(6)).unwrap();
    assert!(d.shows_one());
    assert!(ring(&d).iter().all(|v| (v.0 + 0.5).abs() < 1e-9 || (v.0 - 3.75).abs() < 1e-9), "{:?}", ring(&d));

    // The composer closes: both go, and nothing went through undo.
    remove_region(dir, me);
    w.tick(&d, Some(dir), t0 + Duration::from_secs(7)).unwrap();
    assert!(d.on_layer().is_empty());
    d.no_undo();
}

/// Review 2026-11-21: the composer's file follows its edits, saved or not.
/// With another baseline picked there and not saved yet, the stored
/// corridor is still built along the old one: its widths belong to that
/// alignment and must not be drawn along the new one.
#[test]
fn an_unsaved_baseline_change_is_not_drawn_with_the_old_baselines_widths() {
    let (p, _host) = widened("region-live-baseline");
    let dir = p.dir.as_path();
    let d = Drawing::default();
    let mut w = RegionWatch::default();
    w.follow(1);
    // "Edge" runs 4 m east of Main Road at the start, 10 m at the end.
    write_region(dir, &LiveRegion { alignment: "Edge".into(), ..live(START, SPLIT, [46, 134, 222]) }).unwrap();
    w.tick(&d, Some(dir), Instant::now()).unwrap();
    assert!(d.shows_one());
    // The live file's own width each side of Edge (0.5 m and 3.75 m), not
    // the stored corridor's 3.5 m and 4 to 10 m measured off Main Road.
    // The ring starts up the left edge and ends back down the right one.
    let ring = ring(&d);
    let (west, east) = (ring[0].0, ring[ring.len() - 1].0);
    assert!((west - 3.5).abs() < 0.01 && (east - 7.75).abs() < 0.01, "from {west} to {east} at the start");
}
