//! `RD_CORRHATCH`: which corridor shapes are hatched in plan (F3, user
//! 2026-11-19: "I can't have them all, but I want to select in case I want
//! to see different shapes on plan"). The colours are the subassemblies'
//! (composer); this picks which shapes show, per corridor, and redraws only
//! the hatches.

use super::*;
use civil_engine::corridor_plan::ShapeCode;
use civil_engine::corridor_style::{code_key, HatchShow};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Shape ticks on one dialog page: more pages instead of a scroll.
/// Every name is listed at once (user, 2026-11-25: one name per line,
/// no pages; OCS v2026.47 scrolls a tall dialog). The paging code below
/// is inert with a page this long.
const PER_PAGE: usize = usize::MAX;
const SHOW_LABELS: [&str; 4] = ["Top shapes", "All shapes", "None", "Custom"];

/// `RD_CORRHATCH [corridor|*] [SHOW=TOP|ALL|NONE|<code>,<code>…]`: with
/// `SHOW=`, store which shapes the corridor's plan hatch shows (`*`: every
/// corridor) and redraw only the hatches of those drawn here, in one undo
/// step. Without it, the **Plan Hatch** dialog (on the named corridor).
pub fn corr_hatch(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let (show, target) = parse_args(args)?;
        let corridors: Vec<String> = p.corridors().into_iter().map(|c| c.name).collect();
        if corridors.is_empty() {
            return Err("The project has no corridors; make one with RD_CORRIDOR".into());
        }
        let names = targets(&corridors, &target)?;
        let Some(show) = show else {
            let mut d = HatchDialog::new(Some(p), corridors.clone());
            if !target.is_empty() {
                d.choose(if target == "*" { None } else { corridors.iter().position(|c| c == &names[0]) });
            } else if let Some(i) = selected_corridor(host, &corridors) {
                // Civil Properties' Plan Hatch… (F3.4): on the corridor
                // selected in the drawing.
                d.choose(Some(i));
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            return Ok(());
        };
        let mut styles = p.corridor_styles();
        for n in &names {
            styles.set_hatch(n, show.clone());
        }
        p.save_corridor_styles(&styles)?;
        let (n, failed) = redraw_hatches(host, &p, &names);
        for f in &failed {
            host.push_output(&format!("  Corridor {f}: its hatches were not redrawn."));
        }
        let what = match &show {
            HatchShow::Top => "top shapes".to_owned(),
            HatchShow::All => "all shapes".to_owned(),
            HatchShow::None => "no shapes".to_owned(),
            HatchShow::Custom(c) => c.join(", "),
        };
        host.push_info(&format!("Civil-OCS: plan hatch of {} shows {what}; redrew {n} drawn here.", names.join(", ")));
        Ok(())
    });
}

/// The corridor a selected drawing object belongs to (its `CIVIL` tag), as
/// an index into `corridors`.
pub(super) fn selected_corridor(host: &dyn HostApi, corridors: &[String]) -> Option<usize> {
    host.selection().into_iter().take(200).filter_map(|h| Tag::read(host, h)).filter(|t| t.kind == "CORR").find_map(|t| corridors.iter().position(|c| c.eq_ignore_ascii_case(&t.name)))
}

/// (SHOW=, the rest: a corridor, `*` or nothing).
fn parse_args(args: &str) -> Result<(Option<HatchShow>, String), String> {
    let (opts, _, rest) = split_args(args);
    let mut show = None;
    for (k, v) in opts {
        match k.as_str() {
            "SHOW" => show = Some(HatchShow::parse(&v).ok_or_else(|| format!("SHOW={v}: use TOP, ALL, NONE or shape codes (SHOW=Pave1,Curb)"))?),
            _ => return Err(format!("Unknown option {k}= (SHOW)")),
        }
    }
    Ok((show, rest.trim().to_owned()))
}

/// The corridors a typed target names: `*` or nothing is every one.
fn targets(corridors: &[String], target: &str) -> Result<Vec<String>, String> {
    if target.is_empty() || target == "*" {
        return Ok(corridors.to_vec());
    }
    let names: Vec<&str> = corridors.iter().map(String::as_str).collect();
    let i = find_named(&names, target).ok_or_else(|| format!("No corridor '{target}' (corridors: {})", corridors.join(", ")))?;
    Ok(vec![corridors[i].clone()])
}

