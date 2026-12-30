// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_PROFLAYOUT`: a new profile from typed layout pieces (WP3): fixed
//! tangents, free curves and floating curves, resolved once to PVIs.

use super::*;
use civil_engine::profile::{ProfileData, Source};
use civil_engine::profile_layout::{self as layout, CurveBy, Entity, FloatBy};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// One typed piece, before the alignment reads its stations.
#[derive(Debug, Clone, PartialEq)]
enum PieceArg {
    /// `TAN=<sta>:<z>;<sta>:<z>`: the two points as typed.
    Tangent { p1: String, p2: String },
    /// `FREE=...` between the tangents either side.
    Free(FreeArg),
    /// `FLOAT=<sta>:<z>,L...|K...`, ending at the point.
    Float { through: String, by: FloatArg },
}

/// How a typed free curve gets its length.
#[derive(Debug, Clone, PartialEq)]
enum FreeArg {
    Length(f64),
    K(f64),
    /// The passing point as typed.
    Through(String),
}

/// How a typed floating curve gets its length.
#[derive(Debug, Clone, Copy, PartialEq)]
enum FloatArg {
    Length(f64),
    K(f64),
}

/// `RD_PROFLAYOUT`'s arguments as the command reads them.
#[derive(Debug, Clone, PartialEq)]
struct LayoutArgs {
    /// The positional alignment name, as typed.
    align: String,
    /// The new profile's name, spaces read from `_`.
    name: String,
    /// The pieces, in travel order.
    pieces: Vec<PieceArg>,
}

fn positive(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(|| format!("{what}: needs a number above 0"))
}

/// `v` without `prefix` (any case), else `None`.
fn after_prefix<'a>(v: &'a str, prefix: &str) -> Option<&'a str> {
    v.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| &v[prefix.len()..])
}

fn read_tan(v: &str) -> Result<(String, String), String> {
    let parts: Vec<&str> = v.split(';').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty()) {
        return Err(format!("TAN={v}: write TAN=<station>:<elevation>;<station>:<elevation>"));
    }
    Ok((parts[0].to_owned(), parts[1].to_owned()))
}

fn read_free(v: &str) -> Result<FreeArg, String> {
    if let Some(pt) = after_prefix(v, "THRU=") {
        if pt.is_empty() {
            return Err(format!("FREE={v}: give THRU=<station>:<elevation>"));
        }
        return Ok(FreeArg::Through(pt.to_owned()));
    }
    if let Some(rest) = after_prefix(v, "L") {
        return positive(rest.trim_start_matches('='), &format!("FREE={v}")).map(FreeArg::Length);
    }
    if let Some(rest) = after_prefix(v, "K") {
        return positive(rest.trim_start_matches('='), &format!("FREE={v}")).map(FreeArg::K);
    }
    Err(format!("FREE={v}: write FREE=L40, FREE=K10 or FREE=THRU=<station>:<elevation>"))
}

fn read_float(v: &str) -> Result<(String, FloatArg), String> {
    let (pt, by) = v.split_once(',').ok_or_else(|| format!("FLOAT={v}: write FLOAT=<station>:<elevation>,L40 or ,K10"))?;
    if pt.is_empty() {
        return Err(format!("FLOAT={v}: give <station>:<elevation> before the comma"));
    }
    let by = if let Some(rest) = after_prefix(by, "L") {
        FloatArg::Length(positive(rest.trim_start_matches('='), &format!("FLOAT={v}"))?)
    } else if let Some(rest) = after_prefix(by, "K") {
        FloatArg::K(positive(rest.trim_start_matches('='), &format!("FLOAT={v}"))?)
    } else {
        return Err(format!("FLOAT={v}: the part after the comma is L40 or K10"));
    };
    Ok((pt.to_owned(), by))
}

