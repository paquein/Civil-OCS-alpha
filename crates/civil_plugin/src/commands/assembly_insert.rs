//! `RD_ASSEMBLYINSERT`: draw a project copy's assembly section in the
//! drawing as plain lines on `C-ASSEMBLY`, offset to the point given.
//! Running it again for the same assembly replaces what it drew. Nothing is
//! saved in the project.

use super::*;
use civil_engine::corridor::Placed;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use ocs_plugin_api::host::codec::entities::Line;
use ocs_plugin_api::host::codec::types::Vector3;

/// `RD_ASSEMBLYINSERT`'s arguments as the typed form reads them.
#[derive(Debug, Clone, Default, PartialEq)]
struct InsertArgs {
    /// The project copy's name (empty: the dialog picks it).
    name: String,
    /// Where the section's origin goes, as (northing, easting).
    at: Option<[f64; 2]>,
}

/// `AT=` as one point, (northing, easting): typed `x,y` (easting first, as
/// every typed `AT=`; [`at_ne`]).
fn parse_at(v: &str) -> Result<[f64; 2], String> {
    at_ne(v)
}

/// `args` as `RD_ASSEMBLYINSERT` reads them. Shared with [`InsertDialog`],
/// so its line reads as the typed form does.
fn insert_args(args: &str) -> Result<InsertArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_ASSEMBLYINSERT takes no picked object: give the assembly's name, or run it bare.".into());
    }
    let mut out = InsertArgs { name: rest, ..Default::default() };
    for (k, v) in &opts {
        match k.as_str() {
            "AT" => out.at = Some(parse_at(v)?),
            _ => return Err(format!("Unknown option '{k}' (AT)")),
        }
    }
    Ok(out)
}

/// The project copy called `name`: exact spelling first, then `_` read as a
/// space, then ignoring case (as the project's own lookup reads it, and as
/// the typed form reads names elsewhere).
fn find_copy<'a>(copies: &'a [String], name: &str) -> Option<&'a str> {
    let name = name.trim();
    let spaced = name.replace('_', " ");
    copies
        .iter()
        .find(|n| n.as_str() == name)
        .or_else(|| copies.iter().find(|n| n.as_str() == spaced))
        .or_else(|| copies.iter().find(|n| n.eq_ignore_ascii_case(name)))
        .or_else(|| copies.iter().find(|n| n.eq_ignore_ascii_case(&spaced)))
        .map(String::as_str)
}

/// Why a run cannot name a copy: none saved, or not one of them.
fn copy_refusal(p: &Project, copies: &[String], name: &str) -> String {
    if copies.is_empty() {
        return format!(
            "Project '{}' has no assembly copies. Save one from the composer's Assembly tab (RD_COMPOSER), then run RD_ASSEMBLYINSERT again.",
            p.name
        );
    }
    let name = name.trim();
    if name.is_empty() {
        format!("Name the assembly: {}.", copies.join(", "))
    } else {
        format!("No assembly '{name}' in the project (copies: {}).", copies.join(", "))
    }
}

/// `RD_ASSEMBLYINSERT [name] [AT=<x>,<y>]`: draws the project copy's section
/// as lines on `C-ASSEMBLY`, its origin at `AT`, in one undo group. Running
/// it again for the same copy replaces what it drew. Nothing is saved.
/// Bare, or without `AT=`, [`InsertDialog`] chooses the copy and the point:
/// typed in its fields, or picked in the drawing by the dialog's own command
/// after OK (never by a dispatched line, whose Enter would cancel a pick).
pub fn assembly_insert(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = insert_args(args)?;
        let p = project::current(host)?;
        let copies = p.core().assembly_copies();
        if copies.is_empty() {
            return Err(copy_refusal(&p, &copies, &a.name));
        }
        let Some(at) = a.at else {
            // A name on the typed line must be one of the copies; the dialog
            // opens with it chosen. Without AT= the point comes from the
            // dialog too, so no pick is started after it.
            if !a.name.trim().is_empty() && find_copy(&copies, &a.name).is_none() {
                return Err(copy_refusal(&p, &copies, &a.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(InsertDialog::from_project(&p, &a.name))));
            return Ok(());
        };
        run_insert(host, &p, &a.name, at)
    });
}