/// Redraw only the plan hatches of each of `names` drawn here, from the
/// stored choice, and its legend with them when it has one: (redrawn, not
/// redrawn with the reason). One undo step.
pub(super) fn redraw_hatches(host: &mut dyn HostApi, p: &Project, names: &[String]) -> (usize, Vec<String>) {
    let styles = p.corridor_styles();
    let layers = crate::corrstyle::layers(&styles);
    let layers: Vec<&str> = layers.iter().map(String::as_str).collect();
    let drawn = draw::drawn_names(host, &layers, "CORR");
    let (mut n, mut failed) = (0, Vec::new());
    for c in p.corridors().iter().filter(|c| names.iter().any(|n| n.eq_ignore_ascii_case(&c.name)) && drawn.iter().any(|d| d.eq_ignore_ascii_case(&c.name))) {
        let sections = match super::corridor::corridor_sections(p, c) {
            Ok(s) => s,
            Err(e) => {
                failed.push(format!("'{}' ({e})", c.name));
                continue;
            }
        };
        if n == 0 {
            host.push_undo(&undo_cmd("RD_CORRHATCH"));
            draw::ensure_layers(host);
        }
        let tag = Tag::corridor(&c.name);
        draw::erase_tagged(host, &[crate::corrstyle::LAYER_CORR_HATCH, crate::corrstyle::LAYER_CORR_LEGD], &tag);
        let show = styles.hatch_of(&c.name);
        let mut entities = crate::corrstyle::hatch_entities(&sections, &show);
        // The legend keys what is hatched: it follows the choice.
        if let Some(at) = styles.legend_of(&c.name) {
            let rows = crate::corrstyle::legend_rows(&sections, &show);
            entities.extend(crate::corrstyle::legend_entities(&c.name, &rows, at, p.label_set_for(&c.alignment).text_height));
        }
        draw::add_tagged(host, entities, &tag);
        n += 1;
    }
    if n > 0 {
        host.bump_geometry();
        host.set_dirty();
    }
    (n, failed)
}

/// How a shape code reads in the picker: its colour (and fill), `mixed`
/// when its subassemblies colour it differently.
fn look_text(c: &ShapeCode) -> String {
    match c.looks.as_slice() {
        [one] => {
            let color = draw::color_text(crate::sview::shape_color(&c.code, one.as_ref()));
            match one.as_ref().and_then(|l| l.pattern.as_deref()) {
                Some(p) => format!("{color}, {p}"),
                None => color,
            }
        }
        _ => "mixed".into(),
    }
}

/// The codes of several corridors, merged (case ignored).
fn merged(lists: &[Vec<ShapeCode>]) -> Vec<ShapeCode> {
    let mut out: Vec<ShapeCode> = Vec::new();
    for c in lists.iter().flatten() {
        match out.iter_mut().find(|o| o.code.eq_ignore_ascii_case(&c.code)) {
            Some(o) => {
                o.top |= c.top;
                for l in &c.looks {
                    if !o.looks.contains(l) {
                        o.looks.push(l.clone());
                    }
                }
            }
            None => out.push(c.clone()),
        }
    }
    out
}

fn show_index(s: &HatchShow) -> usize {
    match s {
        HatchShow::Top => 0,
        HatchShow::All => 1,
        HatchShow::None => 2,
        HatchShow::Custom(_) => 3,
    }
}

/// The **Plan Hatch** dialog: the corridor (or all of them; skipped with
/// one), then Show and a tick per shape code with its colour, 16 a page.
/// Changing a tick makes the choice Custom. OK dispatches `RD_CORRHATCH`.
struct HatchDialog {
    p: Option<Project>,
    corridors: Vec<String>,
    /// Each corridor's codes once read (built on first need).
    codes: Vec<Option<Result<Vec<ShapeCode>, String>>>,
    /// Chosen: `Some(None)` every corridor, `Some(Some(i))` one.
    chosen: Option<Option<usize>>,
    list: Vec<ShapeCode>,
    show: usize,
    ticks: Vec<bool>,
    first_ticks: Vec<bool>,
    /// Codes of the stored Custom choice that the list lacks (a corridor
    /// that could not be read, a shape since removed): no tick can clear
    /// them, so a Custom result keeps them.
    kept: Vec<String>,
    /// The first code of the page shown.
    start: usize,
    note: Option<String>,
    closed: bool,
}

