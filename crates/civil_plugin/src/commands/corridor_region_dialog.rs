//! F1.4: `RD_CORRADDREGION` and `RD_CORRSPLIT`, the region Add and Split
//! dialogs (A14). OK with typed stations dispatches the typed
//! `RD_CORRREGION ADD` / `SPLIT` line straight away; with **Pick on plan**
//! ticked, OK goes on to station picks in the same command (the tick and
//! station follow the cursor, Add shows the growing outline) and the last
//! pick dispatches the line. Nothing opens a dialog after a pick, and the
//! line dispatched opens none either (host rule: a plugin dialog opens only
//! at a command's start or after a dialog).
//!
//! A pick the edit would refuse (under 1 m, a sliver of a region left, a
//! split at a region's edge) is never dispatched (user, 2026-11-20): the
//! pick stays active, the preview is red there and a click puts the reason
//! in the prompt (`docs/ux-interaction.md`: red is what the command will
//! refuse; the last click can be taken back by clicking its mark).

use super::*;
use crate::station_pick::StationPick;
use civil_engine::alignment::Side;
use civil_engine::corridor::Region;
use civil_engine::format::format_station;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};
use std::sync::Mutex;

/// Half the width the pick's tick and outline show, each side (the built
/// corridor's width would need a rebuild to read).
const PICK_HALF_WIDTH: f64 = 10.0;

/// Last corridor and assembly used by the Add dialog, for its defaults
/// (A14), for this OCS session.
static LAST: Mutex<Option<(String, String)>> = Mutex::new(None);

/// A7: open the composer on the new region afterwards; the tick is kept
/// for this OCS session.
static OPEN_AFTER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

// Tests run in parallel threads: each keeps its own "last used", so one
// test's Add never sets another's default (a flaky `ASSEMBLY=` before).
#[cfg(test)]
thread_local! {
    static TEST_LAST: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn last() -> Option<(String, String)> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(not(test))]
fn remember(corridor: &str, assembly: &str) {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some((corridor.to_owned(), assembly.to_owned()));
}

#[cfg(test)]
fn last() -> Option<(String, String)> {
    let _ = &LAST;
    TEST_LAST.with(|l| l.borrow().clone())
}

#[cfg(test)]
fn remember(corridor: &str, assembly: &str) {
    TEST_LAST.with(|l| *l.borrow_mut() = Some((corridor.to_owned(), assembly.to_owned())));
}

/// One corridor as the dialogs need it.
struct Corr {
    name: String,
    alignment: Alignment,
    regions: Vec<Region>,
    /// The corridor's own frequency and assembly, as `RD_CORRREGION` hands
    /// them to the edit.
    frequency: f64,
    assembly: String,
}

impl Corr {
    /// Why `RD_CORRREGION` would refuse these typed stations, checked the
    /// way it checks them, so the dialog can reopen with the reason (SPEC
    /// F1 flow, step 2) instead of dispatching a line that only fails.
    fn refusal(&self, mode: Mode, first: f64, second: f64, assembly: Option<&str>) -> Option<String> {
        use civil_engine::corridor_region_edit as edit;
        let mut regions = self.regions.clone();
        match mode {
            Mode::Add => edit::add_over(&mut regions, &self.alignment, first, second, assembly, self.frequency, &self.assembly).err().map(|e| e.to_string()),
            Mode::Split => edit::split_at(&mut regions, &self.alignment, first).err().map(|e| e.to_string()),
        }
    }

    /// A14: From = the end of the last region (or the corridor's start);
    /// when that is the alignment's end, the middle of the last region.
    /// To = From + 100 m within the alignment.
    fn default_add(&self) -> (f64, f64) {
        let a = &self.alignment;
        let end = a.sta_end();
        let mut from = self.regions.last().map_or(a.sta_start, |r| r.end);
        if a.station_to_internal(end) - a.station_to_internal(from) < 1.0 {
            if let Some(r) = self.regions.last() {
                from = ((r.start + r.end) / 2.0).round();
            }
        }
        let to = a.internal_to_station((a.station_to_internal(from) + 100.0).min(a.station_to_internal(end)));
        (from, (to * 100.0).round() / 100.0)
    }

