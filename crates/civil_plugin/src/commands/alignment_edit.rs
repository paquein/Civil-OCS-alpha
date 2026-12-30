//! Alignment editing commands: PI tools, offsets, widenings, labels, split/join/connect, rename and delete.

use super::*;
use civil_engine::history;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// One of the PI tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PiTool {
    Insert,
    Delete,
    Move,
    Curve,
}

impl PiTool {
    fn command(self) -> &'static str {
        match self {
            PiTool::Insert => "RD_PIINSERT",
            PiTool::Delete => "RD_PIDELETE",
            PiTool::Move => "RD_PIMOVE",
            PiTool::Curve => "RD_PICURVE",
        }
    }
}

/// What `RD_PICURVE` does to the nearest interior PI.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CurveEdit {
    /// `R=<m>` or `R=-`, with `L=` spirals.
    Radius { radius: Option<f64>, spiral: Option<f64> },
    /// `R=FIT [SIDE=PREV|NEXT]`, keeping the PI's spirals unless `L=` is given.
    Fit { side: Option<build::CurveSide>, spiral: Option<f64> },
}

/// `RD_PICURVE`'s R, L and SIDE options.
fn parse_curve_edit(opts: &[(String, String)]) -> Result<CurveEdit, String> {
    let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    let r = get("R").ok_or("Give the radius: RD_PICURVE [alignment] R=<m> [L=<spiral>], R=FIT to meet the neighbouring curve, or R=- to remove the curve.")?;
    let spiral = get("L").map(|v| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("L={v}: needs a spiral length of 0 or more"))).transpose()?;
    let side = match get("SIDE") {
        None => None,
        Some(v) if v.eq_ignore_ascii_case("PREV") => Some(build::CurveSide::Prev),
        Some(v) if v.eq_ignore_ascii_case("NEXT") => Some(build::CurveSide::Next),
        Some(v) => return Err(format!("SIDE={v}: needs PREV or NEXT")),
    };
    if r.eq_ignore_ascii_case("FIT") {
        return Ok(CurveEdit::Fit { side, spiral });
    }
    if side.is_some() {
        return Err("SIDE= only goes with R=FIT".into());
    }
    let radius = if r == "-" { None } else { Some(r.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("R={r}: needs a radius above 0, R=FIT, or -"))?) };
    Ok(CurveEdit::Radius { radius, spiral })
}

/// The build's message, with the PI it names located (coordinates and its
/// station on the alignment before the edit).
pub(super) fn pi_error(msg: &str, pis: &[build::Pi], before: &Alignment) -> String {
    let k = msg.split("PI ").nth(1).and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next()).and_then(|d| d.parse::<usize>().ok());
    // The build numbers PIs from 1, as the PI table does.
    let place = k.and_then(|k| k.checked_sub(1)).and_then(|k| pis.get(k)).map(|pi| {
        let sta = before.station_offset(pi.point).map(|(s, _)| format!(", near station {}", draw::format_station(s, 2))).unwrap_or_default();
        format!(" (that PI is at N {:.3} E {:.3}{sta})", pi.point.n, pi.point.e)
    });
    format!("{msg}{}. Nothing changed.", place.unwrap_or_default())
}

/// `RD_PIINSERT [alignment] [AT=x,y]`, `RD_PIDELETE [alignment] [AT=x,y]`,
/// `RD_PIMOVE [alignment] [FROM=x,y AT=x,y]`,
/// `RD_PICURVE [alignment] R=<m>|FIT|- [L=<m>] [SIDE=PREV|NEXT] [AT=x,y]`:
/// edit an alignment's PIs by picking in plan. Insert puts a new PI (no
/// curve) at the pick, between the PIs of the nearest leg; Delete takes the
/// nearest interior PI and its curve; Move takes the nearest PI (ends too)
/// to a second pick, with a rubber band, keeping its curve; Curve sets the
/// radius (and both spirals with L=) at the nearest interior PI, removes the
/// curve with R=-, or with R=FIT solves the radius so the curve meets the
/// neighbour with no line between them (SIDE says which neighbour when both
/// or neither have a curve; the PI's spirals stay unless L= is given). The
/// alignment is rebuilt from its PIs as when its PI table is applied
/// (offsets, corridors and sample lines follow); an offset alignment stops
/// following its parent. Picking goes on until Enter. With no alignment
/// named, pick it.
pub fn pi_tool(host: &mut dyn HostApi, tool: PiTool, args: &str) {
    report(host, |host| {
        let cmd = tool.command();
        if tool == PiTool::Curve && args.trim().is_empty() {
            let d = CurveDialog::from_project(&project::current(host)?);
            if d.names.is_empty() {
                return Err("The project has no alignments to put a curve on".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        let allowed: &[&str] = match tool {
            PiTool::Insert | PiTool::Delete => &["AT"],
            PiTool::Move => &["FROM", "AT"],
            PiTool::Curve => &["AT", "R", "L", "SIDE"],
        };
        if let Some((k, _)) = opts.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
            return Err(format!("Unknown option '{k}' ({})", allowed.join(", ")));
        }
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
        // RD_PICURVE: R=<m>, R=FIT or R=- (no curve), L=<m> spirals, SIDE=.
        let curve = if tool == PiTool::Curve { Some(parse_curve_edit(&opts)?) } else { None };
        let p = project::current(host)?;
        let name = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                let keep: Vec<(String, String)> = opts.iter().filter(|(k, _)| k == "R" || k == "L" || k == "SIDE").cloned().collect();
                pick_first(host, cmd, AN_ALIGNMENT, PickPi::new(tool, String::new(), None, opts_text(&keep)));
                return Ok(());
            }
        };
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        let pis = build::to_pis(&a).map_err(|e| format!("'{name}' can't be edited by its PIs: {e}"))?;
        let table = p.pi_table_path(&name);
        // A table that is the alignment's own, written as one row with two
        // curves or as the older two rows, has no changes to apply and
        // doesn't block the edit.
        if table.exists() && pitable::read(&table).is_ok_and(|t| pitable::unchanged(&a, &t) == Some(false)) {
            return Err(format!("The PI table of '{name}' has changes not applied yet. Apply them (RD_ALIGNREDRAW {name}) or delete {} first.", table.display()));
        }
        let keep: Vec<(String, String)> = opts.iter().filter(|(k, _)| k == "R" || k == "L" || k == "SIDE").cloned().collect();
        if let Some(at) = get("AT") {
            let at = xy_point("AT", &at)?;
            let (new, i) = match tool {
                PiTool::Insert => build::insert_pi(&pis, at),
                PiTool::Delete => build::delete_pi(&pis, at),
                PiTool::Move => {
                    let from = xy_point("FROM", &get("FROM").ok_or("RD_PIMOVE needs FROM=x,y (near the PI) with AT=x,y (its new place)")?)?;
                    build::move_pi(&pis, from, at)
                }
                PiTool::Curve => match curve.unwrap() {
                    CurveEdit::Radius { radius, spiral } => build::set_pi_curve(&pis, at, radius, spiral),
                    CurveEdit::Fit { side, spiral } => build::fit_pi_curve(&pis, at, side, spiral),
                },
            }
            .map_err(|e| e.to_string())?;
            let what = match tool {
                PiTool::Insert => format!("inserted PI {} at N {:.3} E {:.3}", i + 1, at.n, at.e),
                PiTool::Delete => format!("deleted PI {} (N {:.3} E {:.3})", i + 1, pis[i].point.n, pis[i].point.e),
                PiTool::Move => format!("moved PI {} to N {:.3} E {:.3}", i + 1, at.n, at.e),
                PiTool::Curve => {
                    let fitted = if matches!(curve, Some(CurveEdit::Fit { .. })) { " (fitted)" } else { "" };
                    match new[i].radius {
                        Some(r) if new[i].spiral_in > 0.0 || new[i].spiral_out > 0.0 => format!("PI {}: R {r:.3}{fitted}, spirals {} / {}", i + 1, new[i].spiral_in, new[i].spiral_out),
                        Some(r) => format!("PI {}: R {r:.3}{fitted}", i + 1),
                        None => format!("PI {}: curve removed", i + 1),
                    }
                }
            };
            let geom = build::from_pis(&new).map_err(|e| pi_error(&e.0, &new, &a))?;
            if let Some(link) = &data.offset_of {
                host.push_output(&say_the_buttons(&format!("  '{name}' no longer follows '{}': its PIs were edited (RD_ALIGNWIDEN widens an offset that keeps following).", link.parent)));
            }
            let nd = AlignmentData { length: None, coord_geom: geom, offset_of: None, kind: Some(data.kind()), ..data.clone() };
            let b = Alignment::new(&nd).map_err(|e| e.to_string())?;
            // Through the version history, as the editor's Save and the PI
            // grips are: an existing-ground profile is re-sampled and the
            // corridors that use the alignment are marked out of date (then
            // rebuilt below). A direct save would leave both stale.
            let label = match tool {
                PiTool::Insert => "Insert PI",
                PiTool::Delete => "Delete PI",
                PiTool::Move => "Move PI",
                PiTool::Curve => "Set PI curve",
            };
            let recorded = history::apply_drawn(&p.core(), &name, &nd, label)?;
            if !recorded.applied.resampled.is_empty() {
                host.push_output(&format!("  Re-sampled {}.", plural(recorded.applied.resampled.len(), "existing-ground profile")));
            }
            for s in &recorded.applied.skipped {
                host.push_output(&format!("  warning: profile '{}' not re-sampled: {}", s.name, s.reason));
            }
            host.push_undo(&undo_cmd(cmd));
            draw_alignment(host, &nd)?;
            update_offsets(host, &p, &name);
            // A drawn view of a re-sampled profile shows the old ground: redraw
            // the views already drawn, in this same undo group.
            super::profile::redraw_drawn_views(host, &p, &recorded.save.alignments);
            host.bump_geometry();
            host.set_dirty();
            if table.exists() {
                pitable::write(&table, &build::to_pi_table_with_stations(&b).map_err(|e| e.to_string())?)?;
            }
            let curves = b.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
            host.push_info(&format!(
                "Civil-OCS: '{name}': {what}; {} PIs, {curves} curves, {} to {}.",
                new.len(),
                draw::format_station(b.sta_start, 2),
                draw::format_station(b.sta_end(), 2)
            ));
            return Ok(());
        } else if get("FROM").is_some() {
            return Err("RD_PIMOVE needs AT=x,y (the new place) with FROM=x,y.".into());
        }
        host.start_interactive(crate::commands::polished(Box::new(PickPi::new(tool, name, Some(pis), opts_text(&keep)))));
        Ok(())
    });
}

/// The bare `RD_PICURVE` dialog: a Choice of alignment, R (metres, FIT or
/// -), L (blank keeps the spirals) and a Choice of SIDE. OK keeps the
/// typed options and goes on to the PI clicks itself, as the typed form
/// takes them ([`PickPi`]), whose Enter dispatches all of them once: a
/// dispatched line ends with an Enter that would cancel a pick it started.
/// The values are checked as the typed form checks them
/// (`parse_curve_edit`), and the line is read back as it will be: a value
/// that splits into more words, or a name that reads as another alignment,
/// an option or a pick, reopens the dialog with a message.
struct CurveDialog {
    names: Vec<String>,
    align: usize,
    r: String,
    l: String,
    /// Index into `CURVE_SIDES`.
    side: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `RenameDialog::closed`).
    closed: bool,
    /// After OK: the PI clicks.
    then: Option<PickPi>,
}

/// The PI Curve dialog's one help line.
const CURVE_HELP: &str = "After Pick PIs, click near each interior PI to set its curve, then Enter. FIT meets the neighbouring curve; - removes the curve.";

/// The SIDE Choice: label and the option it puts on the line.
const CURVE_SIDES: [(&str, Option<&str>); 3] = [("Automatic", None), ("Previous curve", Some("PREV")), ("Next curve", Some("NEXT"))];

impl CurveDialog {
    fn from_project(p: &Project) -> Self {
        let names = p.alignments().into_iter().filter_map(|a| a.name).collect();
        Self { names, align: 0, r: String::new(), l: String::new(), side: 0, error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("PI Curve").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not run: {e}"), align_h: None });
        }
        // One help line, then plain labels with their units (batch 9).
        // The fields still take what the typed R=, L= and SIDE= take.
        d.with_control(DialogControl::InfoText { text: CURVE_HELP.into(), align_h: None })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: self.names.clone(), default_index: self.align })
            .with_control(DialogControl::Text { id: "r".into(), label: "Radius (m), FIT or -".into(), default: self.r.clone() })
            .with_control(DialogControl::Text { id: "l".into(), label: "Spiral length (m, blank keeps the spirals)".into(), default: self.l.clone() })
            .with_control(DialogControl::Choice { id: "side".into(), label: "Curve meets (with FIT)".into(), options: CURVE_SIDES.iter().map(|(l, _)| l.to_string()).collect(), default_index: self.side })
            .submit_label("Pick PIs")
    }

    /// Keep the submitted values, then the PI picker the line goes on to.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<PickPi, String> {
        for (id, slot, len) in [("alignment", &mut self.align, self.names.len()), ("side", &mut self.side, CURVE_SIDES.len())] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < len {
                    *slot = *index;
                }
            }
        }
        for (id, slot) in [("r", &mut self.r), ("l", &mut self.l)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *slot = t.trim().to_owned();
            }
        }
        let mut want: Vec<(String, String)> = Vec::new();
        if !self.r.is_empty() {
            want.push(("R".into(), self.r.clone()));
        }
        if !self.l.is_empty() {
            want.push(("L".into(), self.l.clone()));
        }
        if let Some(s) = CURVE_SIDES[self.side].1 {
            want.push(("SIDE".into(), s.into()));
        }
        for (k, v) in &want {
            if v.contains(char::is_whitespace) || v.starts_with('#') {
                return Err(format!("{k}={v}: give one value, with no spaces"));
            }
        }
        parse_curve_edit(&want)?;
        let name = &self.names[self.align];
        let line = format!("RD_PICURVE {name} {}", opts_text(&want));
        // Read the line back as the typed command will.
        let (opts, hex, rest) = split_args(line.strip_prefix("RD_PICURVE").unwrap_or_default());
        let found = self.names.iter().position(|n| n.eq_ignore_ascii_case(&rest));
        if opts != want || hex.is_some() || found != Some(self.align) {
            return Err(format!("the typed line can't name '{name}' (it reads as another name, an option or a pick); rename it first"));
        }
        // The typed command takes the clicks itself once it has the
        // alignment; [`PickPi`] does the same here.
        Ok(PickPi::new(PiTool::Curve, name.clone(), None, opts_text(&want)))
    }
}

impl InteractiveCommand for CurveDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_PICURVE  {e}. Fix the values:"),
            None => "RD_PICURVE  PI curve:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.then.as_mut().map(|t| t.on_point(pt)).unwrap_or(CommandStep::NeedPoint)
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.then.as_mut().map(|t| t.on_cursor_move(pt)).unwrap_or_default()
    }
    /// An Enter while the dialog is open keeps it; at the PI clicks it is
    /// the typed form's Enter (dispatch every click once, or end with none);
    /// once answered it ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_enter();
                // The host's script ends here: a later Enter must not run
                // the same clicks again.
                if matches!(step, CommandStep::Dispatch(_)) {
                    self.then = None;
                }
                step
            }
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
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
            Ok(pick) => {
                self.closed = true;
                self.error = None;
                self.then = Some(pick);
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The picks of the PI tools. Each pick becomes one command line with AT=
/// (and FROM= for a move); Enter runs them in order. With the PIs known
/// (the alignment was named), the picks are applied here too, so the
/// preview and the nearest PI follow the edits.
pub(super) struct PickPi {
    tool: PiTool,
    /// The alignment on the lines: its name, or `#<handle>`.
    target: String,
    label: String,
    /// `None` after an object pick: no preview, and a move's FROM= is the
    /// raw first click (the command takes the nearest PI).
    pis: Option<Vec<build::Pi>>,
    opts: String,
    /// RD_PIMOVE: the first click, and the PI it picked when the PIs are known.
    from: Option<(Point, Option<usize>)>,
    lines: Vec<String>,
}

impl PickPi {
    pub(super) fn new(tool: PiTool, name: String, pis: Option<Vec<build::Pi>>, opts: String) -> Self {
        Self { tool, target: name.clone(), label: name, pis, opts, from: None, lines: Vec::new() }
    }
    fn nearest(&self, p: Point) -> Option<usize> {
        let pis = self.pis.as_ref()?;
        (0..pis.len()).min_by(|&i, &j| pis[i].point.distance(p).total_cmp(&pis[j].point.distance(p)))
    }
    /// Apply a pick to the PIs held here, as the command will; a pick the
    /// command will refuse leaves them as they are.
    fn apply(&mut self, at: Point) {
        let Some(pis) = &self.pis else { return };
        let new = match (self.tool, self.from) {
            (PiTool::Insert, _) => build::insert_pi(pis, at),
            (PiTool::Delete, _) => build::delete_pi(pis, at),
            (PiTool::Move, Some((f, _))) => build::move_pi(pis, f, at),
            _ => return,
        };
        if let Ok((new, _)) = new {
            if build::from_pis(&new).is_ok() {
                self.pis = Some(new);
            }
        }
    }
}

impl PickTarget for PickPi {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected alignment".into();
    }
}

impl InteractiveCommand for PickPi {
    fn prompt(&self) -> String {
        let what = match (self.tool, self.from) {
            (PiTool::Insert, _) => "pick where to insert a PI".to_owned(),
            (PiTool::Delete, _) => "pick near the PI to delete".to_owned(),
            (PiTool::Curve, _) => "pick near the PI to set its curve".to_owned(),
            (PiTool::Move, None) => "pick the PI to move".to_owned(),
            (PiTool::Move, Some((_, Some(i)))) => return format!("RD_PIMOVE  {}: pick the new location of PI {}:", self.label, i + 1),
            (PiTool::Move, Some((_, None))) => return format!("RD_PIMOVE  {}: pick the new location of the PI:", self.label),
        };
        format!("{}  {}: {what}, Enter to apply the picks:", self.tool.command(), self.label)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let p = Point::new(pt[1], pt[0]);
        let at = format!("AT={:.4},{:.4}", pt[0], pt[1]);
        let l = match (self.tool, self.from) {
            (PiTool::Move, None) => {
                // The PI itself when known, so the line names it exactly.
                let i = self.nearest(p);
                let f = i.and_then(|i| self.pis.as_ref().map(|v| v[i].point)).unwrap_or(p);
                self.from = Some((f, i));
                return CommandStep::NeedPoint;
            }
            (PiTool::Move, Some((f, _))) => line(&["RD_PIMOVE", &format!("FROM={:.4},{:.4}", f.e, f.n), &at, &self.target]),
            (t, _) => line(&[t.command(), &at, &self.opts, &self.target]),
        };
        self.apply(p);
        self.from = None;
        self.lines.push(l);
        CommandStep::NeedPoint
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let Some(pis) = &self.pis else { return Vec::new() };
        let xy = |p: Point| [p.e, p.n, 0.0];
        let cursor = [pt[0], pt[1], 0.0];
        let (before, after) = match (self.tool, self.from) {
            (PiTool::Move, Some((_, Some(i)))) => (i.checked_sub(1), Some(i + 1)),
            (PiTool::Insert, _) if pis.len() >= 2 => {
                let c = Point::new(pt[1], pt[0]);
                let d = |i: usize| {
                    let (a, b) = (pis[i].point, pis[i + 1].point);
                    let (dn, de) = (b.n - a.n, b.e - a.e);
                    let t = (((c.n - a.n) * dn + (c.e - a.e) * de) / (dn * dn + de * de).max(1e-12)).clamp(0.0, 1.0);
                    (c.n - a.n - t * dn).hypot(c.e - a.e - t * de)
                };
                let leg = (0..pis.len() - 1).min_by(|&i, &j| d(i).total_cmp(&d(j))).unwrap();
                (Some(leg), Some(leg + 1))
            }
            _ => return vec![],
        };
        let mut out = Vec::new();
        if let Some(b) = before.and_then(|i| pis.get(i)) {
            out.push(PreviewWire::line(xy(b.point), cursor, None));
        }
        if let Some(n) = after.and_then(|i| pis.get(i)) {
            out.push(PreviewWire::line(cursor, xy(n.point), None));
        }
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// `RD_ALIGNOFFSET <offset> [name]`: a new alignment beside another one,
/// `offset` metres to the right (negative, or `L5`, for the left; `R5` is
/// the same as 5). Lines move parallel, curves keep their centre, spirals
/// become chords within 1 mm. Saved as "<name>_offset_<offset>" (Road's
/// name) and drawn. Like Civil 3D's offset alignments it follows its
/// parent: when the parent is changed, the offset is rebuilt and redrawn.
/// With no name, pick the alignment in the drawing; with no arguments,
/// pick the alignment and then a point the offset goes through.
pub fn align_offset(host: &mut dyn HostApi, args: &str) {
    report(host, |host| offset_run(host, args));
}

/// A stored alignment the typed line nearly names: its words are the ones
/// typed, but its spelling has doubled, leading or trailing spaces (or
/// tabs), which [`split_args`] collapses. `None` when no single stored
/// alignment is that close. The line can still name it by writing `_` for
/// each space ([`find_named`] reads those back), but the plain spelling is
/// what gets typed.
fn unsayable_alignment(p: &Project, typed: &str) -> Option<String> {
    let key = |n: &str| n.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ").to_lowercase();
    let want = [key(typed), key(&typed.replace('_', " "))];
    let mut near = p.alignments().into_iter().filter_map(|a| a.name).filter(|n| want.contains(&key(n)));
    let first = near.next()?;
    near.next().is_none().then_some(first)
}

/// [`Project::alignment`], but a stored name the typed line can't carry
/// because of its spaces says so and asks for a rename, as the split and
/// join dialogs do, rather than "no alignment named".
pub(super) fn named_alignment(p: &Project, typed: &str) -> Result<AlignmentData, String> {
    p.alignment(typed).map_err(|e| match unsayable_alignment(p, typed) {
        Some(n) => format!("'{n}' has doubled, leading or trailing spaces, which the typed line can't carry; rename it first"),
        None => e,
    })
}

/// The offset of an alignment through `pt`, to the millimetre like the
/// other distances we print; `None` beside the ends or on the alignment.
pub(super) fn offset_through(a: &Alignment, pt: Point) -> Option<f64> {
    a.station_offset(pt).map(|(_, o)| (o * 1000.0).round() / 1000.0).filter(|o| o.abs() >= 0.001)
}

pub(super) fn offset_run(host: &mut dyn HostApi, args: &str) -> Result<(), String> {
    {
        if args.is_empty() {
            let p = project::current(host)?;
            // The data goes with the dialog: a blank offset picks the point
            // in the dialog's own interactive, as PickOffsetPoint does.
            let aligns: Vec<(String, AlignmentData)> = p.alignments().into_iter().filter_map(|d| d.name.clone().map(|n| (n, d))).collect();
            if aligns.is_empty() {
                PickAlignmentThenPoint::new("RD_ALIGNOFFSET", String::new(), "Pick a point the offset goes through:", false).start(host);
            } else {
                host.start_interactive(crate::commands::polished(Box::new(OffsetDialog::new(aligns))));
            }
            return Ok(());
        }
        let pick = args.get(..5).is_some_and(|t| t.eq_ignore_ascii_case("PICK "));
        if args.starts_with('#') || pick {
            // `#<handle> [AT=x:y]`, from the picks above, or `PICK <name>`
            // from the dialog with no offset: offset through a point.
            let (opts, hex, rest) = split_args(if pick { &args[5..] } else { args });
            let name = match hex {
                Some(h) if !pick => picked_alignment(host, &h)?,
                _ => rest,
            };
            let p = project::current(host)?;
            let a = Alignment::new(&named_alignment(&p, &name)?).map_err(|e| e.to_string())?;
            let name = a.name.clone().unwrap_or(name);
            let range: Vec<_> = opts.iter().filter(|(k, _)| k != "AT").cloned().collect();
            let range = opts_text(&range);
            let Some((_, at)) = opts.iter().find(|(k, _)| k == "AT") else {
                host.start_interactive(crate::commands::polished(Box::new(PickOffsetPoint { name, a, opts: range })));
                return Ok(());
            };
            let d = offset_through(&a, xy_point("AT", at)?).ok_or_else(|| format!("That point is not beside '{name}' (or is on it)."))?;
            return offset_run(host, offset_line(d, &range, &name).trim_start_matches("RD_ALIGNOFFSET "));
        }
        let usage = "Usage: RD_ALIGNOFFSET <offset> [alignment] [FROM=<sta>] [TO=<sta>], e.g. RD_ALIGNOFFSET 5 Main St (right) or L5 (left).";
        let (tok, rest) = args.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((args, ""));
        let Some(d) = parse_side_offset(tok).filter(|v| *v != 0.0) else {
            return Err(usage.into());
        };
        let (opts, hex, rest) = split_args(rest);
        let (mut from, mut to) = (None, None);
        for (k, v) in &opts {
            match k.as_str() {
                "FROM" => from = Some(parse_station(v)?),
                "TO" => to = Some(parse_station(v)?),
                _ => return Err(format!("Unknown option '{k}' (FROM, TO). {usage}")),
            }
        }
        if rest.is_empty() && hex.is_none() {
            project::current(host)?;
            let args = [tok.to_owned(), opts_text(&opts)].join(" ").trim().to_owned();
            PickAlignment { command: "RD_ALIGNOFFSET", args }.start(host);
            return Ok(());
        }
        let name = match hex {
            Some(h) => picked_alignment(host, &h)?,
            None => rest,
        };
        let p = project::current(host)?;
        let data = named_alignment(&p, &name)?;
        let name = data.name.clone().unwrap_or(name);
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        // A station in a gap does not exist on the parent; the offset's
        // stationing would start there while its geometry starts at the
        // equation point.
        for (opt, s) in [("FROM", from), ("TO", to)] {
            let Some(s) = s else { continue };
            let Some(e) = a.equation_gap(s) else { continue };
            return Err(format!(
                "{opt} ({}) is in the gap of a station equation ({} to {}); change {opt}= (RD_ALIGNOFFSET) or the equation (RD_ALIGNSTATION)",
                draw::format_station(s, 2),
                draw::format_station(e.sta_back, 2),
                draw::format_station(e.sta_ahead, 2)
            ));
        }
        let range = match (from, to) {
            (None, None) => String::new(),
            _ => format!("_{:.0}-{:.0}", from.unwrap_or(a.sta_start), to.unwrap_or(a.sta_end())),
        };
        let new_name = format!("{name}_offset_{d}{range}");
        // Replacing an offset keeps its widenings.
        let widenings = p
            .alignment(&new_name)
            .ok()
            .and_then(|o| o.offset_of)
            .filter(|l| l.parent.eq_ignore_ascii_case(&name))
            .map(|l| l.widenings)
            .unwrap_or_default();
        let link = OffsetOf { parent: name.clone(), offset: d, start: from, end: to, widenings };
        let geom = build::offset_of(&a, &link).map_err(|e| format!("'{name}': {e}"))?;
        let new = AlignmentData {
            name: Some(new_name.clone()),
            desc: Some(format!("Offset {d} m from {name}")),
            sta_start: Some(from.unwrap_or(a.sta_start)),
            coord_geom: geom,
            offset_of: Some(link),
            ..Default::default()
        };
        let b = Alignment::new(&new).map_err(|e| e.to_string())?;
        let replaced = p.save_alignment(&new)?;
        host.push_undo(&undo_cmd("RD_ALIGNOFFSET"));
        draw_alignment(host, &new)?;
        if replaced {
            update_offsets(host, &p, &new_name);
        }
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: {} '{new_name}', {:.3} m {} of '{name}' ({:.3} m long).",
            if replaced { "replaced" } else { "created" },
            d.abs(),
            if d > 0.0 { "right" } else { "left" },
            b.length
        ));
        Ok(())
    }
}

/// The typed `RD_ALIGNOFFSET` line for an offset `d`, its FROM/TO options
/// `opts` and the parent `name`.
pub(super) fn offset_line(d: f64, opts: &str, name: &str) -> String {
    [format!("RD_ALIGNOFFSET {d}"), opts.to_owned(), name.to_owned()].iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

const SIDES: [&str; 2] = ["Right", "Left"];

/// The bare `RD_ALIGNOFFSET` dialog: parent, offset, side and an optional
/// station range. OK dispatches the typed form; with a blank offset it keeps
/// the values and picks the point the offset passes through itself, as the
/// typed form does ([`PickOffsetPoint`]), dispatching once at the end. Bad
/// values reopen the dialog with the error and the values as typed.
struct OffsetDialog {
    /// The alignments and their data, in Choice order: a blank offset picks
    /// the point against the chosen alignment here.
    aligns: Vec<(String, AlignmentData)>,
    /// The values shown: alignment index, offset, side index, FROM, TO.
    alignment: usize,
    offset: String,
    side: usize,
    from: String,
    to: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// After OK with a blank offset: the point the offset goes through.
    then: Option<PickOffsetPoint>,
}

/// What OK does with the submitted values.
enum OffsetOk {
    Dispatch(String),
    Pick(PickOffsetPoint),
}

impl OffsetDialog {
    fn new(aligns: Vec<(String, AlignmentData)>) -> Self {
        Self { aligns, alignment: 0, offset: String::new(), side: 0, from: String::new(), to: String::new(), error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Offset Alignment").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        d.with_control(DialogControl::InfoText {
            text: "Leave the offset blank to pick a point it goes through. Leave the two stations blank for the whole alignment.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.aligns.iter().map(|(n, _)| n.clone()).collect(), default_index: self.alignment })
        .with_control(text("offset", "Offset (m):", &self.offset))
        .with_control(DialogControl::Choice { id: "side".into(), label: "Side:".into(), options: SIDES.map(String::from).to_vec(), default_index: self.side })
        .with_control(text("from", "From station:", &self.from))
        .with_control(text("to", "To station:", &self.to))
        .submit_label("Create")
    }

    /// Keep the submitted values, then what OK does with them: dispatch the
    /// line now, or keep it for the point pick (blank offset).
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<OffsetOk, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        let choice = |id: &str| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        self.alignment = choice("alignment").filter(|i| *i < self.aligns.len()).unwrap_or(self.alignment);
        self.side = choice("side").filter(|i| *i < SIDES.len()).unwrap_or(self.side);
        (self.offset, self.from, self.to) = (text("offset"), text("from"), text("to"));
        let (name, data) = self.aligns.get(self.alignment).ok_or("no alignment chosen")?;
        // The name rides the line (and the pick's) as its trailing words.
        if let Some(e) = rest_name_refusal("alignment", name) {
            return Err(e);
        }
        let mut opts = Vec::new();
        // Refusals in the dialog's labels (hunt 4: `FROM: 'x'` named a key).
        for (k, label, v) in [("FROM", "From station", &self.from), ("TO", "To station", &self.to)] {
            if !v.is_empty() {
                parse_station(v).map_err(|e| format!("{label}: {e}"))?;
                opts.push((k.to_owned(), v.clone()));
            }
        }
        if let (Ok(f), Ok(t)) = (parse_station(&self.from), parse_station(&self.to)) {
            if f >= t {
                return Err(format!("From station {} must be before To station {}", self.from, self.to));
            }
        }
        let opts = opts_text(&opts);
        if self.offset.is_empty() {
            // The typed `RD_ALIGNOFFSET PICK <name>` runs the same pick; it is
            // taken here, in this dialog's interactive, because a Dispatch
            // may not lead into start_interactive.
            let a = Alignment::new(data).map_err(|e| e.to_string())?;
            return Ok(OffsetOk::Pick(PickOffsetPoint { name: name.clone(), a, opts }));
        }
        let d = self
            .offset
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
            .ok_or_else(|| format!("offset '{}' is not a distance greater than 0 (choose the side below it)", self.offset))?;
        Ok(OffsetOk::Dispatch(offset_line(if self.side == 1 { -d } else { d }, &opts, name)))
    }
}

impl InteractiveCommand for OffsetDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_ALIGNOFFSET  {e}. Fix the values:"),
            None => "RD_ALIGNOFFSET  Offset alignment:".into(),
        }
    }
    /// After OK with a blank offset, the click is the typed
    /// [`PickOffsetPoint`]'s; an unreadable point keeps waiting.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_point(pt);
                // The host's script ends here: a later click must not run
                // the same pick again.
                if matches!(step, CommandStep::Dispatch(_)) {
                    self.then = None;
                }
                step
            }
            None => CommandStep::NeedPoint,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.then.as_mut().map(|t| t.on_cursor_move(pt)).unwrap_or_default()
    }
    /// An Enter while the dialog is open keeps it; at the point pick it is
    /// the typed form's Enter (cancels); once answered it ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_enter();
                if matches!(step, CommandStep::Dispatch(_)) {
                    self.then = None;
                }
                step
            }
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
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
            Ok(OffsetOk::Pick(pick)) => {
                // Keep the values and pick the point here: a Dispatch may
                // not lead into start_interactive, or the host's Enter
                // cancels the pick.
                self.closed = true;
                self.error = None;
                self.then = Some(pick);
                CommandStep::NeedPoint
            }
            Ok(OffsetOk::Dispatch(line)) => {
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

/// An offset: `5` or `R5` right, `-5` or `L5` left.
pub(super) fn parse_side_offset(tok: &str) -> Option<f64> {
    let parse = |t: &str| t.parse::<f64>().ok().filter(|v| v.is_finite());
    match tok.chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('L') => parse(&tok[1..]).map(|v| -v),
        Some('R') => parse(&tok[1..]),
        _ => parse(tok),
    }
}

