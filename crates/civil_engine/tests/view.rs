// SPDX-License-Identifier: LGPL-2.1-or-later
//! The alignment editor window's view model: the plan layers it draws, the
//! element table linked to them, and the view-only message.

use civil_engine::alignment::build::{self, Pi};
use civil_engine::alignment::data::StaEquationData;
use civil_engine::alignment::{Alignment, AlignmentData, Element, ElementData, Rotation, SpiralData};
use civil_engine::points::{CogoPoint, PointStore};
use civil_engine::profile::{Pvi, ProfileData, Source, VCurve};
use civil_engine::project::Project;
use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};
use civil_engine::view::{
    design_profiles, existing_ground, read_drawing_lines, AlignmentView, ElementKind, Layer, ProfileElementKind,
    ProfileView, STROKE_SAGITTA,
};
use civil_engine::Point;

mod common;

use common::temp;

fn line(name: &str, pis: &[(f64, f64)]) -> AlignmentData {
    let pis: Vec<Pi> = pis.iter().map(|&(n, e)| Pi::new(Point::new(n, e), None)).collect();
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

/// A line, an entry spiral, a curve, an exit spiral and a line.
fn curved(name: &str) -> AlignmentData {
    let pis = vec![
        Pi::new(Point::new(0.0, 0.0), None),
        Pi { point: Point::new(100.0, 0.0), radius: Some(40.0), spiral_in: 15.0, spiral_out: 15.0, ..Default::default() },
        Pi::new(Point::new(100.0, 100.0), None),
    ];
    AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
}

fn point(number: u32, n: f64, e: f64, z: Option<f64>) -> CogoPoint {
    CogoPoint { number, name: None, northing: n, easting: e, elevation: z, desc: String::new(), layer: None }
}

/// The project file round trip loses up to an ulp (serde_json parses
/// floats without `float_roundtrip`), so geometry read back from the
/// project is compared in metres, not bit for bit.
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn close_at(a: Point, b: Point) -> bool {
    a.distance(b) < 1e-6
}

fn close_opt(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => close(a, b),
        _ => false,
    }
}

/// A plane z = 100 + n over a 10 m square: contours 101–109 cross it, and
/// 105 is a major contour at the style's default 1 m / 5 m intervals.
fn write_plane(project: &Project) {
    let tin = Tin {
        vertices: vec![[0.0, 0.0, 100.0], [0.0, 10.0, 100.0], [10.0, 10.0, 110.0], [10.0, 0.0, 110.0]],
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
    let dir = project.dir.join("surface");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Ground.json"), serde_json::to_string(&s).unwrap()).unwrap();
}

fn layers(view: &AlignmentView) -> Vec<&Layer> {
    view.layers.iter().collect()
}

/// The element stroke the row links to.
fn stroke<'a>(view: &'a AlignmentView, row: usize) -> &'a [Point] {
    match &view.layers[view.layers.len() - 1] {
        Layer::EditedAlignment { elements } => {
            let e = elements.iter().find(|e| e.element == view.elements[row].index).expect("every row has its stroke");
            &e.points
        }
        _ => panic!("the top layer is the edited alignment"),
    }
}