    /// The stations the dialog suggests for this corridor: Add's From and
    /// To ([`Self::default_add`]), Split's station (the middle of the last
    /// region) and nothing.
    fn suggested(&self, mode: Mode) -> (String, String) {
        match mode {
            Mode::Add => {
                let (f, t) = self.default_add();
                (format_station(f, 2), format_station(t, 2))
            }
            Mode::Split => (self.regions.last().map(|r| format_station(((r.start + r.end) / 2.0).round(), 2)).unwrap_or_default(), String::new()),
        }
    }

    fn boundaries(&self) -> Vec<f64> {
        let mut b: Vec<f64> = self.regions.iter().flat_map(|r| [r.start, r.end]).collect();
        b.dedup_by(|x, y| (*x - *y).abs() < 1e-6);
        b
    }

    fn pick(&self, text_height: f64) -> StationPick {
        StationPick { alignment: self.alignment.clone(), left: PICK_HALF_WIDTH, right: PICK_HALF_WIDTH, boundaries: self.boundaries(), text_height }
    }
}

fn corridors_of(p: &Project) -> Vec<Corr> {
    p.corridors()
        .into_iter()
        .filter_map(|c| {
            let alignment = Alignment::new(&p.alignment(&c.alignment).ok()?).ok()?;
            let regions = c.effective_regions(&alignment);
            Some(Corr { name: c.name, alignment, regions, frequency: c.frequency, assembly: c.assembly })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Add,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Form,
    /// Picking the first station (Add: From; Split: At).
    First,
    /// Add: picking To, From picked.
    Second(f64),
    Done,
}

/// The Add / Split dialog and its picks.
pub(super) struct RegionDialog {
    mode: Mode,
    corridors: Vec<Corr>,
    /// Add only: the project's assemblies, then the library's.
    assemblies: Vec<String>,
    corridor: usize,
    /// 0: the assembly of the region it lands in (A2); else `assemblies[i - 1]`.
    assembly: usize,
    first: String,
    second: String,
    pick: bool,
    /// Open the composer on the new region afterwards (A7).
    open: bool,
    text_height: f64,
    error: Option<String>,
    /// Why the last pick was refused; the pick goes on and the prompt says
    /// it.
    refused: Option<String>,
    stage: Stage,
}

impl RegionDialog {
    pub(super) fn new(p: &Project, mode: Mode, library: &std::path::Path) -> Result<Self, String> {
        let corridors = corridors_of(p);
        if corridors.is_empty() {
            return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name));
        }
        let mut assemblies = super::corridor::corridor_assembly_names(p);
        for n in super::corridor::library_assembly_names(p, library) {
            if !assemblies.iter().any(|a| a.eq_ignore_ascii_case(&n)) {
                assemblies.push(n);
            }
        }
        let remembered = last();
        let corridor = remembered.as_ref().and_then(|(c, _)| corridors.iter().position(|x| x.name.eq_ignore_ascii_case(c))).unwrap_or(0);
        let assembly = remembered.as_ref().and_then(|(_, a)| assemblies.iter().position(|x| x.eq_ignore_ascii_case(a))).map_or(0, |i| i + 1);
        let c = &corridors[corridor];
        let (first, second) = c.suggested(mode);
        let text_height = p.label_set_for(&c.alignment.name.clone().unwrap_or_default()).text_height;
        Ok(Self { mode, corridors, assemblies, corridor, assembly, first, second, pick: false, open: OPEN_AFTER.load(std::sync::atomic::Ordering::Relaxed), text_height, error: None, refused: None, stage: Stage::Form })
    }

    /// Open on corridor `name` (the one selected in the drawing) instead of
    /// the last one used, with the stations that suit it. An unknown name
    /// changes nothing.
    pub(super) fn on_corridor(&mut self, p: &Project, name: &str) {
        let Some(i) = self.corridors.iter().position(|c| c.name.eq_ignore_ascii_case(name)) else { return };
        if i == self.corridor {
            return;
        }
        self.corridor = i;
        let c = &self.corridors[i];
        (self.first, self.second) = c.suggested(self.mode);
        self.text_height = p.label_set_for(&c.alignment.name.clone().unwrap_or_default()).text_height;
    }

    fn command(&self) -> &'static str {
        match self.mode {
            Mode::Add => "RD_CORRADDREGION",
            Mode::Split => "RD_CORRSPLIT",
        }
    }

    fn dialog(&self) -> DialogDef {
        let title = match self.mode {
            Mode::Add => "Add Region",
            Mode::Split => "Split Region",
        };
        let mut d = DialogDef::new(title).width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let names: Vec<String> = self.corridors.iter().map(|c| c.name.clone()).collect();
        d = d.with_control(DialogControl::Choice { id: "corridor".into(), label: "Corridor:".into(), options: names, default_index: self.corridor });
        match self.mode {
            Mode::Add => {
                let mut options = vec!["(the region it lands in)".to_owned()];
                options.extend(self.assemblies.iter().cloned());
                d.with_control(DialogControl::InfoText {
                    text: "The new region takes its range: the regions under it are shortened, split or replaced, and past the corridor's ends it lengthens the corridor (the end region stretches to meet it, so no gap is left). Stations as 120, 0+120 or 0+120.5.".into(),
                    align_h: None,
                })
                .with_control(DialogControl::Choice { id: "assembly".into(), label: "Assembly:".into(), options, default_index: self.assembly })
                .with_control(DialogControl::Text { id: "from".into(), label: "From station:".into(), default: self.first.clone() })
                .with_control(DialogControl::Text { id: "to".into(), label: "To station:".into(), default: self.second.clone() })
                .with_control(DialogControl::Checkbox { id: "pick".into(), label: "Pick From and To on plan".into(), default: self.pick })
                .with_control(DialogControl::Checkbox { id: "open".into(), label: "Open the composer on the new region".into(), default: self.open })
                .submit_label("Add")
            }
            Mode::Split => d
                .with_control(DialogControl::InfoText { text: "Both halves keep the assembly, frequency, targets and overrides.".into(), align_h: None })
                .with_control(DialogControl::Text { id: "at".into(), label: "Split at station:".into(), default: self.first.clone() })
                .with_control(DialogControl::Checkbox { id: "pick".into(), label: "Pick the station on plan".into(), default: self.pick })
                .with_control(DialogControl::Checkbox { id: "open".into(), label: "Open the composer on the second half".into(), default: self.open })
                .submit_label("Split"),
        }
    }

    /// Read the values; `Ok(true)` when the stations are to be picked.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("corridor") {
            if *index < self.corridors.len() {
                self.corridor = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("assembly") {
            if *index <= self.assemblies.len() {
                self.assembly = *index;
            }
        }
        let text = |id: &str, keep: &str| match values.get(id) {
            Some(DialogValue::Text(t)) => t.trim().to_owned(),
            _ => keep.to_owned(),
        };
        match self.mode {
            Mode::Add => {
                self.first = text("from", &self.first);
                self.second = text("to", &self.second);
            }
            Mode::Split => self.first = text("at", &self.first),
        }
        if let Some(DialogValue::Bool(b)) = values.get("pick") {
            self.pick = *b;
        }
        if let Some(DialogValue::Bool(b)) = values.get("open") {
            self.open = *b;
            OPEN_AFTER.store(*b, std::sync::atomic::Ordering::Relaxed);
        }
        let c = &self.corridors[self.corridor];
        super::common::rest_name_refusal("corridor", &c.name).map_or(Ok(()), Err)?;
        if self.assembly > 0 {
            let a = &self.assemblies[self.assembly - 1];
            if carried_token(a).is_none() {
                return Err(format!("'{a}': the typed line can't carry this assembly's name (single spaces between words; no = or #)"));
            }
        }
        if !self.pick {
            // Typed stations are read as the typed line reads them.
            let check = |label: &str, v: &str| parse_station(v).map_err(|e| format!("{label} {v}: {e}"));
            let (first, second) = match self.mode {
                Mode::Add => (check("From", &self.first)?, check("To", &self.second)?),
                Mode::Split => (check("At", &self.first)?, 0.0),
            };
            // And as the edit reads them: a refusal reopens the dialog.
            let assembly = self.assembly.checked_sub(1).map(|i| self.assemblies[i].as_str());
            if let Some(why) = c.refusal(self.mode, first, second, assembly) {
                return Err(why);
            }
        }
        Ok(self.pick)
    }

    /// The typed line for these stations.
    fn line(&self, first: &str, second: &str) -> String {
        let c = &self.corridors[self.corridor];
        let mut l = self.edit_line(c, first, second);
        if self.open {
            l += " OPEN=yes";
        }
        l
    }

    fn edit_line(&self, c: &Corr, first: &str, second: &str) -> String {
        match self.mode {
            Mode::Add => {
                let mut l = format!("RD_CORRREGION {} ADD FROM={first} TO={second}", c.name);
                if self.assembly > 0 {
                    let a = &self.assemblies[self.assembly - 1];
                    l += &format!(" ASSEMBLY={}", carried_token(a).unwrap_or_default());
                }
                l
            }
            Mode::Split => format!("RD_CORRREGION {} SPLIT AT={first}", c.name),
        }
    }

    fn remember(&self) {
        if self.mode == Mode::Add {
            let a = if self.assembly > 0 { self.assemblies[self.assembly - 1].clone() } else { String::new() };
            remember(&self.corridors[self.corridor].name, &a);
        }
    }

    /// Why the typed line for these picked stations would be refused, read
    /// as the line will carry them (two decimals).
    fn pick_refusal(&self, first: f64, second: f64) -> Option<String> {
        let read = |s: f64| Self::station_text(s).parse().unwrap_or(s);
        let assembly = self.assembly.checked_sub(1).map(|i| self.assemblies[i].as_str());
        self.corridors[self.corridor].refusal(self.mode, read(first), read(second), assembly)
    }

    /// Whether a pick at `s` is on the From mark (a click there takes From
    /// back).
    fn on_from_mark(f: f64, s: f64) -> bool {
        (s - f).abs() < 1e-6
    }

    fn station_text(s: f64) -> String {
        // Plain metres: the typed line reads it as given, equations aside.
        format!("{s:.2}")
    }

    /// The outline from `from` to `to`: both edges along the alignment.
    fn outline(&self, from: f64, to: f64) -> Vec<PreviewWire> {
        let a = &self.corridors[self.corridor].alignment;
        let (lo, hi) = (a.station_to_internal(from.min(to)), a.station_to_internal(from.max(to)));
        let n = (((hi - lo) / 2.0).ceil() as usize).clamp(1, 200);
        let mut edges = [Vec::new(), Vec::new()];
        for k in 0..=n {
            let s = a.internal_to_station(lo + (hi - lo) * k as f64 / n as f64);
            let Ok((on, left)) = a.orthogonal_at_station(s, Side::Left) else { continue };
            for (edge, d) in edges.iter_mut().zip([PICK_HALF_WIDTH, -PICK_HALF_WIDTH]) {
                edge.push([on.e + left.e * d, on.n + left.n * d, 0.0]);
            }
        }
        edges.into_iter().filter(|e| e.len() > 1).map(|points| PreviewWire::Polyline { points, color: Some(crate::station_pick::CONTEXT) }).collect()
    }
}

