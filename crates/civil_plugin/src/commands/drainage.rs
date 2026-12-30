// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_DITCHMARKS`: ditch marks in plan where the corridor's sides are in
//! cut, ported from the VB6 superelevation app's drainage form (`DREN`,
//! `Command3` "dib cuneta planta", DREN:394-424). The VB wrote a
//! `cunetas.scr` script of stations and ±offsets and marked one chosen side
//! per run; the port draws an X at every cut side, both sides on their own,
//! and writes no file. Nothing is saved in the project.

use super::*;
use crate::draw::LAYER_DITCH;
use civil_engine::alignment::Side;
use civil_engine::drainage::{section_cuts, SectionCut};
use civil_engine::points::Marker;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The VB's `Text4` (DREN:533, `Form_Load`): how far from the centreline
/// the ditch lies, metres.
pub const DEFAULT_OFFSET: f64 = 4.828;

/// `RD_DITCHMARKS`'s arguments as the typed form reads them.
#[derive(Debug, Clone, PartialEq)]
struct DitchArgs {
    /// The corridor (empty: the only one).
    corridor: String,
    /// The distance from the centreline, metres (above 0).
    offset: f64,
}

/// `args` as `RD_DITCHMARKS` reads them.
fn ditch_args(args: &str) -> Result<DitchArgs, String> {
    let (opts, hex, rest) = split_args(args);
    if hex.is_some() {
        return Err("RD_DITCHMARKS takes a corridor's name; it does not pick objects".into());
    }
    let mut out = DitchArgs { corridor: rest, offset: DEFAULT_OFFSET };
    for (k, v) in &opts {
        match k.as_str() {
            "OFFSET" => {
                let bad = || format!("OFFSET={v}: give a distance in metres above 0");
                out.offset = v.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(bad)?;
            }
            _ => return Err(format!("Unknown option '{k}' (OFFSET)")),
        }
    }
    Ok(out)
}

/// The corridor `name` means: empty is the only corridor; a name is exact
/// first, then `_` read as a space. Missing ones are named with the choices.
fn ditch_corridor(p: &Project, name: &str) -> Result<civil_engine::corridor::CorridorData, String> {
    let all = p.corridors();
    if name.trim().is_empty() {
        return match all.len() {
            0 => Err(format!("Project '{}' has no corridors. Build one with RD_CORRIDOR.", p.name)),
            1 => Ok(all.into_iter().next().unwrap()),
            _ => Err(format!("Name the corridor: {}.", all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", "))),
        };
    }
    let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
    let damaged = || civil_engine::project::unreadable_note("corridor", &p.damaged_corridor_files());
    match find_named(&names, name) {
        Some(i) => Ok(all.into_iter().nth(i).unwrap()),
        None if all.is_empty() => Err(format!(
            "No corridor named '{}': the project has none. Build one with RD_CORRIDOR.{}",
            name.replace('_', " "),
            damaged()
        )),
        None => Err(format!("No corridor named '{}' (corridors: {}).{}", name.replace('_', " "), names.join(", "), damaged())),
    }
}

/// The marks [`ditch_marks`] draws: an X (`size` across) per cut side.
#[derive(Debug, Default, PartialEq)]
struct DitchMarks {
    entities: Vec<EntityType>,
    /// Marks per side, left then right.
    per_side: [usize; 2],
    /// Stations the alignment has no point at, each named once.
    skipped: Vec<String>,
}

/// An X at every station whose side is cut, `offset` m from the centreline
/// on that side, on [`LAYER_DITCH`]: nothing on a side in fill or with no
/// cut/fill state.
fn ditch_marks(a: &Alignment, sections: &[SectionCut], offset: f64, size: f64) -> DitchMarks {
    let mut out = DitchMarks::default();
    for s in sections {
        for (cut, side) in [(s.left, Side::Left), (s.right, Side::Right)] {
            if !cut {
                continue;
            }
            let Ok((p, normal)) = a.orthogonal_at_station(s.station, side) else {
                let at = format!("{} {}", crate::draw::format_station(s.station, 2), side_name(side));
                if !out.skipped.contains(&at) {
                    out.skipped.push(at);
                }
                continue;
            };
            // Drawing x is easting and y northing; the side's normal points
            // away from the centreline on that side.
            let at = (p.e + normal.e * offset, p.n + normal.n * offset);
            out.entities.extend(draw::point_marker(Marker::X, at, size, LAYER_DITCH));
            out.per_side[usize::from(side == Side::Right)] += 1;
        }
    }
    out
}