#[test]
fn layers_cover_the_project_bottom_to_top() {
    let p = temp("layers");
    let main_data = line("Main", &[(0.0, 0.0), (100.0, 0.0), (200.0, 0.0)]);
    let main = Alignment::new(&main_data).unwrap();
    p.save_alignment(&main_data).unwrap();
    p.save_alignment(&line("Other", &[(0.0, 5.0), (0.0, 105.0)])).unwrap();
    write_plane(&p);
    let store = PointStore { points: vec![point(1, 10.0, 20.0, Some(5.0)), point(2, 30.0, 40.0, None)], groups: Vec::new(), ..Default::default() };
    std::fs::write(p.dir.join("points.json"), serde_json::to_string(&store).unwrap()).unwrap();

    let lines_path = p.dir.join("drawing-lines.json");
    std::fs::write(
        &lines_path,
        r#"{"lines":[
            {"points":[[0,0],[10,0]],"layer":"PROP"},
            {"points":[[0,0],[10,0],[10,10],[0,0]],"closed":true}
        ]}"#,
    )
    .unwrap();

    let view = AlignmentView::build(&p, "Main", Some(&lines_path)).unwrap();
    assert_eq!(view.name, "Main");
    assert!(view.can_edit, "{:?}", view.message);
    assert_eq!(view.message, None);

    let all = layers(&view);
    assert_eq!(all.len(), 6, "images, lines, contours, points, one other alignment, the edit");
    assert!(matches!(all[0], Layer::Images { images } if images.is_empty()));
    match all[1] {
        Layer::DrawingLines { lines } => {
            assert_eq!(lines.len(), 2);
            assert_eq!(lines[0].points, [Point::new(0.0, 0.0), Point::new(10.0, 0.0)]);
            assert_eq!(lines[0].layer.as_deref(), Some("PROP"));
            assert!(!lines[0].closed);
            assert!(lines[1].closed);
            assert_eq!(lines[1].points.len(), 3, "the repeated first point is dropped");
        }
        _ => panic!("layer 1 is the drawing lines"),
    }
    match all[2] {
        Layer::Contours { surface, lines } => {
            assert_eq!(surface, "Ground");
            assert!(lines.iter().any(|l| l.elevation == 105.0 && l.major), "105 is a major contour");
            assert!(lines.iter().any(|l| l.elevation == 101.0 && !l.major));
            // A contour line crosses the 10 m square from edge to edge.
            let l = lines.iter().find(|l| l.elevation == 105.0).unwrap();
            assert!(l.line.points.len() >= 2);
        }
        _ => panic!("layer 2 is the surface contours"),
    }
    match all[3] {
        Layer::Points { points } => {
            assert_eq!(points.len(), 2);
            assert_eq!(points.iter().map(|p| p.number).collect::<Vec<_>>(), [1, 2]);
            assert_eq!(points[0].at, Point::new(10.0, 20.0));
            assert_eq!(points[0].elevation, Some(5.0));
            assert_eq!(points[1].elevation, None);
        }
        _ => panic!("layer 3 is the points"),
    }
    match all[4] {
        Layer::OtherAlignment { name, line } => {
            assert_eq!(name, "Other");
            assert_eq!(line.points.first(), Some(&Point::new(0.0, 5.0)));
            assert_eq!(line.points.last(), Some(&Point::new(0.0, 105.0)));
            assert!(!line.closed);
        }
        _ => panic!("layer 4 is the other alignment"),
    }
    match all[5] {
        Layer::EditedAlignment { elements } => {
            assert_eq!(elements.len(), view.elements.len());
            assert_eq!(elements.len(), 2, "Main is two lines");
            for (i, e) in elements.iter().enumerate() {
                assert_eq!(e.element, i);
                assert_eq!(e.points.len(), 2, "a line's stroke is its two ends");
                assert!(close_at(*e.points.first().unwrap(), main.elements[i].start()));
                assert!(close_at(*e.points.last().unwrap(), main.elements[i].end()));
            }
        }
        _ => panic!("layer 5 is the edited alignment"),
    }
}

