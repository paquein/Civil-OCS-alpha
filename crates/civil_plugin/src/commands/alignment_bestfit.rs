//! `RD_ALIGNBESTFIT`: a new alignment fitted with straight lines through
//! ordered points (W9, first slice; Civil 3D's Best Fit Alignment, lines
//! only for now).

use super::*;
use civil_engine::alignment::best_fit;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_ALIGNBESTFIT`'s arguments as the typed form reads them.
#[derive(Debug, Clone, PartialEq)]
struct BestFitArgs {
    /// The new alignment's name, spaces read from `_`.
    name: String,
    /// A point group's name, as typed (a `_` reads as a space in matching).
    group: Option<String>,
    /// A drawn polyline's handle.
    hex: Option<String>,
    /// Largest perpendicular distance from a fitted line, in metres.
    tol: f64,
    /// Radius for the interior PIs; `None` leaves them as angle points.
    radius: Option<f64>,
    /// `ARC=<first>-<last>`: the 1-based point range fitted with a tangent
    /// arc between a line before it and a line after it.
    arc: Option<(usize, usize)>,
}

fn parse_positive(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| format!("{what}={text}: needs a number above 0"))
}

/// `ARC=<first>-<last>`: 1-based point numbers, the arc run.
fn parse_arc_range(text: &str) -> Result<(usize, usize), String> {
    let bad = || format!("ARC={text}: write the arc's first and last point, like ARC=4-9");
    let (a, b) = text.split_once('-').ok_or_else(bad)?;
    let (a, b) = (a.trim().parse::<usize>().map_err(|_| bad())?, b.trim().parse::<usize>().map_err(|_| bad())?);
    if a == 0 || b < a {
        return Err(bad());
    }
    Ok((a, b))
}

/// `args` as `RD_ALIGNBESTFIT` reads them. Shared with [`BestFitDialog`], so
/// its line reads as the typed form does.
fn best_fit_args(args: &str) -> Result<BestFitArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if !rest.is_empty() {
        return Err(format!("'{rest}': write NAME=<new> and GROUP=<point group> or pick a polyline (options NAME, GROUP, TOL, R, ARC)"));
    }
    for (k, _) in &opts {
        if !["NAME", "GROUP", "TOL", "R", "ARC"].contains(&k.as_str()) {
            return Err(format!("Unknown option '{k}' (NAME, GROUP, TOL, R, ARC)"));
        }
    }
    let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    let name = match get("NAME") {
        Some(n) => n.replace('_', " ").trim().to_owned(),
        None => return Err("Give the new alignment's name: NAME=<new> (spaces as _)".into()),
    };
    if name.is_empty() {
        return Err("NAME= needs the new alignment's name".into());
    }
    let tol = match get("TOL") {
        Some(t) => parse_positive(&t, "TOL")?,
        None => best_fit::DEFAULT_TOL,
    };
    let radius = match get("R") {
        Some(r) => Some(parse_positive(&r, "R")?),
        None => None,
    };
    let arc = match get("ARC") {
        Some(t) => Some(parse_arc_range(&t)?),
        None => None,
    };
    if arc.is_some() && radius.is_some() {
        return Err("ARC= fits its own radius: leave R= out".into());
    }
    Ok(BestFitArgs { name, group: get("GROUP"), hex, tol, radius, arc })
}

/// `RD_ALIGNBESTFIT NAME=<new> (GROUP=<point group> | #<polyline handle>)
/// [TOL=0.5] [R=<radius>]`: a new alignment of straight lines fitted through
/// the points, in order — the group's points by number, or a picked
/// polyline's vertices. The points are split greedily into runs, each within
/// `TOL` of its total-least-squares line; neighbouring lines meet at the PIs
/// and `R=` curves those PIs (the ends stay straight). The fitted deviation
/// of each line (largest and RMS) is reported. Duplicates, a last point that
/// can't form a line, parallel neighbours, an object that isn't a polyline
/// and an existing name are refused. Arcs are not fitted yet. The alignment
/// is saved and drawn in one undo step. Bare, it opens [`BestFitDialog`].
pub fn align_best_fit(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            host.start_interactive(crate::commands::polished(Box::new(BestFitDialog::from_project(&p))));
            return Ok(());
        }
        let a = best_fit_args(args)?;
        let p = project::current(host)?;
        run_best_fit(host, &p, &a)
    });
}

