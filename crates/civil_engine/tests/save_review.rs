// SPDX-License-Identifier: LGPL-2.1-or-later
//! The save review and apply rules for an alignment edited in the window:
//! what is re-sampled, what follows, and what is left alone.

use civil_engine::alignment::build::{self, Pi, Segment};
use civil_engine::alignment::{Alignment, AlignmentData, OffsetOf};
use civil_engine::corridor::CorridorData;
use civil_engine::profile::{ProfileData, ProfileLink, Pvi, Source, SuperimposeLink};
use civil_engine::project::Project;
use civil_engine::save_review::{
    apply, apply_profile, NamedOnAlignment, ProfileSaveReview, Resampled, SaveReview, SurfaceProfile,
};
use civil_engine::section::SampleLines;
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::Point;

mod common;

use common::temp;

/// A straight alignment from (northing, easting) `from` to `to`.
fn line(name: &str, from: (f64, f64), to: (f64, f64)) -> AlignmentData {
    let pis = vec![Pi::new(Point::new(from.0, from.1), None), Pi::new(Point::new(to.0, to.1), None)];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

/// Half-bulge of an arc turning `deg` degrees in total; its tangent turns
/// `deg / 2` from the chord at each end.
fn half_bulge(deg: f64) -> f64 {
    (deg.to_radians() / 4.0).tan()
}

/// Line, a 20° arc, line, a 40° arc, line. Both arcs are not tangent to
/// their lines, so the chain has four kinks: 10° at the 20° arc's joints and
/// 20° at the 40° arc's.
fn kinked(name: &str) -> AlignmentData {
    let segs = [
        Segment { start: Point::new(0.0, 0.0), end: Point::new(0.0, 100.0), bulge: 0.0 },
        Segment { start: Point::new(0.0, 100.0), end: Point::new(0.0, 200.0), bulge: -half_bulge(20.0) },
        Segment { start: Point::new(0.0, 200.0), end: Point::new(0.0, 300.0), bulge: 0.0 },
        Segment { start: Point::new(0.0, 300.0), end: Point::new(0.0, 400.0), bulge: -half_bulge(40.0) },
        Segment { start: Point::new(0.0, 400.0), end: Point::new(0.0, 500.0), bulge: 0.0 },
    ];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_segments(&segs).unwrap(), ..Default::default() }
}

/// The plane z = 100 + 0.02 × northing over the 0..200 m square, stored as
/// the surface `Ground`.
fn write_ground(p: &Project) {
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 100.0], [0.0, 200.0, 100.0], [200.0, 200.0, 104.0], [200.0, 0.0, 104.0]],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
    };
    let s = SurfaceData {
        name: "Ground".into(),
        desc: None,
        definition: Definition::Tin,
        style: SurfaceStyle::default(),
        edits: Vec::new(),
        boundaries: Vec::new(),
        base: None,
        tin,
    };
    let dir = p.dir.join("surface");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Ground.json"), serde_json::to_string(&s).unwrap()).unwrap();
}

fn design(name: &str, alignment: &str, pvis: &[(f64, f64)]) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Layout,
        pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(),
        ..Default::default()
    }
}

fn surface_profile(name: &str, alignment: &str, surface: &str, offset: f64, pvis: &[(f64, f64)]) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Surface { surface: surface.into(), offset },
        pvis: pvis.iter().map(|&(s, z)| Pvi::new(s, z)).collect(),
        ..Default::default()
    }
}

fn write_corridor(p: &Project, name: &str, alignment: &str) {
    let c = CorridorData {
        name: name.into(),
        alignment: alignment.into(),
        profile: "FG".into(),
        assembly: "Assembly".into(),
        surface: None,
        start: None,
        end: None,
        frequency: 10.0,
        targets: Vec::new(),
        elevation_targets: Vec::new(),
        regions: Vec::new(),
        slots: Default::default(),
        curve_frequency: None,
    };
    let dir = p.dir.join("corridor");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string(&c).unwrap()).unwrap();
}

fn write_sample_group(p: &Project, alignment: &str, name: &str) {
    let g = SampleLines::new(name, alignment);
    let dir = p.dir.join("samplelines").join(civil_engine::names::file_stem(alignment));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.json")), serde_json::to_string(&g).unwrap()).unwrap();
}

fn named(alignment: &str, name: &str) -> NamedOnAlignment {
    NamedOnAlignment { alignment: alignment.into(), name: name.into() }
}

