//! `RD_CATCHMENT`: Civil 3D's catchment (WS12). The closed outline of every
//! triangle whose water ends at the low point a drop from one point reaches,
//! drawn on `C-SURF-WATER`; nothing is saved in the project.

use super::*;
use civil_engine::surface::{SurfaceData, WaterDropStop};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_CATCHMENT`'s arguments as the typed form reads them.
#[derive(Debug, Clone, Default, PartialEq)]
struct CatchmentArgs {
    /// The surface's name (empty: the only surface, or the dialog).
    surface: String,
    /// A surface picked in the drawing, as its handle.
    hex: Option<String>,
    /// The point to drop from, as (northing, easting).
    at: Option<[f64; 2]>,
}

/// `AT=` as one point, (northing, easting): typed `x,y` (easting first, as
/// every typed `AT=`; [`at_ne`]).
fn parse_point(v: &str) -> Result<[f64; 2], String> {
    at_ne(v)
}

/// `args` as `RD_CATCHMENT` reads them. Shared with [`CatchmentDialog`], so
/// its line reads as the typed form does.
fn catchment_args(args: &str) -> Result<CatchmentArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut out = CatchmentArgs { surface: rest, hex, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "AT" => out.at = Some(parse_point(v)?),
            _ => return Err(format!("Unknown option '{k}' (AT)")),
        }
    }
    Ok(out)
}

/// The surface `a` names, as the typed form reads it: a drawn surface by
/// its handle, else the name (empty means the only surface).
fn catchment_surface(host: &dyn HostApi, p: &Project, a: &CatchmentArgs) -> Result<SurfaceData, String> {
    match &a.hex {
        Some(h) => {
            let n = u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?;
            match Tag::picked(host, Handle::from(n)) {
                Some(t) if t.kind == "SURF" => p.surface(&t.name),
                _ => Err("That is not a surface drawn by Civil-OCS.".into()),
            }
        }
        None => p.surface(&a.surface),
    }
}

/// `RD_CATCHMENT [surface] [AT=<x>,<y>]`: the **catchment** of the low point
/// a water drop from `AT` reaches — every triangle whose centroid's own drop
/// ends at that same low point. Its closed outline is drawn on
/// `C-SURF-WATER`, and the output gives the low point, the triangle count
/// and the plan area (at triangle resolution). A drop that ends at the
/// surface edge, on level ground or in a loop has no catchment: the command
/// says so and draws nothing. Nothing is saved. Bare, or without `AT=`, it
/// opens [`CatchmentDialog`] for the surface and takes the click inside it;
/// an OK never starts a pick of its own.
pub fn catchment(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = catchment_args(args)?;
        let p = project::current(host)?;
        if p.surfaces().is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        let Some(at) = a.at else {
            // Validate a surface named on the typed line; a bare line opens
            // the dialog with the first surface.
            let current = if a.surface.trim().is_empty() && a.hex.is_none() { None } else { Some(catchment_surface(host, &p, &a)?.name) };
            host.start_interactive(crate::commands::polished(Box::new(CatchmentDialog::from_project(&p, current.as_deref()))));
            return Ok(());
        };
        run_catchment(host, &p, &a, at)
    });
}

/// [`catchment`]'s body: find the catchment of the low point `at` runs to
/// and draw its outline in one undo group; any other stop draws nothing.
fn run_catchment(host: &mut dyn HostApi, p: &Project, a: &CatchmentArgs, at: [f64; 2]) -> Result<(), String> {
    let s = catchment_surface(host, p, a)?;
    let c = civil_engine::surface::catchment(&s.tin, Point::new(at[0], at[1])).map_err(|e| e.to_string())?;
    let where_ = format!("from N {:.3} E {:.3} on '{}'", at[0], at[1], s.name);
    if c.drop.stop != WaterDropStop::LowPoint {
        host.push_info(&format!("Civil-OCS: catchment {where_}: the drop ended at {} (no catchment; nothing drawn).", c.drop.stop));
        return Ok(());
    }
    // The low point is the stop vertex itself, not the start: a pick a hair
    // off that vertex would otherwise report an interpolated Z.
    let low = c.drop.stop_vertex.and_then(|v| s.tin.vertices.get(v as usize)).copied().unwrap_or([at[0], at[1], 0.0]);
    let line = format!(
        "Civil-OCS: catchment {where_}: {}, {:.2} m² plan area at triangle resolution, to the low point at N {:.3} E {:.3} Z {:.3}.",
        plural(c.triangles.len(), "triangle"),
        c.area,
        low[0],
        low[1],
        low[2]
    );
    let entities = crate::catchment::outline_entities(&c);
    if entities.is_empty() {
        host.push_info(&format!("{line} No outline to draw."));
        return Ok(());
    }
    host.push_undo(&undo_cmd("RD_CATCHMENT"));
    draw::ensure_layers(host);
    // The same catchment drawn before is replaced, not doubled; other
    // catchments and water drop paths stay.
    let replaced = draw::erase_same(host, crate::waterdrop::LAYER_WATER_DROP, &entities);
    let n = draw::add_finite(host, entities, "catchment outline");
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "{line} {} on {}{}.", plural(n, "closed outline"),
        crate::waterdrop::LAYER_WATER_DROP,
        if replaced > 0 { " (already drawn: replaced, not doubled)" } else { "" }
    ));
    Ok(())
}

/// Where [`CatchmentDialog`] is: showing the dialog, taking the click after
/// an OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CatchmentStage {
    Form,
    Pick,
    Done,
}

/// The bare (or no-AT) `RD_CATCHMENT` dialog: the surface. OK checks the
/// value as the typed form would, then takes the click here (a Dispatch may
/// not lead into a pick) and dispatches once with `AT=` at Enter. Enter
/// before the click cancels. A refusal reopens the dialog with the message.
/// Cancel changes nothing.
struct CatchmentDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's surface names.
    surfaces: Vec<String>,
    /// The chosen surface, an index into `surfaces`.
    surface: usize,
    error: Option<String>,
    stage: CatchmentStage,
    /// The typed line without `AT=`, for the dispatch.
    rest: String,
    pick: Option<[f64; 3]>,
}

impl CatchmentDialog {
    fn from_project(p: &Project, current: Option<&str>) -> Self {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        let surface = current.and_then(|c| find_named(&surfaces, c)).unwrap_or(0);
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            surfaces,
            surface,
            error: None,
            stage: CatchmentStage::Form,
            rest: String::new(),
            pick: None,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Catchment").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Takes the catchment of the low point water from the point picked next runs to: the closed \
                   outline, on C-SURF-WATER, of every triangle whose own water ends at that same low point. A drop \
                   that leaves the surface, stops on level ground or loops has no catchment. Press Enter after the \
                   pick to draw; nothing is saved in the project."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .submit_label("Pick Point")
    }

    /// The typed line for the values as given, or why the typed form would
    /// refuse it. The point is added after the click.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        let name = self.surfaces.get(self.surface).ok_or("Pick a surface.")?;
        let token = carried_token(name)
            .ok_or_else(|| format!("'{name}': the typed line can't carry this surface's name (single spaces between words; no = or #)"))?;
        if find_named(&self.surfaces, &token) != Some(self.surface) {
            return Err(format!("'{name}': the typed line would read another surface."));
        }
        let line = format!("RD_CATCHMENT {token}");
        // The typed form reads the line back as the values meant.
        let read = catchment_args(line.strip_prefix("RD_CATCHMENT ").unwrap_or(""))?;
        if find_named(&self.surfaces, &read.surface) != Some(self.surface) || read.at.is_some() {
            return Err("The typed line would read the values differently.".into());
        }
        // The surface must still be there.
        self.project.surface(name)?;
        Ok(line)
    }
}

impl InteractiveCommand for CatchmentDialog {
    fn prompt(&self) -> String {
        match self.stage {
            CatchmentStage::Form => match &self.error {
                Some(e) => format!("RD_CATCHMENT  {e}. Fix the values:"),
                None => "RD_CATCHMENT  Catchment:".into(),
            },
            CatchmentStage::Pick => "RD_CATCHMENT  Pick the point to drop from, Enter to draw:".into(),
            CatchmentStage::Done => String::new(),
        }
    }
    /// After OK, the point is picked here; before that, clicks do nothing.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.stage == CatchmentStage::Pick {
            self.pick = Some(pt);
        }
        CommandStep::NeedPoint
    }
    /// The point clicked (the catchment is drawn at Enter).
    fn on_cursor_move(&mut self, _pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::picked_marks(self.pick.as_slice(), crate::station_pick::mark_size())
    }
    /// Enter keeps the dialog while it is open, draws the picked point once
    /// in the pick, and just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            CatchmentStage::Form => CommandStep::NeedPoint,
            CatchmentStage::Done => CommandStep::Done,
            CatchmentStage::Pick => match self.pick {
                None => CommandStep::Cancel,
                Some(p) => {
                    self.stage = CatchmentStage::Done;
                    // The host's point is (x, y, z); the typed line takes N, E.
                    CommandStep::Dispatch(format!("{} AT={},{}", self.rest, p[0], p[1]))
                }
            },
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == CatchmentStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = CatchmentStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.rest = line;
                self.stage = CatchmentStage::Pick;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::{Definition, SurfaceStyle, Tin};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    fn surface(tin: Tin) -> SurfaceData {
        SurfaceData { name: "EG".into(), desc: None, definition: Definition::Tin, style: SurfaceStyle::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    /// A square rim at 10 m around a centre pit at 0 m: every triangle
    /// drains to the centre, so the catchment is the whole square.
    fn pit() -> Tin {
        Tin {
            vertices: vec![[0.0, 0.0, 10.0], [0.0, 100.0, 10.0], [100.0, 100.0, 10.0], [100.0, 0.0, 10.0], [50.0, 50.0, 0.0]],
            triangles: vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
        }
    }

    /// A sloping plane: a drop from it runs off the surface.
    fn plane() -> Tin {
        Tin {
            vertices: vec![[0.0, 0.0, 0.0], [0.0, 100.0, 20.0], [100.0, 100.0, 30.0], [100.0, 0.0, 10.0]],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        }
    }

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn args_read_one_point() {
        // AT= is x,y (easting first); the point is kept as (northing, easting).
        let a = catchment_args("EG AT=30,50").unwrap();
        assert_eq!(a.surface, "EG");
        assert_eq!(a.at, Some([50.0, 30.0]));
        assert_eq!(catchment_args("EG AT=30:50").unwrap().at, Some([50.0, 30.0]), "the pick's x:y");
        assert_eq!(catchment_args("EG").unwrap().at, None);
        assert_eq!(catchment_args("AT=x,2").unwrap_err(), "AT=x,2: bad point (give it as x,y)");
        assert!(catchment_args("AT=50").unwrap_err().contains("give it as x,y"));
        assert!(catchment_args("AT=50,inf").unwrap_err().contains("give it as x,y"));
        assert!(catchment_args("SURF=EG").unwrap_err().contains("Unknown option"));
    }

    /// A temp project with two surfaces, cleaned up when dropped.
    fn two_surface_project() -> (civil_engine::test_support::TempDir, Project) {
        let dir = civil_engine::test_support::TempDir::new("catchment-dialog");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        p.save_surface(&surface(pit())).unwrap();
        let mut rock = surface(pit());
        rock.name = "Rock".into();
        p.save_surface(&rock).unwrap();
        (dir, p)
    }

    #[test]
    fn the_dialog_takes_the_click_and_dispatches_once() {
        let (_dir, p) = two_surface_project();
        let mut d = CatchmentDialog::from_project(&p, Some("EG"));
        assert!(d.modal_dialog().is_some());
        assert_eq!(d.prompt(), "RD_CATCHMENT  Catchment:");
        let v = std::collections::HashMap::from([("surface".to_string(), DialogValue::Choice { index: 1, text: "Rock".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the click comes next");
        assert!(d.prompt().contains("Pick the point"), "{}", d.prompt());
        // A point is (x, y, z) = (easting, northing, z), and AT takes x,y.
        d.on_point([30.0, 50.0, 0.0]);
        assert_eq!(dispatch_of(d.on_enter()), "RD_CATCHMENT Rock AT=30,50");
        // Enter before a click cancels; Cancel ends it.
        let mut d = CatchmentDialog::from_project(&p, None);
        let v = std::collections::HashMap::from([("surface".to_string(), DialogValue::Choice { index: 0, text: "EG".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = CatchmentDialog::from_project(&p, None);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// [`run_catchment`].
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new() }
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
        fn push_undo(&mut self, label: &str) {
            self.undo.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, _msg: &str) {}
        fn push_output(&mut self, _msg: &str) {}
        fn push_error(&mut self, _msg: &str) {}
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

    #[test]
    fn a_pit_draws_its_catchment_outline_in_one_undo_group() {
        let (_dir, p) = two_surface_project();
        let mut host = TestHost::new();
        let a = CatchmentArgs { surface: "EG".into(), hex: None, at: None };
        run_catchment(&mut host, &p, &a, [50.0, 50.0]).unwrap();
        assert_eq!(host.undo, ["Catchment"], "one undo group");
        assert!(host.layers.iter().any(|l| l == crate::waterdrop::LAYER_WATER_DROP), "the layer is made first: {:?}", host.layers);
        let ents: Vec<_> = host.doc.entities().collect();
        assert_eq!(ents.len(), 1, "one closed outline: {ents:?}");
        let EntityType::Polyline3D(pl) = &ents[0] else { panic!("not a 3D polyline") };
        assert!(pl.flags.closed);
        assert_eq!(pl.vertices.len(), 4, "the square rim's four corners");
    }

    /// Run twice from the same point: one outline, not two. Another
    /// line on the layer, and the same outline on another layer, stay.
    #[test]
    fn the_same_catchment_twice_is_drawn_once() {
        use ocs_plugin_api::host::codec::entities::Line;
        use ocs_plugin_api::host::codec::types::Vector3;
        let (_dir, p) = two_surface_project();
        let mut host = TestHost::new();
        let a = CatchmentArgs { surface: "EG".into(), hex: None, at: None };
        run_catchment(&mut host, &p, &a, [50.0, 50.0]).unwrap();
        let mut other = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(5.0, 5.0, 0.0));
        other.common.layer = crate::waterdrop::LAYER_WATER_DROP.into();
        host.add_entity(EntityType::Line(other));
        // The same outline as a new entity on layer 0.
        let EntityType::Polyline3D(drawn) = host.doc.entities().next().unwrap().clone() else { panic!("not a 3D polyline") };
        let mut copy = ocs_plugin_api::host::codec::entities::Polyline3D::new();
        for v in &drawn.vertices {
            copy.add_vertex(v.position);
        }
        copy.flags.closed = true;
        copy.common.layer = "0".into();
        host.add_entity(EntityType::Polyline3D(copy));
        // A start elsewhere in the same pit: the same catchment again.
        for at in [[50.0, 50.0], [45.0, 52.0]] {
            run_catchment(&mut host, &p, &a, at).unwrap();
            let on = |layer: &str, poly: bool| host.doc.entities().filter(|e| e.common().layer == layer && matches!(e, EntityType::Polyline3D(_)) == poly).count();
            assert_eq!(on(crate::waterdrop::LAYER_WATER_DROP, true), 1, "one outline after {at:?}");
            assert_eq!(on(crate::waterdrop::LAYER_WATER_DROP, false), 1, "the user's line stays");
            assert_eq!(on("0", true), 1, "another layer is not touched");
        }
        assert_eq!(host.undo.len(), 3, "each run is its own undo group");
    }

    #[test]
    fn a_drop_off_the_surface_edge_draws_nothing() {
        let dir = civil_engine::test_support::TempDir::new("catchment-edge");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        p.save_surface(&surface(plane())).unwrap();
        let mut host = TestHost::new();
        let a = CatchmentArgs { surface: "EG".into(), hex: None, at: None };
        run_catchment(&mut host, &p, &a, [60.0, 40.0]).unwrap();
        assert!(host.undo.is_empty(), "no undo group");
        assert_eq!(host.doc.entities().count(), 0, "nothing drawn");
    }
    #[test]
    fn a_nan_or_infinite_point_is_refused_by_the_reader() {
        for bad in ["AT=nan,1", "AT=1,inf", "AT=1", "AT=a,b", "AT=1,2,3"] {
            assert!(catchment_args(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_start_outside_the_surface_is_refused_and_changes_nothing() {
        let dir = civil_engine::test_support::TempDir::new("catchment-outside");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        p.save_surface(&surface(plane())).unwrap();
        let mut host = TestHost::new();
        let a = CatchmentArgs { surface: "EG".into(), hex: None, at: None };
        assert!(run_catchment(&mut host, &p, &a, [1.0e9, -1.0e9]).is_err());
        assert!(host.undo.is_empty());
        assert_eq!(host.doc.entities().count(), 0);
    }

    #[test]
    fn a_missing_surface_is_refused_and_changes_nothing() {
        let dir = civil_engine::test_support::TempDir::new("catchment-missing");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        let mut host = TestHost::new();
        let a = CatchmentArgs { surface: "Nope".into(), hex: None, at: None };
        assert!(run_catchment(&mut host, &p, &a, [0.0, 0.0]).is_err());
        assert!(host.undo.is_empty());
    }
}