impl HatchDialog {
    fn new(p: Option<Project>, corridors: Vec<String>) -> Self {
        let n = corridors.len();
        let mut d = Self { p, corridors, codes: vec![None; n], chosen: None, list: Vec::new(), show: 0, ticks: Vec::new(), first_ticks: Vec::new(), kept: Vec::new(), start: 0, note: None, closed: false };
        if n == 1 {
            d.choose(Some(0));
        }
        d
    }

    fn codes_of(&mut self, i: usize) -> Result<Vec<ShapeCode>, String> {
        if self.codes[i].is_none() {
            let got = match &self.p {
                Some(p) => p
                    .corridors()
                    .into_iter()
                    .find(|c| c.name == self.corridors[i])
                    .ok_or_else(|| "it is gone".to_owned())
                    .and_then(|c| super::corridor::corridor_sections(p, &c))
                    .map(|s| civil_engine::corridor_plan::shape_codes(&s)),
                None => Err("no project".into()),
            };
            self.codes[i] = Some(got);
        }
        self.codes[i].clone().expect("read above")
    }

    fn stored(&self, name: &str) -> HatchShow {
        self.p.as_ref().map(|p| p.corridor_styles().hatch_of(name)).unwrap_or_default()
    }

    /// Open the shapes page for one corridor or every one.
    fn choose(&mut self, which: Option<usize>) {
        let shows: Vec<HatchShow> = match which {
            Some(i) => vec![self.stored(&self.corridors[i])],
            None => self.corridors.iter().map(|c| self.stored(c)).collect(),
        };
        self.choose_with(which, shows);
    }

    /// [`Self::choose`], given what each picked corridor shows now.
    fn choose_with(&mut self, which: Option<usize>, shows: Vec<HatchShow>) {
        let picked: Vec<usize> = match which {
            Some(i) => vec![i],
            None => (0..self.corridors.len()).collect(),
        };
        let mut lists = Vec::new();
        let mut bad = Vec::new();
        for &i in &picked {
            match self.codes_of(i) {
                Ok(l) => lists.push(l),
                Err(e) => bad.push(format!("'{}' ({e})", self.corridors[i])),
            }
        }
        let current = if shows.windows(2).all(|w| w[0] == w[1]) { shows.first().cloned().unwrap_or_default() } else { HatchShow::Top };
        self.list = merged(&lists);
        self.kept = match &current {
            HatchShow::Custom(codes) => codes.iter().filter(|k| !self.list.iter().any(|c| code_key(&c.code) == **k)).cloned().collect(),
            _ => Vec::new(),
        };
        self.show = show_index(&current);
        self.ticks = self.list.iter().map(|c| current.shows(&c.code, c.top)).collect();
        self.first_ticks = self.ticks.clone();
        self.start = 0;
        self.chosen = Some(which);
        let mut notes = Vec::new();
        if shows.windows(2).any(|w| w[0] != w[1]) {
            notes.push("The corridors show different shapes now; Apply sets them all to this.".to_owned());
        }
        if !bad.is_empty() {
            notes.push(format!("Shapes not read from {}.", bad.join(", ")));
        }
        self.note = (!notes.is_empty()).then(|| notes.join(" "));
    }

    fn target(&self) -> String {
        match self.chosen {
            Some(Some(i)) => self.corridors[i].clone(),
            _ => "*".into(),
        }
    }

    fn last_page(&self) -> bool {
        self.start.saturating_add(PER_PAGE) >= self.list.len()
    }