impl InteractiveCommand for RegionDialog {
    fn prompt(&self) -> String {
        let cmd = self.command();
        match (self.mode, self.stage) {
            (_, Stage::Form) => match &self.error {
                Some(e) => format!("{cmd}  {e}. Fix the values:"),
                None => format!("{cmd}:"),
            },
            (Mode::Add, Stage::First) => format!("{cmd}  Pick the From station on '{}' (snaps to geometry points and region boundaries):", self.corridors[self.corridor].name),
            (Mode::Add, Stage::Second(f)) => match &self.refused {
                Some(why) => format!("{cmd}  Can't add there: {why}. From {}: pick another To station, or click the From mark to pick From again:", format_station(f, 2)),
                None => format!("{cmd}  From {}. Pick the To station, Enter for the alignment's end (a click on the From mark takes it back):", format_station(f, 2)),
            },
            (Mode::Split, Stage::First) => match &self.refused {
                Some(why) => format!("{cmd}  Can't split there: {why}. Pick another station on '{}':", self.corridors[self.corridor].name),
                None => format!("{cmd}  Pick the station to split '{}' at:", self.corridors[self.corridor].name),
            },
            (_, _) => String::new(),
        }
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let Some((s, _)) = self.corridors[self.corridor].pick(self.text_height).station_at(pt) else { return CommandStep::NeedPoint };
        match (self.mode, self.stage) {
            (Mode::Add, Stage::First) => {
                self.refused = None;
                self.stage = Stage::Second(s);
                CommandStep::NeedPoint
            }
            (Mode::Add, Stage::Second(f)) => {
                if Self::on_from_mark(f, s) {
                    // The last click taken back: From is picked again.
                    self.refused = None;
                    self.stage = Stage::First;
                    return CommandStep::NeedPoint;
                }
                let (a, b) = if s < f { (s, f) } else { (f, s) };
                // Refused: said in the prompt, and the pick goes on (the
                // dispatched line could only fail on the command line).
                self.refused = self.pick_refusal(a, b);
                if self.refused.is_some() {
                    return CommandStep::NeedPoint;
                }
                self.stage = Stage::Done;
                CommandStep::Dispatch(self.line(&Self::station_text(a), &Self::station_text(b)))
            }
            (Mode::Split, Stage::First) => {
                self.refused = self.pick_refusal(s, 0.0);
                if self.refused.is_some() {
                    return CommandStep::NeedPoint;
                }
                self.stage = Stage::Done;
                CommandStep::Dispatch(self.line(&Self::station_text(s), ""))
            }
            _ => CommandStep::NeedPoint,
        }
    }