/// [`align_best_fit`]'s body: resolve the points, fit, save and draw.
fn run_best_fit(host: &mut dyn HostApi, p: &Project, a: &BestFitArgs) -> Result<(), String> {
    let existing: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    if existing.iter().any(|n| n.eq_ignore_ascii_case(&a.name)) {
        return Err(format!("There is already an alignment named '{}'.", a.name));
    }
    let points = points_of(host, p, a)?;
    let mut arc_fit = None;
    let (lines, pis) = if let Some((from, to)) = a.arc {
        let f = best_fit::fit_arc(&points, from - 1, to - 1).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
        let pis = best_fit::arc_pis(&f).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
        let lines = vec![f.before.clone(), f.after.clone()];
        arc_fit = Some(f);
        (lines, pis)
    } else {
        let lines = best_fit::fit(&points, a.tol).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
        let pis = best_fit::pis(&lines, a.radius).map_err(|e| format!("Can't fit '{}': {e}.", a.name))?;
        (lines, pis)
    };
    let geom = build::from_pis(&pis).map_err(|e| format!("Can't build '{}': {e}.", a.name))?;
    let data = AlignmentData {
        name: Some(a.name.clone()),
        desc: Some(if a.arc.is_some() {
            format!("Best fit through {}, line-arc-line", plural(points.len(), "point"))
        } else {
            format!("Best fit through {}, TOL={} m", plural(points.len(), "point"), a.tol)
        }),
        sta_start: Some(0.0),
        coord_geom: geom,
        ..Default::default()
    };
    let built = Alignment::new(&data).map_err(|e| format!("Can't build '{}': {e}.", a.name))?;

    p.save_alignment(&data)?;
    host.push_undo(&undo_cmd("RD_ALIGNBESTFIT"));
    draw_alignment(host, &data)?;
    host.bump_geometry();
    host.set_dirty();

    for (i, l) in lines.iter().enumerate() {
        host.push_output(&format!("  line {}: {}, max deviation {:.3} m, RMS {:.3} m.", i + 1, plural(l.points, "point"), l.max_dev, l.rms_dev));
    }
    if let Some(f) = &arc_fit {
        host.push_output(&format!(
            "  arc: {}, radius {:.3} m, largest misfit {:.3} m, RMS {:.3} m; line points up to {:.3} m from the alignment.",
            plural(f.points, "point"), f.radius, f.max_misfit, f.rms_misfit, f.line_max_dev
        ));
    }
    let curves = built.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
    let tol_note = if a.arc.is_some() { String::new() } else { format!(" (TOL={} m)", a.tol) };
    let mut info = format!(
        "Civil-OCS: best-fit alignment '{}': {} fitted with {}{tol_note}, {:.3} m, {}",
        a.name,
        plural(points.len(), "point"),
        plural(lines.len(), "line"),
        built.length,
        plural(curves, "curve")
    );
    if let Some(r) = a.radius {
        info += &format!(" of radius {r} m");
    }
    info += ".";
    host.push_info(&info);
    Ok(())
}

/// The ordered points to fit: the group's members (number order) or the
/// picked polyline's vertices (drawing order).
fn points_of(host: &mut dyn HostApi, p: &Project, a: &BestFitArgs) -> Result<Vec<Point>, String> {
    match (&a.group, &a.hex) {
        (Some(_), Some(h)) => Err(format!("Give GROUP= or the polyline #{h}, not both.")),
        (Some(g), None) => {
            let store = p.points()?;
            let numbers = store.members(g).map_err(|e| e.to_string())?;
            let points: Vec<Point> = numbers.iter().filter_map(|n| store.get(*n)).map(|q| q.point()).collect();
            if points.is_empty() {
                return Err(format!("Point group '{g}' has no points."));
            }
            Ok(points)
        }
        (None, Some(hex)) => polyline_points(host, hex),
        (None, None) => Err("Give GROUP=<point group> or pick a polyline (#<handle>).".into()),
    }
}

