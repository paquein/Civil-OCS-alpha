// SPDX-License-Identifier: LGPL-2.1-or-later
//! The project save rules the plugin commands and the editor window share:
//! applying a PI table, rebuilding offsets, unlinking an edited offset, and
//! the profile follow/superimpose updates.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::{Alignment, AlignmentData, OffsetOf};
use civil_engine::pi_table as pitable;
use civil_engine::profile::{ProfileData, ProfileLink, Pvi, Source, SuperimposeLink};
use civil_engine::Point;

mod common;

use common::temp;

/// A straight alignment east from (0, 0) with a PI every 50 m.
fn line(name: &str, pisis: &[(f64, f64)]) -> AlignmentData {
    let pis: Vec<Pi> = pisis.iter().map(|&(n, e)| Pi::new(Point::new(n, e), None)).collect();
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

fn three(name: &str) -> AlignmentData {
    line(name, &[(0.0, 0.0), (50.0, 0.0), (100.0, 0.0)])
}

fn offset_of(parent: &str, offset: f64) -> OffsetOf {
    OffsetOf { parent: parent.into(), offset, ..Default::default() }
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

/// A compound pair (two curves meeting with no tangent between) with long
/// leads, as its stored data and alignment.
fn compound_pair() -> (AlignmentData, Alignment) {
    let deg = |x: f64| x.to_radians();
    let (d1, d2, r1, r2) = (deg(30.0), deg(25.0), 200.0, 300.0);
    let pi1 = Point::new(1000.0, 500.0);
    let t1 = r1 * (d1.abs() / 2.0).tan();
    let t2 = r2 * (d2.abs() / 2.0).tan();
    let pi2 = pi1.polar(d1, t1 + t2);
    let pis = vec![
        Pi::new(pi1.polar(std::f64::consts::PI, t1 + 2000.0), None),
        Pi::new(pi1, Some(r1)),
        Pi::new(pi2, Some(r2)),
        Pi::new(pi2.polar(d1 + d2, t2 + 2000.0), None),
    ];
    let data = AlignmentData { name: Some("Pair".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    (data, a)
}

#[test]
fn a_pi_table_with_two_curves_at_one_pi_is_applied_and_kept() {
    let p = temp("pair");
    let (data, a) = compound_pair();
    p.save_alignment(&data).unwrap();
    // The table of the two-curve chain is one row for the pair.
    let table = build::to_pi_table_with_stations(&a).unwrap();
    assert_eq!(table.len(), 3);
    assert!(table[1].0.radius2.is_some(), "one row with two curves");
    pitable::write(&p.pi_table_path("Pair"), &table).unwrap();
    assert!(p.changed_pi_table("Pair", &data).unwrap().is_none(), "the table matches the alignment");
    // Applying it rebuilds the same geometry and keeps the one-row form.
    let applied = p.apply_pi_table("Pair", &data, &table.iter().map(|(pi, _)| *pi).collect::<Vec<_>>()).unwrap();
    assert_eq!(applied.table.len(), 3);
    assert!(applied.table[1].0.radius2.is_some());
    let on_disk = pitable::read(&p.pi_table_path("Pair")).unwrap();
    assert!(pitable::same(&on_disk, &applied.table.iter().map(|(pi, _)| *pi).collect::<Vec<_>>()));
    let saved = Alignment::new(&p.alignment("Pair").unwrap()).unwrap();
    assert!(build::same_geometry(&a, &saved, 1e-6), "the applied table keeps the pair");
    assert_eq!(saved.elements.iter().filter(|e| matches!(e, civil_engine::alignment::Element::Curve(_))).count(), 2);
    assert!(p.changed_pi_table("Pair", &p.alignment("Pair").unwrap()).unwrap().is_none());
}

#[test]
fn a_rounded_table_or_the_old_two_rows_reads_unchanged() {
    let p = temp("unchanged");
    // A plain curve at large coordinates whose table, read back from six
    // decimals, rebuilds more than a micron away: comparing the geometry
    // would call it edited.
    let p0 = Point::new(2_500_197.683090344, 500_264.8783647455);
    let d0 = 5.370061028748751;
    let (rad, turn, leg) = (2924.0242710802704, 0.0525762116489932, 77.66189729761768);
    let p1 = p0.polar(d0, leg);
    let p2 = p1.polar(d0 + turn, leg);
    let plain = [Pi::new(p0, None), Pi::new(p1, Some(rad)), Pi::new(p2, None)];
    let data = AlignmentData { name: Some("Round".into()), coord_geom: build::from_pis(&plain).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    p.save_alignment(&data).unwrap();
    pitable::write(&p.pi_table_path("Round"), &build::to_pi_table_with_stations(&a).unwrap()).unwrap();
    let rounded = pitable::read(&p.pi_table_path("Round")).unwrap();
    let rebuilt = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&rounded).unwrap(), ..data.clone() }).unwrap();
    assert!(!build::same_geometry(&a, &rebuilt, 1e-6), "the rounding case must move the geometry");
    assert!(p.changed_pi_table("Round", &data).unwrap().is_none(), "a rounded table is not an edit");

    // A compound pair at large coordinates: the rounded one-row form and the
    // older two-row form are both the alignment's own table.
    let (r1, r2, d1, d2, d0): (f64, f64, f64, f64, f64) = (802.9985833913088, 1586.9684224948287, 0.5977571819908917, -0.3965625293552875, 5.3600719179958105);
    let a1 = Point::new(2_500_979.72704703, 500_624.41684724763);
    let (t1, t2) = (r1 * (d1 / 2.0).tan(), r2 * (d2.abs() / 2.0).tan());
    let a2 = a1.polar(d0 + d1, t1 + t2);
    let pair = [
        Pi::new(a1.polar(d0 + std::f64::consts::PI, t1 + 2000.0), None),
        Pi::new(a1, Some(r1)),
        Pi::new(a2, Some(r2)),
        Pi::new(a2.polar(d0 + d1 + d2, t2 + 2000.0), None),
    ];
    let data = AlignmentData { name: Some("Pair".into()), coord_geom: build::from_pis(&pair).unwrap(), ..Default::default() };
    let a = Alignment::new(&data).unwrap();
    p.save_alignment(&data).unwrap();
    let one_row = build::to_pi_table_with_stations(&a).unwrap();
    assert!(one_row.iter().any(|(pi, _)| pi.radius2.is_some()), "the pair is one row");
    pitable::write(&p.pi_table_path("Pair"), &one_row).unwrap();
    let rounded = pitable::read(&p.pi_table_path("Pair")).unwrap();
    let rebuilt = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&rounded).unwrap(), ..data.clone() }).unwrap();
    assert!(!build::same_geometry(&a, &rebuilt, 1e-6), "the pair's rounding case must move the geometry");
    assert!(p.changed_pi_table("Pair", &data).unwrap().is_none(), "the rounded one-row pair is not an edit");
    let two_rows = build::to_pis_with_stations(&a).unwrap();
    pitable::write(&p.pi_table_path("Pair"), &two_rows).unwrap();
    assert!(p.changed_pi_table("Pair", &data).unwrap().is_none(), "the older two-row pair is not an edit");

    // A real edit still shows, and the helper tells it from both spellings.
    let current: Vec<Pi> = build::to_pi_table(&a).unwrap();
    assert_eq!(pitable::unchanged(&a, &current), Some(true));
    assert_eq!(pitable::unchanged(&a, &build::to_pis(&a).unwrap()), Some(true));
    let mut edited = current.clone();
    edited[1].point = edited[1].point.polar(0.3, 1.0);
    assert_eq!(pitable::unchanged(&a, &edited), Some(false));
    pitable::write(&p.pi_table_path("Pair"), &edited.iter().map(|pi| (*pi, 0.0)).collect::<Vec<_>>()).unwrap();
    assert!(p.changed_pi_table("Pair", &data).unwrap().is_some(), "a moved PI is an edit");
}