/// [`assembly_insert`]'s body: load the copy, place its section and draw it
/// in one undo group, replacing what an earlier run for the same copy drew.
fn run_insert(host: &mut dyn HostApi, p: &Project, name: &str, at: [f64; 2]) -> Result<(), String> {
    let copies = p.core().assembly_copies();
    let copy = find_copy(&copies, name).ok_or_else(|| copy_refusal(p, &copies, name))?.to_owned();
    let (assembly, _) =
        p.core().resolve_assembly_copy(&copy).map_err(|e| format!("Assembly '{copy}': {e}"))?;
    let placed = assembly.place(None).map_err(|e| format!("Assembly '{}': {e}", assembly.name))?;
    if placed.points.iter().any(|(_, x, y)| !x.is_finite() || !y.is_finite()) {
        return Err(format!("Assembly '{}': a point of its section is not a finite number.", assembly.name));
    }
    let entities = section_entities(&placed, at);
    // Nothing to draw must not erase what an earlier run drew.
    if entities.is_empty() {
        return Err(format!("Assembly '{}' has no links to draw.", assembly.name));
    }
    let tag = Tag::assembly_insert(&assembly.name);
    host.push_undo(&undo_cmd("RD_ASSEMBLYINSERT"));
    draw::ensure_layers(host);
    let erased = draw::erase_tagged(host, &[draw::LAYER_ASSEMBLY], &tag);
    let n = draw::add_tagged(host, entities, &tag);
    host.bump_geometry();
    host.set_dirty();
    host.push_info(&format!(
        "Civil-OCS: assembly '{}' inserted at N {:.3} E {:.3}: {n_line} on {}{}.",
        assembly.name,
        at[0],
        at[1],
        draw::LAYER_ASSEMBLY,
        if erased > 0 { ", replacing the one drawn before" } else { "" },
        n_line = plural(n, "line")
    ));
    Ok(())
}

/// The placed section's links as drawing lines: section x is the offset and
/// y the elevation, so the origin goes at `at`'s easting and northing.
fn section_entities(placed: &Placed, at: [f64; 2]) -> Vec<EntityType> {
    let point = |i: usize| {
        let (_, x, y) = &placed.points[i];
        Vector3::new(at[1] + x, at[0] + y, 0.0)
    };
    placed
        .links
        .iter()
        .filter(|(i, j)| *i < placed.points.len() && *j < placed.points.len())
        .map(|&(i, j)| {
            let mut line = Line::from_points(point(i), point(j));
            line.common.layer = draw::LAYER_ASSEMBLY.into();
            EntityType::Line(line)
        })
        .collect()
}