/// `args` as `RD_PROFLAYOUT` reads them.
fn profile_layout_args(args: &str) -> Result<LayoutArgs, String> {
    let (opts, hex, align) = split_args(args);
    if hex.is_some() {
        return Err("RD_PROFLAYOUT takes names, not a pick: RD_PROFLAYOUT <alignment> NAME=<new> TAN=...".into());
    }
    if align.is_empty() {
        return Err(
            "Name the alignment: RD_PROFLAYOUT <alignment> NAME=<new> TAN=<sta>:<z>;<sta>:<z> [FREE=L40|K10|THRU=<sta>:<z>] [FLOAT=<sta>:<z>,L40|K10] ...".into(),
        );
    }
    let mut name: Option<String> = None;
    let mut pieces = Vec::new();
    for (k, v) in &opts {
        match k.as_str() {
            "TAN" => {
                let (p1, p2) = read_tan(v)?;
                pieces.push(PieceArg::Tangent { p1, p2 });
            }
            "FREE" => pieces.push(PieceArg::Free(read_free(v)?)),
            "FLOAT" => {
                let (through, by) = read_float(v)?;
                pieces.push(PieceArg::Float { through, by });
            }
            "NAME" => {
                if name.is_some() {
                    return Err("Give NAME= once".into());
                }
                name = Some(v.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" "));
            }
            other => return Err(format!("Unknown option '{other}' (TAN, FREE, FLOAT, NAME)")),
        }
    }
    let name = name.ok_or("Give the new profile's name: NAME=<new> (spaces as _)")?;
    if name.is_empty() {
        return Err("NAME= needs the new profile's name".into());
    }
    if pieces.is_empty() {
        return Err("Give the pieces in travel order: TAN=..., FREE=..., FLOAT=...".into());
    }
    Ok(LayoutArgs { align, name, pieces })
}

/// `<displayed station>:<elevation>` → (internal station, elevation).
/// A station in a station equation's gap is refused: it would silently land
/// on a station the user did not type.
fn sta_z(a: &Alignment, text: &str, what: &str) -> Result<(f64, f64), String> {
    let (s, z) = text.split_once(':').ok_or_else(|| format!("{what}: '{text}': write <station>:<elevation>"))?;
    let z = z.parse::<f64>().ok().filter(|z| z.is_finite()).ok_or_else(|| format!("{what}: '{z}' is not an elevation"))?;
    let sta = parse_station(s).map_err(|e| format!("{what}: {e}"))?;
    if let Some(e) = a.equation_gap(sta) {
        return Err(format!(
            "{what}: '{text}': station {} is in the gap of a station equation ({} to {}); change it or the equation (RD_ALIGNSTATION)",
            draw::format_station(sta, 2),
            draw::format_station(e.sta_back, 2),
            draw::format_station(e.sta_ahead, 2)
        ));
    }
    Ok((a.station_to_internal(sta), z))
}

/// The pieces as engine entities, in travel order. Each refusal names the
/// piece it came from.
fn read_pieces(a: &Alignment, args: &[PieceArg]) -> Result<Vec<Entity>, String> {
    let mut out: Vec<Entity> = Vec::new();
    for (i, piece) in args.iter().enumerate() {
        let n = i + 1;
        match piece {
            PieceArg::Tangent { p1, p2 } => {
                let what = format!("piece {n} (tangent)");
                let p1 = sta_z(a, p1, &what)?;
                let p2 = sta_z(a, p2, &what)?;
                let t = layout::fixed_tangent(p1, p2).map_err(|e| format!("{what}: {}", e.0))?;
                out.push(t.into());
            }
            PieceArg::Free(by) => {
                let what = format!("piece {n} (free curve)");
                let Some(Entity::Tangent(prev)) = out.last() else {
                    return Err(format!("{what}: a free curve must follow a tangent (TAN=)"));
                };
                let Some(PieceArg::Tangent { p1, p2 }) = args.get(i + 1) else {
                    return Err(format!("{what}: a free curve must be followed by a tangent (TAN=)"));
                };
                let next_what = format!("piece {} (tangent)", i + 2);
                let t1 = sta_z(a, p1, &next_what)?;
                let t2 = sta_z(a, p2, &next_what)?;
                let next = layout::fixed_tangent(t1, t2).map_err(|e| format!("{next_what}: {}", e.0))?;
                let by = match by {
                    FreeArg::Length(l) => CurveBy::Length(*l),
                    FreeArg::K(k) => CurveBy::K(*k),
                    FreeArg::Through(pt) => CurveBy::Through(sta_z(a, pt, &format!("{what} through point"))?),
                };
                let c = layout::free_curve(prev, &next, by).map_err(|e| format!("{what}: {}", e.0))?;
                out.push(c.into());
            }
            PieceArg::Float { through, by } => {
                let what = format!("piece {n} (floating curve)");
                let through = sta_z(a, through, &what)?;
                let by = match by {
                    FloatArg::Length(l) => FloatBy::Length(*l),
                    FloatArg::K(k) => FloatBy::K(*k),
                };
                let Some(prev) = out.last() else {
                    return Err(format!("{what}: a floating curve must follow a tangent or curve"));
                };
                let c = layout::floating_curve(prev, through, by).map_err(|e| format!("{what}: {}", e.0))?;
                out.push(c.into());
            }
        }
    }
    Ok(out)
}