/// A project with everything the review looks at: two alignments, offsets
/// of offsets, a surface EG profile and an offset profile following it, a
/// design profile and an offset of it, a superimposed profile, a corridor
/// and a sample group.
fn project(tag: &str) -> Project {
    let p = temp(tag);
    write_ground(&p);
    p.save_alignment(&line("Main", (10.0, 100.0), (190.0, 100.0))).unwrap();
    p.save_alignment(&line("Other", (10.0, 110.0), (190.0, 110.0))).unwrap();

    let mut off = line("Main Offset", (10.0, 105.0), (190.0, 105.0));
    off.offset_of = Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&off).unwrap();
    let mut deep = line("Main Offset Deeper", (10.0, 110.0), (190.0, 110.0));
    deep.offset_of = Some(OffsetOf { parent: "Main Offset".into(), offset: 5.0, ..Default::default() });
    p.save_alignment(&deep).unwrap();

    let mut eg = surface_profile("EG", "Main", "Ground", 0.0, &[(0.0, 0.0), (180.0, 0.0)]);
    eg.desc = Some("Existing ground".into());
    p.save_profile(&eg).unwrap();
    let mut up = design("EG Up", "Main", &[(0.0, 2.0), (180.0, 2.0)]);
    up.offset_of = Some(ProfileLink { parent: "EG".into(), dz: 2.0 });
    p.save_profile(&up).unwrap();
    p.save_profile(&design("FG", "Main", &[(0.0, 105.0), (180.0, 105.0)])).unwrap();
    let mut fg_dup = design("FG Dup", "Main", &[(0.0, 106.0), (180.0, 106.0)]);
    fg_dup.offset_of = Some(ProfileLink { parent: "FG".into(), dz: 1.0 });
    p.save_profile(&fg_dup).unwrap();

    p.save_profile(&design("BP", "Other", &[(0.0, 50.0), (180.0, 50.0)])).unwrap();
    let mut sup = design("EG on Other", "Other", &[]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "EG".into(), alignment: "Main".into() });
    p.write_profile(&sup).unwrap();

    write_corridor(&p, "Main Road", "Main");
    write_corridor(&p, "Other Road", "Other");
    write_sample_group(&p, "Main", "SL");
    write_sample_group(&p, "Other", "SL Other");
    p
}

#[test]
fn review_lists_what_changes_and_what_stays_without_writing() {
    let p = project("review");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let r = SaveReview::build(&p, "Main", &new).unwrap();

    // All lines: two lines at an angle are a PI, not a kink.
    assert!(r.kinks.is_empty(), "{:?}", r.kinks);
    assert_eq!(
        r.resample,
        vec![SurfaceProfile { alignment: "Main".into(), name: "EG".into(), surface: "Ground".into(), offset: 0.0 }]
    );
    assert!(r.missing_surfaces.is_empty());
    assert_eq!(r.offset_profiles, vec![named("Main", "EG Up")]);
    assert_eq!(
        r.superimposed.iter().map(|q| (q.alignment.as_str(), q.name.as_str())).collect::<Vec<_>>(),
        [("Other", "EG on Other")]
    );
    assert!(r.offset_alignments.contains(&"Main Offset".to_string()), "{:?}", r.offset_alignments);
    assert!(r.offset_alignments.contains(&"Main Offset Deeper".to_string()), "{:?}", r.offset_alignments);
    // An offset of a design profile changes nothing, so it is warned with
    // the design profiles.
    assert_eq!(r.design_profiles, vec![named("Main", "FG"), named("Main", "FG Dup")]);
    assert_eq!(r.corridors, vec![named("Main", "Main Road")]);
    assert_eq!(r.sample_lines, vec![named("Main", "SL")]);

    // Nothing was written: the stored Main is still 180 m, and EG still has
    // its stale elevations.
    let stored = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
    assert!((stored.length - 180.0).abs() < 1e-9);
    let eg = p.profiles("Main").into_iter().find(|q| q.name == "EG").unwrap();
    assert_eq!(eg.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [0.0, 0.0]);
}