#[test]
fn element_table_rows_link_to_their_geometry() {
    let p = temp("rows");
    let data = curved("Main");
    p.save_alignment(&data).unwrap();
    let a = Alignment::new(&data).unwrap();
    let view = AlignmentView::build(&p, "Main", None).unwrap();
    assert!(view.can_edit, "{:?}", view.message);
    assert_eq!(view.elements.len(), a.elements.len());
    assert!(view.elements.len() >= 5, "line, spiral, curve, spiral, line: {:?}", view.elements);

    for (i, (row, e)) in view.elements.iter().zip(&a.elements).enumerate() {
        assert_eq!(row.index, i, "rows keep the alignment's element order");
        assert_eq!(row.kind.type_name(), e.type_name());
        assert!(close(row.length, e.length()), "row {i} length");
        assert!(close(row.sta_start, e.sta_start()), "row {i} start station");
        assert!(close(row.sta_end, a.internal_to_station(a.station_to_internal(e.sta_start()) + e.length())), "row {i} end station");
        // The stroke's ends are the element's ends, and the row links to it.
        let s = stroke(&view, i);
        assert!(close_at(*s.first().unwrap(), e.start()), "row {i} stroke start");
        assert!(close_at(*s.last().unwrap(), e.end()), "row {i} stroke end");
        match e {
            Element::Line(_) => {
                assert_eq!(row.radius, None);
                assert_eq!(row.spiral_a, None);
                assert_eq!(row.delta, None);
            }
            Element::Curve(c) => {
                assert_eq!(row.radius, Some(c.radius));
                assert_eq!(row.delta, Some(c.delta));
                assert_eq!(row.spiral_a, None);
            }
            Element::Spiral(sp) => {
                assert!(close_opt(row.spiral_a, Some(sp.constant)));
                assert!(close_opt(row.delta, Some(sp.theta)));
                let sharp = if sp.radius_end.is_finite() { sp.radius_end } else { sp.radius_start };
                assert!(close_opt(row.radius, Some(sharp)));
            }
        }

        // Strokes of curves and spirals stay within the sagitta of the
        // element: compare each chord's middle with the element's point at
        // the middle station (the stations are evenly spaced).
        if !matches!(e, Element::Line(_)) {
            let n = s.len() - 1;
            for k in 0..n {
                let mid = e.point_at(e.length() * (k as f64 + 0.5) / n as f64).unwrap();
                let chord = Point::new((s[k].n + s[k + 1].n) / 2.0, (s[k].e + s[k + 1].e) / 2.0);
                assert!(mid.distance(chord) <= 1.1 * STROKE_SAGITTA, "element {i}, chord {k}: {:.6} m", mid.distance(chord));
            }
        }
    }

    // The table's radii and angles are the curve's and the spirals'.
    let curve = view.elements.iter().find(|r| r.kind == ElementKind::Curve).expect("curved alignment has a curve");
    assert!(close_opt(curve.radius, Some(40.0)));
    assert_eq!(view.elements.iter().filter(|r| r.kind == ElementKind::Spiral).count(), 2);
}

