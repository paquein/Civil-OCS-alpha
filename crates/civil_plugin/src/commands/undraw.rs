// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_ALIGNUNDRAW`, `RD_SURFUNDRAW`, `RD_CORRUNDRAW`: take one object's
//! entities out of this drawing and leave the project as it is (the panel's
//! **Remove from drawing**). The draw commands put it back. The watchers
//! redraw only what is drawn, so they leave it out afterwards.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The kinds of object that can be taken out of the drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Undraw {
    Alignment,
    Surface,
    Corridor,
}

impl Undraw {
    fn command(self) -> &'static str {
        match self {
            Undraw::Alignment => "RD_ALIGNUNDRAW",
            Undraw::Surface => "RD_SURFUNDRAW",
            Undraw::Corridor => "RD_CORRUNDRAW",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Undraw::Alignment => "alignment",
            Undraw::Surface => "surface",
            Undraw::Corridor => "corridor",
        }
    }

    /// The command that draws it again.
    fn draw_command(self) -> &'static str {
        match self {
            Undraw::Alignment => "RD_ALIGNDRAW",
            Undraw::Surface => "RD_SURFDRAW",
            Undraw::Corridor => "RD_CORRIDOR",
        }
    }

    /// The layers and tag kind its drawing is found by.
    /// A corridor's include each own layer the project's corridor styles
    /// give (or ever gave) a code.
    fn layers(self, host: &dyn HostApi) -> Vec<String> {
        let fixed = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect();
        match self {
            Undraw::Alignment => fixed(&draw::ALIGN_LAYERS),
            Undraw::Surface => fixed(&draw::SURFACE_LAYERS),
            Undraw::Corridor => match project::current(host) {
                Ok(p) => crate::corrstyle::project_layers(&p),
                Err(_) => fixed(&crate::sview::CORRIDOR_LAYERS),
            },
        }
    }

    fn tag(self, name: &str) -> Tag {
        match self {
            Undraw::Alignment => Tag::alignment(name),
            Undraw::Surface => Tag::surface(name),
            Undraw::Corridor => Tag::corridor(name),
        }
    }

    /// What it leaves in the drawing, for the dialog.
    fn keeps(self) -> &'static str {
        match self {
            Undraw::Alignment => "Its profile views, section views and superelevation view stay.",
            Undraw::Surface => "Profiles and views built from it stay.",
            Undraw::Corridor => "Its corridor surfaces and ditch marks stay.",
        }
    }

    /// The names drawn in this drawing.
    fn drawn(self, host: &mut dyn HostApi) -> Vec<String> {
        let kind = match self {
            Undraw::Alignment => "ALIGN",
            Undraw::Surface => "SURF",
            Undraw::Corridor => "CORR",
        };
        let layers = self.layers(host);
        let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
        draw::drawn_names(host, &layers, kind)
    }

    /// Erase `name`'s entities. Returns how many went.
    fn erase(self, host: &mut dyn HostApi, name: &str) -> usize {
        let layers = self.layers(host);
        let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
        let n = draw::erase_tagged(host, &layers, &self.tag(name));
        if self != Undraw::Alignment {
            // F2.3: its OUT OF DATE cue goes with its drawing (not counted).
            draw::erase_tagged(host, &[crate::stale_cue::LAYER_STALE], &self.tag(name));
        }
        if self == Undraw::Alignment {
            // Its geometry tables go with its plan labels and ticks, as
            // RD_ALIGNDELETE erases them.
            super::alignment_edit::erase_alignment(host, name);
        }
        n
    }
}

/// The bare dialog: the object to take out, from the ones drawn here. OK
/// dispatches the typed form with its name (no pick follows); Cancel
/// changes nothing.
struct UndrawDialog {
    kind: Undraw,
    names: Vec<String>,
    choice: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `AlignDeleteDialog`).
    closed: bool,
}