    fn dialog(&self) -> DialogDef {
        let Some(which) = self.chosen else {
            let mut options = self.corridors.clone();
            options.push("All corridors".into());
            return DialogDef::new("Plan Hatch")
                .width(420.0)
                .with_control(DialogControl::InfoText { text: "Choose the corridor whose shapes are hatched in plan.".into(), align_h: None })
                .with_control(DialogControl::Choice { id: "corridor".into(), label: "Corridor:".into(), options, default_index: 0 })
                .submit_label("Next");
        };
        let name = match which {
            Some(i) => format!("Corridor '{}'", self.corridors[i]),
            None => "All corridors".into(),
        };
        let mut d = DialogDef::new("Plan Hatch").width(460.0);
        let mut text = format!(
            "{name}. Colours come from the subassemblies (composer). Top shapes are the ones on the finished top; changing a tick makes it Custom."
        );
        if let Some(n) = &self.note {
            text.push(' ');
            text.push_str(n);
        }
        if self.list.len() > PER_PAGE {
            text.push_str(&format!(" Shapes {}–{} of {}.", self.start + 1, self.start.saturating_add(PER_PAGE).min(self.list.len()), self.list.len()));
        }
        d = d.with_control(DialogControl::InfoText { text, align_h: None });
        if self.start == 0 {
            d = d.with_control(DialogControl::Choice { id: "show".into(), label: "Show:".into(), options: SHOW_LABELS.map(String::from).to_vec(), default_index: self.show });
        }
        if self.list.is_empty() {
            d = d.with_control(DialogControl::InfoText { text: "Its assemblies have no shapes: nothing to hatch.".into(), align_h: None });
        }
        for (i, c) in self.list.iter().enumerate().skip(self.start).take(PER_PAGE) {
            let top = if c.top { "" } else { ", under the top" };
            d = d.with_control(DialogControl::Checkbox { id: format!("c{i}"), label: format!("{} · {}{top}", c.code, look_text(c)), default: self.ticks[i] });
        }
        d.submit_label(if self.last_page() { "Apply" } else { "Next" })
    }

    /// The choice the ticks and Show make.
    fn result(&self) -> HatchShow {
        let ticked = || -> Vec<String> { self.list.iter().zip(&self.ticks).filter(|(_, t)| **t).map(|(c, _)| code_key(&c.code)).chain(self.kept.iter().cloned()).collect() };
        if self.ticks != self.first_ticks || self.show == 3 {
            let codes = ticked();
            return if codes.is_empty() { HatchShow::None } else { HatchShow::Custom(codes) };
        }
        [HatchShow::Top, HatchShow::All, HatchShow::None][self.show].clone()
    }
}