#[test]
fn the_review_lists_kinks_with_their_joint_largest_first() {
    let p = temp("kinks");
    let d = kinked("Kinked");
    p.save_alignment(&d).unwrap();
    let r = SaveReview::build(&p, "Kinked", &d).unwrap();

    // Four joints: the 40° arc's two turns of 20° come before the 20° arc's
    // two turns of 10°, though the 10° joints come first along the chain.
    let angles: Vec<f64> = r.kinks.iter().map(|k| k.angle).collect();
    assert_eq!(angles.len(), 4, "{angles:?}");
    for (got, want) in angles.iter().zip([20.0, 20.0, 10.0, 10.0]) {
        assert!((got - want).abs() < 1e-9, "{angles:?}");
    }
    assert!(r.kinks.windows(2).all(|w| w[0].angle >= w[1].angle), "{angles:?}");

    // The joint is where the second element starts: the 40° arc's entry,
    // and the 20° arc's entry at station 100.
    let a = Alignment::new(&d).unwrap();
    assert!((r.kinks[0].station - a.elements[3].sta_start()).abs() < 1e-9, "{:?}", r.kinks[0]);
    assert!((r.kinks[0].angle - 20.0).abs() < 1e-9, "{:?}", r.kinks[0]);
    assert!((r.kinks[2].station - 100.0).abs() < 1e-9, "{:?}", r.kinks[2]);
    assert!(r.kinks[2].station < r.kinks[0].station, "the largest kink is later along the chain");
}

#[test]
fn apply_saves_and_resamples_the_ground() {
    let p = project("apply");
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let applied = apply(&p, "Main", &new).unwrap();

    assert!(applied.replaced);
    let stored = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
    assert!((stored.length - 120.0).abs() < 1e-9);

    // Re-sampled values: the plane is z = 100 + 0.02 N, and the alignment
    // runs north along E = 100 from N = 10 (station 0) to N = 130
    // (station 120). It crosses the TIN diagonal at N = 100 (station 90).
    let eg = p.profiles("Main").into_iter().find(|q| q.name == "EG").unwrap();
    let stations: Vec<f64> = eg.pvis.iter().map(|q| q.station).collect();
    assert_eq!(stations.len(), 3, "{stations:?}");
    for (got, want) in stations.iter().zip([0.0, 90.0, 120.0]) {
        assert!((got - want).abs() < 1e-9, "{stations:?}");
    }
    for q in &eg.pvis {
        assert!((q.elevation - (100.2 + 0.02 * q.station)).abs() < 1e-9, "{q:?}");
    }
    assert_eq!(eg.desc.as_deref(), Some("Existing ground"));
    assert_eq!(
        applied.resampled,
        vec![Resampled { alignment: "Main".into(), name: "EG".into(), surface: "Ground".into(), points: 3 }]
    );
    assert!(applied.skipped.is_empty(), "{:?}", applied.skipped);

    // The offset profile follows the re-sampled EG.
    let up = p.profiles("Main").into_iter().find(|q| q.name == "EG Up").unwrap();
    for (u, e) in up.pvis.iter().zip(&eg.pvis) {
        assert!((u.elevation - (e.elevation + 2.0)).abs() < 1e-9);
    }

    // The offset alignments follow the new geometry, and their own offsets.
    assert_eq!(applied.offsets.len(), 1);
    assert_eq!(applied.offsets[0].name, "Main Offset");
    let off = applied.offsets[0].result.as_ref().unwrap();
    assert!((Alignment::new(off).unwrap().length - 120.0).abs() < 1e-9);
    assert_eq!(applied.offsets[0].children.len(), 1);
    assert_eq!(applied.offsets[0].children[0].name, "Main Offset Deeper");
    assert!(applied.offsets[0].children[0].result.is_ok());

    // The superimposed profile is rebuilt from the re-sampled EG: its
    // elevations are the EG ones carried square to the other alignment.
    let sup = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    assert!(!sup.pvis.is_empty());
    for q in &sup.pvis {
        assert!((100.2 - 1e-6..=102.6 + 1e-6).contains(&q.elevation), "{q:?}");
    }

    // Design profiles, corridors and sample groups are left alone.
    let fg = p.profiles("Main").into_iter().find(|q| q.name == "FG").unwrap();
    assert_eq!(fg.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [105.0, 105.0]);
    assert!(p.dir.join("corridor/Main Road.json").is_file());
    // The corridor on it is marked out of date; the one on 'Other' is not.
    use civil_engine::corridor_state;
    let state = corridor_state::read(&p.dir, "Main Road");
    assert!(state.out_of_date.as_deref().is_some_and(|r| r.contains("Alignment 'Main'")), "{state:?}");
    assert!(state.rebuild_after_save, "the tick is untouched");
    assert_eq!(corridor_state::read(&p.dir, "Other Road").out_of_date, None);
}