#[test]
fn a_pi_table_is_applied_and_rewritten() {
    let p = temp("apply");
    let data = three("Main");
    p.save_alignment(&data).unwrap();
    let a = Alignment::new(&data).unwrap();

    // No table, then a table equal to the alignment: no change.
    assert!(p.changed_pi_table("Main", &data).unwrap().is_none());
    pitable::write(&p.pi_table_path("Main"), &build::to_pis_with_stations(&a).unwrap()).unwrap();
    assert!(p.changed_pi_table("Main", &data).unwrap().is_none());

    // Move the middle PI.
    let mut table = build::to_pis(&a).unwrap();
    table[1].point = Point::new(50.0, 20.0);
    pitable::write(&p.pi_table_path("Main"), &table.iter().map(|p| (*p, 0.0)).collect::<Vec<_>>()).unwrap();
    let changed = p.changed_pi_table("Main", &data).unwrap().unwrap();
    let applied = p.apply_pi_table("Main", &data, &changed).unwrap();
    assert_eq!(applied.unlinked_from, None);
    assert_eq!(applied.curves, 0);
    // Saved: the moved geometry, the offset link cleared, no stored length.
    let saved = p.alignment("Main").unwrap();
    assert_eq!(saved.offset_of, None);
    assert_eq!(saved.length, None);
    assert_eq!(applied.data, saved);
    assert_eq!(applied.table.len(), 3);
    // The table on disk is the rewritten one, with its stations.
    let on_disk = pitable::read(&p.pi_table_path("Main")).unwrap();
    assert!(pitable::same(&on_disk, &applied.table.iter().map(|(p, _)| *p).collect::<Vec<_>>()));
    assert!(applied.table[1].1 > 0.0, "the middle PI has a station");

    // A table that builds no alignment is refused and changes nothing.
    let before = p.alignment("Main").unwrap();
    let mut bad = build::to_pis(&Alignment::new(&before).unwrap()).unwrap();
    bad[1].radius = Some(5000.0);
    let e = p.apply_pi_table("Main", &before, &bad).unwrap_err();
    assert!(e.contains("Fix the table"), "{e}");
    assert_eq!(p.alignment("Main").unwrap(), before);
}

