//! `RD_ALIGNADD`: add a drawn LINE or ARC to an alignment's start or end
//! (W14, Civil 3D's Add Fixed Line/Arc). The element keeps its drawn
//! geometry and the save goes through the project's version history.

use super::*;
use civil_engine::history;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// A drawn object touches an alignment end within this many metres.
const ADD_TOL: f64 = 1e-3;

/// `RD_ALIGNADD`'s arguments as the typed form reads them: the alignment's
/// name (empty: the one the object touches) and the drawn object's handle.
#[derive(Debug, Clone, PartialEq)]
struct AlignAddArgs {
    name: String,
    hex: Option<String>,
}

/// `args` as `RD_ALIGNADD` reads them. Shared with [`AddDialog`], so its
/// line reads as the typed form does.
fn align_add_args(args: &str) -> Result<AlignAddArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if let Some((k, _)) = opts.first() {
        return Err(format!("Unknown option '{k}' (RD_ALIGNADD takes an alignment name and a #handle)"));
    }
    Ok(AlignAddArgs { name: rest, hex })
}

/// Check an alignment named on the line, and that it can take an element:
/// it builds, it has no station equations (adding at the start would move
/// them), and its PI table has no changes waiting to be applied (they would
/// undo the add on the next `RD_ALIGNREDRAW`). Returns its stored data.
fn validate_target(p: &Project, name: &str) -> Result<AlignmentData, String> {
    let data = p.alignment(name)?;
    let name = data.name.clone().unwrap_or_else(|| name.to_owned());
    let a = Alignment::new(&data).map_err(|e| format!("'{name}': {e}"))?;
    if !data.sta_equations.is_empty() {
        return Err(format!(
            "'{name}' has {}; adding an element would move {}. Remove {} with RD_ALIGNSTATION first.",
            plural(data.sta_equations.len(), "station equation"),
            one_or(data.sta_equations.len(), "it", "them"),
            one_or(data.sta_equations.len(), "it", "them")
        ));
    }
    let table = p.pi_table_path(&name);
    if table.exists() {
        // The table is only safe to remove when it is the alignment's own,
        // up to date. One that can't be read or checked might hold changes
        // (it was made from other geometry), so it refuses the add instead.
        let rows = pitable::read(&table).map_err(|e| {
            format!("The PI table of '{name}' ({}) can't be read: {e}. Delete it or apply it (RD_ALIGNREDRAW {name}) first.", table.display())
        })?;
        match pitable::unchanged(&a, &rows) {
            Some(true) => {}
            Some(false) => {
                return Err(format!("The PI table of '{name}' has changes not applied yet. Apply them (RD_ALIGNREDRAW {name}) or delete {} first.", table.display()));
            }
            None => {
                return Err(format!(
                    "The PI table of '{name}' ({}) can't be checked against the alignment. Delete it or apply it (RD_ALIGNREDRAW {name}) first.",
                    table.display()
                ));
            }
        }
    }
    Ok(data)
}

/// The alignment the drawn object touches, when the line named none: the
/// only one whose start or end it touches within 1 mm. With none it is
/// refused, giving the nearest gap; with several, each name is given.
fn touched_alignment(p: &Project, drawn: &build::Segment, hex: u64, is_line: bool) -> Result<AlignmentData, String> {
    let what = if is_line { "line" } else { "arc" };
    let mut hits: Vec<AlignmentData> = Vec::new();
    let mut nearest: Option<(f64, String, bool)> = None;
    // An alignment the object touches at both ends (or that can't be built)
    // says so, instead of being passed over as "doesn't touch".
    let mut refused: Vec<String> = Vec::new();
    for d in p.alignments() {
        match build::touched_end(&d, drawn, ADD_TOL) {
            Ok(Some(_)) => hits.push(d),
            Ok(None) => {
                if let Ok((gap, at_start)) = build::nearest_gap(&d, drawn) {
                    if nearest.as_ref().is_none_or(|n| gap < n.0) {
                        nearest = Some((gap, d.name.clone().unwrap_or_default(), at_start));
                    }
                }
            }
            Err(e) => refused.push(format!("'{}': {e}", d.name.clone().unwrap_or_default())),
        }
    }
    match hits.len() {
        1 => Ok(hits.pop().expect("one hit")),
        0 if !refused.is_empty() => Err(format!("The {what} can't be added: {}.", refused.join("; "))),
        0 => {
            let near = nearest.map(|(gap, name, at_start)| {
                format!(" The nearest is '{name}', {gap:.4} m from its {}.", if at_start { "start" } else { "end" })
            });
            Err(format!(
                "The {what} doesn't touch any alignment's start or end (within 1 mm).{} Name the alignment: RD_ALIGNADD <alignment> #{hex:X}",
                near.unwrap_or_default()
            ))
        }
        _ => {
            let list = hits.iter().map(|d| format!("'{}'", d.name.clone().unwrap_or_default())).collect::<Vec<_>>().join(", ");
            Err(format!("The {what} touches {list}; name the alignment to add it to: RD_ALIGNADD <alignment> #{hex:X}"))
        }
    }
}