/// `RD_ALIGNWIDEN <offset alignment> FROM=<sta> TO=<sta> OFFSET=<m> [IN=20]
/// [OUT=20] [TYPE=LINEAR|SMOOTH]`: add a widening to an offset alignment
/// (Civil 3D's Add Widening). FROM and TO are the parent's stations of the
/// full width, OFFSET the total offset there (as the offset's, `L`/`R` or
/// a sign); IN and OUT the transitions before and after, a linear taper or
/// a smooth S-curve. `LIST` lists the widenings, `DEL=<n>|*` removes them.
/// The offset is rebuilt and redrawn, and its corridors follow.
pub fn align_widen(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let (opts, hex, rest) = split_args(args);
        if args.trim().is_empty() {
            if let Some(d) = WidenDialog::open(&project::current(host)?) {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        // An alignment may be called "Curb List": the whole rest naming one
        // is that name, not LIST on "Curb".
        let names: Vec<String> = if rest.is_empty() { Vec::new() } else { project::current(host).map(|p| p.alignments().into_iter().filter_map(|a| a.name).collect()).unwrap_or_default() };
        let (rest, list) = split_flag(&rest, "LIST", names.iter().map(String::as_str));
        let Some(name) = alignment_or_pick(host, "RD_ALIGNWIDEN", &opts, hex, rest)? else { return Ok(()) };
        let p = project::current(host)?;
        let mut data = named_alignment(&p, &name)?;
        let name = data.name.clone().unwrap_or(name);
        let Some(mut link) = data.offset_of.clone() else {
            return Err(format!("'{name}' is not an offset alignment; make one with RD_ALIGNOFFSET."));
        };
        let parent_data = p.alignment_stored(&link.parent)?;
        let pa = Alignment::new(&parent_data).map_err(|e| e.to_string())?;
        let st = |x: f64| draw::format_station(x, 2);
        let show_list = |host: &mut dyn HostApi, link: &OffsetOf| {
            if link.widenings.is_empty() {
                host.push_output(&format!("  {name}: no widenings"));
            }
            for (i, w) in link.widenings.iter().enumerate() {
                host.push_output(&format!("  {}: {}", i + 1, widening_text(w)));
            }
        };
        if list {
            if !opts.is_empty() {
                return Err("RD_ALIGNWIDEN <offset alignment> LIST takes no options".into());
            }
            host.push_output(&format!("  {name}: {:.3} m from '{}'", link.offset, link.parent));
            show_list(host, &link);
            return Ok(());
        }
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.as_str());
        for (k, _) in &opts {
            if !["FROM", "TO", "OFFSET", "IN", "OUT", "TYPE", "DEL"].contains(&k.as_str()) {
                return Err(format!("Unknown option '{k}' (FROM, TO, OFFSET, IN, OUT, TYPE, DEL, or LIST)"));
            }
        }
        let what = if let Some(del) = get("DEL") {
            if opts.len() > 1 {
                return Err("DEL= goes on its own".into());
            }
            if del == "*" {
                let n = link.widenings.len();
                link.widenings.clear();
                format!("removed {}", plural(n, "widening"))
            } else {
                let n: usize = del.parse().ok().filter(|n| (1..=link.widenings.len()).contains(n)).ok_or_else(|| format!("DEL={del}: '{name}' has {}", plural(link.widenings.len(), "widening")))?;
                link.widenings.remove(n - 1);
                format!("removed widening {n}")
            }
        } else {
            let w = parse_widening(get, link.offset)?;
            // The parent's gap is not a place for a widening's end.
            for (opt, s) in [("FROM", w.start), ("TO", w.end)] {
                let Some(e) = pa.equation_gap(s) else { continue };
                return Err(format!(
                    "{opt} ({}) is in the gap of a station equation on '{}' ({} to {}); change {opt}= (RD_ALIGNWIDEN) or the equation (RD_ALIGNSTATION)",
                    st(s),
                    link.parent,
                    st(e.sta_back),
                    st(e.sta_ahead)
                ));
            }
            let text = format!("added a widening {} – {} at {:.3} m", st(w.start), st(w.end), w.offset);
            add_widening(&mut link, w);
            text
        };
        let geom = build::offset_of(&pa, &link).map_err(|e| format!("'{name}': {e}. Nothing changed."))?;
        data = AlignmentData { length: None, sta_start: Some(link.start.unwrap_or(pa.sta_start)), coord_geom: geom, offset_of: Some(link.clone()), ..data };
        let b = Alignment::new(&data).map_err(|e| e.to_string())?;
        p.save_alignment(&data)?;
        host.push_undo(&undo_cmd("RD_ALIGNWIDEN"));
        draw_alignment(host, &data)?;
        update_offsets(host, &p, &name);
        host.bump_geometry();
        host.set_dirty();
        show_list(host, &link);
        host.push_info(&format!("Civil-OCS: '{name}': {what}; rebuilt ({:.3} m long).", b.length));
        Ok(())
    });
}

/// A widening from RD_ALIGNWIDEN's FROM, TO, OFFSET, IN, OUT and TYPE
/// options (`get`), for an offset alignment `side` m from its parent.
fn parse_widening<'a>(get: impl Fn(&str) -> Option<&'a str>, side: f64) -> Result<civil_engine::alignment::Widening, String> {
    use civil_engine::alignment::{Transition, TransitionKind, Widening};
    let need = |k: &str| get(k).ok_or_else(|| format!("RD_ALIGNWIDEN needs {k}= (FROM, TO and OFFSET; IN, OUT, TYPE optional)"));
    let len = |k: &str| -> Result<f64, String> {
        get(k).map_or(Ok(20.0), |v| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{k}={v}: needs a length of 0 or more")))
    };
    let kind = match get("TYPE").map(str::to_ascii_uppercase).as_deref() {
        None | Some("LINEAR") => TransitionKind::Linear,
        Some("SMOOTH") => TransitionKind::SCurve,
        Some(t) => return Err(format!("TYPE={t}: LINEAR or SMOOTH")),
    };
    let off = parse_side_offset(need("OFFSET")?).ok_or_else(|| format!("OFFSET={}: needs a number (L/R or a sign)", get("OFFSET").unwrap_or("")))?;
    if off * side <= 0.0 {
        return Err(format!("OFFSET={off}: the widening must be on the same side as the offset ({side:.3} m)"));
    }
    Ok(Widening {
        start: parse_station(need("FROM")?)?,
        end: parse_station(need("TO")?)?,
        offset: off,
        entry: Transition { length: len("IN")?, kind },
        exit: Transition { length: len("OUT")?, kind },
    })
}

/// Add `w` to the offset's widenings, kept in station order.
fn add_widening(link: &mut OffsetOf, w: civil_engine::alignment::Widening) {
    link.widenings.push(w);
    link.widenings.sort_by(|a, b| a.start.total_cmp(&b.start));
}

/// One widening as RD_ALIGNWIDEN LIST shows it.
fn widening_text(w: &civil_engine::alignment::Widening) -> String {
    use civil_engine::alignment::TransitionKind;
    let st = |x: f64| draw::format_station(x, 2);
    let kind = |k: TransitionKind| if k == TransitionKind::Linear { "linear" } else { "smooth" };
    format!("{} – {} at {:.3} m, in {:.3} m {}, out {:.3} m {}", st(w.start), st(w.end), w.offset, w.entry.length, kind(w.entry.kind), w.exit.length, kind(w.exit.kind))
}

const WIDEN_TYPES: [&str; 2] = ["Linear", "Smooth"];

/// An offset alignment the RD_ALIGNWIDEN dialog offers.
struct WidenTarget {
    name: String,
    link: OffsetOf,
    /// Its parent, to check the widening as the typed form will; none when
    /// it doesn't load (the typed form then reports why).
    parent: Option<Alignment>,
}

/// The bare `RD_ALIGNWIDEN` dialog: offset alignment, FROM, TO, OFFSET, IN,
/// OUT and TYPE. A choice can't refill the dialog, so the text lists every
/// offset's existing widenings. OK dispatches the typed form; bad values,
/// the wrong side, an overlap or a widening off the offset (checked as the
/// typed form will) reopen it with the error and the values as typed.
struct WidenDialog {
    targets: Vec<WidenTarget>,
    /// The values shown: target index, FROM, TO, OFFSET, IN, OUT, type index.
    target: usize,
    from: String,
    to: String,
    offset: String,
    entry: String,
    exit: String,
    kind: usize,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

/// Offsets listed in the dialog's text; the rest are counted.
const WIDEN_LISTED: usize = 8;

impl WidenDialog {
    /// The dialog over the project's offset alignments; none without any.
    fn open(p: &project::Project) -> Option<Self> {
        let targets: Vec<WidenTarget> = p
            .alignments()
            .into_iter()
            .filter_map(|d| {
                let link = d.offset_of?;
                let parent = p.alignment_stored(&link.parent).ok().and_then(|pd| Alignment::new(&pd).ok());
                Some(WidenTarget { name: d.name?, link, parent })
            })
            .collect();
        (!targets.is_empty()).then(|| Self::new(targets))
    }

    fn new(targets: Vec<WidenTarget>) -> Self {
        let e = String::new;
        Self { targets, target: 0, from: e(), to: e(), offset: e(), entry: "20".into(), exit: "20".into(), kind: 0, error: None, closed: false }
    }

    /// Each offset's side and widenings, for the dialog's text.
    fn existing(&self) -> Vec<String> {
        let mut lines: Vec<String> = self
            .targets
            .iter()
            .take(WIDEN_LISTED)
            .map(|t| {
                let side = format!("{} {:.3} m", if t.link.offset < 0.0 { "L" } else { "R" }, t.link.offset.abs());
                if t.link.widenings.is_empty() {
                    format!("{} ({side}): no widenings", t.name)
                } else {
                    let ws: Vec<String> = t.link.widenings.iter().enumerate().map(|(i, w)| format!("{}) {}", i + 1, widening_text(w))).collect();
                    format!("{} ({side}): {}", t.name, ws.join("; "))
                }
            })
            .collect();
        if self.targets.len() > WIDEN_LISTED {
            lines.push(format!("and {} more (RD_ALIGNWIDEN <name> LIST)", self.targets.len() - WIDEN_LISTED));
        }
        lines
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Widening").width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not added: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        d = d.with_control(DialogControl::InfoText {
            text: "Between the two stations (the parent's stations of the full width) the offset is the total offset, on the offset's own side \
                   (L/R or a sign). Transition in and Transition out are the lengths before and after."
                .into(),
            align_h: None,
        });
        for line in self.existing() {
            d = d.with_control(DialogControl::InfoText { text: line, align_h: None });
        }
        d.with_control(DialogControl::Choice { id: "alignment".into(), label: "Offset alignment:".into(), options: self.targets.iter().map(|t| t.name.clone()).collect(), default_index: self.target })
        .with_control(text("from", "From station:", &self.from))
        .with_control(text("to", "To station:", &self.to))
        .with_control(text("offset", "Total offset (m):", &self.offset))
        .with_control(text("in", "Transition in (m):", &self.entry))
        .with_control(text("out", "Transition out (m):", &self.exit))
        .with_control(DialogControl::Choice { id: "type".into(), label: "Transition:".into(), options: WIDEN_TYPES.map(String::from).to_vec(), default_index: self.kind })
        .submit_label("Add")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // No spaces inside a value: `L 5` is `L5`.
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.split_whitespace().collect::<String>(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        let choice = |id: &str| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        self.target = choice("alignment").filter(|i| *i < self.targets.len()).unwrap_or(self.target);
        self.kind = choice("type").filter(|i| *i < WIDEN_TYPES.len()).unwrap_or(self.kind);
        (self.from, self.to, self.offset, self.entry, self.exit) = (text("from"), text("to"), text("offset"), text("in"), text("out"));
        let t = &self.targets[self.target];
        // The line carries the target as its trailing words.
        if let Some(e) = rest_name_refusal("alignment", &t.name) {
            return Err(e);
        }
        for (v, label) in [(&self.from, "the From station"), (&self.to, "the To station"), (&self.offset, "the total offset")] {
            if v.is_empty() {
                return Err(format!("give {label}"));
            }
        }
        let mut opts = vec![("FROM", self.from.as_str()), ("TO", self.to.as_str()), ("OFFSET", self.offset.as_str())];
        // Blank transitions are the typed form's default.
        for (k, v) in [("IN", &self.entry), ("OUT", &self.exit)] {
            if !v.is_empty() {
                opts.push((k, v));
            }
        }
        opts.push(("TYPE", if self.kind == 1 { "SMOOTH" } else { "LINEAR" }));
        // In the dialog's labels (hunt 4: `OFFSET=abc`, `FROM 100 must be before TO 50`).
        const WORDS: &[(&str, &str)] = &[("FROM", "From station"), ("TO", "To station"), ("OFFSET", "Total offset"), ("IN", "Transition in"), ("OUT", "Transition out"), ("TYPE", "Transition")];
        let w = parse_widening(|k| opts.iter().find(|(o, _)| *o == k).map(|(_, v)| *v), t.link.offset).map_err(|e| plain_words(&e, WORDS))?;
        if w.start >= w.end {
            return Err(format!("From station {} must be before To station {}", self.from, self.to));
        }
        if let Some(pa) = &t.parent {
            let mut link = t.link.clone();
            add_widening(&mut link, w);
            build::offset_of(pa, &link).map_err(|e| e.to_string())?;
        }
        let opts: Vec<String> = opts.iter().map(|(k, v)| format!("{k}={v}")).collect();
        Ok(format!("RD_ALIGNWIDEN {} {}", opts.join(" "), t.name))
    }
}

impl InteractiveCommand for WidenDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNWIDEN  {e}. Fix the values:"),
            None => "RD_ALIGNWIDEN  Add widening:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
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

/// `RD_ALIGNLABELS [ALIGN=<alignment>] [MAJOR=<m>] [MINOR=<m>] [TEXT=<height>]
/// [TICK=<length>] [SEGMENTS=on|off] [STATIONS=on|off] [GEOM=on|off]
/// [EQ=on|off] [PI=on|off] [PILABELS=on|off] [DEFAULT]`: the project's
/// alignment label set, like Civil 3D's; with `ALIGN=`, one alignment's own
/// set, whose unset options follow the project's. `MINOR=0` drops minor
/// ticks; `TICK` sets the major tick (minor ticks are half). Alignments drawn
/// in this drawing are redrawn. `LIST` lists the set; for `ALIGN=`, each
/// value with where it comes from. `ALIGN=<a> DEFAULT` removes the
/// alignment's own set. Bare, with a project open, opens a dialog filled from
/// the set that dispatches the changes.
pub fn align_labels(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        align_labels_in(host, &p, args)
    });
}

/// [`align_labels`] on a project already found: the typed form, or the bare
/// dialog.
fn align_labels_in(host: &mut dyn HostApi, p: &Project, args: &str) -> Result<(), String> {
    let (align, rest) = split_align_arg(args)?;
    let Some(align) = align else {
        let mut set = p.label_set_unscaled();
        if rest.trim().is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(LabelsDialog::from_project(p))));
            return Ok(());
        }
        let before = set.clone();
        apply_label_args(&mut set, &rest)?;
        // No TEXT= of its own: the height is the project's paper height ×
        // scale, so `DEFAULT` goes back to following it.
        if !set.text_height_set {
            set.text_height = p.text_height();
        }
        let onoff = |b: bool| if b { "on" } else { "off" };
        host.push_output(&format!(
            "  Labels for '{}': MAJOR={} MINOR={} TEXT={} TICK={} STATIONS={} GEOM={} EQ={} PI={} PILABELS={} SEGMENTS={} SUPER={} LINECOLOR={} CURVECOLOR={} SPIRALCOLOR={} ARROWS={} STAFORMAT={}",
            p.name,
            set.major_station,
            set.minor_station,
            set.text_height,
            set.major_tick,
            onoff(set.stations),
            onoff(set.geometry_points),
            onoff(set.station_equations),
            onoff(set.pi_lines),
            onoff(set.pi_labels),
            onoff(set.segments),
            onoff(set.superelevation),
            draw::color_text(set.line_color),
            draw::color_text(set.curve_color),
            draw::color_text(set.spiral_color),
            onoff(set.arrows),
            set.station_format
        ));
        if set == before {
            return Ok(());
        }
        p.save_label_set(&set)?;
        let drawn = draw::drawn_alignments(host);
        host.push_undo(&undo_cmd("RD_ALIGNLABELS"));
        let mut redrawn = 0;
        // All drawn alignments redraw in one shared label space, so their
        // labels thin against each other (parents first, so a parent's win
        // over its offsets'). One that can't be drawn (a saved set of its
        // own with an increment too small for its length) is reported; the
        // rest still redraw.
        let mut list = Vec::new();
        for name in &drawn {
            match p.alignment(name) {
                Ok(d) => list.push(d),
                Err(e) => host.push_output(&format!("  {e}")),
            }
        }
        for (name, result) in draw_alignments_with(host, Some(p), &list) {
            match result {
                Ok(()) => redrawn += 1,
                Err(e) => host.push_output(&format!("  Alignment '{name}' not redrawn: {e}")),
            }
        }
        // The views read the set too (text height, major station).
        let all: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        let (pv, sv) = redraw_label_views(host, p, &all);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: label set saved; redrew {}{}.", plural(redrawn, "alignment"), views_note(pv, sv)));
        return Ok(());
    };
    // One alignment's own set: the options given become its overrides,
    // the rest (and everything else) follows the project set.
    let data = named_alignment(p, &align)?;
    let name = data.name.clone().unwrap_or(align);
    let base = p.label_set_unscaled();
    let before = p.label_overrides(&name);
    if rest.split_whitespace().all(|t| t.eq_ignore_ascii_case("LIST")) {
        push_alignment_labels(host, &name, &before, &base);
        return Ok(());
    }
    let mut after = before.clone();
    apply_override_args(&mut after, &base, &rest)?;
    if after != before {
        // Build with the set the options resolve to before saving, so one
        // the alignment can't draw (an increment that would make more than a
        // million stations) is refused and the saved set keeps working,
        // whether or not the alignment is drawn here.
        alignment_drawing_with_set(Some(p), &data, &after.apply(&base))
            .map_err(|e| format!("The label set for '{name}' can't be drawn; nothing saved: {e}"))?;
    }
    push_alignment_labels(host, &name, &after, &base);
    if after == before {
        return Ok(());
    }
    p.save_label_overrides(&name, &after)?;
    let plan_drawn = draw::drawn_alignments(host).iter().any(|n| n.eq_ignore_ascii_case(&name));
    // One undo group for the plan and its views, only if something is drawn.
    let names = std::slice::from_ref(&name);
    let anything = plan_drawn || label_views_drawn(host, p, names);
    if anything {
        host.push_undo(&undo_cmd("RD_ALIGNLABELS"));
    }
    if plan_drawn {
        // Its drawn offsets redraw with it, so its own labels (the parent's)
        // win over theirs where the two clash.
        let list = with_drawn_offsets(host, p, vec![data.clone()]);
        for (redrawn, result) in draw_alignments_with(host, Some(p), &list) {
            result.map_err(|e| format!("'{redrawn}' not redrawn: {e}"))?;
        }
    }
    let (pv, sv) = redraw_label_views(host, p, names);
    if anything {
        host.bump_geometry();
        host.set_dirty();
    }
    let views = views_note(pv, sv);
    if plan_drawn {
        host.push_info(&format!("Civil-OCS: label set saved for '{name}'; redrew it{views}."));
    } else if pv + sv > 0 {
        host.push_info(&format!("Civil-OCS: label set saved for '{name}'; it is not drawn here{views}."));
    } else {
        host.push_info(&format!("Civil-OCS: label set saved for '{name}'; it is not drawn here."));
    }
    Ok(())
}

/// Whether any profile view or section group of `names` is drawn here.
pub(super) fn label_views_drawn(host: &dyn HostApi, p: &Project, names: &[String]) -> bool {
    use crate::sview::SECTION_LAYERS;
    super::profile::any_drawn_views(host, p, names)
        || names.iter().any(|n| {
            p.sample_groups(n).iter().any(|g| {
                draw::count_tagged(host, &SECTION_LAYERS, &Tag::sample_lines(&g.alignment, &g.name)) > 0
                    || draw::count_tagged(host, &SECTION_LAYERS, &Tag::section_views(&g.alignment, &g.name)) > 0
            })
        })
}

/// Redraw the profile views and section views already drawn here of the
/// alignments `names` (a label set sizes their text). A view not drawn is
/// left undrawn. Returns (profile views, section view groups) redrawn.
pub(super) fn redraw_label_views(host: &mut dyn HostApi, p: &Project, names: &[String]) -> (usize, usize) {
    let pv = super::profile::redraw_drawn_views(host, p, names);
    let mut sv = 0;
    for name in names {
        let Ok(a) = Alignment::new(&match p.alignment(name) { Ok(d) => d, Err(_) => continue }) else { continue };
        for g in p.sample_groups(name) {
            let plan = draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::sample_lines(&g.alignment, &g.name)) > 0;
            let views = draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&g.alignment, &g.name)) > 0;
            if !plan && !views {
                continue;
            }
            match super::corridor::redraw_group(host, p, &a, &g, plan, views) {
                Ok(()) => sv += 1,
                Err(e) => host.push_output(&format!("  Sections of '{}/{}' not redrawn: {e}", g.alignment, g.name)),
            }
        }
    }
    (pv, sv)
}

/// " and N profile views and M section view groups", or nothing.
fn views_note(pv: usize, sv: usize) -> String {
    match (pv, sv) {
        (0, 0) => String::new(),
        (p, 0) => format!(" and {}", plural(p, "profile view")),
        (0, s) => format!(" and {}", plural(s, "section view group")),
        (p, s) => format!(" and {} and {}", plural(p, "profile view"), plural(s, "section view group")),
    }
}

/// Split `ALIGN=<alignment>` out of RD_ALIGNLABELS's arguments; the rest is
/// the options for that set.
fn split_align_arg(args: &str) -> Result<(Option<String>, String), String> {
    let (mut align, mut rest) = (None, Vec::new());
    for tok in args.split_whitespace() {
        match tok.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case("ALIGN")) {
            Some((_, "")) => return Err("ALIGN= needs an alignment name".into()),
            Some((_, _)) if align.is_some() => return Err("ALIGN= can only be given once".into()),
            Some((_, v)) => align = Some(v.to_owned()),
            None => rest.push(tok),
        }
    }
    Ok((align, rest.join(" ")))
}

/// `ALIGN=<alignment>` LIST: each value and where it comes from (the
/// alignment's own set or the project's).
fn push_alignment_labels(host: &mut dyn HostApi, name: &str, own: &draw::LabelOverrides, base: &draw::LabelSet) {
    host.push_output(&alignment_labels_line(name, own, base));
}

fn alignment_labels_line(name: &str, own: &draw::LabelOverrides, base: &draw::LabelSet) -> String {
    let set = own.apply(base);
    let onoff = |b: bool| if b { "on" } else { "off" };
    let from = |is: bool| if is { "alignment" } else { "project" };
    format!(
        "  Labels for '{}' ({} of its own): MAJOR={} ({}) MINOR={} ({}) TEXT={} ({}) TICK={} ({}) STATIONS={} ({}) GEOM={} ({}) EQ={} ({}) PI={} ({}) PILABELS={} ({}) SEGMENTS={} ({}) SUPER={} ({}) LINECOLOR={} ({}) CURVECOLOR={} ({}) SPIRALCOLOR={} ({}) ARROWS={} ({}) STAFORMAT={} ({})",
        name,
        plural(own.count(), "option"),
        set.major_station, from(own.major_station.is_some()),
        set.minor_station, from(own.minor_station.is_some()),
        set.text_height, from(own.text_height.is_some()),
        set.major_tick, from(own.major_tick.is_some()),
        onoff(set.stations), from(own.stations.is_some()),
        onoff(set.geometry_points), from(own.geometry_points.is_some()),
        onoff(set.station_equations), from(own.station_equations.is_some()),
        onoff(set.pi_lines), from(own.pi_lines.is_some()),
        onoff(set.pi_labels), from(own.pi_labels.is_some()),
        onoff(set.segments), from(own.segments.is_some()),
        onoff(set.superelevation), from(own.superelevation.is_some()),
        draw::color_text(set.line_color), from(own.line_color.is_some()),
        draw::color_text(set.curve_color), from(own.curve_color.is_some()),
        draw::color_text(set.spiral_color), from(own.spiral_color.is_some()),
        onoff(set.arrows), from(own.arrows.is_some()),
        set.station_format, from(own.station_format.is_some())
    )
}

/// One RD_ALIGNLABELS option, parsed.
enum LabelOpt {
    /// A number, with the option's key (MAJOR, MINOR, TEXT, TICK).
    Number(&'static str, f64),
    /// A colour (1-255, 256 = by layer), with its key.
    Color(&'static str, i16),
    /// An on/off option, with its key.
    Flag(&'static str, bool),
    /// `STAFORMAT=`.
    Format(draw::StationFormat),
    Default,
    List,
}

/// What a colour option takes, for its refusal and the dialog's hint.
const COLOR_HINT: &str = "1 red, 2 yellow, 3 green, 4 cyan, 5 blue, 6 magenta, 7 white, any number to 255, or 256 (bylayer) for by layer";

/// RD_ALIGNLABELS's options, checked for their names and values. `ALIGN=`
/// is taken out first (see [`split_align_arg`]).
fn parse_label_opts(args: &str) -> Result<Vec<LabelOpt>, String> {
    let keys = || -> Vec<&'static str> {
        LABEL_NUMBERS.iter().map(|(k, ..)| *k).chain(LABEL_COLORS.iter().map(|(k, ..)| *k)).chain(std::iter::once(STAFORMAT)).chain(LABEL_FLAGS.iter().map(|(k, ..)| *k)).collect()
    };
    let mut out = Vec::new();
    for tok in args.split_whitespace() {
        if tok.eq_ignore_ascii_case("DEFAULT") {
            out.push(LabelOpt::Default);
            continue;
        }
        if tok.eq_ignore_ascii_case("LIST") {
            out.push(LabelOpt::List);
            continue;
        }
        let (k, v) = tok.split_once('=').ok_or_else(|| format!("'{tok}': write KEY=value (ALIGN, {}, DEFAULT, LIST)", keys().join(", ")))?;
        let num = |min: f64| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= min).ok_or_else(|| format!("{tok}: needs a number of at least {min}"));
        let flag = || match v.to_ascii_lowercase().as_str() {
            "on" | "yes" | "1" | "true" => Ok(true),
            "off" | "no" | "0" | "false" => Ok(false),
            _ => Err(format!("{tok}: use on or off")),
        };
        if let Some((key, _, min, _)) = LABEL_NUMBERS.iter().find(|(key, ..)| key.eq_ignore_ascii_case(k)) {
            out.push(LabelOpt::Number(key, num(*min)?));
        } else if let Some((key, ..)) = LABEL_COLORS.iter().find(|(key, ..)| key.eq_ignore_ascii_case(k)) {
            let c = draw::parse_color(v).ok_or_else(|| format!("{tok}: a colour is a name or a number: {COLOR_HINT}"))?;
            out.push(LabelOpt::Color(key, c));
        } else if k.eq_ignore_ascii_case(STAFORMAT) {
            out.push(LabelOpt::Format(draw::StationFormat::parse(v).map_err(|e| format!("{STAFORMAT}: {e}"))?));
        } else if let Some((key, _, _)) = LABEL_FLAGS.iter().find(|(key, ..)| key.eq_ignore_ascii_case(k)) {
            out.push(LabelOpt::Flag(key, flag()?));
        } else {
            return Err(format!("Unknown option '{k}' (ALIGN, {}, DEFAULT, LIST)", keys().join(", ")));
        }
    }
    Ok(out)
}

/// Apply RD_ALIGNLABELS's options to `set`, then check it.
fn apply_label_args(set: &mut draw::LabelSet, args: &str) -> Result<(), String> {
    for opt in parse_label_opts(args)? {
        match opt {
            LabelOpt::Default => *set = draw::LabelSet::default(),
            LabelOpt::Number("MAJOR", v) => set.major_station = v,
            LabelOpt::Number("MINOR", v) => set.minor_station = v,
            LabelOpt::Number("TEXT", v) => {
                set.text_height = v;
                set.text_height_set = true;
            }
            LabelOpt::Number("TICK", v) => {
                set.major_tick = v;
                set.minor_tick = v / 2.0;
            }
            LabelOpt::Number(key, _) => unreachable!("unknown number option {key}"),
            LabelOpt::Color("LINECOLOR", c) => set.line_color = c,
            LabelOpt::Color("CURVECOLOR", c) => set.curve_color = c,
            LabelOpt::Color("SPIRALCOLOR", c) => set.spiral_color = c,
            LabelOpt::Color(key, _) => unreachable!("unknown colour option {key}"),
            LabelOpt::Format(f) => set.station_format = f,
            LabelOpt::Flag("ARROWS", b) => set.arrows = b,
            LabelOpt::Flag("STATIONS", b) => set.stations = b,
            LabelOpt::Flag("GEOM", b) => set.geometry_points = b,
            LabelOpt::Flag("EQ", b) => set.station_equations = b,
            LabelOpt::Flag("PI", b) => set.pi_lines = b,
            LabelOpt::Flag("PILABELS", b) => set.pi_labels = b,
            LabelOpt::Flag("SEGMENTS", b) => set.segments = b,
            LabelOpt::Flag("SUPER", b) => set.superelevation = b,
            LabelOpt::Flag(key, _) => unreachable!("unknown flag option {key}"),
            LabelOpt::List => {}
        }
    }
    check_label_set(set)
}

/// Apply RD_ALIGNLABELS's options to an alignment's overrides on top of the
/// project's `base`, then check the set they resolve to. `DEFAULT` removes
/// every override, so the alignment follows the project set again.
fn apply_override_args(o: &mut draw::LabelOverrides, base: &draw::LabelSet, args: &str) -> Result<(), String> {
    for opt in parse_label_opts(args)? {
        match opt {
            LabelOpt::Default => *o = draw::LabelOverrides::default(),
            LabelOpt::Number("MAJOR", v) => o.major_station = Some(v),
            LabelOpt::Number("MINOR", v) => o.minor_station = Some(v),
            LabelOpt::Number("TEXT", v) => o.text_height = Some(v),
            LabelOpt::Number("TICK", v) => {
                o.major_tick = Some(v);
                o.minor_tick = Some(v / 2.0);
            }
            LabelOpt::Number(key, _) => unreachable!("unknown number option {key}"),
            LabelOpt::Color("LINECOLOR", c) => o.line_color = Some(c),
            LabelOpt::Color("CURVECOLOR", c) => o.curve_color = Some(c),
            LabelOpt::Color("SPIRALCOLOR", c) => o.spiral_color = Some(c),
            LabelOpt::Color(key, _) => unreachable!("unknown colour option {key}"),
            LabelOpt::Format(f) => o.station_format = Some(f),
            LabelOpt::Flag("ARROWS", b) => o.arrows = Some(b),
            LabelOpt::Flag("STATIONS", b) => o.stations = Some(b),
            LabelOpt::Flag("GEOM", b) => o.geometry_points = Some(b),
            LabelOpt::Flag("EQ", b) => o.station_equations = Some(b),
            LabelOpt::Flag("PI", b) => o.pi_lines = Some(b),
            LabelOpt::Flag("PILABELS", b) => o.pi_labels = Some(b),
            LabelOpt::Flag("SEGMENTS", b) => o.segments = Some(b),
            LabelOpt::Flag("SUPER", b) => o.superelevation = Some(b),
            LabelOpt::Flag(key, _) => unreachable!("unknown flag option {key}"),
            LabelOpt::List => {}
        }
    }
    check_label_set(&o.apply(base))
}

/// A major spacing that isn't a whole multiple of the minor one (when there
/// are minor ticks) would leave a minor tick on a major one.
fn check_label_set(set: &draw::LabelSet) -> Result<(), String> {
    for (key, _, get) in LABEL_COLORS {
        if !(1..=256).contains(&get(set)) {
            return Err(format!("{key} must be a colour number from 1 to 255, or 256 for by layer."));
        }
    }
    if set.minor_station > 0.0 && !draw::is_whole_multiple(set.major_station, set.minor_station) {
        return Err(format!("The major station spacing ({}) must be a multiple of the minor one ({}).", set.major_station, set.minor_station));
    }
    Ok(())
}

/// RD_ALIGNLABELS's numbers: key, dialog label, smallest value, and the
/// field of the label set.
type LabelNumber = (&'static str, &'static str, f64, fn(&draw::LabelSet) -> f64);
const LABEL_NUMBERS: [LabelNumber; 4] = [
    ("MAJOR", "Major stations every (m):", 0.001, |s| s.major_station),
    ("MINOR", "Minor stations every (m, 0 = none):", 0.0, |s| s.minor_station),
    ("TEXT", "Text height:", 0.001, |s| s.text_height),
    ("TICK", "Major tick length (minor is half):", 0.0, |s| s.major_tick),
];

/// RD_ALIGNLABELS's colours: key, dialog label, field of the label set.
type LabelColor = (&'static str, &'static str, fn(&draw::LabelSet) -> i16);
const LABEL_COLORS: [LabelColor; 3] = [
    ("LINECOLOR", "Tangent colour:", |s| s.line_color),
    ("CURVECOLOR", "Curve colour:", |s| s.curve_color),
    ("SPIRALCOLOR", "Spiral colour:", |s| s.spiral_color),
];

/// The station format option.
const STAFORMAT: &str = "STAFORMAT";
const STAFORMAT_LABEL: &str = "Station format (0+000.00, 0+000, 00+00.00, 0.00):";

/// The dialog's colour list: the named colours, by layer, then "Other
/// number…" (index [`COLOR_OTHER`]), which shows a number field.
const COLOR_CHOICES: [&str; 9] = ["Red (1)", "Yellow (2)", "Green (3)", "Cyan (4)", "Blue (5)", "Magenta (6)", "White (7)", "By layer (256)", "Other number…"];
const COLOR_OTHER: usize = 8;

/// The list entry of a colour: its named entry, or "Other number…".
fn color_choice(c: i16) -> usize {
    draw::COLOR_NAMES.iter().position(|(_, n)| *n == c).unwrap_or(COLOR_OTHER)
}

/// RD_ALIGNLABELS's on/off options: key, dialog label, field.
type LabelFlag = (&'static str, &'static str, fn(&draw::LabelSet) -> bool);
const LABEL_FLAGS: [LabelFlag; 8] = [
    ("STATIONS", "Station labels", |s| s.stations),
    ("GEOM", "Geometry points (TS, SC, PC…)", |s| s.geometry_points),
    ("EQ", "Station equations", |s| s.station_equations),
    ("PI", "PI tangent lines", |s| s.pi_lines),
    ("PILABELS", "PI labels", |s| s.pi_labels),
    ("SEGMENTS", "Segment labels", |s| s.segments),
    ("SUPER", "Superelevation critical stations", |s| s.superelevation),
    ("ARROWS", "Direction arrows along the alignment", |s| s.arrows),
];

/// One alignment's own label set, as the dialog offers it.
struct LabelTarget {
    name: String,
    /// The name as the typed line writes it (spaces as `_`); None when that
    /// would read as another alignment.
    token: Option<String>,
    /// The set the alignment draws with (its own options on the project's).
    set: draw::LabelSet,
    overrides: draw::LabelOverrides,
}

/// The bare `RD_ALIGNLABELS` dialog: the label set's numbers and on/off
/// options, filled from the set, "Reset to defaults", and (when the project
/// has alignments) a choice of the project's set or one alignment's own. OK
/// dispatches only what changed (DEFAULT first, then the changes on top of
/// it); nothing changed dispatches `LIST`. Choosing another set first
/// refills the fields from it, as the host can't refresh them itself. Bad
/// values reopen it with the error and the values as given.
struct LabelsDialog {
    /// The project's set: choice 0.
    project: draw::LabelSet,
    /// Each alignment, in name order: choice 1 and up.
    alignments: Vec<LabelTarget>,
    /// The set the fields show (0 = the project's).
    shown: usize,
    /// The set as shown: what "changed" is measured against.
    set: draw::LabelSet,
    /// The numbers as typed, kept on a refusal (parsed when OK is checked).
    numbers: [String; 4],
    /// Each colour's list entry ([`COLOR_CHOICES`]).
    colors: [usize; 3],
    /// Each colour's number as typed, shown (and read) only while its list
    /// entry is "Other number…".
    color_numbers: [String; 3],
    /// The station format pattern as typed.
    staformat: String,
    flags: [bool; 8],
    default: bool,
    error: Option<String>,
    closed: bool,
}

impl LabelsDialog {
    /// The project's set alone, with no alignments offered.
    #[cfg(test)]
    fn new(set: draw::LabelSet) -> Self {
        Self::at(set, Vec::new(), 0)
    }

    /// The project set plus each alignment's own set.
    fn from_project(p: &Project) -> Self {
        let project = p.label_set_unscaled();
        let alignments = p
            .alignments()
            .into_iter()
            .filter_map(|a| {
                let name = a.name?;
                let overrides = p.label_overrides(&name);
                let set = overrides.apply(&project);
                let token = carried_token(&name).filter(|t| p.alignment(t).ok().and_then(|d| d.name).is_some_and(|n| n.eq_ignore_ascii_case(&name)));
                Some(LabelTarget { name, token, set, overrides })
            })
            .collect::<Vec<LabelTarget>>();
        // An alignment selected in the drawing: its own label set is the
        // one shown (batch 5). A road only reached through its corridor or
        // profile view does not count: the labels are the alignment's.
        let selection = super::dialog_rules::selection();
        let shown = selection.alignment.filter(|_| selection.alignment_pick.is_some()).and_then(|a| alignments.iter().position(|t| t.name.eq_ignore_ascii_case(&a))).map_or(0, |i| i + 1);
        Self::at(project, alignments, shown)
    }