#[test]
fn a_moving_offset_is_covered_by_the_review_and_the_save() {
    let p = project("offset-cover");
    p.save_profile(&surface_profile("Off EG", "Main Offset", "Ground", 0.0, &[(0.0, 0.0), (180.0, 0.0)])).unwrap();
    let mut up = design("Off EG Up", "Main Offset", &[(0.0, 2.0), (180.0, 2.0)]);
    up.offset_of = Some(ProfileLink { parent: "Off EG".into(), dz: 2.0 });
    p.save_profile(&up).unwrap();
    p.save_profile(&design("Off FG", "Main Offset", &[(0.0, 50.0), (180.0, 50.0)])).unwrap();
    let mut sup = design("Off EG on Other", "Other", &[]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "Off EG".into(), alignment: "Main Offset".into() });
    p.write_profile(&sup).unwrap();
    write_corridor(&p, "Offset Road", "Main Offset");
    write_sample_group(&p, "Main Offset", "SL Offset");

    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let r = SaveReview::build(&p, "Main", &new).unwrap();
    // The offset is rebuilt, so its ground profile is re-sampled too.
    assert_eq!(
        r.resample.iter().map(|q| (q.alignment.as_str(), q.name.as_str())).collect::<Vec<_>>(),
        [("Main", "EG"), ("Main Offset", "Off EG")]
    );
    assert!(r.offset_profiles.contains(&named("Main Offset", "Off EG Up")), "{:?}", r.offset_profiles);
    assert!(r.design_profiles.contains(&named("Main Offset", "Off FG")), "{:?}", r.design_profiles);
    assert!(r.corridors.contains(&named("Main Offset", "Offset Road")), "{:?}", r.corridors);
    assert!(r.sample_lines.contains(&named("Main Offset", "SL Offset")), "{:?}", r.sample_lines);
    assert!(r.superimposed.iter().any(|q| q.alignment == "Other" && q.name == "Off EG on Other"), "{:?}", r.superimposed);

    let applied = apply(&p, "Main", &new).unwrap();
    // The offset now runs at E = 105 from N = 10 to N = 130, so its EG
    // profile is re-sampled along the new geometry: stations 0, 95, 120.
    let off_eg = p.profiles("Main Offset").into_iter().find(|q| q.name == "Off EG").unwrap();
    let stations: Vec<f64> = off_eg.pvis.iter().map(|q| q.station).collect();
    assert_eq!(stations.len(), 3, "{stations:?}");
    for (got, want) in stations.iter().zip([0.0, 95.0, 120.0]) {
        assert!((got - want).abs() < 1e-9, "{stations:?}");
    }
    for q in &off_eg.pvis {
        assert!((q.elevation - (100.2 + 0.02 * q.station)).abs() < 1e-9, "{q:?}");
    }
    assert!(applied.resampled.iter().any(|q| q.alignment == "Main Offset" && q.name == "Off EG"), "{:?}", applied.resampled);
    // Its offset profile followed.
    let off_up = p.profiles("Main Offset").into_iter().find(|q| q.name == "Off EG Up").unwrap();
    for (u, e) in off_up.pvis.iter().zip(&off_eg.pvis) {
        assert!((u.elevation - (e.elevation + 2.0)).abs() < 1e-9);
    }
    // The superimposed profile is rebuilt from that EG along Other. The
    // source (Main Offset, now 120 m) ends exactly on one of Other's 5 m
    // samples, so its run must end there once, strictly increasing.
    let sup = p.profiles("Other").into_iter().find(|q| q.name == "Off EG on Other").unwrap();
    let stations: Vec<f64> = sup.pvis.iter().map(|q| q.station).collect();
    assert!(stations.windows(2).all(|w| w[1] - w[0] > 1e-6), "{stations:?}");
    assert_eq!(stations.iter().filter(|&&s| (s - 120.0).abs() < 1e-9).count(), 1, "{stations:?}");
}