/// What the command will save, worked out before anything is written.
#[derive(Debug)]
struct PlannedLayout {
    align_name: String,
    pieces: Vec<Entity>,
    profile: ProfileData,
}

/// Resolve the alignment, read the pieces and build the profile. Nothing is
/// saved; every refusal comes from here.
fn plan_layout(p: &Project, a: &LayoutArgs) -> Result<PlannedLayout, String> {
    let data = p.alignment(&a.align)?;
    let align_name = data.name.clone().unwrap_or_else(|| a.align.clone());
    if p.profiles(&align_name).iter().any(|q| q.name.eq_ignore_ascii_case(&a.name)) {
        return Err(format!("'{align_name}' already has a profile named '{}': give another NAME=.", a.name));
    }
    let alignment = Alignment::new(&data).map_err(|e| e.to_string())?;
    let pieces = read_pieces(&alignment, &a.pieces)?;
    let pvis = layout::pvis_from_chain(&pieces).map_err(|e| format!("Can't build '{}': {}.", a.name, e.0))?;
    let profile = ProfileData {
        name: a.name.clone(),
        alignment: align_name.clone(),
        desc: Some(format!("Layout of {}", plural(a.pieces.len(), "piece"))),
        source: Source::Layout,
        pvis,
        gaps: Vec::new(),
        offset_of: None,
        superimposed_of: None,
    };
    Ok(PlannedLayout { align_name, pieces, profile })
}

/// One output line for piece `i` and the entity it made.
fn piece_report(a: &Alignment, i: usize, arg: &PieceArg, e: &Entity) -> String {
    let sta = |s: f64| draw::format_station(a.internal_to_station(s), 2);
    match (arg, e) {
        (PieceArg::Tangent { .. }, Entity::Tangent(t)) => format!(
            "  piece {i}: tangent, grade {:+.2} %, from {} at {:.3} to {} at {:.3}.",
            t.grade() * 100.0,
            sta(t.p1.0),
            t.p1.1,
            sta(t.p2.0),
            t.p2.1
        ),
        (PieceArg::Free(_), Entity::Curve(c)) => format!(
            "  piece {i}: free curve, length {:.3} m, PVI {} at {:.3}, grades {:+.2} % to {:+.2} %.",
            c.length,
            sta(c.pvi.0),
            c.pvi.1,
            c.g1 * 100.0,
            c.g2 * 100.0
        ),
        (PieceArg::Float { .. }, Entity::Curve(c)) => format!(
            "  piece {i}: floating curve, length {:.3} m, PVI {} at {:.3}, ends {} at {:.3}.",
            c.length,
            sta(c.pvi.0),
            c.pvi.1,
            sta(c.evc.0),
            c.evc.1
        ),
        _ => unreachable!("each piece is built into its own kind"),
    }
}

/// `RD_PROFLAYOUT <alignment> NAME=<new>` then the pieces in travel order:
/// `TAN=<sta>:<z>;<sta>:<z>` (a fixed tangent through two points),
/// `FREE=L40|K10|THRU=<sta>:<z>` (a free curve between the tangents either
/// side) and `FLOAT=<sta>:<z>,L40|K10` (a floating curve tangent to the
/// entity before it and ending at the point). Stations are displayed
/// stations; a station in a station equation's gap is refused.
///
/// The pieces are resolved once to PVIs (see
/// [`civil_engine::profile_layout::pvis_from_chain`]) and saved as a new
/// design profile, in one undo group. A name already used on the alignment,
/// an unknown alignment and any piece the engine refuses change nothing and
/// name the piece. Bare, it opens [`ProfileLayoutDialog`].
pub fn profile_layout(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let d = ProfileLayoutDialog::from_project(project::current(host)?)?;
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let a = profile_layout_args(args)?;
        let p = project::current(host)?;
        let plan = plan_layout(&p, &a)?;
        let alignment = load(host, &plan.align_name)?;
        save_profile_and_refresh(host, &p, &alignment, &plan.profile, "RD_PROFLAYOUT")?;
        for (i, (arg, e)) in a.pieces.iter().zip(&plan.pieces).enumerate() {
            host.push_output(&piece_report(&alignment, i + 1, arg, e));
        }
        let pvis = &plan.profile.pvis;
        let curves = pvis.iter().filter(|q| q.curve.is_some()).count();
        host.push_info(&format!(
            "Civil-OCS: layout profile '{}' on '{}': {}, {}{} from {} to {}.",
            plan.profile.name,
            plan.align_name,
            plural(plan.pieces.len(), "piece"),
            plural(pvis.len(), "PVI"),
            if curves > 0 { format!(" and {curves_curve}", curves_curve = plural(curves, "curve")) } else { String::new() },
            draw::format_station(alignment.internal_to_station(pvis[0].station), 2),
            draw::format_station(alignment.internal_to_station(pvis[pvis.len() - 1].station), 2)
        ));
        Ok(())
    });
}