    /// The dialog on `shown`: the project's set when 0, else that alignment's.
    fn at(project: draw::LabelSet, alignments: Vec<LabelTarget>, shown: usize) -> Self {
        let set = if shown == 0 { project.clone() } else { alignments[shown - 1].set.clone() };
        let numbers = LABEL_NUMBERS.map(|(_, _, _, get)| get(&set).to_string());
        let colors = LABEL_COLORS.map(|(_, _, get)| color_choice(get(&set)));
        let color_numbers = LABEL_COLORS.map(|(_, _, get)| get(&set).to_string());
        let staformat = set.station_format.pattern();
        let flags = LABEL_FLAGS.map(|(_, _, get)| get(&set));
        Self { project, alignments, shown, set, numbers, colors, color_numbers, staformat, flags, default: false, error: None, closed: false }
    }

    /// Fill the fields from another set, dropping anything typed.
    fn refill(&mut self, shown: usize) {
        self.shown = shown;
        self.set = if shown == 0 { self.project.clone() } else { self.alignments[shown - 1].set.clone() };
        self.numbers = LABEL_NUMBERS.map(|(_, _, _, get)| get(&self.set).to_string());
        self.colors = LABEL_COLORS.map(|(_, _, get)| color_choice(get(&self.set)));
        self.color_numbers = LABEL_COLORS.map(|(_, _, get)| get(&self.set).to_string());
        self.staformat = self.set.station_format.pattern();
        self.flags = LABEL_FLAGS.map(|(_, _, get)| get(&self.set));
        self.default = false;
    }

    /// The colour a list entry and its number field stand for; "Other
    /// number…" with no usable number asks for one.
    fn color_value(&self, i: usize) -> Result<i16, String> {
        let (_, label, _) = LABEL_COLORS[i];
        if self.colors[i] < COLOR_OTHER {
            return Ok(draw::COLOR_NAMES[self.colors[i]].1);
        }
        // In the dialog's words (hunt 4: `LINECOLOR:` named the line's key).
        let label = label.trim_end_matches(':');
        let typed = self.color_numbers[i].trim();
        if typed.is_empty() {
            return Err(format!("{label}: type the colour number (1-255) in the field under it"));
        }
        draw::parse_color(typed).ok_or_else(|| format!("{label}: '{typed}' is not a colour ({COLOR_HINT})"))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Alignment Labels and Style").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not saved: {e}"), align_h: None });
        }
        if !self.alignments.is_empty() {
            let mut options = vec!["Project (all alignments)".to_owned()];
            options.extend(self.alignments.iter().map(|a| a.name.clone()));
            d = d.with_control(DialogControl::Choice { id: "alignment".into(), label: "Label set:".into(), options, default_index: self.shown });
            let note = match self.shown {
                0 => "These labels apply to every alignment that has no label set of its own.".to_owned(),
                i => {
                    let a = &self.alignments[i - 1];
                    format!("'{}' has {} of its own; the rest follow the project set. Choosing another label set shows its values.", a.name, plural(a.overrides.count(), "option"))
                }
            };
            d = d.with_control(DialogControl::InfoText { text: note, align_h: None });
        }
        // Text, not Number: the host parses and clamps a Number itself (junk
        // becomes its default), and this dialog must refuse what the typed
        // line refuses, keeping the value as given.
        for ((key, label, ..), v) in LABEL_NUMBERS.iter().zip(&self.numbers) {
            d = d.with_control(DialogControl::Text { id: key.to_ascii_lowercase(), label: (*label).into(), default: v.clone() });
        }
        d = d.with_control(DialogControl::Text { id: STAFORMAT.to_ascii_lowercase(), label: STAFORMAT_LABEL.into(), default: self.staformat.clone() });
        // A colour is a list of the named colours; "Other number…" adds a
        // number field under it (shown while it is chosen).
        for (i, (key, label, _)) in LABEL_COLORS.iter().enumerate() {
            let id = key.to_ascii_lowercase();
            d = d.with_control(DialogControl::Choice { id: id.clone(), label: (*label).into(), options: COLOR_CHOICES.iter().map(|s| (*s).to_owned()).collect(), default_index: self.colors[i] });
            if self.colors[i] == COLOR_OTHER {
                d = d.with_control(DialogControl::Text { id: format!("{id}_n"), label: format!("    number (1-255; {COLOR_HINT}):"), default: self.color_numbers[i].clone() });
            }
        }
        for ((key, label, _), on) in LABEL_FLAGS.iter().zip(self.flags) {
            d = d.with_control(DialogControl::Checkbox { id: key.to_ascii_lowercase(), label: (*label).into(), default: on });
        }
        let reset = if self.shown == 0 { "Reset to defaults (then apply the changes above)" } else { "Back to the project set (then apply the changes above)" };
        d.with_control(DialogControl::Checkbox { id: "default".into(), label: reset.into(), default: self.default })
            .submit_label("Save")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let mut chosen = self.shown;
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index <= self.alignments.len() {
                chosen = *index;
            }
        }
        if chosen != self.shown {
            // The fields showed another set: refill them first, and only a
            // second OK can save.
            self.refill(chosen);
            let what = if chosen == 0 { "the project's label set".to_owned() } else { format!("the label set of '{}'", self.alignments[chosen - 1].name) };
            return Err(format!("the fields now show {what}; save again to change it"));
        }
        // Keep every field as typed, then parse it: a refusal must show the
        // value the user gave, not the one it had.
        let mut nums = [0.0; 4];
        let mut bad = None;
        for (i, (key, ..)) in LABEL_NUMBERS.iter().enumerate() {
            match values.get(&key.to_ascii_lowercase()) {
                Some(DialogValue::Number(v)) => self.numbers[i] = v.to_string(),
                Some(DialogValue::Text(t)) => self.numbers[i] = t.trim().to_owned(),
                _ => {}
            }
            match self.numbers[i].parse::<f64>().ok().filter(|v| v.is_finite()) {
                Some(v) => nums[i] = v,
                None => bad = bad.or(Some(format!("{key}: '{}' is not a number", self.numbers[i]))),
            }
        }
        if let Some(DialogValue::Text(t)) = values.get(&STAFORMAT.to_ascii_lowercase()) {
            self.staformat = t.trim().to_owned();
        }
        let staformat = match draw::StationFormat::parse(&self.staformat) {
            Ok(f) => Some(f),
            Err(e) => {
                bad = bad.or(Some(format!("{STAFORMAT}: {e}")));
                None
            }
        };
        let mut colors = [0i16; 3];
        for (i, (key, ..)) in LABEL_COLORS.iter().enumerate() {
            let id = key.to_ascii_lowercase();
            if let Some(DialogValue::Choice { index, .. }) = values.get(&id) {
                if *index < COLOR_CHOICES.len() {
                    self.colors[i] = *index;
                }
            }
            match values.get(&format!("{id}_n")) {
                Some(DialogValue::Text(t)) => self.color_numbers[i] = t.trim().to_owned(),
                Some(DialogValue::Number(v)) => self.color_numbers[i] = v.to_string(),
                // The field was not shown: the list just moved to "Other
                // number…", so the number asked for next is blank, not the
                // old colour's.
                _ if self.colors[i] == COLOR_OTHER && color_choice(LABEL_COLORS[i].2(&self.set)) != COLOR_OTHER => self.color_numbers[i].clear(),
                _ => {}
            }
            match self.color_value(i) {
                Ok(c) => colors[i] = c,
                Err(e) => bad = bad.or(Some(e)),
            }
        }
        for (i, (key, ..)) in LABEL_FLAGS.iter().enumerate() {
            if let Some(DialogValue::Bool(b)) = values.get(&key.to_ascii_lowercase()) {
                self.flags[i] = *b;
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("default") {
            self.default = *b;
        }
        if let Some(e) = bad {
            return Err(e);
        }
        let mut toks = Vec::new();
        if self.default {
            toks.push("DEFAULT".to_owned());
        }
        for ((key, _, _, get), v) in LABEL_NUMBERS.iter().zip(nums) {
            if v != get(&self.set) {
                toks.push(format!("{key}={v}"));
            }
        }
        if let Some(f) = staformat.filter(|f| *f != self.set.station_format) {
            toks.push(format!("{STAFORMAT}={f}"));
        }
        for ((key, _, get), c) in LABEL_COLORS.iter().zip(colors) {
            if c != get(&self.set) {
                toks.push(format!("{key}={}", draw::color_text(c)));
            }
        }
        for ((key, _, get), on) in LABEL_FLAGS.iter().zip(self.flags) {
            if on != get(&self.set) {
                toks.push(format!("{key}={}", if on { "on" } else { "off" }));
            }
        }
        if self.shown == 0 {
            if toks.is_empty() {
                return Ok("RD_ALIGNLABELS LIST".into());
            }
            let args = toks.join(" ");
            apply_label_args(&mut self.set.clone(), &args)?;
            return Ok(format!("RD_ALIGNLABELS {args}"));
        }
        let a = &self.alignments[self.shown - 1];
        let token = a.token.as_ref().ok_or_else(|| format!("'{}': the typed line can't carry this alignment's name (it reads as another alignment); rename it first", a.name))?;
        if toks.is_empty() {
            return Ok(format!("RD_ALIGNLABELS ALIGN={token} LIST"));
        }
        let args = toks.join(" ");
        apply_override_args(&mut a.overrides.clone(), &self.project, &args)?;
        Ok(format!("RD_ALIGNLABELS ALIGN={token} {args}"))
    }
}

impl InteractiveCommand for LabelsDialog {
    /// Hunt (pattern 1): the fields follow the label set, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNLABELS  {e}. Fix the values:"),
            None => "RD_ALIGNLABELS  Alignment labels:".into(),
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

/// `RD_ALIGNREVERSE [name]`: run an alignment the other way (Civil 3D's
/// Reverse Direction), keeping its start station at the new start. Station
/// equations are removed. Offsets that follow it stay on the same side
/// (their distance changes sign) and are rebuilt. With no name, pick it.
pub fn align_reverse(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            project::current(host)?;
            PickAlignment { command: "RD_ALIGNREVERSE", args: String::new() }.start(host);
            return Ok(());
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let mut new = build::reverse(&data).map_err(|e| e.to_string())?;
        if !data.sta_equations.is_empty() {
            host.push_output(&say_the_buttons(&format!("  {} removed; add {} again with RD_ALIGNSTATION.", plural(data.sta_equations.len(), "station equation"), one_or(data.sta_equations.len(), "it", "them"))));
        }
        if let Some(link) = new.offset_of.take() {
            new.kind = Some(data.kind());
            host.push_output(&format!("  '{name}' no longer follows '{}': it was reversed.", link.parent));
        }
        let b = Alignment::new(&new).map_err(|e| e.to_string())?;
        // Every offset down the chain is reversed with it, so all of them
        // change sign to stay on their side. The new data goes to the save
        // below, which writes it after the history entry and before the
        // rebuild, so their existing-ground profiles are sampled on their
        // own side and not across the alignment.
        let mut adjust = Vec::new();
        let mut parents = vec![name.to_lowercase()];
        let mut i = 0;
        while i < parents.len() && i < 64 {
            for mut child in p.alignments() {
                let Some(link) = child.offset_of.as_mut().filter(|l| l.parent.to_lowercase() == parents[i]) else { continue };
                link.offset = -link.offset;
                parents.push(child.name.clone().unwrap_or_default().to_lowercase());
                adjust.push(child);
            }
            i += 1;
        }
        // Through the version history, as the PI tools are: existing-ground
        // profiles are re-sampled and the corridors that use the alignment
        // are marked out of date. A direct save would leave both stale.
        let recorded = history::apply_drawn_adjusting(&p.core(), &name, &new, "Reverse alignment", &adjust)?;
        report_resampled(host, &recorded.applied);
        warn_design_profiles_kept(host, &recorded.applied.review, "reversing does not move it");
        // A table left from before would turn it back on the next Redraw.
        let table = p.pi_table_path(&name);
        if table.exists() {
            match build::to_pi_table_with_stations(&b) {
                Ok(pis) => pitable::write(&table, &pis)?,
                Err(_) => civil_engine::history::remove_file(&table).map_err(|e| format!("Cannot remove {}: {e}", table.display()))?,
            }
        }
        host.push_undo(&undo_cmd("RD_ALIGNREVERSE"));
        draw_alignment(host, &new)?;
        update_offsets(host, &p, &name);
        super::profile::redraw_drawn_views(host, &p, &recorded.save.alignments);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: reversed '{name}': {} to {}.",
            draw::format_station(b.sta_start, 2),
            draw::format_station(b.sta_end(), 2)
        ));
        Ok(())
    });
}

/// `RD_ALIGNTYPE [alignment] [TYPE=CENTERLINE|OFFSET|CURBRETURN|RAIL|MISC]`:
/// show or set an alignment's type (Civil 3D's alignment types). Unset, an
/// offset that follows its parent is Offset and any other Centerline. With
/// no alignment named, pick it.
pub fn align_type(host: &mut dyn HostApi, args: &str) {
    use civil_engine::alignment::AlignmentKind;
    report(host, |host| {
        if args.trim().is_empty() {
            let d = TypeDialog::from_project(&project::current(host)?);
            if d.items.is_empty() {
                return Err("The project has no alignments to set a type on".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (opts, hex, rest) = split_args(args);
        let mut kind = None;
        for (k, v) in &opts {
            match k.as_str() {
                "TYPE" => {
                    kind = Some(AlignmentKind::parse(v).ok_or_else(|| {
                        format!("TYPE={v}: one of {}", AlignmentKind::ALL.iter().map(|k| k.label().replace(' ', "_")).collect::<Vec<_>>().join(", "))
                    })?)
                }
                _ => return Err(format!("Unknown option '{k}' (TYPE)")),
            }
        }
        let p = project::current(host)?;
        let name = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                PickAlignment { command: "RD_ALIGNTYPE", args: opts_text(&opts) }.start(host);
                return Ok(());
            }
        };
        let mut data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let Some(kind) = kind else {
            host.push_info(&format!("Civil-OCS: '{name}' is a {} alignment{}.", data.kind().label(), if data.kind.is_none() { " (by default)" } else { "" }));
            return Ok(());
        };
        let before = data.kind();
        data.kind = Some(kind);
        p.save_alignment(&data)?;
        host.push_info(&format!("Civil-OCS: '{name}' is now a {} alignment (was {}).", kind.label(), before.label()));
        Ok(())
    });
}

/// The bare `RD_ALIGNTYPE` dialog: a Choice of alignment and of type,
/// opened on the first alignment's type (as `AlignmentData::kind` gives
/// it). The host can't refresh the type while the dialog is open, so an OK
/// with another alignment and the type left as shown reopens it on that
/// alignment's type (as `RD_SUPERELEV` does). OK dispatches `RD_ALIGNTYPE
/// <name> TYPE=<type>`, or bare `RD_ALIGNTYPE <name>` (which shows the
/// type) when the type is the stored one. The name goes on the line as it
/// is, as the typed form reads it (words single-spaced, case ignored); a
/// name that line would read back as another alignment, an option or a
/// pick is refused.
struct TypeDialog {
    /// Each alignment's name and type.
    items: Vec<(String, civil_engine::alignment::AlignmentKind)>,
    align: usize,
    /// The alignment whose type the type Choice was opened on.
    shown: usize,
    /// Index into `AlignmentKind::ALL`.
    kind: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `RenameDialog::closed`).
    closed: bool,
}

impl TypeDialog {
    fn from_project(p: &Project) -> Self {
        let items: Vec<_> = p.alignments().into_iter().filter_map(|a| Some((a.name.clone()?, a.kind()))).collect();
        let kind = items.first().map_or(0, |(_, k)| Self::kind_index(*k));
        Self { items, align: 0, shown: 0, kind, error: None, closed: false }
    }

    fn kind_index(k: civil_engine::alignment::AlignmentKind) -> usize {
        civil_engine::alignment::AlignmentKind::ALL.iter().position(|&x| x == k).unwrap_or(0)
    }

    fn dialog(&self) -> DialogDef {
        use civil_engine::alignment::AlignmentKind;
        let mut d = DialogDef::new("Alignment Type").width(400.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not set: {e}"), align_h: None });
        }
        let (shown, k) = &self.items[self.shown];
        d.with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.items.iter().map(|(n, _)| n.clone()).collect(), default_index: self.align })
            .with_control(DialogControl::Choice { id: "type".into(), label: "Type:".into(), options: AlignmentKind::ALL.iter().map(|k| k.label().to_owned()).collect(), default_index: self.kind })
            .with_control(DialogControl::InfoText {
                text: format!(
                    "'{shown}' is a {} alignment. An alignment whose type was never set is Offset if it follows a parent, Centerline otherwise.",
                    k.label()
                ),
                align_h: None,
            })
            .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        use civil_engine::alignment::AlignmentKind;
        for (id, slot, len) in [("alignment", &mut self.align, self.items.len()), ("type", &mut self.kind, AlignmentKind::ALL.len())] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < len {
                    *slot = *index;
                }
            }
        }
        if self.align != self.shown {
            // The type shown was the other alignment's: refill it if untouched.
            let (old, new) = (Self::kind_index(self.items[self.shown].1), Self::kind_index(self.items[self.align].1));
            self.shown = self.align;
            if self.kind == old && old != new {
                self.kind = new;
                return Err(format!("the type now shows that of '{}'; choose its type", self.items[self.align].0));
            }
        }
        let (name, stored) = &self.items[self.align];
        let kind = AlignmentKind::ALL[self.kind];
        let opt = (kind != *stored).then(|| kind.label().replace(' ', "_").to_uppercase());
        let line = match &opt {
            Some(t) => format!("RD_ALIGNTYPE {name} TYPE={t}"),
            None => format!("RD_ALIGNTYPE {name}"),
        };
        // Read the line back as the typed command will.
        let (opts, hex, rest) = split_args(line.strip_prefix("RD_ALIGNTYPE").unwrap_or_default());
        let want: Vec<(String, String)> = opt.iter().map(|t| ("TYPE".to_string(), t.clone())).collect();
        let found = self.items.iter().position(|(n, _)| n.eq_ignore_ascii_case(&rest));
        if opts != want || hex.is_some() || found != Some(self.align) {
            return Err(format!("the typed line can't name '{name}' (it reads as another name, an option or a pick); rename it first"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for TypeDialog {
    /// Hunt (pattern 1): the type follows the alignment, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["alignment"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNTYPE  {e}. Fix the values:"),
            None => "RD_ALIGNTYPE  Alignment type:".into(),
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

/// What depends on an alignment: offsets that follow it, profiles,
/// profile and section views, sample lines, corridors and superelevation.
/// Read by the engine, so the editor window's Delete confirmation names the
/// same things in the same order.
pub(super) fn alignment_users(p: &Project, name: &str) -> Vec<String> {
    p.core().alignment_dependents(name).summary()
}

/// Remove an alignment from the project as RD_ALIGNDELETE does (file kept
/// in `align/deleted/`, followers become static). Returns the notes to print.
pub(super) fn unlink_alignment(p: &Project, name: &str) -> Result<Vec<String>, String> {
    p.delete_alignment(name)?;
    let mut notes = Vec::new();
    for mut child in p.alignments() {
        if child.offset_of.as_ref().is_some_and(|l| l.parent.eq_ignore_ascii_case(name)) {
            child.kind = Some(child.kind());
            child.offset_of = None;
            p.save_alignment(&child)?;
            notes.push(format!("  {} no longer follows '{name}'.", child.name.unwrap_or_default()));
        }
    }
    Ok(notes)
}

/// Erase a removed alignment's drawing and tables.
pub(super) fn erase_alignment(host: &mut dyn HostApi, name: &str) {
    draw::erase_tagged(host, &draw::ALIGN_LAYERS, &Tag::alignment(name));
    erase_tables(host, name);
}

/// Refuse when `name` has dependents, unless FORCE; with FORCE, the note
/// saying what is left behind.
pub(super) fn check_users(p: &Project, name: &str, force: bool, what: &str) -> Result<Option<String>, String> {
    let users = alignment_users(p, name);
    if users.is_empty() {
        return Ok(None);
    }
    if !force {
        return Err(format!("'{name}' is used by {}. {what} it anyway with FORCE: they stay with the name '{name}', which will be gone.", users.join(", ")));
    }
    Ok(Some(format!("  Left behind, still naming '{name}': {}.", users.join(", "))))
}

/// RD_ALIGNSPLIT's project side: check, then save the two parts in place of
/// `name`. Returns the parts and the notes to print; draws nothing.
pub(super) fn split_in_project(p: &Project, name: &str, at: f64, force: bool) -> Result<(AlignmentData, AlignmentData, Vec<String>), String> {
    let data = p.alignment(name)?;
    let name = data.name.clone().unwrap_or(name.to_owned());
    let (one, two) = build::split_alignment(&data, at).map_err(|e| format!("'{name}': {e}"))?;
    let existing: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
    for n in [&one, &two].map(|d| d.name.clone().unwrap_or_default()) {
        if existing.iter().any(|e| e.eq_ignore_ascii_case(&n)) {
            return Err(format!("There is already an alignment named '{n}'; rename it first."));
        }
    }
    let mut notes: Vec<String> = check_users(p, &name, force, "Split")?.into_iter().collect();
    if let Some(link) = &data.offset_of {
        notes.push(format!("  The parts don't follow '{}' (only whole offsets do).", link.parent));
    }
    let (one, two) = (AlignmentData { offset_of: None, ..one }, AlignmentData { offset_of: None, ..two });
    notes.extend(unlink_alignment(p, &name)?);
    for d in [&one, &two] {
        p.save_alignment(d)?;
    }
    Ok((one, two, notes))
}

/// RD_ALIGNJOIN's project side: check, then save B appended to A and remove
/// B. Returns the joined alignment and the notes to print; draws nothing.
pub(super) fn join_in_project(p: &Project, a: &str, b: &str, force: bool) -> Result<(AlignmentData, String, Vec<String>), String> {
    let (da, db) = (p.alignment(a)?, p.alignment(b)?);
    let (na, nb) = (da.name.clone().unwrap_or(a.to_owned()), db.name.clone().unwrap_or(b.to_owned()));
    if na.eq_ignore_ascii_case(&nb) {
        return Err("Join two different alignments.".into());
    }
    let (joined, dropped) = build::join_alignments(&da, &db).map_err(|e| format!("Can't join '{nb}' onto '{na}': {e}."))?;
    let mut notes: Vec<String> = check_users(p, &nb, force, "Join")?.into_iter().collect();
    if dropped > 0 {
        notes.push(format!("  '{nb}' had {}; {} dropped (its stations now carry on from '{na}').", plural(dropped, "station equation"), one_or(dropped, "it is", "they are")));
    }
    if da.offset_of.is_some() {
        notes.push(format!("  '{na}' no longer follows its parent: it was joined."));
    }
    let joined = AlignmentData { offset_of: None, kind: Some(da.kind()), ..joined };
    notes.extend(unlink_alignment(p, &nb)?);
    p.save_alignment(&joined)?;
    Ok((joined, nb, notes))
}

/// `RD_CURBRETURN A=<alignment> B=<alignment> OFFA=<m> OFFB=<m> R=<m>
/// [QUADRANT=x,y] [NAME=]`: a curb return alignment (Civil 3D's Create Curb
/// Return Alignment): the arc of radius R tangent to A's edge OFFA from it
/// and B's edge OFFB from it, in the corner that holds QUADRANT (picked
/// when not given). Kind Curb Return; named "Curb Return N".
pub fn curb_return(host: &mut dyn HostApi, args: &str) {
    use civil_engine::alignment::AlignmentKind;
    report(host, |host| {
        let (opts, _, rest) = split_args(args);
        if !rest.is_empty() {
            return Err(format!("'{rest}': write A=, B=, OFFA=, OFFB=, R=, QUADRANT=, NAME= (spaces as _)"));
        }
        if args.trim().is_empty() {
            let names: Vec<String> = project::current(host)?.alignments().into_iter().filter_map(|d| d.name).collect();
            if !names.is_empty() {
                // The dialog opens with a real, free name (user, 2026-11-25).
                let name = numbered_name("Curb Return", &names);
                let mut d = CurbDialog::new(names);
                d.name = name;
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
        for (k, _) in &opts {
            if !["A", "B", "OFFA", "OFFB", "R", "QUADRANT", "NAME"].contains(&k.as_str()) {
                return Err(format!("Unknown option '{k}' (A, B, OFFA, OFFB, R, QUADRANT, NAME)"));
            }
        }
        let usage = "RD_CURBRETURN A=<alignment> B=<alignment> OFFA=<m> OFFB=<m> R=<m> [QUADRANT=x,y] [NAME=]";
        let need = |k: &str| get(k).ok_or_else(|| format!("Give {k}=: {usage}"));
        let num = |k: &str, min: f64| -> Result<f64, String> {
            let v = need(k)?;
            v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= min).ok_or_else(|| format!("{k}={v}: needs a number of at least {min}"))
        };
        let (off_a, off_b, radius) = (num("OFFA", 0.0)?, num("OFFB", 0.0)?, num("R", 0.0)?);
        if radius <= 0.0 {
            return Err("R= must be above 0.".into());
        }
        let p = project::current(host)?;
        let find = |k: &str| -> Result<String, String> {
            let v = need(k)?;
            Ok(p.alignment(&v)?.name.unwrap_or(v))
        };
        let (na, nb) = (find("A")?, find("B")?);
        if na.eq_ignore_ascii_case(&nb) {
            return Err("A and B must be two different alignments.".into());
        }
        let Some(q) = get("QUADRANT") else {
            host.start_interactive(crate::commands::polished(Box::new(PickCorner { opts: opts_text(&opts) })));
            return Ok(());
        };
        let corner = xy_point("QUADRANT", &q)?;
        let (a, b) = (load(host, &na)?, load(host, &nb)?);
        let c = build::curb_return(&a, &b, off_a, off_b, radius, corner).map_err(|e| format!("{e}. Nothing saved."))?;
        let existing: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let name = match get("NAME") {
            Some(n) => {
                let n = spaced_name(&n)?;
                if existing.iter().any(|e| e.eq_ignore_ascii_case(&n)) {
                    return Err(format!("There is already an alignment named '{n}'."));
                }
                n
            }
            None => (1..).map(|i| format!("Curb Return {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap(),
        };
        let data = AlignmentData {
            name: Some(name.clone()),
            desc: Some(format!("Curb return {na} {} / {nb} {}", draw::format_station(c.sta_a, 2), draw::format_station(c.sta_b, 2))),
            sta_start: Some(0.0),
            coord_geom: c.geom.clone(),
            kind: Some(AlignmentKind::CurbReturn),
            ..Default::default()
        };
        let r = Alignment::new(&data).map_err(|e| e.to_string())?;
        p.save_alignment(&data)?;
        host.push_undo(&undo_cmd("RD_CURBRETURN"));
        draw_alignment(host, &data)?;
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: curb return '{name}': R {radius}, Δ {}, {:.3} m, from '{na}' at {} ({off_a} m off) to '{nb}' at {} ({off_b} m off).",
            draw::dms_whole(c.delta.to_degrees()),
            r.length,
            draw::format_station(c.sta_a, 2),
            draw::format_station(c.sta_b, 2)
        ));
        Ok(())
    });
}

/// What OK does with the curb dialog's values: dispatch the typed line now,
/// or keep it (without `QUADRANT`) for the corner pick.
enum CurbOk {
    Dispatch(String),
    Pick(String),
}

/// The bare `RD_CURBRETURN` dialog: alignments A and B, their offsets, R,
/// the corner point and NAME. OK dispatches the typed form with a given
/// corner and NAME; with a blank corner it keeps the line and picks the
/// corner itself, as the typed form does ([`PickCorner`]), dispatching once
/// at the click: a dispatched line ends with an Enter that would cancel a
/// pick it started. Bad values, A = B or a name already used reopen it with
/// the error and the values as typed.
struct CurbDialog {
    names: Vec<String>,
    /// The values shown: A and B indices, OFFA, OFFB, R, quadrant, name.
    a: usize,
    b: usize,
    off_a: String,
    off_b: String,
    r: String,
    quadrant: String,
    name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// After OK with a blank corner: the corner pick.
    then: Option<PickCorner>,
}

impl CurbDialog {
    fn new(names: Vec<String>) -> Self {
        let b = usize::from(names.len() > 1);
        let e = String::new;
        Self { names, a: 0, b, off_a: e(), off_b: e(), r: e(), quadrant: e(), name: e(), error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Curb Return").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        let choice = |id: &str, label: &str, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options: self.names.clone(), default_index: i };
        d.with_control(DialogControl::InfoText {
            text: "The arc of radius R tangent to A's edge (OFFA from A) and B's edge (OFFB from B), in the corner holding the \
                   corner point. Leave the corner point blank to pick inside the corner in plan. Blank name: \"Curb Return N\"."
                .into(),
            align_h: None,
        })
        .with_control(choice("a", "Alignment A:", self.a))
        .with_control(text("offa", "Offset from A (m):", &self.off_a))
        .with_control(choice("b", "Alignment B:", self.b))
        .with_control(text("offb", "Offset from B (m):", &self.off_b))
        .with_control(text("r", "Radius R (m):", &self.r))
        .with_control(text("quadrant", "Corner point x,y:", &self.quadrant))
        .with_control(text("name", "Name:", &self.name))
        .submit_label("Create")
    }

    /// Keep the submitted values, then what OK does with them: dispatch the
    /// line now (corner given), or keep it for the pick (corner blank).
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<CurbOk, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        let choice = |id: &str| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        let n = self.names.len();
        self.a = choice("a").filter(|i| *i < n).unwrap_or(self.a);
        self.b = choice("b").filter(|i| *i < n).unwrap_or(self.b);
        (self.off_a, self.off_b, self.r, self.quadrant, self.name) = (text("offa"), text("offb"), text("r"), text("quadrant"), text("name"));
        let (na, nb) = (&self.names[self.a], &self.names[self.b]);
        if self.a == self.b {
            return Err("A and B must be two different alignments".into());
        }
        // A= and B= carry one `_`-for-space token each; a real `_` beside
        // the spaced spelling would name another alignment.
        for (k, i) in [("A", self.a), ("B", self.b)] {
            let token = self.names[i].replace(' ', "_");
            match find_named(&self.names, &token) {
                Some(j) if j == i => {}
                Some(j) => return Err(format!("'{}': the typed line would read another alignment ('{}') in {k}=", self.names[i], self.names[j])),
                None => return Err(format!("'{}': the typed line can't carry this alignment's name in {k}=", self.names[i])),
            }
        }
        let mut line = vec![format!("RD_CURBRETURN A={} B={}", na.replace(' ', "_"), nb.replace(' ', "_"))];
        for (k, label, v) in [("OFFA", "offset from A", &self.off_a), ("OFFB", "offset from B", &self.off_b)] {
            if v.is_empty() {
                return Err(format!("give the {label}"));
            }
            v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).ok_or_else(|| format!("{label} '{v}' is not a number of at least 0"))?;
            line.push(format!("{k}={v}"));
        }
        if self.r.is_empty() {
            return Err("give the radius R".into());
        }
        self.r.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("R '{}' is not a radius above 0", self.r))?;
        line.push(format!("R={}", self.r));
        if !self.quadrant.is_empty() {
            let q: String = self.quadrant.split_whitespace().collect();
            xy_point("corner point", &q).map_err(|_| format!("corner point '{}': write x,y", self.quadrant))?;
            line.push(format!("QUADRANT={q}"));
        }
        // The typed form reads `_` as a space, so this is the name it saves.
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ");
        if !name.is_empty() {
            if name.starts_with('#') || name == "*" {
                return Err(format!("'{name}' can't be an alignment name"));
            }
            // `_` read as space on both sides, as the project's lookups find them.
            if self.names.iter().any(|e| e.replace('_', " ").eq_ignore_ascii_case(&name)) {
                return Err(format!("there is already an alignment named '{name}'"));
            }
            line.push(format!("NAME={}", name.replace(' ', "_")));
        }
        let line = line.join(" ");
        Ok(if self.quadrant.is_empty() { CurbOk::Pick(line) } else { CurbOk::Dispatch(line) })
    }
}

impl InteractiveCommand for CurbDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_CURBRETURN  {e}. Fix the values:"),
            None => "RD_CURBRETURN  Curb return:".into(),
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.then.as_mut().map(|t| t.on_cursor_move(pt)).unwrap_or_default()
    }
    /// After OK with a blank corner, the click is the typed PickCorner's;
    /// once it has dispatched, the interactive is done.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_point(pt);
                self.then = None;
                step
            }
            None => CommandStep::NeedPoint,
        }
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at the corner it cancels, as the typed
    /// pick does; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => t.on_enter(),
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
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
            Ok(CurbOk::Pick(line)) => {
                // Keep the line and pick the corner here: a Dispatch may not
                // lead into start_interactive, or the host's Enter cancels
                // the pick.
                self.closed = true;
                self.error = None;
                self.then = Some(PickCorner { opts: line.strip_prefix("RD_CURBRETURN ").unwrap_or_default().to_owned() });
                CommandStep::NeedPoint
            }
            Ok(CurbOk::Dispatch(line)) => {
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

/// RD_CURBRETURN's pick: a point inside the corner to round.
pub(super) struct PickCorner {
    opts: String,
}

impl InteractiveCommand for PickCorner {
    fn prompt(&self) -> String {
        "RD_CURBRETURN  Pick inside the corner to round:".into()
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_CURBRETURN {} QUADRANT={:.4},{:.4}", self.opts, pt[0], pt[1]))
    }
    /// A cross follows the cursor: the point that names the corner.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::picked_marks(&[pt], crate::station_pick::mark_size())
    }
}

/// `RD_ALIGNSPLIT [alignment] AT=<station> [FORCE]`: split an alignment in
/// two, '<name> 1' and '<name> 2'; the second starts at the split's station
/// value. Refused inside a spiral, and while something depends on the
/// alignment unless FORCE. The original is kept in `align/deleted/`.
pub fn align_split(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            let d = SplitDialog::from_project(&p);
            if d.items.is_empty() {
                return Err("There are no alignments in the project to split.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let SplitLine { opts, hex, name: rest, force, at } = split_line(args)?;
        let p = project::current(host)?;
        let name = match (hex, rest.is_empty()) {
            (Some(h), _) => picked_alignment(host, &h)?,
            (None, false) => rest,
            (None, true) => {
                let force = if force { " FORCE" } else { "" };
                PickAlignment { command: "RD_ALIGNSPLIT", args: format!("{}{force}", opts_text(&opts)) }.start(host);
                return Ok(());
            }
        };
        let name = p.alignment(&name)?.name.unwrap_or(name);
        let (one, two, notes) = split_in_project(&p, &name, at, force)?;
        for n in notes {
            host.push_output(&n);
        }
        host.push_undo(&undo_cmd("RD_ALIGNSPLIT"));
        erase_alignment(host, &name);
        for d in [&one, &two] {
            draw_alignment(host, d)?;
        }
        host.bump_geometry();
        host.set_dirty();
        let (x, y) = (Alignment::new(&one).map_err(|e| e.to_string())?, Alignment::new(&two).map_err(|e| e.to_string())?);
        host.push_info(&format!(
            "Civil-OCS: split '{name}' at {}: '{}' {} to {}, '{}' {} to {} (the original is in align/deleted/).",
            draw::format_station(at, 2),
            one.name.as_deref().unwrap_or_default(),
            draw::format_station(x.sta_start, 2),
            draw::format_station(x.sta_end(), 2),
            two.name.as_deref().unwrap_or_default(),
            draw::format_station(y.sta_start, 2),
            draw::format_station(y.sta_end(), 2)
        ));
        Ok(())
    });
}

/// A typed `RD_ALIGNSPLIT` line, read.
struct SplitLine {
    opts: Vec<(String, String)>,
    /// `#<handle>` of a pick.
    hex: Option<String>,
    /// The alignment as typed (words single-spaced); empty: pick it.
    name: String,
    force: bool,
    at: f64,
}

fn split_line(args: &str) -> Result<SplitLine, String> {
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let force = words.last().is_some_and(|w| w.eq_ignore_ascii_case("FORCE"));
    if force {
        words.pop();
    }
    let mut at = None;
    for (k, v) in &opts {
        match k.as_str() {
            "AT" => at = Some(parse_station(v)?),
            _ => return Err(format!("Unknown option '{k}' (AT)")),
        }
    }
    let at = at.ok_or("Give the station: RD_ALIGNSPLIT [alignment] AT=<station> [FORCE]")?;
    Ok(SplitLine { opts, hex, name: words.join(" "), force, at })
}