impl UndrawDialog {
    fn new(kind: Undraw, names: Vec<String>) -> Self {
        Self { kind, names, choice: 0, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let noun = self.kind.noun();
        let mut d = DialogDef::new(format!("Remove {noun} from drawing")).width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: format!(
                "Erases the {noun}'s entities from this drawing only. The project keeps it; {} draws it again. {}",
                self.kind.draw_command(),
                self.kind.keeps()
            ),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: noun.into(), label: format!("{}:", capitalised(noun)), options: self.names.clone(), default_index: self.choice })
        .submit_label("Remove")
    }

    /// Keep the submitted choice, then the line to dispatch for it.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get(self.kind.noun()) {
            if *index < self.names.len() {
                self.choice = *index;
            }
        }
        let n = self.names[self.choice].as_str();
        // The typed line trims the name's ends.
        if n.trim() != n || n.is_empty() {
            return Err(format!("'{n}': the typed line can't carry this {}'s name (it has spaces at its ends)", self.kind.noun()));
        }
        Ok(format!("{} {n}", self.kind.command()))
    }
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

impl InteractiveCommand for UndrawDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("{}  {e}. Fix the values:", self.kind.command()),
            None => format!("{}  Remove {} from drawing:", self.kind.command(), self.kind.noun()),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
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

/// The shared body: bare opens the dialog of what is drawn here; a name
/// erases that object's entities in one undo step. Refused when nothing (or
/// not that one) is drawn in this drawing.
fn undraw(host: &mut dyn HostApi, kind: Undraw, args: &str) {
    report(host, |host| {
        let args = args.trim();
        let drawn = kind.drawn(host);
        let noun = kind.noun();
        if args.is_empty() {
            if drawn.is_empty() {
                return Err(format!("No {noun} is drawn in this drawing."));
            }
            if kind == Undraw::Alignment {
                host.start_interactive(crate::commands::polished(Box::new(super::align_ticks::AlignTicksDialog::new(super::align_ticks::TickMode::Undraw, drawn))));
            } else {
                host.start_interactive(crate::commands::polished(Box::new(UndrawDialog::new(kind, drawn))));
            }
            return Ok(());
        }
        if kind == Undraw::Alignment {
            let p = project::current(host)?;
            if let Some(names) = super::alignment_edit::batch_args(&p, args).map_err(|e| e.replace("nothing was deleted", "nothing was removed"))? {
                return undraw_alignments(host, &drawn, &names);
            }
        }
        let wanted = match kind {
            Undraw::Alignment => alignment_arg(host, args)?,
            _ => args.to_owned(),
        };
        // Ends trimmed on both sides: the typed line loses a stored name's
        // trailing space ("L6000 - South ").
        // Then as every command reads a typed name: spaces may be typed `_`
        // (hunt 2: `RD_ALIGNUNDRAW Hunt_Blvd`, just drawn by `RD_ALIGNDRAW
        // Hunt_Blvd`, was "not drawn in this drawing").
        let Some(name) = drawn
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&wanted))
            .or_else(|| drawn.iter().find(|n| n.trim().eq_ignore_ascii_case(wanted.trim())))
            .or_else(|| civil_engine::names::find_named(&drawn, wanted.trim()).map(|i| &drawn[i]))
            .cloned()
        else {
            return Err(format!("{} '{wanted}' is not drawn in this drawing.", capitalised(noun)));
        };
        host.push_undo(&undo_cmd(kind.command()));
        let n = kind.erase(host, &name);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: removed {noun} '{name}' from the drawing ({n_entities}). The project keeps it; {} {name} draws it again.",
            kind.draw_command(), n_entities = plural(n, "entity")
        ));
        Ok(())
    });
}

