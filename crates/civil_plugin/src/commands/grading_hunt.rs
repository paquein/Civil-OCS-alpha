// SPDX-License-Identifier: GPL-3.0-or-later
//! Bug hunt 17 (#1954): pads, pad volumes, surface analysis and watersheds
//! at the command level. The typed bodies (`RD_PAD`, `RD_PADVOLUME`,
//! `RD_SURFSTYLE`, `RD_SURFLEGEND`) run on a temporary project through a
//! fake host: nothing is drawn in a real drawing and no window opens. The
//! project is written, then reopened from its files before each check, so
//! everything here goes through a save and a load.

use super::*;
use crate::project::{Project, Settings};
use civil_engine::surface::{Definition, SurfaceData, Tin};
use civil_engine::Point;
use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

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
}

impl TestHost {
    fn new() -> Self {
        Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), errors: Vec::new() }
    }

    /// The entities on a layer.
    fn on_layer(&self, layer: &str) -> Vec<&EntityType> {
        self.doc.entities().filter(|e| e.common().layer == layer).collect()
    }

    /// The value of every text entity on a layer.
    fn texts_on(&self, layer: &str) -> Vec<String> {
        self.on_layer(layer).into_iter().filter_map(|e| match e { EntityType::Text(t) => Some(t.value.clone()), _ => None }).collect()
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
    fn start_interactive(&mut self, _command: Box<dyn InteractiveCommand>) {}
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
    let config = civil_engine::test_support::TempDir::new("ocs-config-hunt17");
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

/// A flat TIN at `z` over a rectangle wide enough for a 20 m pad and its
/// slopes.
fn flat_surface(name: &str, z: f64) -> SurfaceData {
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

/// A plane rising `grade` metres per metre east (z = 100 + grade × easting)
/// over the same rectangle as [`flat_surface`].
fn slope_surface(name: &str, grade: f64) -> SurfaceData {
    let pts = [(-20.0, -100.0), (-20.0, 100.0), (400.0, -100.0), (400.0, 100.0)]
        .iter()
        .map(|&(n, e)| (Point::new(n, e), 100.0 + grade * e))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
}

fn hunt_project(tag: &str) -> Project {
    let p = crate::project::tests::temp_project(tag);
    p.save_surface(&flat_surface("EG", 100.0)).unwrap();
    p
}

/// A closed lightweight square polyline at `z`, its first corner at (n, e)
/// and `size` metres a side, as the drawing holds a footprint.
fn square(host: &mut TestHost, n: f64, e: f64, size: f64, z: f64) -> Handle {
    use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex};
    use ocs_plugin_api::host::codec::types::Vector2;
    let mut lw = LwPolyline::new();
    for (x, y) in [(e, n), (e + size, n), (e + size, n + size), (e, n + size)] {
        lw.add_vertex(LwVertex::with_bulge(Vector2::new(x, y), 0.0));
    }
    lw.elevation = z;
    lw.is_closed = true;
    host.add_entity(EntityType::LwPolyline(lw))
}

fn hex(h: Handle) -> String {
    format!("{:X}", u64::from(h))
}

/// Every drawn entity's coordinates are finite (no NaN or infinity from an
/// empty slope or a surface edge).
fn assert_entities_finite(host: &TestHost) {
    for e in host.doc.entities() {
        match e {
            EntityType::Line(l) => {
                for v in [l.start, l.end] {
                    assert!(v.x.is_finite() && v.y.is_finite() && v.z.is_finite(), "line {v:?}");
                }
            }
            EntityType::LwPolyline(p) => {
                for v in &p.vertices {
                    assert!(v.location.x.is_finite() && v.location.y.is_finite(), "polyline {v:?}");
                }
            }
            EntityType::Polyline3D(p) => {
                for v in &p.vertices {
                    assert!(v.position.x.is_finite() && v.position.y.is_finite() && v.position.z.is_finite(), "3d polyline {v:?}");
                }
            }
            EntityType::Circle(c) => {
                assert!(c.center.x.is_finite() && c.center.y.is_finite() && c.radius.is_finite(), "circle {c:?}");
            }
            EntityType::Text(t) => {
                assert!(t.insertion_point.x.is_finite() && t.insertion_point.y.is_finite(), "text {:?}", t.value);
            }
            _ => {}
        }
    }
}

fn csv_rows(text: &str) -> Vec<Vec<&str>> {
    text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.split(',').collect()).collect()
}

