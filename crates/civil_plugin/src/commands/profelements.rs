//! `RD_PROFELEMENTS`: the element (sub-entity) grid of a design profile
//! (Civil 3D's Profile Layout Parameters table): one row per tangent and
//! vertical curve, with the curve's length and K editable and every other
//! cell put back.
//!
//! Edits are checked as `RD_PVICURVE` does (`Profile::build`, so a curve
//! that would overlap its neighbours is refused), but on the final profile
//! only: one OK can lengthen one curve and shorten its neighbour together.
//! They are saved with `save_profile_edit`.
//!
//! The typed apply form (which the dialog's OK dispatches) is
//! `RD_PROFELEMENTS <profile> [ALIGN=] PVI=<n> L=<m>|K=<K> …`, with each
//! `PVI=` starting a new one-based PVI edit, so a grid with several changed
//! curves is applied in one command.

use super::*;
use civil_engine::profile::{Element as ProfileElement, Pvi, Profile, ProfileData, Source, VCurve};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The grid's columns: type, start and end station, length, grade, K and
/// curve kind. Only [`LENGTH`] and [`K`] are read from a curve row.
const HEADERS: [&str; 7] = ["Type", "Start", "End", "Length", "Grade", "K", "Curve"];
const LENGTH: usize = 3;
const K: usize = 5;

/// A value read from the grid (or typed): the curve's new total length or
/// its new K. K is the length per 1% of grade change.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CurveValue {
    Length(f64),
    K(f64),
}

/// The typed `RD_PROFELEMENTS` line.
#[derive(Debug, PartialEq)]
struct ProfElementsArgs {
    /// The profile name (may be empty: the command's bare form).
    name: String,
    align: Option<String>,
    /// (0-based PVI index, its new value); empty for the grid form.
    edits: Vec<(usize, CurveValue)>,
}

impl ProfElementsArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (opts, hex, name) = split_args(args);
        if let Some(h) = hex {
            return Err(format!("RD_PROFELEMENTS doesn't pick objects (got #{h})."));
        }
        let mut align = None;
        let mut raw: Vec<(usize, Option<f64>, Option<f64>)> = Vec::new();
        for (k, v) in &opts {
            match k.as_str() {
                "ALIGN" | "ALIGNMENT" => align = Some(v.clone()),
                "PVI" => {
                    let n = v.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| format!("PVI={v}: needs a PVI number from 1"))?;
                    if raw.iter().any(|(i, ..)| *i + 1 == n) {
                        return Err(format!("PVI={n} is given twice."));
                    }
                    raw.push((n - 1, None, None));
                }
                "L" | "K" => {
                    let n = raw.last().map(|e| e.0 + 1).ok_or_else(|| format!("{k}={v}: give PVI=<n> before it"))?;
                    let num = v.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: needs a number above 0"))?;
                    let slot = if k == "L" { &mut raw.last_mut().unwrap().1 } else { &mut raw.last_mut().unwrap().2 };
                    if slot.replace(num).is_some() {
                        return Err(format!("PVI {n}: {k}= is given twice."));
                    }
                }
                _ => return Err(format!("Unknown option '{k}' (ALIGN, PVI, L, K)")),
            }
        }
        let edits = raw
            .into_iter()
            .map(|(i, l, k)| match (l, k) {
                (Some(_), Some(_)) => Err(format!("PVI {}: give L= or K=, not both.", i + 1)),
                (Some(l), None) => Ok((i, CurveValue::Length(l))),
                (None, Some(k)) => Ok((i, CurveValue::K(k))),
                (None, None) => Err(format!("PVI {}: give its new L= or K=.", i + 1)),
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { name, align, edits })
    }
}

/// `RD_PROFELEMENTS [profile] [ALIGN=] [PVI=<n> L=<m> | K=<K>]…`: with no
/// edits, opens the element grid of a design profile: a table of its
/// tangents and curves. Bare, with several design profiles it first asks
/// which (or on `ALIGN=`, which of that alignment's); with one it opens the
/// grid directly. A typed `PVI=` group applies that curve change without
/// the grid.
pub fn prof_elements(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let a = ProfElementsArgs::parse(args)?;
        let p = project::current(host)?;
        if !a.edits.is_empty() {
            let mut pr = find_profile(&p, &a.name, a.align.as_deref())?;
            if pr.source != Source::Layout {
                return Err(format!("'{}' is a surface profile; curves go on design profiles.", pr.name));
            }
            let al = Alignment::new(&p.alignment_stored(&pr.alignment)?).map_err(|e| e.to_string())?;
            pr.pvis = edited_pvis(&pr.pvis, &al, &a.edits)?;
            save_profile_edit(host, &p, &al, &pr, "RD_PROFELEMENTS")?;
            let what = if a.edits.len() == 1 { "1 curve".to_owned() } else { format!("{} curves", a.edits.len()) };
            host.push_info(&format!("Civil-OCS: '{}': {what} updated.", pr.name));
            return Ok(());
        }
        let d = if a.name.is_empty() {
            ProfElementsDialog::from_project(p, a.align.as_deref())?
        } else {
            let pr = find_profile(&p, &a.name, a.align.as_deref())?;
            if pr.source != Source::Layout {
                return Err(format!("'{}' is a surface profile; curves go on design profiles.", pr.name));
            }
            ProfElementsDialog::for_profile(p, pr)?
        };
        host.start_interactive(crate::commands::polished(Box::new(d)));
        Ok(())
    });
}

/// One grid row's fixed part: the row as first shown (all cells) and, for a
/// curve, the PVI whose curve it is. A tangent has no editable cell.
#[derive(Debug, Clone)]
struct RowMeta {
    /// 0-based index into the profile's PVIs, for a curve row.
    pvi: Option<usize>,
    original: Vec<String>,
}

/// The element grid of one profile, with its rows.
struct TableStage {
    profile: ProfileEntry,
    alignment: Alignment,
    pvis: Vec<Pvi>,
    meta: Vec<RowMeta>,
    /// What the grid shows now (after an error the typed cells are kept).
    rows: Vec<Vec<String>>,
    error: Option<String>,
}

