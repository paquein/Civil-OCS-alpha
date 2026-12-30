// SPDX-License-Identifier: LGPL-2.1-or-later
//! Bug hunt 13 (#1883): the alignment commands at the command level. The
//! typed bodies (`RD_ALIGNLAYOUT`, `RD_ALIGNSTATION`, `RD_ALIGNREVERSE`,
//! `RD_ALIGNOFFSET`, `RD_ALIGNWIDEN`, the PI tools, `RD_ALIGNSPLIT`,
//! `RD_ALIGNJOIN`, `RD_ALIGNSPEED`, `RD_ALIGNCHECK`) run on a temporary
//! project through a fake host: nothing is drawn outside it and no window
//! opens. The project is written, then reopened from its files before each
//! check, so everything here goes through a save and a load. Hand values are
//! exact arithmetic checked to `EPS`.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::alignment::build;
use civil_engine::alignment::data::AlignmentData;
use civil_engine::alignment::{Alignment, Element};
use civil_engine::profile::{Pvi, ProfileData, Source};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

const EPS: f64 = 1e-9;

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= EPS, "{got} vs hand {want}");
}

#[track_caller]
fn close_pt(got: Point, want: Point) {
    close(got.n, want.n);
    close(got.e, want.e);
}

fn pt(n: f64, e: f64) -> Point {
    Point::new(n, e)
}

// --- The fake host ---

/// The closest host these tests can build: a real `CadDocument`, `CIVIL`
/// XDATA records, layers and the command line.
struct TestHost {
    doc: Document,
    layers: Vec<String>,
    records: std::collections::HashMap<u64, ExtendedDataRecord>,
    undo: Vec<String>,
    infos: Vec<String>,
    errors: Vec<String>,
    interactive: usize,
}

impl TestHost {
    fn new() -> Self {
        Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new(), interactive: 0 }
    }
}

impl HostApi for TestHost {
    fn tab_index(&self) -> usize {
        0
    }
    fn document(&self) -> &Document {
        &self.doc
    }
    fn document_mut(&mut self) -> &mut Document {
        &mut self.doc
    }
    fn add_entity(&mut self, entity: EntityType) -> Handle {
        crate::fake_xdata::add_entity(&mut self.doc, &mut self.records, entity)
    }
    fn add_layer(&mut self, config: LayerConfig) -> Option<Handle> {
        self.layers.push(config.name);
        None
    }
    fn bump_geometry(&mut self) {}
    fn read_record(&self, handle: Handle, app_name: &str) -> Option<&ExtendedDataRecord> {
        crate::fake_xdata::read_record(&self.doc, &self.records, handle, app_name)
    }
    fn write_record(&mut self, handle: Handle, record: ExtendedDataRecord) -> bool {
        crate::fake_xdata::write_record(&mut self.doc, &mut self.records, handle, record)
    }
    fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
        crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
    }
    fn entities_batch(&self, handles: &[Handle]) -> Result<Vec<Option<EntityType>>, String> {
        Ok(handles.iter().map(|h| self.doc.get_entity(*h).cloned()).collect())
    }
    fn push_undo(&mut self, label: &str) {
        self.undo.push(label.into());
    }
    fn set_dirty(&mut self) {}
    fn push_info(&mut self, msg: &str) {
        self.infos.push(msg.into());
    }
    fn push_output(&mut self, msg: &str) {
        self.infos.push(msg.into());
    }
    fn push_error(&mut self, msg: &str) {
        self.errors.push(msg.into());
    }
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {
        self.interactive += 1;
    }
    fn plugin_state_any(&self, _plugin_id: &str) -> Option<&(dyn std::any::Any + Send + Sync)> {
        None
    }
    fn plugin_state_any_mut(&mut self, _plugin_id: &str) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn ensure_plugin_state_any(
        &mut self,
        _plugin_id: &'static str,
        _init: &mut dyn FnMut() -> Box<dyn std::any::Any + Send + Sync>,
    ) -> Option<&mut (dyn std::any::Any + Send + Sync)> {
        None
    }
    fn document_reader(&self) -> Box<dyn DocumentReader + '_> {
        Box::new(CadDocumentReader(&self.doc))
    }
}

// --- Projects ---

/// Point the plugin's settings at `p` for the duration of `f`, then put
/// `$XDG_CONFIG_HOME` back. Serialised against the other tests that do
/// this, so the user's settings are never read or written.
fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
    let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt13");
    let old = std::env::var_os("XDG_CONFIG_HOME");
    std::env::set_var("XDG_CONFIG_HOME", config.path());
    Settings { projects_root: p.dir.parent().expect("a project under a root").to_path_buf(), current_project: Some(p.name.clone()), select_object: false }.save().unwrap();
    let out = f();
    match old {
        Some(v) => std::env::set_var("XDG_CONFIG_HOME", v),
        None => std::env::remove_var("XDG_CONFIG_HOME"),
    }
    out
}

/// The project as a fresh open reads it back from its files.
fn reloaded(p: &Project) -> Project {
    Project::open(p.dir.parent().expect("a project under a root"), &p.name).unwrap()
}

fn saved(p: &Project, name: &str) -> AlignmentData {
    reloaded(p).alignment(name).unwrap_or_else(|e| panic!("no alignment '{name}': {e}"))
}

fn built(d: &AlignmentData) -> Alignment {
    Alignment::new(d).unwrap()
}

fn hunt_project(tag: &str) -> Project {
    crate::project::tests::temp_project(tag)
}