/// `Left` or `right`, for the output.
fn side_name(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
    }
}

/// Draw `marks` for corridor `name`, replacing what the last run for that
/// corridor drew, in one undo group. Returns (lines added, lines erased).
/// Nothing is drawn, erased or undone when there is nothing to draw and
/// nothing drawn before.
fn replace_marks(host: &mut dyn HostApi, name: &str, marks: &mut DitchMarks) -> (usize, usize) {
    let tag = Tag::ditch_marks(name);
    let empty = marks.entities.is_empty();
    if empty && draw::count_tagged(host, &[LAYER_DITCH], &tag) == 0 {
        return (0, 0);
    }
    host.push_undo(&undo_cmd("RD_DITCHMARKS"));
    if !empty {
        draw::ensure_layers(host);
    }
    let erased = draw::erase_tagged(host, &[LAYER_DITCH], &tag);
    let added = if empty { 0 } else { draw::add_tagged(host, std::mem::take(&mut marks.entities), &tag) };
    host.bump_geometry();
    host.set_dirty();
    (added, erased)
}

/// `RD_DITCHMARKS [corridor] [OFFSET=4.828]`: the ditch marks in plan. The
/// corridor is built from the project's files, and at every station whose
/// cross section is in cut on a side an X goes `OFFSET` m from the
/// centreline on that side, on `C-DRAIN-DITCH`, in one undo group. A side
/// in fill or with no cut/fill state gets no mark. Running it again for the
/// same corridor replaces what it drew; a run with no cut side erases it.
/// Nothing is saved. Bare, [`DitchDialog`] chooses the corridor and the
/// offset, and OK dispatches the typed form.
pub fn ditch_marks_command(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            if p.corridors().is_empty() {
                return Err(format!("Project '{}' has no corridors. Build one with RD_CORRIDOR.", p.name));
            }
            host.start_interactive(crate::commands::polished(Box::new(DitchDialog::from_project(&p, ""))));
            return Ok(());
        }
        let a = ditch_args(args)?;
        let c = ditch_corridor(&p, &a.corridor)?;
        let al = Alignment::new(&p.alignment_stored(&c.alignment)?).map_err(|e| e.to_string())?;
        let inputs = p.core().corridor_inputs(&c, &p.surfaces())?;
        let sections = inputs.build(&al, &c)?;
        let mut marks = ditch_marks(&al, &section_cuts(&sections), a.offset, p.label_set_unscaled().text_height);
        let (n, erased) = replace_marks(host, &c.name, &mut marks);
        if n == 0 {
            let before = if erased > 0 { format!(", the {} drawn before are erased", plural(erased, "line")) } else { String::new() };
            host.push_info(&format!(
                "Civil-OCS: ditch marks on corridor '{}': no station is in cut on either side; nothing drawn{before}.",
                c.name
            ));
        } else {
            let count = marks.per_side[0] + marks.per_side[1];
            let before = if erased > 0 { format!(", replacing the {} drawn before", plural(erased, "line")) } else { String::new() };
            host.push_info(&format!(
                "Civil-OCS: ditch marks on corridor '{}': {} at {} m from the centreline ({} left, {} right), {n} lines on {LAYER_DITCH}{before}.",
                c.name, plural(count, "mark"), a.offset, marks.per_side[0], marks.per_side[1]
            ));
        }
        if !marks.skipped.is_empty() {
            host.push_output(&format!("  Skipped (no point on '{}'): {}.", c.alignment, marks.skipped.join(", ")));
        }
        Ok(())
    });
}

