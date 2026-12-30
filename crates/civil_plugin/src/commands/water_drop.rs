//! `RD_WATERDROP`: Civil 3D's Water Drop (WS12). Each start's flow path
//! down the surface is drawn as a 3D polyline on `C-SURF-WATER`; nothing is
//! saved in the project.

use super::*;
use civil_engine::surface::SurfaceData;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_WATERDROP`'s arguments as the typed form reads them.
#[derive(Debug, Clone, PartialEq)]
struct WaterDropArgs {
    /// The surface's name (empty: the only surface, or the dialog).
    surface: String,
    /// A surface picked in the drawing, as its handle.
    hex: Option<String>,
    /// The starts, as (northing, easting).
    at: Vec<[f64; 2]>,
    /// Mark each start with an X and each stop with a circle.
    mark: bool,
}

impl Default for WaterDropArgs {
    fn default() -> Self {
        Self { surface: String::new(), hex: None, at: Vec::new(), mark: true }
    }
}

/// `AT=` as starts, each (northing, easting): `x,y` pairs (easting first,
/// as every typed `AT=`; [`at_ne`]) separated by `;`.
fn parse_starts(v: &str) -> Result<Vec<[f64; 2]>, String> {
    let out = v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(at_ne).collect::<Result<Vec<_>, _>>()?;
    if out.is_empty() {
        return Err("AT= needs at least one point (x,y)".into());
    }
    Ok(out)
}

/// `args` as `RD_WATERDROP` reads them. Shared with [`WaterDropDialog`], so
/// its line reads as the typed form does.
fn water_drop_args(args: &str) -> Result<WaterDropArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut out = WaterDropArgs { surface: rest, hex, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "AT" => out.at = parse_starts(v)?,
            "MARK" => {
                out.mark = match v.to_ascii_lowercase().as_str() {
                    "on" | "yes" => true,
                    "off" | "no" => false,
                    _ => return Err(format!("MARK={v}: give on or off")),
                }
            }
            _ => return Err(format!("Unknown option '{k}' (AT, MARK)")),
        }
    }
    Ok(out)
}

/// The surface `a` names, as the typed form reads it: a drawn surface by
/// its handle, else the name (empty means the only surface).
fn water_drop_surface(host: &dyn HostApi, p: &Project, a: &WaterDropArgs) -> Result<SurfaceData, String> {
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

/// The entities, the history lines and the skipped starts for `starts` on
/// `surface`. A start off the surface is skipped and named; the others draw
/// their path, its X and stop circle when `mark`.
fn drops(surface: &SurfaceData, starts: &[[f64; 2]], mark: bool, size: f64) -> (Vec<EntityType>, Vec<String>, Vec<String>) {
    let (mut entities, mut lines, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for (i, [n, e]) in starts.iter().enumerate() {
        match civil_engine::surface::water_drop(&surface.tin, Point::new(*n, *e)) {
            Ok(d) => {
                lines.push(format!("water drop {} at N {n:.3} E {e:.3}: {:.2} m, drop {:.2} m, ended at {}.", i + 1, d.length(), d.drop(), d.stop));
                entities.extend(crate::waterdrop::path_entities(&d, mark, size));
            }
            Err(err) => skipped.push(format!("start {} at N {n:.3} E {e:.3} ({err})", i + 1)),
        }
    }
    (entities, lines, skipped)
}

/// `RD_WATERDROP [surface] [AT=<x>,<y>[;…]] [MARK=on|off]`: from each start,
/// water's path down the surface: the steepest descent of each triangle,
/// along a valley edge to its lower vertex, and from a vertex either into the
/// steepest incident face or down the steepest lower edge, whichever is
/// steeper, stopping at a local low point or the surface edge (flat ground
/// stops it too). Each path is a 3D polyline on `C-SURF-WATER`, with an X at
/// its start and a circle at its stop unless `MARK=off`. Nothing is saved.
/// A path (or mark) identical to one already on the layer replaces it;
/// paths from other starts stay (`draw::erase_same`).
/// A start off the surface is named and skipped. Bare, or with no `AT=`, it
/// opens [`WaterDropDialog`] for the surface and takes the clicks inside it;
/// an OK never starts a pick of its own.
pub fn water_drop(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = water_drop_args(args)?;
        let p = project::current(host)?;
        if p.surfaces().is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        if a.at.is_empty() {
            // Validate a surface named on the typed line; a bare line opens
            // the dialog with the first surface.
            let current = if a.surface.trim().is_empty() && a.hex.is_none() { None } else { Some(water_drop_surface(host, &p, &a)?.name) };
            host.start_interactive(crate::commands::polished(Box::new(WaterDropDialog::from_project(&p, current.as_deref(), a.mark))));
            return Ok(());
        }
        run_water_drop(host, &p, a)
    });
}

/// Ensure the water drop layer (a fresh drawing has none) and add
/// `entities`; call inside an undo group. Returns how many were added.
fn draw_water_drops(host: &mut dyn HostApi, entities: Vec<EntityType>) -> usize {
    draw::ensure_layers(host);
    draw::add_finite(host, entities, "water drop")
}

/// [`water_drop`]'s body with starts: draw every path in one undo group,
/// report each path's length, drop and stop, and name the skipped starts.
fn run_water_drop(host: &mut dyn HostApi, p: &Project, a: WaterDropArgs) -> Result<(), String> {
    let s = water_drop_surface(host, p, &a)?;
    let (entities, lines, skipped) = drops(&s, &a.at, a.mark, p.label_set_unscaled().text_height);
    if lines.is_empty() {
        return Err(format!("No start was on surface '{}'. {}", s.name, skipped.join("; ")));
    }
    host.push_undo(&undo_cmd("RD_WATERDROP"));
    // The same start on the same surface draws the same path: it replaces
    // the one already there, so a second run leaves no doubles.
    let replaced = draw::erase_same(host, crate::waterdrop::LAYER_WATER_DROP, &entities);
    let n = draw_water_drops(host, entities);
    host.bump_geometry();
    host.set_dirty();
    for line in &lines {
        host.push_info(&format!("Civil-OCS: {line}"));
    }
    if !skipped.is_empty() {
        host.push_output(&format!("  Skipped (off '{}'): {}.", s.name, skipped.join("; ")));
    }
    host.push_info(&format!(
        "Civil-OCS: {} on '{}', {n_entities} on {}{}.",
        plural(lines.len(), "water drop"),
        s.name,
        crate::waterdrop::LAYER_WATER_DROP,
        if replaced > 0 { format!(" ({replaced} of them were already drawn and are replaced, not doubled)") } else { String::new() }, n_entities = plural(n, "entity")
    ));
    Ok(())
}

/// Where [`WaterDropDialog`] is: showing the dialog, taking clicks after an
/// OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum WaterDropStage {
    Form,
    Pick,
    Done,
}

/// The bare (or no-AT) `RD_WATERDROP` dialog: the surface and the marks.
/// OK checks the values as the typed form would, then takes the start
/// clicks here (a Dispatch may not lead into a pick) and dispatches once
/// with `AT=` at Enter. Enter before any click cancels. A refusal reopens
/// the dialog with the message and the values as given. Cancel changes
/// nothing.
struct WaterDropDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's surface names.
    surfaces: Vec<String>,
    /// The chosen surface, an index into `surfaces`.
    surface: usize,
    mark: bool,
    error: Option<String>,
    stage: WaterDropStage,
    /// The typed line without `AT=`, for the dispatch.
    rest: String,
    picks: Vec<[f64; 3]>,
}

impl WaterDropDialog {
    fn from_project(p: &Project, current: Option<&str>, mark: bool) -> Self {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        let surface = current.and_then(|c| find_named(&surfaces, c)).unwrap_or(0);
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            surfaces,
            surface,
            mark,
            error: None,
            stage: WaterDropStage::Form,
            rest: String::new(),
            picks: Vec::new(),
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Water Drop").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Takes the path water would run down the surface from each point picked next: a 3D polyline on \
                   C-SURF-WATER, with an X at the start and a circle where it stops. Press Enter to draw; nothing is \
                   saved in the project. Marking can be turned off."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Checkbox { id: "mark".into(), label: "Mark the start and the stop".into(), default: self.mark })
        .submit_label("Pick Points")
    }

    /// The typed line for the values as given, or why the typed form would
    /// refuse it. The starts are added after the clicks.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Bool(checked)) = values.get("mark") {
            self.mark = *checked;
        }
        let name = self.surfaces.get(self.surface).ok_or("Pick a surface.")?;
        let token = carried_token(name)
            .ok_or_else(|| format!("'{name}': the typed line can't carry this surface's name (single spaces between words; no = or #)"))?;
        if find_named(&self.surfaces, &token) != Some(self.surface) {
            return Err(format!("'{name}': the typed line would read another surface."));
        }
        let mut line = format!("RD_WATERDROP {token}");
        if !self.mark {
            line += " MARK=off";
        }
        // The typed form reads the line back as the values meant.
        let read = water_drop_args(line.strip_prefix("RD_WATERDROP ").unwrap_or(""))?;
        if read.mark != self.mark || find_named(&self.surfaces, &read.surface) != Some(self.surface) {
            return Err("The typed line would read the values differently.".into());
        }
        // The surface must still be there.
        self.project.surface(name)?;
        Ok(line)
    }
}

impl InteractiveCommand for WaterDropDialog {
    fn prompt(&self) -> String {
        match self.stage {
            WaterDropStage::Form => match &self.error {
                Some(e) => format!("RD_WATERDROP  {e}. Fix the values:"),
                None => "RD_WATERDROP  Water drop:".into(),
            },
            WaterDropStage::Pick => format!("RD_WATERDROP  Pick start {} of the water drop{}, Enter to draw:", self.picks.len() + 1, crate::station_pick::take_back_hint(self.picks.len())),
            WaterDropStage::Done => String::new(),
        }
    }
    /// After OK, the starts are picked here; before that, clicks do nothing.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.stage == WaterDropStage::Pick {
            super::points::pick_or_take_back(&mut self.picks, pt);
        }
        CommandStep::NeedPoint
    }
    /// The starts clicked so far (the paths are drawn at Enter); the last
    /// one is red under the cursor: a click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.picks, pt)
    }
    /// Enter keeps the dialog while it is open, draws the picked starts once
    /// in the pick, and just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            WaterDropStage::Form => CommandStep::NeedPoint,
            WaterDropStage::Done => CommandStep::Done,
            WaterDropStage::Pick if self.picks.is_empty() => CommandStep::Cancel,
            WaterDropStage::Pick => {
                self.stage = WaterDropStage::Done;
                // The host's point is (x, y, z); the typed line takes N, E.
                let at: Vec<String> = self.picks.iter().map(|p| format!("{},{}", p[0], p[1])).collect();
                CommandStep::Dispatch(format!("{} AT={}", self.rest, at.join(";")))
            }
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == WaterDropStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = WaterDropStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.rest = line;
                self.stage = WaterDropStage::Pick;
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
    fn args_read_starts_and_marks() {
        // AT= is x,y (easting first); the starts are kept as (northing, easting).
        let a = water_drop_args("EG AT=30,50;40,60 MARK=off").unwrap();
        assert_eq!(a.surface, "EG");
        assert_eq!(a.at, [[50.0, 30.0], [60.0, 40.0]]);
        assert_eq!(water_drop_args("EG AT=30:50").unwrap().at, [[50.0, 30.0]], "the pick's x:y");
        assert!(!a.mark);
        assert!(water_drop_args("AT=1,2").unwrap().mark, "marks are on by default");
        assert!(water_drop_args("AT=1,2 MARK=ON").unwrap().mark);
        assert_eq!(water_drop_args("AT=x,2").unwrap_err(), "AT=x,2: bad point (give it as x,y)");
        assert!(water_drop_args("AT=").unwrap_err().contains("at least one"));
        assert!(water_drop_args("MARK=maybe").unwrap_err().contains("on or off"));
        assert!(water_drop_args("SURF=EG").unwrap_err().contains("Unknown option"));
    }

    /// A temp project with two surfaces, cleaned up when dropped.
    fn two_surface_project() -> (civil_engine::test_support::TempDir, Project) {
        let dir = civil_engine::test_support::TempDir::new("waterdrop-dialog");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        p.save_surface(&surface(plane())).unwrap();
        let mut rock = surface(plane());
        rock.name = "Rock".into();
        p.save_surface(&rock).unwrap();
        (dir, p)
    }

    #[test]
    fn the_dialog_takes_the_clicks_and_dispatches_once() {
        let (_dir, p) = two_surface_project();
        let mut d = WaterDropDialog::from_project(&p, Some("EG"), true);
        assert!(d.modal_dialog().is_some());
        assert_eq!(d.prompt(), "RD_WATERDROP  Water drop:");
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: 1, text: "Rock".into() }),
            ("mark".to_string(), DialogValue::Bool(false)),
        ]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the clicks come next");
        assert!(d.prompt().contains("Pick start 1"), "{}", d.prompt());
        // A point is (x, y, z) = (easting, northing, z), and AT takes x,y.
        d.on_point([30.0, 50.0, 0.0]);
        d.on_point([40.0, 60.0, 0.0]);
        assert_eq!(d.prompt(), "RD_WATERDROP  Pick start 3 of the water drop (click the last mark again to remove it), Enter to draw:");
        assert_eq!(dispatch_of(d.on_enter()), "RD_WATERDROP Rock MARK=off AT=30,50;40,60");
        // Enter before a click cancels; Cancel ends it.
        let mut d = WaterDropDialog::from_project(&p, None, true);
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: 0, text: "EG".into() }),
            ("mark".to_string(), DialogValue::Bool(true)),
        ]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = WaterDropDialog::from_project(&p, None, true);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// [`draw_water_drops`].
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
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
        fn push_undo(&mut self, _label: &str) {}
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
    fn drawing_a_drop_ensures_its_layer() {
        let mut host = TestHost { doc: Document::new(), layers: Vec::new(), records: Default::default() };
        let d = civil_engine::surface::water_drop(&plane(), Point::new(60.0, 40.0)).unwrap();
        let n = draw_water_drops(&mut host, crate::waterdrop::path_entities(&d, true, 2.0));
        assert_eq!(n, 4);
        assert!(host.layers.iter().any(|l| l == crate::waterdrop::LAYER_WATER_DROP), "the layer is made first: {:?}", host.layers);
        assert_eq!(host.doc.entities().count(), n);
    }

    /// The same start twice: the first path and its marks are replaced,
    /// not doubled. Another start's path stays, and so does the first
    /// when the second run asks for no marks (only the path is the same).
    #[test]
    fn the_same_drop_twice_is_drawn_once() {
        let dir = civil_engine::test_support::TempDir::new("waterdrop-twice");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        p.save_surface(&surface(plane())).unwrap();
        let mut host = TestHost { doc: Document::new(), layers: Vec::new(), records: Default::default() };
        let run = |host: &mut TestHost, at: Vec<[f64; 2]>, mark: bool| run_water_drop(host, &p, WaterDropArgs { surface: "EG".into(), hex: None, at, mark }).unwrap();
        run(&mut host, vec![[60.0, 40.0]], true);
        assert_eq!(host.doc.entities().count(), 4);
        run(&mut host, vec![[60.0, 40.0]], true);
        assert_eq!(host.doc.entities().count(), 4, "replaced, not doubled");
        run(&mut host, vec![[30.0, 70.0]], true);
        assert_eq!(host.doc.entities().count(), 8, "another start adds its own");
        run(&mut host, vec![[60.0, 40.0], [30.0, 70.0]], false);
        let polylines = host.doc.entities().filter(|e| matches!(e, EntityType::Polyline3D(_))).count();
        assert_eq!((polylines, host.doc.entities().count()), (2, 8), "paths replaced; the earlier marks stay");
    }

    #[test]
    fn a_start_off_the_surface_is_named_and_skipped() {
        let (ents, lines, skipped) = drops(&surface(plane()), &[[60.0, 40.0], [200.0, 200.0]], true, 2.0);
        assert_eq!(lines.len(), 1, "one start on the surface");
        assert!(lines[0].contains("m, drop") && lines[0].contains("ended at surface edge"), "{:?}", lines[0]);
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].contains("start 2") && skipped[0].contains("not on the surface"), "{skipped:?}");
        // The path polyline, the X's two strokes and the stop circle.
        assert_eq!(ents.len(), 4, "{ents:?}");
        assert_eq!(ents.iter().filter(|e| matches!(e, EntityType::Polyline3D(_))).count(), 1);
        // MARK=off keeps the path only.
        let (ents, _, _) = drops(&surface(plane()), &[[60.0, 40.0]], false, 2.0);
        assert_eq!(ents.len(), 1);
    }
}