/// `RD_ALIGNADD [alignment] [#<handle>]`: add a drawn LINE or ARC to the
/// alignment's start or end it touches within 1 mm, whichever it touches.
/// The element keeps its drawn geometry (it is not fitted); one drawn
/// towards the alignment is turned round. A non-tangent joint is reported
/// and the element is still added. Polylines, a gap over 1 mm, an object
/// carrying a CIVIL tag (the project's own drawing, not a new element) and
/// an alignment with station equations are refused, as is a PI table with
/// changes not yet applied (or one that can't be checked). Added at the
/// start, design profiles, corridors, sample line groups and superelevation
/// left at their old stations are listed as now off by the element's
/// length. The add is saved through the project's version
/// history (so the alignment window's Restore undoes it) and the alignment,
/// its offsets and the profile views of them already drawn here are redrawn
/// in one undo step (a view not drawn stays undrawn). With no handle, pick the
/// object next; with no name, the alignment is the one it touches. Bare, it
/// opens [`AddDialog`], which takes the pick itself.
pub fn align_add(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = align_add_args(args)?;
        let p = project::current(host)?;
        if p.alignments().is_empty() {
            return Err(format!("Project '{}' has no alignments. Make one with RD_ALIGNLAYOUT or RD_ALIGNDEFINE.", p.name));
        }
        match (a.hex, a.name.is_empty()) {
            (None, true) => host.start_interactive(crate::commands::polished(Box::new(AddDialog::from_project(&p)))),
            (None, false) => {
                // Fail before the pick when the named alignment can't take
                // the element; the name goes on the line as typed, so the
                // dispatched form reads it back the same way.
                validate_target(&p, &a.name)?;
                host.start_interactive(crate::commands::polished(Box::new(PickDrawn { name: a.name })));
            }
            (Some(hex), _) => run_align_add(host, &p, &a.name, &hex)?,
        }
        Ok(())
    });
}