#[test]
fn an_edited_offset_stops_following_its_parent() {
    let p = temp("unlink");
    p.save_alignment(&three("Main")).unwrap();
    let mut off = three("Off");
    off.offset_of = Some(offset_of("Main", 5.0));
    p.save_alignment(&off).unwrap();
    let a = Alignment::new(&off).unwrap();
    let mut table = build::to_pis(&a).unwrap();
    table[1].point = Point::new(50.0, 10.0);
    let applied = p.apply_pi_table("Off", &off, &table).unwrap();
    assert_eq!(applied.unlinked_from.as_deref(), Some("Main"));
    let saved = p.alignment("Off").unwrap();
    assert_eq!(saved.offset_of, None);
    assert_eq!(saved.kind(), civil_engine::alignment::AlignmentKind::Offset, "the type stays");
}

#[test]
fn checked_pi_table_numbers_only_what_was_typed() {
    let data = line("Main", &[(0.0, 0.0), (100.0, 0.0)]);
    // A repeated point builds no element: its row keeps station 0.
    let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
    let table = civil_engine::project::checked_pi_table(&data, &pis).unwrap();
    assert_eq!(table.len(), 3);
    assert_eq!(table.iter().map(|(_, s)| *s).collect::<Vec<_>>(), [0.0, 0.0, 0.0]);
    // A curved PI gets its station once applied.
    let curved = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(50.0, 20.0), Some(20.0)), Pi::new(Point::new(100.0, 0.0), None)];
    let table = civil_engine::project::checked_pi_table(&data, &curved).unwrap();
    assert!(table[1].1 > 0.0, "{table:?}");
    // The edit rebuilds with the offset link dropped and the length cleared.
    let mut with_link = data.clone();
    with_link.length = Some(123.0);
    with_link.offset_of = Some(offset_of("Other", 5.0));
    let (rebuilt, _) = civil_engine::project::rebuilt_from_pis(&with_link, &pis).unwrap();
    assert_eq!(rebuilt.offset_of, None);
    assert_eq!(rebuilt.length, None);
}

#[test]
fn offsets_rebuild_and_save_from_their_parent() {
    let p = temp("offsets");
    p.save_alignment(&line("Main", &[(0.0, 0.0), (100.0, 0.0)])).unwrap();
    let mut child = line("Off 5", &[(0.0, 5.0), (100.0, 5.0)]);
    child.offset_of = Some(offset_of("Main", 5.0));
    p.save_alignment(&child).unwrap();
    let mut grandchild = line("Off 10", &[(0.0, 10.0), (100.0, 10.0)]);
    grandchild.offset_of = Some(offset_of("Off 5", 5.0));
    p.save_alignment(&grandchild).unwrap();

    let tree = p.rebuild_offsets("Main");
    assert_eq!(tree.len(), 1);
    let main = tree[0].result.as_ref().unwrap();
    assert_eq!(main.name.as_deref(), Some("Off 5"));
    let main_len = |d: &AlignmentData| Alignment::new(d).unwrap().length;
    assert!((main_len(main) - 100.0).abs() < 1e-9);
    assert_eq!(tree[0].children.len(), 1);
    assert!(tree[0].children[0].result.is_ok());
    // The child was saved with the rebuilt geometry.
    assert_eq!(p.alignment("Off 5").unwrap().coord_geom, main.coord_geom);

    // A longer parent moves the child's end; the grandchild follows it.
    p.save_alignment(&line("Main", &[(0.0, 0.0), (200.0, 0.0)])).unwrap();
    let tree = p.rebuild_offsets("Main");
    assert!((main_len(tree[0].result.as_ref().unwrap()) - 200.0).abs() < 1e-9);
    assert!((main_len(tree[0].children[0].result.as_ref().unwrap()) - 200.0).abs() < 1e-9);

    // An offset whose range runs off the parent reports it and keeps its
    // old geometry; the rest still rebuild.
    let mut off = line("Off 3", &[(0.0, 3.0), (100.0, 3.0)]);
    off.offset_of = Some(OffsetOf { end: Some(250.0), ..offset_of("Main", 3.0) });
    p.save_alignment(&off).unwrap();
    let before = p.alignment("Off 3").unwrap();
    let tree = p.rebuild_offsets("Main");
    let gone = tree.iter().find(|c| c.name == "Off 3").expect("Off 3 is in the tree");
    let e = gone.result.as_ref().unwrap_err();
    assert!(e.contains("runs off the parent"), "{e}");
    assert_eq!(p.alignment("Off 3").unwrap(), before);
}