/// The bare (or no-AT) `RD_ASSEMBLYINSERT` dialog: the project copy and the
/// point. OK dispatches the typed form; it takes the choice and the point
/// itself, never starting a drawing pick. A refusal reopens it with the
/// message; Cancel changes nothing.
struct InsertDialog {
    /// The project when the dialog opened: what OK checks against.
    core: civil_engine::project::Project,
    /// The project's assembly copies, sorted.
    copies: Vec<String>,
    /// The chosen copy, an index into `copies`.
    copy: usize,
    /// The point as typed, kept on a refusal (`Text`: a `Number` control
    /// would hand the plugin a parsed default, losing what the user gave).
    northing: String,
    easting: String,
    error: Option<String>,
    /// Take the point from a pick in the drawing instead of the fields.
    pick: bool,
    /// The dialog was answered with "pick": the copy chosen, waiting for
    /// the point. The same command takes it, so no dispatched line ever
    /// starts a pick (a dispatch's Enter would cancel it).
    picking: Option<String>,
    /// The chosen copy's section as it will be drawn, each link a segment
    /// in section coordinates (offset, elevation) about its origin: what
    /// follows the cursor at the pick (ux-interaction break 3). Empty when
    /// the section could not be placed; the origin mark still follows.
    outline: Vec<[[f64; 2]; 2]>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl InsertDialog {
    /// The dialog for `p`, with `current` chosen when it names a copy.
    fn from_project(p: &Project, current: &str) -> Self {
        let copies = p.core().assembly_copies();
        let copy = find_copy(&copies, current).and_then(|n| copies.iter().position(|c| c == n)).unwrap_or(0);
        Self {
            core: p.core(),
            copies,
            copy,
            northing: "0".into(),
            easting: "0".into(),
            error: None,
            pick: true,
            picking: None,
            outline: Vec::new(),
            closed: false,
        }
    }

    /// The links of copy `name` as [`section_entities`] draws them, about
    /// the origin; empty when the copy does not load or place (the typed
    /// command says why after the click).
    fn outline_of(&self, name: &str) -> Vec<[[f64; 2]; 2]> {
        let Ok((assembly, _)) = self.core.resolve_assembly_copy(name) else { return Vec::new() };
        let Ok(placed) = assembly.place(None) else { return Vec::new() };
        let at = |i: usize| placed.points.get(i).map(|(_, x, y)| [*x, *y]).filter(|p| p[0].is_finite() && p[1].is_finite());
        placed.links.iter().filter_map(|&(i, j)| Some([at(i)?, at(j)?])).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Insert Assembly").width(470.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Draws the project copy's section as plain lines on C-ASSEMBLY, its origin at the point given. \
                   Running it again for the same assembly replaces what it drew. Nothing is saved in the project."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "assembly".into(),
            label: "Assembly:".into(),
            options: self.copies.clone(),
            default_index: self.copy,
        })
        .with_control(DialogControl::Checkbox {
            id: "pick".into(),
            label: "Pick the point in the drawing (the fields below are used when off)".into(),
            default: self.pick,
        })
        .with_control(DialogControl::Text {
            id: "northing".into(),
            label: "Northing:".into(),
            default: self.northing.clone(),
        })
        .with_control(DialogControl::Text {
            id: "easting".into(),
            label: "Easting:".into(),
            default: self.easting.clone(),
        })
        .submit_label("Insert")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("assembly") {
            if *index < self.copies.len() {
                self.copy = *index;
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("pick") {
            self.pick = *b;
        }
        for (id, field) in [("northing", &mut self.northing), ("easting", &mut self.easting)] {
            match values.get(id) {
                Some(DialogValue::Text(t)) => *field = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *field = x.to_string(),
                _ => {}
            }
        }
        // The typed `AT=` parser's own check, on the point OK would dispatch.
        // The line's AT= is x,y: the easting field first.
        let at = format!("{},{}", self.easting, self.northing);
        if !self.pick {
            parse_at(&at)?;
        }
        let name = self.copies.get(self.copy).ok_or("Pick an assembly.")?.clone();
        // The typed form reads the name back as the same copy: name words
        // single-spaced, and no `=` (an option) or `#` (a picked entity).
        if name.split_whitespace().collect::<Vec<_>>().join(" ") != name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this name"));
        }
        if find_copy(&self.copies, &name).is_none() {
            return Err(format!("No assembly '{name}' in the project."));
        }
        // The copy must still be there.
        self.core.load_assembly_copy(&name).map_err(|e| e.to_string())?;
        if self.pick {
            return Ok(name);
        }
        Ok(format!("RD_ASSEMBLYINSERT {name} AT={at}"))
    }

    /// The typed line for `name` placed at the picked drawing point
    /// (x is the easting, y the northing).
    fn picked_line(name: &str, pt: [f64; 3]) -> String {
        format!("RD_ASSEMBLYINSERT {name} AT={},{}", pt[0], pt[1])
    }
}