/// The bare `RD_DITCHMARKS` dialog: the corridor and the offset. OK
/// dispatches the typed form; it takes the choice itself, never starting a
/// drawing pick.
struct DitchDialog {
    /// The project when the dialog opened: what OK checks against.
    core: civil_engine::project::Project,
    /// The project's corridors, in the project's order.
    corridors: Vec<String>,
    /// The chosen corridor, an index into `corridors`.
    corridor: usize,
    /// The offset as typed, kept on a refusal (`Text`: the host would clamp
    /// or replace a `Number`, losing what the user gave).
    offset: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl DitchDialog {
    /// The dialog for `p`, with `current` chosen when it names a corridor.
    fn from_project(p: &Project, current: &str) -> Self {
        let corridors = p.corridors();
        let names: Vec<&str> = corridors.iter().map(|c| c.name.as_str()).collect();
        Self {
            core: p.core(),
            corridor: find_named(&names, current).unwrap_or(0),
            corridors: corridors.into_iter().map(|c| c.name).collect(),
            offset: DEFAULT_OFFSET.to_string(),
            error: None,
            closed: false,
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Ditch Marks").width(470.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not drawn: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Draws an X at every corridor station in cut, on each cut side, this far from the centreline. \
                   Running it again for the same corridor replaces what it drew. Nothing is saved in the project."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice {
            id: "corridor".into(),
            label: "Corridor:".into(),
            options: self.corridors.clone(),
            default_index: self.corridor,
        })
        .with_control(DialogControl::Text {
            id: "offset".into(),
            label: "Offset (m):".into(),
            default: self.offset.clone(),
        })
        .submit_label("Draw")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                self.corridor = *index;
            }
        }
        match values.get("offset") {
            Some(DialogValue::Text(t)) => self.offset = t.trim().to_owned(),
            Some(DialogValue::Number(x)) => self.offset = x.to_string(),
            _ => {}
        }
        // The typed form's own check, on the value OK would dispatch: blank
        // is the default (as OFFSET= omitted), anything else above 0.
        let offset = if self.offset.is_empty() {
            DEFAULT_OFFSET
        } else {
            match self.offset.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0) {
                Some(x) => x,
                None => return Err(format!("OFFSET={}: give a distance in metres above 0", self.offset)),
            }
        };
        let name = self.corridors.get(self.corridor).ok_or("Pick a corridor.")?;
        // The typed form reads the name back as the same corridor: name
        // words single-spaced, and no `=` (an option) or `#` (a picked
        // entity).
        if name.split_whitespace().collect::<Vec<_>>().join(" ") != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this name"));
        }
        // The corridor must still be there.
        self.core.corridor_stored(name).map_err(|e| e.to_string())?;
        Ok(format!("RD_DITCHMARKS {name} OFFSET={offset}"))
    }
}