impl TableStage {
    fn new(p: &Project, entry: ProfileEntry, pr: ProfileData) -> Result<Self, String> {
        if pr.source != Source::Layout {
            return Err(format!("'{}' is a surface profile; curves go on design profiles.", pr.name));
        }
        let alignment = Alignment::new(&p.alignment_stored(&pr.alignment)?).map_err(|e| e.to_string())?;
        let (rows, meta) = element_rows(&pr.pvis, &alignment)?;
        Ok(Self { profile: entry, alignment, pvis: pr.pvis, meta, rows, error: None })
    }

    /// The submitted rows checked: the edits to apply, or the message that
    /// reopens the grid. The whole edited profile is checked once, as
    /// `RD_PVICURVE` does, so a curve that would overlap its neighbours is
    /// refused here too — but only the final profile matters, so one OK can
    /// grow one curve and shrink its neighbour together. A cleared Length
    /// or K with no new value reopens the grid: that would drop the curve,
    /// which `RD_PVICURVE` does explicitly.
    fn check(&self, rows: &[Vec<String>]) -> Result<Vec<(usize, CurveValue)>, String> {
        if rows.len() != self.meta.len() {
            return Err(format!("the grid has {}; the profile has {}. Rows can't be added or removed.", plural(rows.len(), "row"), self.meta.len()));
        }
        let show = |s: f64| draw::format_station(self.alignment.internal_to_station(s), 2);
        let mut edits = Vec::new();
        for (i, (m, r)) in self.meta.iter().zip(rows).enumerate() {
            let Some(pvi) = m.pvi else { continue };
            let p = self.pvis[pvi];
            let where_ = format!("PVI {} at {}", pvi + 1, show(p.station));
            let cell = |col: usize| r.get(col).map(|s| s.trim()).unwrap_or("");
            let old_l = m.original.get(LENGTH).map(|s| s.trim()).unwrap_or("");
            let old_k = m.original.get(K).map(|s| s.trim()).unwrap_or("");
            let new_l = changed(cell(LENGTH), old_l, "the length").map_err(|e| format!("Row {}, {where_}: {e}", i + 1))?;
            let new_k = changed(cell(K), old_k, "K").map_err(|e| format!("Row {}, {where_}: {e}", i + 1))?;
            let value = match (new_l, new_k) {
                (Cell::Same, Cell::Same) => continue,
                (Cell::New(l), Cell::Same | Cell::Cleared) => CurveValue::Length(l),
                (Cell::Same | Cell::Cleared, Cell::New(k)) => CurveValue::K(k),
                (Cell::New(l), Cell::New(k)) => {
                    let dg = grade_change(&self.pvis, pvi)?;
                    if dg.abs() < 1e-12 {
                        return Err(format!("{where_}: the grades either side are equal, so K gives no length; change the length only."));
                    }
                    let from_k = k * (dg * 100.0).abs();
                    let tol = 0.0005 * (dg * 100.0).abs() + 1e-6;
                    if (from_k - l).abs() > tol {
                        return Err(format!("{where_}: the length {l} and K {k} disagree (K gives {from_k:.3} m); give one of them."));
                    }
                    CurveValue::Length(l)
                }
                // A cleared cell is only fine beside a new value: alone it
                // would drop the curve's definition, which this grid can't
                // do (and must not do silently).
                (Cell::Same, Cell::Cleared) | (Cell::Cleared, Cell::Same) | (Cell::Cleared, Cell::Cleared) => {
                    return Err(format!("{where_}: the length or K was cleared with no new value; a curve needs one (RD_PVICURVE removes a curve)."));
                }
            };
            edits.push((pvi, value));
        }
        if !edits.is_empty() {
            edited_pvis(&self.pvis, &self.alignment, &edits)?;
        }
        Ok(edits)
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new(format!("Element Table of '{}'", self.profile.name)).width(780.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}. The profile is unchanged."), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Grade is the grade entering a curve. Only a curve's Length and K are read; every other cell is put back. Length is the whole curve; K is the length per 1% of grade change. Editing an offset or superimposed profile's curves unlinks it.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Table {
            id: "elements".into(),
            label: None,
            headers: HEADERS.iter().map(|h| h.to_string()).collect(),
            rows: self.rows.clone(),
            allow_add: false,
            allow_delete: false,
        })
        .submit_label("Apply")
    }
}

/// A profile in the grid dialog's picker: its name and alignment.
#[derive(Debug, Clone, PartialEq)]
struct ProfileEntry {
    name: String,
    alignment: String,
}

enum Stage {
    /// Several design profiles: choose one (OK never dispatches into a pick).
    Pick { pick: usize, error: Option<String> },
    Table(Box<TableStage>),
}

/// The bare `RD_PROFELEMENTS` dialog: a Choice of design profiles when the
/// project has several (one opens the grid at once), then the element grid.
/// OK writes the edit line and dispatches it; a bad value, a curve that
/// can't fit or an edit that adds or drops rows reopens the grid with the
/// message, keeping the typed length and K. Cancel changes nothing.
struct ProfElementsDialog {
    project: Project,
    profiles: Vec<ProfileEntry>,
    stage: Stage,
    /// OK or Cancel was given (see `SurfProfileDialog::closed`).
    closed: bool,
}

impl ProfElementsDialog {
    /// The bare command: the picker when several design profiles exist (on
    /// `align` when given), else the only one's grid.
    fn from_project(p: Project, align: Option<&str>) -> Result<Self, String> {
        let aligns = match align {
            Some(a) => vec![p.alignment(a)?],
            None => p.alignments(),
        };
        let mut profiles = Vec::new();
        for data in aligns {
            let Some(an) = data.name else { continue };
            for pr in p.profiles(&an).into_iter().filter(|f| f.source == Source::Layout) {
                profiles.push(ProfileEntry { name: pr.name, alignment: an.clone() });
            }
        }
        match profiles.len() {
            0 => Err(match align {
                Some(a) => format!("No design profile on '{a}' (make one with RD_PVI, RD_PROFCOPY or RD_PROFIMPORT)."),
                None => "The project has no design profiles (make one with RD_PVI, RD_PROFCOPY or RD_PROFIMPORT).".into(),
            }),
            1 => {
                let e = profiles.into_iter().next().unwrap();
                let pr = find_profile(&p, &e.name, Some(&e.alignment))?;
                Self::for_profile(p, pr)
            }
            _ => Ok(Self { project: p, profiles, stage: Stage::Pick { pick: 0, error: None }, closed: false }),
        }
    }