#[test]
fn offset_profiles_follow_and_superimposed_profiles_update() {
    let p = temp("profiles");
    p.save_alignment(&line("Main", &[(0.0, 0.0), (100.0, 0.0)])).unwrap();
    p.save_alignment(&line("Other", &[(0.0, 0.0), (0.0, 100.0)])).unwrap();
    let fg = design("FG", "Main", &[(0.0, 10.0), (100.0, 10.0)]);
    p.save_profile(&fg).unwrap();

    // An offset profile (follows FG, 2 m above) and a superimposed profile
    // of it on Other.
    let mut off = design("FG Off", "Main", &[(0.0, 99.0), (100.0, 99.0)]);
    off.offset_of = Some(ProfileLink { parent: "FG".into(), dz: 2.0 });
    p.save_profile(&off).unwrap();
    let mut sup = design("FG on Other", "Other", &[]);
    sup.superimposed_of = Some(SuperimposeLink { profile: "FG".into(), alignment: "Main".into() });
    p.write_profile(&sup).unwrap();

    // Saving the parent rebuilds both.
    p.save_profile(&fg).unwrap();
    let off = p.profiles("Main").into_iter().find(|q| q.name == "FG Off").unwrap();
    assert_eq!(off.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [12.0, 12.0]);
    let sup = p.profiles("Other").into_iter().find(|q| q.name == "FG on Other").unwrap();
    assert!(!sup.pvis.is_empty(), "rebuilt from FG");
    assert!(sup.pvis.iter().all(|q| (q.elevation - 10.0).abs() < 1e-6), "{:?}", sup.pvis);

    // Changing the geometry of Main (the superimposed profile's target
    // alignment's source, from Other's point of view) replays it too.
    let mut sup2 = sup.clone();
    sup2.pvis = vec![Pvi::new(0.0, 999.0)];
    p.write_profile(&sup2).unwrap();
    p.save_alignment(&line("Other", &[(0.0, 0.0), (0.0, 200.0)])).unwrap();
    let sup = p.profiles("Other").into_iter().find(|q| q.name == "FG on Other").unwrap();
    assert!(sup.pvis.len() > 1, "save_alignment resuperimposed it: {:?}", sup.pvis);
}

#[test]
fn an_edited_profile_is_detached_by_the_shared_rule() {
    let p = temp("detach");
    p.save_alignment(&line("Main", &[(0.0, 0.0), (100.0, 0.0)])).unwrap();
    p.save_alignment(&line("Other", &[(0.0, 0.0), (0.0, 100.0)])).unwrap();
    let fg = design("FG", "Main", &[(0.0, 10.0), (100.0, 10.0)]);
    p.save_profile(&fg).unwrap();
    let mut pr = design("FG Off", "Main", &[(0.0, 12.0), (100.0, 12.0)]);
    pr.offset_of = Some(ProfileLink { parent: "FG".into(), dz: 2.0 });
    pr.superimposed_of = Some(SuperimposeLink { profile: "FG".into(), alignment: "Main".into() });
    let saved = p.save_profile_edit(&pr).unwrap();
    assert_eq!(saved.detached.offset_of, pr.offset_of);
    assert_eq!(saved.detached.superimposed_of, pr.superimposed_of);
    assert_eq!(saved.profile.offset_of, None);
    assert_eq!(saved.profile.superimposed_of, None);
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Off").unwrap();
    assert_eq!(stored.offset_of, None);
    assert_eq!(stored.superimposed_of, None);
    // Its own PVIs are what it now is; a later parent save no longer moves it.
    p.save_profile(&fg).unwrap();
    let stored = p.profiles("Main").into_iter().find(|q| q.name == "FG Off").unwrap();
    assert_eq!(stored.pvis.iter().map(|q| q.elevation).collect::<Vec<_>>(), [12.0, 12.0]);
}
