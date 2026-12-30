// SPDX-License-Identifier: GPL-3.0-or-later
//! The batch forms of `RD_PROFILEDELETE`, `RD_SURFDELETE` and
//! `RD_CORRDELETE`, as `RD_ALIGNDELETE`'s: a typed `NAMES=`/`MATCH=` line
//! and, bare, a tick list with a filter, pages of 30 and a second step that
//! asks once more.
//!
//! Every chosen object goes as the single delete takes one (through the
//! version history), but in one history save: the watcher erases or redraws
//! them in one undo group, and one Restore puts them all back. What blocks a
//! single delete (a surface a corridor targets, a profile a corridor uses,
//! a corridor with a corridor surface) is read for every chosen object
//! before anything moves, and one blocker refuses the lot, naming them all.

use super::alignment_edit::wild_match;
use super::landxml_pick::{decode, encode, norm};
use super::profile::tick_rows;
use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Which delete a batch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Profile,
    Surface,
    Corridor,
}

impl Kind {
    fn command(self) -> &'static str {
        match self {
            Kind::Profile => "RD_PROFILEDELETE",
            Kind::Surface => "RD_SURFDELETE",
            Kind::Corridor => "RD_CORRDELETE",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Kind::Profile => "profile",
            Kind::Surface => "surface",
            Kind::Corridor => "corridor",
        }
    }

    fn nouns(self, n: usize) -> String {
        format!("{n} {}{}", self.noun(), if n == 1 { "" } else { "s" })
    }

    /// Where the files go.
    fn bin(self) -> &'static str {
        match self {
            Kind::Profile => "profile/<alignment>/deleted/",
            Kind::Surface => "surface/deleted/",
            Kind::Corridor => "corridor/deleted/",
        }
    }
}

/// One object a batch can delete: a profile names its alignment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub(super) alignment: Option<String>,
    pub(super) name: String,
}

impl Item {
    fn label(&self) -> String {
        match &self.alignment {
            Some(a) => format!("{a} / {}", self.name),
            None => self.name.clone(),
        }
    }

    /// The `NAMES=` word: spaces as `_`, a comma `%2C`, and for a profile
    /// `alignment/profile` with a `/` in a name as `%2F`.
    fn word(&self) -> String {
        let enc = |s: &str| encode(s).replace('/', "%2F");
        match &self.alignment {
            Some(a) => format!("{}/{}", enc(a), enc(&self.name)),
            None => enc(&self.name),
        }
    }
}

/// What a batch can name: the objects in project order, and for profiles
/// the alignments (`ALIGN=`), with or without profiles.
#[derive(Debug, Clone, Default)]
pub(super) struct Catalog {
    items: Vec<Item>,
    aligns: Vec<String>,
}

impl Catalog {
    pub(super) fn read(kind: Kind, p: &Project) -> Self {
        match kind {
            Kind::Surface => Self { items: p.surfaces().into_iter().map(|s| Item { alignment: None, name: s.name }).collect(), aligns: vec![] },
            Kind::Corridor => Self { items: p.corridors().into_iter().map(|c| Item { alignment: None, name: c.name }).collect(), aligns: vec![] },
            Kind::Profile => {
                let aligns: Vec<String> = p.alignments().into_iter().filter_map(|a| a.name).collect();
                let items = aligns.iter().flat_map(|a| p.profiles(a).into_iter().map(move |pr| Item { alignment: Some(a.clone()), name: pr.name })).collect();
                Self { items, aligns }
            }
        }
    }
}

/// The one name a typed word means among `names`: the name itself (case
/// ignored), else the one name that differs only by spaces written `_`.
fn one_named(names: &[&str], word: &str, noun: &str) -> Result<String, String> {
    let want = decode(word);
    if let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(&want)) {
        return Ok((*n).to_owned());
    }
    let like: Vec<&&str> = names.iter().filter(|n| norm(n) == norm(&want)).collect();
    match like.as_slice() {
        [n] => Ok((**n).to_owned()),
        [] => Err(format!("No {noun} named '{want}'")),
        _ => Err(format!("'{want}' could be {}", like.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(" or "))),
    }
}

/// `NAMES=`/`MATCH=`/`ALIGN=` value of a word, the key's case ignored.
fn key(w: &str, k: &str) -> Option<String> {
    w.get(..k.len()).filter(|h| h.eq_ignore_ascii_case(k)).map(|_| w[k.len()..].to_owned())
}