    /// The grid of one profile (the typed form named it).
    fn for_profile(p: Project, pr: ProfileData) -> Result<Self, String> {
        let entry = ProfileEntry { name: pr.name.clone(), alignment: pr.alignment.clone() };
        let table = TableStage::new(&p, entry.clone(), pr)?;
        Ok(Self { project: p, profiles: vec![entry], stage: Stage::Table(Box::new(table)), closed: false })
    }

    fn dialog(&self) -> DialogDef {
        match &self.stage {
            Stage::Pick { pick, error } => {
                let mut d = DialogDef::new("Element Table").width(480.0);
                if let Some(e) = error {
                    d = d.with_control(DialogControl::InfoText { text: format!("Not opened: {e}"), align_h: None });
                }
                d.with_control(DialogControl::Choice {
                    id: "profile".into(),
                    label: "Design profile:".into(),
                    options: self.profiles.iter().map(|p| format!("{} ({})", p.name, p.alignment)).collect(),
                    default_index: *pick,
                })
                .with_control(DialogControl::InfoText {
                    text: "The element grid shows one row per tangent and curve of a design profile; only a curve's length and K can be changed.".into(),
                    align_h: None,
                })
                .submit_label("Open")
            }
            Stage::Table(t) => t.dialog(),
        }
    }
}