#[test]
fn drawing_lines_file_is_checked() {
    let p = temp("lines");
    std::fs::create_dir_all(&p.dir).unwrap();
    let path = p.dir.join("lines.json");
    std::fs::write(&path, r#"{"lines":[{"points":[[1,2],[3,4],[5,6]]}]}"#).unwrap();
    let lines = read_drawing_lines(&path).unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].points, [Point::new(1.0, 2.0), Point::new(3.0, 4.0), Point::new(5.0, 6.0)]);
    assert!(!lines[0].closed);
    assert_eq!(lines[0].layer, None);

    // A closed line given with its first point repeated keeps it once.
    std::fs::write(&path, r#"{"lines":[{"points":[[0,0],[1,0],[0,1],[0,0]],"closed":true}]}"#).unwrap();
    let lines = read_drawing_lines(&path).unwrap();
    assert!(lines[0].closed);
    assert_eq!(lines[0].points.len(), 3);

    let bad = |text: &str, want: &str| {
        std::fs::write(&path, text).unwrap();
        let e = read_drawing_lines(&path).unwrap_err();
        assert!(e.contains(want), "{e}");
    };
    bad(r#"{"lines":[{"points":[[0,0]]}]}"#, "needs at least 2 points");
    bad(r#"{"lines":[{"points":[[0,0],[1,1]],"closed":true}]}"#, "closed line needs at least 3 points");
    bad("not json", "expected");
    let missing = read_drawing_lines(&p.dir.join("no-such.json")).unwrap_err();
    assert!(missing.contains("Cannot read the drawing lines"), "{missing}");
}

#[test]
fn an_alignment_without_a_pi_form_opens_view_only() {
    let p = temp("viewonly");
    // A compound spiral whose first radius is finite can't start a PI table.
    let spiral = ElementData::Spiral(SpiralData {
        name: None,
        desc: None,
        sta_start: None,
        spi_type: None,
        rot: Rotation::Cw,
        start: Point::new(0.0, 0.0),
        pi: Point::new(30.0, 0.0),
        end: Point::new(60.0, 0.0),
        length: 30.0,
        radius_start: 100.0,
        radius_end: 50.0,
        theta: None,
        total_x: None,
        total_y: None,
        tan_long: None,
        tan_short: None,
        dir_start: None,
        dir_end: None,
        constant: None,
        chord: None,
    });
    let data = AlignmentData { name: Some("Spiral".into()), coord_geom: vec![spiral], ..Default::default() };
    p.save_alignment(&data).unwrap();

    let view = AlignmentView::build(&p, "Spiral", None).unwrap();
    assert!(!view.can_edit);
    let message = view.message.expect("view-only alignments say why");
    assert!(message.contains("no PI form"), "{message}");
    assert!(message.contains("view-only"), "{message}");
    // It still draws and lists its elements.
    assert_eq!(view.elements.len(), 1);
    assert_eq!(view.elements[0].kind, ElementKind::Spiral);
    assert!(matches!(view.layers.last(), Some(Layer::EditedAlignment { elements }) if elements.len() == 1));
}

/// The real 11th Avenue file: every alignment opens, its table rows match
/// the geometry, and an element's stroke starts and ends on it.
///
/// Ignored: reads the user's LandXML export. Run with
/// `cargo test -p civil_engine --test view -- --ignored --nocapture`.
#[test]
#[ignore = "reads .local-test/11th-ave.xml; run explicitly with --ignored --nocapture"]
fn eleventh_avenue_opens_in_the_window() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.local-test/11th-ave.xml");
    let xml = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let file = civil_landxml::parse(&xml).expect("11th-ave.xml parses");
    assert_eq!(file.alignments.len(), 20, "the file's alignments");

    let p = temp("11th");
    for a in &file.alignments {
        p.save_alignment(a).unwrap();
    }

    let mut worst = 0.0_f64;
    for data in &file.alignments {
        let name = data.name.as_deref().expect("the file names every alignment");
        let a = Alignment::new(data).unwrap_or_else(|e| panic!("{name} builds: {e}"));
        let view = AlignmentView::build(&p, name, None).unwrap_or_else(|e| panic!("{name} opens: {e}"));
        assert_eq!(view.elements.len(), a.elements.len(), "{name}: one row per element");
        assert_eq!(view.can_edit, build::to_pis(&a).is_ok(), "{name}: can_edit follows the PI form");
        assert!(view.can_edit, "{name} can be edited");
        let Layer::EditedAlignment { elements } = view.layers.last().unwrap() else { panic!("{name}: edited layer on top") };
        assert_eq!(elements.len(), a.elements.len(), "{name}: one stroke per element");
        for (i, (row, e)) in view.elements.iter().zip(&a.elements).enumerate() {
            assert_eq!(row.index, i, "{name}: row {i}");
            assert_eq!(row.kind.type_name(), e.type_name(), "{name}: row {i} type");
            assert!(close(row.length, e.length()), "{name}: row {i} length");
            assert_eq!(elements[i].element, i, "{name}: stroke {i} links to its row");
            assert!(close_at(*elements[i].points.first().unwrap(), e.start()), "{name}: element {i} start");
            assert!(close_at(*elements[i].points.last().unwrap(), e.end()), "{name}: element {i} end");
            worst = worst.max(elements[i].points.first().unwrap().distance(e.start()));
            worst = worst.max(elements[i].points.last().unwrap().distance(e.end()));
        }
        let others = view.layers.iter().filter(|l| matches!(l, Layer::OtherAlignment { .. })).count();
        println!("  {name:<28} {:>2} elements, {others:>2} other alignments", a.elements.len());
    }
    assert!(worst < 1e-6, "an element's stroke missed its end by {worst} m");

    // The plan for one alignment: 6 lines, 19 other alignments behind it.
    let view = AlignmentView::build(&p, "11th Avenue", None).unwrap();
    assert_eq!(view.elements.len(), 6);
    assert!(view.elements.iter().all(|r| r.kind == ElementKind::Line));
    assert_eq!(view.layers.iter().filter(|l| matches!(l, Layer::OtherAlignment { .. })).count(), 19);
    println!("11th Avenue: {} elements, {} layers", view.elements.len(), view.layers.len());
}

/// A design (layout) profile with these PVIs.
fn design(name: &str, alignment: &str, pvis: Vec<Pvi>) -> ProfileData {
    ProfileData { name: name.into(), alignment: alignment.into(), pvis, ..Default::default() }
}

/// A surface (existing-ground) profile with these PVIs.
fn ground(name: &str, alignment: &str, surface: &str, pvis: Vec<Pvi>) -> ProfileData {
    ProfileData {
        name: name.into(),
        alignment: alignment.into(),
        source: Source::Surface { surface: surface.into(), offset: 0.0 },
        pvis,
        ..Default::default()
    }
}

/// A straight 180 m alignment with an existing-ground profile and a design
/// profile whose 20 m crest curve starts at station 40.
fn profile_project(tag: &str) -> Project {
    let p = temp(tag);
    p.save_alignment(&line("Main", &[(0.0, 0.0), (0.0, 180.0)])).unwrap();
    p.save_profile(&ground("EG", "Main", "Ground", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 100.0)])).unwrap();
    let fg = design(
        "FG",
        "Main",
        vec![
            Pvi::new(0.0, 100.0),
            Pvi { station: 50.0, elevation: 102.0, curve: Some(VCurve::Parabola { length: Some(20.0), k: None }) },
            Pvi::new(100.0, 100.0),
        ],
    );
    p.save_profile(&fg).unwrap();
    p
}

