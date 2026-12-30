// SPDX-License-Identifier: GPL-3.0-or-later
//! `RD_PROFVIEWBATCH`: profile views of several alignments in one go,
//! stacked downward from one picked corner (user, 2026-11-12). Each view
//! is an ordinary `RD_PROFILEVIEW` view with the alignment's next default
//! name, and keeps which profiles it shows (`ProfileView::profiles`).

use super::profile::{add_view, build_view, profile_layer_texts, profiles_token, shown_profiles, tick_rows, view_names_used, view_options, view_texts, VIEW_STACK_GAP};
use super::*;
use civil_engine::profile::ProfileData;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// An alignment the batch can draw a view of.
struct BatchAlign {
    a: Alignment,
    name: String,
    /// Its label set's major station interval (split view columns).
    major: f64,
    profiles: Vec<ProfileData>,
    /// How many profile views it already has.
    views: usize,
}

/// Every named alignment of the project that builds, in the project's
/// order (the order the views are stacked in).
fn batch_aligns(p: &Project) -> Vec<BatchAlign> {
    let views = p.profile_views();
    p.alignments()
        .iter()
        .filter_map(|d| Alignment::new(d).ok())
        .filter_map(|a| {
            let name = a.name.clone()?;
            Some(BatchAlign {
                major: p.label_set_for(&name).major_station,
                profiles: p.profiles(&name),
                views: views.iter().filter(|v| v.alignment.eq_ignore_ascii_case(&name)).count(),
                a,
                name,
            })
        })
        .collect()
}

/// The typed line, read.
#[derive(Debug, Clone, PartialEq)]
struct Request {
    /// `ALIGNS=`: `None` for `*` (every alignment with a profile), else
    /// each typed alignment with its own profiles (`<a>:<p>+<p>`).
    aligns: Option<Vec<(String, Option<Vec<String>>)>>,
    /// `PROFILES=<name>,<name>`: the profiles every view shows, where its
    /// alignment has them. `None`: all (`*`, or not given).
    profiles: Option<Vec<String>>,
    gap: f64,
    at: Option<[f64; 2]>,
    /// The options every view takes, as `RD_PROFILEVIEW` reads them.
    view_opts: Vec<(String, String)>,
}

const SYNTAX: &str = "RD_PROFVIEWBATCH ALIGNS=<alignment>[:<profile>+<profile>],...|* [PROFILES=<name>,...|*] [GAP=<units>] [AT=<x>:<y>] [VEXAG= HGRID= VGRID= BAND= BANDS= DATUM= HEIGHT= HATCH= SPLIT=]";

/// The view options a batch gives every view. `NAME`, `FROM`, `TO` and
/// `EVERY` belong to one view of one alignment.
const VIEW_KEYS: [&str; 9] = ["VEXAG", "HGRID", "VGRID", "BAND", "BANDS", "DATUM", "HEIGHT", "HATCH", "SPLIT"];

fn parse_request(opts: &[(String, String)]) -> Result<Request, String> {
    let mut r = Request { aligns: None, profiles: None, gap: VIEW_STACK_GAP, at: None, view_opts: Vec::new() };
    let mut have_aligns = false;
    for (k, x) in opts {
        match k.as_str() {
            "ALIGNS" => {
                have_aligns = true;
                if x == "*" {
                    r.aligns = None;
                    continue;
                }
                let mut list = Vec::new();
                for item in x.split(',').filter(|i| !i.is_empty()) {
                    let (name, own) = match item.split_once(':') {
                        Some((n, ps)) => (n, Some(ps.split('+').filter(|q| !q.is_empty()).map(str::to_owned).collect::<Vec<_>>())),
                        None => (item, None),
                    };
                    if name.is_empty() || own.as_ref().is_some_and(|o| o.is_empty()) {
                        return Err(format!("ALIGNS={x}: '{item}' needs an alignment, and profiles after a colon (<alignment>:<profile>+<profile>)"));
                    }
                    list.push((name.to_owned(), own));
                }
                if list.is_empty() {
                    return Err(format!("ALIGNS={x}: name at least one alignment, or * for all with a profile"));
                }
                r.aligns = Some(list);
            }
            "PROFILES" => {
                r.profiles = if x == "*" {
                    None
                } else {
                    let list: Vec<String> = x.split(',').filter(|n| !n.is_empty()).map(str::to_owned).collect();
                    if list.is_empty() {
                        return Err(format!("PROFILES={x}: name at least one profile, or * for all"));
                    }
                    Some(list)
                }
            }
            "GAP" => r.gap = x.parse::<f64>().ok().filter(|g| g.is_finite() && *g >= 0.0).ok_or_else(|| format!("GAP={x}: needs a number, 0 or more (drawing units between the views)"))?,
            "AT" => {
                let num = |t: &str| t.parse::<f64>().ok().filter(|v| v.is_finite());
                let xy = x.split_once(':').or_else(|| x.split_once(',')).and_then(|(a, b)| Some([num(a)?, num(b)?]));
                r.at = Some(xy.ok_or_else(|| format!("AT={x}: needs a point as <x>:<y>"))?);
            }
            "NAME" | "FROM" | "TO" | "EVERY" => return Err(format!("{k}= is for one view of one alignment: use RD_PROFILEVIEW for that view")),
            k if VIEW_KEYS.contains(&k) => r.view_opts.push((k.to_owned(), x.clone())),
            _ => return Err(format!("Unknown option '{k}'. {SYNTAX}")),
        }
    }
    if !have_aligns {
        return Err(format!("ALIGNS= is needed (names, or * for every alignment with a profile). {SYNTAX}"));
    }
    Ok(r)
}