    /// Enter: keeps the dialog while it is open; at To, the alignment's end.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            Stage::Form => CommandStep::NeedPoint,
            Stage::Second(f) => {
                let end = self.corridors[self.corridor].alignment.sta_end();
                if (end - f).abs() < 1e-6 {
                    return CommandStep::NeedPoint;
                }
                self.refused = self.pick_refusal(f.min(end), f.max(end));
                if self.refused.is_some() {
                    return CommandStep::NeedPoint;
                }
                self.stage = Stage::Done;
                CommandStep::Dispatch(self.line(&Self::station_text(f.min(end)), &Self::station_text(f.max(end))))
            }
            Stage::First => CommandStep::Cancel,
            Stage::Done => CommandStep::Done,
        }
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let pick = self.corridors[self.corridor].pick(self.text_height);
        use crate::station_pick::refused;
        match self.stage {
            // Split: red where the split would be refused (a region's edge).
            Stage::First if self.mode == Mode::Split => match pick.station_at(pt) {
                Some((s, _)) if self.pick_refusal(s, 0.0).is_some() => refused(pick.wires(pt)),
                _ => pick.wires(pt),
            },
            Stage::First => pick.wires(pt),
            Stage::Second(f) => {
                let from = pick.wires_at(f, &civil_engine::corridor_region_edit::Snap::Rounded);
                let Some((s, snap)) = pick.station_at(pt) else { return from };
                if Self::on_from_mark(f, s) {
                    // A click here takes From back.
                    return refused(from);
                }
                let mut w = from;
                let mut to = self.outline(f, s);
                to.extend(pick.wires_at(s, &snap));
                // Red where the range would be refused.
                w.extend(if self.pick_refusal(f.min(s), f.max(s)).is_some() { refused(to) } else { to });
                w
            }
            _ => Vec::new(),
        }
    }

    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == Stage::Form).then(|| self.dialog())
    }

    /// Hunt 4: the stations are suggested for the corridor the dialog opened
    /// on. Another corridor chosen in the open dialog brings its own, in
    /// each field that still holds the suggestion (a station the user typed
    /// stays): Main Corr's 0+200 to 0+300 was sent for a Side Corr that may
    /// end before it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use super::dialog_rules::{changed_choice, set_values, shown_text};
        let Some(i) = changed_choice(&event, "corridor", self.corridors.len()).filter(|i| *i != self.corridor) else {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        };
        let old = self.corridors[self.corridor].suggested(self.mode);
        let new = self.corridors[i].suggested(self.mode);
        self.corridor = i;
        let mut set = std::collections::HashMap::new();
        let fields: [(&str, &str, &str, bool); 2] = match self.mode {
            Mode::Add => [("from", &old.0, &new.0, true), ("to", &old.1, &new.1, false)],
            Mode::Split => [("at", &old.0, &new.0, true), ("", "", "", false)],
        };
        for (id, was, now, first) in fields {
            if id.is_empty() || was == now || shown_text(&event, id).as_deref() != Some(was) {
                continue;
            }
            if first {
                self.first = now.to_owned();
            } else {
                self.second = now.to_owned();
            }
            set.insert(id.to_owned(), DialogValue::Text(now.to_owned()));
        }
        set_values(set)
    }

    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = Stage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(true) => {
                self.error = None;
                self.remember();
                self.stage = Stage::First;
                CommandStep::NeedPoint
            }
            Ok(false) => {
                self.error = None;
                self.remember();
                self.stage = Stage::Done;
                CommandStep::Dispatch(self.line(&self.first, &self.second))
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

fn open(host: &mut dyn HostApi, mode: Mode, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err(format!("{} takes no options: type RD_CORRREGION for the typed form", if mode == Mode::Add { "RD_CORRADDREGION" } else { "RD_CORRSPLIT" }));
        }
        let p = project::current(host)?;
        let mut d = RegionDialog::new(&p, mode, &super::corridor::library_folder())?;
        // With a corridor selected (Civil Properties' Add Region and Split
        // Region buttons), the dialog is about that one.
        if let Some(name) = crate::panels::selected(host, &p).corridor {
            d.on_corridor(&p, &name);
        }
        host.start_interactive(crate::commands::polished(Box::new(d)));
        Ok(())
    });
}