/// The objects a typed `NAMES=a,b MATCH=L*` (profiles: `NAMES=align/prof`,
/// or `ALIGN=x NAMES=prof MATCH=*`) names, in project order; `None` when
/// the arguments are not the batch form. An unknown name, or a pattern that
/// matches nothing, refuses the lot.
pub(super) fn parse(kind: Kind, cat: &Catalog, args: &str) -> Result<Option<Vec<Item>>, String> {
    if !args.split_whitespace().any(|w| key(w, "NAMES=").is_some() || key(w, "MATCH=").is_some()) {
        return Ok(None);
    }
    let fail = |e: String| format!("{e}; nothing was deleted.");
    let noun = kind.noun();
    let aligns: Vec<&str> = cat.aligns.iter().map(|s| s.as_str()).collect();
    // ALIGN= first: it applies to every NAMES= word without a `/` and to MATCH=.
    let mut align = None;
    if kind == Kind::Profile {
        for w in args.split_whitespace() {
            if let Some(a) = key(w, "ALIGN=").or_else(|| key(w, "ALIGNMENT=")) {
                if align.is_some() {
                    return Err(fail("give ALIGN= once".into()));
                }
                align = Some(one_named(&aligns, &a, "alignment").map_err(fail)?);
            }
        }
    }
    let of = |a: &str| -> Vec<&str> { cat.items.iter().filter(|i| i.alignment.as_deref() == Some(a)).map(|i| i.name.as_str()).collect() };
    let mut chosen = vec![false; cat.items.len()];
    let mut pick = |it: &Item| {
        if let Some(i) = cat.items.iter().position(|x| x == it) {
            chosen[i] = true;
        }
    };
    for w in args.split_whitespace() {
        if let Some(list) = key(w, "NAMES=") {
            let words: Vec<&str> = list.split(',').filter(|t| !t.is_empty()).collect();
            if words.is_empty() {
                return Err(fail("NAMES= needs at least one name".into()));
            }
            for t in words {
                let item = match kind {
                    Kind::Profile => {
                        let (a, n) = match (t.split_once('/'), &align) {
                            (Some((a, n)), _) => (one_named(&aligns, a, "alignment").map_err(fail)?, n),
                            (None, Some(a)) => (a.clone(), t),
                            (None, None) => return Err(fail(format!("'{}': write alignment/profile, or give ALIGN=", decode(t)))),
                        };
                        let name = one_named(&of(&a), n, &format!("profile on '{a}'")).map_err(fail)?;
                        Item { alignment: Some(a), name }
                    }
                    _ => {
                        let names: Vec<&str> = cat.items.iter().map(|i| i.name.as_str()).collect();
                        Item { alignment: None, name: one_named(&names, t, noun).map_err(fail)? }
                    }
                };
                pick(&item);
            }
        } else if let Some(pattern) = key(w, "MATCH=") {
            let pattern = decode(&pattern);
            let hits: Vec<&Item> = match (kind, &align) {
                (Kind::Profile, None) => return Err(fail("MATCH= needs ALIGN=<alignment> (a name's spaces are written _)".into())),
                (Kind::Profile, Some(a)) => cat.items.iter().filter(|i| i.alignment.as_deref() == Some(a.as_str()) && wild_match(&pattern, &i.name)).collect(),
                _ => cat.items.iter().filter(|i| wild_match(&pattern, &i.name)).collect(),
            };
            if pattern.is_empty() || hits.is_empty() {
                let on = align.as_ref().map(|a| format!(" on '{a}'")).unwrap_or_default();
                return Err(fail(format!("No {noun}{on} matches '{pattern}'")));
            }
            hits.into_iter().for_each(&mut pick);
        } else if kind == Kind::Profile && (key(w, "ALIGN=").is_some() || key(w, "ALIGNMENT=").is_some()) {
            continue;
        } else {
            let also = if kind == Kind::Profile { ", NAMES=, MATCH= or ALIGN=" } else { " NAMES= or MATCH=" };
            return Err(fail(format!("'{w}': with NAMES= or MATCH=, give only{also} (a name's spaces are written _)")));
        }
    }
    Ok(Some(cat.items.iter().zip(chosen).filter(|(_, on)| *on).map(|(i, _)| i.clone()).collect()))
}

/// What blocks the single delete of `it`, as the single delete words it
/// (empty when nothing does).
fn blockers(kind: Kind, p: &Project, it: &Item) -> Vec<String> {
    let core = p.core();
    match kind {
        Kind::Surface => core.surface_dependents(&it.name).blockers(),
        Kind::Corridor => core.corridor_dependents(&it.name).blockers(),
        Kind::Profile => core.profile_dependents(it.alignment.as_deref().unwrap_or_default(), &it.name).corridors.iter().map(|c| format!("corridor '{c}'")).collect(),
    }
}

/// Hunt 4 (answer C): a grading's own surface goes with its grading. The
/// tick list said `can't go` and named a line to type (`RD_PAD DEL=…`, a
/// pad's, wrong for a feature line's grading); ticked there, the dialog
/// now deletes the grading, which takes the surface with it. The grading
/// and the typed line that deletes both, when `it` is such a surface.
fn own_grading(kind: Kind, p: &Project, it: &Item) -> Option<(String, String)> {
    if kind != Kind::Surface {
        return None;
    }
    let g = p.core().surface_dependents(&it.name).grading?;
    let token = carried_token(&g)?;
    if p.grading(&g).is_ok_and(|x| x.name == g) {
        return Some((g, format!("RD_PAD DEL={token}")));
    }
    civil_engine::featgrade::find(&p.dir, &g).is_ok_and(|x| x.name == g).then(|| (g, format!("RD_FEATDELETE GRADING={token}")))
}

/// What blocks the delete of `it` from the dialog: [`blockers`], less the
/// grading whose own surface it is when the dialog can delete that.
fn dialog_blockers(kind: Kind, p: &Project, it: &Item) -> Vec<String> {
    let own = own_grading(kind, p, it).map(|(g, _)| format!("grading '{g}' (its own surface"));
    blockers(kind, p, it).into_iter().filter(|b| !own.as_ref().is_some_and(|o| b.starts_with(o.as_str()))).collect()
}