#[test]
fn profile_window_shows_the_design_the_ground_and_linked_rows() {
    let p = profile_project("profile");
    let v = ProfileView::build(&p, "Main", "fg").unwrap();

    assert_eq!(v.name, "FG", "the stored spelling, from a name in another case");
    assert_eq!(v.alignment, "Main");
    assert!(v.can_edit);
    assert!(v.message.is_none());

    // The design line: one run, tangent, 20 m curve in 1 m steps, tangent.
    assert_eq!(v.design.name, "FG");
    assert_eq!(v.design.runs.len(), 1);
    let pts = &v.design.runs[0];
    assert_eq!(pts.len(), 23);
    assert!(close(pts[0].0, 0.0) && close(pts[0].1, 100.0), "{:?}", pts[0]);
    assert!(close(pts[pts.len() - 1].0, 100.0) && close(pts[pts.len() - 1].1, 100.0));
    let crest = pts.iter().find(|q| close(q.0, 50.0)).unwrap();
    assert!(close(crest.1, 101.8), "{crest:?}");

    // The existing ground: the alignment's surface profile.
    let eg = v.existing_ground.as_ref().unwrap();
    assert_eq!(eg.name, "EG");
    assert_eq!(eg.runs.len(), 1);
    assert_eq!(eg.runs[0].len(), 2);
    assert!(close(eg.runs[0][0].0, 0.0) && close(eg.runs[0][0].1, 100.0));
    assert!(close(eg.runs[0][1].0, 180.0) && close(eg.runs[0][1].1, 100.0));

    // PVI rows: station, elevation, grades and the curve figures.
    assert_eq!(v.pvis.len(), 3);
    assert_eq!(v.pvis[1].index, 1);
    assert!(close(v.pvis[1].pvi.station, 50.0));
    assert!(close(v.pvis[1].pvi.elevation, 102.0));
    assert!(close(v.pvis[1].pvi.grade_in.unwrap(), 0.04));
    assert!(close(v.pvis[1].pvi.grade_out.unwrap(), -0.04));
    let c = v.pvis[1].pvi.curve.as_ref().unwrap();
    assert_eq!(c.kind, "Parabola");
    assert!(close(c.length, 20.0) && close(c.lin, 10.0) && close(c.lout, 10.0));
    assert!(close(c.k, 2.5));
    assert!(close(c.bvc.0, 40.0) && close(c.bvc.1, 101.6), "{:?}", c.bvc);
    assert!(close(c.evc.0, 60.0) && close(c.evc.1, 101.6), "{:?}", c.evc);
    let (hi_s, hi_z) = c.high_low.unwrap();
    assert!(close(hi_s, 50.0) && close(hi_z, 101.8), "{hi_s} {hi_z}");
    assert!(v.pvis[0].pvi.curve.is_none() && v.pvis[2].pvi.curve.is_none());

    // Element rows: tangent, curve, tangent; the curve links its PVI both
    // ways and the other rows link nothing.
    assert_eq!(v.elements.len(), 3);
    assert_eq!(
        v.elements.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [ProfileElementKind::Tangent, ProfileElementKind::Curve, ProfileElementKind::Tangent]
    );
    assert_eq!(v.elements[1].pvi, Some(1));
    assert_eq!((v.elements[0].pvi, v.elements[2].pvi), (None, None));
    assert_eq!(v.pvis[1].element, Some(1));
    assert_eq!((v.pvis[0].element, v.pvis[2].element), (None, None));
    assert!(close(v.elements[1].sta_start, 40.0) && close(v.elements[1].sta_end, 60.0));
    assert!(close(v.elements[1].length, 20.0));

    // Strokes link by index and meet their rows.
    assert_eq!(v.strokes.len(), 3);
    for (i, s) in v.strokes.iter().enumerate() {
        assert_eq!(s.element, i);
        assert!(close(s.points.first().unwrap().0, v.elements[i].sta_start));
        assert!(close(s.points.last().unwrap().0, v.elements[i].sta_end));
    }
    let curve = &v.strokes[1].points;
    assert_eq!(curve.len(), 21);
    assert!(close(curve[0].0, 40.0) && close(curve[0].1, 101.6));
    assert!(close(curve[10].0, 50.0) && close(curve[10].1, 101.8));
    assert!(close(curve[20].0, 60.0) && close(curve[20].1, 101.6));
}