/// `RD_CORRADDREGION`: the Add Region dialog.
pub fn corr_add_region(host: &mut dyn HostApi, args: &str) {
    open(host, Mode::Add, args);
}

/// `RD_CORRSPLIT`: the Split Region dialog.
pub fn corr_split(host: &mut dyn HostApi, args: &str) {
    open(host, Mode::Split, args);
}


/// How far from its alignment a pick still counts as inside a corridor, in
/// metres (the corridor's width is not stored).
const EDIT_PICK_REACH: f64 = 40.0;

/// The corridor and station a plan point picks: of the corridors whose
/// regions hold the point's station, the one whose alignment is nearest,
/// within [`EDIT_PICK_REACH`].
fn corridor_at(corridors: &[Corr], pt: [f64; 3]) -> Option<(usize, f64)> {
    let p = civil_engine::Point::new(pt[1], pt[0]);
    corridors
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let (s, off) = c.alignment.station_offset(p)?;
            let inside = c.regions.iter().any(|r| s >= r.start.min(r.end) - 1e-6 && s <= r.start.max(r.end) + 1e-6);
            (inside && off.abs() <= EDIT_PICK_REACH).then_some((i, s, off.abs()))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .map(|(i, s, _)| (i, s))
}

/// `RD_CORREDITREGION`'s pick: a point in a corridor opens the composer on
/// the region there (F1.5). A window, not a dialog, so it may follow the
/// pick.
pub(super) struct EditRegionPick {
    corridors: Vec<Corr>,
    text_height: f64,
    /// The last pick missed every corridor.
    missed: bool,
    /// Which window the pick opens.
    opens: PickOpens,
    /// The corridor selected when the command started (batch 5): the pick
    /// is in it, and the prompt names it.
    of: Option<String>,
}