fn field(row: &[&str], i: usize) -> f64 {
    let v: f64 = row[i].parse().unwrap_or_else(|_| panic!("{row:?}"));
    assert!(v.is_finite(), "{row:?}");
    v
}

#[track_caller]
fn close(got: f64, want: f64) {
    assert!((got - want).abs() <= 1e-3, "{got} vs hand {want}");
}

// --- RD_PAD ---

/// The typed pad grades the picked polyline, stores its grading and a
/// surface of its name, draws the footprint, daylight line and projections
/// in one undo group, and prints the cut, fill and area against the ground.
#[test]
fn pad_command_grades_a_picked_footprint() {
    let p = hunt_project("hunt17-pad");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Pad CUT=2 FILL=2", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Create Pad"]);
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("grading 'Pad' to 'EG' (2:1 cut, 2:1 fill): cut 0.000 m³, fill "), "{info}");
    assert!(info.contains("net +"), "{info} (fill is positive)");

    // Saved through the files, with its ground and its own surface.
    let p = reloaded(&p);
    let g = p.grading("Pad").unwrap();
    assert_eq!((g.cut, g.fill, g.step, g.max_dist), (2.0, 2.0, 5.0, 100.0));
    assert_eq!(g.footprint.len(), 4);
    assert!(g.footprint.iter().all(|q| q[2] == 105.0), "{:?}", g.footprint);
    let s = p.surface("Pad").unwrap();
    assert!(matches!(s.definition, Definition::Grading { ref grading } if grading == "Pad"));
    // The surface is the pad and its slopes: it reaches the daylight line
    // 10 m out and no further.
    let (lo, hi) = s.tin.z_range();
    assert!((lo - 100.0).abs() < 1e-6 && (hi - 105.0).abs() < 1e-6, "{lo} to {hi}");

    // Drawn: the footprint, the daylight line, projections and the surface.
    assert_eq!(host.on_layer(draw::LAYER_GRAD_FEAT).len(), 1);
    assert_eq!(host.on_layer(draw::LAYER_GRAD_DAYL).len(), 1);
    assert!(!host.on_layer(draw::LAYER_GRAD_PROJ).is_empty());
    assert_entities_finite(&host);

    // The printed volumes are the engine's own, on the stored grading.
    let (gr, ground) = super::grading::grade_of(&p, &g).unwrap();
    let (cut, fill, area) = civil_engine::grading::volumes(&gr, &ground.tin);
    assert!(cut.abs() < 1e-9, "{cut}");
    assert!(fill > 0.0 && area > 0.0, "{fill} {area}");
    let printed: f64 = info.split("fill ").nth(1).and_then(|s| s.split(' ').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{info}"));
    close(printed, fill);
    let printed_area: f64 = info.split("over ").nth(1).and_then(|s| s.split(' ').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{info}"));
    close(printed_area, area);

    // LIST names it; running it again by name changes its slopes.
    let mut host = TestHost::new();
    with_config(&p, || super::pad(&mut host, "LIST"));
    assert!(host.infos.iter().any(|m| m.contains("Pad: to 'EG', 2:1 cut, 2:1 fill, 4 footprint points")), "{:?}", host.infos);
    with_config(&p, || super::pad(&mut host, "Pad CUT=3"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).grading("Pad").unwrap().cut, 3.0);
}

/// A pad named with an underscore keeps the underscore when the name is the
/// positional word: names are stored as typed, and `_` reads as a space only
/// in lookups. The NAME= spelling reads `_` as a space, as the dialog's
/// line does.
#[test]
fn pad_command_names_and_their_underscores() {
    let p = hunt_project("hunt17-pad-name");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Lot_2", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).gradings()[0].name, "Lot 2");

    let mut host = TestHost::new();
    let h = square(&mut host, 100.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("Lot_3 #{} SURF=EG", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let names: Vec<String> = reloaded(&p).gradings().into_iter().map(|g| g.name).collect();
    assert_eq!(names, ["Lot 2", "Lot_3"], "the positional word is stored as typed");
}

// --- RD_PADVOLUME ---

/// Cut, fill, net and area by hand: the report writes the grading's engine
/// volumes, the factors multiply them, and `*` writes a total row. A pad 5 m
/// above flat ground fills only.
#[test]
fn pad_volume_command_writes_engine_volumes_and_factors() {
    let p = hunt_project("hunt17-vol");
    // A raised pad and a cut pad, 100 m apart.
    let mut host = TestHost::new();
    let raised = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    let cut = square(&mut host, 100.0, 0.0, 20.0, 95.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Raised", hex(raised))));
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Cut", hex(cut))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let p = reloaded(&p);
    let vols = |name: &str| {
        let g = p.grading(name).unwrap();
        let (gr, ground) = super::grading::grade_of(&p, &g).unwrap();
        civil_engine::grading::volumes(&gr, &ground.tin)
    };
    let (rc, rf, ra) = vols("Raised");
    let (cc, cf, ca) = vols("Cut");
    assert!(rc.abs() < 1e-6 && rf > 0.0, "raised: {rc} {rf}");
    assert!(cf.abs() < 1e-6 && cc > 0.0, "cut: {cc} {cf}");

    let mut host = TestHost::new();
    with_config(&p, || super::pad_volume(&mut host, "Raised CUT=1.2 FILL=0.8"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Raised_Volume.csv")).unwrap();
    let rows = csv_rows(&text);
    assert_eq!(rows.len(), 1, "{text}");
    let r = &rows[0];
    assert_eq!((r[0], r[1]), ("Raised", "EG"));
    close(field(r, 4), 0.0); // offset
    close(field(r, 5), ra);
    close(field(r, 6), rc);
    close(field(r, 7), rf);
    close(field(r, 8), 1.2);
    close(field(r, 9), 0.8);
    close(field(r, 10), rc * 1.2);
    close(field(r, 11), rf * 0.8);
    close(field(r, 12), rf * 0.8 - rc * 1.2);

    // All pads: a row each and a total row.
    let mut host = TestHost::new();
    with_config(&p, || super::pad_volume(&mut host, "*"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let text = std::fs::read_to_string(p.dir.join("reports/Gradings_Volume.csv")).unwrap();
    let rows = csv_rows(&text);
    assert_eq!(rows.len(), 3, "{text}");
    let total = &rows[2];
    assert_eq!(total[0], "Total");
    close(field(total, 5), ra + ca);
    close(field(total, 6), rc + cc);
    close(field(total, 7), rf + cf);
    close(field(total, 12), (rf + cf) - (rc + cc));
}

/// With every pad failing to grade (its ground surface file gone), `*`
/// writes no report and says so rather than a zero total.
#[test]
fn pad_volume_all_failing_writes_nothing() {
    let p = hunt_project("hunt17-vol-gone");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Pad", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    // The ground goes behind the grading's back (a hand edit, or a file
    // removed outside the commands).
    std::fs::remove_file(p.dir.join("surface/EG.json")).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::pad_volume(&mut host, "*"));
    assert!(!host.errors.is_empty(), "every pad failed, so the command says so: {:?}", host.infos);
    assert!(!p.dir.join("reports/Gradings_Volume.csv").exists(), "a report of nothing was written");
}

// --- RD_SURFSTYLE: analysis and watersheds ---

/// A plane rising 10 % east: two triangles, mean elevations 96.67 and
/// 103.33, slope 10 % on both, downhill due west (270°). Elevation ranges
/// split it at 100 into equal halves; the legend's areas are the hand
/// halves of the 420 m × 200 m surface (42 000 m² each).
#[test]
fn surf_style_analysis_hand_values() {
    let p = crate::project::tests::temp_project("hunt17-style");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=elevation RANGES=2 CONTOURS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("ANALYSIS=Elevation RANGES=2"), "{out}");
    assert!(out.contains("1: 96.67 to 100.00"), "{out}");
    assert!(out.contains("2: 100.00 to 103.33"), "{out}");
    assert!(out.matches(" 1 triangles").count() == 2, "{out}");
    // One solid per triangle, in the range colours.
    let solids: Vec<_> = host.on_layer(draw::LAYER_TOPO_ANLS).into_iter().filter_map(|e| match e { EntityType::Solid(s) => Some(s), _ => None }).collect();
    assert_eq!(solids.len(), 2, "{solids:?}");
    for (k, s) in solids.iter().enumerate() {
        let (r, g, b) = draw::analysis_color(civil_engine::surface::AnalysisKind::Elevation, k, 2);
        assert_eq!(s.common.color, ocs_plugin_api::host::codec::types::Color::Rgb { r, g, b }, "triangle {k}");
    }

    // The legend table: the same ranges, 42 000 m² each (half the surface).
    // Unlike the classification bounds (triangle means), its outer bounds
    // are the surface's own lowest and highest points, 90 and 110.
    host.infos.clear();
    with_config(&p, || super::surf_legend(&mut host, "EG AT=0,0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let texts = host.texts_on(draw::LAYER_SURF_LEGD);
    for want in ["Elevation Analysis — EG", "90.00", "100.00", "110.00", "42000.00", "50.00"] {
        assert!(texts.iter().any(|t| t == want), "missing {want:?}: {texts:?}");
    }
    assert_eq!(texts.iter().filter(|t| *t == "42000.00").count(), 2, "{texts:?}");
    // The table is saved with the style and drawn on a redraw.
    let p2 = reloaded(&p);
    assert_eq!(p2.surface("EG").unwrap().style.legend, Some([0.0, 0.0]));

    // Slope and direction.
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=slope RANGES=4"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("ANALYSIS=Slope"), "{out}");
    assert!(out.contains("10.00 to 10.00 %"), "{out}");
    assert!(out.contains(" 2 triangles"), "{out}");
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=direction RANGES=4"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("ANALYSIS=Direction"), "{out}");
    // Downhill west: azimuth 270, the last quarter.
    assert!(out.contains("4: 270.00 to 360.00°"), "{out}");
    assert!(out.contains(" 2 triangles"), "{out}");

    // User breaks: 100 splits the same plane in two. The elevation bounds
    // are the surface's own (90 to 110) when breaks are given.
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=elevation BREAKS=100"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("BREAKS=100"), "{out}");
    assert!(out.contains("1: 90.00 to 100.00") && out.contains("2: 100.00 to 110.00"), "{out}");
}

/// Bands need an elevation analysis; BREAKS and RANGES need an analysis;
/// breaks must go up. Nothing is saved on a refusal.
#[test]
fn surf_style_analysis_refusals() {
    let p = crate::project::tests::temp_project("hunt17-style-bad");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    for (line, want) in [
        ("EG BANDS=on", "BANDS=on needs an elevation analysis"),
        ("EG CONTOURCOLOR=range", "CONTOURCOLOR=range needs an elevation analysis"),
        ("EG RANGES=4", "RANGES needs an analysis"),
        ("EG BREAKS=100", "BREAKS needs an analysis"),
        ("EG ANALYSIS=elevation BREAKS=100,100", "break values must go up"),
        ("EG ANALYSIS=elevation BREAKS=100,90", "break values must go up"),
        ("EG ANALYSIS=sides", "use elevation, slope, direction, cutfill or off"),
        ("EG ANALYSIS=cutfill", "ANALYSIS=cutfill needs a volume surface"),
        ("EG ANALYSIS=elevation RANGES=0", "use 1 to 64"),
        ("EG ANALYSIS=elevation RANGES=65", "use 1 to 64"),
        ("EG ANALYSIS=direction BREAKS=90,400", "direction breaks are azimuths in degrees, from 0 to 360"),
        ("EG ANALYSIS=direction BREAKS=-10,90", "direction breaks are azimuths in degrees, from 0 to 360"),
    ] {
        let mut host = TestHost::new();
        with_config(&p, || super::surf_style(&mut host, line));
        assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{line}: {:?}", host.errors);
    }
    assert_eq!(reloaded(&p).surface("EG").unwrap().style, Default::default());
}

/// POINTS is off by default; on draws one tagged point entity per TIN
/// vertex on C-TOPO-PNTS at its elevation, and off erases them again.
#[test]
fn surf_style_points_draw_the_tin_vertices() {
    let p = crate::project::tests::temp_project("surfstyle-points");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG TRIANGLES=on"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.on_layer(draw::LAYER_TOPO_PNTS).is_empty(), "off by default");
    assert!(!reloaded(&p).surface("EG").unwrap().style.points);

    with_config(&p, || super::surf_style(&mut host, "EG POINTS=on"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(reloaded(&p).surface("EG").unwrap().style.points);
    let pts: Vec<_> = host.on_layer(draw::LAYER_TOPO_PNTS).into_iter().filter_map(|e| match e { EntityType::Point(p) => Some(p), _ => None }).collect();
    assert_eq!(pts.len(), 4, "{pts:?}");
    // Drawing x is the easting; z = 100 + 0.1·E.
    assert!(pts.iter().all(|q| (q.location.x.abs() - 100.0).abs() < 1e-9 && (q.location.z - (100.0 + 0.1 * q.location.x)).abs() < 1e-9), "{pts:?}");
    // A redraw replaces them: still one per vertex.
    with_config(&p, || super::surf_style(&mut host, "EG POINTS=on MINOR=2"));
    assert_eq!(host.on_layer(draw::LAYER_TOPO_PNTS).len(), 4);

    with_config(&p, || super::surf_style(&mut host, "EG POINTS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.on_layer(draw::LAYER_TOPO_PNTS).is_empty(), "off erases them");
    assert!(!host.on_layer(draw::LAYER_TOPO_TIN).is_empty(), "the rest stays");
}

/// WATERSHEDS=on draws the basins' outlets and divides and prints the count
/// by kind; on a tilted plane both triangles drain west across the border.
#[test]
fn surf_style_watersheds_hand_values() {
    let p = crate::project::tests::temp_project("hunt17-ws");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG WATERSHEDS=on CONTOURS=off TRIANGLES=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("watersheds: 1 basin: 1 boundary segment"), "{out}");
    // The outlet runs along the west border (eastings -100), at z 90.
    let wout: Vec<_> = host.on_layer(draw::LAYER_TOPO_WOUT).into_iter().filter_map(|e| match e { EntityType::Polyline3D(p) => Some(p), _ => None }).collect();
    assert_eq!(wout.len(), 1, "{wout:?}");
    assert_eq!(wout[0].vertices.len(), 2, "{:?}", wout[0]);
    assert!(wout[0].vertices.iter().all(|v| (v.position.x + 100.0).abs() < 1e-9 && (v.position.z - 90.0).abs() < 1e-9), "{:?}", wout[0]);
    // No divides: one basin.
    assert!(host.on_layer(draw::LAYER_TOPO_WSHD).is_empty());

    // A bowl drains into its lowest point: a depression, marked by a 1 m
    // circle at the centre.
    let pts = [(-20.0, -20.0, 110.0), (-20.0, 20.0, 110.0), (20.0, -20.0, 110.0), (20.0, 20.0, 110.0), (0.0, 0.0, 100.0)]
        .iter()
        .map(|&(n, e, z)| (Point::new(n, e), z))
        .collect::<Vec<_>>();
    let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
    p.save_surface(&SurfaceData { name: "Bowl".into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "Bowl WATERSHEDS=on CONTOURS=off TRIANGLES=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.join("\n").contains("watersheds: 1 basin: 1 depression"), "{:?}", host.infos);
    let circles: Vec<_> = host.on_layer(draw::LAYER_TOPO_WOUT).into_iter().filter_map(|e| match e { EntityType::Circle(c) => Some(c), _ => None }).collect();
    assert_eq!(circles.len(), 1, "{circles:?}");
    assert!((circles[0].center.x).abs() < 1e-9 && (circles[0].center.y).abs() < 1e-9 && (circles[0].radius - 1.0).abs() < 1e-9, "{:?}", circles[0]);

    // Off turns them off and erases what was drawn.
    let before = host.doc.entities().count();
    with_config(&p, || super::surf_style(&mut host, "Bowl WATERSHEDS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.doc.entities().count() < before || host.on_layer(draw::LAYER_TOPO_WOUT).is_empty());
}

/// A pad raised far above the ground, out of its slope lines' reach: every
/// projection warns, the surface ends where they did, and the message says
/// the volumes are short.
#[test]
fn pad_command_warns_when_slopes_do_not_reach_the_ground() {
    let p = hunt_project("hunt17-pad-warn");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 400.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=High MAXDIST=50", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("a projection no daylight within 50 m from"), "{out}");
    assert!(out.contains("more projections didn't reach the ground"), "{out}");
    // A red circle and a note on C-GRAD-WARN per warning.
    let warns = host.on_layer(draw::LAYER_GRAD_WARN).len();
    assert!(warns > 0 && warns.is_multiple_of(2), "{warns}");
    assert_entities_finite(&host);
    // RD_PADVOLUME says the volumes are short.
    let mut host = TestHost::new();
    with_config(&p, || super::pad_volume(&mut host, "High"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.join("\n").contains("slopes don't reach the ground, so this is short"), "{:?}", host.infos);
}

/// RD_PAD DEL= removes the grading and its surface (files kept), in one
/// undo group, and a name that is not there is refused.
#[test]
fn pad_command_deletes_a_grading_and_its_surface() {
    let p = hunt_project("hunt17-pad-del");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Pad", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    host.undo.clear();
    with_config(&p, || super::pad(&mut host, "DEL=Pad"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Create Pad"]);
    let p = reloaded(&p);
    assert!(p.grading("Pad").is_err());
    assert!(p.surface("Pad").is_err());
    assert!(p.dir.join("grading/deleted/Pad.json").exists());
    assert!(p.dir.join("grading/deleted/Pad.surface.json").exists(), "the grading's surface is kept beside it");
    let mut host = TestHost::new();
    with_config(&p, || super::pad(&mut host, "DEL=Pad"));
    assert!(host.errors.last().unwrap().contains("No grading named 'Pad'"), "{:?}", host.errors);
}

/// A footing at elevation 0 needs ELEV=0 typed: the command refuses the
/// silent flat-at-0 pad, as it refuses a slope of 0 and a name already
/// taken by a surface.
#[test]
fn pad_command_refusals() {
    let p = hunt_project("hunt17-pad-bad");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 0.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG", hex(h))));
    assert!(host.errors.last().unwrap().contains("The footprint is at elevation 0"), "{:?}", host.errors);
    host.errors.clear();
    for (line, want) in [
        ("X=1", "Unknown option 'X'"),
        ("CUT=0", "CUT=0: needs a number above 0"),
        ("FILL=-2", "FILL=-2: needs a number above 0"),
        ("STEP=0", "STEP=0: needs a number above 0"),
        ("MAXDIST=nan", "MAXDIST=nan: needs a number above 0"),
        ("ELEV=nan", "ELEV=nan: needs an elevation"),
        ("SURF=Nope", "No surface named 'Nope'"),
    ] {
        host.errors.clear();
        with_config(&p, || super::pad(&mut host, &format!("{line} #{}", hex(h))));
        assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{line}: {:?}", host.errors);
    }
    // A name already a surface's.
    host.errors.clear();
    with_config(&p, || super::pad(&mut host, &format!("NAME=EG #{}", hex(h))));
    assert!(host.errors.last().unwrap().contains("There is already a surface named 'EG'"), "{:?}", host.errors);
}

/// RD_PAD BALANCE moves the pad to cut = fill × factor and says by how much;
/// on a sloping ground the reported volumes are the balanced ones.
#[test]
fn pad_command_balances_against_a_sloping_ground() {
    let p = crate::project::tests::temp_project("hunt17-balance");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Pad BALANCE", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("balanced (cut = fill × 1) by moving it"), "{out}");
    let p = reloaded(&p);
    let g = p.grading("Pad").unwrap();
    assert!(g.raise != 0.0, "a slope needs a move");
    let (gr, ground) = super::grading::grade_of(&p, &g).unwrap();
    let (cut, fill, _) = civil_engine::grading::volumes(&gr, &ground.tin);
    assert!((cut - fill).abs() <= 1e-3 * (1.0 + cut.max(fill)), "cut {cut} vs fill {fill}");
    // Factor 2: cut = 2 × fill.
    let mut host = TestHost::new();
    with_config(&p, || super::pad(&mut host, "Pad BALANCE=2"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let out = host.infos.join("\n");
    assert!(out.contains("balanced (cut = fill × 2)"), "{out}");
    let p = reloaded(&p);
    let g = p.grading("Pad").unwrap();
    let (gr, ground) = super::grading::grade_of(&p, &g).unwrap();
    let (cut, fill, _) = civil_engine::grading::volumes(&gr, &ground.tin);
    assert!((cut - 2.0 * fill).abs() <= 1e-3 * (1.0 + cut.max(fill)), "cut {cut} vs 2 × fill {fill}");
}

/// Bands fill the analysis ranges with solid hatches whose pieces are the
/// same clipped triangles the legend's areas count; the legend needs an
/// analysis, and AT=off removes it.
#[test]
fn surf_style_bands_and_legend() {
    let p = crate::project::tests::temp_project("hunt17-bands");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=elevation RANGES=2 BANDS=on CONTOURS=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let s = reloaded(&p).surface("EG").unwrap();
    let a = s.style.analysis.clone().unwrap();
    let expected: usize = s.tin.analysis_pieces(&a).iter().map(|v| v.len()).sum();
    assert!(expected >= 2, "{expected}");
    assert_eq!(host.on_layer(draw::LAYER_TOPO_BAND).len(), expected);
    assert!(host.on_layer(draw::LAYER_TOPO_ANLS).is_empty(), "banding replaces whole-triangle colouring");

    // The legend needs the analysis; with it, AT places it and AT=off
    // removes it.
    let mut host = TestHost::new();
    with_config(&p, || super::surf_legend(&mut host, "EG AT=0,0"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).surface("EG").unwrap().style.legend, Some([0.0, 0.0]));
    with_config(&p, || super::surf_legend(&mut host, "EG AT=off"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).surface("EG").unwrap().style.legend, None);

    // A surface with no analysis: placing a legend is refused.
    let p2 = crate::project::tests::temp_project("hunt17-bands-none");
    p2.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p2, || super::surf_legend(&mut host, "EG AT=0,0"));
    assert!(host.errors.last().unwrap().contains("has no analysis"), "{:?}", host.errors);
    assert!(p2.surface("EG").unwrap().style.legend.is_none());
    // And a bad corner is refused.
    with_config(&p2, || super::surf_legend(&mut host, "EG AT=x,y"));
    assert!(!host.errors.is_empty(), "a bad corner is refused");
}

/// A stored section-style analysis keeps its breaks when the same kind is
/// chosen again, and drops them when another kind is: a new kind's breaks
/// would be in other units.
#[test]
fn surf_style_analysis_keeps_or_drops_breaks() {
    let p = crate::project::tests::temp_project("hunt17-breaks");
    p.save_surface(&slope_surface("EG", 0.1)).unwrap();
    let mut host = TestHost::new();
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=elevation BREAKS=95,105"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(reloaded(&p).surface("EG").unwrap().style.analysis.unwrap().breaks, Some(vec![95.0, 105.0]));
    // Same kind again keeps them (RANGES doesn't touch them).
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=elevation RANGES=3"));
    assert_eq!(reloaded(&p).surface("EG").unwrap().style.analysis.unwrap().breaks, Some(vec![95.0, 105.0]));
    // Another kind drops them.
    with_config(&p, || super::surf_style(&mut host, "EG ANALYSIS=slope"));
    let a = reloaded(&p).surface("EG").unwrap().style.analysis.unwrap();
    assert_eq!((a.kind, a.breaks), (civil_engine::surface::AnalysisKind::Slope, None));
}

// --- RD_PAD … PASTE= (RP4 step 5) ---

/// `PASTE=<name>` makes a finished ground: a new surface, the ground with
/// the pad pasted in. The ground itself is not changed, the whole command
/// is one undo group, and the same pad's next `PASTE=` makes it again.
#[test]
fn pad_paste_makes_a_finished_ground_and_leaves_the_ground() {
    let p = hunt_project("night4-pad-paste");
    let eg_before = p.surface("EG").unwrap();
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    with_config(&p, || super::pad(&mut host, &format!("#{} SURF=EG NAME=Pad PASTE=Finished_Ground", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert_eq!(host.undo, ["Create Pad"], "one undo group");
    let info = host.infos.last().unwrap().clone();
    assert!(info.contains("finished ground 'Finished Ground' made: 'EG' with pad 'Pad' pasted in"), "{info}");
    assert!(info.contains("'EG' itself is unchanged"), "{info}");

    let p = reloaded(&p);
    assert_eq!(p.surface("EG").unwrap(), eg_before, "the ground is untouched");
    let fg = p.surface("Finished Ground").unwrap();
    assert_eq!(fg.definition, Definition::Tin);
    assert!(fg.edits.is_empty() && fg.boundaries.is_empty() && fg.base.is_none());
    assert_eq!(fg.desc.as_deref(), Some("Finished ground: 'EG' with grading 'Pad' pasted (RD_PAD … PASTE=)"));
    // The pad top inside the footprint, the pad's slope on it, the ground
    // beyond the daylight line; and it covers what the ground covers.
    let pad = p.surface("Pad").unwrap();
    let z = |s: &SurfaceData, n: f64, e: f64| s.tin.elevation_at(Point::new(n, e));
    close(z(&fg, 10.0, 10.0).unwrap(), 105.0);
    close(z(&fg, 10.0, -4.0).unwrap(), z(&pad, 10.0, -4.0).unwrap());
    assert!(z(&fg, 10.0, -4.0).unwrap() > 100.5);
    let hi = eg_before.tin.vertices.iter().fold([f64::NEG_INFINITY; 2], |hi, v| [hi[0].max(v[0]), hi[1].max(v[1])]);
    close(z(&fg, hi[0] - 1.0, hi[1] - 1.0).unwrap(), z(&eg_before, hi[0] - 1.0, hi[1] - 1.0).unwrap());
    close(fg.tin.area(), eg_before.tin.area());

    // Changing the pad with PASTE= again replaces the finished ground.
    let mut host = TestHost::new();
    with_config(&p, || super::pad(&mut host, "Pad ELEV=103 PASTE=Finished_Ground"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    assert!(host.infos.last().unwrap().contains("finished ground 'Finished Ground' made again"), "{:?}", host.infos);
    let p = reloaded(&p);
    close(z(&p.surface("Finished Ground").unwrap(), 10.0, 10.0).unwrap(), 103.0);
    assert_eq!(p.surface("EG").unwrap(), eg_before);
    // Without PASTE= the pad changes and the finished ground stays as it was.
    with_config(&p, || super::pad(&mut host, "Pad ELEV=104"));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    close(z(&reloaded(&p).surface("Finished Ground").unwrap(), 10.0, 10.0).unwrap(), 103.0);
}

/// A `PASTE=` name that is the ground, the pad, or any surface this pad's
/// PASTE= did not make (or one changed since) is refused before anything
/// is made or changed.
#[test]
fn pad_paste_refusals_change_nothing() {
    let p = hunt_project("night4-pad-paste-bad");
    let mut host = TestHost::new();
    let h = square(&mut host, 0.0, 0.0, 20.0, 105.0);
    let files = |p: &Project| {
        let mut v: Vec<String> = p.surfaces().into_iter().map(|s| s.name).chain(p.gradings().into_iter().map(|g| format!("grading {}", g.name))).collect();
        v.sort();
        v
    };
    let before = files(&p);
    for (line, want) in [
        ("SURF=EG NAME=Pad PASTE=EG", "that is the ground itself"),
        ("SURF=EG NAME=Pad PASTE=eg", "that is the ground itself"),
        ("SURF=EG NAME=Pad PASTE=Pad", "that is the pad's own surface"),
    ] {
        host.errors.clear();
        with_config(&p, || super::pad(&mut host, &format!("{line} #{}", hex(h))));
        assert!(host.errors.last().is_some_and(|e| e.contains(want)), "{line}: {:?}", host.errors);
        assert_eq!(files(&reloaded(&p)), before, "{line}: nothing made");
        assert!(host.undo.is_empty(), "{line}");
    }
    for line in ["LIST PASTE=FG", "DEL=Pad PASTE=FG"] {
        host.errors.clear();
        with_config(&p, || super::pad(&mut host, line));
        assert!(host.errors.last().is_some_and(|e| e.contains("PASTE= goes with making or changing a pad")), "{line}: {:?}", host.errors);
    }
    // Another surface of that name: refused, and it is not replaced.
    let mut other = p.surface("EG").unwrap();
    other.name = "FG".into();
    p.save_surface(&other).unwrap();
    host.errors.clear();
    with_config(&p, || super::pad(&mut host, &format!("SURF=EG NAME=Pad PASTE=FG #{}", hex(h))));
    assert!(host.errors.last().is_some_and(|e| e.contains("surface 'FG' exists and is not the finished ground this pad made")), "{:?}", host.errors);
    let p = reloaded(&p);
    assert!(p.gradings().is_empty(), "the pad is not made either");
    assert_eq!(p.surface("FG").unwrap(), other);

    // A finished ground the user changed since (here: its description) is
    // not replaced by the pad's next PASTE=; the pad is not changed either.
    host.errors.clear();
    with_config(&p, || super::pad(&mut host, &format!("SURF=EG NAME=Pad PASTE=Done #{}", hex(h))));
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let mut done = p.surface("Done").unwrap();
    done.desc = Some("mine now".into());
    p.save_surface(&done).unwrap();
    with_config(&p, || super::pad(&mut host, "Pad ELEV=103 PASTE=Done"));
    assert!(host.errors.last().is_some_and(|e| e.contains("or it has been changed since")), "{:?}", host.errors);
    let p = reloaded(&p);
    assert_eq!(p.grading("Pad").unwrap().elev, None);
    assert_eq!(p.surface("Done").unwrap(), done);
}