/// The views `r` makes, in stacking order, each with the index of its
/// alignment in `aligns`, its origin still at 0,0; and notes on the
/// alignments left out. Names are the alignments' next defaults, not
/// among `used` nor repeated in the batch. Shared by the typed form and
/// the dialog's check, so the dialog refuses what the command would.
fn plan(aligns: &[BatchAlign], r: &Request, used: &[String]) -> Result<(Vec<(usize, crate::pview::ProfileView)>, Vec<String>), String> {
    let names: Vec<&str> = aligns.iter().map(|b| b.name.as_str()).collect();
    let chosen: Vec<(usize, Option<&Vec<String>>)> = match &r.aligns {
        None => (0..aligns.len()).filter(|&i| !aligns[i].profiles.is_empty()).map(|i| (i, None)).collect(),
        Some(list) => {
            let mut out: Vec<(usize, Option<&Vec<String>>)> = Vec::new();
            for (n, own) in list {
                let i = find_named(&names, n).ok_or_else(|| format!("No alignment named '{}'.", n.replace('_', " ")))?;
                if out.iter().any(|(j, _)| *j == i) {
                    return Err(format!("ALIGNS= names '{}' twice.", aligns[i].name));
                }
                out.push((i, own.as_ref()));
            }
            out
        }
    };
    if chosen.is_empty() {
        return Err("No alignment has a profile yet. Make one with RD_PROFILESURF or RD_PVI, or import a LandXML.".into());
    }
    let mut used = used.to_vec();
    let (mut views, mut notes) = (Vec::new(), Vec::new());
    for (i, own) in chosen {
        let b = &aligns[i];
        // The alignment's own list first, then the batch's, then all.
        let shown = match (own, &r.profiles) {
            (Some(own), _) => shown_profiles(&b.name, &b.profiles, &own.join(","))?,
            (None, Some(list)) => {
                let have: Vec<&str> = b.profiles.iter().map(|pr| pr.name.as_str()).collect();
                let mut picked = vec![false; have.len()];
                for n in list {
                    if let Some(j) = find_named(&have, n) {
                        picked[j] = true;
                    }
                }
                if !picked.contains(&true) {
                    notes.push(format!("  '{}' has none of the profiles asked for ({}); no view.", b.name, list.iter().map(|n| n.replace('_', " ")).collect::<Vec<_>>().join(", ")));
                    continue;
                }
                Some(have.iter().zip(&picked).filter(|(_, on)| **on).map(|(n, _)| (*n).to_owned()).collect())
            }
            (None, None) => None,
        };
        let (mut v, _) = view_options(&b.a, &b.name, &r.view_opts, b.major, &b.profiles, &used).map_err(|e| format!("'{}': {e}", b.name))?;
        v.profiles = shown;
        used.push(v.name.clone());
        views.push((i, v));
    }
    if views.is_empty() {
        return Err("None of the alignments has a profile with those names; nothing to draw.".into());
    }
    Ok((views, notes))
}

/// `RD_PROFVIEWBATCH ALIGNS=<alignment>[:<profile>+<profile>],...|*
/// [PROFILES=<name>,...|*] [GAP=10] [AT=<x>:<y>] [view options]`: a
/// profile view per alignment, stacked downward. `AT=` (or the pick) is
/// the lower-left corner of the first view's grid, as `RD_PROFILEVIEW`'s;
/// each next view goes `GAP` drawing units under the full extent (grid,
/// bands, labels) of the one before, at the same x. One undo group. Bare,
/// it opens [`BatchDialog`].
pub fn prof_view_batch(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let aligns = batch_aligns(&p);
        let used = view_names_used(&p.profile_views());
        if args.trim().is_empty() {
            let listed: Vec<BatchAlign> = aligns.into_iter().filter(|b| !b.profiles.is_empty()).collect();
            if listed.is_empty() {
                return Err("No alignment has a profile yet. Make one with RD_PROFILESURF or RD_PVI, or import a LandXML.".into());
            }
            host.start_interactive(crate::commands::polished(Box::new(BatchDialog::new(listed, used))));
            return Ok(());
        }
        let (opts, _, rest) = split_args(args);
        if !rest.is_empty() {
            return Err(format!("'{rest}' is not an option. {SYNTAX}"));
        }
        let r = parse_request(&opts)?;
        let (planned, notes) = plan(&aligns, &r, &used)?;
        let Some(at) = r.at else {
            host.start_interactive(crate::commands::polished(Box::new(PickBatchOrigin { args: opts_text(&opts) })));
            return Ok(());
        };
        let mut views: Vec<crate::pview::ProfileView> = planned.iter().map(|(_, v)| v.clone()).collect();
        views[0].origin = at;
        let of = |v: &crate::pview::ProfileView| aligns.iter().find(|b| b.name == v.alignment).expect("a planned view's alignment");
        // Each view's full extent, measured as it will be drawn (its own
        // labels; no other view's texts to give way to).
        crate::pview::stack_views(&mut views, r.gap, |probe| {
            let b = of(probe);
            crate::pview::y_extent(&build_view(&*host, &p, probe, &b.a, &b.profiles, &p.label_set_for(&b.name), &[]).flatten()).unwrap_or((0.0, 0.0))
        });
        let mut all = p.profile_views();
        all.extend(views.iter().cloned());
        p.save_profile_views(&all)?;
        host.push_undo(&undo_cmd("RD_PROFVIEWBATCH"));
        draw::ensure_layers(host);
        let mut avoid = profile_layer_texts(host);
        let mut n = 0;
        for v in &views {
            let b = of(v);
            let drawing = build_view(host, &p, v, &b.a, &b.profiles, &p.label_set_for(&b.name), &avoid);
            avoid.extend(view_texts(&drawing));
            n += add_view(host, &v.name, drawing);
        }
        host.bump_geometry();
        host.set_dirty();
        let list: Vec<String> = views
            .iter()
            .map(|v| match &v.profiles {
                Some(shown) => format!("'{}' ({})", v.name, shown.join(", ")),
                None => format!("'{}' (all profiles)", v.name),
            })
            .collect();
        host.push_info(&format!(
            "Civil-OCS: {} stacked downward from ({}, {}), {} apart, {n_entities}: {}.",
            plural(views.len(), "profile view"),
            at[0],
            at[1],
            r.gap,
            list.join(", "), n_entities = plural(n, "entity")
        ));
        for note in notes {
            host.push_output(&note);
        }
        Ok(())
    });
}

/// The corner pick of the typed form without `AT=`.
struct PickBatchOrigin {
    args: String,
}

const PICK_PROMPT: &str = "RD_PROFVIEWBATCH  Pick the lower-left corner of the first (top) profile view:";

impl InteractiveCommand for PickBatchOrigin {
    fn prompt(&self) -> String {
        PICK_PROMPT.into()
    }
    /// The corner mark follows the cursor: where the click will put it.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::frame(pt, None, None, false)
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("RD_PROFVIEWBATCH {} {}", self.args, at_token(pt)))
    }
}