/// A tick's words for what the delete does: what refuses it, or what
/// changes with it.
fn note(kind: Kind, p: &Project, it: &Item) -> Option<String> {
    let blocked = dialog_blockers(kind, p, it);
    if !blocked.is_empty() {
        return Some(format!("can't go: used by {}", blocked.join(", ")));
    }
    if let Some((g, _)) = own_grading(kind, p, it) {
        return Some(format!("the surface of grading '{g}': the grading is deleted with it"));
    }
    let core = p.core();
    let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
    let parts: Vec<String> = match kind {
        Kind::Surface => count(core.surface_dependents(&it.name).affected().len(), "section view").map(|s| format!("{s} keep lines")).into_iter().collect(),
        Kind::Corridor => count(core.corridor_dependents(&it.name).affected().len(), "section view").map(|s| format!("{s} keep its top")).into_iter().collect(),
        Kind::Profile => {
            let d = core.profile_dependents(it.alignment.as_deref().unwrap_or_default(), &it.name);
            [
                count(d.views.len(), "view").map(|s| format!("redraws {s}")),
                count(d.offsets.len(), "offset").map(|s| format!("detaches {s}")),
                count(d.superimposed.len(), "superimposed profile").map(|s| format!("{s} keep elevations")),
            ]
            .into_iter()
            .flatten()
            .collect()
        }
    };
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The refusal for the chosen items any blocker holds, naming every one;
/// `None` when nothing blocks them.
fn refusal(kind: Kind, p: &Project, items: &[Item]) -> Option<String> {
    let blocked: Vec<String> = items
        .iter()
        .filter_map(|it| {
            let b = blockers(kind, p, it);
            (!b.is_empty()).then(|| format!("'{}' is used by {}", it.label(), b.join(", ")))
        })
        .collect();
    (!blocked.is_empty()).then(|| format!("{}; change those first (nothing was deleted)", blocked.join("; ")))
}

/// The reference kind when `it` is a data reference (corridors never are).
fn reference(kind: Kind, p: &Project, it: &Item) -> Option<civil_engine::datarefs::RefKind> {
    let rk = match kind {
        Kind::Surface => civil_engine::datarefs::RefKind::Surface,
        Kind::Profile => civil_engine::datarefs::RefKind::Profile,
        Kind::Corridor => return None,
    };
    p.core().reference_of(rk, it.alignment.as_deref(), &it.name).is_some().then_some(rk)
}

/// The summary's tail naming the data references a batch skipped
/// (` Skipped 2 data references (RD_DATAREF REMOVE drops one): 'A', 'B'.`);
/// empty for none.
pub(super) fn skipped_refs_note(refs: &[String]) -> String {
    if refs.is_empty() {
        return String::new();
    }
    let mut list: Vec<String> = refs.iter().take(20).map(|n| format!("'{n}'")).collect();
    if refs.len() > list.len() {
        list.push(format!("and {} more", refs.len() - list.len()));
    }
    let s = if refs.len() == 1 { "" } else { "s" };
    format!(" Skipped {} data reference{s} (RD_DATAREF REMOVE drops one): {}.", refs.len(), list.join(", "))
}

/// The bare dialog: a tick per object, all off, under **Tick All** and
/// **Untick All** and, for a long list, a filter that follows the typing
/// ([`super::ticklist`]). Next names what was ticked, and Delete there
/// dispatches the typed `NAMES=` form (no pick follows); Cancel changes
/// nothing.
pub(super) struct BatchDeleteDialog {
    kind: Kind,
    project: Project,
    cat: Catalog,
    on: Vec<bool>,
    /// What goes with each row.
    notes: Vec<Option<Option<String>>>,
    confirm: bool,
    error: Option<String>,
    closed: bool,
}

impl BatchDeleteDialog {
    const CONFIRM_NAMES: usize = 60;
    const CONFIRM_LINES: usize = 12;

    /// `None` when the project has nothing of the kind.
    pub(super) fn from_project(kind: Kind, p: &Project) -> Option<Self> {
        let cat = Catalog::read(kind, p);
        if cat.items.is_empty() {
            return None;
        }
        let n = cat.items.len();
        let mut d = Self {
            kind,
            project: Project { name: p.name.clone(), dir: p.dir.clone() },
            cat,
            on: vec![false; n],
            notes: vec![None; n],
            confirm: false,
            error: None,
            closed: false,
        };
        d.read_notes();
        Some(d)
    }

    /// Every row: all are listed at once, one per line (user, 2026-11-25).
    fn listed(&self) -> Vec<usize> {
        (0..self.cat.items.len()).collect()
    }

    fn ticked(&self) -> Vec<Item> {
        self.cat.items.iter().zip(&self.on).filter(|(_, on)| **on).map(|(i, _)| i.clone()).collect()
    }

    fn read_notes(&mut self) {
        for i in self.listed() {
            if self.notes[i].is_none() {
                self.notes[i] = Some(note(self.kind, &self.project, &self.cat.items[i]));
            }
        }
    }

    /// A row's tick: its control id and its label (what the delete does to
    /// it in brackets).
    fn tick(&self, i: usize) -> (String, String) {
        let base = self.cat.items[i].label();
        let label = match self.notes[i].as_ref().and_then(|n| n.as_ref()) {
            Some(n) => format!("{base} ({n})"),
            None => base,
        };
        (format!("A{i}"), label)
    }

    fn dialog(&self) -> DialogDef {
        let noun = self.kind.noun();
        let mut d = DialogDef::new(format!("Delete {}{}s", noun[..1].to_uppercase(), &noun[1..])).width(760.0);
        let info = |text: String| DialogControl::InfoText { text, align_h: None };
        if let Some(e) = &self.error {
            d = d.with_control(info(format!("Not applied: {e}")));
        }
        if self.confirm {
            return self.confirm_lines().into_iter().fold(d, |d, l| d.with_control(info(l))).submit_label("Delete");
        }
        d = d.with_control(info(format!("Tick the {noun}s to delete from the project. Their files are kept in {}.", self.kind.bin()))).with_row(super::ticklist::buttons());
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

    /// The second step's text: how many, which, and what changes with them.
    fn confirm_lines(&self) -> Vec<String> {
        let items = self.ticked();
        let n = items.len();
        let mut list: Vec<String> = items.iter().take(Self::CONFIRM_NAMES).map(|i| i.label()).collect();
        if n > list.len() {
            list.push(format!("and {} more", n - list.len()));
        }
        let mut out = vec![
            format!("Delete {} from the project? The files are kept in {}, and the drawing follows with no command.", self.kind.nouns(n), self.kind.bin()),
            list.join(", "),
        ];
        let notes: Vec<String> = items
            .iter()
            .take(Self::CONFIRM_NAMES)
            .filter_map(|it| note(self.kind, &self.project, it).map(|n| format!("'{}': {n}.", it.label())))
            .collect();
        if !notes.is_empty() {
            out.extend(notes.iter().take(Self::CONFIRM_LINES).cloned());
            if notes.len() > Self::CONFIRM_LINES {
                out.push(format!("and {} more with something that uses them.", notes.len() - Self::CONFIRM_LINES));
            }
        }
        out
    }

    /// The typed line for the ticks as they stand, read back as the command
    /// would read it.
    fn line(&self) -> Result<String, String> {
        let items = self.ticked();
        if items.is_empty() {
            return Err(format!("tick at least one {}", self.kind.noun()));
        }
        // A grading's own surface: the line that deletes the grading and
        // the surface together, one each, before the batch of the others.
        let (mut lines, mut words) = (Vec::new(), Vec::new());
        for it in &items {
            if let Some((_, line)) = own_grading(self.kind, &self.project, it) {
                lines.push(line);
                continue;
            }
            let word = it.word();
            // Two names that differ only by a space and `_` can't both ride.
            if parse(self.kind, &self.cat, &format!("NAMES={word}")).ok().flatten().as_deref() != Some(std::slice::from_ref(it)) {
                return Err(format!("'{}': the typed line can't carry this {}'s name; rename it first", it.label(), self.kind.noun()));
            }
            words.push(word);
        }
        if !words.is_empty() {
            lines.push(format!("{} NAMES={}", self.kind.command(), words.join(",")));
        }
        Ok(lines.join("\n"))
    }

    /// The refusal for the ticked rows anything else of the project
    /// holds, naming every one (the typed batch's [`refusal`], with a
    /// grading's own surface let through: see [`own_grading`]).
    fn refusal(&self) -> Option<String> {
        let blocked: Vec<String> = self
            .ticked()
            .iter()
            .filter_map(|it| {
                let b = dialog_blockers(self.kind, &self.project, it);
                (!b.is_empty()).then(|| format!("'{}' is used by {}", it.label(), b.join(", ")))
            })
            .collect();
        (!blocked.is_empty()).then(|| format!("{}; change those first (nothing was deleted)", blocked.join("; ")))
    }

    /// Keep the submitted ticks. `Ok(true)` moves to the confirmation.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<bool, String> {
        for i in 0..self.cat.items.len() {
            if let Some(DialogValue::Bool(x)) = values.get(&format!("A{i}")) {
                self.on[i] = *x;
            }
        }
        self.line()?;
        match self.refusal() {
            Some(e) => Err(e),
            None => Ok(true),
        }
    }
}

impl InteractiveCommand for BatchDeleteDialog {
    fn prompt(&self) -> String {
        let cmd = self.kind.command();
        match (&self.error, self.confirm) {
            (Some(e), _) => format!("{cmd}  {e}. Fix the values:"),
            (None, false) => format!("{cmd}  Tick the {}s to delete:", self.kind.noun()),
            (None, true) => format!("{cmd}  Confirm the delete of {}:", self.kind.nouns(self.ticked().len())),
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

/// The bare command: the tick list, or "nothing to delete".
pub(super) fn open_dialog(host: &mut dyn HostApi, kind: Kind, p: &Project) -> Result<(), String> {
    match BatchDeleteDialog::from_project(kind, p) {
        Some(mut d) => {
            // The object selected in the drawing is ticked (batch 5); the
            // delete still asks once more.
            let selection = super::dialog_rules::selection();
            let selected = match kind {
                Kind::Surface => selection.surface.map(|s| (None, s)),
                Kind::Corridor => selection.corridor.map(|c| (None, c)),
                Kind::Profile => selection.profile.zip(selection.alignment).map(|(profile, road)| (Some(road), profile)),
            };
            if let Some((road, name)) = selected {
                let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
                    (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                    (None, None) => true,
                    _ => false,
                };
                if let Some(i) = d.cat.items.iter().position(|item| item.name.eq_ignore_ascii_case(&name) && same(&item.alignment, &road)) {
                    d.on[i] = true;
                }
            }
            host.start_interactive(crate::commands::polished(Box::new(d)));
            Ok(())
        }
        None => Err(format!("Project '{}' has no {}s to delete.", p.name, kind.noun())),
    }
}

/// The typed batch: `Ok(false)` when `args` is not the batch form. Every
/// chosen object's blockers are read before anything moves; one refuses the
/// lot. Then one history save deletes them all, with one summary line and
/// the single delete's notes for each.
pub(super) fn run_typed(host: &mut dyn HostApi, kind: Kind, p: &Project, args: &str) -> Result<bool, String> {
    let Some(items) = parse(kind, &Catalog::read(kind, p), args)? else { return Ok(false) };
    // Data references (`MATCH=*` takes them too) are skipped and named in
    // the summary; a set of nothing but references refuses with the single
    // delete's words.
    let (refs, items): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|it| reference(kind, p, it).is_some());
    if items.is_empty() {
        if let Some((rk, first)) = refs.first().and_then(|it| reference(kind, p, it).map(|rk| (rk, it))) {
            p.core().refuse_referenced(rk, first.alignment.as_deref(), &first.name).map_err(|e| format!("{e}; nothing was deleted."))?;
        }
    }
    let refs: Vec<String> = refs.iter().map(Item::label).collect();
    if let Some(e) = refusal(kind, p, &items) {
        return Err(format!("{e}."));
    }
    let label = kind.command();
    let core = p.core();
    let (bin, names, notes): (Option<std::path::PathBuf>, Vec<String>, Vec<String>) = match kind {
        Kind::Surface => {
            let names: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
            let affected: Vec<String> = names.iter().flat_map(|n| core.surface_dependents(n).affected()).collect();
            let rec = civil_engine::history::apply_surface_deletes(&core, &names, label)?;
            let notes = affected.into_iter().map(|v| say_the_buttons(&format!("  {v} keeps its drawn lines until RD_SECTIONVIEWS redraws it."))).collect();
            (rec.applied.first().map(|a| a.bin.clone()), rec.applied.into_iter().map(|a| format!("'{}'", a.name)).collect(), notes)
        }
        Kind::Corridor => {
            let names: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
            let affected: Vec<String> = names.iter().flat_map(|n| core.corridor_dependents(n).affected()).collect();
            let rec = civil_engine::history::apply_corridor_deletes(&core, &names, label)?;
            let notes = affected.into_iter().map(|v| say_the_buttons(&format!("  {v} keeps its drawn top until RD_SECTIONVIEWS redraws it."))).collect();
            (rec.applied.first().map(|a| a.bin.clone()), rec.applied.into_iter().map(|a| format!("'{}'", a.name)).collect(), notes)
        }
        Kind::Profile => {
            let pairs: Vec<(String, String)> = items.iter().map(|i| (i.alignment.clone().unwrap_or_default(), i.name.clone())).collect();
            let deps: Vec<_> = pairs.iter().map(|(a, n)| core.profile_dependents(a, n)).collect();
            let rec = civil_engine::history::apply_profile_deletes(&core, &pairs, label)?;
            let going = |a: &str, n: &str| pairs.iter().any(|(pa, pn)| pa.eq_ignore_ascii_case(a) && pn.eq_ignore_ascii_case(n));
            let mut notes = Vec::new();
            for applied in &rec.applied {
                // An offset that is going too needs no word.
                for child in applied.unlinked.iter().filter(|c| !going(&applied.alignment, c)) {
                    notes.push(format!("  Offset profile '{child}' keeps its shape and stops following '{}'.", applied.name));
                }
            }
            let mut views: Vec<&String> = deps.iter().flat_map(|d| d.views.iter()).collect();
            views.dedup();
            let mut seen = Vec::new();
            for v in views {
                if !seen.contains(&v) {
                    seen.push(v);
                    notes.push(format!("  Profile view '{v}' redraws without them."));
                }
            }
            for sup in deps.iter().flat_map(|d| d.superimposed.iter()) {
                notes.push(format!("  Superimposed profile '{sup}' keeps its last elevations."));
            }
            (rec.applied.first().and_then(|a| a.bin.parent().map(|d| d.to_path_buf())), rec.applied.into_iter().map(|a| format!("'{}' ({})", a.name, a.alignment)).collect(), notes)
        }
    };
    let n = names.len();
    let mut list: Vec<String> = names.into_iter().take(20).collect();
    if n > list.len() {
        list.push(format!("and {} more", n - list.len()));
    }
    let kept = match kind {
        Kind::Profile => format!("in each alignment's deleted/ folder, e.g. {}", bin.unwrap_or_default().display()),
        _ => format!("in {}", bin.unwrap_or_default().display()),
    };
    host.push_info(&format!("Civil-OCS: deleted {} (kept {kept}): {}.{}", kind.nouns(n), list.join(", "), skipped_refs_note(&refs)));
    for line in notes {
        host.push_output(&line);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::super::common::testutil::dispatched;
    use super::super::profiles_hunt::{reloaded, with_config, TestHost};
    use super::*;
    use civil_engine::corridor::CorridorData;
    use civil_engine::profile::{ProfileData, Pvi, Source};
    use civil_engine::surface::{Definition, SurfaceData, SurfaceStyle, Tin};

    fn surface(p: &Project, name: &str) {
        p.save_surface(&SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: SurfaceStyle::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin: Tin::default() }).unwrap();
    }

    fn profile(p: &Project, alignment: &str, name: &str, source: Source) {
        p.save_profile(&ProfileData { name: name.into(), alignment: alignment.into(), desc: None, source, pvis: vec![Pvi::new(0.0, 1.0), Pvi::new(100.0, 1.0)], gaps: vec![], offset_of: None, superimposed_of: None }).unwrap();
    }

    fn corridor(p: &Project, name: &str, profile: &str, surface: Option<&str>) {
        p.save_corridor(&CorridorData {
            name: name.into(),
            alignment: "Main".into(),
            profile: profile.into(),
            assembly: "Road".into(),
            surface: surface.map(Into::into),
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

    fn align(p: &Project, name: &str) {
        p.save_alignment(&civil_engine::alignment::AlignmentData { name: Some(name.into()), ..Default::default() }).unwrap();
    }

    /// What a test does with the open list.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Then {
        /// Press Next.
        Delete,
        /// Press Tick All (`true`) or Untick All, with the filter as typed.
        Shown(bool),
    }

    /// Set `ticks` (by label), type `filter`, then press what `then` says.
    fn submit(d: &mut BatchDeleteDialog, ticks: &[(&str, bool)], filter: &str, then: Then) -> CommandStep {
        use super::super::ticklist;
        let mut v: std::collections::HashMap<String, DialogValue> = d
            .listed()
            .into_iter()
            .map(|i| (format!("A{i}"), DialogValue::Bool(ticks.iter().find(|(n, _)| *n == d.cat.items[i].label()).map_or(d.on[i], |(_, on)| *on))))
            .collect();
        v.insert(ticklist::FILTER.into(), DialogValue::Text(filter.into()));
        match then {
            Then::Delete => d.on_dialog_response(DialogResponse::Submitted(v)),
            Then::Shown(to) => {
                let r = d.on_dialog_action(ticklist::event(if to { ticklist::TICK_ALL } else { ticklist::UNTICK_ALL }, None, v));
                assert!(matches!(r, ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(_)), "{r:?}");
                CommandStep::NeedPoint
            }
        }
    }

    /// A dispatched `NAMES=` line's words, sorted.
    fn sorted_words(line: &str, cmd: &str) -> Vec<String> {
        let mut w: Vec<String> = line.strip_prefix(cmd).unwrap().trim().strip_prefix("NAMES=").unwrap().split(',').map(String::from).collect();
        w.sort();
        w
    }

    fn tick_labels(def: &DialogDef) -> Vec<String> {
        fn walk(c: &DialogControl, out: &mut Vec<String>) {
            match c {
                DialogControl::Checkbox { label, .. } => out.push(label.clone()),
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

    /// Surfaces: filter, Tick All (of the shown), confirm, dispatch; the line runs
    /// as one history save (one watcher redraw, so one undo group) with one
    /// summary.
    #[test]
    fn surface_batch_dialog_and_one_history_save() {
        let p = crate::project::tests::temp_project("batchdel-surf");
        for n in ["EG 1", "EG2", "FG", "A,B"] {
            surface(&p, n);
        }
        let mut d = BatchDeleteDialog::from_project(Kind::Surface, &p).unwrap();
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), tick_labels(&def).len()), ("Delete Surfaces", 4));
        // Nothing ticked refuses in the dialog.
        submit(&mut d, &[], "", Then::Delete);
        assert!(d.error.as_deref().is_some_and(|e| e.contains("tick at least one surface")));
        // The mode dropdown is gone; Tick All and Untick All are buttons.
        assert_eq!(super::super::ticklist::controls(&def), [super::super::ticklist::TICK_ALL, super::super::ticklist::UNTICK_ALL], "a short list has no filter");
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })), "no choice of what the button does");
        submit(&mut d, &[], "EG*", Then::Shown(true));
        assert_eq!(d.on.iter().filter(|x| **x).count(), 2, "only the rows the filter shows");
        assert!(!d.confirm && d.modal_dialog().is_some(), "a button submits nothing");
        submit(&mut d, &[("A,B", true)], "", Then::Delete);
        assert!(d.confirm, "{:?}", d.error);
        let text = info_text(&d.modal_dialog().unwrap());
        assert!(text.contains("Delete 3 surfaces") && text.contains("EG 1") && !text.contains("FG"), "{text}");
        let line = dispatched(d.on_dialog_response(DialogResponse::Submitted(Default::default())));
        assert_eq!(sorted_words(&line, "RD_SURFDELETE"), ["A%2CB", "EG2", "EG_1"]);
        assert!(d.modal_dialog().is_none());

        let before = civil_engine::history::saves(&p.core()).len();
        let mut w = crate::history_watch::Watch::bound(&p.dir);
        let mut host = TestHost::new();
        with_config(&p, || surf_delete(&mut host, line.strip_prefix("RD_SURFDELETE ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let names: Vec<String> = reloaded(&p).surfaces().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["FG"]);
        let saves = civil_engine::history::saves(&p.core());
        assert_eq!(saves.len(), before + 1, "one history save for the batch");
        let mut got = saves.iter().find(|s| s.label == "RD_SURFDELETE").unwrap().surfaces.clone();
        got.sort();
        assert_eq!(got, ["A,B", "EG 1", "EG2"]);
        // The watcher takes it in one redraw: one undo group.
        let mut redraw = w.poll(Some(&p.dir)).expect("the batch save is new").surfaces;
        redraw.sort();
        assert_eq!(redraw, ["A,B", "EG 1", "EG2"]);
        assert!(w.poll(Some(&p.dir)).is_none(), "and nothing more");
        assert_eq!(host.infos.iter().filter(|i| i.starts_with("Civil-OCS: deleted 3 surfaces")).count(), 1, "{:?}", host.infos);
        // Cancel ends with nothing.
        let mut d = BatchDeleteDialog::from_project(Kind::Surface, &p).unwrap();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// A blocker on one chosen surface refuses the whole batch, listing every
    /// blocker, in the dialog and on the typed line; nothing moves.
    #[test]
    fn a_blocker_refuses_the_whole_batch() {
        let p = crate::project::tests::temp_project("batchdel-block");
        align(&p, "Main");
        for n in ["Ground", "Rock", "Free"] {
            surface(&p, n);
        }
        profile(&p, "Main", "EG", Source::Surface { surface: "Ground".into(), offset: 0.0 });
        profile(&p, "Main", "RK", Source::Surface { surface: "Rock".into(), offset: 0.0 });
        let mut host = TestHost::new();
        with_config(&p, || surf_delete(&mut host, "MATCH=*"));
        let e = host.errors.join(" ");
        assert!(e.contains("'Ground' is used by surface profile 'EG (Main)'") && e.contains("'Rock' is used by") && e.contains("nothing was deleted"), "{e}");
        assert_eq!(reloaded(&p).surfaces().len(), 3);
        // The dialog refuses at its first step and names them.
        let mut d = BatchDeleteDialog::from_project(Kind::Surface, &p).unwrap();
        assert!(tick_labels(&d.modal_dialog().unwrap()).iter().any(|l| l.starts_with("Ground (can't go")));
        submit(&mut d, &[], "", Then::Shown(true));
        submit(&mut d, &[], "", Then::Delete);
        assert!(!d.confirm && d.error.as_deref().is_some_and(|e| e.contains("'Rock' is used by")), "{:?}", d.error);
        // The engine refuses the same way.
        let err = civil_engine::history::apply_surface_deletes(&p.core(), &["Free".into(), "Ground".into()], "x").unwrap_err();
        assert!(err.contains("Surface 'Ground' is used by"), "{err}");
        assert_eq!(reloaded(&p).surfaces().len(), 3);
        // The single form still works and still refuses as before.
        let mut host = TestHost::new();
        with_config(&p, || surf_delete(&mut host, "Ground"));
        assert!(host.errors.join(" ").contains("Surface 'Ground' is used by surface profile 'EG (Main)'; change those first."), "{:?}", host.errors);
        let mut host = TestHost::new();
        with_config(&p, || surf_delete(&mut host, "Free"));
        assert!(host.errors.is_empty() && host.infos[0].contains("deleted surface 'Free'"), "{:?} {:?}", host.errors, host.infos);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// Profiles: rows are "alignment / profile" across alignments; the line
    /// is NAMES=align/profile; ALIGN= with MATCH= and bare names; a
    /// corridor's profile refuses the lot.
    #[test]
    fn profile_batch_forms() {
        let p = crate::project::tests::temp_project("batchdel-prof");
        align(&p, "Main");
        align(&p, "Side St");
        for (a, n) in [("Main", "FG"), ("Main", "FG2"), ("Main", "EG"), ("Side St", "FG"), ("Side St", "a/b")] {
            profile(&p, a, n, Source::Layout);
        }
        let cat = Catalog::read(Kind::Profile, &p);
        let labels = |v: Vec<Item>| { let mut l = v.into_iter().map(|i| i.label()).collect::<Vec<_>>(); l.sort(); l };
        assert_eq!(parse(Kind::Profile, &cat, "FG ALIGN=Main").unwrap(), None, "the single form");
        assert_eq!(labels(parse(Kind::Profile, &cat, "ALIGN=main MATCH=FG*").unwrap().unwrap()), ["Main / FG", "Main / FG2"]);
        assert_eq!(labels(parse(Kind::Profile, &cat, "NAMES=side_st/fg,Main/EG").unwrap().unwrap()), ["Main / EG", "Side St / FG"]);
        assert_eq!(labels(parse(Kind::Profile, &cat, "ALIGN=Side_St NAMES=FG,Main/FG2").unwrap().unwrap()), ["Main / FG2", "Side St / FG"]);
        assert!(parse(Kind::Profile, &cat, "MATCH=*").unwrap_err().contains("needs ALIGN="));
        assert!(parse(Kind::Profile, &cat, "NAMES=FG").unwrap_err().contains("alignment/profile"));
        assert!(parse(Kind::Profile, &cat, "NAMES=Main/Nope").unwrap_err().contains("No profile on 'Main' named 'Nope'"));
        assert!(parse(Kind::Profile, &cat, "ALIGN=Main MATCH=Q*").unwrap_err().contains("nothing was deleted"));

        let mut d = BatchDeleteDialog::from_project(Kind::Profile, &p).unwrap();
        let mut rows = tick_labels(&d.modal_dialog().unwrap());
        rows.sort();
        assert_eq!(rows, ["Main / EG", "Main / FG", "Main / FG2", "Side St / FG", "Side St / a/b"]);
        submit(&mut d, &[], "*FG", Then::Shown(true));
        submit(&mut d, &[("Side St / a/b", true)], "", Then::Delete);
        assert!(d.confirm, "{:?}", d.error);
        let line = dispatched(d.on_dialog_response(DialogResponse::Submitted(Default::default())));
        assert_eq!(sorted_words(&line, "RD_PROFILEDELETE"), ["Main/FG", "Side_St/FG", "Side_St/a%2Fb"]);
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, line.strip_prefix("RD_PROFILEDELETE ").unwrap()));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let q = reloaded(&p);
        assert_eq!((q.profiles("Main").len(), q.profiles("Side St").len()), (2, 0));
        assert!(host.infos[0].starts_with("Civil-OCS: deleted 3 profiles"), "{:?}", host.infos);

        // A corridor on Main/FG2 refuses a batch holding it; nothing moves.
        corridor(&p, "Road", "FG2", None);
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, "ALIGN=Main MATCH=*"));
        assert!(host.errors.join(" ").contains("'Main / FG2' is used by corridor 'Road'"), "{:?}", host.errors);
        assert_eq!(reloaded(&p).profiles("Main").len(), 2);
        // The single form still reads.
        let mut host = TestHost::new();
        with_config(&p, || super::super::profile::prof_delete(&mut host, "EG ALIGN=Main"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// Corridors: MATCH and pages; a corridor surface blocks.
    #[test]
    fn corridor_batch_pages_and_blocker() {
        let p = crate::project::tests::temp_project("batchdel-corr");
        align(&p, "Main");
        profile(&p, "Main", "FG", Source::Layout);
        for i in 1..=33 {
            corridor(&p, &format!("C{i:02}"), "FG", None);
        }
        let mut d = BatchDeleteDialog::from_project(Kind::Corridor, &p).unwrap();
        // All 33 at once, one per line, with no page choice (user, 2026-11-25).
        assert_eq!(tick_labels(&d.modal_dialog().unwrap()).len(), 33);
        let def = d.modal_dialog().unwrap();
        assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Row { .. } | DialogControl::Choice { .. })), "no row packs several ticks, and no page choice");
        // A long list has the filter, between the buttons and the rows.
        assert_eq!(super::super::ticklist::controls(&def), [super::super::ticklist::TICK_ALL, super::super::ticklist::UNTICK_ALL, super::super::ticklist::FILTER]);
        let typed = d.on_dialog_action(super::super::ticklist::event(super::super::ticklist::FILTER, Some("c0"), Default::default()));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(shown) = typed else { panic!("{typed:?}") };
        assert_eq!(shown.values().filter(|v| **v == DialogValue::Visible(true)).count(), 9, "C01 to C09");
        submit(&mut d, &[("C01", true), ("C33", true)], "", Then::Delete);
        assert!(d.confirm);
        assert_eq!(dispatched(d.on_dialog_response(DialogResponse::Submitted(Default::default()))), "RD_CORRDELETE NAMES=C01,C33");

        // A corridor surface built from C02 blocks MATCH=C0*.
        let definition = serde_json::from_str(r#"{"type":"Corridor","corridor":"C02"}"#).unwrap();
        p.save_surface(&SurfaceData { name: "Top".into(), desc: None, definition, style: SurfaceStyle::default(), edits: Vec::new(), boundaries: Vec::new(), base: None, tin: Tin::default() }).unwrap();
        let mut host = TestHost::new();
        with_config(&p, || corr_delete(&mut host, "MATCH=C0*"));
        assert!(host.errors.join(" ").contains("'C02' is used by corridor surface 'Top'"), "{:?}", host.errors);
        assert_eq!(reloaded(&p).corridors().len(), 33);
        let mut host = TestHost::new();
        with_config(&p, || corr_delete(&mut host, "MATCH=C1* NAMES=C33"));
        assert!(host.errors.is_empty(), "{:?}", host.errors);
        assert_eq!(reloaded(&p).corridors().len(), 22);
        assert_eq!(host.infos.iter().filter(|i| i.starts_with("Civil-OCS: deleted 11 corridors")).count(), 1);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

    /// Tick All and Untick All set every tick of the open list; nothing is
    /// submitted and the confirmation does not come up. The intro is one
    /// line.
    #[test]
    fn tick_all_and_untick_all_are_buttons() {
        use super::super::ticklist;
        let p = crate::project::tests::temp_project("batchdel-clear-all");
        for n in ["EG 1", "EG2", "FG"] {
            surface(&p, n);
        }
        let mut d = BatchDeleteDialog::from_project(Kind::Surface, &p).unwrap();
        let def = d.modal_dialog().unwrap();
        assert_eq!(info_text(&def), "Tick the surfaces to delete from the project. Their files are kept in surface/deleted/.");
        assert_eq!(d.on, [false; 3], "Delete opens with nothing ticked");
        let r = d.on_dialog_action(ticklist::event(ticklist::TICK_ALL, None, Default::default()));
        let ocs_plugin_api::dialog::DialogActionResponse::UpdateValues(set) = r else { panic!("{r:?}") };
        assert_eq!(set.len(), 3);
        assert!(set.values().all(|v| *v == DialogValue::Bool(true)));
        assert_eq!(d.on, [true; 3]);
        assert!(!d.confirm && d.modal_dialog().is_some(), "the list stays open");
        d.on_dialog_action(ticklist::event(ticklist::UNTICK_ALL, None, Default::default()));
        assert_eq!(d.on, [false; 3]);
        // On the confirmation the buttons are gone and an event is not the list's.
        submit(&mut d, &[("FG", true)], "", Then::Delete);
        assert!(d.confirm);
        assert!(ticklist::controls(&d.modal_dialog().unwrap()).is_empty());
        assert_eq!(d.on_dialog_action(ticklist::event(ticklist::TICK_ALL, None, Default::default())), ocs_plugin_api::dialog::DialogActionResponse::None);
        assert_eq!(d.on, [false, false, true]);
        let _ = std::fs::remove_dir_all(&p.dir);
    }

}
