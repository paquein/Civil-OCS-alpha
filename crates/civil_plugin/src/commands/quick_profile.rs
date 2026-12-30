//! `RD_QUICKPROFILE`: a quick profile along a picked line or polyline
//! (Civil 3D's Quick Profile, WS13). Nothing is saved as a profile or an
//! alignment: the view is plain lines and text on `C-QUICKPROF`, tagged by
//! the path's handle so running it again for the same path replaces it.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_QUICKPROFILE`'s arguments as the typed form reads them.
#[derive(Debug, Default, PartialEq)]
struct QuickProfileArgs {
    /// `SURF=` as typed surface names; `None` takes every surface.
    surf: Option<Vec<String>>,
    /// The path's handle.
    hex: Option<String>,
}

/// `args` as `RD_QUICKPROFILE` reads them. Shared with
/// [`QuickProfileDialog`], so its line reads as the typed form does.
fn quick_profile_args(args: &str) -> Result<QuickProfileArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if !rest.is_empty() {
        return Err(format!("'{rest}': give the path as #<handle> and the surfaces as SURF=<names>"));
    }
    let mut out = QuickProfileArgs { surf: None, hex };
    for (k, v) in &opts {
        match k.as_str() {
            "SURF" => {
                let names: Vec<String> = v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
                if names.is_empty() {
                    return Err("SURF= names no surface".into());
                }
                out.surf = Some(names);
            }
            _ => return Err(format!("Unknown option '{k}' (SURF)")),
        }
    }
    Ok(out)
}

/// The surfaces `SURF=` names, in order and without repeats; when `None`,
/// every surface but the volume surfaces (their elevations are depths: a
/// profile through one would sit near elevation 0 under the ground lines,
/// hunt 3). A volume surface named in `SURF=` is drawn.
pub(super) fn chosen_surfaces(p: &Project, names: Option<&[String]>) -> Result<Vec<civil_engine::surface::SurfaceData>, String> {
    let all = p.surfaces();
    let Some(names) = names else {
        if all.is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        return Ok(all.into_iter().filter(|s| !s.definition.is_volume()).collect());
    };
    let available: Vec<String> = all.iter().map(|s| s.name.clone()).collect();
    let mut out: Vec<civil_engine::surface::SurfaceData> = Vec::new();
    for name in names {
        let i = find_named(&available, name)
            .ok_or_else(|| format!("No surface named '{name}' in project '{}' (surfaces: {}).", p.name, available.join(", ")))?;
        if !out.iter().any(|s| s.name.eq_ignore_ascii_case(&available[i])) {
            out.push(p.surface(&available[i])?);
        }
    }
    Ok(out)
}

/// `RD_QUICKPROFILE [#<handle>] [SURF=<name>[,<name>…]]`: samples the chosen
/// surfaces (every surface without SURF=) along a picked line, arc or
/// polyline and draws a quick profile view on `C-QUICKPROF`: a frame,
/// elevation grid lines, station and elevation labels, and one line per
/// surface, broken where the path is off it. Nothing is saved in the
/// project. Running it again for the same path replaces its view. Bare or
/// with no path, [`QuickProfileDialog`] asks for the surfaces and picks the
/// path inside the dialog (an OK never starts a pick of its own).
pub fn quick_profile(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let a = quick_profile_args(args)?;
        if p.surfaces().is_empty() {
            return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name));
        }
        if a.hex.is_none() {
            let surfaces = p.surfaces().into_iter().map(|s| s.name).collect();
            host.start_interactive(crate::commands::polished(Box::new(QuickProfileDialog::new(surfaces, a.surf.as_deref()))));
            return Ok(());
        }
        run_quick_profile(host, &p, a)
    });
}