#[test]
fn an_offset_of_a_superimposed_profile_updates() {
    let p = project("offset-of-superimposed");
    // A superimposed profile on the edited alignment, with an offset
    // profile following it: save_alignment rebuilds the first and follow
    // rebuilds the second.
    let mut sup = design("BP on Main", "Main", &[(0.0, 50.0), (180.0, 50.0)]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "BP".into(), alignment: "Other".into() });
    p.write_profile(&sup).unwrap();
    let mut up = design("BP Up", "Main", &[(0.0, 52.0), (180.0, 52.0)]);
    up.offset_of = Some(ProfileLink { parent: "BP on Main".into(), dz: 2.0 });
    p.save_profile(&up).unwrap();

    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let r = SaveReview::build(&p, "Main", &new).unwrap();
    assert!(r.superimposed.iter().any(|q| q.alignment == "Main" && q.name == "BP on Main"), "{:?}", r.superimposed);
    assert!(r.offset_profiles.contains(&named("Main", "BP Up")), "{:?}", r.offset_profiles);
    assert!(!r.design_profiles.contains(&named("Main", "BP Up")), "{:?}", r.design_profiles);

    apply(&p, "Main", &new).unwrap();
    let sup = p.profiles("Main").into_iter().find(|q| q.name == "BP on Main").unwrap();
    let up = p.profiles("Main").into_iter().find(|q| q.name == "BP Up").unwrap();
    assert!(!sup.pvis.is_empty());
    assert_eq!(up.pvis.len(), sup.pvis.len());
    for (u, s) in up.pvis.iter().zip(&sup.pvis) {
        assert!((u.elevation - (s.elevation + 2.0)).abs() < 1e-9, "{u:?} vs {s:?}");
    }
}

#[test]
fn superimposed_and_offset_chains_on_other_alignments_are_listed() {
    let p = project("chains");
    p.save_alignment(&line("Third", (10.0, 120.0), (190.0, 120.0))).unwrap();
    // C is superimposed on Other from EG on Main. D is superimposed on
    // Third from C, and both have an offset profile.
    let mut d = design("C on Third", "Third", &[]);
    d.superimposed_of = Some(SuperimposeLink { profile: "EG on Other".into(), alignment: "Other".into() });
    p.write_profile(&d).unwrap();
    let mut c_up = design("EG on Other Up", "Other", &[(0.0, 1.0), (180.0, 1.0)]);
    c_up.offset_of = Some(ProfileLink { parent: "EG on Other".into(), dz: 1.0 });
    p.save_profile(&c_up).unwrap();
    let mut d_up = design("C on Third Up", "Third", &[(0.0, 3.0), (180.0, 3.0)]);
    d_up.offset_of = Some(ProfileLink { parent: "C on Third".into(), dz: 3.0 });
    p.save_profile(&d_up).unwrap();

    let new = line("Main", (10.0, 100.0), (191.0, 100.0));
    let r = SaveReview::build(&p, "Main", &new).unwrap();
    for name in ["EG on Other", "C on Third"] {
        assert!(r.superimposed.iter().any(|q| q.name == name), "{name} missing: {:?}", r.superimposed);
    }
    assert!(r.offset_profiles.contains(&named("Other", "EG on Other Up")), "{:?}", r.offset_profiles);
    assert!(r.offset_profiles.contains(&named("Third", "C on Third Up")), "{:?}", r.offset_profiles);

    apply(&p, "Main", &new).unwrap();
    let c = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    let d = p.profiles("Third").into_iter().find(|q| q.name == "C on Third").unwrap();
    let c_up = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other Up").unwrap();
    let d_up = p.profiles("Third").into_iter().find(|q| q.name == "C on Third Up").unwrap();
    assert!(!c.pvis.is_empty(), "C wasn't rebuilt: {c:?}");
    assert!(!d.pvis.is_empty(), "D wasn't rebuilt: {d:?}");
    assert_eq!(c_up.pvis.len(), c.pvis.len());
    for (u, s) in c_up.pvis.iter().zip(&c.pvis) {
        assert!((u.elevation - (s.elevation + 1.0)).abs() < 1e-9);
    }
    assert_eq!(d_up.pvis.len(), d.pvis.len());
    for (u, s) in d_up.pvis.iter().zip(&d.pvis) {
        assert!((u.elevation - (s.elevation + 3.0)).abs() < 1e-9);
    }
}