#[test]
fn a_surface_profile_opens_view_only() {
    let p = profile_project("profile-surface");
    let v = ProfileView::build(&p, "Main", "EG").unwrap();
    assert!(!v.can_edit);
    let message = v.message.expect("view-only profiles say why");
    assert!(message.contains("surface profile"), "{message}");
    assert!(message.contains("view-only"), "{message}");
    // It still draws its own line and lists its PVIs.
    assert_eq!(v.design.name, "EG");
    assert_eq!(v.pvis.len(), 2);
    // It is the only surface profile, so there is no ground line beside it.
    assert!(v.existing_ground.is_none());
}

#[test]
fn the_profile_window_lists_design_profiles_in_name_order() {
    let p = profile_project("design-list");
    // EG is a surface profile, so FG is the only design profile.
    assert_eq!(design_profiles(&p, "Main").unwrap(), ["FG"]);
    // A second design profile sorts by name; surface profiles stay out.
    p.save_profile(&design("Alignment design", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(180.0, 100.0)]))
        .unwrap();
    assert_eq!(design_profiles(&p, "Main").unwrap(), ["Alignment design", "FG"]);
    let missing = design_profiles(&p, "Nope").unwrap_err();
    assert!(missing.contains("No alignment"), "{missing}");
}

#[test]
fn the_existing_ground_is_the_first_surface_profile() {
    let p = profile_project("ground-line");
    let g = existing_ground(&p, "Main").unwrap().expect("EG is the ground");
    assert_eq!(g.name, "EG");
    assert_eq!(g.runs.len(), 1);
    // A surface profile whose name sorts first becomes the ground; the
    // design profile never does.
    p.save_profile(&ground("Base", "Main", "Ground", vec![Pvi::new(0.0, 99.0), Pvi::new(180.0, 99.0)]))
        .unwrap();
    let g = existing_ground(&p, "Main").unwrap().expect("Base is now the ground");
    assert_eq!(g.name, "Base");
    assert!(close(g.runs[0][0].1, 99.0));

    // No surface profile: no ground line, even beside a design profile.
    let p = temp("ground-none");
    p.save_alignment(&line("Main", &[(0.0, 0.0), (0.0, 100.0)])).unwrap();
    p.save_profile(&design("FG", "Main", vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)])).unwrap();
    assert_eq!(existing_ground(&p, "Main").unwrap(), None);
}