/// Why `name` can't go on an `RD_ALIGNSPLIT <name> AT=… [FORCE]` line and
/// come back as the same name, if it can't (see `split_args`): words are
/// split at spaces, `#…` is a pick, `K=…` an option and a last `FORCE` the
/// flag. `_` is fine: the exact name is looked up first.
fn split_line_problem(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    if words.join(" ") != name {
        return Some(format!("'{name}' has doubled, leading or trailing spaces, which the split line can't carry; rename it first"));
    }
    if words.iter().any(|w| w.starts_with('#')) {
        return Some(format!("'{name}' has a word starting with '#', which the split line would read as a pick; rename it first"));
    }
    if words.iter().any(|w| w.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()))) {
        return Some(format!("'{name}' has a word like 'K=…', which the split line would read as an option; rename it first"));
    }
    if words.last().is_some_and(|w| w.eq_ignore_ascii_case("FORCE")) {
        return Some(format!("'{name}' ends in 'FORCE', which the split line would read as the flag; rename it first"));
    }
    None
}

/// The bare `RD_ALIGNSPLIT` dialog: the alignment, the station and FORCE.
/// It runs the checks `split_in_project` runs (the split itself, the
/// parts' names, what depends on the alignment) on the project as it was
/// when opened, so a refusal reopens it with the message and the values.
/// OK dispatches `RD_ALIGNSPLIT <name> AT=<station> [FORCE]`.
/// Split Alignment's tick (the typed FORCE).
const SPLIT_FORCE: &str = "Split even if other objects use it";

struct SplitDialog {
    /// Each alignment and what depends on it.
    items: Vec<(AlignmentData, Vec<String>)>,
    alignment: usize,
    station: String,
    force: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `RenameDialog::closed`).
    closed: bool,
}

impl SplitDialog {
    fn from_project(p: &Project) -> Self {
        let items = p
            .alignments()
            .into_iter()
            .filter(|a| a.name.is_some())
            .map(|a| {
                let users = alignment_users(p, a.name.as_deref().unwrap_or_default());
                (a, users)
            })
            .collect();
        Self { items, alignment: 0, station: String::new(), force: false, error: None, closed: false }
    }

    fn name(&self, i: usize) -> &str {
        self.items[i].0.name.as_deref().unwrap_or_default()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Split Alignment").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not split: {e}"), align_h: None });
        }
        let names = (0..self.items.len()).map(|i| self.name(i).to_owned()).collect();
        d.with_control(DialogControl::InfoText { text: "Makes '<name> 1' and '<name> 2'; the second starts at the split's station.".into(), align_h: None })
            .with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment".into(), options: names, default_index: self.alignment })
            .with_control(DialogControl::Text { id: "station".into(), label: "Split at station".into(), default: self.station.clone() })
            .with_control(DialogControl::Checkbox { id: "force".into(), label: SPLIT_FORCE.into(), default: self.force })
            .submit_label("Split")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.items.len() {
                self.alignment = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("station") {
            self.station = t.trim().to_owned();
        }
        if let Some(DialogValue::Bool(b)) = values.get("force") {
            self.force = *b;
        }
        let (data, users) = self.items.get(self.alignment).ok_or("no alignment chosen")?;
        let name = self.name(self.alignment);
        if let Some(e) = split_line_problem(name) {
            return Err(e);
        }
        if self.station.is_empty() {
            return Err("type the station to split at".into());
        }
        let at = parse_station(&self.station)?;
        let (one, two) = build::split_alignment(data, at).map_err(|e| format!("'{name}': {e}"))?;
        for n in [&one, &two].map(|d| d.name.clone().unwrap_or_default()) {
            if (0..self.items.len()).any(|i| self.name(i).eq_ignore_ascii_case(&n)) {
                return Err(format!("there is already an alignment named '{n}'; rename it first"));
            }
        }
        if !self.force && !users.is_empty() {
            return Err(format!("'{name}' is used by {}. Tick '{SPLIT_FORCE}' to split it anyway: they stay with the name '{name}', which will be gone", users.join(", ")));
        }
        Ok(format!("RD_ALIGNSPLIT {name} AT={at}{}", if self.force { " FORCE" } else { "" }))
    }
}

impl InteractiveCommand for SplitDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNSPLIT  {e}. Fix the values:"),
            None => "RD_ALIGNSPLIT  Split alignment:".into(),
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

/// `RD_ALIGNJOIN A=<first> B=<second> [FORCE]` (or `RD_ALIGNJOIN <first>
/// <second>`, spaces in names as `_`): append B to A. B must start within
/// 1 mm of A's end and run on within 0.1°. The result keeps A's name and
/// start station; B is removed (kept in `align/deleted/`), refused while
/// something depends on B unless FORCE.
pub fn align_join(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            let d = JoinDialog::from_project(&p);
            if d.items.len() < 2 {
                return Err(format!("Joining needs two alignments; the project has {}.", d.items.len()));
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        }
        let (a, b, force) = join_line(args)?;
        let p = project::current(host)?;
        let (joined, nb, notes) = join_in_project(&p, &a, &b, force)?;
        let na = joined.name.clone().unwrap_or_default();
        for n in notes {
            host.push_output(&n);
        }
        host.push_undo(&undo_cmd("RD_ALIGNJOIN"));
        erase_alignment(host, &nb);
        draw_alignment(host, &joined)?;
        update_offsets(host, &p, &na);
        host.bump_geometry();
        host.set_dirty();
        let j = Alignment::new(&joined).map_err(|e| e.to_string())?;
        host.push_info(&format!(
            "Civil-OCS: joined '{nb}' onto '{na}': {} to {}, {:.3} m ('{nb}' is in align/deleted/).",
            draw::format_station(j.sta_start, 2),
            draw::format_station(j.sta_end(), 2),
            j.length
        ));
        Ok(())
    });
}

/// A typed `RD_ALIGNJOIN` line, read: the first and second alignment as
/// typed, and FORCE.
fn join_line(args: &str) -> Result<(String, String, bool), String> {
    let (opts, _, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let force = words.last().is_some_and(|w| w.eq_ignore_ascii_case("FORCE"));
    if force {
        words.pop();
    }
    let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
    for (k, _) in &opts {
        if !["A", "B"].contains(&k.as_str()) {
            return Err(format!("Unknown option '{k}' (A, B)"));
        }
    }
    let usage = "RD_ALIGNJOIN A=<first> B=<second> [FORCE] (or RD_ALIGNJOIN <first> <second>; spaces in names as _)";
    match (get("A"), get("B"), words.as_slice()) {
        (Some(a), Some(b), []) => Ok((a, b, force)),
        (None, None, [a, b]) => Ok((a.to_string(), b.to_string(), force)),
        _ => Err(format!("Name the two alignments: {usage}")),
    }
}

/// The bare `RD_ALIGNJOIN` dialog: the first and second alignment and
/// FORCE. It runs the checks `join_in_project` runs (two different
/// alignments, the gap and angle, what depends on the second) on the
/// project as it was when opened, so a refusal reopens it with the message
/// and the values. OK dispatches `RD_ALIGNJOIN A=<first> B=<second>
/// [FORCE]` with spaces as `_`; a name that line would read back as
/// another alignment (or none) is refused.
struct JoinDialog {
    /// Each alignment and what depends on it.
    items: Vec<(AlignmentData, Vec<String>)>,
    first: usize,
    second: usize,
    force: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `RenameDialog::closed`).
    closed: bool,
}

impl JoinDialog {
    fn from_project(p: &Project) -> Self {
        let items: Vec<(AlignmentData, Vec<String>)> = p
            .alignments()
            .into_iter()
            .filter(|a| a.name.is_some())
            .map(|a| {
                let users = alignment_users(p, a.name.as_deref().unwrap_or_default());
                (a, users)
            })
            .collect();
        let second = usize::from(items.len() > 1);
        Self { items, first: 0, second, force: false, error: None, closed: false }
    }

    fn name(&self, i: usize) -> &str {
        self.items[i].0.name.as_deref().unwrap_or_default()
    }

    /// The alignment `typed` finds, as `join_in_project` looks it up
    /// ([`find_named`]'s reading of the name).
    fn lookup(&self, typed: &str) -> Option<usize> {
        let names: Vec<&str> = (0..self.items.len()).map(|i| self.name(i)).collect();
        find_named(&names, typed)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Join Alignments").width(420.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not joined: {e}"), align_h: None });
        }
        let names: Vec<String> = (0..self.items.len()).map(|i| self.name(i).to_owned()).collect();
        d.with_control(DialogControl::Choice { id: "first".into(), label: "First alignment (keeps its name):".into(), options: names.clone(), default_index: self.first })
            .with_control(DialogControl::Choice { id: "second".into(), label: "Second alignment (joined on):".into(), options: names, default_index: self.second })
            .with_control(DialogControl::InfoText {
                text: "The second must start within 1 mm of the first's end and run on within 0.1°. The result keeps the first's name and start station; the second goes to align/deleted/.".into(),
                align_h: None,
            })
            .with_control(DialogControl::Checkbox {
                id: "force".into(),
                label: "FORCE: join even while offsets, profiles, views, sample lines, corridors or superelevation use the second (they keep its old name; followers become static)".into(),
                default: self.force,
            })
            .submit_label("Join")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        for (id, slot) in [("first", &mut self.first), ("second", &mut self.second)] {
            if let Some(DialogValue::Choice { index, .. }) = values.get(id) {
                if *index < self.items.len() {
                    *slot = *index;
                }
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("force") {
            self.force = *b;
        }
        if self.items.len() < 2 {
            return Err("joining needs two alignments".into());
        }
        let (na, nb) = (self.name(self.first).to_owned(), self.name(self.second).to_owned());
        if self.first == self.second {
            return Err(format!("'{na}' is chosen twice; choose two different alignments"));
        }
        let line = format!("RD_ALIGNJOIN A={} B={}{}", na.replace(' ', "_"), nb.replace(' ', "_"), if self.force { " FORCE" } else { "" });
        // Read the line back as the typed command will.
        let read = join_line(line.strip_prefix("RD_ALIGNJOIN ").unwrap_or_default()).ok();
        for (i, name, typed) in [(self.first, &na, read.as_ref().map(|r| &r.0)), (self.second, &nb, read.as_ref().map(|r| &r.1))] {
            if typed.and_then(|t| self.lookup(t)) != Some(i) {
                return Err(format!("the join line can't name '{name}' (spaces are written as '_', so it reads as another name); rename it first"));
            }
        }
        let (da, (db, users)) = (&self.items[self.first].0, &self.items[self.second]);
        build::join_alignments(da, db).map_err(|e| format!("can't join '{nb}' onto '{na}': {e}"))?;
        if !self.force && !users.is_empty() {
            return Err(format!("'{nb}' is used by {}. Tick FORCE to join it anyway: they stay with the name '{nb}', which will be gone", users.join(", ")));
        }
        Ok(line)
    }
}

impl InteractiveCommand for JoinDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNJOIN  {e}. Fix the values:"),
            None => "RD_ALIGNJOIN  Join alignments:".into(),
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

/// `FROM=`/`TO=` of RD_ALIGNCONNECT: `<alignment>@<station>` (spaces as
/// `_`), or after a pick `#<handle>@<x>,<y>`. Returns the alignment's name,
/// the displayed station, the point and the direction there.
pub(super) fn connect_end(host: &dyn HostApi, p: &Project, k: &str, v: &str) -> Result<(String, f64, Point, f64), String> {
    let (who, at) = v.rsplit_once('@').ok_or_else(|| format!("{k}={v}: write {k}=<alignment>@<station>"))?;
    let (name, station, a) = if let Some(hex) = who.strip_prefix('#') {
        let name = picked_alignment(host, hex)?;
        let a = load(host, &name)?;
        let pt = xy_point(k, at)?;
        let (s, _) = a.station_offset(pt).ok_or_else(|| format!("{k}: the pick is beyond the ends of '{name}'"))?;
        (name, s, a)
    } else {
        let name = p.alignment(who)?.name.unwrap_or_else(|| who.to_owned());
        let a = load(host, &name)?;
        (name, parse_station(at)?, a)
    };
    if station < a.sta_start - 1e-9 || station > a.sta_end() + 1e-9 {
        return Err(format!("{k}: station {} is not on '{name}' ({} to {})", draw::format_station(station, 2), draw::format_station(a.sta_start, 2), draw::format_station(a.sta_end(), 2)));
    }
    let (pt, dir) = a.direction_at_station(station).map_err(|e| format!("{k}: {e}"))?;
    Ok((name, station, pt, dir))
}

/// `RD_ALIGNCONNECT R=<m> [FROM=<alignment>@<station> TO=<alignment>@<station>] [NAME=]`:
/// a connected alignment (Civil 3D's Create Connected Alignment): it leaves
/// the first alignment at its station in that alignment's direction and
/// joins the second at its station in its direction, curve – tangent –
/// curve with radius R at both ends. Without FROM and TO, pick the first
/// alignment near where it leaves, then the second near where it joins.
/// It is a Miscellaneous alignment, named "Connected N" by default.
pub fn align_connect(host: &mut dyn HostApi, args: &str) {
    use civil_engine::alignment::AlignmentKind;
    report(host, |host| {
        let (opts, _, rest) = split_args(args);
        if !rest.is_empty() {
            return Err(format!("'{rest}': write R=, FROM=<alignment>@<station>, TO=<alignment>@<station>, NAME= (spaces as _)"));
        }
        if args.trim().is_empty() {
            let p = project::current(host)?;
            let ends: Vec<(String, Option<(f64, f64)>)> = p
                .alignments()
                .into_iter()
                .filter_map(|d| {
                    let range = Alignment::new(&d).ok().map(|a| (a.sta_start, a.sta_end()));
                    d.name.map(|n| (n, range))
                })
                .collect();
            if !ends.is_empty() {
                // The dialog opens with a real, free name (user, 2026-11-25): the
                // one a blank NAME= gives, as its help line says (hunt 4: it
                // suggested "Connector 1" beside `Blank name: "Connected N"`).
                let taken: Vec<&str> = ends.iter().map(|(n, _)| n.as_str()).collect();
                let name = numbered_name("Connected", &taken);
                let mut d = ConnectDialog::new(ends);
                d.name = name;
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        let get = |k: &str| opts.iter().find(|(o, _)| o == k).map(|(_, v)| v.clone());
        for (k, _) in &opts {
            if !["R", "FROM", "TO", "NAME"].contains(&k.as_str()) {
                return Err(format!("Unknown option '{k}' (R, FROM, TO, NAME)"));
            }
        }
        let r = get("R").ok_or("Give the radius: RD_ALIGNCONNECT R=<m> [FROM=<alignment>@<station> TO=<alignment>@<station>] (or pick the two alignments).")?;
        let radius = r.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("R={r}: needs a radius above 0"))?;
        let p = project::current(host)?;
        let (Some(from), Some(to)) = (get("FROM"), get("TO")) else {
            if get("FROM").is_some() || get("TO").is_some() {
                return Err("Give both FROM= and TO=, or neither to pick them.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(PickConnect { opts: opts_text(&opts), first: None })));
            return Ok(());
        };
        let (n1, s1, p1, d1) = connect_end(host, &p, "FROM", &from)?;
        let (n2, s2, p2, d2) = connect_end(host, &p, "TO", &to)?;
        let geom = build::connect(p1, d1, p2, d2, radius).map_err(|e| format!("{e}. Nothing saved."))?;
        let existing: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        let name = match get("NAME") {
            Some(n) => {
                let n = spaced_name(&n)?;
                if existing.iter().any(|e| e.eq_ignore_ascii_case(&n)) {
                    return Err(format!("There is already an alignment named '{n}'."));
                }
                n
            }
            None => (1..).map(|i| format!("Connected {i}")).find(|n| !existing.iter().any(|e| e.eq_ignore_ascii_case(n))).unwrap(),
        };
        let data = AlignmentData {
            name: Some(name.clone()),
            desc: Some(format!("Connects {n1} at {} to {n2} at {}", draw::format_station(s1, 2), draw::format_station(s2, 2))),
            sta_start: Some(0.0),
            coord_geom: geom,
            kind: Some(AlignmentKind::Miscellaneous),
            ..Default::default()
        };
        let a = Alignment::new(&data).map_err(|e| e.to_string())?;
        p.save_alignment(&data)?;
        host.push_undo(&undo_cmd("RD_ALIGNCONNECT"));
        draw_alignment(host, &data)?;
        host.bump_geometry();
        host.set_dirty();
        let curves = a.elements.iter().filter(|e| matches!(e, Element::Curve(_))).count();
        host.push_info(&format!(
            "Civil-OCS: connected alignment '{name}' from '{n1}' at {} to '{n2}' at {}: {:.3} m, {curves_curve} of radius {radius}.",
            draw::format_station(s1, 2),
            draw::format_station(s2, 2),
            a.length,
            curves_curve = plural(curves, "curve")
        ));
        Ok(())
    });
}

/// The bare `RD_ALIGNCONNECT` dialog: each end's alignment and station,
/// R and NAME. With both stations OK dispatches the typed FROM=/TO= form;
/// with both blank the two picks run in this dialog's own interactive (the
/// alignment choices are then not used), because a Dispatch may not lead
/// into `start_interactive`: the host's Enter would cancel the pick. One
/// station alone, bad values, a station off its alignment or a name
/// already used reopen it with the error and the values as typed.
struct ConnectDialog {
    /// The project's alignments and their station ranges (none when one
    /// can't be built; the typed form then reports it).
    ends: Vec<(String, Option<(f64, f64)>)>,
    /// The values shown: first alignment index and station, second's, R, name.
    first: usize,
    from: String,
    second: usize,
    to: String,
    r: String,
    name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
    /// After OK with both stations blank: the two alignment picks.
    then: Option<PickConnect>,
}

impl ConnectDialog {
    fn new(ends: Vec<(String, Option<(f64, f64)>)>) -> Self {
        let second = usize::from(ends.len() > 1);
        Self { ends, first: 0, from: String::new(), second, to: String::new(), r: String::new(), name: String::new(), error: None, closed: false, then: None }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Connected Alignment").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        let names: Vec<String> = self.ends.iter().map(|(n, _)| n.clone()).collect();
        let text = |id: &str, label: &str, default: &str| DialogControl::Text { id: id.into(), label: label.into(), default: default.into() };
        let choice = |id: &str, label: &str, i: usize| DialogControl::Choice { id: id.into(), label: label.into(), options: names.clone(), default_index: i };
        d.with_control(DialogControl::InfoText {
            text: "Curve - tangent - curve of radius R from the first alignment at its station to the second at its station. \
                   Leave both stations blank to pick the two alignments in plan instead. Blank name: \"Connected N\"."
                .into(),
            align_h: None,
        })
        .with_control(choice("first", "From alignment:", self.first))
        .with_control(text("from", "From station:", &self.from))
        .with_control(choice("second", "To alignment:", self.second))
        .with_control(text("to", "To station:", &self.to))
        .with_control(text("r", "Radius R (m):", &self.r))
        .with_control(text("name", "Name:", &self.name))
        .submit_label("Create")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let text = |id: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            Some(DialogValue::Number(v)) => v.to_string(),
            _ => String::new(),
        };
        let choice = |id: &str| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) => Some(*index),
            _ => None,
        };
        let n = self.ends.len();
        self.first = choice("first").filter(|i| *i < n).unwrap_or(self.first);
        self.second = choice("second").filter(|i| *i < n).unwrap_or(self.second);
        (self.from, self.to, self.r, self.name) = (text("from"), text("to"), text("r"), text("name"));
        let radius = self.r.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0);
        if radius.is_none() {
            return Err(if self.r.is_empty() { "give the radius R".into() } else { format!("R '{}' is not a radius above 0", self.r) });
        }
        let mut line = vec![format!("RD_ALIGNCONNECT R={}", self.r)];
        match (self.from.is_empty(), self.to.is_empty()) {
            (true, true) => {}
            (false, false) => {
                let names: Vec<String> = self.ends.iter().map(|(n, _)| n.clone()).collect();
                for (k, i, v) in [("FROM", self.first, &self.from), ("TO", self.second, &self.to)] {
                    let (name, range) = self.ends.get(i).ok_or("no alignment chosen")?;
                    let s = parse_station(v).map_err(|e| format!("{k}: {e}"))?;
                    if let Some((a, b)) = range.filter(|(a, b)| s < a - 1e-9 || s > b + 1e-9) {
                        return Err(format!("{k}: station {} is not on '{name}' ({} to {})", draw::format_station(s, 2), draw::format_station(a, 2), draw::format_station(b, 2)));
                    }
                    // `_` reads as a space; a real `_` beside the spaced
                    // spelling would name another alignment.
                    let token = name.replace(' ', "_");
                    match find_named(&names, &token) {
                        Some(j) if j == i => {}
                        Some(j) => return Err(format!("'{name}': the typed line would read another alignment ('{}') in {k}=", names[j])),
                        None => return Err(format!("'{name}': the typed line can't carry this alignment's name in {k}=")),
                    }
                    line.push(format!("{k}={token}@{v}"));
                }
            }
            _ => return Err("give both stations, or leave both blank to pick the alignments".into()),
        }
        // The typed form reads `_` as a space, so this is the name it saves.
        let name = self.name.split_whitespace().collect::<Vec<_>>().join(" ").replace('_', " ");
        if !name.is_empty() {
            if name.starts_with('#') || name == "*" {
                return Err(format!("'{name}' can't be an alignment name"));
            }
            if self.ends.iter().any(|(e, _)| e.eq_ignore_ascii_case(&name)) {
                return Err(format!("there is already an alignment named '{name}'"));
            }
            line.push(format!("NAME={}", name.replace(' ', "_")));
        }
        Ok(line.join(" "))
    }
}

impl InteractiveCommand for ConnectDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_ALIGNCONNECT  {e}. Fix the values:"),
            None => "RD_ALIGNCONNECT  Connected alignment:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.then.as_ref().is_some_and(|t| t.needs_object_pick())
    }
    /// After OK with both stations blank, the picks are the typed
    /// [`PickConnect`]'s: two object picks, then its dispatch.
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_object_pick(handle, pt);
                if !matches!(step, CommandStep::NeedPoint) {
                    self.then = None;
                }
                step
            }
            None => CommandStep::NeedPoint,
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at the picks it cancels, as the typed
    /// pick does; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => t.on_enter(),
            None if self.closed => CommandStep::Done,
            None => CommandStep::NeedPoint,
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
                if !line.contains(" FROM=") {
                    // Both stations blank: keep the line's options and pick
                    // the two alignments here. A Dispatch would reach
                    // start_interactive, whose prompt the host's Enter
                    // cancels.
                    let opts = line.strip_prefix("RD_ALIGNCONNECT ").unwrap_or_default().to_owned();
                    self.then = Some(PickConnect { opts, first: None });
                    return CommandStep::NeedPoint;
                }
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// RD_ALIGNCONNECT's picks: the first alignment near where the connection
/// leaves it, then the second near where it joins.
pub(super) struct PickConnect {
    opts: String,
    first: Option<String>,
}

impl InteractiveCommand for PickConnect {
    fn prompt(&self) -> String {
        match self.first {
            None => "RD_ALIGNCONNECT  Pick the first alignment where the connection leaves it:".into(),
            Some(_) => "RD_ALIGNCONNECT  Pick the second alignment where the connection joins it:".into(),
        }
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        let end = format!("#{:X}@{:.4},{:.4}", u64::from(handle), pt[0], pt[1]);
        match self.first.take() {
            None => {
                self.first = Some(end);
                CommandStep::NeedPoint
            }
            Some(first) => CommandStep::Dispatch(format!("RD_ALIGNCONNECT FROM={first} TO={end} {}", self.opts).trim().to_owned()),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
}

/// `RD_ALIGNRENAME <old name> = <new name>`: rename an alignment with
/// everything that belongs to it or names it (see
/// `Project::rename_alignment`), and redraw what is drawn under the old
/// name.
pub fn align_rename(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            let p = project::current(host)?;
            let names: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
            if names.is_empty() {
                return Err("There are no alignments in the project to rename.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(RenameDialog::new(names))));
            return Ok(());
        }
        let (old, new_name) = rename_args(args).ok_or("Usage: RD_ALIGNRENAME <old name> = <new name>")?;
        // Before anything is looked up or moved: the name becomes file and
        // folder names ('..' would be the project folder itself).
        check_new_name(new_name)?;
        let old = alignment_arg(host, old)?;
        let p = project::current(host)?;
        let data = p.alignment(&old)?;
        let old = data.name.clone().unwrap_or(old);
        if !old.eq_ignore_ascii_case(new_name) && p.alignment_stored(new_name).is_ok() {
            return Err(format!("There is already an alignment named '{new_name}'."));
        }
        let new = AlignmentData { name: Some(new_name.to_owned()), ..data.clone() };
        let templates = super::rename::templates_naming(&p, civil_engine::report_creator::Named::Alignment, &old);
        // Files and references by name; new ones written before old ones go.
        p.rename_alignment(&data, new_name)?;
        host.push_undo(&undo_cmd("RD_ALIGNRENAME"));
        let was_drawn = draw::erase_tagged(host, &draw::ALIGN_LAYERS, &Tag::alignment(&old)) > 0;
        erase_tables(host, &old);
        if was_drawn {
            draw_alignment(host, &new)?;
        }
        // A superelevation view stays where it is, under the new name (its
        // title keeps the old one until RD_SUPERVIEW is run again).
        draw::retag(host, &crate::superview::SUPER_VIEW_LAYERS, &Tag::super_view(&old), &Tag::super_view(new_name));
        // What is drawn under the old name is redrawn under the new one:
        // sample lines and section views (tagged "alignment/group") and
        // profile views (their title names the alignment). Corridors are
        // tagged by their own name and keep their geometry.
        let a = Alignment::new(&new).map_err(|e| e.to_string())?;
        for g in p.sample_groups(new_name) {
            let n = draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::sample_lines(&old, &g.name))
                + draw::erase_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&old, &g.name));
            if n > 0 {
                if let Err(e) = draw_group(host, &p, &a, &g) {
                    host.push_output(&format!("  Sample lines '{}' not redrawn: {e}", g.name));
                }
            }
        }
        for v in p.profile_views().into_iter().filter(|v| v.alignment.eq_ignore_ascii_case(new_name)) {
            if super::profile::erase_profile_view(host, &v.name) > 0 {
                draw_profile_view(host, &p, &v)?;
            }
        }
        // Section views of other alignments marking it as a crossing
        // (RD_SECTIONPROJECT ALIGN=) label it with its name.
        for v in p.section_views().into_iter().filter(|v| !v.alignment.eq_ignore_ascii_case(new_name) && v.crossings.iter().any(|c| c.alignment.eq_ignore_ascii_case(new_name))) {
            if draw::count_tagged(host, &crate::sview::SECTION_LAYERS, &Tag::section_views(&v.alignment, &v.group)) == 0 {
                continue;
            }
            let Some(g) = p.sample_groups(&v.alignment).into_iter().find(|g| g.name.eq_ignore_ascii_case(&v.group)) else { continue };
            let redrawn = load(host, &v.alignment).and_then(|other| super::corridor::redraw_group(host, &p, &other, &g, false, true));
            if let Err(e) = redrawn {
                host.push_output(&format!("  Section views of '{}/{}' not redrawn: {e}", v.alignment, v.group));
            }
        }
        // Mass haul views follow it (their record was rewritten with it).
        super::rename::redraw_mass_hauls_of(host, &p, |v| v.alignment.eq_ignore_ascii_case(new_name));
        // Volume tables too (their record was rewritten with it).
        super::rename::redraw_volume_tables_of(host, &p, |t| t.alignment.eq_ignore_ascii_case(new_name));
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: renamed '{old}' to '{new_name}'.{}", super::rename::templates_followed(&templates)));
        Ok(())
    });
}

/// Why `new` can't be an alignment's new name, if it can't: it names files
/// and folders (see `project::validate_name`: no leading '.', no '/' or
/// '\'), and the command line reads '=' as the split, a leading '#' as a
/// pick and '*' as all.
fn check_new_name(new: &str) -> Result<(), String> {
    if project::validate_name(new).is_err() {
        return Err(format!("'{new}' can't be an alignment name: it can't start with '.' or hold '/' or '\\'"));
    }
    if new.contains('=') || new.starts_with('#') || new == "*" {
        return Err(format!("'{new}' can't be an alignment name: no '=', no leading '#', not '*'"));
    }
    Ok(())
}

/// `<old> = <new>`, split at the first `=` and trimmed; both non-empty.
fn rename_args(args: &str) -> Option<(&str, &str)> {
    args.split_once('=').map(|(a, b)| (a.trim(), b.trim())).filter(|(a, b)| !a.is_empty() && !b.is_empty())
}

/// The bare `RD_ALIGNRENAME` dialog: the alignment and its new name. OK
/// dispatches `RD_ALIGNRENAME <old> = <new>`, which keeps spaces and `_`
/// as typed (the line splits at the first `=`). Empty, taken or unusable
/// names reopen the dialog with the message and the values.
struct RenameDialog {
    names: Vec<String>,
    alignment: usize,
    new_name: String,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl RenameDialog {
    fn new(names: Vec<String>) -> Self {
        // The name field opens with the current name to edit (user,
        // 2026-11-25: no name field opens blank).
        let new_name = names.first().cloned().unwrap_or_default();
        Self { names, alignment: 0, new_name, error: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Rename Alignment").width(380.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not renamed: {e}"), align_h: None });
        }
        d.with_control(DialogControl::Choice { id: "alignment".into(), label: "Alignment:".into(), options: self.names.clone(), default_index: self.alignment })
            .with_control(DialogControl::Text { id: "name".into(), label: "New name:".into(), default: self.new_name.clone() })
            .submit_label("Rename")
    }

    /// Keep the submitted values, then the line to dispatch for them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let was = self.names.get(self.alignment).cloned().unwrap_or_default();
        if let Some(DialogValue::Choice { index, .. }) = values.get("alignment") {
            if *index < self.names.len() {
                self.alignment = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.new_name = t.trim().to_owned();
        }
        // Another one chosen and the name left as the first one's: the field
        // shows the chosen one's name to edit, and asks for the new name.
        if let Some(now) = self.names.get(self.alignment) {
            if self.new_name == was && *now != was {
                self.new_name = now.clone();
                return Err(format!("type the new name for '{now}'"));
            }
        }
        let old = self.names.get(self.alignment).ok_or("no alignment chosen")?;
        let new = &self.new_name;
        if new.is_empty() {
            return Err("type a new name".into());
        }
        if old.contains('=') {
            return Err(format!("'{old}' has '=' in its name, which the rename line can't carry"));
        }
        if old.starts_with('#') {
            return Err(format!("'{old}' starts with '#', which the rename line would read as a pick"));
        }
        check_new_name(new)?;
        if new == old {
            return Err(format!("the alignment is already called '{old}'"));
        }
        // A change of case alone renames the same alignment.
        if self.names.iter().enumerate().any(|(i, n)| i != self.alignment && n.eq_ignore_ascii_case(new)) {
            return Err(format!("there is already an alignment named '{new}'"));
        }
        Ok(format!("RD_ALIGNRENAME {old} = {new}"))
    }
}