/// `RD_ALIGNUNDRAW NAMES=a,b` (or `MATCH=`): several alignments out of the
/// drawing in one undo step; those not drawn here are named and skipped,
/// and if none is drawn nothing happens.
fn undraw_alignments(host: &mut dyn HostApi, drawn: &[String], names: &[String]) -> Result<(), String> {
    let kind = Undraw::Alignment;
    let (here, absent): (Vec<&String>, Vec<&String>) = names.iter().partition(|n| drawn.iter().any(|d| d.eq_ignore_ascii_case(n)));
    if here.is_empty() {
        return Err(format!("None of {} is drawn in this drawing; nothing was removed.", names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", ")));
    }
    host.push_undo(&undo_cmd(kind.command()));
    let mut n = 0;
    for name in &here {
        n += kind.erase(host, name);
    }
    host.bump_geometry();
    host.set_dirty();
    let skipped = if absent.is_empty() { String::new() } else { format!(" Not drawn here, skipped: {}.", absent.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ")) };
    host.push_info(&say_the_buttons(&format!(
        "Civil-OCS: removed {} from the drawing ({n_entities}). The project keeps {}; RD_ALIGNDRAW draws {} again.{skipped}",
        plural(here.len(), "alignment"),
        one_or(here.len(), "it", "them"),
        one_or(here.len(), "it", "them"), n_entities = plural(n, "entity")
    )));
    Ok(())
}

/// `RD_ALIGNUNDRAW [name]`, `RD_ALIGNUNDRAW NAMES=<a,b,…>`: erase an alignment's plan drawing (linework,
/// labels, station ticks, PI marks, check markers) and its geometry tables
/// from this drawing. The project and its profile views are untouched.
pub fn align_undraw(host: &mut dyn HostApi, args: &str) {
    undraw(host, Undraw::Alignment, args);
}

/// `RD_SURFUNDRAW [name]`: erase a surface's drawing (contours, triangles,
/// labels, legend…) from this drawing; the project keeps the surface.
pub fn surf_undraw(host: &mut dyn HostApi, args: &str) {
    undraw(host, Undraw::Surface, args);
}

/// `RD_CORRUNDRAW [name]`: erase a corridor's feature lines and sections
/// from this drawing; the project keeps the corridor.
pub fn corr_undraw(host: &mut dyn HostApi, args: &str) {
    undraw(host, Undraw::Corridor, args);
}

#[cfg(test)]
mod tests {
    use super::super::profiles_hunt::{flat_surface, hunt_project, with_config, TestHost};
    use super::*;

    fn tagged_count(host: &TestHost, layers: &[&str], tag: &Tag) -> usize {
        host.doc
            .entities()
            .filter(|e| layers.iter().any(|l| l.eq_ignore_ascii_case(&e.common().layer)))
            .filter(|e| host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record).is_some_and(|t| t.same_as(tag)))
            .count()
    }

    fn submit(d: &mut UndrawDialog, choice: usize) -> CommandStep {
        let v = [(d.kind.noun().to_string(), DialogValue::Choice { index: choice, text: String::new() })];
        d.on_dialog_response(DialogResponse::Submitted(v.into_iter().collect()))
    }

    /// The dropdown lists what is drawn; OK dispatches the typed form (no
    /// pick follows); Cancel just ends; a name the line can't carry stays.
    #[test]
    fn undraw_dialog_dispatches_the_chosen_name() {
        let mut d = UndrawDialog::new(Undraw::Alignment, vec!["Main St".into(), "Ramp_2".into()]);
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Remove alignment from drawing", "Remove"));
        match submit(&mut d, 1) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_ALIGNUNDRAW Ramp_2"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let mut d = UndrawDialog::new(Undraw::Surface, vec!["EG".into()]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        let mut d = UndrawDialog::new(Undraw::Corridor, vec![" Pad".into()]);
        assert!(matches!(submit(&mut d, 0), CommandStep::NeedPoint));
        assert!(d.error.is_some() && d.modal_dialog().is_some());
        let mut d = UndrawDialog::new(Undraw::Corridor, vec!["Road".into()]);
        assert_eq!(dispatched(submit(&mut d, 0)), "RD_CORRUNDRAW Road");
    }

    fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(s) => s,
            other => panic!("expected a Dispatch, got {other:?}"),
        }
    }

    /// Nothing drawn: bare and named both refuse, with no dialog, no undo
    /// step and no crash.
    #[test]
    fn undraw_refuses_what_is_not_drawn() {
        let p = hunt_project("undraw-refuse", 300.0, false, 10.0);
        let mut host = TestHost::new();
        with_config(&p, || {
            align_undraw(&mut host, "");
            surf_undraw(&mut host, "");
            corr_undraw(&mut host, "");
            align_undraw(&mut host, "Main Road");
            surf_undraw(&mut host, "EG");
            corr_undraw(&mut host, "Nope");
        });
        assert_eq!(host.errors.len(), 6, "{:?}", host.errors);
        assert!(host.errors[0].contains("No alignment is drawn in this drawing"), "{:?}", host.errors);
        assert!(host.errors[3].contains("Alignment 'Main Road' is not drawn in this drawing"), "{:?}", host.errors);
        assert!(host.errors[4].contains("Surface 'EG' is not drawn"), "{:?}", host.errors);
        assert_eq!(host.interactive, 0);
        assert!(host.undo.is_empty());
    }

    /// Draw two alignments with labels, ticks and a geometry table, and a
    /// profile view; remove one: its plan drawing and table go in one undo
    /// step, the other alignment and the profile view stay, and the project
    /// still has it. Bare, the dialog offers only what is drawn. RD_ALIGNDRAW
    /// puts it back.
    #[test]
    fn align_undraw_erases_only_its_plan_drawing() {
        let p = hunt_project("undraw-align", 300.0, false, 10.0);
        let pis = [civil_engine::alignment::build::Pi::new(civil_engine::Point::new(0.0, 100.0), None), civil_engine::alignment::build::Pi::new(civil_engine::Point::new(300.0, 100.0), None)];
        let side = civil_engine::alignment::data::AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: civil_engine::alignment::build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&side).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || {
            align_draw(&mut host, "*");
            align_table(&mut host, "Main Road TYPE=LINE AT=0,-50");
            profile_view(&mut host, "AT=0:-300 NAME=V1 Main Road");
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let main = Tag::alignment("Main Road");
        assert!(tagged_count(&host, &[draw::LAYER_ALIGN], &main) > 0);
        assert!(tagged_count(&host, &[draw::LAYER_ALIGN_LBL], &main) > 0, "labels and ticks drawn");
        assert!(host_table_count(&host) > 0, "the geometry table is drawn");
        let side_before = tagged_count(&host, &draw::ALIGN_LAYERS, &Tag::alignment("Side"));
        let view_before = tagged_count(&host, &crate::pview::PROFILE_LAYERS, &Tag::profile_view("V1"));
        assert!(side_before > 0 && view_before > 0);

        // Bare: the dialog lists the drawn ones.
        with_config(&p, || align_undraw(&mut host, ""));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let d = host.started.pop().expect("a dialog");
        let def = d.modal_dialog().expect("open");
        let ticks: Vec<String> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .flat_map(|c| match c {
                DialogControl::Row { controls, .. } => controls.clone(),
                c => vec![c.clone()],
            })
            .filter_map(|c| match c {
                DialogControl::Checkbox { id, label, .. } if id.starts_with('N') => Some(label),
                _ => None,
            })
            .collect();
        assert_eq!(ticks, ["Main Road", "Side"]);

        let undo_before = host.undo.len();
        with_config(&p, || align_undraw(&mut host, "main road"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo.len(), undo_before + 1, "one undo step");
        assert_eq!(host.undo.last().unwrap(), "Remove from Drawing");
        assert_eq!(tagged_count(&host, &draw::ALIGN_LAYERS, &main), 0, "plan drawing gone");
        assert_eq!(host_table_count(&host), 0, "its geometry table is gone");
        assert_eq!(tagged_count(&host, &draw::ALIGN_LAYERS, &Tag::alignment("Side")), side_before, "the other alignment stays");
        assert_eq!(tagged_count(&host, &crate::pview::PROFILE_LAYERS, &Tag::profile_view("V1")), view_before, "its profile view stays");
        assert_eq!(draw::drawn_alignments(&host), ["Side"]);
        // The project is untouched.
        assert!(p.alignment("Main Road").is_ok());
        assert_eq!(p.profile_views().len(), 1);
        // A second remove is refused cleanly.
        with_config(&p, || align_undraw(&mut host, "Main Road"));
        assert!(host.errors.last().unwrap().contains("not drawn"), "{:?}", host.errors);
        host.errors.clear();
        // RD_ALIGNDRAW puts it back.
        with_config(&p, || align_draw(&mut host, "Main Road"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(tagged_count(&host, &[draw::LAYER_ALIGN], &main) > 0);
        // The batch form: both out in one undo step, then both back.
        let undo_before = host.undo.len();
        with_config(&p, || align_undraw(&mut host, "NAMES=Main_Road,Side"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo.len(), undo_before + 1, "one undo step");
        assert!(draw::drawn_alignments(&host).is_empty());
        with_config(&p, || align_undraw(&mut host, "NAMES=Main_Road"));
        assert!(host.errors.last().unwrap().contains("nothing was removed"), "{:?}", host.errors);
        host.errors.clear();
        with_config(&p, || align_draw(&mut host, "NAMES=Main_Road,Side"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(draw::drawn_alignments(&host), ["Main Road", "Side"]);
        with_config(&p, || align_draw(&mut host, "NAMES=Nope"));
        assert!(host.errors.last().unwrap().contains("nothing was drawn"), "{:?}", host.errors);
    }

    /// A sender over what a [`TestHost`] drew: queries answer from its
    /// entities (with their `CIVIL` records on them, as the host keeps
    /// them), adds hand out handles, and every request is logged.
    struct DrawingSender {
        entities: std::collections::HashMap<String, Vec<EntityType>>,
        log: std::sync::Mutex<Vec<ocs_plugin_api::ipc::protocol::PluginRequest>>,
        next: std::sync::atomic::AtomicU64,
    }

    impl DrawingSender {
        fn of(host: &TestHost) -> Self {
            let mut entities: std::collections::HashMap<String, Vec<EntityType>> = Default::default();
            for e in host.doc.entities() {
                let mut e = e.clone();
                if let Some(r) = host.records.get(&u64::from(e.common().handle)) {
                    e.common_mut().extended_data.upsert_record(r.clone());
                }
                entities.entry(e.common().layer.clone()).or_default().push(e);
            }
            Self { entities, log: Default::default(), next: std::sync::atomic::AtomicU64::new(1 << 40) }
        }

        /// The tags (kind, name) on everything the redraw added.
        fn added(&self) -> Vec<(String, String)> {
            use ocs_plugin_api::ipc::protocol::PluginRequest;
            self.log
                .lock()
                .unwrap()
                .iter()
                .filter_map(|r| match r {
                    PluginRequest::AddEntities(es) => Some(es.clone()),
                    _ => None,
                })
                .flatten()
                .filter_map(|e| e.common().extended_data.get_record(draw::XDATA_APP).and_then(Tag::from_record))
                .map(|t| (t.kind, t.name))
                .collect()
        }
    }

    impl ocs_plugin_api::host::PluginRequestSender for DrawingSender {
        fn request(
            &self,
            req: ocs_plugin_api::ipc::protocol::PluginRequest,
        ) -> Result<ocs_plugin_api::ipc::protocol::PluginResponse, ocs_plugin_api::host::PluginRequestError> {
            use ocs_plugin_api::ipc::protocol::{PluginRequest, PluginResponse};
            let response = match &req {
                PluginRequest::QueryEntities { query } => {
                    let query: serde_json::Value = serde_json::from_str(query).unwrap();
                    let layer = query["layer"].as_str().unwrap_or_default();
                    let entities = self.entities.get(layer).cloned().unwrap_or_default();
                    PluginResponse::EntityPage(Ok(ocs_plugin_api::host::EntityPage { count: entities.len() as u64, entities, next_offset: None }))
                }
                PluginRequest::AddEntities(entities) => PluginResponse::Handles(
                    (0..entities.len()).map(|_| Handle::new(self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))).collect(),
                ),
                PluginRequest::WriteRecord { .. } | PluginRequest::RemoveEntity { .. } => PluginResponse::Bool(true),
                PluginRequest::AddLayer(_) => PluginResponse::OptHandle(None),
                PluginRequest::GetEntitiesBatch { handles } => PluginResponse::GetEntitiesBatchResult(Ok(handles.iter().map(|_| None).collect())),
                _ => PluginResponse::Ok,
            };
            self.log.lock().unwrap().push(req);
            Ok(response)
        }
    }

    /// After RD_ALIGNUNDRAW, the version-history redraw of a save that
    /// touched both alignments (the editor's Save, or one outside OCS)
    /// redraws the one still drawn and leaves the removed one out: no
    /// linework, labels or table come back for it.
    #[test]
    fn a_later_history_redraw_leaves_the_removed_alignment_out() {
        let p = hunt_project("undraw-watch", 300.0, false, 10.0);
        let pis = [civil_engine::alignment::build::Pi::new(civil_engine::Point::new(0.0, 100.0), None), civil_engine::alignment::build::Pi::new(civil_engine::Point::new(300.0, 100.0), None)];
        let side = civil_engine::alignment::data::AlignmentData { name: Some("Side".into()), sta_start: Some(0.0), coord_geom: civil_engine::alignment::build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&side).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || {
            align_draw(&mut host, "*");
            align_table(&mut host, "Main Road TYPE=LINE AT=0,-50");
            align_undraw(&mut host, "Main Road");
        });
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let sender = std::sync::Arc::new(DrawingSender::of(&host));
        let dyn_sender: std::sync::Arc<dyn ocs_plugin_api::host::PluginRequestSender> = sender.clone();
        let what = crate::history_watch::Redraw {
            alignments: vec!["Main Road".into(), "Side".into()],
            profiles: vec![],
            deleted: vec![],
            renamed: vec![],
            surfaces: vec![],
            corridors: vec![],
            networks: vec![],
            label: "Editor save".into(),
        };
        assert_eq!(crate::history_watch::redraw(&dyn_sender, &p, &what).unwrap(), 1, "only Side is redrawn");
        let added = sender.added();
        assert!(added.iter().any(|(k, n)| k == "ALIGN" && n == "Side"), "{added:?}");
        assert!(!added.iter().any(|(_, n)| n.starts_with("Main Road")), "the removed alignment stays out: {added:?}");
    }

    fn host_table_count(host: &TestHost) -> usize {
        tagged_count(host, &[crate::sview::LAYER_TABLE], &Tag::bare("ATABLE", "Main Road/Line"))
    }

    /// A surface drawn, then removed: its entities go in one undo step and
    /// the project keeps it; RD_SURFDRAW draws it again.
    #[test]
    fn surf_undraw_erases_its_drawing_only() {
        let p = hunt_project("undraw-surf", 300.0, false, 10.0);
        p.save_surface(&flat_surface("FG", 12.0)).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || surf_draw(&mut host, "*"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let eg = Tag::surface("EG");
        let fg_before = tagged_count(&host, &draw::SURFACE_LAYERS, &Tag::surface("FG"));
        assert!(tagged_count(&host, &draw::SURFACE_LAYERS, &eg) > 0 && fg_before > 0);
        with_config(&p, || surf_undraw(&mut host, "eg"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo.last().unwrap(), "Remove from Drawing");
        assert_eq!(tagged_count(&host, &draw::SURFACE_LAYERS, &eg), 0);
        assert_eq!(tagged_count(&host, &draw::SURFACE_LAYERS, &Tag::surface("FG")), fg_before);
        assert!(p.surface("EG").is_ok());
        with_config(&p, || surf_draw(&mut host, "EG"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(tagged_count(&host, &draw::SURFACE_LAYERS, &eg) > 0);
    }

    /// A corridor's drawing (here hand-tagged lines) goes; a corridor
    /// surface drawn beside it stays.
    #[test]
    fn corr_undraw_erases_its_drawing_only() {
        use ocs_plugin_api::host::codec::entities::Line;
        use ocs_plugin_api::host::codec::types::Vector3;
        let p = hunt_project("undraw-corr", 300.0, false, 10.0);
        let mut host = TestHost::new();
        let add = |host: &mut TestHost, layer: &str, tag: Tag| {
            let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
            line.common.layer = layer.into();
            let h = host.add_entity(EntityType::Line(line));
            assert!(host.write_record(h, tag.record()));
        };
        add(&mut host, crate::sview::LAYER_CORR_FEAT, Tag::corridor("Road"));
        add(&mut host, crate::sview::LAYER_CORR_SECT, Tag::corridor("Road"));
        add(&mut host, crate::sview::LAYER_CORR_FEAT, Tag::corridor("Other"));
        add(&mut host, draw::LAYER_TOPO_TIN, Tag::surface("Road Top"));
        with_config(&p, || corr_undraw(&mut host, "Road"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Remove from Drawing"]);
        assert_eq!(tagged_count(&host, &crate::sview::CORRIDOR_LAYERS, &Tag::corridor("Road")), 0);
        assert_eq!(tagged_count(&host, &crate::sview::CORRIDOR_LAYERS, &Tag::corridor("Other")), 1);
        assert_eq!(tagged_count(&host, &draw::SURFACE_LAYERS, &Tag::surface("Road Top")), 1, "the corridor surface stays");
    }
}