impl InteractiveCommand for HatchDialog {
    fn prompt(&self) -> String {
        "RD_CORRHATCH  Plan hatch:".into()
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
        if self.chosen.is_none() {
            let i = match values.get("corridor") {
                Some(DialogValue::Choice { index, .. }) => *index,
                _ => 0,
            };
            self.choose((i < self.corridors.len()).then_some(i));
            return CommandStep::NeedPoint;
        }
        // The ticks as this page showed them, then as submitted.
        let page = self.start..self.start.saturating_add(PER_PAGE).min(self.list.len());
        let mut changed = false;
        for i in page {
            if let Some(DialogValue::Bool(b)) = values.get(&format!("c{i}")) {
                changed |= *b != self.ticks[i];
                self.ticks[i] = *b;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("show") {
            let picked = (*index).min(3);
            // A new preset with no tick changed: the preset, ticks and all.
            if picked != self.show && picked != 3 && !changed {
                let preset = [HatchShow::Top, HatchShow::All, HatchShow::None][picked].clone();
                self.ticks = self.list.iter().map(|c| preset.shows(&c.code, c.top)).collect();
                self.first_ticks = self.ticks.clone();
            }
            self.show = picked;
        }
        self.next_or_done()
    }
}

impl HatchDialog {
    fn next_or_done(&mut self) -> CommandStep {
        if !self.last_page() {
            self.start = self.start.saturating_add(PER_PAGE);
            return CommandStep::NeedPoint;
        }
        self.closed = true;
        CommandStep::Dispatch(format!("RD_CORRHATCH SHOW={} {}", self.result().typed(), self.target()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::dispatched;
    use civil_engine::corridor::ShapeLook;
    use std::collections::HashMap;

    fn code(c: &str, top: bool, color: Option<i16>) -> ShapeCode {
        ShapeCode { code: c.into(), looks: vec![color.map(|color| ShapeLook { color, pattern: None })], top }
    }

    fn dialog(corridors: &[&str], codes: Vec<Vec<ShapeCode>>) -> HatchDialog {
        let mut d = HatchDialog::new(None, corridors.iter().map(|s| s.to_string()).collect());
        d.codes = codes.into_iter().map(|c| Some(Ok(c))).collect();
        if corridors.len() == 1 {
            d.choose(Some(0));
        }
        d
    }

    fn submit(d: &mut HatchDialog, pairs: &[(&str, DialogValue)]) -> CommandStep {
        d.on_dialog_response(DialogResponse::Submitted(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<HashMap<_, _>>()))
    }

    fn choice(i: usize) -> DialogValue {
        DialogValue::Choice { index: i, text: String::new() }
    }

    fn road() -> Vec<ShapeCode> {
        vec![code("Pave1", true, Some(252)), code("Base", false, None), code("Curb", true, Some(9))]
    }

    #[test]
    fn typed_options() {
        assert_eq!(parse_args("Main Road SHOW=top").unwrap(), (Some(HatchShow::Top), "Main Road".into()));
        assert_eq!(parse_args("* SHOW=Pave1,Curb").unwrap().0, Some(HatchShow::Custom(vec!["PAVE1".into(), "CURB".into()])));
        assert!(parse_args("X SHOW=").unwrap_err().contains("SHOW="));
        assert!(parse_args("X COLOR=1").unwrap_err().contains("Unknown option"));
        let all = vec!["Main Road".to_string(), "Ring".to_string()];
        assert_eq!(targets(&all, "*").unwrap(), all);
        assert_eq!(targets(&all, "ring").unwrap(), ["Ring"]);
        assert!(targets(&all, "Nope").unwrap_err().contains("No corridor 'Nope'"));
    }

    #[test]
    fn one_corridor_opens_on_its_shapes_with_the_top_preset() {
        let mut d = dialog(&["Main Road"], vec![road()]);
        let def = d.modal_dialog().unwrap();
        let ticks: Vec<_> = def.rows.iter().flat_map(|r| r.controls.iter()).filter_map(|c| match c {
            DialogControl::Checkbox { label, default, .. } => Some((label.clone(), *default)),
            _ => None,
        }).collect();
        assert_eq!(ticks, [("Pave1 · 252".to_string(), true), (format!("Base · {}, under the top", draw::color_text(crate::sview::material_color("Base"))), false), ("Curb · 9".to_string(), true)]);
        assert_eq!(def.submit_label, "Apply");
        // Unchanged: the preset.
        let l = dispatched(submit(&mut d, &[("show", choice(0)), ("c0", DialogValue::Bool(true)), ("c1", DialogValue::Bool(false)), ("c2", DialogValue::Bool(true))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=TOP Main Road");
    }

    #[test]
    fn a_changed_tick_makes_it_custom_and_presets_dispatch_as_is() {
        let mut d = dialog(&["Main Road"], vec![road()]);
        let l = dispatched(submit(&mut d, &[("show", choice(0)), ("c0", DialogValue::Bool(true)), ("c1", DialogValue::Bool(true)), ("c2", DialogValue::Bool(false))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=PAVE1,BASE Main Road");
        let mut d = dialog(&["Main Road"], vec![road()]);
        let l = dispatched(submit(&mut d, &[("show", choice(1)), ("c0", DialogValue::Bool(true)), ("c1", DialogValue::Bool(false)), ("c2", DialogValue::Bool(true))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=ALL Main Road");
        let mut d = dialog(&["Main Road"], vec![road()]);
        let l = dispatched(submit(&mut d, &[("show", choice(2)), ("c0", DialogValue::Bool(true)), ("c1", DialogValue::Bool(false)), ("c2", DialogValue::Bool(true))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=NONE Main Road");
        let mut d = dialog(&["Main Road"], vec![road()]);
        let l = dispatched(submit(&mut d, &[("show", choice(0)), ("c0", DialogValue::Bool(false)), ("c1", DialogValue::Bool(false)), ("c2", DialogValue::Bool(false))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=NONE Main Road", "nothing ticked is none");
    }

    #[test]
    fn several_corridors_pick_first_and_all_merges_codes() {
        let mut d = dialog(&["A", "B"], vec![road(), vec![code("Pave1", true, Some(3)), code("Walk", true, None)]]);
        assert!(d.chosen.is_none());
        let opts = d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.iter()).find_map(|c| match c {
            DialogControl::Choice { options, .. } => Some(options.clone()),
            _ => None,
        }).unwrap();
        assert_eq!(opts, ["A", "B", "All corridors"]);
        assert!(matches!(submit(&mut d, &[("corridor", choice(2))]), CommandStep::NeedPoint));
        assert_eq!(d.list.iter().map(|c| c.code.as_str()).collect::<Vec<_>>(), ["Pave1", "Base", "Curb", "Walk"]);
        assert_eq!(look_text(&d.list[0]), "mixed");
        let l = dispatched(submit(&mut d, &[("show", choice(1))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=ALL *");
    }

    #[test]
    fn many_codes_are_all_listed_at_once() {
        // 20 shape codes: one list, one page, Apply (user, 2026-11-25: no
        // "Shapes 1–16 of 20" and no Next).
        let many: Vec<ShapeCode> = (0..20).map(|i| code(&format!("S{i}"), true, Some(1))).collect();
        let mut d = dialog(&["Big"], vec![many]);
        let def = d.modal_dialog().unwrap();
        let boxes = |def: &DialogDef| def.rows.iter().flat_map(|r| r.controls.iter()).filter(|c| matches!(c, DialogControl::Checkbox { .. })).count();
        assert_eq!((boxes(&def), def.submit_label.as_str()), (20, "Apply"));
        assert!(!matches!(&def.rows[0].controls[0], DialogControl::InfoText { text, .. } if text.contains(" of 20")), "no 'x to y of n'");
        // Untick S2 and S18 in the one list.
        let l = dispatched(submit(&mut d, &[("show", choice(0)), ("c2", DialogValue::Bool(false)), ("c18", DialogValue::Bool(false))]));
        let want: Vec<String> = (0..20).filter(|i| *i != 2 && *i != 18).map(|i| format!("S{i}")).collect();
        assert_eq!(l, format!("RD_CORRHATCH SHOW={} Big", want.join(",")));
    }

    /// A stored Custom choice whose codes the list lacks (the corridor
    /// could not be read) is not turned into NONE by a plain OK.
    #[test]
    fn ok_keeps_stored_codes_the_list_does_not_show() {
        let custom = HatchShow::Custom(vec!["PAVE1".into(), "WALK".into()]);
        // Nothing read: no ticks at all.
        let mut d = dialog(&["Main Road"], vec![Vec::new()]);
        d.choose_with(Some(0), vec![custom.clone()]);
        assert_eq!(dispatched(submit(&mut d, &[("show", choice(3))])), "RD_CORRHATCH SHOW=PAVE1,WALK Main Road");
        // Read, but Walk is not among its shapes now: unticking Pave1 leaves Walk.
        let mut d = dialog(&["Main Road"], vec![road()]);
        d.choose_with(Some(0), vec![custom.clone()]);
        assert_eq!(d.ticks, [true, false, false]);
        let l = dispatched(submit(&mut d, &[("show", choice(3)), ("c0", DialogValue::Bool(false)), ("c1", DialogValue::Bool(true)), ("c2", DialogValue::Bool(false))]));
        assert_eq!(l, "RD_CORRHATCH SHOW=BASE,WALK Main Road");
        // A preset still replaces it whole.
        let mut d = dialog(&["Main Road"], vec![road()]);
        d.choose_with(Some(0), vec![custom]);
        assert_eq!(dispatched(submit(&mut d, &[("show", choice(0))])), "RD_CORRHATCH SHOW=TOP Main Road");
    }

    #[test]
    fn cancel_closes() {
        let mut d = dialog(&["A"], vec![road()]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }
}