/// [`points_of`] for a drawn polyline: its vertices, in order.
fn polyline_points(host: &mut dyn HostApi, hex: &str) -> Result<Vec<Point>, String> {
    let h = u64::from_str_radix(hex.trim_start_matches('#'), 16).map_err(|_| format!("bad handle '{hex}'"))?;
    let entity = host
        .entities_batch(&[Handle::from(h)])?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| format!("Object {h:X} is not in this drawing. Pick a polyline."))?;
    // The project's own drawing retraces geometry it already has, as for
    // RD_ALIGNDEFINE: fitting a drawn alignment would fit its own output.
    if let Some(tag) = Tag::read(host, Handle::from(h)) {
        return Err(format!(
            "Object {h:X} is Civil-OCS's own drawing ({} '{}'), not a polyline to fit; draw or pick a plain polyline.",
            tag.kind, tag.name
        ));
    }
    polyline_vertices(&entity).ok_or_else(|| {
        format!(
            "Object {h:X} is {}, not a polyline. RD_ALIGNBESTFIT fits the vertices of a polyline.",
            draw::entity_kind(&entity)
        )
    })
}

/// A polyline's vertices in drawing order, as plan points.
fn polyline_vertices(e: &EntityType) -> Option<Vec<Point>> {
    Some(match e {
        EntityType::LwPolyline(pl) => pl.vertices.iter().map(|v| Point::new(v.location.y, v.location.x)).collect(),
        EntityType::Polyline2D(pl) => pl.vertices.iter().map(|v| Point::new(v.location.y, v.location.x)).collect(),
        EntityType::Polyline(pl) => pl.vertices.iter().map(|v| Point::new(v.location.y, v.location.x)).collect(),
        EntityType::Polyline3D(pl) => pl.vertices.iter().map(|v| Point::new(v.position.y, v.position.x)).collect(),
        _ => return None,
    })
}

/// Where [`BestFitDialog`] is: showing the form, taking the polyline pick
/// after OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum BestFitStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_ALIGNBESTFIT` dialog: name, source (a point group or a
/// polyline pick), TOL and R. OK with a group dispatches the typed line and
/// picks nothing; with "Pick a polyline" it takes the pick here (a Dispatch
/// may not lead into a pick) and then dispatches with the handle.
struct BestFitDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// Offered point groups; the choice after them is the pick.
    groups: Vec<String>,
    /// 0..groups.len(): a group; groups.len(): pick a polyline.
    source: usize,
    name: String,
    tol: String,
    r: String,
    /// `first-last` point range for a fitted arc; blank = none.
    arc: String,
    error: Option<String>,
    stage: BestFitStage,
    /// The typed line so far, without the handle.
    line: String,
}