/// What a point picked in a corridor opens.
#[derive(Debug, Clone, Copy, PartialEq)]
enum PickOpens {
    /// The composer on the region there (`RD_CORREDITREGION`).
    Composer,
    /// The Section Viewer at that station (`RD_SECTIONWINDOW PICK`).
    SectionViewer,
}

impl EditRegionPick {
    pub(super) fn new(p: &Project) -> Result<Self, String> {
        let corridors = corridors_of(p);
        if corridors.is_empty() {
            return Err(format!("Project '{}' has no corridors. Make one with RD_CORRIDOR.", p.name));
        }
        let mut corridors = corridors;
        let of = super::dialog_rules::selection().corridor.and_then(|s| corridors.iter().find(|c| c.name.eq_ignore_ascii_case(&s)).map(|c| c.name.clone()));
        if let Some(name) = &of {
            corridors.retain(|c| c.name == *name);
        }
        Ok(Self { corridors, text_height: p.label_set().text_height, missed: false, opens: PickOpens::Composer, of })
    }
}

impl InteractiveCommand for EditRegionPick {
    fn prompt(&self) -> String {
        match (self.opens, self.missed) {
            (PickOpens::Composer, true) => "RD_CORREDITREGION  That point is in no corridor region; pick inside one:".into(),
            (PickOpens::Composer, false) => match &self.of {
                Some(name) => format!("RD_CORREDITREGION  corridor '{name}': pick a point in the region to edit:"),
                None => "RD_CORREDITREGION  Pick a point in the corridor region to edit:".into(),
            },
            (PickOpens::SectionViewer, true) => "RD_SECTIONWINDOW  That point is in no corridor; pick inside one:".into(),
            (PickOpens::SectionViewer, false) => "RD_SECTIONWINDOW  Pick a point in a corridor to see its cross section there:".into(),
        }
    }

    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match corridor_at(&self.corridors, pt) {
            Some((i, s)) if self.opens == PickOpens::SectionViewer => {
                CommandStep::Dispatch(format!("RD_SECTIONWINDOW {} STATION={s:.3}", self.corridors[i].alignment.name.as_deref().unwrap_or_default()))
            }
            Some((i, s)) => CommandStep::Dispatch(format!("RD_CORREDIT {} STATION={s:.3}", self.corridors[i].name)),
            None => {
                self.missed = true;
                CommandStep::NeedPoint
            }
        }
    }

    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match corridor_at(&self.corridors, pt) {
            Some((i, _)) => self.corridors[i].pick(self.text_height).wires(pt),
            None => Vec::new(),
        }
    }
}

/// `RD_SECTIONWINDOW PICK`: pick a point in a corridor; the Section Viewer
/// opens on the corridor's alignment with its cut line at that station (a
/// window, not a dialog, so it may follow the pick).
pub(super) fn section_viewer_pick(host: &mut dyn HostApi) {
    report(host, |host| {
        let p = project::current(host)?;
        let mut pick = EditRegionPick::new(&p)?;
        pick.opens = PickOpens::SectionViewer;
        host.start_interactive(crate::commands::polished(Box::new(pick)));
        Ok(())
    });
}

/// `RD_CORREDITREGION`: pick a point in a corridor; the composer opens on
/// the region there.
pub fn corr_edit_region(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if !args.trim().is_empty() {
            return Err("RD_CORREDITREGION takes no options: RD_CORREDIT <corridor> STATION=<sta> opens a region by station".into());
        }
        let p = project::current(host)?;
        let pick = EditRegionPick::new(&p)?;
        host.start_interactive(crate::commands::polished(Box::new(pick)));
        Ok(())
    });
}