/// `<align> - FG 1`, `- FG 2`, …: the first design profile name not used
/// on `align` ([`civil_engine::names::default_name`]).
fn next_name(p: &Project, align: &str) -> String {
    let used: Vec<String> = p.profiles(align).into_iter().map(|f| f.name).collect();
    civil_engine::names::default_name(align, civil_engine::names::DESIGN_PROFILE, &used)
}

/// The bare `RD_PROFLAYOUT` dialog: the alignment, the new name and the
/// pieces in travel order, one table row each (kind and value). OK
/// dispatches the typed line, checked with [`plan_layout`] so a refusal
/// reopens it with the values kept; Cancel changes nothing.
struct ProfileLayoutDialog {
    project: Project,
    /// The alignment names to choose from.
    alignments: Vec<String>,
    pick: usize,
    name: String,
    /// The NAME last suggested: a NAME left at it follows a change of
    /// alignment, an edited one stays.
    suggested: String,
    /// The pieces, in travel order: each row is [kind, value].
    rows: Vec<Vec<String>>,
    error: Option<String>,
    /// OK or Cancel was given (see `BestFitProfileDialog::closed`).
    closed: bool,
}

impl ProfileLayoutDialog {
    fn from_project(project: Project) -> Result<Self, String> {
        let alignments: Vec<String> = project.alignments().into_iter().filter_map(|a| a.name).collect();
        let Some(first) = alignments.first() else {
            return Err("The project has no alignments to lay out a profile on (make one with RD_ALIGNLAYOUT).".into());
        };
        let name = next_name(&project, first);
        Ok(Self {
            project,
            alignments,
            pick: 0,
            name: name.clone(),
            suggested: name,
            rows: vec![vec!["TAN".into(), String::new()]],
            error: None,
            closed: false,
        })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Design Profile from Typed Tangents").width(560.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Lays out a new design profile from pieces in travel order. Each row is a kind and its value: \
                   TAN 0+000:100;0+100:100 (a fixed tangent through two points), FREE L40, K10 or \
                   THRU=1+100:101.25 (a free curve between the tangents either side), FLOAT 1+150:102,L30 or \
                   1+150:102,K30 (a floating curve ending at the point). Stations are displayed stations."
                .into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "align".into(), label: "Alignment:".into(), options: self.alignments.clone(), default_index: self.pick })
        .with_control(DialogControl::Text { id: "name".into(), label: "New profile name:".into(), default: self.name.clone() })
        .with_control(DialogControl::Table {
            id: "pieces".into(),
            label: Some("Pieces, in travel order:".into()),
            headers: vec!["Kind".into(), "Value".into()],
            rows: self.rows.clone(),
            allow_add: true,
            allow_delete: true,
        })
        .submit_label("Create")
    }

    /// Keep the submitted values, then the typed line for them, checked as
    /// the command will check it.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("align") {
            if *index < self.alignments.len() {
                self.pick = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        if let Some(DialogValue::Table(rows)) = values.get("pieces") {
            self.rows = rows.clone();
        }
        let align = self.alignments[self.pick].clone();
        // A NAME left at the suggestion made for another alignment follows
        // the change: refill it and let the user check it.
        let fresh = next_name(&self.project, &align);
        if self.name == self.suggested && fresh != self.suggested {
            self.name = fresh.clone();
            self.suggested = fresh;
            return Err(format!("The name now suggests '{}' for '{align}'; check it", self.name));
        }
        if self.name.is_empty() {
            return Err("give the new profile a name".into());
        }
        let name_token = carried_token(&self.name).filter(|t| t.replace('_', " ") == self.name).ok_or_else(|| {
            format!("'{}': the typed line can't carry this name (single spaces between words; no =, # or _)", self.name)
        })?;
        // A stored `_` rides as typed: the typed form reads the exact name
        // first, and `plan.align_name` below catches a misread.
        let align_token = carried_token(&align).ok_or_else(|| {
            format!("the typed line can't carry '{align}' (single spaces between words; no = or #); rename it first")
        })?;
        if self.rows.is_empty() {
            return Err("add at least one piece (kind TAN, FREE or FLOAT)".into());
        }
        let mut words = vec!["RD_PROFLAYOUT".to_owned(), align_token, format!("NAME={name_token}")];
        for (i, row) in self.rows.iter().enumerate() {
            let n = i + 1;
            let kind = row.first().map(|s| s.trim().to_ascii_uppercase()).unwrap_or_default();
            let value = row.get(1).map(|s| s.trim().to_owned()).unwrap_or_default();
            if value.is_empty() {
                return Err(format!("piece {n}: give its value"));
            }
            if value.split_whitespace().count() != 1 {
                return Err(format!("piece {n}: '{value}' has spaces; write it as one word"));
            }
            match kind.as_str() {
                "TAN" => words.push(format!("TAN={value}")),
                "FREE" => words.push(format!("FREE={value}")),
                "FLOAT" => words.push(format!("FLOAT={value}")),
                "" => return Err(format!("piece {n}: give its kind (TAN, FREE or FLOAT)")),
                other => return Err(format!("piece {n}: '{other}' is not a kind (TAN, FREE or FLOAT)")),
            }
        }
        let line = words.join(" ");
        let read = profile_layout_args(words.get(1..).unwrap_or_default().join(" ").as_str())?;
        if read.name != self.name {
            return Err("The typed line would read the values differently.".into());
        }
        // The alignment and the name must come back as chosen, and the line
        // must pass every check the command makes.
        let plan = plan_layout(&self.project, &read)?;
        if plan.align_name != align {
            return Err(format!("the line would read another alignment than '{align}'; rename it first"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for ProfileLayoutDialog {
    /// Hunt (pattern 1): the suggested name follows the alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["align"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_PROFLAYOUT  {e}. Fix the values:"),
            None => "RD_PROFLAYOUT  Profile layout:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open keeps it; once answered it ends.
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

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{self, Pi};
    use civil_engine::alignment::data::StaEquationData;
    use civil_engine::alignment::AlignmentData;
    use civil_engine::profile::{ProfileData, Pvi};
    use civil_engine::Point;
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord, LayerConfig};
    use std::collections::HashMap;

    /// A drawing plus CIVIL records: enough for the command's save and its
    /// redraw.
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

    fn temp(tag: &str) -> Project {
        crate::project::tests::temp_project(tag)
    }

    /// An alignment `A` from station 0 to 400 along easting.
    fn project(tag: &str) -> Project {
        let p = temp(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let data = AlignmentData { name: Some("A".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        p
    }

    fn args(text: &str) -> LayoutArgs {
        profile_layout_args(text).unwrap()
    }

    /// Point the plugin's settings at `p` for the duration of `f`, then put
    /// `$XDG_CONFIG_HOME` back (as the other command tests do).
    fn with_config<T>(p: &Project, f: impl FnOnce() -> T) -> T {
        let _guard = crate::project::tests::CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let config = civil_engine::test_support::TempDir::new("ocs-config-proflayout");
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

    #[test]
    fn a_blank_or_padded_name_is_refused_or_trimmed() {
        for bad in ["A NAME=_ TAN=0:0;10:1", "A NAME=__ TAN=0:0;10:1"] {
            assert!(profile_layout_args(bad).is_err(), "{bad}");
        }
        assert_eq!(args("A NAME=_Fit__1_ TAN=0:0;10:1").name, "Fit 1");
    }

    #[test]
    fn the_typed_form_reads_what_the_help_says() {
        let a = args("A NAME=Lay TAN=0+000:100;1+000:100 FREE=L40 TAN=1+000:100;2+000:110 FLOAT=1+150:102,L30");
        assert_eq!(a.align, "A");
        assert_eq!(a.name, "Lay");
        assert_eq!(
            a.pieces,
            [
                PieceArg::Tangent { p1: "0+000:100".into(), p2: "1+000:100".into() },
                PieceArg::Free(FreeArg::Length(40.0)),
                PieceArg::Tangent { p1: "1+000:100".into(), p2: "2+000:110".into() },
                PieceArg::Float { through: "1+150:102".into(), by: FloatArg::Length(30.0) },
            ]
        );
        assert_eq!(args("Main_Road NAME=Fit TAN=0:0;10:1 FREE=K10 TAN=10:1;20:3").name, "Fit");
        assert_eq!(args("A NAME=Fit TAN=0:0;10:1 FREE=THRU=15:1.5 TAN=10:1;20:3").pieces[1], PieceArg::Free(FreeArg::Through("15:1.5".into())));
        assert_eq!(args("A NAME=Fit TAN=0:0;10:1 FLOAT=20:3,K25").pieces[1], PieceArg::Float { through: "20:3".into(), by: FloatArg::K(25.0) });
        for (text, want) in [
            ("", "Name the alignment"),
            ("A TAN=0:0;10:1", "NAME="),
            ("A NAME= TAN=0:0;10:1", "NAME= needs"),
            ("A NAME=X", "Give the pieces"),
            ("A NAME=X R=5 TAN=0:0;10:1", "Unknown option"),
            ("A NAME=X #2A TAN=0:0;10:1", "not a pick"),
            ("A NAME=X NAME=Y TAN=0:0;10:1", "Give NAME= once"),
            ("A NAME=X TAN=0:0", "TAN="),
            ("A NAME=X TAN=0:0;10:1 FREE=L0 TAN=0:0;10:1", "above 0"),
            ("A NAME=X TAN=0:0;10:1 FREE=Q5 TAN=0:0;10:1", "write FREE="),
            ("A NAME=X TAN=0:0;10:1 FREE=THRU= TAN=0:0;10:1", "THRU="),
            ("A NAME=X TAN=0:0;10:1 FLOAT=20:3", "FLOAT="),
            ("A NAME=X TAN=0:0;10:1 FLOAT=20:3,Q5", "L40 or K10"),
        ] {
            let e = profile_layout_args(text).unwrap_err();
            assert!(e.contains(want), "{text}: {e}");
        }
    }

    #[test]
    fn each_entity_is_saved_and_reloaded() {
        let p = project("proflay");
        let mut host = TestHost::new();
        with_config(&p, || {
            profile_layout(
                &mut host,
                "A NAME=Lay TAN=0+000:100;0+100:100 FREE=L40 TAN=0+100:100;0+200:110 FLOAT=0+150:102,L30",
            )
        });
        assert_eq!(host.undos, ["Design Profile from Typed Tangents"], "one undo group");
        let out = host.output.join("\n");
        assert!(out.contains("piece 1: tangent, grade +0.00 %"), "{out}");
        assert!(out.contains("piece 2: free curve, length 40.000 m"), "{out}");
        assert!(out.contains("piece 4: floating curve, length 30.000 m"), "{out}");
        assert!(out.contains("layout profile 'Lay' on 'A': 4 pieces, 4 PVIs and 2 curves"), "{out}");
        // A fresh open sees the saved profile, its PVIs and its curves.
        let re = reloaded(&p);
        let saved = re.profiles("A").into_iter().find(|q| q.name == "Lay").expect("the profile was saved");
        assert_eq!(saved.source, Source::Layout);
        assert_eq!(saved.pvis.len(), 4);
        assert_eq!((saved.pvis[0].station, saved.pvis[0].elevation), (0.0, 100.0));
        assert_eq!((saved.pvis[1].station, saved.pvis[1].elevation), (100.0, 100.0));
        assert_eq!(saved.pvis[1].curve, Some(civil_engine::profile::VCurve::Parabola { length: Some(40.0), k: None }));
        assert_eq!((saved.pvis[2].station, saved.pvis[2].elevation), (135.0, 103.5));
        assert_eq!(saved.pvis[2].curve, Some(civil_engine::profile::VCurve::Parabola { length: Some(30.0), k: None }));
        assert_eq!((saved.pvis[3].station, saved.pvis[3].elevation), (150.0, 102.0));
        civil_engine::profile::Profile::build(&saved.pvis).unwrap();
    }

    #[test]
    fn a_station_equation_maps_displayed_stations() {
        let p = temp("proflayeq");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 400.0), None)];
        let mut data = AlignmentData { name: Some("A".into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        // At internal 1200 (displayed 1+200) the station jumps to 2+000.
        data.sta_equations = vec![StaEquationData { sta_back: 1200.0, sta_ahead: 2000.0, sta_internal: None, desc: None }];
        p.save_alignment(&data).unwrap();
        let plan = plan_layout(&p, &args("A NAME=Lay TAN=2+100:100;2+200:110")).unwrap();
        assert_eq!(plan.profile.pvis[0].station, 1300.0, "2+100 is internal 1300");
        assert_eq!(plan.profile.pvis[1].station, 1400.0, "2+200 is internal 1400");
        // A station in the equation's gap (1+200 to 2+000) is refused.
        let e = plan_layout(&p, &args("A NAME=Lay TAN=1+500:100;2+100:110")).unwrap_err();
        assert!(e.contains("gap of a station equation"), "{e}");
    }

    #[test]
    fn refusals_name_the_piece_and_save_nothing() {
        let p = project("proflaybad");
        // Parallel tangents either side of a free curve.
        let e = plan_layout(&p, &args("A NAME=Lay TAN=0:100;100:100 FREE=L20 TAN=100:105;200:105")).unwrap_err();
        assert!(e.contains("piece 2 (free curve)") && e.contains("parallel"), "{e}");
        // A floating curve whose point is on the line it would leave.
        let e = plan_layout(&p, &args("A NAME=Lay TAN=0:100;100:100 FLOAT=150:100,L20")).unwrap_err();
        assert!(e.contains("piece 2 (floating curve)") && e.contains("on the previous entity's line"), "{e}");
        // A free curve that does not follow a tangent, or has none after it.
        let e = plan_layout(&p, &args("A NAME=Lay FREE=L20 TAN=0:100;100:100")).unwrap_err();
        assert!(e.contains("piece 1 (free curve)") && e.contains("must follow a tangent"), "{e}");
        let e = plan_layout(&p, &args("A NAME=Lay TAN=0:100;100:100 FREE=L20")).unwrap_err();
        assert!(e.contains("piece 2 (free curve)") && e.contains("must be followed by a tangent"), "{e}");
        // A PVI that runs backwards, naming the piece.
        let e = plan_layout(&p, &args("A NAME=Lay TAN=100:0;200:0 FLOAT=200:-20,L400")).unwrap_err();
        assert!(e.contains("runs backwards") && e.contains("piece 2"), "{e}");
        // The same name on the alignment, and an unknown alignment.
        let eg = ProfileData { name: "EG".into(), alignment: "A".into(), source: Source::Surface { surface: "S".into(), offset: 0.0 }, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 110.0)], ..Default::default() };
        p.save_profile(&eg).unwrap();
        let e = plan_layout(&p, &args("A NAME=EG TAN=0:100;100:100")).unwrap_err();
        assert!(e.contains("already has a profile named 'EG'"), "{e}");
        let e = plan_layout(&p, &args("B NAME=Lay TAN=0:100;100:100")).unwrap_err();
        assert!(e.contains("No alignment named 'B'"), "{e}");
        // Running it end to end on a refusal writes nothing.
        let mut host = TestHost::new();
        with_config(&p, || profile_layout(&mut host, "A NAME=Lay TAN=0:100;100:100 FREE=L20 TAN=100:105;200:105"));
        assert!(host.undos.is_empty(), "no undo on a refusal");
        assert!(host.output.join("\n").contains("parallel"), "{:?}", host.output);
        assert!(reloaded(&p).profiles("A").iter().all(|q| q.name != "Lay"), "nothing saved");
    }

    /// A submitted dialog form: the alignment index, the name and the pieces.
    fn form(align: usize, name: &str, rows: &[(&str, &str)]) -> HashMap<String, DialogValue> {
        let mut v = HashMap::new();
        v.insert("align".to_owned(), DialogValue::Choice { index: align, text: String::new() });
        v.insert("name".to_owned(), DialogValue::Text(name.into()));
        v.insert("pieces".to_owned(), DialogValue::Table(rows.iter().map(|(k, val)| vec![k.to_string(), val.to_string()]).collect()));
        v
    }

    #[test]
    fn the_dialog_builds_the_typed_line_it_dispatches() {
        let p = project("proflaydlg");
        let mut d = ProfileLayoutDialog::from_project(p).unwrap();
        assert_eq!(d.alignments, ["A"]);
        assert_eq!(d.name, "A - FG 1");
        assert_eq!(d.rows, vec![vec!["TAN".to_owned(), String::new()]]);
        let values = form(
            0,
            "Lay",
            &[
                ("TAN", "0+000:100;0+100:100"),
                ("FREE", "L40"),
                ("TAN", "0+100:100;0+200:110"),
                ("FLOAT", "0+150:102,L30"),
            ],
        );
        let line = "RD_PROFLAYOUT A NAME=Lay TAN=0+000:100;0+100:100 FREE=L40 TAN=0+100:100;0+200:110 FLOAT=0+150:102,L30";
        assert_eq!(d.take(&values).unwrap(), line);
        // OK dispatches exactly that line, and the command reads it back.
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::Dispatch(l) if l == line));
        assert!(d.error.is_none() && d.modal_dialog().is_none());
        // Cancel changes nothing.
        let mut d = ProfileLayoutDialog::from_project(project("proflaydlgc")).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn a_refusal_reopens_the_dialog_with_the_values_kept() {
        let p = project("proflaydlgbad");
        let mut d = ProfileLayoutDialog::from_project(p).unwrap();
        // Parallel tangents: the engine refuses, naming the piece.
        let bad = form(0, "Lay", &[("TAN", "0:100;100:100"), ("FREE", "L20"), ("TAN", "100:105;200:105")]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(bad.clone())), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("piece 2 (free curve)"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "the dialog reopens");
        assert_eq!(d.name, "Lay");
        assert_eq!(d.rows, vec![vec!["TAN", "0:100;100:100"], vec!["FREE", "L20"], vec!["TAN", "100:105;200:105"]]);
        // An unknown kind, a value with spaces and an empty table.
        for (rows, want) in [
            (vec![("TAN", "0:100;100:100"), ("BEND", "L5")], "not a kind"),
            (vec![("TAN", "0:100; 100:100")], "has spaces"),
            (vec![], "at least one piece"),
        ] {
            assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(form(0, "Lay", &rows))), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(want), "{:?}", d.error);
        }
        // The fixed values go through.
        let good = form(0, "Lay", &[("TAN", "0:100;100:100"), ("FREE", "L20"), ("TAN", "100:100;200:110")]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(good)), CommandStep::Dispatch(_)));
        assert!(d.error.is_none() && d.modal_dialog().is_none());
    }

    #[test]
    fn a_taken_name_and_a_changed_alignment_reopen_the_dialog() {
        let p = project("proflaydlgname");
        let eg = ProfileData { name: "Lay".into(), alignment: "A".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 110.0)], ..Default::default() };
        p.save_profile(&eg).unwrap();
        let pis = [Pi::new(Point::new(200.0, 0.0), None), Pi::new(Point::new(200.0, 400.0), None)];
        let data = AlignmentData { name: Some("B".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let lay = ProfileData { name: "b - fg 1".into(), alignment: "B".into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 0.0), Pvi::new(100.0, 0.0)], ..Default::default() };
        p.save_profile(&lay).unwrap();
        let mut d = ProfileLayoutDialog::from_project(p).unwrap();
        assert_eq!(d.alignments, ["A", "B"]);
        assert_eq!(d.name, "A - FG 1");
        // A name already used on the alignment reopens with the values kept.
        let values = form(0, "Lay", &[("TAN", "0:100;100:100")]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("already has a profile named 'Lay'"), "{:?}", d.error);
        assert_eq!(d.name, "Lay");
        // Choosing B with the old suggestion refills the name (B's first
        // default is taken there, in another case) and asks for a look.
        let values = form(1, "A - FG 1", &[("TAN", "0:0;100:0")]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert_eq!(d.name, "B - FG 2");
        assert!(d.error.as_deref().unwrap().contains("The name now suggests 'B - FG 2'"), "{:?}", d.error);
    }

    #[test]
    fn a_dialog_carries_an_underscore_alignment() {
        // A stored `_` rides as typed: the typed form reads the exact name
        // first, so an alignment named Ramp_2 needs no rename.
        let p = project("proflayusr");
        let pis = [Pi::new(Point::new(400.0, 0.0), None), Pi::new(Point::new(400.0, 400.0), None)];
        let data = AlignmentData { name: Some("Ramp_2".into()), sta_start: Some(0.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&data).unwrap();
        let mut d = ProfileLayoutDialog::from_project(p).unwrap();
        let pick = d.alignments.iter().position(|n| n == "Ramp_2").expect("listed");
        let values = form(pick, "Lay", &[("TAN", "0:100;100:100")]);
        let line = d.take(&values).unwrap();
        assert_eq!(line, "RD_PROFLAYOUT Ramp_2 NAME=Lay TAN=0:100;100:100");
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::Dispatch(l) if l == line));
        // The typed line finds that very alignment.
        let read = profile_layout_args(line.strip_prefix("RD_PROFLAYOUT ").unwrap()).unwrap();
        let plan = plan_layout(&d.project, &read).unwrap();
        assert_eq!(plan.align_name, "Ramp_2");
    }
}