#[test]
fn new_name_must_be_the_same_alignment_ignoring_case() {
    let p = project("names");
    let e = SaveReview::build(&p, "Main", &line("Other", (10.0, 100.0), (130.0, 100.0))).unwrap_err();
    assert!(e.contains("'Other'") && e.contains("'Main'"), "{e}");

    // A case-only difference is the same alignment, and the save keeps the
    // stored spelling, so no second file is written.
    let case = line("MAIN", (10.0, 100.0), (130.0, 100.0));
    assert!(SaveReview::build(&p, "Main", &case).is_ok());
    apply(&p, "Main", &case).unwrap();
    assert_eq!(p.alignment("Main").unwrap().name.as_deref(), Some("Main"));
    assert!(!p.dir.join("align/MAIN.json").exists());
}

#[test]
fn a_missing_surface_is_reported_and_does_not_stop_the_save() {
    let p = project("missing");
    p.write_profile(&surface_profile("Old EG", "Main", "Gone", 0.0, &[(0.0, 1.0), (180.0, 1.0)])).unwrap();
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));

    let r = SaveReview::build(&p, "Main", &new).unwrap();
    assert!(r.resample.iter().all(|q| q.name != "Old EG"));
    assert_eq!(
        r.missing_surfaces,
        vec![SurfaceProfile { alignment: "Main".into(), name: "Old EG".into(), surface: "Gone".into(), offset: 0.0 }]
    );

    let applied = apply(&p, "Main", &new).unwrap();
    assert!(applied.replaced);
    assert!((Alignment::new(&p.alignment("Main").unwrap()).unwrap().length - 120.0).abs() < 1e-9);
    let old = p.profiles("Main").into_iter().find(|q| q.name == "Old EG").unwrap();
    assert_eq!(old.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [1.0, 1.0]);
    let skipped = applied.skipped.iter().find(|q| q.name == "Old EG").expect("reported");
    assert!(skipped.reason.contains("Gone"), "{}", skipped.reason);
    // Ground still re-sampled.
    assert!(applied.resampled.iter().any(|q| q.name == "EG"));
}

#[test]
fn an_alignment_off_the_surface_leaves_the_ground_profile_alone() {
    let p = project("off-surface");
    let new = line("Main", (1000.0, 1000.0), (1100.0, 1000.0));
    let applied = apply(&p, "Main", &new).unwrap();
    assert!(applied.replaced);
    assert!(applied.resampled.is_empty());
    let skipped = applied.skipped.iter().find(|q| q.name == "EG").expect("reported");
    assert!(skipped.reason.contains("does not cross"), "{}", skipped.reason);
    let eg = p.profiles("Main").into_iter().find(|q| q.name == "EG").unwrap();
    assert_eq!(eg.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [0.0, 0.0]);
}

#[test]
fn review_leaves_out_an_offset_that_will_not_rebuild() {
    let p = temp("bad-offset");
    p.save_alignment(&line("Main", (10.0, 100.0), (190.0, 100.0))).unwrap();
    let mut off = line("Off", (10.0, 103.0), (190.0, 103.0));
    off.offset_of = Some(OffsetOf { end: Some(250.0), ..OffsetOf { parent: "Main".into(), offset: 3.0, ..Default::default() } });
    p.save_alignment(&off).unwrap();
    // Its ground profile would go stale if the offset moved; it won't.
    p.save_profile(&surface_profile("Off EG", "Off", "Ground", 0.0, &[(0.0, 5.0), (180.0, 5.0)])).unwrap();

    // The preview lists only what rebuilds; the save reports the failure.
    let new = line("Main", (10.0, 100.0), (130.0, 100.0));
    let r = SaveReview::build(&p, "Main", &new).unwrap();
    assert!(r.offset_alignments.is_empty(), "{:?}", r.offset_alignments);
    assert!(r.resample.iter().all(|q| q.alignment != "Off"), "{:?}", r.resample);
    let applied = apply(&p, "Main", &new).unwrap();
    let bad = applied.offsets.iter().find(|c| c.name == "Off").unwrap();
    assert!(bad.result.as_ref().unwrap_err().contains("runs off the parent"), "{:?}", bad.result);
    assert!(applied.resampled.iter().all(|q| q.alignment != "Off"), "{:?}", applied.resampled);
    let eg = p.profiles("Off").into_iter().find(|q| q.name == "Off EG").unwrap();
    assert_eq!(eg.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [5.0, 5.0]);
}