#[test]
fn a_missing_or_broken_profile_is_refused() {
    let p = profile_project("profile-refused");
    let e = ProfileView::build(&p, "Main", "Nope").unwrap_err();
    assert!(e.contains("no profile"), "{e}");

    // A profile that doesn't build can't be drawn.
    p.write_profile(&design("Bad", "Main", vec![Pvi::new(0.0, 1.0)])).unwrap();
    let e = ProfileView::build(&p, "Main", "Bad").unwrap_err();
    assert!(e.contains("doesn't build"), "{e}");
}

#[test]
fn profile_stations_are_displayed() {
    let p = temp("profile-equation");
    let mut a = line("Main", &[(0.0, 0.0), (0.0, 180.0)]);
    a.sta_equations =
        vec![StaEquationData { sta_back: 100.0, sta_ahead: 1000.0, sta_internal: Some(100.0), desc: None }];
    p.save_alignment(&a).unwrap();
    p.save_profile(&design(
        "FG",
        "Main",
        vec![Pvi::new(0.0, 100.0), Pvi::new(50.0, 102.0), Pvi::new(100.0, 100.0)],
    ))
    .unwrap();

    let v = ProfileView::build(&p, "Main", "FG").unwrap();
    // Internal 50 is below the equation at 100; internal 100 is its
    // sta_ahead, 1000.
    assert!(close(v.pvis[1].pvi.station, 50.0));
    assert!(close(v.pvis[2].pvi.station, 1000.0));
    assert!(close(v.elements[1].sta_start, 50.0) && close(v.elements[1].sta_end, 1000.0));
    let pts = &v.design.runs[0];
    assert!(close(pts[pts.len() - 1].0, 1000.0), "{:?}", pts[pts.len() - 1]);
}

/// The project's points are a background layer: a damaged store is reported
/// and left out, never a reason the alignment cannot be opened for editing.
#[test]
fn a_damaged_points_file_is_a_warning_not_a_refusal() {
    let p = temp("view-bad-points");
    p.save_alignment(&line("Main", &[(0.0, 0.0), (0.0, 100.0)])).unwrap();
    std::fs::write(p.dir.join("points.json"), "{not json").unwrap();
    let view = AlignmentView::build(&p, "Main", None).expect("a damaged points file blocked the plan");
    assert!(view.warnings.iter().any(|w| w.contains("points") && w.contains("points.json")), "{:?}", view.warnings);
    let points = view.layers.iter().find_map(|layer| match layer {
        Layer::Points { points } => Some(points),
        _ => None,
    });
    assert!(points.is_some_and(Vec::is_empty), "the points layer is empty");
    assert!(view.can_edit, "the alignment still opens for editing");
}

/// Bug hunt on copies of real projects: every alignment of each project
/// under `HUNT_ROOT` opens in the editor's view, timed. `HUNT_ROOT=… cargo
/// test -p civil_engine --test view copies_open -- --ignored --nocapture`.
#[test]
#[ignore = "reads the projects under $HUNT_ROOT"]
fn copies_open_in_the_window() {
    let Ok(root) = std::env::var("HUNT_ROOT") else { return };
    for e in std::fs::read_dir(&root).unwrap().flatten().filter(|e| e.path().join("project.json").is_file()) {
        let name = e.file_name().to_string_lossy().to_string();
        let p = Project::new(name.clone(), e.path());
        for a in p.alignments() {
            let an = a.name.clone().unwrap_or_default();
            let t = std::time::Instant::now();
            let r = AlignmentView::build(&p, &an, None);
            let ms = t.elapsed().as_millis();
            let profiles = design_profiles(&p, &an).map(|v| v.len()).unwrap_or(0);
            let tag = if r.is_err() { "ERR" } else if ms > 5000 { "SLOW" } else { "ok" };
            eprintln!("[{tag}] {ms}ms {name}/{an}: {profiles} design profiles {}", r.err().map(|e| e.to_string()).unwrap_or_default());
        }
    }
}