/// The bare `RD_PROFVIEWBATCH` dialog: a row per alignment with a
/// profile, holding a tick for the alignment (draw its view) and a tick
/// per profile (show it in that view), all on; then the options every
/// view takes. OK checks them as the typed form does ([`plan`]) and goes
/// on to the corner pick in this same interactive, which dispatches the
/// typed form with `AT=` (the flow of `RD_PROFILEVIEW`'s dialog: the host
/// opens no dialog after a pick, and cancels a Dispatch that prompts).
///
/// Host limits (plugin API 16): a dialog table holds text only, a dialog
/// button cannot answer the plugin, and a dialog neither scrolls nor
/// refills while open. So the ticks are checkboxes in rows, "tick all" /
/// "untick all" and the pages beyond [`BatchDialog::PAGE`] alignments are
/// choices of what the button does, which open the dialog again.
struct BatchDialog {
    aligns: Vec<BatchAlign>,
    /// The project's view names in use (see [`view_names_used`]).
    used: Vec<String>,
    /// Per alignment: draw its view.
    on: Vec<bool>,
    /// Per alignment, per profile: show it.
    shown: Vec<Vec<bool>>,
    /// The text fields in [`BatchDialog::FIELDS`] order, then HATCH, SPLIT.
    fields: [String; 8],
    hatch: bool,
    split: bool,
    error: Option<String>,
    /// After OK: the line's options, waiting for the corner.
    picking: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again, and
    /// must not get it.
    closed: bool,
}

impl BatchDialog {
    /// Text fields: id (the typed option), label, default.
    const FIELDS: [(&'static str, &'static str, &'static str); 8] = [
        ("VEXAG", "Vertical exaggeration:", "10"),
        ("HGRID", "Station grid (m):", "10"),
        ("VGRID", "Elevation grid (m):", "1"),
        ("GAP", "Gap between views:", "10"),
        ("DATUM", "Datum elevation:", ""),
        ("HEIGHT", "Height (m):", ""),
        ("BAND", "Data band profiles:", ""),
        ("BANDS", "Bands:", "DATA"),
    ];

    fn new(aligns: Vec<BatchAlign>, used: Vec<String>) -> Self {
        let on = vec![true; aligns.len()];
        let shown = aligns.iter().map(|b| vec![true; b.profiles.len()]).collect();
        Self { aligns, used, on, shown, fields: Self::FIELDS.map(|(_, _, d)| d.to_string()), hatch: false, split: false, error: None, picking: None, closed: false }
    }

    /// Every alignment is listed at once (user, 2026-11-25).
    fn listed(&self) -> std::ops::Range<usize> {
        0..self.aligns.len()
    }

    /// The alignment ticks: control id and name.
    fn rows(&self) -> Vec<(String, String)> {
        self.aligns.iter().enumerate().map(|(i, b)| (format!("A{i}"), b.name.clone())).collect()
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Profile Views (Batch)").width(640.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not created: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText {
            text: "One profile view per ticked alignment, stacked downward from the corner picked next. Under each alignment: the profiles its view shows.".into(),
            align_h: None,
        });
        // In plain sight above the list: Tick All, Untick All.
        d = d.with_row(super::ticklist::buttons());
        if let Some(filter) = super::ticklist::filter(self.aligns.len()) {
            d = d.with_control(filter);
        }
        if let Some(status) = super::ticklist::status(&self.on) {
            d = d.with_control(status);
        }
        for i in self.listed() {
            let b = &self.aligns[i];
            let has = match b.views {
                0 => String::new(),
                1 => " (has 1 view)".to_string(),
                n => format!(" (has {n} views)"),
            };
            let mut ticks = vec![(format!("A{i}"), format!("{}{has}:", b.name), self.on[i])];
            ticks.extend(b.profiles.iter().zip(&self.shown[i]).enumerate().map(|(j, (pr, on))| (format!("P{i}_{j}"), pr.name.clone(), *on)));
            for row in tick_rows(ticks) {
                d = d.with_control(row);
            }
        }
        d = d.with_control(DialogControl::InfoText {
            text: "For every view. Blank datum and height: automatic. Data band: <surface profile>:<layout profile>, - for none, blank for the first of each shown. \
                   Bands: DATA, VERT, HORIZ top to bottom, blank for none. Split needs a height and a major station interval."
                .into(),
            align_h: None,
        });
        for chunk in Self::FIELDS.iter().zip(&self.fields).collect::<Vec<_>>().chunks(4) {
            d = d.with_control(DialogControl::Row {
                controls: chunk.iter().map(|((id, label, _), v)| DialogControl::Text { id: (*id).into(), label: (*label).into(), default: (*v).clone() }).collect(),
                align_h: None,
                align_v: None,
            });
        }
        d.with_control(DialogControl::Row {
            controls: vec![
                DialogControl::Checkbox { id: "HATCH".into(), label: "Hatch cut and fill".into(), default: self.hatch },
                DialogControl::Checkbox { id: "SPLIT".into(), label: "Split views".into(), default: self.split },
            ],
            align_h: None,
            align_v: None,
        })
        .submit_label("Pick Corner")
    }

    /// The typed line's options for the ticks and fields as they stand,
    /// checked as the command checks them.
    fn line(&self) -> Result<String, String> {
        let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join("_");
        let mut items = Vec::new();
        let mut all = true;
        for (i, b) in self.aligns.iter().enumerate() {
            if !self.on[i] {
                all = false;
                continue;
            }
            let name = profiles_token(&[b.name.as_str()], ",").ok_or_else(|| format!("'{}' has a comma, colon or plus in its name; draw its view with RD_PROFILEVIEW", b.name))?;
            if !self.shown[i].contains(&false) {
                items.push(name);
                continue;
            }
            all = false;
            let on: Vec<&str> = b.profiles.iter().zip(&self.shown[i]).filter(|(_, t)| **t).map(|(pr, _)| pr.name.as_str()).collect();
            if on.is_empty() {
                return Err(format!("'{}': tick at least one profile, or untick the alignment", b.name));
            }
            let list = profiles_token(&on, "+").ok_or_else(|| format!("'{}': a profile name with a comma, colon or plus cannot be listed; tick all its profiles", b.name))?;
            items.push(format!("{name}:{list}"));
        }
        if items.is_empty() {
            return Err("tick at least one alignment".into());
        }
        let mut opts: Vec<(String, String)> = vec![("ALIGNS".into(), if all { "*".into() } else { items.join(",") })];
        for ((id, _, default), v) in Self::FIELDS.iter().zip(&self.fields) {
            let v = match *id {
                "BAND" => match v.split_once(':') {
                    Some((s, l)) => format!("{}:{}", words(s), words(l)),
                    None => words(v),
                },
                _ => v.split_whitespace().collect::<String>(),
            };
            let same = |d: &str| match *id {
                "BANDS" => crate::pview::BandKind::parse_list(&v).ok() == crate::pview::BandKind::parse_list(d).ok(),
                _ => v.parse::<f64>().ok().is_some_and(|x| d.parse::<f64>().ok() == Some(x)),
            };
            // Blank is the default, except BANDS (blank: no bands).
            if (v.is_empty() && *id != "BANDS") || same(default) {
                continue;
            }
            opts.push(((*id).to_owned(), v));
        }
        for (id, on) in [("HATCH", self.hatch), ("SPLIT", self.split)] {
            if on {
                opts.push((id.to_owned(), "ON".into()));
            }
        }
        plan(&self.aligns, &parse_request(&opts)?, &self.used)?;
        Ok(opts_text(&opts))
    }

    /// Keep the ticks as the open dialog has them.
    fn read_ticks(&mut self, values: &std::collections::HashMap<String, DialogValue>) {
        let tick = |id: String| match values.get(&id) {
            Some(DialogValue::Bool(x)) => Some(*x),
            _ => None,
        };
        for i in 0..self.aligns.len() {
            if let Some(x) = tick(format!("A{i}")) {
                self.on[i] = x;
            }
            for j in 0..self.shown[i].len() {
                if let Some(x) = tick(format!("P{i}_{j}")) {
                    self.shown[i][j] = x;
                }
            }
        }
    }

    /// Keep the submitted values, then the line the corner pick dispatches.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<Option<String>, String> {
        self.read_ticks(values);
        for ((id, _, _), v) in Self::FIELDS.iter().zip(self.fields.iter_mut()) {
            match values.get(*id) {
                Some(DialogValue::Text(t)) => *v = t.trim().to_owned(),
                Some(DialogValue::Number(x)) => *v = x.to_string(),
                _ => {}
            }
        }
        for (id, b) in [("HATCH", &mut self.hatch), ("SPLIT", &mut self.split)] {
            if let Some(DialogValue::Bool(x)) = values.get(id) {
                *b = *x;
            }
        }
        self.line().map(Some)
    }
}