#[test]
fn profile_review_lists_what_follows_and_what_stays_without_writing() {
    let p = project("profile-review");
    let fg = design("FG", "Main", &[(0.0, 108.0), (180.0, 108.0)]);
    let r = ProfileSaveReview::build(&p, &fg).unwrap();

    // Its offset profile follows it; nothing is superimposed from it. The
    // corridor and sample group on its alignment are left alone; 'Other
    // Road' names a profile 'FG' of another alignment, so it is not listed.
    assert_eq!(r.offset_profiles, vec![named("Main", "FG Dup")]);
    assert!(r.superimposed.is_empty());
    assert_eq!(r.corridors, vec![named("Main", "Main Road")]);
    assert_eq!(r.sample_lines, vec![named("Main", "SL")]);

    // Nothing was written: FG and its offset profile keep their elevations.
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG").unwrap();
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [105.0, 105.0]);
    let dup = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert_eq!(dup.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [106.0, 106.0]);
}

#[test]
fn a_profile_nothing_uses_lists_nothing() {
    let p = project("profile-free");
    p.save_alignment(&line("Quiet", (10.0, 300.0), (190.0, 300.0))).unwrap();
    p.save_profile(&design("Free", "Quiet", &[(0.0, 10.0), (180.0, 10.0)])).unwrap();

    let r = ProfileSaveReview::build(&p, &design("Free", "Quiet", &[(0.0, 12.0), (180.0, 12.0)])).unwrap();
    assert!(r.offset_profiles.is_empty());
    assert!(r.superimposed.is_empty());
    assert!(r.corridors.is_empty());
    assert!(r.sample_lines.is_empty());
}

#[test]
fn a_refused_profile_save_writes_nothing() {
    let p = project("profile-refused");

    // An alignment the project doesn't have is refused, not created.
    let ghost = design("Ghost", "Nowhere", &[(0.0, 1.0), (10.0, 1.0)]);
    let e = ProfileSaveReview::build(&p, &ghost).unwrap_err();
    assert!(e.contains("not in the project"), "{e}");
    assert!(apply_profile(&p, &ghost).is_err());
    assert!(!p.dir.join("profile/Nowhere/Ghost.json").exists());

    // A profile that doesn't build is refused, and a stored one keeps its
    // old PVIs.
    let mut bad = design("Bad", "Main", &[(0.0, 1.0), (10.0, 1.0)]);
    p.save_profile(&bad).unwrap();
    bad.pvis = vec![Pvi::new(0.0, 9.0)];
    let e = apply_profile(&p, &bad).unwrap_err();
    assert!(e.contains("at least 2 PVIs"), "{e}");
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "Bad").unwrap();
    assert_eq!(stored.pvis.len(), 2);
    assert_eq!(stored.pvis[0].elevation, 1.0);
}

#[test]
fn apply_profile_saves_and_rebuilds_what_follows() {
    let p = project("profile-apply");
    let applied = apply_profile(&p, &design("FG", "Main", &[(0.0, 108.0), (180.0, 108.0)])).unwrap();
    assert!(applied.replaced);
    assert_eq!(applied.review.offset_profiles, vec![named("Main", "FG Dup")]);
    assert_eq!(applied.review.corridors, vec![named("Main", "Main Road")]);
    assert_eq!(applied.review.sample_lines, vec![named("Main", "SL")]);

    let fg = p.profiles("Main").into_iter().find(|q| q.name == "FG").unwrap();
    assert_eq!(fg.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [108.0, 108.0]);
    // Its offset profile follows it, dz 1.
    let dup = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert_eq!(dup.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [109.0, 109.0]);

    // Corridors and sample line groups are left as they are.
    assert!(p.dir.join("corridor/Main Road.json").is_file());
    assert!(p.dir.join("samplelines/Main/SL.json").is_file());
    // The corridor that uses the profile is marked out of date.
    let state = civil_engine::corridor_state::read(&p.dir, "Main Road");
    assert!(state.out_of_date.as_deref().is_some_and(|r| r.contains("Profile 'FG' on 'Main'")), "{state:?}");
    assert_eq!(civil_engine::corridor_state::read(&p.dir, "Other Road").out_of_date, None);
}