/// [`quick_profile`]'s body with a path handle: sample, lay the view out
/// under the path, replace that path's earlier view and draw it.
fn run_quick_profile(host: &mut dyn HostApi, p: &Project, a: QuickProfileArgs) -> Result<(), String> {
    let hex = a.hex.ok_or("RD_QUICKPROFILE needs a path to profile")?;
    let handle = u64::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|_| format!("bad handle '{hex}'"))?;
    let entity = host
        .entities_batch(&[Handle::from(handle)])?
        .into_iter()
        .next()
        .flatten()
        .ok_or_else(|| format!("Object {hex} is not in the drawing."))?;
    let segs = draw::entity_segments(&entity)
        .ok_or_else(|| format!("Object {hex} is {}. Pick a line, arc or polyline.", draw::entity_kind(&entity)))?;
    let chords = civil_engine::surface::path_chords(&segs, 1.0).map_err(|e| e.to_string())?;
    let length = chords.last().map_or(0.0, |c| c.0);
    if length <= 0.0 {
        return Err(format!("Object {hex} has no length to profile."));
    }
    let surfaces = chosen_surfaces(p, a.surf.as_deref())?;
    let mut profiles = Vec::with_capacity(surfaces.len());
    for s in &surfaces {
        let runs = civil_engine::surface::sample_chords(&civil_engine::surface::TinIndex::new(&s.tin), &chords);
        profiles.push(crate::quickprof::SurfaceProfile { name: s.name.clone(), runs });
    }
    if profiles.iter().all(|s| s.runs.is_empty()) {
        return Err("The path is not on any of the chosen surfaces.".into());
    }
    let set = p.label_set();
    let h = set.text_height;
    // The view goes under the path, clear of it and of its title.
    let (mut min_n, mut min_e) = (f64::MAX, f64::MAX);
    for (_, q) in &chords {
        min_n = min_n.min(q.n);
        min_e = min_e.min(q.e);
    }
    let entities = crate::quickprof::view_entities(length, &profiles, [min_e, min_n - h * 5.0], h, set.station_format);
    let tag = Tag::quick_profile(&format!("{handle:X}"));
    host.push_undo(&undo_cmd("RD_QUICKPROFILE"));
    let n = draw_quick_profile(host, &tag, entities);
    host.bump_geometry();
    host.set_dirty();
    let runs: usize = profiles.iter().map(|s| s.runs.len()).sum();
    let names = surfaces.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ");
    host.push_info(&format!(
        "Civil-OCS: quick profile along {length:.2} m of object {hex}: {names} ({runs_run} on the surface), {n_entities} on {}. Run it again for this path to replace it.",
        crate::quickprof::LAYER_QUICK_PROFILE, runs_run = plural(runs, "run"), n_entities = plural(n, "entity")
    ));
    Ok(())
}

/// Erase the view drawn before for `tag` and draw `entities` in its place.
/// Call inside an undo group, then `bump_geometry` and `set_dirty`.
fn draw_quick_profile(host: &mut dyn HostApi, tag: &Tag, entities: Vec<EntityType>) -> usize {
    draw::ensure_layers(host);
    draw::erase_tagged(host, &[crate::quickprof::LAYER_QUICK_PROFILE], tag);
    draw::add_tagged(host, entities, tag)
}

/// Where [`QuickProfileDialog`] is: showing the dialog, picking the path
/// after an OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq)]
enum QuickProfileStage {
    Form,
    Pick,
    Done,
}

/// The bare (or pathless) `RD_QUICKPROFILE` dialog: the surfaces to sample
/// (blank: every surface). OK checks the names as the typed form would, then
/// takes the path pick here (a Dispatch may not lead into a pick) and
/// dispatches once with the handle. Enter at the path prompt cancels. A
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
/// The id prefix of the dialog's surface ticks (`surf0`, `surf1`, …).
const SURF_TICK: &str = "surf";

struct QuickProfileDialog {
    /// The project's surface names, to check SURF= and carry the stored
    /// spelling on the line.
    surfaces: Vec<String>,
    /// The SURF field's text: comma-separated names, blank for all.
    surf: String,
    error: Option<String>,
    stage: QuickProfileStage,
    /// The typed line after OK, for the path pick's dispatch.
    rest: String,
}