/// [`align_add`]'s body with a handle: resolve the object and the
/// alignment, add the element, save it through history, and redraw.
fn run_align_add(host: &mut dyn HostApi, p: &Project, name: &str, hex: &str) -> Result<(), String> {
    let h = u64::from_str_radix(hex.trim_start_matches('#'), 16).map_err(|_| format!("bad handle '{hex}'"))?;
    let entity = host
        .entities_batch(&[Handle::from(h)])?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| format!("Object {h:X} is not in this drawing. Pick a line or an arc."))?;
    // Civil-OCS draws an alignment (and its tables, views, …) as tagged
    // objects. Picking one would retrace geometry the project already has,
    // so only an untagged, drawn line or arc is an element.
    if let Some(tag) = draw::Tag::read(host, Handle::from(h)) {
        return Err(format!(
            "Object {h:X} is Civil-OCS's own drawing ({} '{}'), not a drawn line or arc; its geometry is already in the project. Draw a new LINE or ARC to add.",
            tag.kind, tag.name
        ));
    }
    let is_line = match &entity {
        EntityType::Line(_) => true,
        EntityType::Arc(_) => false,
        _ => {
            return Err(format!(
                "Object {h:X} is {}, not a LINE or ARC. RD_ALIGNADD adds one drawn line or arc; chain several objects with RD_ALIGNDEFINE.",
                draw::entity_kind(&entity)
            ))
        }
    };
    let drawn = draw::entity_segments(&entity)
        .and_then(|v| v.into_iter().next())
        .ok_or_else(|| format!("Object {h:X} has no plan geometry to add."))?;

    let data = if name.trim().is_empty() {
        // The object names the alignment; the same checks apply as for one
        // named on the line (a pending PI table would be deleted, …).
        let data = touched_alignment(p, &drawn, h, is_line)?;
        validate_target(p, data.name.as_deref().unwrap_or_default())?;
        data
    } else {
        validate_target(p, name)?
    };
    let name = data.name.clone().unwrap_or_else(|| name.to_owned());
    let added = build::add_segment(&data, drawn, ADD_TOL).map_err(|e| format!("Can't add to '{name}': {e}."))?;

    // An offset alignment stops following its parent: the added element is
    // not part of the parent. Say so, as RD_ALIGNJOIN and RD_ALIGNPICURVE do.
    let mut new = added.data;
    if let Some(link) = &data.offset_of {
        new.kind = Some(data.kind());
        new.offset_of = None;
        host.push_output(&format!("  '{name}' no longer follows '{}': a drawn {} was added.", link.parent, if is_line { "line" } else { "arc" }));
    }
    let b = Alignment::new(&new).map_err(|e| e.to_string())?;

    // Through the version history, so the alignment window's Restore list
    // can put the alignment back as it was. The save is marked `drawn`:
    // this command draws the alignment itself, so the history watcher must
    // not draw it again in a second undo group.
    let label = if is_line { "Add line to alignment" } else { "Add arc to alignment" };
    let recorded = history::apply_drawn(&p.core(), &name, &new, label)?;
    if !recorded.applied.resampled.is_empty() {
        host.push_output(&format!("  Re-sampled {}.", plural(recorded.applied.resampled.len(), "existing-ground profile")));
    }
    for s in &recorded.applied.skipped {
        host.push_output(&format!("  warning: profile '{}' not re-sampled: {}", s.name, s.reason));
    }

    // The element just added: the first at the start, the last at the end.
    let length = b.elements[if added.at_start { 0 } else { b.elements.len() - 1 }].length();
    // Prepending moves every station along with the old geometry, but the
    // things below keep the stations they were made with: they are now off
    // by the element's length, so say so rather than move them silently.
    if added.at_start {
        let review = &recorded.applied.review;
        let mut off: Vec<String> = Vec::new();
        off.extend(review.design_profiles.iter().map(|q| format!("design profile '{}' of '{}'", q.name, q.alignment)));
        off.extend(review.corridors.iter().map(|q| format!("corridor '{}'", q.name)));
        off.extend(review.sample_lines.iter().map(|q| format!("sample line group '{}'", q.name)));
        if p.load_super_file(&name).is_some() {
            off.push("its superelevation".into());
        }
        if !off.is_empty() {
            host.push_output(&format!(
                "  warning: every station moved along by {length:.3} m; these still use their old stations and are now off by {length:.3} m: {}.",
                off.join(", ")
            ));
        }
    }

    // A PI table is derived data, and one left over would undo the add on
    // the next RD_ALIGNREDRAW: it goes. A table with changes not applied
    // refused the add in validate_target. The history entry above kept it,
    // so a Restore puts the table back with the alignment.
    let table = p.pi_table_path(&name);
    if table.exists() {
        civil_engine::history::remove_file(&table).map_err(|e| format!("Cannot remove {}: {e}", table.display()))?;
        host.push_output(&say_the_buttons("  its PI table was removed; RD_ALIGNEDIT writes it again."));
    }

    host.push_undo(&undo_cmd("RD_ALIGNADD"));
    draw_alignment(host, &new)?;
    update_offsets(host, p, &name);
    // A profile view drawn here of the alignment (or of an offset it
    // rebuilt, or of an alignment whose profiles were re-sampled) shows
    // stations that have moved: redraw the views already drawn, in this
    // same undo group. A view not drawn stays undrawn.
    super::profile::redraw_drawn_views(host, p, &recorded.save.alignments);
    host.bump_geometry();
    host.set_dirty();

    if added.turn > 0.01 {
        host.push_output(&format!(
            "  Warning: not tangent at {}: the direction changes by {:.3}° there (added as drawn).",
            draw::format_station(added.joint_station, 2),
            added.turn
        ));
    }
    host.push_info(&format!(
        "Civil-OCS: added a {} ({length:.3} m) to the {} of '{name}': {} elements, {} to {}.",
        if is_line { "line" } else { "arc" },
        if added.at_start { "start" } else { "end" },
        b.elements.len(),
        draw::format_station(b.sta_start, 2),
        draw::format_station(b.sta_end(), 2)
    ));
    Ok(())
}

/// Where [`AddDialog`] is: showing the form, taking the object pick after
/// OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum AddStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_ALIGNADD` dialog: the alignment (or automatic, whichever
/// the object touches). OK checks the name as the typed form would, then
/// takes the object pick here (a Dispatch may not lead into a pick) and
/// dispatches once with the handle. Enter before a click cancels; a refusal
/// reopens the dialog with the message. Cancel changes nothing.
struct AddDialog {
    /// The project when the dialog opened: what OK checks against.
    project: Project,
    /// The project's alignment names, the choice's options after "Automatic".
    names: Vec<String>,
    /// 0: automatic; n: `names[n - 1]`.
    choice: usize,
    error: Option<String>,
    stage: AddStage,
    /// The typed line so far, without the handle.
    line: String,
}