impl InteractiveCommand for RenameDialog {
    /// Hunt (pattern 1): the name field follows the list. Another
    /// alignment chosen while the field still holds the first one's name:
    /// the field shows the chosen one's name to edit (it took an OK and a
    /// reopened dialog before). A name the user typed stays.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        let Some(i) = super::dialog_rules::changed_choice(&event, "alignment", self.names.len()).filter(|_| !self.closed) else {
            return DialogActionResponse::None;
        };
        let old = self.names[self.alignment].clone();
        self.alignment = i;
        let new = self.names[i].clone();
        super::dialog_rules::follow_name(&event, "name", &old, new, &mut self.new_name).map_or(DialogActionResponse::None, DialogActionResponse::UpdateValues)
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_ALIGNRENAME  {e}. Fix the values:"),
            None => "RD_ALIGNRENAME  Rename alignment:".into(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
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

/// `*` (any run) and `?` (one character) against a whole name; case, and
/// the difference between a space and `_`, are ignored.
pub(super) fn wild_match(pattern: &str, name: &str) -> bool {
    use super::landxml_pick::norm;
    let (p, n): (Vec<char>, Vec<char>) = (norm(pattern).chars().collect(), norm(name).chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(s) = star {
            i = s + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// The alignment a `NAMES=` word means: the name itself (case ignored),
/// else the one name that differs only by spaces written as `_`.
pub(super) fn batch_name(aligns: &[String], word: &str) -> Result<String, String> {
    use super::landxml_pick::{decode, norm};
    let want = decode(word);
    if let Some(n) = aligns.iter().find(|n| n.eq_ignore_ascii_case(&want)) {
        return Ok(n.clone());
    }
    let like: Vec<&String> = aligns.iter().filter(|n| norm(n) == norm(&want)).collect();
    match like.as_slice() {
        [n] => Ok((*n).clone()),
        [] => Err(format!("No alignment named '{want}'")),
        _ => Err(format!("'{want}' could be {}", like.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" or "))),
    }
}

/// The alignments `NAMES=a,b MATCH=L*` names, in project order; `None`
/// when the arguments are not the batch form. Any unknown name, or a
/// pattern that matches nothing, refuses the lot.
pub(super) fn batch_args(p: &Project, args: &str) -> Result<Option<Vec<String>>, String> {
    let key = |w: &str, k: &str| w.get(..k.len()).filter(|h| h.eq_ignore_ascii_case(k)).map(|_| w[k.len()..].to_owned());
    if args.split_whitespace().next().is_none_or(|w| key(w, "NAMES=").is_none() && key(w, "MATCH=").is_none()) {
        return Ok(None);
    }
    let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    let mut chosen = vec![false; aligns.len()];
    let mut pick = |name: &str| {
        if let Some(i) = aligns.iter().position(|n| n == name) {
            chosen[i] = true;
        }
    };
    for w in args.split_whitespace() {
        if let Some(list) = key(w, "NAMES=") {
            let words: Vec<&str> = list.split(',').filter(|t| !t.is_empty()).collect();
            if words.is_empty() {
                return Err("NAMES= needs at least one name; nothing was deleted.".into());
            }
            for t in words {
                pick(&batch_name(&aligns, t).map_err(|e| format!("{e}; nothing was deleted."))?);
            }
        } else if let Some(pattern) = key(w, "MATCH=") {
            let pattern = super::landxml_pick::decode(&pattern);
            let hits: Vec<&String> = aligns.iter().filter(|n| wild_match(&pattern, n)).collect();
            if pattern.is_empty() || hits.is_empty() {
                return Err(format!("No alignment matches '{pattern}'; nothing was deleted."));
            }
            hits.into_iter().for_each(|n| pick(n));
        } else {
            return Err(format!("'{w}': with NAMES= or MATCH=, give only those (a name's spaces are written _); nothing was deleted."));
        }
    }
    Ok(Some(aligns.iter().zip(chosen).filter(|(_, on)| *on).map(|(n, _)| n.clone()).collect()))
}

/// A tick's words for what a delete does to the things that use the
/// alignment: offsets stop following it, the rest stay and still name it.
fn goes_with(d: &civil_engine::dependents::AlignmentDependents) -> Option<String> {
    let count = |n: usize, one: &str, many: &str| (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }));
    let left: Vec<String> = [
        count(d.profiles.len(), "profile", "profiles"),
        count(d.profile_views.len(), "profile view", "profile views"),
        count(d.sample_lines.len(), "sample line group", "sample line groups"),
        count(d.section_views.len(), "section view set", "section view sets"),
        count(d.corridors.len(), "corridor", "corridors"),
        d.superelevation.then(|| "superelevation".to_string()),
        d.rail_cant.then(|| "rail cant".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let mut parts: Vec<String> = count(d.offsets.len(), "offset", "offsets").map(|o| format!("detaches {o}")).into_iter().collect();
    if !left.is_empty() {
        parts.push(format!("leaves {}", left.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The bare `RD_ALIGNDELETE` dialog: a tick per alignment, all off, under
/// **Tick All** and **Untick All** and, for a long list, a filter that
/// follows the typing ([`super::ticklist`]). Next names what was ticked,
/// and Delete there dispatches the typed `NAMES=` form (no pick follows);
/// Cancel changes nothing.
struct AlignDeleteDialog {
    /// The project, to read what uses an alignment.
    project: Project,
    aligns: Vec<String>,
    on: Vec<bool>,
    /// What goes with each alignment.
    notes: Vec<Option<Option<String>>>,
    /// The second step is showing.
    confirm: bool,
    error: Option<String>,
    /// OK or Cancel was given (see `AlignTicksDialog`).
    closed: bool,
}

impl AlignDeleteDialog {
    /// Names and "used by" lines the confirmation spells out.
    const CONFIRM_NAMES: usize = 60;
    const CONFIRM_LINES: usize = 12;

    /// `None` when the project has no named alignments.
    fn from_project(p: &Project) -> Option<Self> {
        let aligns: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
        if aligns.is_empty() {
            return None;
        }
        let n = aligns.len();
        let mut d = Self {
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            aligns,
            on: vec![false; n],
            notes: vec![None; n],
            confirm: false,
            error: None,
            closed: false,
        };
        d.read_notes();
        Some(d)
    }

    /// Every alignment: all are listed at once, one per line (user,
    /// 2026-11-25).
    fn listed(&self) -> Vec<usize> {
        (0..self.aligns.len()).collect()
    }

    /// A row's tick: its control id and its label (what the delete does to
    /// the things that use it, in brackets).
    fn tick(&self, i: usize) -> (String, String) {
        let label = match self.notes[i].as_ref().and_then(|n| n.as_ref()) {
            Some(note) => format!("{} ({note})", self.aligns[i]),
            None => self.aligns[i].clone(),
        };
        (format!("A{i}"), label)
    }

    fn ticked(&self) -> Vec<&str> {
        self.aligns.iter().zip(&self.on).filter(|(_, on)| **on).map(|(n, _)| n.as_str()).collect()
    }

    /// Read what goes with the listed rows (once each: it reads the project).
    fn read_notes(&mut self) {
        for i in self.listed() {
            if self.notes[i].is_none() {
                self.notes[i] = Some(goes_with(&self.project.core().alignment_dependents(&self.aligns[i])));
            }
        }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Delete Alignments").width(760.0);
        let info = |text: String| DialogControl::InfoText { text, align_h: None };
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        if self.confirm {
            return self.confirm_lines().into_iter().fold(d, |d, l| d.with_control(info(l))).submit_label("Delete");
        }
        d = d.with_control(info("Tick the alignments to delete from the project and the drawing. Their files are kept in align/deleted/.".into())).with_row(super::ticklist::buttons());
        if let Some(filter) = super::ticklist::filter(self.on.len()) {
            d = d.with_control(filter);
        }
        if let Some(status) = super::ticklist::status(&self.on) {
            d = d.with_control(status);
        }
        let ticks = self.listed().into_iter().map(|i| {
            let (id, label) = self.tick(i);
            (id, label, self.on[i])
        });
        for row in tick_rows(ticks.collect()) {
            d = d.with_control(row);
        }
        d.submit_label("Next")
    }

    /// The second step's text: how many, which, and what uses them.
    fn confirm_lines(&self) -> Vec<String> {
        let names = self.ticked();
        let n = names.len();
        let mut list: Vec<String> = names.iter().take(Self::CONFIRM_NAMES).map(|s| s.to_string()).collect();
        if n > list.len() {
            list.push(format!("and {} more", n - list.len()));
        }
        let mut out = vec![
            format!("Delete {n} alignment{} from the project and the drawing? The files are kept in align/deleted/.", if n == 1 { "" } else { "s" }),
            list.join(", "),
        ];
        if n > Self::CONFIRM_NAMES {
            out.push("Offsets that follow them keep their shape and stop following. Their profiles, views, sample lines and corridors stay in the project, still naming them.".into());
            return out;
        }
        let used: Vec<String> = names
            .iter()
            .filter_map(|name| {
                // An offset that is going too is not worth a word.
                let users: Vec<String> = alignment_users(&self.project, name).into_iter().filter(|u| !names.iter().any(|g| *u == format!("offset '{g}' (follows it)"))).collect();
                (!users.is_empty()).then(|| format!("'{name}' is used by {}.", users.join(", ")))
            })
            .collect();
        if used.is_empty() {
            out.push("Nothing else in the project uses them.".into());
        } else {
            out.push("Offsets stop following and keep their shape; the rest stay, still naming the deleted alignment:".into());
            out.extend(used.iter().take(Self::CONFIRM_LINES).cloned());
            if used.len() > Self::CONFIRM_LINES {
                out.push(format!("and {} more alignments with something that uses them.", used.len() - Self::CONFIRM_LINES));
            }
        }
        out
    }

    /// The typed line for the ticks as they stand.
    fn line(&self) -> Result<String, String> {
        let names = self.ticked();
        if names.is_empty() {
            return Err("tick at least one alignment".into());
        }
        let mut words = Vec::new();
        for n in names {
            let word = super::landxml_pick::encode(n);
            // Two names that differ only by a space and `_` can't both ride.
            if batch_name(&self.aligns, &word).ok().as_deref() != Some(n) {
                return Err(format!("'{n}': the typed line can't carry this alignment's name; rename it first (RD_ALIGNRENAME)"));
            }
            words.push(word);
        }
        Ok(format!("RD_ALIGNDELETE NAMES={}", words.join(",")))
    }

    /// Keep the submitted ticks. `Ok(true)` moves to the confirmation.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        for i in 0..self.aligns.len() {
            if let Some(DialogValue::Bool(x)) = values.get(&format!("A{i}")) {
                self.on[i] = *x;
            }
        }
        self.line().map(|_| true)
    }
}

impl InteractiveCommand for AlignDeleteDialog {
    fn prompt(&self) -> String {
        match (&self.error, self.confirm) {
            (Some(e), _) => format!("RD_ALIGNDELETE  {e}. Fix the values:"),
            (None, false) => "RD_ALIGNDELETE  Tick the alignments to delete:".into(),
            (None, true) => format!("RD_ALIGNDELETE  Confirm the delete of {}:", plural(self.ticked().len(), "alignment")),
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
    /// Tick All, Untick All and the filter change the open list.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.confirm || self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let rows: Vec<(String, String)> = self.listed().into_iter().map(|i| self.tick(i)).collect();
        super::ticklist::answer(&event, &rows, &mut self.on)
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        if self.confirm {
            return match self.line() {
                Ok(line) => {
                    self.closed = true;
                    CommandStep::Dispatch(line)
                }
                Err(e) => {
                    self.error = Some(e);
                    self.confirm = false;
                    CommandStep::NeedPoint
                }
            };
        }
        match self.take(&values) {
            Ok(confirm) => {
                self.error = None;
                self.confirm = confirm;
                self.read_notes();
            }
            Err(e) => self.error = Some(e),
        }
        CommandStep::NeedPoint
    }
}

/// Remove one alignment from the project: its files move to
/// `align/deleted/`, and the offsets that followed it keep their geometry
/// and stop following. Returns where it is kept and the followers.
///
/// The delete is a save in the project's version history (as the editor
/// window's Delete and the surface and corridor deletes are), so `RD_RESTORE
/// LIST` shows it and a Restore puts the alignment back. The corridors that
/// use the alignment stay, marked out of date: Rebuild and Export to RME
/// then both try them and both say they need their alignment
/// (`needs_its_alignment`), where one said "up to date" and the other "out
/// of date".
fn delete_in_project(p: &Project, name: &str) -> Result<(std::path::PathBuf, Vec<String>), String> {
    let corridors = p.core().alignment_dependents(name).corridors;
    let done = civil_engine::history::apply_delete(&p.core(), name, "RD_ALIGNDELETE")?.applied;
    for c in &corridors {
        let _ = civil_engine::corridor_state::mark_out_of_date(&p.dir, c, &format!("Alignment '{}' was deleted", done.name));
    }
    Ok((done.bin, done.unlinked))
}

/// What Delete Alignment leaves in the project for one alignment: the
/// things that still name it (DEFAULT, leader 2026-12-02: they are kept, as
/// documented, and the result says so). Read before the delete.
struct LeftBehind {
    name: String,
    deps: civil_engine::dependents::AlignmentDependents,
    view_frames: Vec<String>,
}

impl LeftBehind {
    fn read(p: &Project, name: &str) -> Self {
        let view_frames = p.view_frame_groups().into_iter().filter(|g| g.alignment.eq_ignore_ascii_case(name)).map(|g| g.name).collect();
        Self { name: name.to_owned(), deps: p.core().alignment_dependents(name), view_frames }
    }

    /// `2 profiles (EG, FG)`, … for each kind left, in the order of the
    /// tick list's words.
    fn kinds(&self) -> Vec<String> {
        let d = &self.deps;
        [
            (&d.profiles, "profile", "profiles"),
            (&d.profile_views, "profile view", "profile views"),
            (&d.sample_lines, "sample line group", "sample line groups"),
            (&d.section_views, "section view set", "section view sets"),
            (&d.corridors, "corridor", "corridors"),
            (&self.view_frames, "view frame group", "view frame groups"),
        ]
        .into_iter()
        .filter(|(names, _, _)| !names.is_empty())
        .map(|(names, one, many)| {
            let mut shown: Vec<String> = names.iter().take(NAMES_SHOWN).cloned().collect();
            if names.len() > shown.len() {
                shown.push(format!("and {} more", names.len() - shown.len()));
            }
            format!("{} {} ({})", names.len(), if names.len() == 1 { one } else { many }, shown.join(", "))
        })
        .collect()
    }
}

/// The lines a delete ends with when it left something: what, per
/// alignment, then once what they wait for and how to remove them instead.
/// `last` is true when the delete just made is the newest save (a single
/// delete), so Take Back Last Save undoes it.
fn left_behind_lines(left: &[LeftBehind], last: bool) -> Vec<String> {
    let left: Vec<&LeftBehind> = left.iter().filter(|l| !l.kinds().is_empty()).collect();
    if left.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<String> = left.iter().map(|l| format!("  Left in the project, still naming '{}': {}.", l.name, l.kinds().join("; "))).collect();
    let has = |f: fn(&LeftBehind) -> bool| left.iter().any(|l| f(l));
    // Delete Corridor and Delete View Frames list these by their own names.
    // Profiles, views and sample lines are listed under their alignment, so
    // no button reaches them while it is gone.
    let mut ways: Vec<&str> = Vec::new();
    if has(|l| !l.deps.corridors.is_empty()) {
        ways.push("corridors with RD_CORRDELETE");
    }
    if has(|l| !l.view_frames.is_empty()) {
        ways.push("view frames with RD_VIEWFRAMES DELETE");
    }
    let under = has(|l| !l.deps.profiles.is_empty() || !l.deps.profile_views.is_empty() || !l.deps.sample_lines.is_empty() || !l.deps.section_views.is_empty());
    let back = if last { "RD_RESTORE LAST brings it back" } else { "RD_RESTORE LAST brings the last one back (for the others, type RD_RESTORE LIST)" };
    let corridors = if has(|l| !l.deps.corridors.is_empty()) { " A corridor among them is out of date and can't be rebuilt until then." } else { "" };
    let mut how = String::new();
    if !ways.is_empty() {
        how.push_str(&format!(" To remove them instead: {}.", ways.join("; ")));
    }
    if under {
        how.push_str(" Profiles, views and sample lines are listed under their alignment: to delete them, bring it back, delete them, then delete it again.");
    }
    out.push(say_the_buttons(&format!(
        "  They do nothing until an alignment of that name is in the project again: {back}, and a new alignment given the name takes them over.{corridors}{how}"
    )));
    out
}

/// Erase a deleted alignment's drawing: its plan, its tables, and its
/// superelevation view, which has nothing left to rebuild it from and no
/// other command could erase.
fn erase_deleted(host: &mut dyn HostApi, name: &str) {
    draw::erase_tagged(host, &draw::ALIGN_LAYERS, &Tag::alignment(name));
    draw::erase_tagged(host, &crate::superview::SUPER_VIEW_LAYERS, &Tag::super_view(name));
    erase_tables(host, name);
}

/// The batch form: every named alignment goes as the single delete takes
/// one, in one undo group, with one summary line.
fn delete_batch(host: &mut dyn HostApi, p: &Project, names: &[String]) -> Result<(), String> {
    // Data references (`MATCH=*` takes them too) are skipped up front and
    // named in the summary; a set of nothing but references refuses, as the
    // single delete does, rather than stopping halfway.
    let core = p.core();
    let (refs, names): (Vec<String>, Vec<String>) = names.iter().cloned().partition(|n| core.reference_of(civil_engine::datarefs::RefKind::Alignment, None, n).is_some());
    if names.is_empty() {
        if let Some(first) = refs.first() {
            core.refuse_referenced(civil_engine::datarefs::RefKind::Alignment, None, first).map_err(|e| format!("{e}; nothing was deleted."))?;
        }
    }
    let names = names.as_slice();
    let (mut done, mut kept, mut failed) = (Vec::new(), None, None);
    let mut left = Vec::new();
    for name in names {
        let leaves = LeftBehind::read(p, name);
        match delete_in_project(p, name) {
            Ok((path, freed)) => {
                // A follower that is going too needs no word.
                for child in freed.iter().filter(|c| !names.iter().any(|n| n.eq_ignore_ascii_case(c))) {
                    host.push_output(&format!("  {child} no longer follows '{name}'."));
                }
                kept = Some(path);
                done.push(name.as_str());
                left.push(leaves);
            }
            Err(e) => {
                failed = Some(e);
                break;
            }
        }
    }
    if !done.is_empty() {
        host.push_undo(&undo_cmd("RD_ALIGNDELETE"));
        for name in &done {
            erase_deleted(host, name);
        }
        host.bump_geometry();
        host.set_dirty();
        let mut list: Vec<String> = done.iter().take(20).map(|n| format!("'{n}'")).collect();
        if done.len() > list.len() {
            list.push(format!("and {} more", done.len() - list.len()));
        }
        host.push_info(&format!(
            "Civil-OCS: deleted {} alignment{} (kept in {}): {}.{}",
            done.len(),
            if done.len() == 1 { "" } else { "s" },
            kept.unwrap_or_default().display(),
            list.join(", "),
            super::batch_delete::skipped_refs_note(&refs)
        ));
        for line in left_behind_lines(&left, done.len() == 1) {
            host.push_output(&line);
        }
    }
    match failed {
        Some(e) => Err(format!("{e} Stopped after {} of {}.", done.len(), names.len())),
        None => Ok(()),
    }
}

/// `RD_ALIGNDELETE <name>`: remove an alignment from the project and the
/// drawing. Its files move to `align/deleted/` (no undo for files).
/// Offsets that followed it keep their geometry and stop following.
/// `NAMES=a,b,c` and `MATCH=L*` delete several in one undo group (a name's
/// spaces are written `_`, a comma `%2C`); an unknown name refuses them
/// all. With no name, a dialog ticks them and asks once more.
pub fn align_delete(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match AlignDeleteDialog::from_project(&p) {
                Some(mut d) => {
                    // The alignment selected in the drawing is ticked
                    // (batch 5); the delete still asks once more.
                    let selection = super::dialog_rules::selection();
                    if let Some(i) = selection.alignment.filter(|_| selection.alignment_pick.is_some()).and_then(|a| d.aligns.iter().position(|n| n.eq_ignore_ascii_case(&a))) {
                        d.on[i] = true;
                    }
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no alignments to delete.", p.name)),
            };
        }
        if !args.starts_with('#') {
            let p = project::current(host)?;
            if let Some(names) = batch_args(&p, args)? {
                return delete_batch(host, &p, &names);
            }
        }
        let name = alignment_arg(host, args)?;
        let p = project::current(host)?;
        let data = p.alignment(&name)?;
        let name = data.name.clone().unwrap_or(name);
        let left = LeftBehind::read(&p, &name);
        let (kept, freed) = delete_in_project(&p, &name)?;
        for child in freed {
            host.push_output(&format!("  {child} no longer follows '{name}'."));
        }
        host.push_undo(&undo_cmd("RD_ALIGNDELETE"));
        erase_deleted(host, &name);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!("Civil-OCS: deleted '{name}' (kept in {}).", kept.display()));
        for line in left_behind_lines(&[left], true) {
            host.push_output(&line);
        }
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::{dispatched, line, picked};
    use ocs_plugin_api::host::{CadDocumentReader, Document, DocumentReader, ExtendedDataRecord};

    /// A temp project holding straight alignments of these names.
    fn delete_project(tag: &str, names: &[&str]) -> Project {
        use civil_engine::alignment::build::{from_pis, Pi};
        let p = crate::project::tests::temp_project(tag);
        for n in names {
            let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None)];
            p.save_alignment(&AlignmentData { name: Some(n.to_string()), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        p
    }

    /// What a test does with the open list.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum DeleteThen {
        /// Press Next.
        Delete,
        /// Press Tick All (`true`) or Untick All, with the filter as typed.
        Shown(bool),
    }

    /// Set `ticks` (by name), type `filter`, then press what `then` says.
    fn delete_submit(d: &mut AlignDeleteDialog, ticks: &[(&str, bool)], filter: &str, then: DeleteThen) -> CommandStep {
        use super::super::ticklist;
        let mut v: std::collections::HashMap<String, DialogValue> = d.listed().into_iter().map(|i| (format!("A{i}"), DialogValue::Bool(ticks.iter().find(|(n, _)| *n == d.aligns[i]).map_or(d.on[i], |(_, on)| *on)))).collect();
        v.insert(ticklist::FILTER.into(), DialogValue::Text(filter.into()));
        match then {
            DeleteThen::Delete => d.on_dialog_response(DialogResponse::Submitted(v)),
            DeleteThen::Shown(to) => {
                let r = d.on_dialog_action(ticklist::event(if to { ticklist::TICK_ALL } else { ticklist::UNTICK_ALL }, None, v));
                assert!(matches!(r, ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(_)), "{r:?}");
                CommandStep::NeedPoint
            }
        }
    }

    fn tick_labels(def: &DialogDef) -> Vec<(String, bool)> {
        fn walk(c: &DialogControl, out: &mut Vec<(String, bool)>) {
            match c {
                DialogControl::Checkbox { label, default, .. } => out.push((label.clone(), *default)),
                DialogControl::Row { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        def.rows.iter().flat_map(|r| r.controls.iter()).for_each(|c| walk(c, &mut out));
        out
    }

    fn info_text(def: &DialogDef) -> String {
        def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c { DialogControl::InfoText { text, .. } => Some(text.as_str()), _ => None }).collect::<Vec<_>>().join("\n")
    }

    /// Nothing is ticked at first; the filter and Tick All tick the L's,
    /// the second step names them, and Delete there
    /// dispatches the typed NAMES= form (no pick follows).
    #[test]
    fn align_delete_dialog() {
        let p = delete_project("aligndeletedlg", &["L1", "L2", "L 3", "Main St", "A,B"]);
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Delete Alignments", "Next"));
        let ticks = tick_labels(&def);
        assert_eq!(ticks.len(), 5);
        assert!(ticks.iter().all(|(_, on)| !on), "all unticked: {ticks:?}");
        // OK with nothing ticked is refused in the dialog.
        assert!(matches!(delete_submit(&mut d, &[], "", DeleteThen::Delete), CommandStep::NeedPoint));
        assert!(d.error.is_some() && !d.confirm && info_text(&d.modal_dialog().unwrap()).contains("tick at least one"));
        // The list has two buttons, one help line and no choice of what
        // the button does.
        assert_eq!(super::super::ticklist::controls(&def), [super::super::ticklist::TICK_ALL, super::super::ticklist::UNTICK_ALL]);
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })));
        assert_eq!(info_text(&def), "Tick the alignments to delete from the project and the drawing. Their files are kept in align/deleted/.");
        // Typing in the filter hides the other names and ticks nothing.
        let typed = d.on_dialog_action(super::super::ticklist::event(super::super::ticklist::FILTER, Some("l*"), Default::default()));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(shown) = typed else { panic!("{typed:?}") };
        let mut shown: Vec<String> = shown.into_iter().filter(|(_, v)| *v == DialogValue::Visible(true)).map(|(k, _)| d.aligns[k.trim_start_matches('A').trim_end_matches(":visible").parse::<usize>().unwrap()].clone()).collect();
        shown.sort();
        assert_eq!(shown, ["L 3", "L1", "L2"]);
        assert!(!d.confirm && d.ticked().is_empty());
        // Tick All ticks the shown ones; then one by hand with the filter off.
        assert!(matches!(delete_submit(&mut d, &[], "L*", DeleteThen::Shown(true)), CommandStep::NeedPoint));
        assert_eq!(d.ticked().len(), 3);
        assert_eq!(tick_labels(&d.modal_dialog().unwrap()).iter().filter(|(_, on)| *on).count(), 3);
        assert!(matches!(delete_submit(&mut d, &[("A,B", true), ("L2", false)], "", DeleteThen::Delete), CommandStep::NeedPoint));
        // The confirmation: the count and the names, nothing deleted yet.
        assert!(d.confirm);
        let def = d.modal_dialog().unwrap();
        assert_eq!(def.submit_label, "Delete");
        let text = info_text(&def);
        assert!(text.contains("Delete 3 alignments") && text.contains("L1") && text.contains("L 3") && text.contains("A,B") && !text.contains("L2"), "{text}");
        assert!(tick_labels(&def).is_empty());
        assert_eq!(p.alignments().len(), 5);
        let line = dispatched(d.on_dialog_response(DialogResponse::Submitted(Default::default())));
        let mut words: Vec<&str> = line.strip_prefix("RD_ALIGNDELETE NAMES=").unwrap().split(',').collect();
        words.sort();
        assert_eq!(words, ["A%2CB", "L1", "L_3"]);
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // The line names what was ticked, to the typed command's reading.
        let mut got = batch_args(&p, line.strip_prefix("RD_ALIGNDELETE ").unwrap()).unwrap().unwrap();
        got.sort();
        assert_eq!(got, ["A,B", "L 3", "L1"]);
    }

    /// Cancel at either step ends with nothing dispatched.
    #[test]
    fn align_delete_dialog_cancel() {
        let p = delete_project("aligndeletecancel", &["A", "B"]);
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        assert!(matches!(delete_submit(&mut d, &[("A", true)], "", DeleteThen::Delete), CommandStep::NeedPoint));
        assert!(d.confirm && info_text(&d.modal_dialog().unwrap()).contains("Delete 1 alignment from"));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert_eq!(p.alignments().len(), 2);
    }

    /// More names than a dialog holds: the pages are choices, and a page's
    /// ticks survive a visit to another page.
    #[test]
    fn align_delete_dialog_pages() {
        let names: Vec<String> = (1..=35).map(|i| format!("R{i:02}")).collect();
        let p = delete_project("aligndeletepages", &names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        // All 35 at once, one per line, with no page choice (user, 2026-11-25).
        assert_eq!(tick_labels(&d.modal_dialog().unwrap()).len(), 35);
        assert!(!d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Row { .. } | DialogControl::Choice { .. })), "no row packs several ticks, and no page choice");
        assert!(super::super::ticklist::controls(&d.modal_dialog().unwrap()).contains(&super::super::ticklist::FILTER.to_string()), "a long list has the filter");
        let first = d.aligns[d.listed()[0]].clone();
        let last = d.aligns[d.listed()[34]].clone();
        assert!(matches!(delete_submit(&mut d, &[(&first, true), (&last, true)], "", DeleteThen::Delete), CommandStep::NeedPoint));
        assert!(d.confirm);
        assert_eq!(d.ticked(), [first.as_str(), last.as_str()]);
        // Untick everything from a fresh list.
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        delete_submit(&mut d, &[], "", DeleteThen::Shown(true));
        assert_eq!(d.ticked().len(), 35);
        delete_submit(&mut d, &[], "R0?", DeleteThen::Shown(false));
        assert_eq!(d.ticked().len(), 26);
        delete_submit(&mut d, &[], "", DeleteThen::Shown(false));
        assert!(d.ticked().is_empty());
    }

    /// With no alignments there is no dialog.
    #[test]
    fn align_delete_dialog_needs_alignments() {
        let p = crate::project::tests::temp_project("aligndeletedlg0");
        assert!(AlignDeleteDialog::from_project(&p).is_none());
    }

    #[test]
    fn align_delete_wildcards_and_row_notes() {
        for (pattern, name, want) in [("L*", "l12", true), ("L*", "AL1", false), ("*", "x", true), ("L?", "L1", true), ("L?", "L12", false), ("*St", "Main St", true), ("Main_S?", "main st", true), ("a*b*c", "aXbYc", true), ("a*b*c", "aXbY", false), ("", "x", false)] {
            assert_eq!(wild_match(pattern, name), want, "{pattern} on {name}");
        }
        let d = civil_engine::dependents::AlignmentDependents { offsets: vec!["O".into()], profiles: vec!["EG".into(), "FG".into()], corridors: vec!["C".into()], superelevation: true, ..Default::default() };
        assert_eq!(goes_with(&d).as_deref(), Some("detaches 1 offset; leaves 2 profiles, 1 corridor, superelevation"));
        assert_eq!(goes_with(&Default::default()), None);
    }

    /// The typed batch names: unknown or ambiguous refuses, the plain name
    /// form is not read as a batch.
    #[test]
    fn align_delete_batch_names() {
        let p = delete_project("aligndeletenames", &["L1", "L 2", "L_2", "Main St"]);
        assert_eq!(batch_args(&p, "Main St").unwrap(), None);
        assert_eq!(batch_args(&p, "names=main_st,l1").unwrap().unwrap().len(), 2);
        assert_eq!(batch_args(&p, "NAMES=L_2").unwrap().unwrap(), ["L_2"]);
        assert!(batch_args(&p, "NAMES=L1,Nope").unwrap_err().contains("No alignment named 'Nope'"));
        assert!(batch_args(&p, "MATCH=Q*").unwrap_err().contains("nothing was deleted"));
        assert!(batch_args(&p, "MATCH=L* Main St").is_err());
        assert_eq!(batch_args(&p, "MATCH=L* NAMES=Main_St").unwrap().unwrap().len(), 4);
        // 'L 2' beside 'L_2': the tick list can't write it, and says so.
        let mut d = AlignDeleteDialog::from_project(&p).unwrap();
        assert!(matches!(delete_submit(&mut d, &[("L 2", true)], "", DeleteThen::Delete), CommandStep::NeedPoint));
        assert!(!d.confirm && d.error.as_deref().is_some_and(|e| e.contains("can't carry")), "{:?}", d.error);
    }

    /// RD_ALIGNOFFSET's point: right is positive, to the millimetre.
    #[test]
    fn offset_through_point() {
        let a = line(0.0); // due north from (0, 0)
        assert_eq!(offset_through(&a, Point::new(100.0, 5.0004)), Some(5.0));
        assert_eq!(offset_through(&a, Point::new(100.0, -2.5)), Some(-2.5));
        assert_eq!(offset_through(&a, Point::new(100.0, 0.0)), None);
    }

    /// An offset dialog over straight north-running alignments, as [`line`].
    fn offset_dialog(names: &[&str]) -> OffsetDialog {
        let aligns = names
            .iter()
            .map(|n| {
                let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
                ((*n).to_owned(), AlignmentData { name: Some((*n).to_owned()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() })
            })
            .collect();
        OffsetDialog::new(aligns)
    }

    fn submit(d: &mut OffsetDialog, alignment: usize, offset: &str, side: usize, from: &str, to: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: alignment, text: d.aligns[alignment].0.clone() });
        v.insert("offset".to_string(), DialogValue::Text(offset.into()));
        v.insert("side".to_string(), DialogValue::Choice { index: side, text: SIDES[side].into() });
        v.insert("from".to_string(), DialogValue::Text(from.into()));
        v.insert("to".to_string(), DialogValue::Text(to.into()));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn rename_submit(d: &mut RenameDialog, alignment: usize, name: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: alignment, text: d.names[alignment].clone() });
        v.insert("name".to_string(), DialogValue::Text(name.into()));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn rename_open() -> RenameDialog {
        RenameDialog::new(vec!["Main St".into(), "Side_Rd".into(), "Ring Road".into()])
    }

    fn rename_shown(def: &DialogDef) -> (usize, String) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let index = controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, .. } if id == "alignment" => Some(*default_index),
            _ => None,
        });
        let name = controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "name" => Some(default.clone()),
            _ => None,
        });
        (index.expect("alignment Choice"), name.expect("name Text"))
    }

    /// The dialog lists the alignments, first chosen, with a blank name.
    #[test]
    fn rename_dialog_fill() {
        let d = rename_open();
        let def = d.modal_dialog().expect("open");
        let options = def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { options, .. } => Some(options.clone()),
            _ => None,
        });
        assert_eq!(options.unwrap(), ["Main St", "Side_Rd", "Ring Road"]);
        assert_eq!(rename_shown(&def), (0, "Main St".to_string()), "opens with the current name");
        assert!(matches!(d.prompt().as_str(), "RD_ALIGNRENAME  Rename alignment:"));
    }

    /// OK dispatches the typed form, which reads back to the same old and
    /// new names, spaces and `_` included; a change of case alone is a
    /// rename. Closed, the dialog is not offered again.
    #[test]
    fn rename_dialog_renames() {
        for (i, new, old) in [
            (0, "Main Street", "Main St"),
            (1, "  Side Road_2 ", "Side_Rd"),
            (2, "ring road", "Ring Road"),
            (0, "A  B_C", "Main St"),
        ] {
            let mut d = rename_open();
            let line = dispatch_of(rename_submit(&mut d, i, new));
            let args = line.strip_prefix("RD_ALIGNRENAME ").expect(&line);
            assert_eq!(rename_args(args), Some((old, new.trim())), "{line}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    /// Empty, taken, same or unusable names reopen with the message and
    /// the values kept; Cancel ends.
    #[test]
    fn rename_dialog_refuses() {
        for (i, new, err) in [
            (0, "  ", "type a new name"),
            (0, "side_rd", "already an alignment named 'side_rd'"),
            (1, "Ring Road", "already an alignment named 'Ring Road'"),
            (2, "Ring Road", "already called 'Ring Road'"),
            (0, "A=B", "'A=B' can't be an alignment name"),
            (0, "#1F", "'#1F' can't be"),
            (0, "#old", "'#old' can't be"),
            (0, "*", "'*' can't be"),
            (0, "..", "'..' can't be an alignment name"),
            (0, ".x", "'.x' can't be an alignment name"),
            (0, "A/B", "'A/B' can't be an alignment name"),
            (0, "A\\B", "'A\\B' can't be an alignment name"),
        ] {
            let mut d = rename_open();
            assert!(matches!(rename_submit(&mut d, i, new), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(d.prompt().contains(err));
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(rename_shown(&def), (i, new.trim().to_owned()));
        }
        // An old name with '=' can't go on the line.
        let mut d = RenameDialog::new(vec!["A=B".into()]);
        assert!(matches!(rename_submit(&mut d, 0, "C"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'A=B' has '='"));
        // Nor one with a leading '#' (read as a pick).
        let mut d = RenameDialog::new(vec!["#old".into()]);
        assert!(matches!(rename_submit(&mut d, 0, "C"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'#old' starts with '#'"));

        let mut d = rename_open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// A project with Main (used by profiles, views, corridors…), Off,
    /// Other, plus names that must round-trip and ones that can't.
    fn split_project(tag: &str) -> Project {
        use crate::project::tests::{populate, temp_project};
        let p = temp_project(tag);
        populate(&p, "Main");
        let other = p.alignment("Other").unwrap();
        for n in ["Side_Rd", "Ring Road", "A  B", "X #1", "Road K=1", "Road force", "Taken", "Taken 2"] {
            p.save_alignment(&AlignmentData { name: Some(n.into()), ..other.clone() }).unwrap();
        }
        p
    }

    fn split_index(d: &SplitDialog, name: &str) -> usize {
        (0..d.items.len()).find(|&i| d.name(i) == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    fn split_submit(d: &mut SplitDialog, name: &str, station: &str, force: bool) -> CommandStep {
        let i = split_index(d, name);
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: i, text: name.into() });
        v.insert("station".to_string(), DialogValue::Text(station.into()));
        v.insert("force".to_string(), DialogValue::Bool(force));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn split_shown(def: &DialogDef) -> (usize, String, bool) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let i = controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, .. } if id == "alignment" => Some(*default_index),
            _ => None,
        });
        let sta = controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == "station" => Some(default.clone()),
            _ => None,
        });
        let force = controls.iter().find_map(|c| match c {
            DialogControl::Checkbox { id, default, .. } if id == "force" => Some(*default),
            _ => None,
        });
        (i.unwrap(), sta.unwrap(), force.unwrap())
    }

    /// Every alignment is offered, the first chosen, no station, FORCE off
    /// and explained.
    #[test]
    fn split_dialog_fill() {
        let p = split_project("splitfill");
        let d = SplitDialog::from_project(&p);
        let def = d.modal_dialog().expect("open");
        let mut names: Vec<String> = (0..d.items.len()).map(|i| d.name(i).to_owned()).collect();
        names.sort();
        assert_eq!(names, self::names(&p));
        assert_eq!(split_shown(&def), (0, String::new(), false));
        let main = split_index(&d, "Main");
        assert!(d.items[main].1.iter().any(|u| u.contains("profile 'FG'")));
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Checkbox { label, .. } if label == "Split even if other objects use it")));
        assert_eq!(d.prompt(), "RD_ALIGNSPLIT  Split alignment:");
    }

    /// OK dispatches the typed form; it reads back to the same name,
    /// station and flag, and splits in the project. Closed, the dialog
    /// is not offered again.
    #[test]
    fn split_dialog_splits() {
        let p = split_project("splitline");
        for (name, sta, at) in [("Off", "0+040", 40.0), ("Side_Rd", " 25.5 ", 25.5), ("Ring Road", "60", 60.0)] {
            let mut d = SplitDialog::from_project(&p);
            let line = dispatch_of(split_submit(&mut d, name, sta, false));
            let l = split_line(line.strip_prefix("RD_ALIGNSPLIT ").expect(&line)).unwrap();
            assert_eq!((l.name.as_str(), l.at, l.force, l.hex), (name, at, false, None), "{line}");
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            let (one, two, _) = split_in_project(&p, &l.name, l.at, l.force).unwrap();
            assert_eq!((one.name.unwrap(), two.name.unwrap()), (format!("{name} 1"), format!("{name} 2")));
        }
    }

    /// Main is used: without FORCE it reopens saying so (nothing done);
    /// ticked, the line carries FORCE and the split goes through.
    #[test]
    fn split_dialog_force() {
        let p = split_project("splitforcedlg");
        let mut d = SplitDialog::from_project(&p);
        assert!(matches!(split_submit(&mut d, "Main", "40", false), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("'Main' is used by") && e.contains("profile 'FG'") && e.contains("Tick 'Split even if other objects use it'"), "{e}");
        assert_eq!(split_shown(&d.modal_dialog().unwrap()), (split_index(&d, "Main"), "40".into(), false));
        assert!(p.alignment("Main").is_ok());
        let line = dispatch_of(split_submit(&mut d, "Main", "40", true));
        assert_eq!(line, "RD_ALIGNSPLIT Main AT=40 FORCE");
        let l = split_line(line.strip_prefix("RD_ALIGNSPLIT ").unwrap()).unwrap();
        assert_eq!((l.name.as_str(), l.force), ("Main", true));
        split_in_project(&p, &l.name, l.at, l.force).unwrap();
        assert!(p.alignment("Main 1").is_ok());
    }

    /// Bad stations, names the line can't carry and taken part names
    /// reopen with the message and the values kept; Cancel ends.
    #[test]
    fn split_dialog_refuses() {
        let p = split_project("splitrefuse");
        for (name, sta, err) in [
            ("Off", "", "type the station"),
            ("Off", "abc", "'abc' is not a station"),
            ("Off", "200", "is not inside the alignment"),
            ("Off", "0", "is not inside the alignment"),
            ("A  B", "40", "doubled, leading or trailing spaces"),
            ("X #1", "40", "read as a pick"),
            ("Road K=1", "40", "read as an option"),
            ("Road force", "40", "read as the flag"),
            ("Taken", "40", "already an alignment named 'Taken 2'"),
        ] {
            let mut d = SplitDialog::from_project(&p);
            assert!(matches!(split_submit(&mut d, name, sta, true), CommandStep::NeedPoint), "{name} {sta}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(d.prompt().contains(err));
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(split_shown(&def), (split_index(&d, name), sta.trim().to_owned(), true));
        }
        let before = names(&p);
        let mut d = SplitDialog::from_project(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert_eq!(names(&p), before);
    }

    /// The typed path's check, run before any lookup or file move: names
    /// that would be paths outside the alignment's own files, or that the
    /// line reads otherwise, are refused with an alignment message.
    #[test]
    fn rename_typed_refuses_names() {
        for line in ["Main St = ..", "Main St = .x", "Main St = A/B", "Main St = A\\B", "Main St = #old", "Main St = *", "Main St = a = b"] {
            let (_, new) = rename_args(line).unwrap();
            let e = check_new_name(new).unwrap_err();
            assert!(e.contains(&format!("'{new}' can't be an alignment name")), "{e}");
            assert!(!e.contains("project"), "{e}");
        }
        for new in ["Main Street", "Side Road_2", "A.1", "B-2"] {
            assert_eq!(check_new_name(new), Ok(()), "{new}");
        }
    }

    fn dispatch_of(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    fn labels_submit(d: &mut LabelsDialog, edits: &[(&str, DialogValue)]) -> CommandStep {
        let mut v: std::collections::HashMap<String, DialogValue> = std::collections::HashMap::new();
        for (i, (key, ..)) in LABEL_NUMBERS.iter().enumerate() {
            v.insert(key.to_ascii_lowercase(), DialogValue::Text(d.numbers[i].clone()));
        }
        for (i, (key, ..)) in LABEL_FLAGS.iter().enumerate() {
            v.insert(key.to_ascii_lowercase(), DialogValue::Bool(d.flags[i]));
        }
        for (i, (key, ..)) in LABEL_COLORS.iter().enumerate() {
            v.insert(key.to_ascii_lowercase(), DialogValue::Choice { index: d.colors[i], text: COLOR_CHOICES[d.colors[i]].into() });
            if d.colors[i] == COLOR_OTHER {
                v.insert(format!("{}_n", key.to_ascii_lowercase()), DialogValue::Text(d.color_numbers[i].clone()));
            }
        }
        v.insert("staformat".into(), DialogValue::Text(d.staformat.clone()));
        v.insert("default".into(), DialogValue::Bool(false));
        if !d.alignments.is_empty() {
            v.insert("alignment".into(), DialogValue::Choice { index: d.shown, text: String::new() });
        }
        for (k, val) in edits {
            v.insert((*k).into(), val.clone());
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The colour lists are choices of named colours filled from the set;
    /// one picked changes only that colour, by name; "Other number…" asks
    /// for a number field, which then takes any number; the station format
    /// is a text field refused with the examples when bad.
    #[test]
    fn labels_dialog_colours_and_station_format() {
        let choice = |def: &DialogDef, id: &str| -> Option<(usize, Vec<String>)> {
            def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Choice { id: i, options, default_index, .. } if i == id => Some((*default_index, options.clone())),
                _ => None,
            })
        };
        let d = LabelsDialog::new(stored_labels());
        let def = d.modal_dialog().expect("open");
        let (line, options) = choice(&def, "linecolor").expect("a tangent colour list");
        assert_eq!(options[..8], ["Red (1)", "Yellow (2)", "Green (3)", "Cyan (4)", "Blue (5)", "Magenta (6)", "White (7)", "By layer (256)"]);
        assert_eq!(line, 0, "red");
        assert_eq!(choice(&def, "curvecolor").unwrap().0, 2, "green");
        assert_eq!(choice(&def, "spiralcolor").unwrap().0, 2, "green");
        assert!(labels_shown(&def, "linecolor_n").is_none(), "no number field for a named colour");
        assert_eq!(labels_shown(&def, "staformat").as_deref(), Some("0+000.00"));
        // Named colours go out by name; the station format as typed.
        let mut d = LabelsDialog::new(stored_labels());
        let line = dispatch_of(labels_submit(&mut d, &[("curvecolor", DialogValue::Choice { index: 4, text: String::new() }), ("spiralcolor", DialogValue::Choice { index: 7, text: String::new() }), ("staformat", DialogValue::Text(" 00+00.00 ".into()))]));
        assert_eq!(line, "RD_ALIGNLABELS STAFORMAT=00+00.00 CURVECOLOR=blue SPIRALCOLOR=bylayer");
        let mut set = stored_labels();
        apply_label_args(&mut set, line.strip_prefix("RD_ALIGNLABELS ").unwrap()).unwrap();
        assert_eq!((set.line_color, set.curve_color, set.spiral_color, set.station_format.pattern()), (1, 5, 256, "00+00.00".to_owned()));
        // "Other number…" with no field yet: the dialog reopens with it, blank.
        let mut d = LabelsDialog::new(stored_labels());
        let step = labels_submit(&mut d, &[("linecolor", DialogValue::Choice { index: COLOR_OTHER, text: String::new() })]);
        assert!(matches!(step, CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Tangent colour: type the colour number (1-255) in the field under it"), "{:?}", d.error);
        let def = d.modal_dialog().expect("reopened");
        assert_eq!(choice(&def, "linecolor").unwrap().0, COLOR_OTHER);
        assert_eq!(labels_shown(&def, "linecolor_n").as_deref(), Some(""));
        // A bad number is refused and kept; a good one goes out as a number.
        assert!(matches!(labels_submit(&mut d, &[("linecolor_n", DialogValue::Text("300".into()))]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("'300' is not a colour"), "{:?}", d.error);
        assert_eq!(labels_shown(&d.modal_dialog().unwrap(), "linecolor_n").as_deref(), Some("300"));
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("linecolor_n", DialogValue::Text("12".into()))])), "RD_ALIGNLABELS LINECOLOR=12");
        // A set with an unnamed colour opens on "Other number…" with the number.
        let d = LabelsDialog::new(draw::LabelSet { spiral_color: 42, ..stored_labels() });
        let def = d.modal_dialog().unwrap();
        assert_eq!(choice(&def, "spiralcolor").unwrap().0, COLOR_OTHER);
        assert_eq!(labels_shown(&def, "spiralcolor_n").as_deref(), Some("42"));
        // A bad station format is refused with the examples, and kept.
        let mut d = LabelsDialog::new(stored_labels());
        assert!(matches!(labels_submit(&mut d, &[("staformat", DialogValue::Text("0+000,00".into()))]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains(draw::StationFormat::EXAMPLES), "{:?}", d.error);
        assert_eq!(labels_shown(&d.modal_dialog().unwrap(), "staformat").as_deref(), Some("0+000,00"));
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("staformat", DialogValue::Text("0.00".into()))])), "RD_ALIGNLABELS STAFORMAT=0.00");
    }

    /// The typed colour options take names and numbers; `STAFORMAT=` is
    /// checked; `DEFAULT` goes back to red tangents and green curves.
    #[test]
    fn label_colour_names_and_station_format_options() {
        let mut set = draw::LabelSet { line_color: 256, curve_color: 256, spiral_color: 256, ..Default::default() };
        apply_label_args(&mut set, "LINECOLOR=Red CURVECOLOR=12 SPIRALCOLOR=by_layer STAFORMAT=0+000.000").unwrap();
        assert_eq!((set.line_color, set.curve_color, set.spiral_color, set.station_format.pattern()), (1, 12, 256, "0+000.000".to_owned()));
        for bad in ["LINECOLOR=pink", "CURVECOLOR=0", "SPIRALCOLOR=257", "STAFORMAT=0+000,00", "STAFORMAT=", "STAFORMAT=x"] {
            let e = apply_label_args(&mut set.clone(), bad).unwrap_err();
            assert!(e.contains(bad.split_once('=').unwrap().0), "{bad}: {e}");
        }
        assert!(apply_label_args(&mut set.clone(), "STAFORMAT=bad").unwrap_err().contains(draw::StationFormat::EXAMPLES));
        apply_label_args(&mut set, "DEFAULT").unwrap();
        assert_eq!((set.line_color, set.curve_color, set.spiral_color, set.station_format), (1, 3, 3, draw::StationFormat::default()));
        // Per alignment: only the option given becomes its own.
        let base = draw::LabelSet::default();
        let mut own = draw::LabelOverrides::default();
        apply_override_args(&mut own, &base, "STAFORMAT=00+00.00 LINECOLOR=cyan").unwrap();
        assert_eq!(own, draw::LabelOverrides { station_format: Some(draw::StationFormat::parse("00+00.00").unwrap()), line_color: Some(4), ..Default::default() });
        let line = alignment_labels_line("A", &own, &base);
        assert!(line.contains("LINECOLOR=cyan (alignment)") && line.contains("CURVECOLOR=green (project)") && line.contains("STAFORMAT=00+00.00 (alignment)"), "{line}");
    }

    /// A stored set that isn't the default: MINOR off, PI labels off.
    fn stored_labels() -> draw::LabelSet {
        draw::LabelSet { major_station: 50.0, minor_station: 0.0, text_height: 2.5, major_tick: 3.0, minor_tick: 1.5, pi_labels: false, ..Default::default() }
    }

    fn labels_shown(def: &DialogDef, id: &str) -> Option<String> {
        def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
            DialogControl::Checkbox { id: i, default, .. } if i == id => Some(default.to_string()),
            _ => None,
        })
    }

    /// The number fields are text: the host parses a `Number` control itself
    /// (falling back to its default on junk, clamping below `min`), so a bad
    /// value would reach the plugin as a good one. As text, the typed
    /// parser's refusal is the dialog's and the value stays as typed.
    #[test]
    fn label_number_fields_are_text_and_a_refused_value_is_kept() {
        let mut d = LabelsDialog::new(stored_labels());
        let def = d.modal_dialog().expect("open");
        for (id, ..) in LABEL_NUMBERS {
            let id = id.to_ascii_lowercase();
            assert!(
                def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Text { id: i, .. } if *i == id)),
                "'{id}' is not a Text control"
            );
        }
        let mut v: std::collections::HashMap<String, DialogValue> = Default::default();
        v.insert("text".into(), DialogValue::Text("-1".into()));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("reopened");
        assert!(labels_shown(&def, "text").as_deref() == Some("-1"), "{:?}", d.error);
    }

    /// RD_ALIGNLABELS's dialog is filled from the stored set, Reset off.
    #[test]
    fn labels_dialog_fill() {
        let d = LabelsDialog::new(stored_labels());
        let def = d.modal_dialog().expect("open");
        let got: Vec<String> = ["major", "minor", "text", "tick", "stations", "geom", "eq", "pi", "pilabels", "segments", "super", "default"]
            .iter()
            .map(|id| labels_shown(&def, id).unwrap_or_else(|| panic!("no {id}")))
            .collect();
        assert_eq!(got, ["50", "0", "2.5", "3", "true", "true", "true", "true", "false", "true", "true", "false"]);
    }

    /// OK dispatches only the changes; nothing changed lists; Reset puts
    /// DEFAULT first with the changes on top; every line is accepted by the
    /// typed form. Cancel ends.
    #[test]
    fn labels_dialog_responses() {
        let mut d = LabelsDialog::new(stored_labels());
        let line = dispatch_of(labels_submit(&mut d, &[]));
        assert_eq!(line, "RD_ALIGNLABELS LIST");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = LabelsDialog::new(stored_labels());
        let line = dispatch_of(labels_submit(&mut d, &[("minor", DialogValue::Number(10.0)), ("pilabels", DialogValue::Bool(true)), ("geom", DialogValue::Bool(false))]));
        assert_eq!(line, "RD_ALIGNLABELS MINOR=10 GEOM=off PILABELS=on");
        let mut set = stored_labels();
        apply_label_args(&mut set, line.strip_prefix("RD_ALIGNLABELS ").unwrap()).unwrap();
        assert_eq!((set.minor_station, set.geometry_points, set.pi_labels, set.major_station), (10.0, false, true, 50.0));

        let mut d = LabelsDialog::new(stored_labels());
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("default", DialogValue::Bool(true))])), "RD_ALIGNLABELS DEFAULT");
        let mut d = LabelsDialog::new(stored_labels());
        let line = dispatch_of(labels_submit(&mut d, &[("default", DialogValue::Bool(true)), ("text", DialogValue::Number(3.0))]));
        assert_eq!(line, "RD_ALIGNLABELS DEFAULT TEXT=3");
        let mut set = stored_labels();
        apply_label_args(&mut set, "DEFAULT TEXT=3").unwrap();
        assert_eq!(set, draw::LabelSet { text_height: 3.0, text_height_set: true, ..Default::default() });

        let mut d = LabelsDialog::new(stored_labels());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    /// A bad value reopens the dialog with the error and the values given.
    #[test]
    fn labels_dialog_error_reopens() {
        let mut d = LabelsDialog::new(stored_labels());
        let step = labels_submit(&mut d, &[("minor", DialogValue::Number(30.0)), ("eq", DialogValue::Bool(false))]);
        assert!(matches!(step, CommandStep::NeedPoint));
        let err = "must be a multiple of the minor one (30)";
        assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("reopened");
        assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
        assert_eq!([labels_shown(&def, "minor"), labels_shown(&def, "eq"), labels_shown(&def, "major")].map(Option::unwrap), ["30", "false", "50"]);

        let mut d = LabelsDialog::new(stored_labels());
        assert!(matches!(labels_submit(&mut d, &[("text", DialogValue::Number(0.0))]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("TEXT=0: needs a number of at least 0.001"), "{:?}", d.error);
        // Fixed, it goes through.
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("text", DialogValue::Number(1.5)), ("minor", DialogValue::Number(10.0))])), "RD_ALIGNLABELS MINOR=10 TEXT=1.5");
    }

    /// `ALIGN=<alignment>` is split off the options; the rest stays.
    #[test]
    fn align_labels_splits_the_alignment() {
        let (align, rest) = split_align_arg("ALIGN=Main_Road MAJOR=50 PILABELS=off").unwrap();
        assert_eq!((align.as_deref(), rest.as_str()), (Some("Main_Road"), "MAJOR=50 PILABELS=off"));
        let (align, rest) = split_align_arg("MAJOR=50").unwrap();
        assert_eq!((align, rest.as_str()), (None, "MAJOR=50"));
        assert_eq!(split_align_arg("").unwrap(), (None, String::new()));
        assert!(split_align_arg("ALIGN=").unwrap_err().contains("needs an alignment name"));
        assert!(split_align_arg("ALIGN=A ALIGN=B").unwrap_err().contains("only be given once"));
    }

    /// An alignment's options are only its own; the rest follow the project
    /// set, including later changes to it. DEFAULT removes them all.
    #[test]
    fn override_args_follow_the_project_set() {
        let base = draw::LabelSet { major_station: 100.0, minor_station: 10.0, text_height: 2.0, ..Default::default() };
        let mut o = draw::LabelOverrides::default();
        apply_override_args(&mut o, &base, "MAJOR=50 PILABELS=off TICK=6").unwrap();
        // MAJOR, PILABELS and TICK (which sets the major and the minor tick).
        assert_eq!(o.count(), 3);
        let s = o.apply(&base);
        assert_eq!((s.major_station, s.minor_station, s.major_tick, s.minor_tick, s.pi_labels), (50.0, 10.0, 6.0, 3.0, false));
        // The project's later changes still reach the options not set.
        let moved = draw::LabelSet { text_height: 3.5, ..base.clone() };
        assert_eq!(o.apply(&moved).text_height, 3.5);
        assert_eq!(o.apply(&moved).major_station, 50.0);
        // A value checked against the resolved set: MINOR=30 under MAJOR=50
        // is refused before anything is saved.
        let mut o2 = o.clone();
        assert!(apply_override_args(&mut o2, &base, "MINOR=30").unwrap_err().contains("must be a multiple"));
        // DEFAULT first, then the changes on top of it.
        apply_override_args(&mut o, &base, "DEFAULT TEXT=4").unwrap();
        assert_eq!(o, draw::LabelOverrides { text_height: Some(4.0), ..Default::default() });
        apply_override_args(&mut o, &base, "DEFAULT").unwrap();
        assert!(o.is_empty());
    }

    /// The LIST line names each value and where it came from.
    #[test]
    fn alignment_labels_line_shows_origins() {
        let base = draw::LabelSet { major_station: 100.0, ..Default::default() };
        let own = draw::LabelOverrides { major_station: Some(25.0), stations: Some(false), ..Default::default() };
        let line = alignment_labels_line("Main Road", &own, &base);
        assert!(line.contains("'Main Road' (2 options of its own)"), "{line}");
        assert!(line.contains("MAJOR=25 (alignment)"), "{line}");
        assert!(line.contains("MINOR=10 (project)"), "{line}");
        assert!(line.contains("STATIONS=off (alignment)"), "{line}");
        assert!(line.contains("PILABELS=on (project)"), "{line}");
    }

    /// The dialog offers the project set first, then each alignment. Choosing
    /// one refills the fields from that alignment's own set and dispatches
    /// nothing yet; the second Save sends its own options; nothing changed
    /// lists it, and Reset removes its own set.
    #[test]
    fn labels_dialog_chooses_an_alignment() {
        let p = type_project("labeldialog", false);
        p.save_label_set(&draw::LabelSet { major_station: 100.0, ..Default::default() }).unwrap();
        p.save_label_overrides("Main Road", &draw::LabelOverrides { major_station: Some(25.0), ..Default::default() }).unwrap();
        let mut d = LabelsDialog::from_project(&p);
        let def = d.modal_dialog().expect("open");
        let (options, shown) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "alignment" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .expect("the label set choice");
        assert_eq!(options[0], "Project (all alignments)");
        assert_eq!(options.len(), 1 + p.alignments().len());
        assert_eq!(shown, 0);
        assert_eq!(labels_shown(&def, "major").as_deref(), Some("100"));
        // Choosing 'Main Road': the fields refill from its set; no dispatch.
        let i = 1 + d.alignments.iter().position(|a| a.name == "Main Road").unwrap();
        let pick = DialogValue::Choice { index: i, text: String::new() };
        assert!(matches!(labels_submit(&mut d, &[("alignment", pick)]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now show the label set of 'Main Road'"), "{:?}", d.error);
        assert_eq!(labels_shown(&d.modal_dialog().expect("reopened"), "major").as_deref(), Some("25"));
        // Save: only the changed option, named by the typed line's spelling.
        // MINOR=5 fits the alignment's own MAJOR=25 (the effective set).
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("minor", DialogValue::Number(5.0))])), "RD_ALIGNLABELS ALIGN=Main_Road MINOR=5");
        let mut o = draw::LabelOverrides { major_station: Some(25.0), ..Default::default() };
        apply_override_args(&mut o, &p.label_set(), "MINOR=5").unwrap();
        assert_eq!((o.major_station, o.minor_station), (Some(25.0), Some(5.0)));
        // Nothing changed lists that set; Reset removes its own options.
        let mut d = LabelsDialog::from_project(&p);
        let pick = DialogValue::Choice { index: i, text: String::new() };
        assert!(matches!(labels_submit(&mut d, &[("alignment", pick)]), CommandStep::NeedPoint));
        assert_eq!(dispatch_of(labels_submit(&mut d, &[])), "RD_ALIGNLABELS ALIGN=Main_Road LIST");
        assert_eq!(dispatch_of(labels_submit(&mut d, &[("default", DialogValue::Bool(true))])), "RD_ALIGNLABELS ALIGN=Main_Road DEFAULT");
    }

    /// A name the typed line would read as another alignment is refused.
    #[test]
    fn labels_dialog_refuses_an_ambiguous_name() {
        let p = type_project("labelamb", false);
        let mut d = LabelsDialog::from_project(&p);
        let i = 1 + d.alignments.iter().position(|a| a.name == "Ring Road").unwrap();
        assert!(d.alignments[i - 1].token.is_none());
        let pick = DialogValue::Choice { index: i, text: String::new() };
        assert!(matches!(labels_submit(&mut d, &[("alignment", pick)]), CommandStep::NeedPoint));
        assert!(matches!(labels_submit(&mut d, &[]), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("typed line can't carry") && e.contains("Ring Road"), "{e}");
    }

    /// A 2 km straight alignment: with `MINOR=0.001` it would need two
    /// million stations, over the drawing's limit.
    fn long_alignment(name: &str) -> AlignmentData {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(2000.0, 0.0), None)];
        AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }
    }

    /// A host with a drawing, its layers and `CIVIL` records: enough for
    /// RD_ALIGNLABELS's redraws.
    struct TestHost {
        doc: Document,
        records: std::collections::HashMap<u64, ExtendedDataRecord>,
        undo: Vec<String>,
        infos: Vec<String>,
        outputs: Vec<String>,
        errors: Vec<String>,
    }

    impl TestHost {
        fn new() -> Self {
            Self { doc: Document::new(), records: Default::default(), undo: Vec::new(), infos: Vec::new(), outputs: Vec::new(), errors: Vec::new() }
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
            self.infos.push(msg.into());
        }
        fn push_output(&mut self, msg: &str) {
            self.outputs.push(msg.into());
        }
        fn push_error(&mut self, msg: &str) {
            self.errors.push(msg.into());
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

    /// A draw on the batch path (#2327: two entities or more, the tag sent on
    /// the entity) tags every entity the same as the per-entity path (one
    /// entity, `WriteRecord`) does, and a repeat draw erases all of them.
    #[test]
    fn a_batch_draw_tags_every_entity_and_a_redraw_erases_them() {
        let tag = Tag::alignment("Big");
        let make = |n: usize| -> Vec<EntityType> { (0..n).map(|i| crate::sview::line((i as f64, 0.0), (i as f64, 1.0), "C-TEST")).collect() };
        let mut small = TestHost::new();
        let n_small = draw::BATCH_TAG_SMALL - 1;
        assert_eq!(draw::add_tagged(&mut small, make(n_small), &tag), n_small);
        let mut big = TestHost::new();
        let n_big = 3001;
        assert_eq!(draw::add_tagged(&mut big, make(n_big), &tag), n_big);
        assert_eq!(small.tagged(&tag).len(), n_small);
        assert_eq!(draw::count_tagged(&small, &["C-TEST"], &tag), n_small);
        assert_eq!(draw::add_tagged(&mut small, make(draw::BATCH_TAG_SMALL), &tag), draw::BATCH_TAG_SMALL, "the smallest batch");
        assert_eq!(small.tagged(&tag).len(), n_small + draw::BATCH_TAG_SMALL);
        assert_eq!(draw::erase_tagged(&mut small, &["C-TEST"], &tag), n_small + draw::BATCH_TAG_SMALL);
        assert_eq!(big.tagged(&tag).len(), n_big, "every entity carries the tag");
        assert_eq!(draw::count_tagged(&big, &["C-TEST"], &tag), n_big);
        // A repeat draw: erase, then add again; the count does not double.
        assert_eq!(draw::erase_tagged(&mut big, &["C-TEST"], &tag), n_big);
        assert_eq!(draw::add_tagged(&mut big, make(n_big), &tag), n_big);
        assert_eq!(big.tagged(&tag).len(), n_big);
        assert_eq!(draw::erase_tagged(&mut big, &["C-TEST"], &tag), n_big);
        assert_eq!(big.tagged(&tag).len(), 0);
    }

    /// An entity with a NaN or infinite coordinate is not sent to the host
    /// (it reads it as `null` and refuses the whole request); the rest of the
    /// batch is drawn, in the per-entity path (one entity left) and the batch
    /// path alike (Hunt 49).
    #[test]
    fn a_non_finite_entity_is_left_out_and_the_rest_is_drawn() {
        let tag = Tag::alignment("Bad");
        for n in [3, 10, 3005] {
            let mut es: Vec<EntityType> = (0..n).map(|i| crate::sview::line((i as f64, 0.0), (i as f64, 1.0), "C-TEST")).collect();
            es[0] = crate::sview::line((f64::NAN, 0.0), (1.0, 1.0), "C-TEST");
            es[2] = crate::sview::line((0.0, 0.0), (1.0, f64::INFINITY), "C-TEST");
            let mut host = TestHost::new();
            assert_eq!(draw::add_tagged(&mut host, es, &tag), n - 2);
            assert_eq!(host.tagged(&tag).len(), n - 2);
        }
    }

    /// A set the alignment can't draw (a minor interval that would make more
    /// than a million stations) is refused before it is saved, drawn or not.
    #[test]
    fn a_label_set_the_alignment_cannot_draw_is_not_saved() {
        let p = crate::project::tests::temp_project("labelsrefuse");
        let data = long_alignment("Long");
        p.save_alignment(&data).unwrap();
        let mut host = TestHost::new();
        // Not drawn here: still checked before saving.
        let e = align_labels_in(&mut host, &p, "ALIGN=Long MINOR=0.001").unwrap_err();
        assert!(e.contains("can't be drawn") && e.contains("too small"), "{e}");
        assert!(p.label_overrides("Long").is_empty(), "nothing saved");
        // Drawn: the same refusal, and what was drawn is left alone.
        draw_alignment_with(&mut host, Some(&p), &data).unwrap();
        let before = host.doc.entities().count();
        let e = align_labels_in(&mut host, &p, "ALIGN=Long MINOR=0.001").unwrap_err();
        assert!(e.contains("can't be drawn"), "{e}");
        assert!(p.label_overrides("Long").is_empty(), "nothing saved");
        assert_eq!(host.doc.entities().count(), before, "the drawing is untouched");
        assert!(host.undo.is_empty(), "no undo group for nothing");
        // One it can draw is saved and redrawn.
        align_labels_in(&mut host, &p, "ALIGN=Long MINOR=20").unwrap();
        assert_eq!(p.label_overrides("Long"), draw::LabelOverrides { minor_station: Some(20.0), ..Default::default() });
    }

    /// Arrows spaced so closely they'd make over a million polylines are
    /// refused before building, with stations on and off.
    #[test]
    fn too_many_arrows_are_refused() {
        let p = crate::project::tests::temp_project("arrowsrefuse");
        let data = long_alignment("Long");
        p.save_alignment(&data).unwrap();
        let mut host = TestHost::new();
        for stations in ["STATIONS=on", "STATIONS=off"] {
            let e = align_labels_in(&mut host, &p, &format!("ALIGN=Long ARROWS=on MAJOR=0.001 MINOR=0 {stations}")).unwrap_err();
            assert!(e.contains("can't be drawn") && e.contains("too small"), "{e}");
            assert!(p.label_overrides("Long").is_empty(), "nothing saved");
        }
        align_labels_in(&mut host, &p, "ALIGN=Long ARROWS=on MAJOR=500").unwrap();
    }

    /// The heights of the texts drawn on `layers`.
    fn text_heights(host: &TestHost, layers: &[&str]) -> Vec<f64> {
        let mut hs: Vec<f64> = host
            .doc
            .entities()
            .filter_map(|e| if let EntityType::Text(t) = e { layers.contains(&t.common.layer.as_str()).then_some(t.height) } else { None })
            .collect();
        hs.sort_by(f64::total_cmp);
        hs.dedup();
        hs
    }

    /// Views read the label set of their own alignment, and `ALIGN=`
    /// redraws that alignment's drawn profile and section views (not
    /// another's, not undrawn ones) in one undo group.
    #[test]
    fn align_labels_redraws_the_alignments_views() {
        let p = crate::project::tests::temp_project("labelsviews");
        let (a, b) = (long_alignment("A"), long_alignment("B"));
        p.save_alignment(&a).unwrap();
        p.save_alignment(&b).unwrap();
        for n in ["A", "B"] {
            p.save_sample_group(&civil_engine::section::SampleLines::new("G", n)).unwrap();
        }
        let views = |name: &str, alignment: &str, at: [f64; 2]| crate::pview::ProfileView::new(name, alignment, at);
        // Apart from each other: a view's labels keep clear of another's, and
        // this checks the label sets, not the thinning (#2461).
        p.save_profile_views(&[views("VA", "A", [0.0, 0.0]), views("VB", "B", [0.0, 400.0]), views("VA2", "A", [0.0, -500.0])]).unwrap();
        p.save_section_views(&[crate::sview::SectionViews::new("A", "G", [0.0, 0.0]), crate::sview::SectionViews::new("B", "G", [0.0, 0.0])]).unwrap();
        p.save_label_overrides("A", &draw::LabelOverrides { text_height: Some(4.25), ..Default::default() }).unwrap();
        let mut host = TestHost::new();
        let pv = |h: &TestHost| text_heights(h, &crate::pview::PROFILE_LAYERS);
        let sv = |h: &TestHost| text_heights(h, &crate::sview::SECTION_LAYERS);
        // Drawn with each alignment's own set.
        for v in p.profile_views().iter().filter(|v| v.name != "VA2") {
            draw_profile_view(&mut host, &p, v).unwrap();
        }
        for n in ["A", "B"] {
            let g = p.sample_groups(n).remove(0);
            draw_group(&mut host, &p, &Alignment::new(&p.alignment(n).unwrap()).unwrap(), &g).unwrap();
        }
        let (pv0, sv0) = (pv(&host), sv(&host));
        assert!(pv0.contains(&4.25), "A's profile view uses its set: {pv0:?}");
        assert!(sv0.contains(&4.25), "A's section view uses its set: {sv0:?}");
        // B's own set: B's views change, A's stay; VA2 is not drawn, so it stays undrawn.
        align_labels_in(&mut host, &p, "ALIGN=B TEXT=6.5").unwrap();
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(pv(&host).contains(&6.5) && pv(&host).contains(&4.25));
        assert!(sv(&host).contains(&6.5) && sv(&host).contains(&4.25));
        assert!(!view_drawn(&host, "VA2"));
        assert_eq!(host.undo.len(), 1, "one undo group: {:?}", host.undo);
        assert!(host.outputs.iter().chain(host.infos.iter()).any(|o| o.contains("1 profile view") && o.contains("1 section view group")), "{:?} {:?}", host.outputs, host.infos);
        // A back to the project's set (default 2.5): A's views follow, B's keep 6.5.
        align_labels_in(&mut host, &p, "ALIGN=A DEFAULT").unwrap();
        let (pv2, sv2) = (pv(&host), sv(&host));
        assert!(!pv2.contains(&4.25) && pv2.contains(&6.5), "{pv2:?}");
        assert!(!sv2.contains(&4.25) && sv2.contains(&6.5), "{sv2:?}");
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// Alignment styles: colours per element type and direction arrows, per
    /// alignment over the project's, redrawing what is drawn in one undo
    /// group; bad colours are refused and nothing saved.
    #[test]
    fn align_labels_styles_colour_and_arrow_the_drawn_alignment() {
        use ocs_plugin_api::host::codec::types::Color;
        let p = crate::project::tests::temp_project("labelstyles");
        p.save_alignment(&long_alignment("A")).unwrap();
        p.save_alignment(&long_alignment("B")).unwrap();
        let mut host = TestHost::new();
        let plan = |h: &TestHost, layer: &str| -> Vec<EntityType> { h.doc.entities().filter(|e| e.common().layer == layer).cloned().collect() };
        let colors = |h: &TestHost| -> Vec<Color> { plan(h, draw::LAYER_ALIGN).iter().map(|e| e.common().color).collect() };
        // A and B are the same line: drawn together in one label space, the
        // labels of the one drawn second are thinned out where they clash.
        let both: Vec<AlignmentData> = ["A", "B"].iter().map(|n| p.alignment(n).unwrap()).collect();
        for (name, r) in draw_alignments_with(&mut host, Some(&p), &both) {
            assert!(r.is_ok(), "{name}");
        }
        let before = host.doc.entities().count();
        // A project that never set colours: red tangents (both are lines).
        assert!(colors(&host).iter().all(|c| *c == Color::from_index(1)), "{:?}", colors(&host));
        // Bad colours: refused, nothing saved or redrawn.
        for bad in ["LINECOLOR=0", "LINECOLOR=257", "CURVECOLOR=2.5", "SPIRALCOLOR=x", "LINECOLOR=pink"] {
            assert!(align_labels_in(&mut host, &p, &format!("ALIGN=A {bad}")).is_err(), "{bad}");
        }
        assert!(p.label_overrides("A").is_empty());
        // A's own style: its line blue (by name), arrows on; B (no set of its own) unchanged.
        host.undo.clear();
        align_labels_in(&mut host, &p, "ALIGN=A LINECOLOR=blue ARROWS=on").unwrap();
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo.len(), 1, "one undo group: {:?}", host.undo);
        assert!(colors(&host).contains(&Color::from_index(5)), "{:?}", colors(&host));
        let arrows = |h: &TestHost| plan(h, draw::LAYER_ALIGN_LBL).iter().filter(|e| matches!(e, EntityType::LwPolyline(_))).count();
        assert_eq!(arrows(&host), 20, "2000 m in 100 m intervals, A only");
        assert_eq!(colors(&host).iter().filter(|c| **c == Color::from_index(1)).count(), 1, "B stays red");
        assert!(host.outputs.iter().any(|o| o.contains("LINECOLOR=blue (alignment)") && o.contains("CURVECOLOR=green (project)")), "{:?}", host.outputs);
        // The project's style reaches an alignment without its own, not A's own option.
        align_labels_in(&mut host, &p, "LINECOLOR=3 ARROWS=on").unwrap();
        let c = colors(&host);
        assert!(c.contains(&Color::from_index(5)) && c.contains(&Color::from_index(3)), "{c:?}");
        assert_eq!(arrows(&host), 40);
        // Back to the project's: A follows the project colour.
        align_labels_in(&mut host, &p, "ALIGN=A DEFAULT").unwrap();
        assert!(colors(&host).iter().all(|c| *c == Color::from_index(3)));
        // By layer, as before the defaults changed: one plain polyline each.
        align_labels_in(&mut host, &p, "LINECOLOR=bylayer CURVECOLOR=256 SPIRALCOLOR=256 ARROWS=off").unwrap();
        assert!(colors(&host).iter().all(|c| *c == Color::ByLayer), "{:?}", colors(&host));
        assert_eq!(arrows(&host), 0);
        assert_eq!(host.doc.entities().count(), before);
        // Defaults: red again.
        align_labels_in(&mut host, &p, "DEFAULT").unwrap();
        assert!(colors(&host).iter().all(|c| *c == Color::from_index(1)));
        assert!(host.outputs.iter().any(|o| o.contains("LINECOLOR=red CURVECOLOR=green SPIRALCOLOR=green ARROWS=off STAFORMAT=0+000.00")), "{:?}", host.outputs);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// `STAFORMAT=` changes every drawn station text of the alignment: the
    /// plan's major station labels and geometry points, and its profile
    /// view's station labels, redrawn when the set changes; per alignment
    /// with `ALIGN=`, the other alignment keeps its format.
    #[test]
    fn staformat_changes_drawn_plan_and_profile_station_labels() {
        let p = crate::project::tests::temp_project("staformat");
        // A has a curve, so its plan has geometry point labels (PC, PT).
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(1000.0, 0.0), Some(300.0)), Pi::new(Point::new(1000.0, 1000.0), None)];
        p.save_alignment(&AlignmentData { name: Some("A".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        p.save_alignment(&long_alignment("B")).unwrap();
        p.save_profile_views(&[crate::pview::ProfileView::new("VA", "A", [0.0, 3000.0])]).unwrap();
        let mut host = TestHost::new();
        let both: Vec<AlignmentData> = ["A", "B"].iter().map(|n| p.alignment(n).unwrap()).collect();
        for (name, r) in draw_alignments_with(&mut host, Some(&p), &both) {
            assert!(r.is_ok(), "{name}");
        }
        draw_profile_view(&mut host, &p, &p.profile_views()[0]).unwrap();
        let texts = |h: &TestHost, layers: &[&str]| -> Vec<String> {
            h.doc.entities().filter_map(|e| if let EntityType::Text(t) = e { layers.contains(&t.common.layer.as_str()).then(|| t.value.clone()) } else { None }).collect()
        };
        let plan = |h: &TestHost| texts(h, &[draw::LAYER_ALIGN_LBL]);
        let pv = |h: &TestHost| texts(h, &crate::pview::PROFILE_LAYERS);
        let has = |ts: &[String], want: &str| ts.iter().any(|t| t == want);
        // The default: 0+000 ticks; PC at 700 (T = R), PT 471.24 m on, two decimals.
        assert!(has(&plan(&host), "0+100") && has(&plan(&host), "1+100"), "{:?}", plan(&host));
        assert!(has(&plan(&host), "PC 0+700.00") && has(&plan(&host), "PT 1+171.24"), "{:?}", plan(&host));
        assert!(has(&pv(&host), "0+100"), "{:?}", pv(&host));
        // The project set: both plans and the profile view change.
        align_labels_in(&mut host, &p, "STAFORMAT=00+00.00").unwrap();
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let plan1 = plan(&host);
        assert!(has(&plan1, "1+00") && has(&plan1, "11+00") && !has(&plan1, "0+100"), "{plan1:?}");
        assert!(has(&plan1, "PC 7+00.00") && has(&plan1, "PT 11+71.24"), "{plan1:?}");
        let pv1 = pv(&host);
        assert!(has(&pv1, "1+00") && !has(&pv1, "0+100"), "{pv1:?}");
        assert_eq!(p.label_set_unscaled().station_format.pattern(), "00+00.00");
        // B's own: plain numbers on B; A keeps the project's.
        align_labels_in(&mut host, &p, "ALIGN=B STAFORMAT=0.00").unwrap();
        let plan2 = plan(&host);
        assert!(has(&plan2, "1900") && has(&plan2, "1+00") && !has(&plan2, "19+00"), "{plan2:?}");
        assert_eq!(p.label_overrides("B").station_format.map(|f| f.pattern()).as_deref(), Some("0.00"));
        // An old label set file without the format reads as the default.
        let old: draw::LabelSet = serde_json::from_str(r#"{"majorStation": 100.0}"#).unwrap();
        assert_eq!(old.station_format, draw::StationFormat::default());
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A group drawn with plan lines only is redrawn with the new text
    /// height, and its section views stay undrawn. A group that can't be
    /// built any more keeps its old drawing. Nothing drawn: no undo group.
    #[test]
    fn align_labels_keeps_what_was_drawn_and_what_was_not() {
        let p = crate::project::tests::temp_project("labelsplan");
        p.save_alignment(&long_alignment("A")).unwrap();
        p.save_sample_group(&civil_engine::section::SampleLines::new("G", "A")).unwrap();
        p.save_section_views(&[crate::sview::SectionViews::new("A", "G", [0.0, 0.0])]).unwrap();
        let a = Alignment::new(&p.alignment("A").unwrap()).unwrap();
        let g = p.sample_groups("A").remove(0);
        let mut host = TestHost::new();
        let sv = |h: &TestHost| text_heights(h, &crate::sview::SECTION_LAYERS);
        let plan_tag = Tag::sample_lines("A", "G");
        // Nothing drawn: the options are saved but no undo group is made.
        align_labels_in(&mut host, &p, "ALIGN=A TEXT=4.25").unwrap();
        assert!(host.undo.is_empty(), "no undo group: {:?}", host.undo);
        assert!(host.doc.entities().next().is_none());
        // Plan lines only (no section views drawn).
        super::super::corridor::redraw_group(&mut host, &p, &a, &g, true, false).unwrap();
        assert!(!host.tagged(&plan_tag).is_empty());
        assert!(host.tagged(&Tag::section_views("A", "G")).is_empty());
        assert!(sv(&host).contains(&4.25), "{:?}", sv(&host));
        align_labels_in(&mut host, &p, "ALIGN=A TEXT=6.5").unwrap();
        assert_eq!(host.undo.len(), 1);
        assert!(sv(&host).contains(&6.5) && !sv(&host).contains(&4.25), "plan redrawn: {:?}", sv(&host));
        assert!(host.tagged(&Tag::section_views("A", "G")).is_empty(), "views stay undrawn");
        // Draw the views too, then break the group: the old drawing stays.
        draw_group(&mut host, &p, &a, &g).unwrap();
        let (n_plan, n_views) = (host.tagged(&plan_tag).len(), host.tagged(&Tag::section_views("A", "G")).len());
        assert!(n_views > 0);
        let mut bad = g.clone();
        bad.extra = vec![1.0e9];
        p.save_sample_group(&bad).unwrap();
        align_labels_in(&mut host, &p, "ALIGN=A TEXT=3").unwrap();
        assert_eq!(host.tagged(&plan_tag).len(), n_plan, "old plan lines stay");
        assert_eq!(host.tagged(&Tag::section_views("A", "G")).len(), n_views, "old views stay");
        assert!(sv(&host).contains(&6.5), "{:?}", sv(&host));
        assert!(host.outputs.iter().any(|o| o.contains("not redrawn")), "{:?}", host.outputs);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A project label-set change redraws the drawn alignments it can: one
    /// whose own saved set can't be drawn is reported, and the ones after it
    /// are still redrawn. The report counts only what was redrawn.
    #[test]
    fn a_failed_redraw_does_not_stop_the_others() {
        let p = crate::project::tests::temp_project("labelsloop");
        let (a, b) = (long_alignment("A"), long_alignment("B"));
        p.save_alignment(&a).unwrap();
        p.save_alignment(&b).unwrap();
        let mut host = TestHost::new();
        draw_alignment_with(&mut host, Some(&p), &a).unwrap();
        draw_alignment_with(&mut host, Some(&p), &b).unwrap();
        // The file the old ALIGN= path could leave behind: A can't draw it.
        p.save_label_overrides("A", &draw::LabelOverrides { minor_station: Some(0.001), ..Default::default() }).unwrap();
        align_labels_in(&mut host, &p, "MINOR=20").unwrap();
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.outputs.iter().any(|o| o.contains("'A'") && o.contains("not redrawn") && o.contains("too small")), "{:?}", host.outputs);
        assert!(host.infos.iter().any(|i| i.contains("redrew 1 alignment")), "{:?}", host.infos);
        let expected = alignment_drawing_with_set(Some(&p), &b, &p.label_set_for("B")).unwrap();
        assert_eq!(host.tagged(&Tag::alignment("B")).len(), expected.entities.len(), "B was redrawn");
        assert!(!host.tagged(&Tag::alignment("A")).is_empty(), "A's old drawing stays");
    }

    /// RD_ALIGNOFFSET's dialog: the alignments to choose from, both sides,
    /// blank fields.
    #[test]
    fn offset_dialog_fill() {
        let d = offset_dialog(&["Main St", "Side Rd"]);
        let def = d.modal_dialog().expect("open");
        let find = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).cloned();
        match find("alignment") {
            Some(DialogControl::Choice { options, default_index, .. }) => {
                assert_eq!(options, ["Main St", "Side Rd"]);
                assert_eq!(default_index, 0);
            }
            other => panic!("expected the alignment Choice, got {other:?}"),
        }
        match find("side") {
            Some(DialogControl::Choice { options, default_index, .. }) => {
                assert_eq!(options, ["Right", "Left"]);
                assert_eq!(default_index, 0);
            }
            other => panic!("expected the side Choice, got {other:?}"),
        }
        for id in ["offset", "from", "to"] {
            match find(id) {
                Some(DialogControl::Text { default, .. }) => assert_eq!(default, ""),
                other => panic!("expected the {id} Text, got {other:?}"),
            }
        }
    }

    /// OK dispatches the typed form; a blank offset goes to the point pick;
    /// bad values reopen with the error and the values kept; Cancel ends.
    /// Closed, the dialog is not offered again.
    #[test]
    fn offset_dialog_responses() {
        let open = || offset_dialog(&["Main St", "Side Rd"]);
        let mut d = open();
        assert_eq!(dispatch_of(submit(&mut d, 1, "5", 0, "", "")), "RD_ALIGNOFFSET 5 Side Rd");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = open();
        assert_eq!(dispatch_of(submit(&mut d, 0, "3.5", 1, "100", "0+250")), "RD_ALIGNOFFSET -3.5 FROM=100 TO=0+250 Main St");
        assert!(d.modal_dialog().is_none());

        for (offset, from, to, err) in [("abc", "", "", "offset 'abc'"), ("-5", "", "", "offset '-5'"), ("0", "", "", "offset '0'"), ("5", "x", "", "From station: 'x'"), ("5", "300", "200", "From station 300 must be before To station 200")] {
            let mut d = open();
            assert!(matches!(submit(&mut d, 1, offset, 1, from, to), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            let shown = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                _ => None,
            });
            assert_eq!([shown("alignment"), shown("offset"), shown("side"), shown("from"), shown("to")].map(Option::unwrap), ["1".to_string(), offset.into(), "1".into(), from.into(), to.into()]);
        }

        let mut d = open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The alignment rides the line (and the pick's) as its trailing words.
    #[test]
    fn offset_dialog_refuses_a_name_the_line_cannot_carry() {
        let mut d = offset_dialog(&["A=B"]);
        assert!(matches!(submit(&mut d, 0, "5", 0, "", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    /// A blank offset keeps the line and takes the point in the dialog's own
    /// interactive, as the typed PICK form's [`PickOffsetPoint`] does:
    /// nothing is dispatched at OK, the first readable point dispatches the
    /// line once with the offset it gives, a point on the alignment keeps
    /// waiting, and Enter cancels.
    #[test]
    fn offset_dialog_blank_offset_picks_the_point_here() {
        let open = || offset_dialog(&["Main St", "Side Rd"]);
        let mut d = open();
        assert!(matches!(submit(&mut d, 0, " ", 0, "", "200"), CommandStep::NeedPoint), "OK must not dispatch into the pick");
        assert!(d.modal_dialog().is_none());
        assert!(d.prompt().contains("Main St: pick a point the offset goes through"), "{}", d.prompt());
        // On the alignment: the typed pick keeps waiting.
        assert!(matches!(d.on_point([0.0, 100.0, 0.0]), CommandStep::NeedPoint));
        assert!(d.prompt().contains("pick a point the offset goes through"), "{}", d.prompt());
        // 5 m right of it: the line, once, with the offset and the range kept.
        assert_eq!(dispatch_of(d.on_point([5.0, 100.0, 0.0])), "RD_ALIGNOFFSET 5 TO=200 Main St");
        // The pick is over: a later click does nothing, and Enter just ends.
        assert!(matches!(d.on_point([6.0, 100.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = open();
        assert!(matches!(submit(&mut d, 1, "", 0, "", ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel), "Enter at the pick cancels, as the typed form's");
    }

    /// Two offsets of a 500 m line east from 0+000: "Main Road_offset_5"
    /// 5 m right with a widening 0+200 – 0+250, "Left Edge" 4 m left whose
    /// parent is missing.
    fn widen_open() -> WidenDialog {
        use civil_engine::alignment::{Transition, TransitionKind, Widening};
        let t = Transition { length: 20.0, kind: TransitionKind::Linear };
        let w = Widening { start: 200.0, end: 250.0, offset: 8.0, entry: t, exit: t };
        let a = OffsetOf { parent: "Main Road".into(), offset: 5.0, widenings: vec![w], ..Default::default() };
        let b = OffsetOf { parent: "Gone".into(), offset: -4.0, ..Default::default() };
        WidenDialog::new(vec![
            WidenTarget { name: "Main Road_offset_5".into(), link: a, parent: Some(line(0.0)) },
            WidenTarget { name: "Left Edge".into(), link: b, parent: None },
        ])
    }

    fn widen_submit(d: &mut WidenDialog, target: usize, f: [&str; 5], kind: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: target, text: d.targets[target].name.clone() });
        v.insert("type".to_string(), DialogValue::Choice { index: kind, text: WIDEN_TYPES[kind].into() });
        for (k, t) in ["from", "to", "offset", "in", "out"].iter().zip(f) {
            v.insert(k.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The target rides the line as its trailing words; = and # would read
    /// as an option or a pick there.
    #[test]
    fn widen_dialog_refuses_a_name_the_line_cannot_carry() {
        let link = civil_engine::alignment::OffsetOf { parent: "Main Road".into(), offset: 5.0, ..Default::default() };
        let mut d = WidenDialog::new(vec![WidenTarget { name: "A=B".into(), link, parent: Some(line(0.0)) }]);
        assert!(matches!(widen_submit(&mut d, 0, ["200", "250", "6", "20", "20"], 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this alignment's name"), "{:?}", d.error);
    }

    fn widen_shown(def: &DialogDef) -> [String; 7] {
        let shown = |id: &str| {
            def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                _ => None,
            })
        };
        ["alignment", "from", "to", "offset", "in", "out", "type"].map(|id| shown(id).unwrap_or_else(|| panic!("no {id}")))
    }

    /// An alignment may be called "Curb List": the whole rest naming one is
    /// that name with no flag; otherwise only a last word LIST is the flag,
    /// and LIST alone leaves no name, so the pick path runs.
    #[test]
    fn widen_split_list() {
        let s = |rest: &str, names: &[&str]| split_flag(rest, "LIST", names.iter().copied());
        let ns = ["Curb List", "Curb", "List", "Main"];
        assert_eq!(s("Curb List", &ns), ("Curb List".into(), false));
        assert_eq!(s("curb  list", &ns), ("curb list".into(), false));
        assert_eq!(s("Curb List LIST", &ns), ("Curb List".into(), true));
        assert_eq!(s("Curb", &ns), ("Curb".into(), false));
        // With both Curb and Curb List, "Curb LIST" is Curb List (case is
        // ignored); Curb's list is reached by a pick (bare LIST).
        assert_eq!(s("Curb LIST", &ns), ("Curb LIST".into(), false));
        assert_eq!(s("Curb LIST", &["Curb", "Main"]), ("Curb".into(), true));
        assert_eq!(s("List", &ns), ("List".into(), false));
        assert_eq!(s("List list", &ns), ("List".into(), true));
        assert_eq!(s("Main LIST", &ns), ("Main".into(), true));
        assert_eq!(s("Main", &ns), ("Main".into(), false));
        // Bare LIST (no alignment called List): flag, empty name -> pick.
        assert_eq!(s("LIST", &["Main"]), (String::new(), true));
        assert_eq!(s("Curb List", &["Curb"]), ("Curb".into(), true));
        assert_eq!(s("", &ns), (String::new(), false));
    }

    /// RD_ALIGNWIDEN's dialog: the offsets to choose from, each one's side
    /// and widenings listed, IN and OUT 20, linear.
    #[test]
    fn widen_dialog_fill() {
        let def = widen_open().modal_dialog().expect("open");
        let find = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).cloned();
        match find("alignment") {
            Some(DialogControl::Choice { options, .. }) => assert_eq!(options, ["Main Road_offset_5", "Left Edge"]),
            other => panic!("expected the alignment Choice, got {other:?}"),
        }
        match find("type") {
            Some(DialogControl::Choice { options, .. }) => assert_eq!(options, ["Linear", "Smooth"]),
            other => panic!("expected the type Choice, got {other:?}"),
        }
        assert_eq!(widen_shown(&def), ["0", "", "", "", "20", "20", "0"]);
        let info: Vec<String> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::InfoText { text, .. } => Some(text.clone()),
            _ => None,
        }).collect();
        assert!(info.iter().any(|t| t == "Main Road_offset_5 (R 5.000 m): 1) 0+200.00 – 0+250.00 at 8.000 m, in 20.000 m linear, out 20.000 m linear"), "{info:?}");
        assert!(info.iter().any(|t| t == "Left Edge (L 4.000 m): no widenings"), "{info:?}");
    }

    /// OK dispatches the typed form (names with spaces as the rest, blank
    /// IN/OUT left to the default); bad values, the wrong side, an overlap
    /// or a widening off the offset reopen with the error and the values
    /// kept; Cancel ends. Closed, the dialog is not offered again.
    #[test]
    fn widen_dialog_responses() {
        let mut d = widen_open();
        assert_eq!(dispatch_of(widen_submit(&mut d, 0, ["0+050", "100", "R 7", "", "10"], 1)), "RD_ALIGNWIDEN FROM=0+050 TO=100 OFFSET=R7 OUT=10 TYPE=SMOOTH Main Road_offset_5");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // The parent isn't loaded: only the dialog's own checks.
        let mut d = widen_open();
        assert_eq!(dispatch_of(widen_submit(&mut d, 1, ["10", "40", "-6", "5", "5"], 0)), "RD_ALIGNWIDEN FROM=10 TO=40 OFFSET=-6 IN=5 OUT=5 TYPE=LINEAR Left Edge");

        for (t, f, err) in [
            (0, ["", "100", "7", "20", "20"], "give the From station"),
            (0, ["50", "100", "", "20", "20"], "give the total offset"),
            (0, ["x", "100", "7", "20", "20"], "'x' is not a station"),
            (0, ["100", "50", "7", "20", "20"], "From station 100 must be before To station 50"),
            (0, ["50", "100", "L7", "20", "20"], "same side as the offset (5.000 m)"),
            (1, ["50", "100", "6", "20", "20"], "same side as the offset (-4.000 m)"),
            (0, ["50", "100", "abc", "20", "20"], "Total offset 'abc': needs a number"),
            (0, ["50", "100", "7", "-1", "20"], "Transition in '-1': needs a length of 0 or more"),
            (0, ["150", "190", "7", "20", "20"], "overlaps the one before it"),
            (0, ["450", "490", "7", "20", "20"], "runs off the offset"),
        ] {
            let mut d = widen_open();
            assert!(matches!(widen_submit(&mut d, t, f, 1), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains(err), "{err}: {:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            let mut want = vec![t.to_string()];
            want.extend(f.map(String::from));
            want.push("1".into());
            assert_eq!(widen_shown(&def).to_vec(), want);
        }

        let mut d = widen_open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn connect_open() -> ConnectDialog {
        ConnectDialog::new(vec![("Main St".into(), Some((0.0, 500.0))), ("Side Rd".into(), Some((1000.0, 1300.0))), ("Broken".into(), None)])
    }

    fn connect_submit(d: &mut ConnectDialog, first: usize, from: &str, second: usize, to: &str, r: &str, name: &str) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (k, i) in [("first", first), ("second", second)] {
            v.insert(k.to_string(), DialogValue::Choice { index: i, text: d.ends[i].0.clone() });
        }
        for (k, t) in [("from", from), ("to", to), ("r", r), ("name", name)] {
            v.insert(k.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn connect_shown(def: &DialogDef) -> [String; 6] {
        let shown = |id: &str| {
            def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                _ => None,
            })
        };
        ["first", "from", "second", "to", "r", "name"].map(|id| shown(id).unwrap_or_else(|| panic!("no {id}")))
    }

    /// RD_ALIGNCONNECT's dialog: the alignments in both choices (the second
    /// one preselected for the end), blank fields.
    #[test]
    fn connect_dialog_fill() {
        let def = connect_open().modal_dialog().expect("open");
        let find = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).cloned();
        for id in ["first", "second"] {
            match find(id) {
                Some(DialogControl::Choice { options, .. }) => assert_eq!(options, ["Main St", "Side Rd", "Broken"]),
                other => panic!("expected the {id} Choice, got {other:?}"),
            }
        }
        assert_eq!(connect_shown(&def), ["0", "", "1", "", "", ""].map(String::from));
        let one = ConnectDialog::new(vec![("Only".into(), None)]);
        assert_eq!(connect_shown(&one.modal_dialog().unwrap())[2], "0");
    }

    /// OK with both stations dispatches FROM=/TO=; with neither it runs the
    /// two picks here (a dispatch would reach start_interactive, whose
    /// Enter the host sends at once), then dispatches their line. Bad
    /// values reopen with the error and the values kept; Cancel ends.
    /// Closed, the dialog is not offered again.
    #[test]
    fn connect_dialog_responses() {
        let ok = |first, from: &str, second, to: &str, r: &str, name: &str| {
            let mut d = connect_open();
            let line = dispatch_of(connect_submit(&mut d, first, from, second, to, r, name));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            line
        };
        assert_eq!(ok(0, "0+250", 1, "1+100", "75.5", ""), "RD_ALIGNCONNECT R=75.5 FROM=Main_St@0+250 TO=Side_Rd@1+100");
        assert_eq!(ok(1, "1300", 2, "99999", "40", "Link"), "RD_ALIGNCONNECT R=40 FROM=Side_Rd@1300 TO=Broken@99999 NAME=Link");

        // Both stations blank: OK must not dispatch into the pick.
        let mut d = connect_open();
        assert!(matches!(connect_submit(&mut d, 0, "", 1, "", "50", ""), CommandStep::NeedPoint), "OK must not dispatch into the pick");
        assert!(d.modal_dialog().is_none(), "the dialog closed");
        assert!(d.prompt().contains("Pick the first alignment"), "{}", d.prompt());
        assert!(matches!(d.on_object_pick(Handle::from(0x2Bu64), [10.0, 20.0, 0.0]), CommandStep::NeedPoint));
        assert!(d.prompt().contains("Pick the second alignment"), "{}", d.prompt());
        assert_eq!(
            dispatch_of(d.on_object_pick(Handle::from(0x2Cu64), [30.0, 40.0, 0.0])),
            "RD_ALIGNCONNECT FROM=#2B@10.0000,20.0000 TO=#2C@30.0000,40.0000 R=50"
        );
        assert!(matches!(d.on_enter(), CommandStep::Done), "the picks are over");

        // The same with a NAME=; Enter at the picks cancels as the typed form does.
        let mut d = connect_open();
        assert!(matches!(connect_submit(&mut d, 0, "", 1, "", "50", " Ramp  A "), CommandStep::NeedPoint));
        assert!(matches!(d.on_object_pick(Handle::from(0x2Bu64), [1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert_eq!(
            dispatch_of(d.on_object_pick(Handle::from(0x2Cu64), [3.0, 4.0, 0.0])),
            "RD_ALIGNCONNECT FROM=#2B@1.0000,2.0000 TO=#2C@3.0000,4.0000 R=50 NAME=Ramp_A"
        );

        let mut d = connect_open();
        assert!(matches!(connect_submit(&mut d, 0, "", 1, "", "50", ""), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel), "Enter at the pick cancels, as the typed form's");

        for (from, to, r, name, err) in [
            ("", "", "", "", "give the radius R"),
            ("", "", "0", "", "R '0' is not a radius above 0"),
            ("", "", "-5", "", "R '-5'"),
            ("", "", "abc", "", "R 'abc'"),
            ("100", "", "50", "", "give both stations"),
            ("", "1100", "50", "", "give both stations"),
            ("x", "1100", "50", "", "FROM: 'x' is not a station"),
            ("100", "900", "50", "", "TO: station 0+900.00 is not on 'Side Rd' (1+000.00 to 1+300.00)"),
            ("600", "1100", "50", "", "FROM: station 0+600.00 is not on 'Main St'"),
            ("", "", "50", "side rd", "already an alignment named 'side rd'"),
            ("", "", "50", "Main_St", "already an alignment named 'Main St'"),
            ("", "", "50", "#1A", "can't be an alignment name"),
        ] {
            let mut d = connect_open();
            assert!(matches!(connect_submit(&mut d, 0, from, 1, to, r, name), CommandStep::NeedPoint), "{from} {to} {r} {name}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(connect_shown(&def), ["0", from, "1", to, r, name].map(String::from));
        }

        let mut d = connect_open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// FROM= and TO= carry the alignment as one `_`-for-space token before
    /// @; a real `_` beside the spaced spelling would name another one.
    #[test]
    fn connect_dialog_refuses_an_alignment_that_reads_as_another() {
        let mut d = ConnectDialog::new(vec![("Main St".into(), Some((0.0, 500.0))), ("Main_St".into(), Some((0.0, 500.0)))]);
        assert!(matches!(connect_submit(&mut d, 0, "100", 1, "200", "50", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another alignment"), "{:?}", d.error);
    }

    /// A= and B= carry one `_`-for-space token each: choosing the spaced
    /// alignment when the literal `_` one exists would read the wrong one.
    #[test]
    fn curb_dialog_refuses_an_alignment_that_reads_as_another() {
        let mut d = CurbDialog::new(vec!["Main St".into(), "Main_St".into()]);
        assert!(matches!(curb_submit(&mut d, 0, 1, ["3", "3", "8", "", ""]), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("another alignment"), "{:?}", d.error);
    }

    fn curb_open() -> CurbDialog {
        CurbDialog::new(vec!["Main St".into(), "Side Rd".into(), "Main Road_offset_5".into()])
    }

    fn curb_submit(d: &mut CurbDialog, a: usize, b: usize, f: [&str; 5]) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        for (k, i) in [("a", a), ("b", b)] {
            v.insert(k.to_string(), DialogValue::Choice { index: i, text: d.names[i].clone() });
        }
        for (k, t) in ["offa", "offb", "r", "quadrant", "name"].into_iter().zip(f) {
            v.insert(k.to_string(), DialogValue::Text(t.into()));
        }
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn curb_shown(def: &DialogDef) -> [String; 7] {
        let shown = |id: &str| {
            def.rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
                DialogControl::Text { id: i, default, .. } if i == id => Some(default.clone()),
                DialogControl::Choice { id: i, default_index, .. } if i == id => Some(default_index.to_string()),
                _ => None,
            })
        };
        ["a", "offa", "b", "offb", "r", "quadrant", "name"].map(|id| shown(id).unwrap_or_else(|| panic!("no {id}")))
    }

    /// RD_CURBRETURN's dialog: the alignments in both choices (B on the
    /// second one), blank fields.
    #[test]
    fn curb_dialog_fill() {
        let def = curb_open().modal_dialog().expect("open");
        let find = |id: &str| def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)).cloned();
        for id in ["a", "b"] {
            match find(id) {
                Some(DialogControl::Choice { options, .. }) => assert_eq!(options, ["Main St", "Side Rd", "Main Road_offset_5"]),
                other => panic!("expected the {id} Choice, got {other:?}"),
            }
        }
        assert_eq!(curb_shown(&def), ["0", "", "1", "", "", "", ""].map(String::from));
        assert_eq!(curb_shown(&CurbDialog::new(vec!["Only".into()]).modal_dialog().unwrap())[2], "0");
    }

    /// OK dispatches the typed form with a given corner; with a blank one
    /// it keeps the line and takes the corner pick itself, dispatching once
    /// at the click (Enter at the pick cancels, as the typed pick does).
    /// Bad values reopen with the error and the values kept; Cancel ends.
    /// Closed, the dialog is not offered again.
    #[test]
    fn curb_dialog_responses() {
        let ok = |a, b, f| {
            let mut d = curb_open();
            let line = dispatch_of(curb_submit(&mut d, a, b, f));
            assert!(d.modal_dialog().is_none());
            assert!(matches!(d.on_enter(), CommandStep::Done));
            line
        };
        // A given corner dispatches at OK, as before.
        assert_eq!(ok(1, 2, ["0", "3", "10", "100.5, 200", " Curb  NE "]), "RD_CURBRETURN A=Side_Rd B=Main_Road_offset_5 OFFA=0 OFFB=3 R=10 QUADRANT=100.5,200 NAME=Curb_NE");
        assert_eq!(ok(2, 0, ["1", "1", "8", "-3:4", ""]), "RD_CURBRETURN A=Main_Road_offset_5 B=Main_St OFFA=1 OFFB=1 R=8 QUADRANT=-3:4");

        // A blank corner must not dispatch: a Dispatch may not lead into the
        // pick, or the host's Enter would cancel it. OK keeps the line, the
        // click dispatches once with QUADRANT=, and a later Enter just ends.
        for (f, line) in [
            (["5", "4.5", "12", "", ""], "RD_CURBRETURN A=Main_St B=Side_Rd OFFA=5 OFFB=4.5 R=12 QUADRANT=100.5000,200.0000"),
            (["5", "4.5", "12", "", " Curb  NE "], "RD_CURBRETURN A=Main_St B=Side_Rd OFFA=5 OFFB=4.5 R=12 NAME=Curb_NE QUADRANT=100.5000,200.0000"),
        ] {
            let mut d = curb_open();
            let step = curb_submit(&mut d, 0, 1, f);
            assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
            assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
            assert!(d.prompt().contains("Pick inside the corner to round"), "{}", d.prompt());
            assert_eq!(dispatch_of(d.on_point([100.5, 200.0, 0.0])), line);
            assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
        }
        // Enter with no corner picked cancels, as the typed PickCorner does.
        let mut d = curb_open();
        assert!(matches!(curb_submit(&mut d, 0, 1, ["5", "4.5", "12", "", ""]), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Cancel));

        for (a, b, f, err) in [
            (0, 0, ["5", "5", "10", "", ""], "A and B must be two different alignments"),
            (0, 1, ["", "5", "10", "", ""], "give the offset from A"),
            (0, 1, ["5", "", "10", "", ""], "give the offset from B"),
            (0, 1, ["-1", "5", "10", "", ""], "offset from A '-1' is not a number of at least 0"),
            (0, 1, ["5", "x", "10", "", ""], "offset from B 'x'"),
            (0, 1, ["5", "5", "", "", ""], "give the radius R"),
            (0, 1, ["5", "5", "0", "", ""], "R '0' is not a radius above 0"),
            (0, 1, ["5", "5", "abc", "", ""], "R 'abc'"),
            (0, 1, ["5", "5", "10", "100", ""], "corner point '100': write x,y"),
            (0, 1, ["5", "5", "10", "a,b", ""], "corner point 'a,b'"),
            (0, 1, ["5", "5", "10", "", "side rd"], "already an alignment named 'side rd'"),
            (0, 1, ["5", "5", "10", "", "Main_Road_offset_5"], "already an alignment named 'Main Road offset 5'"),
            (0, 1, ["5", "5", "10", "", "#1A"], "can't be an alignment name"),
        ] {
            let mut d = curb_open();
            assert!(matches!(curb_submit(&mut d, a, b, f), CommandStep::NeedPoint), "{f:?}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(curb_shown(&def), [a.to_string(), f[0].into(), b.to_string(), f[1].into(), f[2].into(), f[3].into(), f[4].into()]);
        }

        let mut d = curb_open();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The point pick keeps the station range in the line it dispatches.
    #[test]
    fn offset_point_keeps_range() {
        let mut pick = PickOffsetPoint { name: "Main St".into(), a: line(0.0), opts: "FROM=10".into() };
        assert_eq!(dispatch_of(pick.on_point([5.0, 100.0, 0.0])), "RD_ALIGNOFFSET 5 FROM=10 Main St");
        let mut pick = PickOffsetPoint { name: "Main St".into(), a: line(0.0), opts: String::new() };
        assert_eq!(dispatch_of(pick.on_point([-2.0, 100.0, 0.0])), "RD_ALIGNOFFSET -2 Main St");
    }

    #[test]
    fn pi_tool_inputs_and_errors() {
        assert_eq!(xy_point("AT", "200.5,100").unwrap(), Point::new(100.0, 200.5), "x is easting, y northing");
        assert_eq!(xy_point("AT", "1:2").unwrap(), Point::new(2.0, 1.0));
        assert!(xy_point("AT", "1").unwrap_err().contains("AT=x,y"));
        assert!(xy_point("FROM", "a,b").unwrap_err().contains("FROM=x,y"));
        // A too-large radius names its PI; the message locates it on the old alignment.
        let pis = vec![
            build::Pi::new(Point::new(0.0, 0.0), None),
            build::Pi { point: Point::new(0.0, 100.0), radius: Some(5000.0), spiral_in: 0.0, spiral_out: 0.0, ..Default::default() },
            build::Pi::new(Point::new(100.0, 200.0), None),
        ];
        let e = build::from_pis(&pis).unwrap_err().0;
        let before = Alignment::new(&AlignmentData { coord_geom: build::from_pis(&[pis[0], build::Pi::new(pis[1].point, None), pis[2]]).unwrap(), ..Default::default() }).unwrap();
        let msg = pi_error(&e, &pis, &before);
        assert!(msg.starts_with("Radius 5000 at PI 2 is too large"), "{msg}");
        assert!(msg.contains("(that PI is at N 0.000 E 100.000, near station 0+100.00)") && msg.ends_with("Nothing changed."), "{msg}");
    }

    /// RD_PICURVE R=FIT: the option forms, and the refusals before any edit.
    #[test]
    fn picurve_fit_options() {
        let opts = |s: &str| split_args(s).0;
        assert_eq!(parse_curve_edit(&opts("R=FIT")), Ok(CurveEdit::Fit { side: None, spiral: None }));
        assert_eq!(parse_curve_edit(&opts("R=fit SIDE=prev L=30")), Ok(CurveEdit::Fit { side: Some(build::CurveSide::Prev), spiral: Some(30.0) }));
        assert_eq!(parse_curve_edit(&opts("R=100 L=20")), Ok(CurveEdit::Radius { radius: Some(100.0), spiral: Some(20.0) }));
        assert_eq!(parse_curve_edit(&opts("R=-")), Ok(CurveEdit::Radius { radius: None, spiral: None }));
        assert!(parse_curve_edit(&opts("SIDE=PREV")).unwrap_err().contains("Give the radius"));
        assert!(parse_curve_edit(&opts("R=100 SIDE=PREV")).unwrap_err().contains("only goes with R=FIT"));
        assert!(parse_curve_edit(&opts("R=FIT SIDE=LEFT")).unwrap_err().contains("needs PREV or NEXT"));
        assert!(parse_curve_edit(&opts("R=FIT L=-1")).unwrap_err().contains("0 or more"));
        assert!(parse_curve_edit(&opts("R=x")).unwrap_err().contains("R=FIT"));
    }

    #[test]
    fn pi_labels_text_and_side() {
        assert_eq!(draw::dms_whole(45.0), "45°00'00\"");
        assert_eq!(draw::dms_whole(12.5083333333), "12°30'30\"");
        assert_eq!(draw::dms_whole(0.99999), "1°00'00\"", "rounded to the second");
        let p = |x: f64, y: f64| Point::new(y, x);
        // East to (300,0), then a 45° right turn to the south-east, then 90° left to the north-east.
        let pts = [p(0.0, 0.0), p(300.0, 0.0), p(500.0, -200.0), p(700.0, 0.0)];
        let d = layout_alignment("A", &pts, &PiCurves::parse(Some("100"), None).unwrap(), 1000.0).unwrap();
        let a = Alignment::new(&d).unwrap();
        let labels = draw::pi_labels(&a, draw::StationFormat::default(), 2.0, 3.0);
        assert_eq!(labels.len(), 2);
        let with = build::to_pis_with_stations(&a).unwrap();
        assert_eq!(labels[0].lines[0], "PI 2");
        assert_eq!(labels[0].lines[1], format!("STA {}", draw::format_station(with[1].1, 2)));
        assert_eq!(labels[0].lines[2], "\u{394} 45°00'00\" R");
        assert_eq!(labels[1].lines[0], "PI 3");
        assert_eq!(labels[1].lines[2], "\u{394} 90°00'00\" L");
        // PI 2's station is its curve's PC station plus the tangent, 1000 + 300 − T + T = 1300.
        assert!((with[1].1 - 1300.0).abs() < 1e-6);
        // Outside the turn, away from the curve: heading east and turning right
        // to the south-east, the curve is south-west of the PI, so the label goes
        // along u_in − u_out, to the north and a little east.
        let (x, y) = labels[0].at;
        assert!(y > 0.0 && x > 300.0, "{:?}", labels[0].at);
        let centre = a.elements.iter().find_map(|e| match e { Element::Curve(c) => Some(c.center), _ => None }).unwrap();
        assert!((x - 300.0) * (centre.e - 300.0) + y * centre.n < 0.0, "the label and the curve's centre are on opposite sides of the PI");
        // The upright block clears the PI itself by the gap: its widest line
        // and its three rows bound it, and the nearer face stands gap away.
        let h = 2.0;
        let half_w = crate::plabel::width(&labels[0].lines[1], h) / 2.0;
        // Three rows 1.5 heights apart, each one height tall: 4h high.
        let half_h = 2.0 * h;
        let (dx, dy) = ((x - 300.0).abs() - half_w, y.abs() - half_h);
        let clear = dx.max(0.0).hypot(dy.max(0.0));
        assert!((clear - 3.0).abs() < 1e-9, "the block clears the PI by the gap, not {clear}");
        // The left turn at (500,-200) curves up, so its label is below it.
        assert!(labels[1].at.1 < -200.0);
        // Off in label sets saved before PI labels existed.
        let old: draw::LabelSet = serde_json::from_str(r#"{"majorStation": 100.0, "piLines": true, "segments": true}"#).unwrap();
        assert!(!old.pi_labels && draw::LabelSet::default().pi_labels);
        assert!(draw::alignment_pi_labels(&a, &old, &mut Default::default()).is_empty());
        assert_eq!(draw::alignment_pi_labels(&a, &draw::LabelSet::default(), &mut Default::default()).len(), 6);
    }

    /// RD_PIINSERT/RD_PIMOVE: with the PIs known the picks are applied here
    /// too (preview and nearest PI follow); after an object pick the clicks
    /// go raw and the command finds the PI.
    #[test]
    fn pi_picks_dispatch_once() {
        let pis = vec![Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(100.0, 0.0), None), Pi::new(Point::new(100.0, 100.0), None)];
        let mut c = PickPi::new(PiTool::Insert, "Main".into(), Some(pis.clone()), String::new());
        c.on_point([0.0, 50.0, 0.0]);
        assert_eq!(c.pis.as_ref().unwrap().len(), 4);
        c.on_point([50.0, 100.0, 0.0]);
        assert_eq!(c.pis.as_ref().unwrap().len(), 5);
        assert_eq!(dispatched(c.on_enter()), "RD_PIINSERT AT=0.0000,50.0000 Main\nRD_PIINSERT AT=50.0000,100.0000 Main");

        let mut c = PickPi::new(PiTool::Move, "Main".into(), Some(pis.clone()), String::new());
        assert!(matches!(c.on_point([2.0, 98.0, 0.0]), CommandStep::NeedPoint));
        assert_eq!(c.prompt(), "RD_PIMOVE  Main: pick the new location of PI 2:");
        assert_eq!(c.on_cursor_move([10.0, 90.0, 0.0]).len(), 2);
        c.on_point([10.0, 90.0, 0.0]);
        // The PI moved here too: the next pick near the old place finds PI 2 again at its new place.
        assert_eq!(c.pis.as_ref().unwrap()[1].point, Point::new(90.0, 10.0));
        assert_eq!(dispatched(c.on_enter()), "RD_PIMOVE FROM=0.0000,100.0000 AT=10.0000,90.0000 Main");

        let mut c = picked(PickPi::new(PiTool::Move, String::new(), None, String::new()), "RD_PIMOVE");
        c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]);
        c.on_point([2.0, 98.0, 0.0]);
        assert_eq!(c.prompt(), "RD_PIMOVE  the selected alignment: pick the new location of the PI:");
        c.on_point([10.0, 90.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_PIMOVE FROM=2.0000,98.0000 AT=10.0000,90.0000 #A2");
    }


    /// The alignment's file went to `align/deleted/`.
    fn in_bin(p: &Project, name: &str) -> bool {
        let stem = crate::project::file_stem(name);
        p.dir.join("align").join("deleted").join(format!("{stem}.json")).exists()
    }

    fn names(p: &Project) -> Vec<String> {
        let mut n: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
        n.sort();
        n
    }

    /// RD_ALIGNSPLIT on an alignment with users: refused (nothing changes)
    /// without FORCE; with it the parts replace it, followers become
    /// static and its profile, views and corridor still name it.
    #[test]
    fn split_with_users_needs_force() {
        use crate::project::tests::{populate, temp_project};
        let p = temp_project("splitforce");
        populate(&p, "Main");
        let before = names(&p);
        let e = split_in_project(&p, "Main", 40.0, false).unwrap_err();
        for user in ["offset 'Off' (follows it)", "profile 'FG'", "profile view 'PV'", "sample lines 'SL'", "corridor 'C1'", "its superelevation", "with FORCE"] {
            assert!(e.contains(user), "{user} missing from: {e}");
        }
        assert!(e.contains("corridor 'C2'"), "C2 is on Other but targets Main: {e}");
        assert_eq!(names(&p), before, "a refusal changes nothing");
        assert!(p.alignment("Off").unwrap().offset_of.is_some());

        let (one, two, notes) = split_in_project(&p, "Main", 40.0, true).unwrap();
        assert_eq!((one.name.as_deref(), two.name.as_deref()), (Some("Main 1"), Some("Main 2")));
        assert_eq!(names(&p), ["Main 1", "Main 2", "Off", "Other"]);
        assert!(in_bin(&p, "Main"));
        let (x, y) = (Alignment::new(&p.alignment("Main 1").unwrap()).unwrap(), Alignment::new(&p.alignment("Main 2").unwrap()).unwrap());
        assert!((x.sta_start - 0.0).abs() < 1e-9 && (x.sta_end() - 40.0).abs() < 1e-9);
        assert!((y.sta_start - 40.0).abs() < 1e-9 && (y.sta_end() - 100.0).abs() < 1e-9);
        assert!(p.alignment("Off").unwrap().offset_of.is_none(), "the follower is static now");
        assert!(notes.iter().any(|n| n.contains("Left behind, still naming 'Main'")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("Off no longer follows 'Main'")), "{notes:?}");
        // Left behind: they still name the alignment that is gone.
        assert_eq!(p.profiles("Main").len(), 1);
        assert_eq!(p.corridors()[0].alignment, "Main");
        // Splitting again is refused: the parts' names are taken.
        p.save_alignment(&AlignmentData { name: Some("Main".into()), ..p.alignment("Main 1").unwrap() }).unwrap();
        assert!(split_in_project(&p, "Main", 20.0, true).unwrap_err().contains("already an alignment named 'Main 1'"));
    }

    /// RD_ALIGNJOIN: B with a profile is refused without FORCE (nothing
    /// changes); with FORCE B joins A (same stations and length as before
    /// the split) and B's profile is left behind. A with no users joins
    /// without FORCE.
    #[test]
    fn join_with_users_needs_force() {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use crate::project::tests::temp_project;
        let p = temp_project("joinforce");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 200.0), Some(150.0)), Pi::new(Point::new(300.0, 500.0), None)];
        let main = AlignmentData { name: Some("Main".into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() };
        p.save_alignment(&main).unwrap();
        let whole = Alignment::new(&main).unwrap();
        split_in_project(&p, "Main", 1150.0, false).unwrap();
        let prof = ProfileData { name: "EG".into(), alignment: "Main 2".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1150.0, 1.0), Pvi::new(1200.0, 1.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&prof).unwrap();

        let e = join_in_project(&p, "Main_1", "Main_2", false).unwrap_err();
        assert!(e.contains("'Main 2' is used by profile 'EG'") && e.contains("Join it anyway with FORCE"), "{e}");
        assert_eq!(names(&p), ["Main 1", "Main 2"], "a refusal changes nothing");
        // Only B's users matter: A's profile doesn't block.
        assert!(join_in_project(&p, "Main 2", "Main 1", false).unwrap_err().contains("don't meet"), "wrong order is a geometry refusal");

        let (joined, nb, notes) = join_in_project(&p, "Main_1", "Main_2", true).unwrap();
        assert_eq!((joined.name.as_deref(), nb.as_str()), (Some("Main 1"), "Main 2"));
        assert_eq!(names(&p), ["Main 1"]);
        assert!(in_bin(&p, "Main 2"));
        assert!(notes.iter().any(|n| n.contains("Left behind, still naming 'Main 2': profile 'EG'")), "{notes:?}");
        assert_eq!(p.profiles("Main 2").len(), 1, "EG is left behind");
        let j = Alignment::new(&p.alignment("Main 1").unwrap()).unwrap();
        assert!((j.sta_start - whole.sta_start).abs() < 1e-6 && (j.length - whole.length).abs() < 1e-6, "{} {} vs {} {}", j.sta_start, j.length, whole.sta_start, whole.length);
        for s in [1000.0, 1100.0, 1150.0, 1250.0, whole.sta_end()] {
            let (a, b) = (whole.direction_at_station(s).unwrap().0, j.direction_at_station(s).unwrap().0);
            assert!(a.distance(b) < 1e-6, "station {s}: {a:?} vs {b:?}");
        }
    }

    /// Main 1 + Main 2 (a split; Main 2 has profile EG), Side Rd 1 + 2 (a
    /// split, spaces), Lane_A 1 + 2 (a '_' and spaces: the line can't
    /// carry it), K1 + K2 (meet at 45°), Ring Road and Ring_Road (the first
    /// reads back as the second).
    fn join_project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source};
        use crate::project::tests::temp_project;
        let p = temp_project(tag);
        let save = |name: &str, pts: &[(f64, f64)], sta: Option<f64>| {
            let pis: Vec<Pi> = pts.iter().map(|&(x, y)| Pi::new(Point::new(x, y), None)).collect();
            p.save_alignment(&AlignmentData { name: Some(name.into()), sta_start: sta, coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        };
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(300.0, 200.0), Some(150.0)), Pi::new(Point::new(300.0, 500.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Main".into()), sta_start: Some(1000.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        split_in_project(&p, "Main", 1150.0, false).unwrap();
        let prof = ProfileData { name: "EG".into(), alignment: "Main 2".into(), desc: None, source: Source::Layout, pvis: vec![Pvi::new(1150.0, 1.0), Pvi::new(1200.0, 1.0)], gaps: vec![], offset_of: None, superimposed_of: None };
        p.save_profile(&prof).unwrap();
        save("Side Rd", &[(1000.0, 0.0), (1000.0, 300.0)], None);
        split_in_project(&p, "Side Rd", 100.0, false).unwrap();
        save("Lane_A", &[(2000.0, 0.0), (2000.0, 300.0)], None);
        split_in_project(&p, "Lane_A", 100.0, false).unwrap();
        save("K1", &[(3000.0, 0.0), (3000.0, 100.0)], None);
        save("K2", &[(3000.0, 100.0), (3100.0, 200.0)], Some(100.0));
        save("Ring Road", &[(4000.0, 0.0), (4000.0, 100.0)], None);
        save("Ring_Road", &[(4000.0, 100.0), (4000.0, 200.0)], Some(100.0));
        p
    }

    fn join_index(d: &JoinDialog, name: &str) -> usize {
        (0..d.items.len()).find(|&i| d.name(i) == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    fn join_submit(d: &mut JoinDialog, a: &str, b: &str, force: bool) -> CommandStep {
        let (i, j) = (join_index(d, a), join_index(d, b));
        let mut v = std::collections::HashMap::new();
        v.insert("first".to_string(), DialogValue::Choice { index: i, text: a.into() });
        v.insert("second".to_string(), DialogValue::Choice { index: j, text: b.into() });
        v.insert("force".to_string(), DialogValue::Bool(force));
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn join_shown(def: &DialogDef) -> (usize, usize, bool) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, .. } if id == want => Some(*default_index),
            _ => None,
        });
        let force = controls.iter().find_map(|c| match c {
            DialogControl::Checkbox { id, default, .. } if id == "force" => Some(*default),
            _ => None,
        });
        (choice("first").unwrap(), choice("second").unwrap(), force.unwrap())
    }

    /// Every alignment is offered in both choices, the first and second
    /// chosen, FORCE off and explained. One alignment is not enough.
    #[test]
    fn join_dialog_fill() {
        let p = join_project("joinfill");
        let d = JoinDialog::from_project(&p);
        let def = d.modal_dialog().expect("open");
        let mut listed: Vec<String> = (0..d.items.len()).map(|i| d.name(i).to_owned()).collect();
        listed.sort();
        assert_eq!(listed, names(&p));
        assert_eq!(join_shown(&def), (0, 1, false));
        let both = def.rows.iter().flat_map(|r| r.controls.iter()).filter(|c| matches!(c, DialogControl::Choice { options, .. } if options.len() == listed.len())).count();
        assert_eq!(both, 2);
        assert!(d.items[join_index(&d, "Main 2")].1.iter().any(|u| u.contains("profile 'EG'")));
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::Checkbox { label, .. } if label.starts_with("FORCE:"))));
        assert_eq!(d.prompt(), "RD_ALIGNJOIN  Join alignments:");

        let one = crate::project::tests::temp_project("joinone");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 10.0), None)];
        one.save_alignment(&AlignmentData { name: Some("Only".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut d = JoinDialog::from_project(&one);
        assert_eq!((d.items.len(), d.second), (1, 0));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(Default::default())), CommandStep::NeedPoint));
        assert!(d.error.unwrap().contains("needs two alignments"));
    }

    /// OK dispatches the typed form; spaces go as '_' and read back to the
    /// same names, and it joins in the project. Closed, it is not offered
    /// again. Ring_Road (a real '_') round-trips too.
    #[test]
    fn join_dialog_joins() {
        let p = join_project("joinline");
        let mut d = JoinDialog::from_project(&p);
        let line = dispatch_of(join_submit(&mut d, "Side Rd 1", "Side Rd 2", false));
        assert_eq!(line, "RD_ALIGNJOIN A=Side_Rd_1 B=Side_Rd_2");
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        let (a, b, force) = join_line(line.strip_prefix("RD_ALIGNJOIN ").unwrap()).unwrap();
        let (joined, nb, _) = join_in_project(&p, &a, &b, force).unwrap();
        assert_eq!((joined.name.as_deref(), nb.as_str()), (Some("Side Rd 1"), "Side Rd 2"));
        assert!(!names(&p).contains(&"Side Rd 2".to_string()) && in_bin(&p, "Side Rd 2"));
        assert!((Alignment::new(&joined).unwrap().length - 300.0).abs() < 1e-6);

        // Ring_Road then a fresh Ring_Road-joinable piece: the real '_' is
        // found by the exact name first.
        let pis = [Pi::new(Point::new(4000.0, 200.0), None), Pi::new(Point::new(4000.0, 300.0), None)];
        p.save_alignment(&AlignmentData { name: Some("Ring End".into()), sta_start: Some(200.0), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        let mut d = JoinDialog::from_project(&p);
        let line = dispatch_of(join_submit(&mut d, "Ring_Road", "Ring End", false));
        assert_eq!(line, "RD_ALIGNJOIN A=Ring_Road B=Ring_End");
        let (a, b, force) = join_line(line.strip_prefix("RD_ALIGNJOIN ").unwrap()).unwrap();
        assert_eq!(join_in_project(&p, &a, &b, force).unwrap().0.name.as_deref(), Some("Ring_Road"));
    }

    /// Main 2 has a profile: without FORCE it reopens saying so (nothing
    /// done); ticked, the line carries FORCE and the join goes through.
    #[test]
    fn join_dialog_force() {
        let p = join_project("joinforcedlg");
        let mut d = JoinDialog::from_project(&p);
        assert!(matches!(join_submit(&mut d, "Main 1", "Main 2", false), CommandStep::NeedPoint));
        let e = d.error.clone().unwrap();
        assert!(e.contains("'Main 2' is used by") && e.contains("profile 'EG'") && e.contains("Tick FORCE"), "{e}");
        assert_eq!(join_shown(&d.modal_dialog().unwrap()), (join_index(&d, "Main 1"), join_index(&d, "Main 2"), false));
        assert!(p.alignment("Main 2").is_ok());
        let line = dispatch_of(join_submit(&mut d, "Main 1", "Main 2", true));
        assert_eq!(line, "RD_ALIGNJOIN A=Main_1 B=Main_2 FORCE");
        let (a, b, force) = join_line(line.strip_prefix("RD_ALIGNJOIN ").unwrap()).unwrap();
        assert!(force);
        join_in_project(&p, &a, &b, force).unwrap();
        assert!(p.alignment("Main 2").is_err() && p.alignment("Main 1").is_ok());
    }

    /// The same alignment twice, a gap, an angle and names the line can't
    /// carry reopen with the message and the values kept (nothing done);
    /// Cancel ends.
    #[test]
    fn join_dialog_refuses() {
        let p = join_project("joinrefuse");
        let before = names(&p);
        for (a, b, err) in [
            ("Side Rd 1", "Side Rd 1", "chosen twice"),
            ("Side Rd 2", "Side Rd 1", "They don't meet"),
            ("Main 1", "Side Rd 2", "They don't meet"),
            ("K1", "K2", "aren't tangent"),
            ("Ring Road", "Ring_Road", "can't name 'Ring Road'"),
        ] {
            let mut d = JoinDialog::from_project(&p);
            assert!(matches!(join_submit(&mut d, a, b, true), CommandStep::NeedPoint), "{a} {b}");
            assert!(d.error.as_deref().unwrap().contains(err), "{:?}", d.error);
            assert!(d.prompt().contains(err));
            assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
            let def = d.modal_dialog().expect("reopened");
            assert!(matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(err)));
            assert_eq!(join_shown(&def), (join_index(&d, a), join_index(&d, b), true));
        }
        // A name with a real _ is carried: the line's Lane_A_1 finds
        // 'Lane_A 1' through the one name lookup.
        assert_eq!(p.alignment("Lane_A_1").unwrap().name.as_deref(), Some("Lane_A 1"));
        let mut d = JoinDialog::from_project(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
        assert_eq!(names(&p), before);
    }

    /// The typed line reads as before: A=/B= or two words, FORCE last.
    #[test]
    fn join_line_forms() {
        assert_eq!(join_line("A=Main_1 B=Main_2").unwrap(), ("Main_1".into(), "Main_2".into(), false));
        assert_eq!(join_line("Main_1 Main_2 force").unwrap(), ("Main_1".into(), "Main_2".into(), true));
        assert!(join_line("A=x").unwrap_err().contains("Name the two alignments"));
        assert!(join_line("A=x B=y C=z").unwrap_err().contains("Unknown option 'C'"));
    }

    /// Main Road (type never set), its offset (never set: Offset), Rail 1
    /// (set to Rail), Ring Road and Ring_Road, and three names the line
    /// can't carry: an option, a pick and a doubled space.
    fn type_project(tag: &str, odd: bool) -> Project {
        use civil_engine::alignment::AlignmentKind;
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        let save = |name: &str, kind: Option<AlignmentKind>, offset_of: Option<OffsetOf>| {
            p.save_alignment(&AlignmentData { name: Some(name.into()), kind, offset_of, coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        };
        save("Main Road", None, None);
        save("Main Road_offset_5", None, Some(OffsetOf { parent: "Main Road".into(), offset: 5.0, ..Default::default() }));
        save("Rail 1", Some(AlignmentKind::Rail), None);
        save("Ring Road", None, None);
        save("Ring_Road", Some(AlignmentKind::Miscellaneous), None);
        if odd {
            for n in ["A=1", "#1", "Lane  2"] {
                save(n, None, None);
            }
        }
        p
    }

    fn type_index(d: &TypeDialog, name: &str) -> usize {
        d.items.iter().position(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    fn type_submit(d: &mut TypeDialog, name: &str, kind: civil_engine::alignment::AlignmentKind) -> CommandStep {
        let i = type_index(d, name);
        let k = TypeDialog::kind_index(kind);
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: i, text: name.into() });
        v.insert("type".to_string(), DialogValue::Choice { index: k, text: kind.label().into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn type_shown(def: &DialogDef) -> (usize, usize, usize) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.len())),
            _ => None,
        });
        let (a, _) = choice("alignment").unwrap();
        let (t, n) = choice("type").unwrap();
        (a, t, n)
    }

    /// The line read back as `align_type` reads it: the alignment it finds
    /// and the type it sets (none: it shows the type).
    fn type_read(p: &Project, line: &str) -> (String, Option<civil_engine::alignment::AlignmentKind>) {
        use civil_engine::alignment::AlignmentKind;
        let (opts, hex, rest) = split_args(line.strip_prefix("RD_ALIGNTYPE").expect("RD_ALIGNTYPE"));
        assert!(hex.is_none());
        let kind = opts.iter().map(|(k, v)| {
            assert_eq!(k, "TYPE");
            AlignmentKind::parse(v).expect("type parses")
        }).next();
        (p.alignment(&rest).unwrap().name.unwrap(), kind)
    }

    /// Every alignment and the five types are offered, opened on the first
    /// alignment's type; a type never set reads as the default.
    #[test]
    fn type_dialog_fill() {
        use civil_engine::alignment::AlignmentKind;
        let p = type_project("typefill", false);
        let d = TypeDialog::from_project(&p);
        let mut listed: Vec<String> = d.items.iter().map(|(n, _)| n.clone()).collect();
        listed.sort();
        assert_eq!(listed, names(&p));
        let def = d.modal_dialog().expect("open");
        let (a, t, n) = type_shown(&def);
        assert_eq!((a, n), (0, AlignmentKind::ALL.len()));
        assert_eq!(AlignmentKind::ALL[t], d.items[0].1);
        assert_eq!(d.items[type_index(&d, "Main Road")].1, AlignmentKind::Centerline);
        assert_eq!(d.items[type_index(&d, "Main Road_offset_5")].1, AlignmentKind::Offset);
        assert_eq!(d.items[type_index(&d, "Rail 1")].1, AlignmentKind::Rail);
        assert_eq!(d.prompt(), "RD_ALIGNTYPE  Alignment type:");
        // No alignments: nothing to offer (the command says so).
        let none = crate::project::tests::temp_project("typenone");
        assert!(TypeDialog::from_project(&none).items.is_empty());
    }

    /// Each type gives the typed line that sets it; the stored type gives
    /// the bare line that shows it.
    #[test]
    fn type_dialog_line_each_type() {
        use civil_engine::alignment::AlignmentKind;
        let p = type_project("typeline", false);
        for k in AlignmentKind::ALL {
            let mut d = TypeDialog::from_project(&p);
            // Open on Main Road first so no refill gets in the way.
            d.align = type_index(&d, "Main Road");
            d.shown = d.align;
            d.kind = TypeDialog::kind_index(AlignmentKind::Centerline);
            let line = dispatched(type_submit(&mut d, "Main Road", k));
            assert!(d.modal_dialog().is_none());
            if k == AlignmentKind::Centerline {
                assert_eq!(line, "RD_ALIGNTYPE Main Road");
                assert_eq!(type_read(&p, &line), ("Main Road".into(), None));
            } else {
                assert_eq!(line, format!("RD_ALIGNTYPE Main Road TYPE={}", k.label().replace(' ', "_").to_uppercase()));
                assert_eq!(type_read(&p, &line), ("Main Road".into(), Some(k)));
            }
        }
    }

    /// Another alignment with the type left as shown reopens on its type;
    /// with the type changed too it dispatches at once.
    #[test]
    fn type_dialog_refill() {
        use civil_engine::alignment::AlignmentKind;
        let p = type_project("typerefill", false);
        let mut d = TypeDialog::from_project(&p);
        let main = type_index(&d, "Main Road");
        d.align = main;
        d.shown = main;
        d.kind = TypeDialog::kind_index(AlignmentKind::Centerline);
        assert!(matches!(type_submit(&mut d, "Rail 1", AlignmentKind::Centerline), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("now shows that of 'Rail 1'"), "{:?}", d.error);
        let def = d.modal_dialog().expect("reopened");
        let (a, t, _) = type_shown(&def);
        assert_eq!((a, AlignmentKind::ALL[t]), (type_index(&d, "Rail 1"), AlignmentKind::Rail));
        assert!(d.prompt().contains("Fix the values"));
        // OK again: nothing changed, show it.
        assert_eq!(dispatched(type_submit(&mut d, "Rail 1", AlignmentKind::Rail)), "RD_ALIGNTYPE Rail 1");

        // Alignment and type both changed: set it.
        let mut d = TypeDialog::from_project(&p);
        (d.align, d.shown, d.kind) = (main, main, 0);
        assert_eq!(dispatched(type_submit(&mut d, "Rail 1", AlignmentKind::CurbReturn)), "RD_ALIGNTYPE Rail 1 TYPE=CURB_RETURN");
        // Same type on both (Ring Road is Centerline too): no refill needed.
        let mut d = TypeDialog::from_project(&p);
        (d.align, d.shown, d.kind) = (main, main, 0);
        assert_eq!(dispatched(type_submit(&mut d, "Ring Road", AlignmentKind::Centerline)), "RD_ALIGNTYPE Ring Road");
    }

    /// Names with spaces and '_' go on the line as they are and read back
    /// as themselves; one that reads as an option, a pick or another name
    /// is refused with the values kept. Cancel dispatches nothing.
    #[test]
    fn type_dialog_names_and_refusals() {
        use civil_engine::alignment::AlignmentKind;
        let p = type_project("typenames", true);
        for (name, k) in [("Ring Road", AlignmentKind::Rail), ("Ring_Road", AlignmentKind::Offset), ("Main Road_offset_5", AlignmentKind::Miscellaneous)] {
            let mut d = TypeDialog::from_project(&p);
            let i = type_index(&d, name);
            (d.align, d.shown, d.kind) = (i, i, TypeDialog::kind_index(d.items[i].1));
            let line = dispatched(type_submit(&mut d, name, k));
            assert_eq!(type_read(&p, &line), (name.to_string(), Some(k)), "{line}");
        }
        for name in ["A=1", "#1", "Lane  2"] {
            let mut d = TypeDialog::from_project(&p);
            let i = type_index(&d, name);
            (d.align, d.shown, d.kind) = (i, i, 0);
            assert!(matches!(type_submit(&mut d, name, AlignmentKind::Rail), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().starts_with("the typed line can't name"), "{:?}", d.error);
            let (a, t, _) = type_shown(&d.modal_dialog().expect("reopened"));
            assert_eq!((a, AlignmentKind::ALL[t]), (i, AlignmentKind::Rail));
        }
        let mut d = TypeDialog::from_project(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn curve_index(d: &CurveDialog, name: &str) -> usize {
        d.names.iter().position(|n| n == name).unwrap_or_else(|| panic!("{name} not listed"))
    }

    /// Submit the dialog: alignment, R, L and the SIDE index.
    fn curve_submit(d: &mut CurveDialog, name: &str, r: &str, l: &str, side: usize) -> CommandStep {
        let mut v = std::collections::HashMap::new();
        v.insert("alignment".to_string(), DialogValue::Choice { index: curve_index(d, name), text: name.into() });
        v.insert("r".to_string(), DialogValue::Text(r.into()));
        v.insert("l".to_string(), DialogValue::Text(l.into()));
        v.insert("side".to_string(), DialogValue::Choice { index: side, text: CURVE_SIDES[side].0.into() });
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// The dialog's controls: (alignment index, R, L, SIDE index, sides offered).
    fn curve_shown(def: &DialogDef) -> (usize, String, String, usize, usize) {
        let controls: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).collect();
        let choice = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Choice { id, default_index, options, .. } if id == want => Some((*default_index, options.len())),
            _ => None,
        }).unwrap();
        let text = |want: &str| controls.iter().find_map(|c| match c {
            DialogControl::Text { id, default, .. } if id == want => Some(default.clone()),
            _ => None,
        }).unwrap();
        let (s, n) = choice("side");
        (choice("alignment").0, text("r"), text("l"), s, n)
    }

    /// The line read back as `pi_tool` reads it: the alignment and the edit,
    /// with the pick's `AT=` set aside.
    fn curve_read(p: &Project, line: &str) -> (String, CurveEdit) {
        let (opts, hex, rest) = split_args(line.strip_prefix("RD_PICURVE").expect("RD_PICURVE"));
        assert!(hex.is_none());
        assert!(opts.iter().all(|(k, _)| ["AT", "R", "L", "SIDE"].contains(&k.as_str())), "{line}");
        let edit: Vec<(String, String)> = opts.into_iter().filter(|(k, _)| k != "AT").collect();
        (p.alignment(&rest).unwrap().name.unwrap(), parse_curve_edit(&edit).expect("parses"))
    }

    /// OK must not dispatch: a Dispatch may not lead into the PI clicks, or
    /// the host's Enter would cancel them. It goes on to the clicks itself,
    /// and only their Enter dispatches, once; a later Enter ends.
    fn curve_pick(d: &mut CurveDialog, name: &str, r: &str, l: &str, side: usize, pts: &[[f64; 3]]) -> String {
        let step = curve_submit(d, name, r, l, side);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the clicks: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        for pt in pts {
            assert!(matches!(d.on_point(*pt), CommandStep::NeedPoint));
        }
        match d.on_enter() {
            CommandStep::Dispatch(line) => {
                assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
                line
            }
            other => panic!("expected one dispatch at Enter, got {other:?}"),
        }
    }

    /// Every alignment is offered, R and L blank, SIDE on Default; no
    /// alignments leaves nothing to offer (the command says so).
    #[test]
    fn curve_dialog_fill() {
        let p = type_project("curvefill", false);
        let d = CurveDialog::from_project(&p);
        let mut listed = d.names.clone();
        listed.sort();
        assert_eq!(listed, names(&p));
        assert_eq!(curve_shown(&d.modal_dialog().expect("open")), (0, String::new(), String::new(), 0, 3));
        assert_eq!(d.prompt(), "RD_PICURVE  PI curve:");
        let none = crate::project::tests::temp_project("curvenone");
        assert!(CurveDialog::from_project(&none).names.is_empty());
    }

    /// R as a radius, FIT or -, with L and SIDE, gives the typed options;
    /// each PI click is one typed `AT=` line and Enter dispatches them all
    /// once, which reads back as the same edit.
    #[test]
    fn curve_dialog_lines() {
        use build::CurveSide;
        let p = type_project("curveline", false);
        let cases: [(&str, &str, usize, &str, CurveEdit); 7] = [
            ("250", "", 0, "R=250", CurveEdit::Radius { radius: Some(250.0), spiral: None }),
            ("250", "40", 0, "R=250 L=40", CurveEdit::Radius { radius: Some(250.0), spiral: Some(40.0) }),
            ("-", "", 0, "R=-", CurveEdit::Radius { radius: None, spiral: None }),
            ("FIT", "", 0, "R=FIT", CurveEdit::Fit { side: None, spiral: None }),
            ("fit", "0", 1, "R=fit L=0 SIDE=PREV", CurveEdit::Fit { side: Some(CurveSide::Prev), spiral: Some(0.0) }),
            (" FIT ", "", 2, "R=FIT SIDE=NEXT", CurveEdit::Fit { side: Some(CurveSide::Next), spiral: None }),
            ("12.5", " 7 ", 0, "R=12.5 L=7", CurveEdit::Radius { radius: Some(12.5), spiral: Some(7.0) }),
        ];
        for (r, l, side, opts, edit) in cases {
            let mut d = CurveDialog::from_project(&p);
            let line = curve_pick(&mut d, "Main Road", r, l, side, &[[0.0, 0.0, 0.0]]);
            assert_eq!(line, format!("RD_PICURVE AT=0.0000,0.0000 {opts} Main Road"));
            assert_eq!(curve_read(&p, &line), ("Main Road".into(), edit));
        }
        // Every click is its own line, all dispatched at Enter.
        let mut d = CurveDialog::from_project(&p);
        let line = curve_pick(&mut d, "Main Road", "250", "", 0, &[[10.0, 20.0, 0.0], [30.5, 40.25, 0.0]]);
        assert_eq!(line, "RD_PICURVE AT=10.0000,20.0000 R=250 Main Road\nRD_PICURVE AT=30.5000,40.2500 R=250 Main Road");
        // Enter with no clicks ends with nothing dispatched, as the typed
        // form's Enter does.
        let mut d = CurveDialog::from_project(&p);
        assert!(matches!(curve_submit(&mut d, "Main Road", "250", "", 0), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none());
        assert!(d.prompt().contains("pick near the PI to set its curve"), "{}", d.prompt());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad R, L or SIDE reopen with the message and the values kept.
    #[test]
    fn curve_dialog_value_refusals() {
        let p = type_project("curvebad", false);
        for (r, l, side, msg) in [
            ("", "", 0, "Give the radius"),
            ("0", "", 0, "needs a radius above 0"),
            ("abc", "", 0, "R=FIT, or -"),
            ("250", "-5", 0, "0 or more"),
            ("250", "x", 0, "0 or more"),
            ("250", "", 1, "only goes with R=FIT"),
            ("2 50", "", 0, "R=2 50: give one value"),
            ("250", "4 0", 0, "L=4 0: give one value"),
            ("250", "#1", 0, "L=#1: give one value"),
            ("250", "L=3", 0, "0 or more"),
        ] {
            let mut d = CurveDialog::from_project(&p);
            let i = curve_index(&d, "Rail 1");
            assert!(matches!(curve_submit(&mut d, "Rail 1", r, l, side), CommandStep::NeedPoint), "{r} {l}");
            assert!(d.error.as_deref().unwrap().contains(msg), "{r} {l}: {:?}", d.error);
            assert!(d.prompt().contains("Fix the values"));
            assert_eq!(curve_shown(&d.modal_dialog().expect("reopened")), (i, r.trim().into(), l.trim().into(), side, 3));
        }
    }

    /// Names with spaces and '_' read back as themselves; one that reads as
    /// an option, a pick or another name is refused. Cancel dispatches nothing.
    #[test]
    fn curve_dialog_names_and_cancel() {
        let p = type_project("curvenames", true);
        for name in ["Ring Road", "Ring_Road", "Main Road_offset_5", "Rail 1"] {
            let mut d = CurveDialog::from_project(&p);
            let line = curve_pick(&mut d, name, "100", "", 0, &[[0.0, 0.0, 0.0]]);
            assert_eq!(curve_read(&p, &line), (name.to_string(), CurveEdit::Radius { radius: Some(100.0), spiral: None }), "{line}");
        }
        for name in ["A=1", "#1", "Lane  2"] {
            let mut d = CurveDialog::from_project(&p);
            let i = curve_index(&d, name);
            assert!(matches!(curve_submit(&mut d, name, "FIT", "", 2), CommandStep::NeedPoint), "{name}");
            assert!(d.error.as_deref().unwrap().starts_with("the typed line can't name"), "{:?}", d.error);
            assert_eq!(curve_shown(&d.modal_dialog().expect("reopened")), (i, "FIT".into(), String::new(), 2, 3));
        }
        let mut d = CurveDialog::from_project(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Bad typed arguments to the alignment edit commands: refused with a
    /// message, never a panic.
    #[test]
    fn bad_alignment_edit_arguments_are_refused() {
        for a in ["", "Main", "Main FORCE", "AT=", "AT=nan", "AT=inf", "AT=1e400", "X=1"] {
            assert!(split_line(a).is_err(), "split_line({a:?})");
        }
        assert!(split_line("Main AT=1+000 FORCE").is_ok());
        for a in ["", "One", "A=x B=y C=z"] {
            assert!(join_line(a).is_err(), "join_line({a:?})");
        }
        assert_eq!(join_line("A=One B=Two").unwrap(), ("One".into(), "Two".into(), false));
        let mut set = draw::LabelSet::default();
        for a in ["MAJOR=-1", "MAJOR=nan", "TEXT=inf", "MAJOR", "X=1", "STATIONS=maybe"] {
            assert!(apply_label_args(&mut set, a).is_err(), "apply_label_args({a:?})");
        }
        assert!(apply_label_args(&mut set, "MAJOR=100 TEXT=2.5").is_ok());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = split_line(a);
            let _ = join_line(a);
            let _ = apply_label_args(&mut set, a);
        }
    }
}