impl QuickProfileDialog {
    fn new(surfaces: Vec<String>, surf: Option<&[String]>) -> Self {
        Self {
            surfaces,
            surf: surf.map(|names| names.join(", ")).unwrap_or_default(),
            error: None,
            stage: QuickProfileStage::Form,
            rest: String::new(),
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Quick Profile").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Samples surfaces along a line, arc or polyline and draws a quick profile view on {}, \
                 replacing the one drawn before for that path. Nothing is saved in the project.",
                crate::quickprof::LAYER_QUICK_PROFILE
            ),
            align_h: None,
        })
        // Hunt (pattern 5): a tick per surface. The names were typed from
        // memory, comma-separated (the note recited the project's).
        .with_control(super::group_pick::ticks(SURF_TICK, "Surfaces (none ticked: all)", &self.surfaces, &self.surf))
        .submit_label("Draw")
    }

    /// The typed line for the surfaces as given, or why the typed form would
    /// refuse it. The path's handle is added after the pick.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // A dialog answered with typed names is still read.
        if let Some(DialogValue::Text(t)) = values.get("surf") {
            self.surf = t.trim().to_owned();
        }
        super::group_pick::ticks_read(SURF_TICK, &self.surfaces, values, &mut self.surf);
        let typed: Vec<String> = self.surf.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
        if typed.is_empty() && !self.surf.is_empty() {
            return Err("SURF= names no surface".into());
        }
        let mut line = "RD_QUICKPROFILE".to_string();
        if !typed.is_empty() {
            let mut tokens = Vec::with_capacity(typed.len());
            for name in &typed {
                let i = find_named(&self.surfaces, name)
                    .ok_or_else(|| format!("No surface named '{name}' (surfaces: {}).", self.surfaces.join(", ")))?;
                let stored = &self.surfaces[i];
                let token = carried_token(stored)
                    .ok_or_else(|| format!("'{stored}': the typed line can't carry this surface's name in SURF="))?;
                if find_named(&self.surfaces, &token) != Some(i) {
                    return Err(format!("'{stored}': the typed line would read another surface."));
                }
                tokens.push(token);
            }
            line += &format!(" SURF={}", tokens.join(","));
        }
        let read = quick_profile_args(line.strip_prefix("RD_QUICKPROFILE ").unwrap_or(""))?;
        let read_names = read.surf.unwrap_or_default();
        let same = read_names.len() == typed.len()
            && typed.iter().zip(&read_names).all(|(want, got)| {
                find_named(&self.surfaces, want).is_some() && find_named(&self.surfaces, want) == find_named(&self.surfaces, got)
            });
        if !same {
            return Err("The typed line would read other surfaces.".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for QuickProfileDialog {
    /// Tick All, Untick All and the filter of the surface list.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.stage != QuickProfileStage::Form {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        super::group_pick::ticks_action(SURF_TICK, &self.surfaces, &mut self.surf, &event).unwrap_or(ocs_plugin_api::dialog::DialogActionResponse::None)
    }
    fn prompt(&self) -> String {
        match self.stage {
            QuickProfileStage::Form => match &self.error {
                Some(e) => format!("RD_QUICKPROFILE  {e}. Fix the values:"),
                None => "RD_QUICKPROFILE  Quick profile:".into(),
            },
            QuickProfileStage::Pick => "RD_QUICKPROFILE  Select the line or polyline for the quick profile:".into(),
            QuickProfileStage::Done => String::new(),
        }
    }
    /// After OK, the path is picked here; before that, clicks do nothing.
    fn needs_object_pick(&self) -> bool {
        self.stage == QuickProfileStage::Pick
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.stage != QuickProfileStage::Pick {
            return CommandStep::NeedPoint;
        }
        self.stage = QuickProfileStage::Done;
        CommandStep::Dispatch(format!("{} #{:X}", self.rest, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open; at the path pick it cancels,
    /// as at any pick prompt; it just ends after a dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            QuickProfileStage::Form => CommandStep::NeedPoint,
            QuickProfileStage::Pick => CommandStep::Cancel,
            QuickProfileStage::Done => CommandStep::Done,
        }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == QuickProfileStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = QuickProfileStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.error = None;
                self.rest = line;
                self.stage = QuickProfileStage::Pick;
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
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord};

    fn dialog(surf: Option<&[String]>) -> QuickProfileDialog {
        QuickProfileDialog::new(vec!["Existing Ground".into(), "Rock".into()], surf)
    }

    fn submit(d: &mut QuickProfileDialog, surf: &str) -> CommandStep {
        let v = std::collections::HashMap::from([("surf".to_string(), DialogValue::Text(surf.into()))]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn the_dialog_picks_the_path_after_ok() {
        let mut d = dialog(None);
        let def = d.modal_dialog().expect("the dialog is offered");
        assert_eq!(def.title, "Quick Profile");
        assert!(!d.needs_object_pick(), "no pick before OK");
        // All surfaces: the line carries no SURF=.
        assert!(matches!(submit(&mut d, ""), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "the dialog is gone after OK");
        assert!(d.needs_object_pick());
        assert!(d.prompt().contains("Select the line or polyline"), "{}", d.prompt());
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0xA2u64), [0.0; 3])), "RD_QUICKPROFILE #A2");
        assert!(!d.needs_object_pick(), "one pick only");
    }

    #[test]
    fn the_dialog_carries_the_named_surfaces_on_the_line() {
        let mut d = dialog(None);
        assert!(matches!(submit(&mut d, "existing_ground, rock"), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x1Fu64), [0.0; 3])), "RD_QUICKPROFILE SURF=Existing_Ground,Rock #1F");
        // A surface typed with its stored spaced name rides as its stored
        // spelling, which the typed form reads back.
        let mut d = dialog(None);
        assert!(matches!(submit(&mut d, "Existing Ground"), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(d.on_object_pick(Handle::from(0x10u64), [0.0; 3])), "RD_QUICKPROFILE SURF=Existing_Ground #10");
    }

    #[test]
    fn a_bad_surface_reopens_the_dialog() {
        let mut d = dialog(None);
        assert!(matches!(submit(&mut d, "Lava"), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some(), "the dialog stays open");
        assert!(d.error.as_deref().unwrap().contains("No surface named 'Lava'"), "{:?}", d.error);
        assert!(!d.needs_object_pick());
        // Cancel and Enter at the pick end it.
        assert!(matches!(submit(&mut d, "Rock"), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        let mut d = dialog(None);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A host with a drawing, its `CIVIL` records, undo and the command
    /// line: enough for [`draw_quick_profile`].
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default() }
        }
        fn tagged(&self, tag: &Tag) -> Vec<Handle> {
            self.doc.entities().filter(|e| Tag::read(self, e.common().handle).is_some_and(|t| &t == tag)).map(|e| e.common().handle).collect()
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

    fn view_entities_for_test() -> Vec<EntityType> {
        let s = crate::quickprof::SurfaceProfile { name: "EG".into(), runs: vec![vec![(0.0, 10.0), (50.0, 12.0)]] };
        crate::quickprof::view_entities(50.0, &[s], [0.0, 0.0], 1.0, Default::default())
    }

    #[test]
    fn running_it_again_leaves_no_duplicates() {
        let mut host = TestHost::new();
        let tag = Tag::quick_profile("A2");
        let first = draw_quick_profile(&mut host, &tag, view_entities_for_test());
        assert!(first > 0);
        let first_handles = host.tagged(&tag);
        assert_eq!(first_handles.len(), first);
        let total = host.doc.entities().count();
        let second = draw_quick_profile(&mut host, &tag, view_entities_for_test());
        assert_eq!(second, first);
        let second_handles = host.tagged(&tag);
        assert_eq!(second_handles.len(), first, "the same view, not two");
        assert!(first_handles.iter().all(|h| !second_handles.contains(h)), "the old view was erased");
        assert_eq!(host.doc.entities().count(), total, "nothing piles up");
        // Another path's view is left alone.
        let other = Tag::quick_profile("B3");
        draw_quick_profile(&mut host, &other, view_entities_for_test());
        assert_eq!(host.tagged(&tag).len(), first);
        assert!(!host.tagged(&other).is_empty(), "the other path's view stays");
    }
}