impl BestFitDialog {
    fn from_project(p: &Project) -> Self {
        let groups: Vec<String> = p.points().map(|s| s.groups.into_iter().map(|g| g.name).collect()).unwrap_or_default();
        let existing: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let name = (1..).map(|i| format!("Best Fit {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap_or_default();
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            groups,
            source: 0,
            name,
            tol: format!("{}", best_fit::DEFAULT_TOL),
            r: String::new(),
            arc: String::new(),
            error: None,
            stage: BestFitStage::Form,
            line: String::new(),
        }
    }

    fn options(&self) -> Vec<String> {
        let mut out = self.groups.clone();
        out.push("Pick a polyline".into());
        out
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Best Fit Alignment").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        d.with_control(DialogControl::InfoText {
            text: "Straight lines fitted through ordered points: a point group's points (by number) or a picked polyline's \
                   vertices. Each run stays within TOL of its regression line; neighbouring lines meet at PIs, which R rounds \
                   with a curve. Arcs are not fitted yet. The deviations are reported."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "source".into(), label: "Fit through:".into(), options: self.options(), default_index: self.source })
        .with_control(text("name", "New alignment name:", &self.name))
        .with_control(text("tol", "Tolerance TOL (m):", &self.tol))
        .with_control(text("r", "PI radius R (m), blank for angle points:", &self.r))
        .with_control(text("arc", "Arc through points (first-last, e.g. 4-9), blank for none:", &self.arc))
        .submit_label("Create")
    }

    /// The typed line for the values as given, or why the typed form would
    /// refuse it. A polyline pick is added after OK.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        if let Some(DialogValue::Choice { index, .. }) = values.get("source") {
            if *index < self.options().len() {
                self.source = *index;
            }
        }
        (self.name, self.tol, self.r, self.arc) = (text("name"), text("tol"), text("r"), text("arc"));
        if self.name.is_empty() {
            return Err("give the new alignment a name".into());
        }
        // The typed line carries spaces as `_`; a real `_` would come back
        // as a space, so this name can't ride.
        let token = carried_token(&self.name).filter(|t| t.replace('_', " ") == self.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this name (single spaces between words; no =, # or _)", self.name)
        })?;
        let existing: Vec<String> = self.project.alignments().into_iter().filter_map(|d| d.name).collect();
        if existing.iter().any(|n| n.eq_ignore_ascii_case(&self.name)) {
            return Err(format!("there is already an alignment named '{}'", self.name));
        }
        let tol = parse_positive(&self.tol, "TOL")?;
        let radius = if self.r.is_empty() { None } else { Some(parse_positive(&self.r, "R")?) };
        let arc = if self.arc.is_empty() { None } else { Some(parse_arc_range(&self.arc)?) };
        if arc.is_some() && radius.is_some() {
            return Err("ARC= fits its own radius: leave R= out".into());
        }
        let mut words = vec!["RD_ALIGNBESTFIT".to_owned(), format!("NAME={token}")];
        // TOL doesn't apply with ARC=, as in the typed form.
        if arc.is_none() {
            words.push(format!("TOL={}", self.tol));
        }
        if let Some(r) = &radius {
            words.push(format!("R={r}"));
        }
        if let Some((a, b)) = arc {
            words.push(format!("ARC={a}-{b}"));
        }
        let picking = self.source >= self.groups.len();
        if !picking {
            let group = &self.groups[self.source];
            let gtoken = carried_token(group).ok_or_else(|| format!("'{group}': the typed line can't carry this point group's name"))?;
            if find_named(&self.groups, &gtoken) != Some(self.source) {
                return Err(format!("'{group}': the typed line would read another point group."));
            }
            words.push(format!("GROUP={gtoken}"));
        }
        let line = line(&words.iter().map(String::as_str).collect::<Vec<_>>());
        let read = best_fit_args(line.strip_prefix("RD_ALIGNBESTFIT ").unwrap_or_default())?;
        if read.name != self.name || read.tol != tol || read.radius != radius || read.arc != arc {
            return Err("The typed line would read the values differently.".into());
        }
        if !picking && read.group.as_deref().and_then(|g| find_named(&self.groups, g)) != Some(self.source) {
            return Err("The typed line would read another point group.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for BestFitDialog {
    fn prompt(&self) -> String {
        match self.stage {
            BestFitStage::Form => match &self.error {
                Some(e) => format!("RD_ALIGNBESTFIT  {e}. Fix the values:"),
                None => "RD_ALIGNBESTFIT  Best-fit alignment:".into(),
            },
            BestFitStage::Pick => "RD_ALIGNBESTFIT  Select the polyline to fit:".into(),
            BestFitStage::Done => String::new(),
        }
    }

    /// The object pick comes after OK only when "Pick a polyline" was chosen.
    fn needs_object_pick(&self) -> bool {
        self.stage == BestFitStage::Pick
    }

    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != BestFitStage::Pick {
            return CommandStep::NeedPoint;
        }
        self.stage = BestFitStage::Done;
        CommandStep::Dispatch(format!("{} #{:X}", self.line, u64::from(handle)))
    }

    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }

    /// Enter keeps the dialog while it is open, cancels at the pick, and
    /// just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            BestFitStage::Form => CommandStep::NeedPoint,
            BestFitStage::Pick => CommandStep::Cancel,
            BestFitStage::Done => CommandStep::Done,
        }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == BestFitStage::Form).then(|| self.dialog())
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = BestFitStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.line = line;
                if self.source < self.groups.len() {
                    // A group: the typed line already says everything.
                    self.stage = BestFitStage::Done;
                    CommandStep::Dispatch(self.line.clone())
                } else {
                    self.stage = BestFitStage::Pick;
                    CommandStep::NeedPoint
                }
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

    #[test]
    fn a_name_of_only_underscores_is_refused() {
        let e = best_fit_args("NAME=_ GROUP=g").unwrap_err();
        assert!(e.contains("NAME="), "{e}");
    }
    use civil_engine::points::{CogoPoint, PointGroup, PointStore};
    use ocs_plugin_api::host::codec::entities::{Line, LwPolyline};
    use ocs_plugin_api::host::codec::types::Vector2;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;

    /// A drawing plus CIVIL records: enough for the command's entity reads
    /// and its redraw.
    struct TestHost {
        doc: Document,
        layers: Vec<String>,
        records: HashMap<u64, ExtendedDataRecord>,
        output: Vec<String>,
        undos: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), layers: Vec::new(), records: Default::default(), output: Vec::new(), undos: Vec::new() }
        }

        /// Handles of the entities carrying `tag`.
        fn tagged(&self, tag: &Tag) -> Vec<Handle> {
            self.doc
                .entities()
                .filter(|e| Tag::read(self, e.common().handle).is_some_and(|t| &t == tag))
                .map(|e| e.common().handle)
                .collect()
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
            self.undos.push(label.into());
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

    fn store_with(points: &[(f64, f64)], group: &str) -> PointStore {
        let list: Vec<CogoPoint> = points
            .iter()
            .enumerate()
            .map(|(i, (n, e))| CogoPoint { number: i as u32 + 1, name: None, northing: *n, easting: *e, elevation: None, desc: String::new(), layer: None })
            .collect();
        let numbers = list.iter().map(|p| p.number).collect();
        PointStore { points: list, groups: vec![PointGroup { name: group.into(), points: numbers, ..Default::default() }], ..Default::default() }
    }

    /// Two straight runs meeting at (20, 0): three points each, n then e.
    fn bend() -> Vec<(f64, f64)> {
        vec![(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (20.0, 20.0), (20.0, 30.0)]
    }

    fn built(p: &Project, name: &str) -> Alignment {
        Alignment::new(&p.alignment(name).unwrap()).unwrap()
    }

    fn temp(tag: &str) -> Project {
        crate::project::tests::temp_project(tag)
    }

    /// Run the typed form, for the tests that expect it to succeed.
    fn run(host: &mut TestHost, p: &Project, args: &str) {
        run_best_fit(host, p, &best_fit_args(args).unwrap()).unwrap();
    }

    #[test]
    fn a_group_of_points_makes_a_two_line_alignment() {
        let p = temp("bestfit-group");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut host = TestHost::new();
        run(&mut host, &p, "NAME=Fit GROUP=Bend");

        let a = built(&p, "Fit");
        assert_eq!(a.elements.len(), 2, "two lines and no curves");
        assert!((a.length - 50.0).abs() < 1e-9, "{}", a.length);
        assert!(a.elements[0].start().distance(Point::new(0.0, 0.0)) < 1e-9, "starts at the first point");
        assert!(a.elements.last().unwrap().end().distance(Point::new(20.0, 30.0)) < 1e-9, "ends at the last point");
        assert!(host.output.iter().any(|m| m.contains("line 1: 3 points, max deviation 0.000 m, RMS 0.000 m")), "{:?}", host.output);
        assert!(host.output.iter().any(|m| m.contains("line 2: 3 points, max deviation 0.000 m")), "{:?}", host.output);
        let info = host.output.iter().find(|m| m.contains("best-fit alignment 'Fit'")).unwrap_or_else(|| panic!("no summary: {:?}", host.output));
        assert!(info.contains("6 points fitted with 2 lines (TOL=0.5 m), 50.000 m, 0 curves"), "{info}");
        assert_eq!(host.undos, ["Best Fit Alignment"], "one undo step");
        assert!(!host.tagged(&Tag::alignment("Fit")).is_empty(), "the alignment was drawn");
    }

    /// Tangent line, arc of radius 100 (0..60 degrees about the origin),
    /// tangent line: seven points the arc run of which is 3-7.
    fn line_arc_line() -> Vec<(f64, f64)> {
        let on = |d: f64| (100.0 * d.to_radians().cos(), 100.0 * d.to_radians().sin());
        let mut v = vec![(100.0, -200.0), (100.0, -100.0)];
        v.extend([5.0, 15.0, 30.0, 45.0, 55.0].map(on));
        let (t, s, c) = (on(60.0), 60f64.to_radians().sin(), 60f64.to_radians().cos());
        v.push((t.0 - 100.0 * s, t.1 + 100.0 * c));
        v.push((t.0 - 200.0 * s, t.1 + 200.0 * c));
        v
    }

    #[test]
    fn arc_option_fits_a_tangent_arc() {
        let p = temp("bestfit-arc");
        p.save_points(&store_with(&line_arc_line(), "Curve")).unwrap();
        let mut host = TestHost::new();
        run(&mut host, &p, "NAME=Arc GROUP=Curve ARC=3-7");
        let a = built(&p, "Arc");
        let curves: Vec<_> = a.elements.iter().filter(|e| matches!(e, Element::Curve(_))).collect();
        assert_eq!(curves.len(), 1, "one arc between two lines");
        assert!(host.output.iter().any(|m| m.contains("arc: 5 points, radius 100.000 m")), "{:?}", host.output);
    }

    #[test]
    fn arc_option_refusals_change_nothing() {
        let p = temp("bestfit-arc-bad");
        p.save_points(&store_with(&line_arc_line(), "Curve")).unwrap();
        for args in ["NAME=A GROUP=Curve ARC=3", "NAME=A GROUP=Curve ARC=7-3", "NAME=A GROUP=Curve ARC=3-7 R=50", "NAME=A GROUP=Curve ARC=3-4", "NAME=A GROUP=Curve ARC=2-7"] {
            let mut host = TestHost::new();
            let r = best_fit_args(args).and_then(|a| run_best_fit(&mut host, &p, &a));
            assert!(r.is_err(), "{args}");
            assert!(p.alignment("A").is_err(), "{args} must not save");
        }
    }

    #[test]
    fn the_radius_curves_the_interior_pi() {
        let p = temp("bestfit-radius");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut host = TestHost::new();
        run(&mut host, &p, "NAME=BendFit GROUP=Bend R=10");
        let a = built(&p, "BendFit");
        let curves: Vec<&civil_engine::alignment::Curve> =
            a.elements.iter().filter_map(|e| if let Element::Curve(c) = e { Some(c) } else { None }).collect();
        assert_eq!(curves.len(), 1, "the PI is rounded");
        assert!((curves[0].radius - 10.0).abs() < 1e-9, "{}", curves[0].radius);
        assert!(host.output.iter().any(|m| m.contains("1 curve of radius 10 m")), "{:?}", host.output);
    }

    #[test]
    fn a_drawn_polyline_is_fitted_from_its_vertices() {
        let p = temp("bestfit-polyline");
        let mut host = TestHost::new();
        let mut pl = LwPolyline::new();
        // Drawing frame: x is easting, y northing.
        for (e, n) in bend() {
            pl.add_point(Vector2::new(e, n));
        }
        let h = host.add_entity(EntityType::LwPolyline(pl));
        run(&mut host, &p, &format!("NAME=PlFit #{:X}", u64::from(h)));
        let a = built(&p, "PlFit");
        assert_eq!(a.elements.len(), 2);
        assert!((a.length - 50.0).abs() < 1e-9, "{}", a.length);
    }

    #[test]
    fn the_refusals_change_nothing() {
        let p = temp("bestfit-refusals");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut host = TestHost::new();
        let try_run = |host: &mut TestHost, args: &str| run_best_fit(host, &p, &best_fit_args(args).unwrap());

        let e = try_run(&mut host, "NAME=X").unwrap_err();
        assert!(e.contains("Give GROUP=<point group> or pick a polyline"), "{e}");
        let line = host.add_entity(EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0)));
        let e = try_run(&mut host, &format!("NAME=X GROUP=Bend #{:X}", u64::from(line))).unwrap_err();
        assert!(e.contains("not both"), "{e}");
        let e = try_run(&mut host, &format!("NAME=X #{:X}", u64::from(line))).unwrap_err();
        assert!(e.contains("is a Line, not a polyline"), "{e}");
        let e = try_run(&mut host, "NAME=X GROUP=Nowhere").unwrap_err();
        assert!(e.contains("No point group named 'Nowhere'"), "{e}");

        // An existing alignment's name.
        p.save_alignment(&AlignmentData { name: Some("Fit".into()), coord_geom: build::from_pis(&[build::Pi::new(Point::new(0.0, 0.0), None), build::Pi::new(Point::new(0.0, 10.0), None)]).unwrap(), ..Default::default() })
            .unwrap();
        let e = try_run(&mut host, "NAME=Fit GROUP=Bend").unwrap_err();
        assert!(e.contains("already an alignment named 'Fit'"), "{e}");

        // Duplicates, a lone last point and parallel neighbours.
        p.save_points(&store_with(&[(0.0, 0.0), (5.0, 5.0), (5.0, 5.0)], "Dup")).unwrap();
        let e = try_run(&mut host, "NAME=X GROUP=Dup").unwrap_err();
        assert!(e.contains("same place"), "{e}");
        p.save_points(&store_with(&[(0.0, 0.0), (10.0, 0.0), (20.0, 10.0)], "Left")).unwrap();
        let e = try_run(&mut host, "NAME=X GROUP=Left").unwrap_err();
        assert!(e.contains("Point 3") && e.contains("Raise TOL="), "{e}");
        p.save_points(&store_with(&[(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (20.0, 10.0), (30.0, 10.0), (40.0, 10.0)], "Step")).unwrap();
        let e = try_run(&mut host, "NAME=X GROUP=Step").unwrap_err();
        assert!(e.contains("parallel"), "{e}");

        // The options themselves.
        let e = best_fit_args("NAME=X TOL=0").unwrap_err();
        assert!(e.contains("TOL=0: needs a number above 0"), "{e}");
        let e = best_fit_args("NAME=X R=-5").unwrap_err();
        assert!(e.contains("R=-5: needs a number above 0"), "{e}");
        let e = best_fit_args("NAME=X SPEED=5").unwrap_err();
        assert!(e.contains("Unknown option 'SPEED'"), "{e}");
        let e = best_fit_args("NAME=X extra").unwrap_err();
        assert!(e.contains("'extra'"), "{e}");

        // Nothing but the pre-made 'Fit' was saved.
        let names: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        assert_eq!(names, ["Fit"]);
    }

    #[test]
    fn a_civil_tagged_polyline_is_refused() {
        let p = temp("bestfit-tagged");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut host = TestHost::new();
        run(&mut host, &p, "NAME=Fit GROUP=Bend");
        let drawn = host.tagged(&Tag::alignment("Fit"));
        let h = drawn.first().expect("the drawn alignment");
        let e = run_best_fit(&mut host, &p, &best_fit_args(&format!("NAME=Other #{:X}", u64::from(*h))).unwrap()).unwrap_err();
        assert!(e.contains("Civil-OCS's own drawing"), "{e}");
    }

    /// Submit the dialog's form.
    fn submit(d: &mut BestFitDialog, source: usize, name: &str, tol: &str, r: &str) -> CommandStep {
        let v = HashMap::from([
            ("source".to_string(), DialogValue::Choice { index: source, text: String::new() }),
            ("name".to_string(), DialogValue::Text(name.into())),
            ("tol".to_string(), DialogValue::Text(tol.into())),
            ("r".to_string(), DialogValue::Text(r.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// Submit the form with an arc range as well.
    fn submit_arc(d: &mut BestFitDialog, source: usize, r: &str, arc: &str) -> CommandStep {
        let v = HashMap::from([
            ("source".to_string(), DialogValue::Choice { index: source, text: String::new() }),
            ("name".to_string(), DialogValue::Text("Fit".into())),
            ("tol".to_string(), DialogValue::Text("0.5".into())),
            ("r".to_string(), DialogValue::Text(r.into())),
            ("arc".to_string(), DialogValue::Text(arc.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[test]
    fn the_dialog_carries_an_arc_range_and_refuses_it_with_r() {
        let p = temp("bestfit-dialog-arc");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut d = BestFitDialog::from_project(&p);
        let line = dispatched(submit_arc(&mut d, 0, "", "3-7"));
        assert_eq!(line, "RD_ALIGNBESTFIT NAME=Fit ARC=3-7 GROUP=Bend");
        assert_eq!(best_fit_args(line.strip_prefix("RD_ALIGNBESTFIT ").unwrap()).unwrap().arc, Some((3, 7)));
        // A range with R filled is refused as the typed form does.
        let mut d = BestFitDialog::from_project(&p);
        assert!(matches!(submit_arc(&mut d, 0, "50", "3-7"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or_default().contains("leave R= out"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some());
        // A bad range reopens the form.
        assert!(matches!(submit_arc(&mut d, 0, "", "7-3"), CommandStep::NeedPoint));
        assert!(d.error.is_some());
        // The polyline route still picks inside the dialog, with ARC= in its line.
        let pick = d.options().len() - 1;
        assert!(matches!(submit_arc(&mut d, pick, "", "3-7"), CommandStep::NeedPoint));
        assert!(d.needs_object_pick());
        assert_eq!(dispatched(d.on_object_pick(Handle::from(0x2A), [0.0; 3])), "RD_ALIGNBESTFIT NAME=Fit ARC=3-7 #2A");
    }

    fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(line) => line,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn the_dialog_dispatches_a_group_with_no_pick() {
        let p = temp("bestfit-dialog");
        p.save_points(&store_with(&bend(), "Control Points")).unwrap();
        let mut d = BestFitDialog::from_project(&p);
        assert_eq!(d.name, "Best Fit 1");
        assert_eq!(d.options(), ["Control Points", "All Points", "Pick a polyline"]);
        assert!(d.modal_dialog().is_some());
        // A group: OK dispatches the typed line and asks for no pick.
        let line = dispatched(submit(&mut d, 0, "Fit", "0.5", ""));
        assert_eq!(line, "RD_ALIGNBESTFIT NAME=Fit TOL=0.5 GROUP=Control_Points");
        assert!(!d.needs_object_pick());
        assert!(d.modal_dialog().is_none());
        // The line reads back as the same values.
        let read = best_fit_args(line.strip_prefix("RD_ALIGNBESTFIT ").unwrap()).unwrap();
        assert_eq!((read.name.as_str(), read.group.as_deref(), read.tol, read.radius), ("Fit", Some("Control_Points"), 0.5, None));

        // With R, the radius rides too.
        let mut d = BestFitDialog::from_project(&p);
        assert_eq!(dispatched(submit(&mut d, 1, "Everything", "0.25", "50")), "RD_ALIGNBESTFIT NAME=Everything TOL=0.25 R=50 GROUP=All_Points");
    }

    #[test]
    fn the_dialog_picks_a_polyline_when_asked() {
        let p = temp("bestfit-dialog-pick");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        let mut d = BestFitDialog::from_project(&p);
        let pick = d.options().len() - 1;
        assert!(matches!(submit(&mut d, pick, "Fit", "0.5", ""), CommandStep::NeedPoint));
        assert!(d.needs_object_pick(), "the polyline comes next");
        assert_eq!(d.prompt(), "RD_ALIGNBESTFIT  Select the polyline to fit:");
        assert_eq!(dispatched(d.on_object_pick(Handle::from(0x2A), [0.0; 3])), "RD_ALIGNBESTFIT NAME=Fit TOL=0.5 #2A");
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn the_dialog_reopens_on_bad_values_and_suggests_a_free_name() {
        let p = temp("bestfit-dialog-errors");
        p.save_points(&store_with(&bend(), "Bend")).unwrap();
        p.save_alignment(&AlignmentData { name: Some("Best Fit 1".into()), coord_geom: build::from_pis(&[build::Pi::new(Point::new(0.0, 0.0), None), build::Pi::new(Point::new(0.0, 10.0), None)]).unwrap(), ..Default::default() })
            .unwrap();
        let mut d = BestFitDialog::from_project(&p);
        assert_eq!(d.name, "Best Fit 2", "the first free default");
        // An existing name reopens the dialog with the message.
        assert!(matches!(submit(&mut d, 0, "Best Fit 1", "0.5", ""), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "still open");
        assert!(d.error.as_deref().unwrap_or_default().contains("already an alignment named 'Best Fit 1'"), "{:?}", d.error);
        // A name the typed line can't carry (a real _ would read as a space).
        assert!(matches!(submit(&mut d, 0, "Main_Fit", "0.5", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or_default().contains("can't carry this name"), "{:?}", d.error);
        // A bad tolerance.
        assert!(matches!(submit(&mut d, 0, "Fit", "wide", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap_or_default().contains("TOL=wide"), "{:?}", d.error);
        // Cancel closes it.
        d.on_dialog_response(DialogResponse::Cancelled);
        assert!(d.modal_dialog().is_none());
    }
}