impl AddDialog {
    fn from_project(p: &Project) -> Self {
        let names: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            names,
            choice: 0,
            error: None,
            stage: AddStage::Form,
            line: String::new(),
        }
    }

    fn options(&self) -> Vec<String> {
        let mut out = vec!["Automatic (the alignment it touches)".to_owned()];
        out.extend(self.names.iter().cloned());
        out
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Line / Arc").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not added: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Adds the LINE or ARC picked next to the start or end of an alignment it touches (within 1 mm), \
                   keeping it as drawn. A non-tangent joint is added and reported. Polylines, gaps and station \
                   equations are refused. The save goes into the project's version history."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Add to:".into(), options: self.options(), default_index: self.choice })
        .submit_label("Pick Line or Arc")
    }

    /// The typed line for the values as given, or why the typed form would
    /// refuse it. The handle is added after the click.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.options().len() {
                self.choice = *index;
            }
        }
        if self.choice == 0 {
            let read = align_add_args("")?;
            if !read.name.is_empty() || read.hex.is_some() {
                return Err("The typed line would read the values differently.".into());
            }
            return Ok("RD_ALIGNADD".into());
        }
        let name = self.names.get(self.choice - 1).ok_or("Pick an alignment.")?;
        let token = carried_token(name)
            .ok_or_else(|| format!("'{name}': the typed line can't carry this alignment's name (single spaces between words; no = or #)"))?;
        if find_named(&self.names, &token) != Some(self.choice - 1) {
            return Err(format!("'{name}': the typed line would read another alignment."));
        }
        // OK checks what the typed form checks, so a PI table with changes
        // (deleted by the add) or station equations reopen the dialog now.
        validate_target(&self.project, name)?;
        let line = format!("RD_ALIGNADD {token}");
        let read = align_add_args(line.strip_prefix("RD_ALIGNADD ").unwrap_or_default())?;
        if read.hex.is_some() || find_named(&self.names, &read.name) != Some(self.choice - 1) {
            return Err("The typed line would read the values differently.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for AddDialog {
    fn prompt(&self) -> String {
        match self.stage {
            AddStage::Form => match &self.error {
                Some(e) => format!("RD_ALIGNADD  {e}. Fix the values:"),
                None => "RD_ALIGNADD  Add a line or arc:".into(),
            },
            AddStage::Pick => "RD_ALIGNADD  Select the line or arc to add:".into(),
            AddStage::Done => String::new(),
        }
    }
    /// The object pick comes after OK; before that, clicks do nothing.
    fn needs_object_pick(&self) -> bool {
        self.stage == AddStage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != AddStage::Pick {
            return CommandStep::NeedPoint;
        }
        self.stage = AddStage::Done;
        CommandStep::Dispatch(format!("{} #{:X}", self.line, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open, cancels at the pick, and
    /// just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            AddStage::Form => CommandStep::NeedPoint,
            AddStage::Pick => CommandStep::Cancel,
            AddStage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == AddStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = AddStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.line = line;
                self.stage = AddStage::Pick;
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The typed `RD_ALIGNADD <alignment>` pick: the line or arc next, then one
/// dispatch with its handle. A name given on the line rides as typed.
struct PickDrawn {
    name: String,
}

impl InteractiveCommand for PickDrawn {
    fn prompt(&self) -> String {
        format!("RD_ALIGNADD  Select the line or arc to add to '{}':", self.name)
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_ALIGNADD {} #{:X}", self.name, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::data::{CurveData, ElementData, Rotation, StaEquationData};
    use civil_engine::corridor::CorridorData;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::section::SampleLines;
    use civil_engine::superelevation::SuperFile;
    use ocs_plugin_api::host::codec::entities::{Arc, Line, LwPolyline, LwVertex};
    use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;
    use std::f64::consts::{FRAC_PI_2, PI};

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

    /// "Main": east along drawing y = 0 from x = 0 to x = 100, one line.
    fn main_alignment(p: &Project) {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
    }

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn a_picked_line_is_added_at_the_end_and_the_save_restores() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-line");
        main_alignment(&p);
        let before = p.alignment("Main").unwrap();
        // A PI table of the old geometry: up to date with it, so the add
        // removes it (it can't hold the drawn line as an element).
        let old = Alignment::new(&before).unwrap();
        pitable::write(&p.pi_table_path("Main"), &build::to_pi_table_with_stations(&old).unwrap()).unwrap();
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap();

        let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        assert_eq!(a.elements.len(), 2, "appended, not replaced");
        assert!((a.sta_end() - 200.0).abs() < 1e-9, "{}", a.sta_end());
        assert!(host.output.iter().any(|m| m.contains("added a line (100.000 m) to the end of 'Main'")), "{:?}", host.output);
        assert!(!host.tagged(&Tag::alignment("Main")).is_empty(), "the alignment was redrawn");
        assert!(!p.pi_table_path("Main").exists(), "the old table would undo the add on the next Redraw");

        // The save is a version-history entry; Restore puts the file back.
        let saves = history::saves(&p.core());
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].label, "Add line to alignment");
        history::restore(&p.core(), &saves[0].id).unwrap();
        assert_eq!(p.alignment("Main").unwrap(), before);
    }

    #[test]
    fn an_arc_is_added_and_a_polyline_is_refused() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-arc");
        main_alignment(&p);
        let mut host = TestHost::new();
        // A quarter arc from (100, 0) to (200, 100), centre (100, 100),
        // tangent to the alignment's end.
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) = (Vector3::new(100.0, 100.0, 0.0), 100.0, 3.0 * FRAC_PI_2, 0.0);
        let h = host.add_entity(EntityType::Arc(arc));
        run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap();
        let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        let Element::Curve(c) = &a.elements[1] else { panic!("not a curve: {:?}", a.elements[1]) };
        assert!((c.radius - 100.0).abs() < 1e-9);
        assert_eq!(history::saves(&p.core())[0].label, "Add arc to alignment");

        // A polyline is refused with its kind, and nothing changes.
        let before = p.alignment("Main").unwrap();
        let mut pl = LwPolyline::new();
        pl.add_vertex(LwVertex::with_bulge(Vector2::new(100.0, 0.0), 0.0));
        pl.add_vertex(LwVertex::with_bulge(Vector2::new(180.0, 0.0), 0.0));
        let h = host.add_entity(EntityType::LwPolyline(pl));
        let e = run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("polyline") && e.contains("LINE or ARC"), "{e}");
        assert_eq!(p.alignment("Main").unwrap(), before);
    }

    #[test]
    fn a_named_alignment_gets_the_line_at_its_start() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-start");
        main_alignment(&p);
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(-50.0, 0.0, 0.0, 0.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();
        let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        assert_eq!(a.elements.len(), 2);
        assert!(a.elements[0].start().distance(Point::new(0.0, -50.0)) < 1e-9, "prepended");
        assert!((a.sta_end() - 150.0).abs() < 1e-9);
    }

    #[test]
    fn a_gap_is_refused_with_its_size_and_nothing_saved() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-gap");
        main_alignment(&p);
        let before = p.alignment("Main").unwrap();
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.01, 0.0, 0.0, 200.0, 0.0, 0.0)));
        let hex = format!("{:X}", u64::from(h));
        let e = run_align_add(&mut host, &p, "Main", &hex).unwrap_err();
        assert!(e.contains("Can't add to 'Main'") && e.contains("0.0100") && e.contains("end") && e.contains("1 mm"), "{e}");
        // Named nothing: no alignment is touched, and the nearest gap is given.
        let e = run_align_add(&mut host, &p, "", &hex).unwrap_err();
        assert!(e.contains("doesn't touch any alignment") && e.contains("0.0100") && e.contains("'Main'"), "{e}");
        assert_eq!(p.alignment("Main").unwrap(), before);
        assert!(history::saves(&p.core()).is_empty(), "a refusal records no save");
    }

    #[test]
    fn a_kink_is_reported_and_the_line_still_added() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-kink");
        main_alignment(&p);
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 100.0, 100.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();
        assert!(host.output.iter().any(|m| m.contains("not tangent at 0+100.00") && m.contains("90.000")), "{:?}", host.output);
        let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        assert_eq!(a.elements.len(), 2);
        assert!(a.elements[1].end().distance(Point::new(100.0, 100.0)) < 1e-9);
    }

    #[test]
    fn automatic_refuses_two_alignments_and_a_name_chooses() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-two");
        main_alignment(&p);
        // "Other" starts where Main ends, running north.
        let pis = [Pi::new(Point::new(0.0, 100.0), None), Pi::new(Point::new(100.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Other".into()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        let hex = format!("{:X}", u64::from(h));
        let e = run_align_add(&mut host, &p, "", &hex).unwrap_err();
        assert!(e.contains("'Main'") && e.contains("'Other'") && e.contains("name the alignment"), "{e}");
        run_align_add(&mut host, &p, "Main", &hex).unwrap();
        assert_eq!(Alignment::new(&p.alignment("Main").unwrap()).unwrap().elements.len(), 2);
        assert_eq!(Alignment::new(&p.alignment("Other").unwrap()).unwrap().elements.len(), 1, "the other one is untouched");
    }

    #[test]
    fn station_equations_refuse_a_named_alignment() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-eq");
        main_alignment(&p);
        let mut d = p.alignment("Main").unwrap();
        d.sta_equations.push(StaEquationData { sta_back: 50.0, sta_ahead: 60.0, sta_internal: None, desc: None });
        p.save_alignment(&d).unwrap();
        let e = validate_target(&p, "Main").unwrap_err();
        assert!(e.contains("station equation") && e.contains("RD_ALIGNSTATION"), "{e}");
    }

    #[test]
    fn a_pi_table_is_removed_so_a_redraw_cannot_undo_the_add() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-table");
        main_alignment(&p);
        let old = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        pitable::write(&p.pi_table_path("Main"), &build::to_pi_table_with_stations(&old).unwrap()).unwrap();
        let mut host = TestHost::new();
        // A 90° arc leaving the alignment 90° off its direction: a kink the
        // PI table would smooth into a tangent curve on the next Redraw.
        let mut arc = Arc::new();
        (arc.center, arc.radius, arc.start_angle, arc.end_angle) = (Vector3::new(150.0, 0.0, 0.0), 50.0, PI, 3.0 * FRAC_PI_2);
        let h = host.add_entity(EntityType::Arc(arc));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();
        assert!(!p.pi_table_path("Main").exists(), "the table goes with the add");
        assert!(host.output.iter().any(|m| m.contains("PI table was removed")), "{:?}", host.output);
        // The drawn arc is kept as it is, not fitted as a tangent.
        let a = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        let Element::Curve(c) = &a.elements[1] else { panic!("not a curve: {:?}", a.elements[1]) };
        assert!(c.center.distance(Point::new(0.0, 150.0)) < 1e-9);
        assert!((c.radius - 50.0).abs() < 1e-9);
    }

    /// A PI table with PIs of other geometry: changes not yet applied.
    fn pending_table(p: &Project, name: &str) {
        let old = Alignment::new(&p.alignment(name).unwrap()).unwrap();
        let mut table = build::to_pi_table_with_stations(&old).unwrap();
        table[0].0.point = Point::new(5.0, 0.0);
        pitable::write(&p.pi_table_path(name), &table).unwrap();
    }

    #[test]
    fn automatic_refuses_a_pi_table_with_pending_changes() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-auto-table");
        main_alignment(&p);
        pending_table(&p, "Main");
        let before = p.alignment("Main").unwrap();
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        let e = run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("changes not applied") && e.contains("RD_ALIGNREDRAW Main"), "{e}");
        assert_eq!(p.alignment("Main").unwrap(), before, "nothing was added");
        assert!(p.pi_table_path("Main").exists(), "a refusal keeps the pending table");
        assert!(history::saves(&p.core()).is_empty(), "a refusal records no save");
    }

    #[test]
    fn the_dialog_checks_a_named_alignment_like_the_typed_form() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-dialog-table");
        main_alignment(&p);
        pending_table(&p, "Main");
        let mut d = AddDialog::from_project(&p);
        let v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: 1, text: "Main".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        let error = d.error.as_deref().expect("the dialog reopens with the reason");
        assert!(error.contains("changes not applied"), "{error}");
        assert!(d.modal_dialog().is_some(), "the form comes back");
        assert!(p.pi_table_path("Main").exists(), "nothing was deleted");
    }

    #[test]
    fn a_pi_table_that_will_not_read_refuses() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-table-garbage");
        main_alignment(&p);
        std::fs::write(p.pi_table_path("Main"), "not a PI table").unwrap();
        let e = validate_target(&p, "Main").unwrap_err();
        assert!(e.contains("can't be read") && e.contains("RD_ALIGNREDRAW Main"), "{e}");
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        let e = run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("can't be read"), "{e}");
        assert!(p.pi_table_path("Main").exists(), "the table is not deleted");
    }

    #[test]
    fn a_pi_table_that_cannot_be_checked_refuses() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-table-unchecked");
        main_alignment(&p);
        // "Loop" is one 200° arc: it has no single PI, so no PI table can be
        // compared with it (`unchanged` says nothing rather than true/false).
        let (start, radius) = (Point::new(0.0, 100.0), 100.0);
        let turn = 200.0_f64.to_radians();
        let center = start.polar(FRAC_PI_2, radius);
        let (s, c) = turn.sin_cos();
        let v = Point::new(start.n - center.n, start.e - center.e);
        let end = Point::new(center.n + v.n * c - v.e * s, center.e + v.n * s + v.e * c);
        let curve = ElementData::Curve(CurveData {
            name: None,
            desc: None,
            sta_start: None,
            rot: Rotation::Cw,
            start,
            center,
            end,
            pi: None,
            crv_type: None,
            length: None,
            delta: None,
            dir_start: None,
            dir_end: None,
            chord: None,
            tangent: None,
            mid_ord: None,
            external: None,
        });
        p.save_alignment(&AlignmentData { name: Some("Loop".into()), coord_geom: vec![curve], ..Default::default() }).unwrap();
        let old = Alignment::new(&p.alignment("Main").unwrap()).unwrap();
        pitable::write(&p.pi_table_path("Loop"), &build::to_pi_table_with_stations(&old).unwrap()).unwrap();
        let e = validate_target(&p, "Loop").unwrap_err();
        assert!(e.contains("can't be checked") && e.contains("RD_ALIGNREDRAW Loop"), "{e}");
        assert!(p.pi_table_path("Loop").exists());
    }

    #[test]
    fn a_pick_carrying_a_civil_tag_is_refused() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-tagged");
        main_alignment(&p);
        let mut host = TestHost::new();
        // The alignment's own last line, retraced: a LINE that carries the
        // alignment's CIVIL tag.
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        assert!(host.write_record(h, Tag::alignment("Main").record()));
        let e = run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("Civil-OCS") && e.contains("ALIGN") && e.contains("'Main'"), "{e}");
        assert!(history::saves(&p.core()).is_empty(), "nothing was saved");
    }

    #[test]
    fn a_line_touching_both_ends_says_why_in_automatic() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-both-ends");
        main_alignment(&p);
        let mut host = TestHost::new();
        // Drawn along the alignment: it touches Main's start and its end.
        let h = host.add_entity(EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 100.0, 0.0, 0.0)));
        let e = run_align_add(&mut host, &p, "", &format!("{:X}", u64::from(h))).unwrap_err();
        assert!(e.contains("touches both") && e.contains("'Main'"), "{e}");
        assert!(!e.contains("doesn't touch"), "{e}");
    }

    #[test]
    fn prepending_lists_what_the_station_shift_left_at_old_stations() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-prepend-deps");
        main_alignment(&p);
        p.save_profile(&ProfileData {
            name: "FG".into(),
            alignment: "Main".into(),
            source: Source::Layout,
            pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)],
            ..Default::default()
        })
        .unwrap();
        p.save_sample_group(&SampleLines::new("SL", "Main")).unwrap();
        p.save_corridor(&CorridorData {
            name: "C1".into(),
            alignment: "Main".into(),
            profile: "FG".into(),
            assembly: "Road".into(),
            surface: None,
            start: None,
            end: None,
            frequency: 10.0,
            targets: vec![],
            elevation_targets: vec![],
            regions: vec![],
            slots: Default::default(),
            curve_frequency: None,
        })
        .unwrap();
        p.save_super_file("Main", &SuperFile::default()).unwrap();

        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(-50.0, 0.0, 0.0, 0.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();
        let warning = host.output.iter().find(|m| m.contains("now off by")).unwrap_or_else(|| panic!("no warning: {:?}", host.output));
        assert!(warning.contains("50.000 m"), "{warning}");
        assert!(warning.contains("design profile 'FG' of 'Main'"), "{warning}");
        assert!(warning.contains("corridor 'C1'"), "{warning}");
        assert!(warning.contains("sample line group 'SL'"), "{warning}");
        assert!(warning.contains("superelevation"), "{warning}");

        // Appending moves no station, so it lists nothing.
        let p = temp_project("alignadd-append-deps");
        main_alignment(&p);
        p.save_profile(&ProfileData { name: "FG".into(), alignment: "Main".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 10.0), Pvi::new(100.0, 12.0)], ..Default::default() }).unwrap();
        let mut host = TestHost::new();
        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();
        assert!(!host.output.iter().any(|m| m.contains("now off by")), "{:?}", host.output);
    }

    #[test]
    fn the_dialog_takes_the_pick_itself() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-dialog");
        main_alignment(&p);
        let mut d = AddDialog::from_project(&p);
        assert!(d.modal_dialog().is_some());
        assert_eq!(d.prompt(), "RD_ALIGNADD  Add a line or arc:");
        // Automatic: the line carries no name.
        let v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: 0, text: "Automatic".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the pick comes next");
        assert!(d.needs_object_pick());
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x2A), [0.0, 0.0, 0.0])), "RD_ALIGNADD #2A");
        // A named alignment goes on the line, as the typed form reads it.
        let mut d = AddDialog::from_project(&p);
        let v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: 1, text: "Main".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        // Enter at the pick cancels it; after the dispatch it just ends.
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = AddDialog::from_project(&p);
        let v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: 1, text: "Main".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x2A), [0.0, 0.0, 0.0])), "RD_ALIGNADD Main #2A");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = AddDialog::from_project(&p);
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint), "Enter keeps the dialog open");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    #[test]
    fn the_dialog_carries_a_spaced_name_as_one_word() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-dialog-spaced");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main Street".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut d = AddDialog::from_project(&p);
        let v = HashMap::from([("alignment".to_string(), DialogValue::Choice { index: 1, text: "Main Street".into() })]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert!(d.error.is_none(), "{:?}", d.error);
        // The typed form reads `Main_Street` back as the spaced name.
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x2A), [0.0, 0.0, 0.0])), "RD_ALIGNADD Main_Street #2A");
        assert_eq!(find_named(&d.names, "Main_Street"), Some(0));
    }

    /// Draw the view `name` into the drawing, as RD_PROFILEVIEW does.
    fn draw_view(host: &mut TestHost, p: &Project, name: &str) {
        let v = p.profile_views().into_iter().find(|v| v.name == name).expect("view");
        crate::commands::profile::draw_profile_view(host, p, &v).unwrap();
    }

    /// The texts drawn as part of profile view `name`.
    fn view_texts(host: &TestHost, name: &str) -> Vec<String> {
        host.tagged(&Tag::profile_view(name))
            .into_iter()
            .filter_map(|h| match host.doc.get_entity(h) {
                Some(EntityType::Text(t)) => Some(t.value.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_drawn_view_redraws_to_the_new_length_in_the_commands_undo_group() {
        use crate::project::tests::temp_project;
        let p = temp_project("alignadd-view-redraw");
        main_alignment(&p);
        p.save_profile_views(&[crate::pview::ProfileView::new("V", "Main", [0.0, 0.0]), crate::pview::ProfileView::new("W", "Main", [0.0, 40.0])]).unwrap();
        let mut host = TestHost::new();
        draw_view(&mut host, &p, "V");
        assert!(view_texts(&host, "V").iter().any(|t| t == "0+100"), "{:?}", view_texts(&host, "V"));

        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();

        assert!(view_texts(&host, "V").iter().any(|t| t == "0+200"), "the drawn view shows the new end: {:?}", view_texts(&host, "V"));
        assert!(host.tagged(&Tag::profile_view("W")).is_empty(), "an undrawn view stays undrawn");
        assert_eq!(host.undos, ["Add Line / Arc"], "the view redraw is in the command's one undo group");
    }

    #[test]
    fn an_offsets_drawn_view_redraws_too() {
        use crate::project::tests::temp_project;
        use civil_engine::alignment::OffsetOf;
        let p = temp_project("alignadd-offset-view");
        main_alignment(&p);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        p.save_alignment(&AlignmentData {
            name: Some("Off".into()),
            offset_of: Some(OffsetOf { parent: "Main".into(), offset: 5.0, ..Default::default() }),
            coord_geom: from_pis(&pis).unwrap(),
            ..Default::default()
        })
        .unwrap();
        p.save_profile_views(std::slice::from_ref(&crate::pview::ProfileView::new("VOff", "Off", [0.0, 0.0]))).unwrap();
        let mut host = TestHost::new();
        draw_view(&mut host, &p, "VOff");
        assert!(view_texts(&host, "VOff").iter().any(|t| t == "0+100"), "{:?}", view_texts(&host, "VOff"));

        let h = host.add_entity(EntityType::Line(Line::from_coords(100.0, 0.0, 0.0, 200.0, 0.0, 0.0)));
        run_align_add(&mut host, &p, "Main", &format!("{:X}", u64::from(h))).unwrap();

        assert!(view_texts(&host, "VOff").iter().any(|t| t == "0+200"), "the offset's drawn view follows the rebuilt offset: {:?}", view_texts(&host, "VOff"));
        assert_eq!(host.undos, ["Add Line / Arc"]);
    }
}