impl InteractiveCommand for DitchDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_DITCHMARKS  {e}. Fix the values:"),
            None => "RD_DITCHMARKS  Corridor:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed {
            CommandStep::Done
        } else {
            CommandStep::NeedPoint
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::alignment::AlignmentData;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};

    fn straight() -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(200.0, 0.0), None)];
        Alignment::new(&AlignmentData { name: Some("Main".into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    /// The centre of each drawn X.
    fn centres(marks: &DitchMarks) -> Vec<(f64, f64)> {
        let mut out = Vec::new();
        for e in &marks.entities {
            let EntityType::Line(l) = e else { panic!("a ditch mark is an X of lines: {e:?}") };
            assert_eq!((l.start.z, l.end.z), (0.0, 0.0), "plan marks sit at z 0");
            out.push(((l.start.x + l.end.x) / 2.0, (l.start.y + l.end.y) / 2.0));
        }
        out.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out
    }

    #[test]
    fn args_read_the_offset() {
        assert_eq!(ditch_args("Main").unwrap(), DitchArgs { corridor: "Main".into(), offset: 4.828 });
        assert_eq!(ditch_args("Main Road OFFSET=6").unwrap(), DitchArgs { corridor: "Main Road".into(), offset: 6.0 });
        for bad in ["Main OFFSET=0", "Main OFFSET=-1", "Main OFFSET=x", "Main OFFSET=inf"] {
            assert!(ditch_args(bad).is_err(), "{bad}");
        }
        assert!(ditch_args("Main FOO=1").is_err());
        assert!(ditch_args("Main #1a").is_err(), "no pick");
    }

    #[test]
    fn every_mark_sits_on_a_cut_side_at_the_offset() {
        let a = straight();
        let sections = [
            SectionCut { station: 20.0, left: true, right: false },
            SectionCut { station: 60.0, left: false, right: true },
            SectionCut { station: 100.0, left: false, right: false },
            SectionCut { station: 140.0, left: true, right: true },
        ];
        let marks = ditch_marks(&a, &sections, DEFAULT_OFFSET, 2.0);
        assert!(marks.skipped.is_empty());
        assert_eq!(marks.per_side, [2, 2]);
        assert_eq!(marks.entities.len(), 8, "an X is two lines");
        // The alignment runs north on e = 0, so the drawing y is the station
        // and the drawing x is the offset (left negative, right positive).
        // Each X's two strokes share its centre, so every centre appears
        // twice; the expected ones are the cut sides of the four sections.
        let got = centres(&marks);
        let mut want = vec![(-4.828, 20.0), (4.828, 60.0), (-4.828, 140.0), (4.828, 140.0)];
        want.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut want = want.into_iter().flat_map(|c| [c, c]).collect::<Vec<_>>();
        want.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert!((g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9, "{g:?} vs {w:?}");
        }
        // And each centre really is a cut side of its station.
        for (x, y) in got {
            let s = sections.iter().find(|s| (s.station - y).abs() < 1e-9).expect("a section at the mark's station");
            assert!(if x < 0.0 { s.left } else { s.right }, "mark at ({x}, {y}) is not on a cut side");
        }
    }

    #[test]
    fn the_offset_is_a_setting_and_nothing_is_drawn_on_fill() {
        let a = straight();
        let marks = ditch_marks(&a, &[SectionCut { station: 50.0, left: false, right: true }], 6.0, 2.0);
        assert_eq!(marks.per_side, [0, 1]);
        assert_eq!(centres(&marks), vec![(6.0, 50.0), (6.0, 50.0)]);
        // No cut side at all: nothing to draw.
        let marks = ditch_marks(&a, &[SectionCut { station: 50.0, left: false, right: false }], DEFAULT_OFFSET, 2.0);
        assert!(marks.entities.is_empty());
    }

    /// `n` X marks in a row, as [`ditch_marks`] draws them (two lines each).
    fn marks_of(n: usize) -> DitchMarks {
        let mut entities = Vec::new();
        for i in 0..n {
            entities.extend(draw::point_marker(Marker::X, (i as f64, 0.0), 2.0, LAYER_DITCH));
        }
        DitchMarks { entities, per_side: [n, 0], skipped: Vec::new() }
    }

    /// A host with a drawing and `CIVIL` records: enough for [`replace_marks`].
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
    fn a_rerun_replaces_the_marks_and_an_empty_run_erases_them() {
        let mut host = TestHost::new();
        assert_eq!(replace_marks(&mut host, "Corr", &mut marks_of(3)), (6, 0), "the first run draws");
        assert_eq!(host.doc.entities().count(), 6);
        assert_eq!(host.undo, ["Ditch Marks"], "one undo group");
        assert!(host.layers.iter().any(|l| l == LAYER_DITCH), "the layer is made: {:?}", host.layers);
        assert!(
            host.records.values().all(|r| Tag::from_record(r).is_some_and(|t| t.same_as(&Tag::ditch_marks("Corr")))),
            "every line is tagged for its corridor"
        );
        // A rerun replaces its corridor's marks: still six lines, not twelve.
        let old: Vec<Handle> = host.doc.entities().map(|e| e.common().handle).collect();
        assert_eq!(replace_marks(&mut host, "Corr", &mut marks_of(2)), (4, 6));
        assert_eq!(host.doc.entities().count(), 4);
        assert!(old.iter().all(|h| host.doc.get_entity(*h).is_none()), "the marks drawn before are gone");
        // Another corridor's marks stay when one corridor is redrawn or
        // erased.
        assert_eq!(replace_marks(&mut host, "Other", &mut marks_of(1)), (2, 0));
        assert_eq!(replace_marks(&mut host, "Corr", &mut DitchMarks::default()), (0, 4), "no cut side erases");
        assert_eq!(host.doc.entities().count(), 2, "only the other corridor's marks are left");
        assert_eq!(host.undo, ["Ditch Marks"; 4]);
        // An empty run with nothing drawn before does nothing at all.
        let mut host = TestHost::new();
        assert_eq!(replace_marks(&mut host, "Corr", &mut DitchMarks::default()), (0, 0));
        assert!(host.undo.is_empty());
        assert!(host.doc.entities().next().is_none());
    }

    fn corridor_in(p: &Project, name: &str) {
        p.save_corridor(&civil_engine::corridor::CorridorData {
            name: name.into(),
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
    }

    fn submit(d: &mut DitchDialog, choice: Option<usize>, offset: Option<&str>) -> CommandStep {
        let mut values = std::collections::HashMap::new();
        if let Some(index) = choice {
            values.insert("corridor".to_string(), DialogValue::Choice { index, text: String::new() });
        }
        if let Some(x) = offset {
            values.insert("offset".to_string(), DialogValue::Text(x.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    #[test]
    fn the_dialog_takes_the_corridor_and_offset_and_dispatches() {
        let p = crate::project::tests::temp_project("ditchmarks-dialog");
        corridor_in(&p, "Main Road");
        corridor_in(&p, "Ramp");
        let mut d = DitchDialog::from_project(&p, "");
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Ditch Marks", "Draw"));
        let control = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| match c {
            DialogControl::Choice { id: i, .. } | DialogControl::Text { id: i, .. } => i == id,
            _ => false,
        });
        assert_eq!(
            match control("corridor") {
                Some(DialogControl::Choice { options, .. }) => Some(options.clone()),
                _ => None,
            },
            Some(vec!["Main Road".to_string(), "Ramp".into()])
        );
        assert_eq!(
            match control("offset") {
                Some(DialogControl::Text { default, .. }) => Some(default.as_str()),
                _ => None,
            },
            Some(DEFAULT_OFFSET.to_string().as_str())
        );

        // OK dispatches the typed form, naming the corridor itself.
        match submit(&mut d, Some(1), Some("6")) {
            CommandStep::Dispatch(l) => assert_eq!(l, "RD_DITCHMARKS Ramp OFFSET=6"),
            other => panic!("{other:?}"),
        }
        assert!(d.modal_dialog().is_none(), "the host asks again after a dispatch; the dialog stays closed");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // A bad offset keeps the dialog open with the reason and the value
        // as typed (a `Number` control would lose it: the host clamps).
        for bad in ["0", "-5", "abc"] {
            let mut d = DitchDialog::from_project(&p, "");
            assert!(matches!(submit(&mut d, Some(0), Some(bad)), CommandStep::NeedPoint), "{bad}");
            let def = d.modal_dialog().expect("reopened");
            assert!(def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.contains("above 0"))), "{:?}", d.error);
            assert!(
                def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Text { id, default, .. } if id == "offset" && default == bad)),
                "the offset '{bad}' is not kept"
            );
        }

        // A blank offset is the typed default (OFFSET omitted).
        let mut d = DitchDialog::from_project(&p, "");
        match submit(&mut d, Some(0), Some("")) {
            CommandStep::Dispatch(l) => assert_eq!(l, format!("RD_DITCHMARKS Main Road OFFSET={DEFAULT_OFFSET}")),
            other => panic!("{other:?}"),
        }

        // A corridor deleted while the dialog was open is refused.
        let mut d = DitchDialog::from_project(&p, "");
        std::fs::remove_file(p.core().corridor_path("Ramp")).unwrap();
        assert!(matches!(submit(&mut d, Some(1), None), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("No corridor"), "{:?}", d.error);

        // Cancel just ends.
        let mut d = DitchDialog::from_project(&p, "");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