impl InteractiveCommand for BatchDialog {
    /// Tick All ticks every alignment the filter shows, and its profiles;
    /// Untick All unticks those alignments (their profile ticks stay, so an
    /// alignment ticked again shows what it showed). The filter hides an
    /// alignment's row and its profiles' rows.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        use ocs_plugin_api::dialog::DialogActionResponse;
        if self.picking.is_some() || self.closed {
            return DialogActionResponse::None;
        }
        self.read_ticks(&event.current_values);
        let rows = self.rows();
        let Some(DialogActionResponse::UpdateValues(mut set)) = super::ticklist::action(&event, &rows, &mut self.on) else {
            return DialogActionResponse::None;
        };
        for (i, (id, _)) in rows.iter().enumerate() {
            for j in 0..self.shown[i].len() {
                let profile = format!("P{i}_{j}");
                if set.get(id) == Some(&DialogValue::Bool(true)) {
                    self.shown[i][j] = true;
                    set.insert(profile.clone(), DialogValue::Bool(true));
                }
                if let Some(DialogValue::Visible(v)) = set.get(&format!("{id}:visible")) {
                    set.insert(format!("{profile}:visible"), DialogValue::Visible(*v));
                }
            }
        }
        DialogActionResponse::UpdateValues(set)
    }
    fn prompt(&self) -> String {
        match (&self.picking, &self.error) {
            (Some(_), _) => PICK_PROMPT.into(),
            (None, Some(e)) => format!("RD_PROFVIEWBATCH  {e}. Fix the values:"),
            (None, None) => "RD_PROFVIEWBATCH  Profile views:".into(),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.picking.take() {
            Some(opts) => CommandStep::Dispatch(format!("RD_PROFVIEWBATCH {opts} {}", at_token(pt))),
            None => CommandStep::NeedPoint,
        }
    }
    /// At the corner pick the corner mark follows the cursor, as from the
    /// typed form.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.picking {
            Some(_) => crate::station_pick::frame(pt, None, None, false),
            None => Vec::new(),
        }
    }
    /// An Enter at the corner prompt cancels, as at any point prompt; while
    /// the dialog is open it keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.picking.take().is_some() {
            CommandStep::Cancel
        } else if self.closed {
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
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                self.picking = Some(line);
                CommandStep::NeedPoint
            }
            // Ticks changed or another page: the dialog again.
            Ok(None) => {
                self.error = None;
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
    use super::super::dialogs_hunt::defaults;
    use super::super::profiles_hunt::{hunt_project, reloaded, save_design, with_config, TestHost};
    use super::*;
    use civil_engine::alignment::build::{from_pis, Pi};
    use civil_engine::profile::{Pvi, Source};

    /// `hunt_project` ("Main Road", 200 m) with a ground and a design
    /// profile, plus "Side" (ground and design) and "Spur" (ground only)
    /// and "Bare" (no profile).
    fn batch_project(tag: &str) -> Project {
        let p = hunt_project(tag, 200.0, false, 10.0);
        save_design(&p, "EG", vec![Pvi::new(0.0, 10.0), Pvi::new(200.0, 12.0)]);
        save_design(&p, "FG", vec![Pvi::new(0.0, 11.0), Pvi::new(200.0, 30.0)]);
        for (i, (name, len)) in [("Side", 150.0), ("Spur", 80.0), ("Bare", 60.0)].into_iter().enumerate() {
            let e = 100.0 * (i as f64 + 1.0);
            let pis = [Pi::new(Point::new(0.0, e), None), Pi::new(Point::new(len, e), None)];
            p.save_alignment(&AlignmentData { name: Some(name.into()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
            let pr = |n: &str, z: f64| ProfileData { name: n.into(), alignment: name.into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, z), Pvi::new(len, z + 3.0)], ..Default::default() };
            if name != "Bare" {
                p.save_profile(&pr("EG", 50.0)).unwrap();
            }
            if name == "Side" {
                p.save_profile(&pr("FG", 52.0)).unwrap();
                p.save_profile(&pr("Kerb line", 53.0)).unwrap();
            }
        }
        p
    }

    /// (lowest, highest) drawing y of everything tagged as view `name`
    /// (its own entities and its profiles' lines).
    fn extent(host: &TestHost, name: &str) -> (f64, f64) {
        let es: Vec<EntityType> = host
            .doc
            .entities()
            .filter(|e| host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record).is_some_and(|t| (t.kind == "PVIEW" && t.name == name) || (t.kind == "PROFILE" && t.owner.as_deref() == Some(name))))
            .cloned()
            .collect();
        assert!(!es.is_empty(), "nothing drawn for {name}");
        crate::pview::y_extent(&es).unwrap()
    }

    /// The names of the profiles whose lines view `name` drew.
    fn drawn_profiles(host: &TestHost, name: &str) -> Vec<String> {
        let mut out: Vec<String> = host
            .doc
            .entities()
            .filter_map(|e| host.records.get(&u64::from(e.common().handle)).and_then(Tag::from_record))
            .filter(|t| t.kind == "PROFILE" && t.owner.as_deref() == Some(name))
            .map(|t| t.name)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    fn opts(line: &str) -> Vec<(String, String)> {
        split_args(line).0
    }

    #[test]
    fn typed_line_is_read_and_refused_by_name() {
        let r = parse_request(&opts("ALIGNS=Main_Road:EG+FG,Side PROFILES=EG GAP=25 AT=5:-7.5 VEXAG=5 HATCH=ON")).unwrap();
        assert_eq!(r.aligns, Some(vec![("Main_Road".into(), Some(vec!["EG".into(), "FG".into()])), ("Side".into(), None)]));
        assert_eq!((r.profiles.clone(), r.gap, r.at), (Some(vec!["EG".to_string()]), 25.0, Some([5.0, -7.5])));
        assert_eq!(r.view_opts, [("VEXAG".to_string(), "5".to_string()), ("HATCH".to_string(), "ON".to_string())]);
        let all = parse_request(&opts("ALIGNS=* PROFILES=* AT=1,2")).unwrap();
        assert_eq!((all.aligns, all.profiles, all.gap, all.at), (None, None, VIEW_STACK_GAP, Some([1.0, 2.0])));
        for (line, want) in [
            ("GAP=5", "ALIGNS= is needed"),
            ("ALIGNS=* GAP=-1", "GAP=-1: needs a number, 0 or more"),
            ("ALIGNS=* GAP=nan", "GAP=nan"),
            ("ALIGNS=* AT=5", "AT=5: needs a point"),
            ("ALIGNS=* NAME=V", "NAME= is for one view"),
            ("ALIGNS=* EVERY=50", "EVERY= is for one view"),
            ("ALIGNS=* FROM=0", "FROM= is for one view"),
            ("ALIGNS=* COLOR=3", "Unknown option 'COLOR'"),
            ("ALIGNS=A: ", "needs an alignment, and profiles after a colon"),
            ("ALIGNS=,", "name at least one alignment"),
            ("ALIGNS=* PROFILES=,", "name at least one profile"),
        ] {
            let e = parse_request(&opts(line)).unwrap_err();
            assert!(e.contains(want), "{line}: {e}");
        }
    }

    #[test]
    fn plan_names_orders_and_selects() {
        let p = batch_project("pvbatch-plan");
        let aligns = batch_aligns(&p);
        let names = |r: &str, used: &[String]| plan(&aligns, &parse_request(&opts(r)).unwrap(), used).map(|(v, n)| (v.into_iter().map(|(_, v)| (v.name, v.profiles)).collect::<Vec<_>>(), n));
        // *: every alignment with a profile, in the project's order, all
        // profiles (no stored list); "Bare" has none and gets no view.
        let order: Vec<String> = aligns.iter().filter(|b| !b.profiles.is_empty()).map(|b| format!("{} - PV 1", b.name)).collect();
        let (views, notes) = names("ALIGNS=*", &[]).unwrap();
        assert_eq!(views.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(), order);
        assert_eq!(order.len(), 3);
        assert!(views.iter().all(|(_, shown)| shown.is_none()) && notes.is_empty());
        // Typed order is the stacking order; names skip the ones in use.
        let used = ["Side - PV 1".to_string(), "side - pv 2".to_string()];
        let (views, _) = names("ALIGNS=Spur,side,Main_Road", &used).unwrap();
        assert_eq!(views.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["Spur - PV 1", "Side - PV 3", "Main Road - PV 1"]);
        // An alignment's own list, in the alignment's order and stored
        // spelling; the batch's PROFILES= covers the others where they
        // have such a profile, and an alignment with none is left out.
        let (views, notes) = names("ALIGNS=Side:kerb_line+eg,Main_Road,Spur PROFILES=FG", &[]).unwrap();
        assert_eq!(views, [("Side - PV 1".to_string(), Some(vec!["EG".to_string(), "Kerb line".to_string()])), ("Main Road - PV 1".to_string(), Some(vec!["FG".to_string()]))]);
        assert!(notes.len() == 1 && notes[0].contains("'Spur' has none of the profiles asked for (FG)"), "{notes:?}");
        // A named alignment without profiles still gets its (empty) view.
        assert_eq!(names("ALIGNS=Bare", &[]).unwrap().0, [("Bare - PV 1".to_string(), None)]);
        for (line, want) in [
            ("ALIGNS=Nope", "No alignment named 'Nope'"),
            ("ALIGNS=Side,side", "names 'Side' twice"),
            ("ALIGNS=Side:Nope", "'Side' has no profile 'Nope'"),
            ("ALIGNS=* PROFILES=Nope", "None of the alignments has a profile with those names"),
            ("ALIGNS=* VEXAG=0", "'Main Road': VEXAG=0: needs a positive number"),
            ("ALIGNS=* SPLIT=ON", "SPLIT=ON needs HEIGHT"),
        ] {
            let e = names(line, &[]).unwrap_err();
            assert!(e.contains(want), "{line}: {e}");
        }
    }

    #[test]
    fn batch_stacks_downward_without_overlap_in_one_undo() {
        let p = batch_project("pvbatch-stack");
        let mut host = TestHost::new();
        with_config(&p, || prof_view_batch(&mut host, "ALIGNS=* GAP=7.5 AT=100:200"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(host.undo, ["Profile Views (Batch)"], "one undo group for the whole batch");
        let views = reloaded(&p).profile_views();
        let order: Vec<String> = batch_aligns(&p).iter().filter(|b| !b.profiles.is_empty()).map(|b| format!("{} - PV 1", b.name)).collect();
        assert_eq!(views.iter().map(|v| v.name.clone()).collect::<Vec<_>>(), order);
        assert_eq!(views[0].origin, [100.0, 200.0], "the first view's lower-left corner is the point");
        assert!(views.iter().all(|v| v.origin[0] == 100.0 && v.profiles.is_none()));
        // Each view's top is exactly the gap under the one before's bottom,
        // measured on what was drawn (grid, bands and labels).
        let ext: Vec<(f64, f64)> = views.iter().map(|v| extent(&host, &v.name)).collect();
        for w in ext.windows(2) {
            assert!(w[1].1 < w[0].0, "overlap: {ext:?}");
            assert!((w[0].0 - w[1].1 - 7.5).abs() < 1e-6, "gap: {ext:?}");
        }
        let info = host.infos.iter().find(|m| m.contains("profile views stacked downward")).unwrap();
        assert!(info.contains("3 profile views") && info.contains("7.5 apart") && info.contains("(all profiles)"), "{info}");
        // A second batch makes new views (PV 2), keeping the first ones.
        with_config(&p, || prof_view_batch(&mut host, "ALIGNS=Side,Spur AT=100:-5000"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let names: Vec<String> = reloaded(&p).profile_views().into_iter().map(|v| v.name).collect();
        assert_eq!(names.len(), 5);
        assert!(names.contains(&"Side - PV 2".to_string()) && names.contains(&"Spur - PV 2".to_string()), "{names:?}");
        // A refusal saves and draws nothing.
        let before = host.doc.entities().count();
        with_config(&p, || prof_view_batch(&mut host, "ALIGNS=Side,Nope AT=0:0"));
        assert!(host.errors.last().unwrap().contains("No alignment named 'Nope'"), "{:?}", host.errors);
        assert_eq!((reloaded(&p).profile_views().len(), host.doc.entities().count(), host.undo.len()), (5, before, 2));
        // No AT=: one pick, which dispatches the same line with the point.
        with_config(&p, || prof_view_batch(&mut host, "ALIGNS=Side GAP=3"));
        let mut pick = host.started.pop().expect("the corner pick");
        assert!(pick.prompt().contains("lower-left corner of the first (top) profile view"));
        match pick.on_point([4.0, 5.0, 0.0]) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFVIEWBATCH ALIGNS=Side GAP=3 AT=4:5"),
            _ => panic!("no dispatch"),
        }
    }

    #[test]
    fn stored_selection_is_drawn_and_kept_by_every_redraw() {
        let p = batch_project("pvbatch-select");
        let mut host = TestHost::new();
        with_config(&p, || prof_view_batch(&mut host, "ALIGNS=Main_Road:EG,Side:EG+FG,Spur AT=0:0"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let stored = |name: &str| reloaded(&p).profile_views().into_iter().find(|v| v.name == name).unwrap().profiles;
        assert_eq!(stored("Main Road - PV 1"), Some(vec!["EG".to_string()]));
        assert_eq!(stored("Side - PV 1"), Some(vec!["EG".to_string(), "FG".to_string()]));
        assert_eq!(stored("Spur - PV 1"), None);
        assert_eq!(drawn_profiles(&host, "Main Road - PV 1"), ["EG"]);
        assert_eq!(drawn_profiles(&host, "Side - PV 1"), ["EG", "FG"]);
        // The frame follows the shown profiles only: EG runs 10 to 12, FG
        // up to 30, so the EG-only view is far lower than one showing both.
        let v = reloaded(&p).profile_views().into_iter().find(|v| v.name == "Main Road - PV 1").unwrap();
        let a = Alignment::new(&p.alignment("Main Road").unwrap()).unwrap();
        let f = crate::pview::Frame::new(&a, &p.profiles("Main Road"), &v);
        assert!(f.top < 15.0, "the view is sized by FG, which it does not show: top {}", f.top);
        // RD_PROFILEDRAW keeps the choice.
        with_config(&p, || super::super::profile_draw(&mut host, "*"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(drawn_profiles(&host, "Main Road - PV 1"), ["EG"]);
        assert_eq!(drawn_profiles(&host, "Side - PV 1"), ["EG", "FG"]);
        // A profile made later: shown by the view of all (Spur), not by a
        // view with a fixed choice (Side), also after a profile edit's
        // redraw of the alignment's views.
        for a in ["Side", "Spur"] {
            let len = if a == "Side" { 150.0 } else { 80.0 };
            p.save_profile(&ProfileData { name: "Later".into(), alignment: a.into(), source: Source::Layout, pvis: vec![Pvi::new(0.0, 51.0), Pvi::new(len, 52.0)], ..Default::default() }).unwrap();
        }
        super::super::profile::redraw_views(&mut host, &reloaded(&p), None).unwrap();
        assert_eq!(drawn_profiles(&host, "Side - PV 1"), ["EG", "FG"]);
        assert_eq!(drawn_profiles(&host, "Spur - PV 1"), ["EG", "Later"]);
        // The version-history redraw draws from the same choice.
        let p2 = reloaded(&p);
        let v = p2.profile_views().into_iter().find(|v| v.name == "Main Road - PV 1").unwrap();
        let drawing = super::super::profile::view_entities_from(&p2, &v, &[]).unwrap();
        assert_eq!(drawing.profiles.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["EG"]);
        // Renaming a shown profile keeps it shown.
        p2.rename_profile("Main Road", "EG", "Ground").unwrap();
        assert_eq!(stored("Main Road - PV 1"), Some(vec!["Ground".to_string()]));
    }

    #[test]
    fn views_saved_before_the_field_show_all() {
        let old = r#"{"name":"V","alignment":"A","origin":[0.0,0.0]}"#;
        let v: crate::pview::ProfileView = serde_json::from_str(old).unwrap();
        assert_eq!(v.profiles, None);
        assert!(v.shows("EG") && v.shows("anything"));
        // Unset is not written, so an old reader's file is unchanged.
        assert!(!serde_json::to_string(&v).unwrap().contains("profiles"));
        let fixed = crate::pview::ProfileView { profiles: Some(vec!["EG".into()]), ..v };
        let json = serde_json::to_string(&fixed).unwrap();
        assert!(json.contains(r#""profiles":["EG"]"#), "{json}");
        let back: crate::pview::ProfileView = serde_json::from_str(&json).unwrap();
        assert_eq!(back, fixed);
        assert!(back.shows("eg") && !back.shows("FG"));
        let pr = |n: &str| ProfileData { name: n.into(), alignment: "A".into(), ..Default::default() };
        let all = [pr("EG"), pr("FG")];
        assert_eq!(back.shown(&all).iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), ["EG"]);
        assert!(matches!(crate::pview::ProfileView::new("V", "A", [0.0, 0.0]).shown(&all), std::borrow::Cow::Borrowed(_)));
    }

    #[test]
    fn single_profile_view_takes_profiles() {
        let p = batch_project("pvbatch-single");
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile_view(&mut host, "AT=0:0 NAME=V1 PROFILES=fg Main Road"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert!(host.infos.iter().any(|l| l.contains("profile view 'V1' with 1 of 2 profiles")), "{:?}", host.infos);
        assert_eq!(reloaded(&p).profile_views()[0].profiles, Some(vec!["FG".to_string()]));
        assert_eq!(drawn_profiles(&host, "V1"), ["FG"]);
        // A design profile laid out in a view with a fixed choice joins
        // that view's choice (it was drawn there).
        with_config(&p, || super::super::pvi(&mut host, "PTS=0:20/200:21 NAME=Layout_2 V1"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(reloaded(&p).profile_views()[0].profiles, Some(vec!["FG".to_string(), "Layout 2".to_string()]));
        assert_eq!(drawn_profiles(&host, "V1"), ["FG", "Layout 2"]);
        // `*` (and no option) is all of them: nothing stored.
        with_config(&p, || super::super::profile_view(&mut host, "AT=0:0 NAME=V1 PROFILES=* Main Road"));
        assert_eq!(reloaded(&p).profile_views()[0].profiles, None);
        assert_eq!(drawn_profiles(&host, "V1"), ["EG", "FG", "Layout 2"]);
        with_config(&p, || super::super::profile_view(&mut host, "AT=0:0 NAME=V1 PROFILES=EG,Nope Main Road"));
        let e = host.errors.last().unwrap();
        assert!(e.contains("'Main Road' has no profile 'Nope' (it has EG, FG, Layout 2)"), "{e}");
        // EVERY= parts keep the choice.
        with_config(&p, || super::super::profile_view(&mut host, "AT=0:900 NAME=Parts EVERY=100 PROFILES=EG Main Road"));
        let parts: Vec<_> = reloaded(&p).profile_views().into_iter().filter(|v| v.name.starts_with("Parts ")).collect();
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|v| v.profiles == Some(vec!["EG".to_string()])));
        assert_eq!(drawn_profiles(&host, "Parts 2"), ["EG"]);
    }

    fn dialog_for(p: &Project) -> BatchDialog {
        BatchDialog::new(batch_aligns(p).into_iter().filter(|b| !b.profiles.is_empty()).collect(), view_names_used(&p.profile_views()))
    }

    /// Every checkbox of a dialog: id, label, default.
    fn ticks(def: &DialogDef) -> Vec<(String, String, bool)> {
        fn walk(c: &DialogControl, out: &mut Vec<(String, String, bool)>) {
            match c {
                DialogControl::Checkbox { id, label, default } => out.push((id.clone(), label.clone(), *default)),
                DialogControl::Row { controls, .. } => controls.iter().for_each(|c| walk(c, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        def.rows.iter().flat_map(|r| &r.controls).for_each(|c| walk(c, &mut out));
        out
    }

    #[test]
    fn dialog_lists_alignments_with_profiles_all_ticked() {
        let p = batch_project("pvbatch-dialog");
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile_view(&mut host, "AT=0:9000 Side"));
        let mut d = dialog_for(&p);
        let def = d.modal_dialog().expect("the dialog");
        let boxes = ticks(&def);
        // A tick per alignment with a profile ("Bare" is not listed), then
        // one per profile of it; all on. "Side" says it has a view.
        let aligns: Vec<&str> = boxes.iter().filter(|(id, _, _)| id.starts_with('A')).map(|(_, l, _)| l.as_str()).collect();
        assert_eq!(aligns.len(), 3);
        assert!(aligns.contains(&"Side (has 1 view):") && aligns.contains(&"Main Road:") && aligns.contains(&"Spur:"), "{aligns:?}");
        assert!(!boxes.iter().any(|(_, l, _)| l.starts_with("Bare")));
        let side = d.aligns.iter().position(|b| b.name == "Side").unwrap();
        let of_side: Vec<&str> = boxes.iter().filter(|(id, _, _)| id.starts_with(&format!("P{side}_"))).map(|(_, l, _)| l.as_str()).collect();
        assert_eq!(of_side, ["EG", "FG", "Kerb line"]);
        assert!(boxes.iter().filter(|(id, _, _)| id.starts_with('A') || id.starts_with('P')).all(|(_, _, on)| *on), "all ticked by default");
        // One tick per line (user, 2026-11-25): no row packs several.
        for r in &def.rows {
            for c in &r.controls {
                if let DialogControl::Row { controls, .. } = c {
                    assert!(!controls.iter().any(|c| matches!(c, DialogControl::Checkbox { id, .. } if id.starts_with('A') || id.starts_with('P'))), "a tick packed in a row");
                }
            }
        }
        // Untouched OK: every listed alignment, all profiles, defaults.
        let values = defaults(&def);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        assert!(d.modal_dialog().is_none(), "answered: the dialog must not open again before the pick");
        assert!(d.prompt().contains("Pick the lower-left corner"));
        match d.on_point([5.0, -7.5, 0.0]) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFVIEWBATCH ALIGNS=* AT=5:-7.5"),
            _ => panic!("no dispatch"),
        }
        // Cancel changes nothing and ends.
        let mut d = dialog_for(&p);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none() && matches!(d.on_enter(), CommandStep::Done));
    }

    #[test]
    fn dialog_unticks_reopens_and_refuses() {
        let p = batch_project("pvbatch-dialog2");
        let mut d = dialog_for(&p);
        let idx = |d: &BatchDialog, n: &str| d.aligns.iter().position(|b| b.name == n).unwrap();
        let (main, side, spur) = (idx(&d, "Main Road"), idx(&d, "Side"), idx(&d, "Spur"));
        let set = |v: &mut std::collections::HashMap<String, DialogValue>, id: String, on: bool| {
            v.insert(id, DialogValue::Bool(on));
        };
        // Untick an alignment and one profile of another; options given.
        let mut values = defaults(&d.modal_dialog().unwrap());
        set(&mut values, format!("A{spur}"), false);
        set(&mut values, format!("P{side}_1"), false);
        values.insert("GAP".into(), DialogValue::Text(" 25 ".into()));
        values.insert("VEXAG".into(), DialogValue::Text("5".into()));
        values.insert("HATCH".into(), DialogValue::Bool(true));
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        let line = match d.on_point([0.0, 0.0, 0.0]) {
            CommandStep::Dispatch(line) => line,
            _ => panic!("no dispatch"),
        };
        let want: Vec<String> = d
            .aligns
            .iter()
            .filter(|b| b.name != "Spur")
            .map(|b| if b.name == "Side" { "Side:EG+Kerb_line".to_string() } else { b.name.replace(' ', "_") })
            .collect();
        assert_eq!(line, format!("RD_PROFVIEWBATCH ALIGNS={} VEXAG=5 GAP=25 HATCH=ON AT=0:0", want.join(",")));
        // The line runs as typed: two views, Side showing its two ticks.
        let mut host = TestHost::new();
        with_config(&p, || prof_view_batch(&mut host, line.strip_prefix("RD_PROFVIEWBATCH ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let views = reloaded(&p).profile_views();
        assert_eq!(views.len(), 2);
        let v = views.iter().find(|v| v.alignment == "Side").unwrap();
        assert_eq!((v.profiles.clone(), v.vexag, v.hatch), (Some(vec!["EG".to_string(), "Kerb line".to_string()]), 5.0, true));
        assert_eq!(drawn_profiles(&host, &v.name), ["EG", "Kerb line"]);

        // Untick All above the list: every alignment off in the open
        // dialog, the profile ticks kept; nothing is answered.
        use super::super::ticklist;
        let mut d = dialog_for(&p);
        let def = d.modal_dialog().unwrap();
        assert_eq!(ticklist::controls(&def), [ticklist::TICK_ALL, ticklist::UNTICK_ALL]);
        assert_eq!(def.submit_label, "Pick Corner");
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })), "no choice of what the button does");
        let r = d.on_dialog_action(ticklist::event(ticklist::UNTICK_ALL, None, defaults(&def)));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(off) = r else { panic!("{r:?}") };
        assert!(off.keys().all(|k| k.starts_with('A')) && off.values().all(|v| *v == DialogValue::Bool(false)), "{off:?}");
        let def = d.modal_dialog().expect("still open");
        assert!(d.error.is_none() && d.picking.is_none() && !d.on.contains(&true));
        let boxes = ticks(&def);
        assert!(boxes.iter().filter(|(id, _, _)| id.starts_with('A')).all(|(_, _, on)| !on));
        assert!(boxes.iter().filter(|(id, _, _)| id.starts_with('P')).all(|(_, _, on)| *on));
        // Nothing ticked: refused, the dialog stays with the reason.
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(defaults(&def))), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("tick at least one alignment"));
        assert!(matches!(d.on_point([0.0, 0.0, 0.0]), CommandStep::NeedPoint), "no pick while refused");
        let def = d.modal_dialog().unwrap();
        let mut values = defaults(&def);
        set(&mut values, format!("A{main}"), true);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(values)), CommandStep::NeedPoint));
        match d.on_point([1.0, 2.0, 0.0]) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_PROFVIEWBATCH ALIGNS=Main_Road AT=1:2"),
            _ => panic!("no dispatch"),
        }
        // Tick All puts every alignment and profile back on.
        let mut d = dialog_for(&p);
        let mut values = defaults(&d.modal_dialog().unwrap());
        set(&mut values, format!("A{main}"), false);
        set(&mut values, format!("P{side}_0"), false);
        let r = d.on_dialog_action(ticklist::event(ticklist::TICK_ALL, None, values));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(set_now) = r else { panic!("{r:?}") };
        assert_eq!(set_now.get(&format!("P{side}_0")), Some(&DialogValue::Bool(true)));
        assert!(ticks(&d.modal_dialog().unwrap()).iter().filter(|(id, _, _)| id.starts_with('A') || id.starts_with('P')).all(|(_, _, on)| *on));
        // An alignment ticked with no profile ticked, and a bad option.
        let mut values = defaults(&d.modal_dialog().unwrap());
        set(&mut values, format!("P{spur}_0"), false);
        d.on_dialog_response(DialogResponse::Submitted(values));
        assert_eq!(d.error.as_deref(), Some("'Spur': tick at least one profile, or untick the alignment"));
        let mut values = defaults(&d.modal_dialog().unwrap());
        set(&mut values, format!("P{spur}_0"), true);
        values.insert("GAP".into(), DialogValue::Text("-3".into()));
        d.on_dialog_response(DialogResponse::Submitted(values));
        assert!(d.error.as_deref().unwrap().contains("GAP=-3"), "{:?}", d.error);
        assert!(d.modal_dialog().unwrap().rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not created: GAP=-3"))));
    }

    /// Every alignment is listed at once, one per line, with no page
    /// choice (user, 2026-11-25), however many there are.
    #[test]
    fn the_dialog_lists_every_alignment_at_once() {
        let p = hunt_project("pvbatch-all-listed", 100.0, false, 10.0);
        let n = 47;
        for i in 0..n {
            let name = format!("L{:03}", 100 + i);
            let pis = [Pi::new(Point::new(0.0, 50.0 * i as f64 + 50.0), None), Pi::new(Point::new(90.0, 50.0 * i as f64 + 50.0), None)];
            p.save_alignment(&AlignmentData { name: Some(name.clone()), sta_start: Some(0.0), coord_geom: from_pis(&pis).unwrap(), ..Default::default() }).unwrap();
            p.save_profile(&ProfileData { name: "EG".into(), alignment: name, source: Source::Layout, pvis: vec![Pvi::new(0.0, 5.0), Pvi::new(90.0, 6.0)], ..Default::default() }).unwrap();
        }
        let mut d = dialog_for(&p);
        assert_eq!(d.aligns.len(), n, "Main Road has no profile and is not listed");
        let def = d.modal_dialog().unwrap();
        let listed: Vec<String> = ticks(&def).into_iter().filter(|(id, _, _)| id.starts_with('A')).map(|(id, _, _)| id).collect();
        assert_eq!(listed, (0..n).map(|i| format!("A{i}")).collect::<Vec<_>>(), "all 47 in one list");
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })), "no page choice");
        // The filter hides an alignment's row with its profiles' rows.
        let typed = d.on_dialog_action(super::super::ticklist::event(super::super::ticklist::FILTER, Some("L10?"), Default::default()));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(shown) = typed else { panic!("{typed:?}") };
        assert_eq!(shown.iter().filter(|(k, v)| k.starts_with('A') && **v == DialogValue::Visible(true)).count(), 10, "L100 to L109");
        assert_eq!(shown.iter().filter(|(k, v)| k.starts_with('P') && **v == DialogValue::Visible(true)).count(), 10);
        assert_eq!(shown.len(), 2 * n + 1, "every row, and the count line");
        assert_eq!(shown.get(super::super::ticklist::STATUS), Some(&DialogValue::Text(format!("{n} of {n} ticked, {} of them not shown now. They still count: empty the box above to see them.", n - 10))));
        // No row packs two ticks.
        assert!(def.rows.iter().flat_map(|r| &r.controls).all(|c| !matches!(c, DialogControl::Row { controls, .. } if controls.iter().any(|c| matches!(c, DialogControl::Checkbox { id, .. } if id.starts_with('A') || id.starts_with('P'))))));
        // Untick the first and confirm: it is left out, the last is in.
        let first = d.aligns[0].name.clone();
        let mut values = defaults(&def);
        values.insert("A0".into(), DialogValue::Bool(false));
        d.on_dialog_response(DialogResponse::Submitted(values));
        match d.on_point([0.0, 0.0, 0.0]) {
            CommandStep::Dispatch(line) => {
                assert!(!line.contains(&first) && line.contains(&d.aligns[1].name) && line.contains(&d.aligns[n - 1].name), "{line}");
            }
            _ => panic!("no dispatch"),
        }
    }
}