impl InteractiveCommand for ProfElementsDialog {
    fn prompt(&self) -> String {
        match &self.stage {
            Stage::Pick { error: Some(e), .. } => format!("RD_PROFELEMENTS  {e}. Fix it:"),
            Stage::Pick { .. } => "RD_PROFELEMENTS  Element grid:".into(),
            Stage::Table(t) => match &t.error {
                Some(e) => format!("RD_PROFELEMENTS  {e}. Fix the grid:"),
                None => format!("RD_PROFELEMENTS  Elements of '{}':", t.profile.name),
            },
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
        // The picker only moves on to the grid; it never dispatches a line
        // that would come back to a pick.
        if let Stage::Pick { pick, error } = &mut self.stage {
            if let Some(DialogValue::Choice { index, .. }) = values.get("profile") {
                if *index < self.profiles.len() {
                    *pick = *index;
                }
            }
            let entry = self.profiles[*pick].clone();
            let loaded = find_profile(&self.project, &entry.name, Some(&entry.alignment)).and_then(|pr| TableStage::new(&self.project, entry, pr));
            match loaded {
                Ok(t) => {
                    self.stage = Stage::Table(Box::new(t));
                    return CommandStep::NeedPoint;
                }
                Err(e) => {
                    *error = Some(e);
                    return CommandStep::NeedPoint;
                }
            }
        }
        let Stage::Table(t) = &mut self.stage else { unreachable!() };
        let Some(DialogValue::Table(rows)) = values.get("elements") else {
            self.closed = true;
            return CommandStep::Done;
        };
        let found = t.check(rows);
        let (name, alignment) = (t.profile.name.clone(), t.profile.alignment.clone());
        match found {
            Ok(edits) if edits.is_empty() => {
                self.closed = true;
                CommandStep::Done
            }
            Ok(edits) => match dispatch_line(&self.project, &name, &alignment, &edits) {
                Ok(line) => {
                    self.closed = true;
                    CommandStep::Dispatch(line)
                }
                Err(e) => {
                    let new = shown_rows(&t.meta, rows);
                    t.rows = new;
                    t.error = Some(e);
                    CommandStep::NeedPoint
                }
            },
            Err(e) => {
                let new = shown_rows(&t.meta, rows);
                t.rows = new;
                t.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The line the dialog's OK dispatches. It is read back as the typed
/// command would and must name this profile (and only it): a profile name
/// holding `=`, `#` or a stray space-replacing `_` that would read as
/// another profile is refused instead of applying to the wrong one.
fn dispatch_line(project: &Project, name: &str, alignment: &str, edits: &[(usize, CurveValue)]) -> Result<String, String> {
    let opts: Vec<String> = edits
        .iter()
        .map(|(i, v)| match v {
            CurveValue::Length(l) => format!("PVI={} L={l}", i + 1),
            CurveValue::K(k) => format!("PVI={} K={k}", i + 1),
        })
        .collect();
    let opts = opts.join(" ");
    let with = format!("RD_PROFELEMENTS {name} ALIGN={} {opts}", alignment.replace(' ', "_"));
    let without = format!("RD_PROFELEMENTS {name} {opts}");
    for line in [with, without] {
        let args = line.strip_prefix("RD_PROFELEMENTS").unwrap_or_default();
        let Ok(parsed) = ProfElementsArgs::parse(args) else { continue };
        let Ok(pr) = find_profile(project, &parsed.name, parsed.align.as_deref()) else { continue };
        if pr.name == name && pr.alignment == alignment && parsed.edits == edits {
            return Ok(line);
        }
    }
    Err(format!("the typed line can't name '{name}' on '{alignment}' (it reads as another name, an option or a pick); rename it first"))
}

/// The submitted row text with the cells that are only for reading put
/// back. A curve's typed Length and K are kept for the reopened grid; a
/// tangent row, or a response with a different number of rows, shows the
/// original rows.
fn shown_rows(meta: &[RowMeta], submitted: &[Vec<String>]) -> Vec<Vec<String>> {
    if submitted.len() != meta.len() {
        return meta.iter().map(|m| m.original.clone()).collect();
    }
    meta.iter()
        .zip(submitted)
        .map(|(m, r)| {
            let mut out = m.original.clone();
            if m.pvi.is_some() {
                for col in [LENGTH, K] {
                    if let Some(v) = r.get(col) {
                        if let Some(slot) = out.get_mut(col) {
                            *slot = v.trim().to_owned();
                        }
                    }
                }
            }
            out
        })
        .collect()
}

/// One editable cell against the value first shown.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Cell {
    /// As first shown (a cleared cell that was already empty stays so).
    Same,
    /// Cleared when it held a value.
    Cleared,
    /// A new positive number.
    New(f64),
}

/// `new` against the cell as first shown: unchanged, cleared, or its new
/// positive number.
fn changed(new: &str, old: &str, what: &str) -> Result<Cell, String> {
    let read = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let new_v = match read(new) {
        Some(v) if v > 0.0 => Some(v),
        Some(_) => return Err(format!("{what} '{new}' needs a value above 0")),
        None if new.trim().is_empty() => None,
        None => return Err(format!("{what} '{new}' is not a number")),
    };
    Ok(match (new_v, read(old)) {
        (Some(v), Some(o)) if v == o => Cell::Same,
        (Some(v), _) => Cell::New(v),
        (None, Some(_)) => Cell::Cleared,
        (None, None) => Cell::Same,
    })
}

/// The grade change at PVI `i` (fraction), from its neighbours.
fn grade_change(pvis: &[Pvi], i: usize) -> Result<f64, String> {
    if i == 0 || i + 1 >= pvis.len() {
        return Err(format!("PVI {} is an end of the profile: it has no curve.", i + 1));
    }
    let (a, p, b) = (pvis[i - 1], pvis[i], pvis[i + 1]);
    let g1 = (p.elevation - a.elevation) / (p.station - a.station);
    let g2 = (b.elevation - p.elevation) / (b.station - p.station);
    Ok(g2 - g1)
}

/// The profile with the edits applied, checked once at the end with
/// `Profile::build` exactly as `RD_PVICURVE`'s `set_curve` does — but on the
/// final profile only, so an OK that grows one curve and shrinks its
/// neighbour together is accepted. No PVI is changed when the result is
/// refused.
fn edited_pvis(pvis: &[Pvi], a: &Alignment, edits: &[(usize, CurveValue)]) -> Result<Vec<Pvi>, String> {
    let show = |s: f64| draw::format_station(a.internal_to_station(s), 2);
    let mut out = pvis.to_vec();
    let mut done = Vec::new();
    for &(i, value) in edits {
        if done.contains(&i) {
            return Err(format!("PVI {} is edited twice.", i + 1));
        }
        done.push(i);
        let Some(p) = out.get(i).copied() else { return Err(format!("The profile has no PVI {}.", i + 1)) };
        if i == 0 || i + 1 == out.len() {
            return Err(format!("PVI {} is an end of the profile: it has no curve.", i + 1));
        }
        let Some(curve) = p.curve else {
            return Err(format!("PVI {} at {} has no curve; add one with RD_PVICURVE.", i + 1, show(p.station)));
        };
        let (before, after) = (out[i - 1], out[i + 1]);
        let g1 = (p.elevation - before.elevation) / (p.station - before.station);
        let g2 = (after.elevation - p.elevation) / (after.station - p.station);
        let dg = g2 - g1;
        let (lin, lout) = match curve {
            VCurve::Parabola { length: Some(l), .. } => (l / 2.0, l / 2.0),
            VCurve::Parabola { k: Some(k), .. } => {
                let l = k * (dg * 100.0).abs();
                (l / 2.0, l / 2.0)
            }
            VCurve::Parabola { .. } => return Err(format!("The curve at {} has no length or K.", show(p.station))),
            VCurve::Unsymmetric { length_in, length_out } => (length_in, length_out),
            VCurve::Circular { length: Some(l), .. } => (l / 2.0, l / 2.0),
            VCurve::Circular { radius: Some(r), .. } => {
                let l = r * (g2.atan() - g1.atan()).abs();
                (l / 2.0, l / 2.0)
            }
            VCurve::Circular { .. } => return Err(format!("The curve at {} has no length or radius.", show(p.station))),
        };
        let length = match value {
            CurveValue::Length(l) => l,
            CurveValue::K(k) => {
                if dg.abs() < 1e-12 {
                    return Err(format!("PVI {} at {}: the grades either side are equal, so K gives no length; change the length.", i + 1, show(p.station)));
                }
                k * (dg * 100.0).abs()
            }
        };
        if !(length.is_finite() && length > 0.0) {
            return Err(format!("PVI {} at {}: a curve length of {length} m won't do.", i + 1, show(p.station)));
        }
        let new = match curve {
            VCurve::Parabola { .. } => match value {
                CurveValue::Length(l) => VCurve::Parabola { length: Some(l), k: None },
                CurveValue::K(k) => VCurve::Parabola { length: None, k: Some(k) },
            },
            VCurve::Circular { .. } => VCurve::Circular { length: Some(length), radius: None },
            VCurve::Unsymmetric { .. } => {
                let total = lin + lout;
                if !(total.is_finite() && total > 0.0) {
                    return Err(format!("PVI {} at {}: the curve has no length to scale.", i + 1, show(p.station)));
                }
                let new_lin = lin * length / total;
                VCurve::Unsymmetric { length_in: new_lin, length_out: length - new_lin }
            }
        };
        out[i].curve = Some(new);
    }
    Profile::build(&out).map_err(|e| format!("{}. The curve must fit between its neighbours' curves.", e.message(&show)))?;
    Ok(out)
}

/// Rows for the profile's elements: one per tangent and curve, with the
/// curve's PVI index remembered.
fn element_rows(pvis: &[Pvi], a: &Alignment) -> Result<(Vec<Vec<String>>, Vec<RowMeta>), String> {
    let show = |s: f64| draw::format_station(a.internal_to_station(s), 2);
    let num = |v: f64| {
        let v = if v.abs() < 0.0005 { 0.0 } else { v };
        format!("{v:.3}")
    };
    let prof = Profile::build(pvis).map_err(|e| e.message(&show))?;
    let mut rows = Vec::new();
    let mut meta = Vec::new();
    for e in &prof.elements {
        let (row, pvi) = match *e {
            ProfileElement::Tangent { s0, z0, s1, z1 } => {
                let g = if s1 > s0 { (z1 - z0) / (s1 - s0) } else { 0.0 };
                (vec!["Tangent".to_owned(), show(s0), show(s1), num(s1 - s0), num(g * 100.0), String::new(), String::new()], None)
            }
            ProfileElement::Parabola { pvi: (ps, _), g1, g2, lin, lout } => {
                let i = pvis
                    .iter()
                    .position(|q| (q.station - ps).abs() < 1e-9 && q.curve.is_some())
                    .ok_or_else(|| format!("The curve at {} isn't a stored PVI curve; report this.", show(ps)))?;
                let kind = match pvis[i].curve {
                    Some(VCurve::Parabola { .. }) => "Parabola",
                    Some(VCurve::Circular { .. }) => "Circular",
                    Some(VCurve::Unsymmetric { .. }) => "Unsymmetric",
                    None => unreachable!(),
                };
                let dg = g2 - g1;
                let k = if dg.abs() > 1e-12 { num((lin + lout) / (dg * 100.0).abs()) } else { String::new() };
                (vec!["Curve".to_owned(), show(ps - lin), show(ps + lout), num(lin + lout), num(g1 * 100.0), k, kind.to_owned()], Some(i))
            }
        };
        meta.push(RowMeta { pvi, original: row.clone() });
        rows.push(row);
    }
    Ok((rows, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Main Road: FG (0:100, 30:103 with a parabola L 20, 60:100,
    /// 100:104), EG (surface) and Flat (no curve); Ring_Road: Lane 2
    /// (0:100, 50:95 with a circular R 400, 100:100). As
    /// `profile::tests::curve_project`, for the grid.
    fn elements_project(tag: &str) -> Project {
        use civil_engine::profile::{ProfileData, Pvi, Source, VCurve};
        let p = crate::project::tests::temp_project(tag);
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        for name in ["Main Road", "Ring_Road"] {
            p.save_alignment(&AlignmentData { name: Some(name.into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        }
        let save = |name: &str, align: &str, source: Source, pvis: Vec<Pvi>| {
            p.save_profile(&ProfileData { name: name.into(), alignment: align.into(), source, pvis, ..Default::default() }).unwrap();
        };
        let l20 = Some(VCurve::Parabola { length: Some(20.0), k: None });
        save("FG", "Main Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi { curve: l20, ..Pvi::new(30.0, 103.0) }, Pvi::new(60.0, 100.0), Pvi::new(100.0, 104.0)]);
        save("EG", "Main Road", Source::Surface { surface: "Ground".into(), offset: 0.0 }, vec![Pvi::new(0.0, 99.0), Pvi::new(50.0, 98.0), Pvi::new(100.0, 99.0)]);
        save("Flat", "Main Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi::new(100.0, 100.0)]);
        let r400 = Some(VCurve::Circular { length: None, radius: Some(400.0) });
        save("Lane 2", "Ring_Road", Source::Layout, vec![Pvi::new(0.0, 100.0), Pvi { curve: r400, ..Pvi::new(50.0, 95.0) }, Pvi::new(100.0, 100.0)]);
        p
    }

    fn clone_project(p: &Project) -> Project {
        Project { name: p.name.clone(), dir: p.dir.clone() }
    }

    fn open(p: &Project, name: &str, align: &str) -> ProfElementsDialog {
        let pr = find_profile(p, name, Some(align)).unwrap();
        ProfElementsDialog::for_profile(clone_project(p), pr).unwrap()
    }

    fn table(d: &ProfElementsDialog) -> &TableStage {
        match &d.stage {
            Stage::Table(t) => t,
            _ => panic!("the grid isn't open"),
        }
    }

    fn submit(rows: Vec<Vec<String>>) -> DialogResponse {
        DialogResponse::Submitted([("elements".to_string(), DialogValue::Table(rows))].into_iter().collect())
    }

    fn table_of(def: &DialogDef) -> (&Vec<String>, &Vec<Vec<String>>, bool, bool) {
        def.rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Table { id, headers, rows, allow_add, allow_delete, .. } if id == "elements" => {
                    Some((headers, rows, *allow_add, *allow_delete))
                }
                _ => None,
            })
            .expect("the element table")
    }

    impl ProfElementsDialog {
        /// The current error, for tests.
        fn error_text(&self) -> Option<String> {
            match &self.stage {
                Stage::Pick { error, .. } => error.clone(),
                Stage::Table(t) => t.error.clone(),
            }
        }
    }

    /// The typed apply line's result, for comparison with `RD_PVICURVE`.
    fn typed(p: &Project, args: &str) -> Result<Vec<Pvi>, String> {
        let a = ProfElementsArgs::parse(args)?;
        let pr = find_profile(p, &a.name, a.align.as_deref())?;
        let al = Alignment::new(&p.alignment_stored(&pr.alignment)?).map_err(|e| e.to_string())?;
        edited_pvis(&pr.pvis, &al, &a.edits)
    }

    #[test]
    fn grid_shows_one_row_per_tangent_and_curve() {
        let p = elements_project("gridrows");
        let d = open(&p, "FG", "Main Road");
        let def = d.modal_dialog().expect("the grid is offered");
        assert_eq!(def.title, "Element Table of 'FG'");
        let (headers, rows, add, delete) = table_of(&def);
        assert_eq!(headers, &HEADERS);
        assert!(!add && !delete, "the elements can't be added or removed");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], ["Tangent", "0+000.00", "0+020.00", "20.000", "10.000", "", ""]);
        assert_eq!(rows[1], ["Curve", "0+020.00", "0+040.00", "20.000", "10.000", "1.000", "Parabola"]);
        assert_eq!(rows[2], ["Tangent", "0+040.00", "0+060.00", "20.000", "-10.000", "", ""]);
        assert_eq!(rows[3], ["Tangent", "0+060.00", "0+100.00", "40.000", "10.000", "", ""]);
        assert_eq!(d.prompt(), "RD_PROFELEMENTS  Elements of 'FG':");
    }

    /// A grid length edit and the same change typed as RD_PVICURVE leave
    /// the same profile; so do a K edit, a circular length and an
    /// unsymmetric length.
    #[test]
    fn edits_match_rd_pvicurve() {
        let p = elements_project("gridequiv");
        let want = pvi_curve_edit(&p, "FG ALIGN=Main_Road STA=30 L=40").unwrap();
        assert_eq!(typed(&p, "FG ALIGN=Main_Road PVI=2 L=40").unwrap(), want.pr.pvis);
        let want = pvi_curve_edit(&p, "FG ALIGN=Main_Road STA=30 K=2").unwrap();
        assert_eq!(typed(&p, "FG ALIGN=Main_Road PVI=2 K=2").unwrap(), want.pr.pvis);
        let want = pvi_curve_edit(&p, "Lane 2 ALIGN=Ring_Road STA=50 TYPE=CIRCULAR L=50").unwrap();
        assert_eq!(typed(&p, "Lane 2 ALIGN=Ring_Road PVI=2 L=50").unwrap(), want.pr.pvis);
        let want = pvi_curve_edit(&p, "Lane 2 ALIGN=Ring_Road STA=50 TYPE=CIRCULAR L=75").unwrap();
        assert_eq!(typed(&p, "Lane 2 ALIGN=Ring_Road PVI=2 K=3.75").unwrap(), want.pr.pvis);
        // An unsymmetric curve scaled to a new total length (LIN 10, LOUT 20
        // → 6, 12 for K 0.6 at Δg 0.30).
        let uns = ProfileData {
            name: "Uns".into(),
            alignment: "Main Road".into(),
            source: Source::Layout,
            pvis: vec![
                Pvi::new(0.0, 100.0),
                Pvi { curve: Some(VCurve::Unsymmetric { length_in: 10.0, length_out: 20.0 }), ..Pvi::new(30.0, 103.0) },
                Pvi::new(60.0, 97.0),
            ],
            ..Default::default()
        };
        p.save_profile(&uns).unwrap();
        let want = pvi_curve_edit(&p, "Uns ALIGN=Main_Road STA=30 TYPE=UNSYMMETRIC LIN=6 LOUT=12").unwrap();
        assert_eq!(typed(&p, "Uns ALIGN=Main_Road PVI=2 K=0.6").unwrap(), want.pr.pvis);
        let want = pvi_curve_edit(&p, "Uns ALIGN=Main_Road STA=30 TYPE=UNSYMMETRIC LIN=15 LOUT=30").unwrap();
        assert_eq!(typed(&p, "Uns ALIGN=Main_Road PVI=2 L=45").unwrap(), want.pr.pvis);
    }

    #[test]
    fn several_curve_edits_apply_together() {
        let p = elements_project("gridmulti");
        p.save_profile(&ProfileData {
            name: "Two".into(),
            alignment: "Main Road".into(),
            pvis: vec![
                Pvi::new(0.0, 100.0),
                Pvi { curve: Some(VCurve::Parabola { length: Some(20.0), k: None }), ..Pvi::new(30.0, 103.0) },
                Pvi { curve: Some(VCurve::Parabola { length: Some(10.0), k: None }), ..Pvi::new(60.0, 101.0) },
                Pvi::new(100.0, 104.0),
            ],
            ..Default::default()
        })
        .unwrap();
        let out = typed(&p, "Two ALIGN=Main_Road PVI=2 L=24 PVI=3 K=1").unwrap();
        assert_eq!(out[1].curve, Some(VCurve::Parabola { length: Some(24.0), k: None }));
        assert_eq!(out[2].curve, Some(VCurve::Parabola { length: None, k: Some(1.0) }));
        Profile::new(&out).expect("the result is a valid profile");
        // One bad edit refuses the whole line.
        assert!(typed(&p, "Two ALIGN=Main_Road PVI=2 L=24 PVI=3 L=60").is_err());
        // The stored profile is untouched (the helper only reads it).
        assert_eq!(find_profile(&p, "Two", Some("Main Road")).unwrap().pvis[1].curve, Some(VCurve::Parabola { length: Some(20.0), k: None }));
    }

    /// Only the final profile is checked: growing PVI 2's curve to 54 would
    /// overlap PVI 3's old 10 m curve, but PVI 3 shrinking to 4 in the same
    /// OK leaves a 1 m gap. The order of the edits makes no difference.
    #[test]
    fn overlap_is_checked_on_the_final_profile_only() {
        let p = elements_project("gridfinal");
        p.save_profile(&ProfileData {
            name: "Two".into(),
            alignment: "Main Road".into(),
            pvis: vec![
                Pvi::new(0.0, 100.0),
                Pvi { curve: Some(VCurve::Parabola { length: Some(20.0), k: None }), ..Pvi::new(30.0, 103.0) },
                Pvi { curve: Some(VCurve::Parabola { length: Some(10.0), k: None }), ..Pvi::new(60.0, 101.0) },
                Pvi::new(100.0, 104.0),
            ],
            ..Default::default()
        })
        .unwrap();
        let grow_then_shrink = typed(&p, "Two ALIGN=Main_Road PVI=2 L=54 PVI=3 L=4").unwrap();
        let shrink_then_grow = typed(&p, "Two ALIGN=Main_Road PVI=3 L=4 PVI=2 L=54").unwrap();
        assert_eq!(grow_then_shrink, shrink_then_grow);
        assert_eq!(grow_then_shrink[1].curve, Some(VCurve::Parabola { length: Some(54.0), k: None }));
        assert_eq!(grow_then_shrink[2].curve, Some(VCurve::Parabola { length: Some(4.0), k: None }));
        Profile::new(&grow_then_shrink).expect("the final profile is valid");
        // The same order still fails when the final profile overlaps.
        assert!(typed(&p, "Two ALIGN=Main_Road PVI=2 L=54 PVI=3 L=20").is_err());
        // One grid OK applies both rows, in either order, without a refusal.
        let mut d = open(&p, "Two", "Main Road");
        let mut rows = table(&d).rows.clone();
        let row = |pvi: usize| table(&d).meta.iter().position(|m| m.pvi == Some(pvi)).unwrap();
        rows[row(1)][LENGTH] = "54".into();
        rows[row(2)][LENGTH] = "4".into();
        match d.on_dialog_response(submit(rows)) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFELEMENTS Two ALIGN=Main_Road PVI=2 L=54 PVI=3 L=4"),
            other => panic!("not dispatched: {other:?}"),
        }
    }

    /// A cleared Length or K with no new value would leave the curve
    /// undefined: the grid reopens with a message instead of closing
    /// unchanged. A cleared K beside a new Length is fine.
    #[test]
    fn a_cleared_cell_with_no_new_value_reopens() {
        let p = elements_project("gridblank");
        let before = find_profile(&p, "FG", Some("Main Road")).unwrap().pvis;
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        rows[1][LENGTH] = String::new();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error_text().unwrap().contains("RD_PVICURVE removes a curve"), "{:?}", d.error_text());
        // Behind the message, the typed blank is kept.
        assert_eq!(table_of(&d.modal_dialog().unwrap()).1[1][LENGTH], "");
        // A cleared K beside a new length applies the length.
        let mut rows = table_of(&d.modal_dialog().unwrap()).1.clone();
        rows[1][LENGTH] = "40".into();
        rows[1][K] = String::new();
        match d.on_dialog_response(submit(rows)) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFELEMENTS FG ALIGN=Main_Road PVI=2 L=40"),
            other => panic!("not dispatched: {other:?}"),
        }
        // A cleared K alone reopens too; nothing was written by the refusals.
        assert_eq!(find_profile(&p, "FG", Some("Main Road")).unwrap().pvis, before);
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        rows[1][K] = String::new();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error_text().unwrap().contains("RD_PVICURVE removes a curve"), "{:?}", d.error_text());
    }

    #[test]
    fn grid_ok_dispatches_the_edit_line() {
        let p = elements_project("gridok");
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        rows[1][LENGTH] = "40".into();
        match d.on_dialog_response(submit(rows)) {
            CommandStep::Dispatch(line) => {
                assert_eq!(line, "RD_PROFELEMENTS FG ALIGN=Main_Road PVI=2 L=40");
                // The line reads back as the same edit.
                let args = ProfElementsArgs::parse(line.strip_prefix("RD_PROFELEMENTS").unwrap()).unwrap();
                assert_eq!(args.edits, [(1, CurveValue::Length(40.0))]);
            }
            other => panic!("not dispatched: {other:?}"),
        }
        assert!(d.modal_dialog().is_none(), "the grid closes after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    #[test]
    fn grid_cancel_and_enter() {
        let p = elements_project("gridcancel");
        let mut d = open(&p, "FG", "Main Road");
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        let mut d = open(&p, "FG", "Main Road");
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_some());
    }

    #[test]
    fn other_cells_are_put_back() {
        let p = elements_project("gridputback");
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        // Only the curve's length is read; the rest is noise.
        rows[1][LENGTH] = "30".into();
        rows[1][1] = "9+999".into();
        rows[1][2] = "x".into();
        rows[1][4] = "99".into();
        rows[1][6] = "Circular".into();
        rows[0][LENGTH] = "500".into(); // a tangent's length is not editable
        match d.on_dialog_response(submit(rows)) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFELEMENTS FG ALIGN=Main_Road PVI=2 L=30"),
            other => panic!("not dispatched: {other:?}"),
        }
        // The typed path puts the other cells back too: only the length changes.
        let out = typed(&p, "FG ALIGN=Main_Road PVI=2 L=30").unwrap();
        assert_eq!(out[1].curve, Some(VCurve::Parabola { length: Some(30.0), k: None }));
        assert_eq!((out[1].station, out[1].elevation), (30.0, 103.0));
    }

    #[test]
    fn bad_edits_reopen_with_the_message_and_save_nothing() {
        let p = elements_project("gridbad");
        let before = find_profile(&p, "FG", Some("Main Road")).unwrap().pvis;
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        rows[1][LENGTH] = "abc".into();
        rows[1][1] = "9+999".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert_eq!(d.error_text().as_deref(), Some("Row 2, PVI 2 at 0+030.00: the length 'abc' is not a number"));
        let def = d.modal_dialog().expect("the grid opens again");
        let (_, back, _, _) = table_of(&def);
        assert_eq!(back[1][LENGTH], "abc", "the typed length is kept");
        assert_eq!(back[1][1], "0+020.00", "the other cells are put back");
        // A curve that would overlap its neighbours is refused the same way,
        // with the RD_PVICURVE message.
        let mut rows = back.clone();
        rows[1][LENGTH] = "200".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error_text().unwrap().contains("overlaps the next or previous one"), "{:?}", d.error_text());
        // Length and K that disagree are refused too.
        let mut rows = table_of(&d.modal_dialog().unwrap()).1.clone();
        rows[1][LENGTH] = "40".into();
        rows[1][K] = "9".into();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error_text().unwrap().contains("disagree"), "{:?}", d.error_text());
        // Nothing was written.
        assert_eq!(find_profile(&p, "FG", Some("Main Road")).unwrap().pvis, before);
    }

    #[test]
    fn rows_cannot_be_added_or_removed() {
        let p = elements_project("gridrows2");
        let mut d = open(&p, "FG", "Main Road");
        let mut rows = table(&d).rows.clone();
        rows.pop();
        assert!(matches!(d.on_dialog_response(submit(rows)), CommandStep::NeedPoint));
        assert!(d.error_text().unwrap().contains("can't be added or removed"), "{:?}", d.error_text());
        let def = d.modal_dialog().expect("the grid opens again");
        assert_eq!(table_of(&def).1.len(), 4, "the original rows are back");
    }

    #[test]
    fn several_profiles_pick_first_and_never_dispatch() {
        let p = elements_project("gridpick");
        let mut d = ProfElementsDialog::from_project(clone_project(&p), None).unwrap();
        let def = d.modal_dialog().expect("the picker is offered");
        assert_eq!(def.title, "Element Table");
        let choice = def
            .rows
            .iter()
            .flat_map(|r| &r.controls)
            .find_map(|c| match c {
                DialogControl::Choice { id, options, .. } if id == "profile" => Some(options.clone()),
                _ => None,
            })
            .expect("the profile choice");
        assert_eq!(choice, ["FG (Main Road)", "Flat (Main Road)", "Lane 2 (Ring_Road)"], "surface profiles are not offered");
        // OK opens the chosen profile's grid; it never dispatches (which
        // could come back to a pick).
        let response = DialogResponse::Submitted([("profile".to_string(), DialogValue::Choice { index: 2, text: String::new() })].into_iter().collect());
        assert!(matches!(d.on_dialog_response(response), CommandStep::NeedPoint));
        assert_eq!(d.prompt(), "RD_PROFELEMENTS  Elements of 'Lane 2':");
        assert_eq!(table(&d).rows[1][6], "Circular");
        // Cancel closes it.
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn one_profile_opens_its_grid_directly_and_align_filters() {
        let p = elements_project("gridone");
        let q = crate::project::tests::temp_project("gridonlyone");
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(0.0, 100.0), None)];
        q.save_alignment(&AlignmentData { name: Some("Solo".into()), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
        q.save_profile(&ProfileData { name: "FG".into(), alignment: "Solo".into(), pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 2.0)], ..Default::default() }).unwrap();
        let d = ProfElementsDialog::from_project(clone_project(&q), None).unwrap();
        assert!(matches!(d.stage, Stage::Table(_)));
        // ALIGN= picks one alignment's design profiles; Ring_Road has one.
        let d = ProfElementsDialog::from_project(clone_project(&p), Some("Ring_Road")).unwrap();
        assert!(matches!(d.stage, Stage::Table(_)));
        assert_eq!(table(&d).profile.name, "Lane 2");
        // None at all says so.
        let none = crate::project::tests::temp_project("gridnone");
        let e = ProfElementsDialog::from_project(none, None).err().unwrap();
        assert!(e.contains("no design profiles"), "{e}");
        let e = ProfElementsDialog::from_project(clone_project(&p), Some("Nowhere")).err().unwrap();
        assert!(e.contains("No alignment named"), "{e}");
    }

    #[test]
    fn surface_profiles_are_refused() {
        let p = elements_project("gridsurface");
        let pr = find_profile(&p, "EG", Some("Main Road")).unwrap();
        let e = ProfElementsDialog::for_profile(clone_project(&p), pr).err().unwrap();
        assert!(e.contains("is a surface profile"), "{e}");
    }

    #[test]
    fn zero_grade_change_curve_takes_a_length_but_not_a_k() {
        let p = elements_project("gridflat");
        let flat = vec![Pvi::new(0.0, 100.0), Pvi { curve: Some(VCurve::Parabola { length: Some(20.0), k: None }), ..Pvi::new(30.0, 100.0) }, Pvi::new(60.0, 100.0)];
        p.save_profile(&ProfileData { name: "Level".into(), alignment: "Main Road".into(), pvis: flat, ..Default::default() }).unwrap();
        let d = open(&p, "Level", "Main Road");
        let rows = table(&d).rows.clone();
        assert_eq!(rows[1][K], "", "no K when the grades are equal");
        assert_eq!(rows[1][LENGTH], "20.000");
        // A length edit works.
        assert_eq!(typed(&p, "Level ALIGN=Main_Road PVI=2 L=40").unwrap()[1].curve, Some(VCurve::Parabola { length: Some(40.0), k: None }));
        // K would give a zero length: refused.
        let e = typed(&p, "Level ALIGN=Main_Road PVI=2 K=5").err().unwrap();
        assert!(e.contains("equal, so K gives no length"), "{e}");
    }

    #[test]
    fn typed_options_are_read() {
        let a = ProfElementsArgs::parse("FG ALIGN=Main_Road PVI=2 L=40 PVI=3 K=12.5").unwrap();
        assert_eq!(a.name, "FG");
        assert_eq!(a.align.as_deref(), Some("Main_Road"));
        assert_eq!(a.edits, [(1, CurveValue::Length(40.0)), (2, CurveValue::K(12.5))]);
        let plain = ProfElementsArgs::parse("Main Road").unwrap();
        assert_eq!((plain.name.as_str(), plain.align, plain.edits.len()), ("Main Road", None, 0));
        for (line, want) in [
            ("FG PVI=0 L=1", "from 1"),
            ("FG L=1", "before it"),
            ("FG PVI=2", "give its new L= or K="),
            ("FG PVI=2 L=1 K=2", "not both"),
            ("FG PVI=2 L=1 PVI=2 L=2", "given twice"),
            ("FG PVI=2 L=0", "above 0"),
            ("FG PVI=2 L=1 WHAT=2", "Unknown option 'WHAT'"),
            ("FG #123", "doesn't pick objects"),
        ] {
            let e = ProfElementsArgs::parse(line).err().unwrap_or_else(|| panic!("{line} was accepted"));
            assert!(e.contains(want), "{line}: {e}");
        }
    }

    #[test]
    fn typed_edits_name_what_is_wrong() {
        let p = elements_project("gridnames");
        let e = typed(&p, "FG ALIGN=Main_Road PVI=1 L=5").err().unwrap();
        assert!(e.contains("is an end of the profile"), "{e}");
        let e = typed(&p, "FG ALIGN=Main_Road PVI=9 L=5").err().unwrap();
        assert!(e.contains("has no PVI 9"), "{e}");
        // PVI 3 (0+060) has no curve.
        let e = typed(&p, "FG ALIGN=Main_Road PVI=3 L=5").err().unwrap();
        assert!(e.contains("has no curve"), "{e}");
        // The overlap refusal matches RD_PVICURVE's text.
        let mine = typed(&p, "FG ALIGN=Main_Road PVI=2 L=200").err().unwrap();
        let theirs = pvi_curve_edit(&p, "FG ALIGN=Main_Road STA=30 L=200").err().unwrap();
        assert_eq!(mine, theirs);
    }

    #[test]
    fn a_profile_name_that_reads_as_an_option_is_refused() {
        let p = elements_project("gridname");
        // A profile whose name would split into an option can't be applied
        // to through the grid's line; the dialog says so instead.
        p.save_profile(&ProfileData { name: "A=B".into(), alignment: "Main Road".into(), pvis: vec![Pvi::new(0.0, 100.0), Pvi { curve: Some(VCurve::Parabola { length: Some(10.0), k: None }), ..Pvi::new(30.0, 103.0) }, Pvi::new(60.0, 100.0)], ..Default::default() }).unwrap();
        let e = dispatch_line(&p, "A=B", "Main Road", &[(1, CurveValue::Length(20.0))]).err().unwrap();
        assert!(e.contains("can't name 'A=B'"), "{e}");
    }
}