impl InteractiveCommand for InsertDialog {
    fn prompt(&self) -> String {
        if let Some(name) = &self.picking {
            return format!("RD_ASSEMBLYINSERT  Pick the origin point for '{name}':");
        }
        match &self.error {
            Some(e) => format!("RD_ASSEMBLYINSERT  {e}. Fix the values:"),
            None => "RD_ASSEMBLYINSERT  Assembly:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some(name) => CommandStep::Dispatch(Self::picked_line(&name, pt)),
            None => CommandStep::NeedPoint,
        }
    }
    /// The section itself follows the cursor, its origin (marked with a
    /// cross) on it: what the click will draw, and where.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.picking.is_none() {
            return Vec::new();
        }
        let mut wires: Vec<PreviewWire> = self
            .outline
            .iter()
            .map(|[a, b]| PreviewWire::Polyline {
                points: vec![[pt[0] + a[0], pt[1] + a[1], 0.0], [pt[0] + b[0], pt[1] + b[1], 0.0]],
                color: Some(crate::station_pick::TICK),
            })
            .collect();
        wires.extend(crate::station_pick::picked_marks(&[pt], crate::station_pick::mark_size()));
        wires
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(name) if self.pick => {
                self.closed = true;
                self.error = None;
                self.outline = self.outline_of(&name);
                self.picking = Some(name);
                CommandStep::NeedPoint
            }
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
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
    use civil_engine::corridor::{Assembly, Side};
    use civil_engine::subassembly::{
        AssemblyFile, Entity, LinkTemplate, Mark, PCode, PCodeLibrary, Parameter, ParameterValue, ParamValue, Piece,
        PointTemplate, RuleTemplate, Subassembly, ASSEMBLY_VERSION, VERSION,
    };
    use civil_engine::test_support::TempDir;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn args_read_the_copy_and_the_point() {
        // AT= is x,y (easting first); the point is kept as (northing, easting).
        let a = insert_args("My Sample AT=30,50").unwrap();
        assert_eq!(a.name, "My Sample");
        assert_eq!(a.at, Some([50.0, 30.0]));
        assert_eq!(insert_args("Sample").unwrap().at, None);
        assert_eq!(insert_args("AT=x,2").unwrap_err(), "AT=x,2: bad point (give it as x,y)");
        assert!(insert_args("AT=50").unwrap_err().contains("give it as x,y"));
        assert!(insert_args("AT=50,inf").unwrap_err().contains("give it as x,y"));
        assert!(insert_args("Z=3").unwrap_err().contains("Unknown option"));
        assert!(insert_args("#A2").unwrap_err().contains("no picked object"));
        // A name's space may be typed as `_`, as elsewhere in the commands.
        let copies = vec!["My Sample".to_owned(), "Other".to_owned()];
        assert_eq!(find_copy(&copies, "my_sample"), Some("My Sample"));
        assert_eq!(find_copy(&copies, "Other"), Some("Other"));
        assert_eq!(find_copy(&copies, "Gone"), None);
    }

    /// The starter lane as the composer writes it: Origin to P1 at 3.5 m
    /// and -2%, one TOP link.
    fn lane() -> Subassembly {
        Subassembly {
            version: VERSION,
            name: "Lane".into(),
            side: Side::Right,
            parameters: vec![Parameter::new("Width", ParameterValue::Number(3.5))],
            targets: vec![],
            geometry: vec![Entity::Polyline { vertices: vec![[0.0, 0.0], [3.5, -0.07]], closed: false }],
            points: vec![PointTemplate { rme: Vec::new(),
                name: "P1".into(),
                codes: vec!["EOP".into()],
                line_by_name: false,
                from: None,
                rule: RuleTemplate::WidthSlope { width: ParamValue::Name("Width".into()), slope: ParamValue::Number(-2.0) },
                reverse: false,
                superelevation: false,
                shoulder: false,
                target: None,
                elevation_target: None,
                mark: Mark::Always,
                auxiliary: false,
            }],
            links: vec![LinkTemplate { rme: Vec::new(), from: "Origin".into(), to: "P1".into(), codes: vec!["TOP".into()], mark: Mark::Always, auxiliary: false }],
            shapes: vec![],
            logic: None,
        }
    }

    /// A temp project holding a copy of [`lane`] as the assembly "SmokeLane".
    fn project_with_copy() -> (TempDir, Project) {
        let dir = TempDir::new("assembly-insert");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        let composer = p.dir.join("composer");
        lane().save(&composer.join("subassemblies/Lane.json")).unwrap();
        let file = AssemblyFile {
            version: ASSEMBLY_VERSION,
            name: "SmokeLane".into(),
            pieces: vec![Piece { subassembly: "Lane".into(), side: None, attach: None, values: vec![], mirror: false }],
        };
        file.save(&composer.join("assemblies/SmokeLane.json")).unwrap();
        (dir, p)
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// [`run_insert`].
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
        output: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), undo: Vec::new(), output: Vec::new() }
        }

        fn lines(&self) -> Vec<&Line> {
            self.doc.entities().filter_map(|e| match e {
                EntityType::Line(l) => Some(l),
                _ => None,
            }).collect()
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
        fn remove_entity(&mut self, handle: Handle) -> bool {
            // A real host drops the entity's XDATA with it.
            self.records.remove(&u64::from(handle));
            self.doc.remove_entity(handle).is_some()
        }
        fn remove_record(&mut self, handle: Handle, app_name: &str) -> bool {
            crate::fake_xdata::remove_record(&mut self.doc, &mut self.records, handle, app_name)
        }
        fn push_undo(&mut self, label: &str) {
            self.undo.push(label.into());
        }
        fn set_dirty(&mut self) {}
        fn push_info(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.output.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.output.push(msg.into());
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

    #[test]
    fn the_insert_draws_and_a_rerun_replaces_it() {
        let (_dir, p) = project_with_copy();
        let mut host = TestHost::new();
        run_insert(&mut host, &p, "smokelane", [10.0, 20.0]).unwrap();
        assert_eq!(host.undo, ["Insert Assembly"], "one undo group");
        assert!(host.layers.iter().any(|l| l == draw::LAYER_ASSEMBLY), "the layer is made first: {:?}", host.layers);
        let lines = host.lines();
        assert_eq!(lines.len(), 1, "one link, one line");
        assert_eq!(lines[0].common.layer, draw::LAYER_ASSEMBLY);
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // Origin at N 10 E 20; P1 3.5 m right and 2% down: x is easting.
        assert!(close(lines[0].start.x, 20.0) && close(lines[0].start.y, 10.0), "{:?}", lines[0].start);
        assert!(close(lines[0].end.x, 23.5) && close(lines[0].end.y, 9.93), "{:?}", lines[0].end);
        assert_eq!(host.records.len(), 1, "the line is tagged");
        let tag = Tag::from_record(host.records.values().next().unwrap()).unwrap();
        assert!(tag.same_as(&Tag::assembly_insert("SmokeLane")), "{tag:?}");

        // The same name again replaces it: one line, at the new place.
        run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap();
        assert_eq!(host.undo, ["Insert Assembly", "Insert Assembly"], "each run is its own group");
        let lines = host.lines();
        assert_eq!(lines.len(), 1, "the old line is gone, not doubled");
        assert!(close(lines[0].start.x, 0.0) && close(lines[0].start.y, 0.0));
        assert_eq!(host.records.len(), 1);
        assert!(host.output.iter().any(|m| m.contains("replacing the one drawn before")), "{:?}", host.output);
    }

    #[test]
    fn an_updated_copy_is_drawn_and_a_damaged_one_leaves_the_drawing() {
        let (_dir, p) = project_with_copy();
        let mut host = TestHost::new();
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap();
        assert!(close(host.lines()[0].end.x, 3.5));

        // The composer's Update rewrote the copy from a wider library piece:
        // the next insert places the copy as it is now.
        let mut wider = lane();
        wider.parameters[0].value = ParameterValue::Number(4.25);
        wider.save(&p.dir.join("composer/subassemblies/Lane.json")).unwrap();
        run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap();
        assert_eq!(host.lines().len(), 1, "the old line is replaced");
        assert!(close(host.lines()[0].end.x, 4.25), "{:?}", host.lines()[0].end);

        // A damaged copy is refused, and the drawing keeps what it had.
        std::fs::write(p.dir.join("composer/assemblies/SmokeLane.json"), "{not json").unwrap();
        let err = run_insert(&mut host, &p, "SmokeLane", [5.0, 5.0]).unwrap_err();
        assert!(err.contains("SmokeLane"), "{err}");
        assert_eq!(host.lines().len(), 1);
        assert!(close(host.lines()[0].end.x, 4.25), "nothing was erased");
    }

    #[test]
    fn a_copy_with_nothing_to_draw_keeps_the_earlier_drawing() {
        let (_dir, p) = project_with_copy();
        let mut host = TestHost::new();
        run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap();
        // The lane loses its only link.
        let mut bare = lane();
        bare.links.clear();
        bare.save(&p.dir.join("composer/subassemblies/Lane.json")).unwrap();
        let err = run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap_err();
        assert!(err.contains("no links"), "{err}");
        assert_eq!(host.lines().len(), 1, "the earlier section stays");
        assert_eq!(host.undo.len(), 1, "no undo group for a refusal");
    }

    #[test]
    fn a_non_finite_section_is_refused_before_anything_is_erased() {
        let (_dir, p) = project_with_copy();
        let mut host = TestHost::new();
        run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap();
        // A width and slope so large that the point overflows to infinity.
        let mut huge = lane();
        huge.parameters[0].value = ParameterValue::Number(1e300);
        huge.points[0].rule = RuleTemplate::WidthSlope { width: ParamValue::Name("Width".into()), slope: ParamValue::Number(-1e300) };
        huge.save(&p.dir.join("composer/subassemblies/Lane.json")).unwrap();
        let err = run_insert(&mut host, &p, "SmokeLane", [0.0, 0.0]).unwrap_err();
        assert!(err.contains("not a finite number"), "{err}");
        assert_eq!(host.lines().len(), 1, "the earlier section stays");
        assert_eq!(host.undo.len(), 1, "no undo group for a refusal");
    }

    #[test]
    fn the_dialog_takes_the_copy_and_point_and_dispatches() {
        let (_dir, p) = project_with_copy();
        let mut d = InsertDialog::from_project(&p, "smokelane");
        assert!(d.modal_dialog().is_some());
        assert_eq!(d.prompt(), "RD_ASSEMBLYINSERT  Assembly:");
        let v = std::collections::HashMap::from([
            ("assembly".to_string(), DialogValue::Choice { index: 0, text: "SmokeLane".into() }),
            ("pick".to_string(), DialogValue::Bool(false)),
            ("northing".to_string(), DialogValue::Number(5.0)),
            ("easting".to_string(), DialogValue::Number(-2.5)),
        ]);
        assert_eq!(dispatch_of(d.on_dialog_response(DialogResponse::Submitted(v))), "RD_ASSEMBLYINSERT SmokeLane AT=-2.5,5");
        assert!(d.modal_dialog().is_none(), "the host asks again after a dispatch; the dialog stays closed");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = InsertDialog::from_project(&p, "");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// "Pick the point" (the default): OK keeps the command for one point
    /// pick, which then dispatches the typed form; the fields are ignored.
    /// Enter or Esc while picking ends it with nothing drawn.
    #[test]
    fn the_dialog_picks_the_point_in_the_drawing() {
        let (_dir, p) = project_with_copy();
        let mut d = InsertDialog::from_project(&p, "");
        let v = std::collections::HashMap::from([
            ("assembly".to_string(), DialogValue::Choice { index: 0, text: "SmokeLane".into() }),
            ("pick".to_string(), DialogValue::Bool(true)),
            ("northing".to_string(), DialogValue::Text("not a number".into())),
            ("easting".to_string(), DialogValue::Text("".into())),
        ]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "no dialog while picking");
        assert!(d.prompt().contains("Pick the origin point for 'SmokeLane'"), "{}", d.prompt());
        // The section follows the cursor (break 3): the lane's one link,
        // Origin to 3.5 m right and 0.07 down, drawn from the cursor, and
        // the origin's cross.
        let wires = d.on_cursor_move([100.0, 50.0, 0.0]);
        let link = wires.iter().find_map(|w| match w {
            PreviewWire::Polyline { points, .. } if (points[1][0] - 103.5).abs() < 1e-9 => Some(points.clone()),
            _ => None,
        });
        let link = link.unwrap_or_else(|| panic!("no link in the preview: {wires:?}"));
        assert_eq!(link[0], [100.0, 50.0, 0.0]);
        assert!((link[1][1] - 49.93).abs() < 1e-9, "{link:?}");
        assert_eq!(wires.len(), 3, "the link and the two strokes of the origin's cross");
        // Drawing x is the easting, y the northing, and AT= takes x,y.
        assert_eq!(dispatch_of(d.on_point([120.5, 340.25, 0.0])), "RD_ASSEMBLYINSERT SmokeLane AT=120.5,340.25");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = InsertDialog::from_project(&p, "");
        let v = std::collections::HashMap::from([
            ("assembly".to_string(), DialogValue::Choice { index: 0, text: "SmokeLane".into() }),
            ("pick".to_string(), DialogValue::Bool(true)),
        ]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Done), "Enter while picking cancels");
        // Nothing follows the cursor while the dialog is open.
        let mut d = InsertDialog::from_project(&p, "");
        assert!(d.on_cursor_move([1.0, 2.0, 0.0]).is_empty());
    }

    #[test]
    fn no_copies_is_a_clear_refusal() {
        let dir = TempDir::new("assembly-insert-empty");
        let p = Project { name: "Job".into(), dir: dir.join("Job") };
        let err = run_insert(&mut TestHost::new(), &p, "Sample", [0.0, 0.0]).unwrap_err();
        assert!(err.contains("has no assembly copies"), "{err}");
        assert!(err.contains("RD_COMPOSER"), "{err}");
        let (_dir, p) = project_with_copy();
        let err = run_insert(&mut TestHost::new(), &p, "Other", [0.0, 0.0]).unwrap_err();
        assert!(err.contains("No assembly 'Other'"), "{err}");
        assert!(err.contains("SmokeLane"), "the copies are listed: {err}");
    }

    /// [`run_insert`]'s resolution, less the error prefix.
    fn resolved(p: &Project, name: &str) -> Result<Assembly, String> {
        p.core().resolve_assembly_copy(name).map(|(a, _)| a).map_err(|e| e.to_string())
    }

    #[test]
    fn the_project_codes_resolve_the_copy() {
        let (_dir, p) = project_with_copy();
        let composer = p.dir.join("composer");
        // A code the starter library does not know takes the side.
        let mut sub = lane();
        sub.points[0].codes = vec!["CUSTOM".into()];
        sub.save(&composer.join("subassemblies/Lane.json")).unwrap();
        let names = |a: &Assembly| -> Vec<String> {
            a.components.iter().flat_map(|c| c.points.iter().map(|p| p.name.clone())).collect()
        };
        assert_eq!(names(&resolved(&p, "SmokeLane").unwrap()), ["CUSTOM_R"]);

        // The project's codes.json gives it no side, so the name has none.
        let mut codes = PCodeLibrary::default();
        codes.points.push(PCode { name: "CUSTOM".into(), side: false });
        codes.save(&composer.join(PCodeLibrary::FILE_NAME)).unwrap();
        assert_eq!(names(&resolved(&p, "SmokeLane").unwrap()), ["CUSTOM"]);
    }

    #[test]
    fn an_unreadable_codes_file_is_refused() {
        let (_dir, p) = project_with_copy();
        let path = p.dir.join("composer").join(PCodeLibrary::FILE_NAME);
        std::fs::write(&path, "{ not json").unwrap();
        let err = resolved(&p, "SmokeLane").unwrap_err();
        assert!(err.contains("codes.json"), "{err}");
        std::fs::remove_file(&path).unwrap();
        assert!(resolved(&p, "SmokeLane").is_ok(), "no file: the starter codes");
    }

    /// The point fields are text, so the typed `AT=` parser's refusal is the
    /// dialog's, and a refused value stays as typed. A `Number` control would
    /// hand the plugin the default (the host parses and falls back), losing
    /// what the user gave.
    #[test]
    fn the_dialog_refuses_a_bad_point_and_keeps_it() {
        let (_dir, p) = project_with_copy();
        let d = InsertDialog::from_project(&p, "");
        let def = d.modal_dialog().unwrap();
        let text = |def: &DialogDef, id: &str| def.rows.iter().flat_map(|r| &r.controls).find_map(|c| match c {
            DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
            _ => None,
        });
        assert_eq!(text(&def, "northing").as_deref(), Some("0"));
        assert_eq!(text(&def, "easting").as_deref(), Some("0"));

        let submit = |d: &mut InsertDialog, n: &str, e: &str| {
            let values = std::collections::HashMap::from([
                ("assembly".to_string(), DialogValue::Choice { index: 0, text: d.copies[0].clone() }),
                ("pick".to_string(), DialogValue::Bool(false)),
                ("northing".to_string(), DialogValue::Text(n.into())),
                ("easting".to_string(), DialogValue::Text(e.into())),
            ]);
            d.on_dialog_response(DialogResponse::Submitted(values))
        };
        for (n, e) in [("abc", "0"), ("", "0"), ("-1", "x")] {
            let mut d = InsertDialog::from_project(&p, "");
            assert!(matches!(submit(&mut d, n, e), CommandStep::NeedPoint), "{n},{e}");
            let def = d.modal_dialog().expect("reopened");
            assert!(
                def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains(&format!("AT={e},{n}")) )),
                "no typed AT= refusal for {n},{e}: {:?}",
                d.error
            );
            assert_eq!(text(&def, "northing").as_deref(), Some(n), "{n} not kept");
            assert_eq!(text(&def, "easting").as_deref(), Some(e), "{e} not kept");
        }

        // A good point dispatches the typed form.
        let mut d = InsertDialog::from_project(&p, "");
        match submit(&mut d, " 10 ", "-20") {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_ASSEMBLYINSERT SmokeLane AT=-20,10"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none(), "the dialog closes after a dispatch");
    }
}