#[test]
fn an_edited_offset_profile_is_detached_and_a_parent_save_leaves_it_alone() {
    let p = project("profile-detach-offset");
    // FG Dup follows FG, dz 1. Its PVIs are edited in the window.
    let mut dup = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    dup.pvis = vec![Pvi::new(0.0, 200.0), Pvi::new(180.0, 200.0)];
    let link = ProfileLink { parent: "FG".into(), dz: 1.0 };

    // The review shows the link the save drops, before Save.
    let r = ProfileSaveReview::build(&p, &dup).unwrap();
    assert_eq!(r.detached.offset_of, Some(link.clone()));
    assert_eq!(r.detached.superimposed_of, None);
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert_eq!(stored.offset_of, Some(link.clone()));

    let applied = apply_profile(&p, &dup).unwrap();
    assert_eq!(applied.detached.offset_of, Some(link));
    assert_eq!(applied.detached.superimposed_of, None);

    // Saved as a profile of its own, with the edit and no link.
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert_eq!(stored.offset_of, None);
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [200.0, 200.0]);

    // Saving the parent again no longer rebuilds it over the edit.
    apply_profile(&p, &design("FG", "Main", &[(0.0, 120.0), (180.0, 120.0)])).unwrap();
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Dup").unwrap();
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [200.0, 200.0]);
}

#[test]
fn an_edited_superimposed_profile_is_detached_and_a_source_save_leaves_it_alone() {
    let p = project("profile-detach-super");
    // EG on Other is carried from EG of Main. Its PVIs are edited.
    let mut sup = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    sup.pvis = vec![Pvi::new(0.0, 77.0), Pvi::new(180.0, 77.0)];
    let link = SuperimposeLink { profile: "EG".into(), alignment: "Main".into() };

    let r = ProfileSaveReview::build(&p, &sup).unwrap();
    assert_eq!(r.detached.superimposed_of, Some(link.clone()));
    assert_eq!(r.detached.offset_of, None);

    let applied = apply_profile(&p, &sup).unwrap();
    assert_eq!(applied.detached.superimposed_of, Some(link));

    let stored = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    assert_eq!(stored.superimposed_of, None);
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [77.0, 77.0]);

    // Saving the source again (a surface profile saves through the layout
    // tools' path) no longer rebuilds it over the edit.
    let eg = surface_profile("EG", "Main", "Ground", 0.0, &[(0.0, 30.0), (180.0, 30.0)]);
    p.save_profile(&eg).unwrap();
    let stored = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [77.0, 77.0]);
}

#[test]
fn a_surface_profile_is_refused_and_nothing_is_written() {
    let p = project("profile-surface-refused");
    let eg = surface_profile("EG", "Main", "Ground", 0.0, &[(0.0, 44.0), (180.0, 44.0)]);

    let e = ProfileSaveReview::build(&p, &eg).unwrap_err();
    assert!(e.contains("surface profile"), "{e}");
    let e = apply_profile(&p, &eg).unwrap_err();
    assert!(e.contains("surface profile"), "{e}");

    // EG, its offset profile and the profile superimposed from it are as
    // they were.
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "EG").unwrap();
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [0.0, 0.0]);
    let up = p.profiles("Main").into_iter().find(|q| q.name == "EG Up").unwrap();
    assert_eq!(up.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [2.0, 2.0]);
    let sup = p.profiles("Other").into_iter().find(|q| q.name == "EG on Other").unwrap();
    assert_eq!(sup.superimposed_of, Some(SuperimposeLink { profile: "EG".into(), alignment: "Main".into() }));
}

#[test]
fn apply_profile_rebuilds_superimposed_profiles_from_a_design_profile() {
    let p = project("profile-super-design");
    // A design profile carries over to Other, as EG does for the review.
    let mut sup = design("FG on Other", "Other", &[]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "FG".into(), alignment: "Main".into() });
    p.write_profile(&sup).unwrap();

    let applied = apply_profile(&p, &design("FG", "Main", &[(0.0, 120.0), (180.0, 120.0)])).unwrap();
    assert_eq!(
        applied.review.superimposed.iter().map(|q| (q.alignment.as_str(), q.name.as_str())).collect::<Vec<_>>(),
        [("Other", "FG on Other")]
    );
    // Carried square to Other, 5 m samples from 0 to 180: 37 points, flat 120.
    let stored = p.profiles("Other").into_iter().find(|q| q.name == "FG on Other").unwrap();
    assert_eq!(stored.pvis.len(), 37);
    assert!(stored.pvis.iter().all(|q| (q.elevation - 120.0).abs() < 1e-9));
}