/// Every drawn entity's coordinates are finite (no NaN or infinity).
fn assert_entities_finite(host: &TestHost) {
    for e in host.doc.entities() {
        match e {
            EntityType::Line(l) => {
                for v in [l.start, l.end] {
                    assert!(v.x.is_finite() && v.y.is_finite() && v.z.is_finite(), "line {v:?}");
                }
            }
            EntityType::LwPolyline(q) => {
                for v in &q.vertices {
                    assert!(v.location.x.is_finite() && v.location.y.is_finite(), "polyline {v:?}");
                }
            }
            EntityType::Text(t) => {
                assert!(t.insertion_point.x.is_finite() && t.insertion_point.y.is_finite(), "text {:?}", t.value);
                assert!(!t.value.contains("NaN") && !t.value.contains("inf"), "text {:?}", t.value);
            }
            _ => {}
        }
    }
}

/// The last error a command left contains `want` (the command wrapper
/// prefixes it with `Civil-OCS: `).
fn assert_err(host: &TestHost, want: &str) {
    let e = host.errors.last().unwrap_or_else(|| panic!("no error, wanted {want:?}"));
    assert!(e.contains(want), "{e:?} does not contain {want:?}");
}

/// A north-running straight alignment `len` m from (0, 0), laid out by the
/// command and saved.
fn straight(p: &Project, host: &mut TestHost, name: &str, len: f64, s: f64) {
    let at = format!("AT=0,0;0,{len}");
    with_config(p, || super::align_layout(host, &format!("NAME={name} S={s} {at}")));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

// --- RD_ALIGNLAYOUT ---

#[test]
fn layout_saves_hand_geometry_through_a_load() {
    let p = hunt_project("hunt13-layout");
    let mut host = TestHost::new();
    // North 100 m, then 90° right on R 50: tangents 50 m, curve 78.5398.
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=1000 AT=0,0;0,100;100,100 R=50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["New Alignment: Draw by PIs"]);
    assert!(host.infos.iter().any(|l| l.contains("'Main'")) && host.infos.last().unwrap().contains("Next: Road Design › Profiles › New Profile › Ground Profile from Surface, then Road Design › Profiles › Profile View › Profile View"), "{:?}", host.infos);
    assert_entities_finite(&host);

    let d = saved(&p, "Main");
    assert_eq!(d.name.as_deref(), Some("Main"));
    assert_eq!(d.sta_start, Some(1000.0));
    let a = built(&d);
    close(a.length, 178.53981633974485);
    close(a.sta_end(), 1178.539816339745);
    let kinds: Vec<&str> = a.elements.iter().map(Element::type_name).collect();
    assert_eq!(kinds, ["Line", "Curve", "Line"], "{kinds:?}");
    close(a.elements[0].length(), 50.0);
    let Element::Curve(c) = &a.elements[1] else { panic!() };
    close(c.radius, 50.0);
    close(c.delta, std::f64::consts::PI / 2.0);
    close(c.length, 78.53981633974483);
    close(a.elements[2].length(), 50.0);
    // The same through the stored JSON: element stations and lengths.
    assert_eq!(a.elements[0].sta_start(), 1000.0);
    close(a.elements[1].sta_start(), 1050.0);
    close(a.elements[2].sta_start(), 1128.539816339745);
    close_pt(a.point_at_station(1000.0).unwrap(), pt(0.0, 0.0));
    close_pt(a.point_at_station(1178.539816339745).unwrap(), a.end());

    // Refusals change nothing and name the reason.
    with_config(&p, || super::align_layout(&mut host, "NAME=One AT=0,0"));
    assert_err(&host, "at least 2 PIs");
    with_config(&p, || super::align_layout(&mut host, "NAME=Bad AT=0,0;nan,50;100,100"));
    assert_err(&host, "not x,y");
    with_config(&p, || super::align_layout(&mut host, "NAME=Bad AT=0,0;0,50;50,50 R=10,20"));
    assert_err(&host, "R= has 2 values");
    with_config(&p, || super::align_layout(&mut host, "NAME=Bad AT=0,0;0,50;50,50 R=inf"));
    assert_err(&host, "radius");
    with_config(&p, || super::align_layout(&mut host, "NAME=Bad S=nan AT=0,0;0,50"));
    assert_err(&host, "not a station");
    with_config(&p, || super::align_layout(&mut host, "NAME=Main AT=0,0;0,50;50,50"));
    assert_err(&host, "already");
    assert_eq!(reloaded(&p).alignments().len(), 1, "no refusal saved an alignment");
    host.errors.clear();

    // A zero-length leg is dropped rather than saved: the same straight.
    with_config(&p, || super::align_layout(&mut host, "NAME=Zero AT=0,0;0,0;0,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let z = built(&saved(&p, "Zero"));
    close(z.length, 100.0);
    assert_eq!(z.elements.len(), 1, "{:?}", z.elements);
}

// --- RD_ALIGNSTATION ---

#[test]
fn station_equations_through_a_load() {
    let p = hunt_project("hunt13-station");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 200.0, 0.0);
    with_config(&p, || super::align_station(&mut host, "Main S=1000 EQ=1+050:1+150"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Stations & Equations");
    assert!(host.infos.last().unwrap().contains("restationed 'Main'"), "{:?}", host.infos.last());
    assert!(host.infos.iter().any(|m| m.contains("1. 50.000 m along: back 1+050.00 = ahead 1+150.00")), "{:?}", host.infos);

    let d = saved(&p, "Main");
    assert_eq!(d.sta_start, Some(1000.0));
    assert_eq!(d.sta_equations.len(), 1);
    let e = &d.sta_equations[0];
    close(e.sta_back, 1050.0);
    close(e.sta_ahead, 1150.0);
    close(e.sta_internal.unwrap(), 1050.0);
    let a = built(&d);
    // 50 m before the equation, 150 m after it, the station 100 m ahead:
    // the end is 1000 + 50 + 150 + 100 = 1300.
    close(a.sta_end(), 1300.0);
    close(a.station_to_internal(1100.0), 1050.0);
    close(a.internal_to_station(1050.0), 1150.0);
    assert!(a.in_equation_gap(1100.0));
    close_pt(a.point_at_station(1100.0).unwrap(), pt(50.0, 0.0));

    // DEL=1 removes the equation; DEL=* would remove them all.
    with_config(&p, || super::align_station(&mut host, "Main DEL=1"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(built(&saved(&p, "Main")).station_equations.is_empty());
    with_config(&p, || super::align_station(&mut host, "Main EQ=1+050:1+150"));
    // A back station in that equation's gap is refused, not mapped to the
    // equation point.
    with_config(&p, || super::align_station(&mut host, "Main EQ=1+100:1+200"));
    assert_err(&host, "EQ= back station 1+100.00 is in the gap of a station equation (1+050.00 to 1+150.00)");
    host.errors.clear();
    with_config(&p, || super::align_station(&mut host, "Main DEL=*"));
    assert!(built(&saved(&p, "Main")).station_equations.is_empty());

    // Refusals: a station off the alignment, an equation number that is
    // not there, and a non-finite start station.
    with_config(&p, || super::align_station(&mut host, "Main EQ=9+000:9+100"));
    assert_err(&host, "is not on 'Main'");
    with_config(&p, || super::align_station(&mut host, "Main DEL=5"));
    assert_err(&host, "has no station equation 5");
    with_config(&p, || super::align_station(&mut host, "Main S=nan"));
    assert_err(&host, "not a station");
    assert!(built(&saved(&p, "Main")).station_equations.is_empty(), "a refusal left the stationing");
}

// --- RD_ALIGNREVERSE ---

#[test]
fn reverse_turns_the_geometry_and_its_offsets_through_a_load() {
    let p = hunt_project("hunt13-reverse");
    let mut host = TestHost::new();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=1000 AT=0,0;0,100;100,100 R=50"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let before = built(&saved(&p, "Main"));
    let end = before.end();
    // An offset follows the parent; reversing its parent keeps it on the
    // same side of the road, so its own offset changes sign.
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let child_before = saved(&p, "Main_offset_5");
    assert_eq!(child_before.offset_of.as_ref().unwrap().offset, 5.0);

    with_config(&p, || super::align_reverse(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Reverse Alignment");
    let after = built(&saved(&p, "Main"));
    close(after.sta_start, 1000.0);
    close(after.length, before.length);
    close_pt(after.point_at_station(1000.0).unwrap(), end);
    for f in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let s = 1000.0 + f * before.length;
        close_pt(after.point_at_station(s).unwrap(), before.point_at_station(before.sta_end() - f * before.length).unwrap());
    }
    // The child kept its side: its first point is the reversed parent's
    // first point on the left (offset −5 of the new direction).
    let child = saved(&p, "Main_offset_5");
    assert_eq!(child.offset_of.as_ref().unwrap().offset, -5.0);
    let ca = built(&child);
    let (q, right) = after.orthogonal_at_station(after.sta_start, civil_engine::alignment::Side::Right).unwrap();
    close_pt(ca.point_at_station(ca.sta_start).unwrap(), Point::new(q.n - 5.0 * right.n, q.e - 5.0 * right.e));

    // Reversing an alignment with equations drops them and says so.
    with_config(&p, || super::align_station(&mut host, "Main EQ=1+050:1+150"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.infos.clear();
    with_config(&p, || super::align_reverse(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("station equation removed")), "{:?}", host.infos);
    assert!(saved(&p, "Main").sta_equations.is_empty());
    assert_entities_finite(&host);
}

// --- Restationing and reversing re-sample the ground (task #2361) ---

/// A design profile of "Main" as the profile dialog would save one.
fn save_design_profile(p: &Project) {
    p.save_profile(&ProfileData {
        name: "FG".into(),
        alignment: "Main".into(),
        desc: None,
        source: Source::Layout,
        pvis: vec![Pvi::new(0.0, 12.0), Pvi::new(200.0, 12.0)],
        ..Default::default()
    })
    .unwrap();
}

/// "Main"'s saved profile `name`.
fn saved_profile(p: &Project, name: &str) -> ProfileData {
    reloaded(p).profiles("Main").into_iter().find(|q| q.name == name).unwrap_or_else(|| panic!("no profile '{name}'"))
}

/// RD_ALIGNSTATION saves through the version history, as the PI tools do:
/// the existing-ground profile is re-sampled at the new stationing and the
/// drawn profile view follows; a design profile, which restationing does
/// not move, is warned about and left as it was.
#[test]
fn restationing_resamples_the_ground_profile_and_says_the_design_profile_stays() {
    let p = hunt_project("hunt13-station-resample");
    let mut host = TestHost::new();
    // The ground covers the whole alignment, so the profile is sampled to
    // its end.
    p.save_surface(&sloped_ground("EG")).unwrap();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    save_ground_profile(&p);
    save_design_profile(&p);
    with_config(&p, || super::profile_view(&mut host, "Main NAME=EGView AT=0:0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let view = crate::draw::Tag::profile_view("EGView");
    let before = handles_with(&host, &view);
    assert!(!before.is_empty(), "the profile view is drawn");

    host.infos.clear();
    with_config(&p, || super::align_station(&mut host, "Main S=1000"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("Re-sampled 1 existing-ground profile.")), "{:?}", host.infos);
    assert!(
        host.infos.iter().any(|m| m.contains("design profile 'FG' on 'Main' kept as it is: restationing does not move it")),
        "{:?}",
        host.infos
    );
    // The ground profile's stations moved along with the stationing.
    let eg = saved_profile(&p, "EG");
    close(eg.pvis.first().unwrap().station, 1000.0);
    close(eg.pvis.last().unwrap().station, 1200.0);
    // The design profile is where it was.
    let fg = saved_profile(&p, "FG");
    close(fg.pvis.first().unwrap().station, 0.0);
    close(fg.pvis.last().unwrap().station, 200.0);
    assert_ne!(handles_with(&host, &view), before, "the drawn profile view was redrawn");
    assert_entities_finite(&host);
}

/// RD_ALIGNREVERSE saves the same way: the existing-ground profile is
/// sampled along the new direction (a slope that rose now falls), the drawn
/// view follows, and the design profile, which reversing does not move, is
/// warned about and left as it was.
#[test]
fn reversing_resamples_the_ground_profile_and_says_the_design_profile_stays() {
    let p = hunt_project("hunt13-reverse-resample");
    let mut host = TestHost::new();
    p.save_surface(&sloped_ground("EG")).unwrap();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    save_ground_profile(&p);
    save_design_profile(&p);
    // The hand-saved profile is stale: flat 10 m, as a profile saved before
    // a surface edit would be.
    let before_eg = saved_profile(&p, "EG");
    close(before_eg.pvis.first().unwrap().elevation, 10.0);
    close(before_eg.pvis.last().unwrap().elevation, 10.0);
    with_config(&p, || super::profile_view(&mut host, "Main NAME=EGView AT=0:0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let view = crate::draw::Tag::profile_view("EGView");
    let before = handles_with(&host, &view);
    assert!(!before.is_empty(), "the profile view is drawn");

    host.infos.clear();
    with_config(&p, || super::align_reverse(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("Re-sampled 1 existing-ground profile.")), "{:?}", host.infos);
    assert!(
        host.infos.iter().any(|m| m.contains("design profile 'FG' on 'Main' kept as it is: reversing does not move it")),
        "{:?}",
        host.infos
    );
    // After: the same ground, read the other way, falls from 20 to 0.
    let eg = saved_profile(&p, "EG");
    close(eg.pvis.first().unwrap().elevation, 20.0);
    close(eg.pvis.last().unwrap().elevation, 0.0);
    let fg = saved_profile(&p, "FG");
    close(fg.pvis.first().unwrap().elevation, 12.0);
    close(fg.pvis.last().unwrap().elevation, 12.0);
    assert_ne!(handles_with(&host, &view), before, "the drawn profile view was redrawn");
    assert_entities_finite(&host);
}

/// The offsets' sides are flipped before the save rebuilds them, so their
/// own existing-ground profiles are sampled on the side they end up on, not
/// on the side they had before the reversal.
#[test]
fn reversing_resamples_an_offsets_ground_profile_on_its_new_side() {
    let p = hunt_project("hunt13-reverse-offset-resample");
    let mut host = TestHost::new();
    p.save_surface(&east_sloped_ground("EG")).unwrap();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // 5 m to the right of a northbound alignment: east, at +0.5 m.
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    p.save_profile(&ProfileData {
        name: "CEG".into(),
        alignment: "Main_offset_5".into(),
        desc: None,
        source: Source::Surface { surface: "EG".into(), offset: 0.0 },
        pvis: vec![Pvi::new(0.0, 0.5), Pvi::new(200.0, 0.5)],
        ..Default::default()
    })
    .unwrap();

    with_config(&p, || super::align_reverse(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("Re-sampled 1 existing-ground profile.")), "{:?}", host.infos);
    // The offset keeps its side (east, e = +5), which takes the other sign
    // on the reversed parent, and its profile was sampled there.
    let child = saved(&p, "Main_offset_5");
    close(child.offset_of.as_ref().unwrap().offset, -5.0);
    let ceg = reloaded(&p).profiles("Main_offset_5").into_iter().find(|q| q.name == "CEG").unwrap();
    close(ceg.pvis.first().unwrap().elevation, 0.5);
    close(ceg.pvis.last().unwrap().elevation, 0.5);
    assert_entities_finite(&host);
}

/// A damaged alignment file is named in the refusal, as a damaged surface
/// file already was, instead of being skipped without a word and reading as
/// "no alignment named" (task #2361).
#[test]
fn a_damaged_alignment_file_is_named_in_the_refusal() {
    let p = hunt_project("hunt13-damaged-align");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Good", 100.0, 0.0);
    std::fs::write(p.dir.join("align").join("Broken.json"), "{ not json").unwrap();
    with_config(&p, || super::align_reverse(&mut host, "Nope"));
    assert_err(&host, "No alignment named 'Nope'");
    assert_err(&host, "Unreadable alignment file: align/Broken.json");
    host.errors.clear();
    // The good alignment still loads.
    with_config(&p, || super::align_reverse(&mut host, "Good"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
}

// --- RD_ALIGNOFFSET and RD_ALIGNWIDEN ---

#[test]
fn offset_and_widening_through_a_load() {
    let p = hunt_project("hunt13-offset");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 400.0, 0.0);
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Offset Alignment");
    let d = saved(&p, "Main_offset_5");
    let link = d.offset_of.clone().unwrap();
    assert_eq!((link.parent.as_str(), link.offset), ("Main", 5.0));
    assert!(link.widenings.is_empty());
    let a = built(&d);
    close(a.length, 400.0);
    close(a.sta_start, 0.0);
    close_pt(a.point_at_station(0.0).unwrap(), pt(0.0, 5.0));
    close_pt(a.point_at_station(400.0).unwrap(), pt(400.0, 5.0));

    // A left offset over a station range: named for both, starting there.
    with_config(&p, || super::align_offset(&mut host, "L3 Main FROM=100 TO=300"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let l = saved(&p, "Main_offset_-3_100-300");
    let link = l.offset_of.clone().unwrap();
    assert_eq!((link.offset, link.start, link.end), (-3.0, Some(100.0), Some(300.0)));
    assert_eq!(l.sta_start, Some(100.0));
    let b = built(&l);
    close(b.length, 200.0);
    close_pt(b.point_at_station(100.0).unwrap(), pt(100.0, -3.0));
    close_pt(b.point_at_station(300.0).unwrap(), pt(300.0, -3.0));

    // A widening: full width 10 m from 0+100 to 0+200, smooth 20/30 m.
    host.infos.clear();
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=100 TO=200 OFFSET=10 IN=20 OUT=30 TYPE=SMOOTH"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("added a widening 0+100.00 – 0+200.00 at 10.000 m")), "{:?}", host.infos);
    let d = saved(&p, "Main_offset_5");
    assert_eq!(d.offset_of.as_ref().unwrap().widenings.len(), 1);
    let w = &d.offset_of.as_ref().unwrap().widenings[0];
    close(w.start, 100.0);
    close(w.end, 200.0);
    close(w.offset, 10.0);
    close(w.entry.length, 20.0);
    close(w.exit.length, 30.0);
    assert_eq!(w.exit.kind, civil_engine::alignment::TransitionKind::SCurve);
    // The rebuilt geometry is finite and reaches the hand offsets.
    let a = built(&d);
    let pts: Vec<Point> = a.chords(0.0, 1.0).unwrap().into_iter().map(|(_, q)| q).collect();
    let has = |n: f64, e: f64| pts.iter().any(|q| (q.n - n).abs() < 1e-6 && (q.e - e).abs() < 1e-6);
    assert!(has(90.0, 7.5) && has(206.0, 9.48), "{pts:?}");

    // LIST names it; DEL removes it.
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 LIST"));
    assert!(host.infos.iter().any(|m| m.contains("in 20.000 m smooth, out 30.000 m smooth")), "{:?}", host.infos);
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 DEL=*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(saved(&p, "Main_offset_5").offset_of.unwrap().widenings.is_empty());

    // Refusals: the wrong side, an overlap, transitions off the range, a
    // missing station, and a widening on something that is not an offset.
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=100 TO=200 OFFSET=-10"));
    assert_err(&host, "same side as the offset");
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=100 TO=250 OFFSET=10"));
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=200 TO=300 OFFSET=10"));
    assert_err(&host, "overlaps");
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=100 TO=200 OFFSET=10 IN=150"));
    assert_err(&host, "runs off the offset");
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 TO=300 OFFSET=10"));
    assert_err(&host, "needs FROM=");
    with_config(&p, || super::align_widen(&mut host, "Main FROM=100 TO=200 OFFSET=10"));
    assert_err(&host, "not an offset alignment");
    host.errors.clear();
    // Clear what the successful refusal-check add left, then the widening
    // survives a reload between adds.
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 DEL=*"));
    let p = reloaded(&p);
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=100 TO=200 OFFSET=10"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).alignment("Main_offset_5").unwrap().offset_of.unwrap().widenings.len(), 1);
    assert_entities_finite(&host);
}

/// A stored name with spaces at its ends (a real Cad_Test spelling): the
/// typed line trims them, so the command says what is wrong and asks for a
/// rename, as split and join do, rather than "no alignment named". The
/// space can still be typed as `_`.
#[test]
fn names_with_spaces_at_their_ends_say_rename() {
    let p = hunt_project("hunt13-offset-space");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 400.0, 0.0);
    let mut d = saved(&p, "Main");
    d.name = Some("Main ".into());
    p.save_alignment(&d).unwrap();
    p.delete_alignment("Main").unwrap();
    host.errors.clear();
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert_err(&host, "has doubled, leading or trailing spaces, which the typed line can't carry; rename it first");
    assert!(host.errors.last().unwrap().contains("'Main '"), "{:?}", host.errors.last());
    assert!(!host.errors.last().unwrap().contains("No alignment named"), "{:?}", host.errors.last());

    // `_` for the space names it: offset 5 m right of 'Main '.
    host.errors.clear();
    with_config(&p, || super::align_offset(&mut host, "5 Main_"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let child = saved(&p, "Main _offset_5");
    assert_eq!(child.offset_of.as_ref().unwrap().parent, "Main ");

    // The offset alignment with a leading space, for the widening.
    p.delete_alignment("Main _offset_5").unwrap();
    let mut o = child;
    o.name = Some(" Main _offset_5".into());
    p.save_alignment(&o).unwrap();
    host.errors.clear();
    with_config(&p, || super::align_widen(&mut host, "Main _offset_5 FROM=100 TO=200 OFFSET=10"));
    assert_err(&host, "has doubled, leading or trailing spaces, which the typed line can't carry; rename it first");
    assert!(!host.errors.last().unwrap().contains("No alignment named"), "{:?}", host.errors.last());
}

// --- The PI tools ---

#[test]
fn pi_tools_through_a_load() {
    let p = hunt_project("hunt13-pi");
    let mut host = TestHost::new();
    // North 100 m, then east 100 m: the corner PI is at (100, 0).
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,100;100,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let pis = |p: &Project| build::to_pis(&built(&saved(p, "Main"))).unwrap();

    // A curve on the corner: R 30, tangent 30 each side.
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Curve, "Main R=30 AT=0,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "PI Curve");
    assert!(host.infos.last().unwrap().contains("PI 2: R 30.000"), "{:?}", host.infos.last());
    let a = built(&saved(&p, "Main"));
    close(a.length, 187.1238898038469);
    let Element::Curve(c) = a.elements.iter().find(|e| matches!(e, Element::Curve(_))).unwrap() else { panic!() };
    close(c.radius, 30.0);
    close(c.tangent, 30.0);

    // Move the corner (drawing x,y (0,120) is Point (120, 0)): it keeps
    // the curve, whose tangents still fit.
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Move, "Main FROM=0,100 AT=0,120"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Move PI");
    let moved = pis(&p);
    assert_eq!(moved.len(), 3);
    close_pt(moved[1].point, pt(120.0, 0.0));
    assert_eq!(moved[1].radius, Some(30.0));
    // Delete the corner: a straight from the start to the end.
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Delete, "Main AT=0,120"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let gone = built(&saved(&p, "Main"));
    close(gone.length, 141.4213562373095);
    assert_eq!(gone.elements.len(), 1);
    // Insert one back: the new PI is off the straight, so the path bends
    // at it: two legs of √6800 = 82.46211251 m each.
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Insert, "Main AT=20,80"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(pis(&p).len(), 3);
    let kinked = built(&saved(&p, "Main"));
    close(kinked.length, 164.92422502470644);

    // Refusals: an unknown option, a move without FROM, a bad point, and
    // no AT (a pick starts instead).
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Insert, "Main AT=50,50 NOPE=1"));
    assert_err(&host, "Unknown option 'NOPE'");
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Move, "Main AT=10,10"));
    assert_err(&host, "needs FROM=x,y");
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Insert, "Main AT=nan,10"));
    assert_err(&host, "write AT=x,y");
    host.errors.clear();
    let before = host.interactive;
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Insert, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.interactive, before + 1, "a bare tool starts its pick");
    assert_entities_finite(&host);
}

/// A flat TIN at `z`, wide enough to sample the north-then-east test line.
fn flat_ground(name: &str, z: f64) -> SurfaceData {
    let pts = [(-50.0, -50.0), (-50.0, 150.0), (150.0, -50.0), (150.0, 150.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A ground sloping up to the north: elevation `n / 10`, so a profile
/// sampled along a north-south alignment shows which way it was sampled.
fn sloped_ground(name: &str) -> SurfaceData {
    let pts = [(-50.0, -50.0), (-50.0, 250.0), (250.0, -50.0), (250.0, 250.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), n / 10.0))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 360.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A ground sloping up to the east: elevation `e / 10`, so a profile shows
/// which side of the alignment it was sampled on.
fn east_sloped_ground(name: &str) -> SurfaceData {
    let pts = [(-50.0, -50.0), (-50.0, 50.0), (250.0, -50.0), (250.0, 50.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), e / 10.0))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 360.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// The drawn entities carrying `tag`.
fn handles_with(host: &TestHost, tag: &crate::draw::Tag) -> Vec<Handle> {
    host.doc
        .entities()
        .filter(|e| crate::draw::Tag::read(host, e.common().handle).is_some_and(|t| &t == tag))
        .map(|e| e.common().handle)
        .collect()
}

/// The end station of "Main"'s existing-ground profile "EG", as saved.
fn ground_profile_end(p: &Project) -> f64 {
    let project = reloaded(p);
    let eg = project.profiles("Main").into_iter().find(|q| q.name == "EG").expect("EG profile");
    eg.pvis.last().expect("EG has PVIs").station
}

/// A surface profile saved as `RD_PROFILESURF` would, with stale PVIs: the
/// saves below must replace them by sampling the surface along the new
/// alignment.
fn save_ground_profile(p: &Project) {
    p.save_profile(&ProfileData {
        name: "EG".into(),
        alignment: "Main".into(),
        desc: None,
        source: Source::Surface { surface: "EG".into(), offset: 0.0 },
        pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(200.0, 10.0)],
        ..Default::default()
    })
    .unwrap();
}

/// The PI tools save through the version history, so an existing-ground
/// profile is re-sampled and its drawn view follows, as the editor's Save
/// and the PI grips do (bug hunt 42): a PI edit is the same change by
/// another door.
#[test]
fn a_pi_move_resamples_the_ground_profile_and_redraws_its_view() {
    let p = hunt_project("hunt42-pi-resample");
    let mut host = TestHost::new();
    p.save_surface(&flat_ground("EG", 10.0)).unwrap();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,100;100,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    save_ground_profile(&p);
    with_config(&p, || super::profile_view(&mut host, "Main NAME=EGView AT=0:0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let view = crate::draw::Tag::profile_view("EGView");
    let before = handles_with(&host, &view);
    assert!(!before.is_empty(), "the profile view is drawn");

    // Move the corner from drawing (0,100) north to (0,120).
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Move, "Main FROM=0,100 AT=0,120"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let now = built(&saved(&p, "Main"));
    assert!(now.length > 201.0, "the alignment is longer: {}", now.length);
    let last = ground_profile_end(&p);
    assert!((last - now.length).abs() < 1e-6, "the ground profile ends at the new end ({last} vs {})", now.length);
    assert_ne!(handles_with(&host, &view), before, "the drawn profile view was redrawn");
}

/// RD_ALIGNREDRAW applies an outside-edited PI table through the same save:
/// the ground profile is re-sampled and its drawn view follows (bug hunt 42).
#[test]
fn a_pi_table_redraw_resamples_the_ground_profile_and_redraws_its_view() {
    let p = hunt_project("hunt42-redraw-resample");
    let mut host = TestHost::new();
    p.save_surface(&flat_ground("EG", 10.0)).unwrap();
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,100;100,100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    save_ground_profile(&p);
    with_config(&p, || super::profile_view(&mut host, "Main NAME=EGView AT=0:0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let view = crate::draw::Tag::profile_view("EGView");
    let before = handles_with(&host, &view);
    assert!(!before.is_empty(), "the profile view is drawn");

    // A table with the corner moved north, as a spreadsheet edit leaves it.
    let moved = [
        build::Pi::new(Point::new(0.0, 0.0), None),
        build::Pi::new(Point::new(120.0, 0.0), None),
        build::Pi::new(Point::new(100.0, 100.0), None),
    ];
    let temp = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&moved).unwrap(), ..Default::default() }).unwrap();
    pitable::write(&p.pi_table_path("Main"), &build::to_pi_table_with_stations(&temp).unwrap()).unwrap();

    with_config(&p, || super::align_redraw(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let now = built(&saved(&p, "Main"));
    assert!(now.length > 201.0, "the alignment is longer: {}", now.length);
    let last = ground_profile_end(&p);
    assert!((last - now.length).abs() < 1e-6, "the ground profile ends at the new end ({last} vs {})", now.length);
    assert_ne!(handles_with(&host, &view), before, "the drawn profile view was redrawn");
}

/// RD_PIMOVE rebuilds the offsets that follow the alignment; their own PI
/// tables (if any) are kept in step with the rebuild, so the next edit on
/// the offset is not blocked as an unapplied table.
#[test]
fn a_pi_move_keeps_a_following_offsets_pi_table_in_step() {
    let p = hunt_project("hunt21-pitable");
    let mut host = TestHost::new();
    // North 400 m, then east 400 m, with an R 50 curve at the corner.
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,400;400,400"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Curve, "Main R=50 AT=0,400"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // A table of its own on the offset, as RD_ALIGNEDIT leaves one.
    let off = built(&saved(&p, "Main_offset_5"));
    pitable::write(&p.pi_table_path("Main_offset_5"), &build::to_pi_table_with_stations(&off).unwrap()).unwrap();
    // Move the corner: the offset is rebuilt, and its table follows.
    with_config(&p, || super::pi_tool(&mut host, super::PiTool::Move, "Main FROM=0,400 AT=0,450"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let now = built(&saved(&p, "Main_offset_5"));
    let table = pitable::read(&p.pi_table_path("Main_offset_5")).unwrap();
    assert_eq!(pitable::unchanged(&now, &table), Some(true), "the offset's table follows its rebuild");
}

// --- RD_ALIGNSPLIT and RD_ALIGNJOIN ---

#[test]
fn split_and_join_through_a_load() {
    let p = hunt_project("hunt13-split");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 400.0, 0.0);
    with_config(&p, || super::align_split(&mut host, "Main AT=150"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Split Alignment");
    assert!(host.infos.last().unwrap().contains("split 'Main' at 0+150.00"), "{:?}", host.infos.last());
    let p = reloaded(&p);
    assert!(p.alignment("Main").is_err(), "the original is moved away");
    let one = built(&p.alignment("Main 1").unwrap());
    let two = built(&p.alignment("Main 2").unwrap());
    close(one.length, 150.0);
    close(two.length, 250.0);
    close(two.sta_start, 150.0);
    close_pt(two.point_at_station(150.0).unwrap(), pt(150.0, 0.0));
    close(two.sta_end(), 400.0);

    // Join the second onto the first: the straight comes back as one line.
    with_config(&p, || super::align_join(&mut host, "A=Main_1 B=Main_2"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo.last().unwrap(), "Join Alignments");
    let joined = built(&saved(&p, "Main 1"));
    close(joined.length, 400.0);
    assert_eq!(joined.elements.len(), 1, "the two lines merge: {:?}", joined.elements);
    assert!(reloaded(&p).alignment("Main 2").is_err());

    // A split inside a spiral is refused with its station range.
    with_config(&p, || super::align_layout(&mut host, "NAME=Spiral AT=0,0;0,100;100,100 R=50 L=20"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_split(&mut host, "Spiral AT=50"));
    assert_err(&host, "inside a spiral");
    host.errors.clear();
    // A join with a gap names the gap.
    straight(&p, &mut host, "Far", 100.0, 1000.0);
    with_config(&p, || super::align_join(&mut host, "A=Main_1 B=Far"));
    assert_err(&host, "don't meet");

    // With something depending on the split alignment: FORCE is needed,
    // and the offset stays behind as a static alignment.
    let p2 = hunt_project("hunt13-split-force");
    let mut host = TestHost::new();
    straight(&p2, &mut host, "Main", 400.0, 0.0);
    with_config(&p2, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p2, || super::align_split(&mut host, "Main AT=150"));
    assert_err(&host, "used by");
    host.errors.clear();
    with_config(&p2, || super::align_split(&mut host, "Main AT=150 FORCE"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("Left behind, still naming 'Main'")), "{:?}", host.infos);
    let child = reloaded(&p2).alignment("Main_offset_5").unwrap();
    assert!(child.offset_of.is_none(), "the old offset no longer follows");
    assert_entities_finite(&host);
}

// --- Station equations' gaps in the other alignment tools ---

#[test]
fn gap_stations_are_refused_by_split_offset_and_widen() {
    let p = hunt_project("hunt13-gap");
    let mut host = TestHost::new();
    straight(&p, &mut host, "Main", 400.0, 0.0);
    // Where the station is 0+100 it becomes 0+200: 0+100 to 0+200 is the
    // gap and is not on the alignment.
    with_config(&p, || super::align_station(&mut host, "Main EQ=0+100:0+200"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let a = built(&saved(&p, "Main"));
    assert!(a.in_equation_gap(150.0));
    close(a.station_to_internal(150.0), 100.0);

    with_config(&p, || super::align_split(&mut host, "Main AT=0+150"));
    assert_err(&host, "in the gap of a station equation (0+100.00 to 0+200.00); split on a station that exists");
    with_config(&p, || super::align_offset(&mut host, "5 Main FROM=0+150"));
    assert_err(&host, "FROM (0+150.00) is in the gap of a station equation (0+100.00 to 0+200.00)");
    with_config(&p, || super::align_offset(&mut host, "5 Main TO=0+150"));
    assert_err(&host, "TO (0+150.00) is in the gap of a station equation (0+100.00 to 0+200.00)");
    assert!(reloaded(&p).alignment("Main_offset_5").is_err(), "a refused offset saved nothing");
    host.errors.clear();

    // A widening's stations are the parent's too.
    with_config(&p, || super::align_offset(&mut host, "5 Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=0+150 TO=0+300 OFFSET=10"));
    assert_err(&host, "FROM (0+150.00) is in the gap of a station equation on 'Main' (0+100.00 to 0+200.00)");
    with_config(&p, || super::align_widen(&mut host, "Main_offset_5 FROM=0+050 TO=0+150 OFFSET=10"));
    assert_err(&host, "TO (0+150.00) is in the gap of a station equation on 'Main' (0+100.00 to 0+200.00)");
    assert!(reloaded(&p).alignment("Main_offset_5").unwrap().offset_of.unwrap().widenings.is_empty());
}

// --- RD_ALIGNSPEED and RD_ALIGNCHECK ---

#[test]
fn speeds_and_checks_through_a_load() {
    let p = hunt_project("hunt13-check");
    let mut host = TestHost::new();
    // R 50 with 20 m spirals at 80 km/h: sharp, and short spirals.
    with_config(&p, || super::align_layout(&mut host, "NAME=Main S=0 AT=0,0;0,100;100,100 R=50 L=20"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    with_config(&p, || super::align_speed(&mut host, "Main 0=80"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(saved(&p, "Main").design_speeds.len(), 1);
    close(saved(&p, "Main").design_speeds[0].speed_kmh, 80.0);

    host.infos.clear();
    with_config(&p, || super::align_check(&mut host, "Main"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.iter().any(|m| m.contains("design check failure") && !m.contains("(s)") && m.contains("e max 6%")), "{:?}", host.infos);
    assert!(host.infos.iter().any(|m| m.contains("radius") && m.contains("<")), "a curve radius failure: {:?}", host.infos);
    assert!(host.infos.iter().any(|m| m.contains("length") && m.contains("<")), "a spiral length failure: {:?}", host.infos);

    // No design speeds: nothing is checked, and the command says so.
    with_config(&p, || super::align_speed(&mut host, "Main 0=-"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.infos.clear();
    with_config(&p, || super::align_check(&mut host, "Main"));
    assert!(host.infos.iter().any(|m| m.contains("no design speeds")), "{:?}", host.infos);
    // A speed station off the alignment is refused; a speed outside the
    // 20–130 km/h range too.
    with_config(&p, || super::align_speed(&mut host, "Main 9+000=80"));
    assert_err(&host, "not on the alignment");
    with_config(&p, || super::align_speed(&mut host, "Main 0=10"));
    assert_err(&host, "20 to 130 km/h");
}

// --- Real data: Cad_Test through a copy ---

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (a, b) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&a, &b);
        } else {
            std::fs::copy(&a, &b).unwrap();
        }
    }
}

#[test]
fn real_cad_test_alignments_go_through_the_commands_on_a_copy() {
    let Ok(home) = std::env::var("HOME") else { return };
    let src = std::env::var_os("CIVIL_CAD_TEST").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(&home).join("CivilProjects/Cad_Test"));
    if !src.join("align").is_dir() {
        eprintln!("skipped: no Cad_Test project at {}", src.display());
        return;
    }
    let root = civil_engine::test_support::TempDir::new("hunt13-real");
    copy_dir(&src, &root.path().join("Cad_Test"));
    let p = Project::open(root.path(), "Cad_Test").unwrap();
    let names: Vec<String> = reloaded(&p).alignments().into_iter().filter_map(|a| a.name).collect();
    assert!(!names.is_empty(), "Cad_Test has alignments");
    let mut host = TestHost::new();
    let mut offsets = 0;
    for name in &names {
        // Every alignment survives a reverse and stays finite.
        with_config(&p, || super::align_reverse(&mut host, name));
        assert!(host.errors.is_empty(), "{name}: {:?}", host.errors);
        let d = saved(&p, name);
        let a = built(&d);
        assert!(a.length.is_finite() && a.length > 0.0, "{name}: length {}", a.length);
        for (s, _) in a.chords(0.0, 2.0).unwrap().iter().step_by(5) {
            let q = a.point_at_station(a.internal_to_station(*s)).unwrap();
            assert!(q.n.is_finite() && q.e.is_finite(), "{name} at {s}");
        }
        // An offset, where the alignment has no curve too tight for one.
        host.errors.clear();
        with_config(&p, || super::align_offset(&mut host, &format!("5 {name}")));
        match p.alignment(&format!("{name}_offset_5")) {
            Ok(child) => {
                offsets += 1;
                let b = built(&child);
                assert!(b.length > 0.0 && b.length.is_finite(), "{name} offset length {}", b.length);
            }
            Err(_) => {
                assert!(!host.errors.is_empty(), "{name}: the offset failed silently");
            }
        }
        // Design checks run (no speeds: a message, not a failure).
        host.errors.clear();
        with_config(&p, || super::align_check(&mut host, name));
        assert!(host.errors.is_empty(), "{name} check: {:?}", host.errors);
    }
    assert!(offsets > 0, "at least one real alignment takes a 5 m offset");
    assert_entities_finite(&host);
    // The copy exists and holds the reversed data; the original was read
    // only (the copy is the only project this test writes).
    assert!(root.path().join("Cad_Test/align").is_dir());
}
