// SPDX-License-Identifier: GPL-3.0-or-later
//! The dialogs of the ribbon buttons that used to answer a bare press with
//! a line of syntax (ux-interaction break 5, "why did it make me type?"):
//! the pipe and water network edits, the parcel edits, two traverse
//! commands and the IDF curves.
//!
//! One paged dialog ([`FormDialog`]) asks what the typed line needs, from
//! lists of what the project holds (networks, structures, pipes, sites,
//! parcels, traverses), and its button dispatches that typed line: the
//! command's own checks, undo step and message. A value the line cannot
//! carry reopens the page with the reason and the values as given. **Add
//! Structure**, a catchment from a polyline or a drop, and a parcel
//! segment deleted or moved go on to a pick, and the dialog owns it (the
//! host opens no dialog after a pick, and a dispatched line's Enter would
//! cancel one).

use std::collections::HashMap;

use civil_engine::hydraulics::pipenet::{self, LossMethod, NetKind, PipeNetwork, StructKind};
use civil_engine::parcel::{self, Site};
use civil_engine::survey as sv;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

use super::*;

type Values = HashMap<String, DialogValue>;

/// What a submitted page leads to.
pub(super) enum Next {
    /// Another page of the same dialog.
    Page,
    /// The typed line to dispatch.
    Line(String),
    /// A pick the dialog owns.
    Pick(Box<dyn InteractiveCommand>),
}

/// The values of the page being shown, as given: a refusal shows them
/// again, whatever they were.
#[derive(Default)]
struct Kept {
    text: HashMap<String, String>,
    choice: HashMap<String, usize>,
}

impl Kept {
    fn absorb(&mut self, v: &Values) {
        for (id, value) in v {
            match value {
                DialogValue::Text(t) => _ = self.text.insert(id.clone(), t.trim().to_owned()),
                DialogValue::Number(x) => _ = self.text.insert(id.clone(), x.to_string()),
                DialogValue::Choice { index, .. } => _ = self.choice.insert(id.clone(), *index),
                _ => {}
            }
        }
    }
    fn clear(&mut self) {
        self.text.clear();
        self.choice.clear();
    }
    /// The text of `id`, or `default` before the page was submitted.
    fn text(&self, id: &str, default: &str) -> String {
        self.text.get(id).cloned().unwrap_or_else(|| default.to_owned())
    }
    /// The choice of `id` among `len` options (`default` before a submit,
    /// or when the answer is out of range).
    fn choice(&self, id: &str, len: usize, default: usize) -> usize {
        self.choice.get(id).copied().filter(|i| *i < len).unwrap_or(default.min(len.saturating_sub(1)))
    }
    fn tx(&self, id: &str, label: &str, default: &str) -> DialogControl {
        DialogControl::Text { id: id.into(), label: label.into(), default: self.text(id, default) }
    }
    fn ch(&self, id: &str, label: &str, options: Vec<String>, default: usize) -> DialogControl {
        let default_index = self.choice(id, options.len(), default);
        DialogControl::Choice { id: id.into(), label: label.into(), options, default_index }
    }
}

/// One command's pages.
trait Form: Send {
    fn command(&self) -> &'static str;
    /// The dialog's title: the command's ribbon label.
    fn title(&self) -> String;
    /// What the page does and what its button will do.
    fn intro(&self) -> String;
    /// The button: a verb, `Next` when a page or a pick follows.
    fn submit(&self) -> &'static str;
    /// The lead of a refusal: `Not added`.
    fn refused(&self) -> &'static str {
        "Not applied"
    }
    fn controls(&self, kept: &Kept) -> Vec<DialogControl>;
    /// Read the page as submitted (`kept` holds it already).
    fn take(&mut self, kept: &Kept) -> Result<Next, String>;
    /// The fields to set when a list of the open page is changed (a
    /// suggested name that follows the list).
    fn follow(&self, _event: &ocs_plugin_api::dialog::DialogEvent) -> Option<Values> {
        None
    }
}

/// The dialog of a [`Form`].
pub(super) struct FormDialog {
    form: Box<dyn Form>,
    kept: Kept,
    error: Option<String>,
    /// The pick the dialog went on to.
    pick: Option<Box<dyn InteractiveCommand>>,
    /// Answered: the host asks for the dialog again after a dispatch, and
    /// must not get it.
    closed: bool,
}

impl FormDialog {
    fn new(form: Box<dyn Form>) -> Self {
        Self { form, kept: Kept::default(), error: None, pick: None, closed: false }
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new(self.form.title()).width(480.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("{}: {e}", self.form.refused()), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText { text: self.form.intro(), align_h: None });
        for c in self.form.controls(&self.kept) {
            d = d.with_control(c);
        }
        d.submit_label(self.form.submit())
    }
}

impl InteractiveCommand for FormDialog {
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || event.action != "change" {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        super::dialog_rules::set_values(self.form.follow(&event).unwrap_or_default())
    }
    fn prompt(&self) -> String {
        if let Some(pick) = &self.pick {
            return pick.prompt();
        }
        match &self.error {
            Some(e) => format!("{}  {e}. Fix the values:", self.form.command()),
            None => format!("{}  {}:", self.form.command(), self.form.title()),
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match &mut self.pick {
            Some(pick) => pick.on_point(pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.pick.as_ref().is_some_and(|pick| pick.needs_object_pick())
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        match &mut self.pick {
            Some(pick) => pick.on_object_pick(handle, pt),
            None => CommandStep::NeedPoint,
        }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match &mut self.pick {
            Some(pick) => pick.on_cursor_move(pt),
            None => Vec::new(),
        }
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it ends (at a pick, with
    /// nothing changed).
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
        self.kept.absorb(&values);
        match self.form.take(&self.kept) {
            Ok(Next::Page) => {
                self.error = None;
                self.kept.clear();
                CommandStep::NeedPoint
            }
            Ok(Next::Line(line)) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Ok(Next::Pick(pick)) => {
                self.closed = true;
                self.error = None;
                self.pick = Some(pick);
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// What a form goes on to after its button (hunt 4, answer C: the edits
/// that were typed only, `#<handle>`, `DROP=x,y`, `AT=x,y`): one object,
/// or one or two points, then the typed line for them. The dialog owns the
/// pick (see [`FormDialog`]).
struct PickThen {
    command: &'static str,
    /// The prompt of each pick, in order.
    prompts: Vec<&'static str>,
    /// An object is picked (once), not points.
    object: bool,
    points: Vec<[f64; 3]>,
    /// The typed line for what was picked.
    line: Box<dyn Fn(Option<Handle>, &[[f64; 3]]) -> String + Send>,
}

impl PickThen {
    fn object(command: &'static str, prompt: &'static str, line: impl Fn(Handle) -> String + Send + 'static) -> Box<dyn InteractiveCommand> {
        Box::new(Self { command, prompts: vec![prompt], object: true, points: Vec::new(), line: Box::new(move |h, _| line(h.expect("an object pick"))) })
    }
    fn points(command: &'static str, prompts: Vec<&'static str>, line: impl Fn(&[[f64; 3]]) -> String + Send + 'static) -> Box<dyn InteractiveCommand> {
        Box::new(Self { command, prompts, object: false, points: Vec::new(), line: Box::new(move |_, pts| line(pts)) })
    }
}

impl InteractiveCommand for PickThen {
    fn prompt(&self) -> String {
        format!("{}  {}", self.command, self.prompts[self.points.len().min(self.prompts.len() - 1)])
    }
    fn needs_object_pick(&self) -> bool {
        self.object
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch((self.line)(Some(handle), &[]))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.object {
            return CommandStep::NeedPoint;
        }
        self.points.push(pt);
        if self.points.len() < self.prompts.len() {
            return CommandStep::NeedPoint;
        }
        CommandStep::Dispatch((self.line)(None, &self.points))
    }
    /// From the first point to the cursor, when a second one is asked for.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.points.last() {
            Some(a) if !self.object => vec![PreviewWire::line(*a, pt, None)],
            _ => Vec::new(),
        }
    }
}

/// A bare press of `command`'s button: open its dialog, or, with one
/// network to draw or compute and nothing to ask, run the command on it.
/// `Ok(true)`: the press is dealt with. An `Err` says what the project
/// lacks.
pub(super) fn bare(host: &mut dyn HostApi, command: &'static str) -> Result<bool, String> {
    let p = project::current(host)?;
    let form: Box<dyn Form> = match command {
        "RD_PARCELTABLE" | "RD_PARCELDELETE" | "RD_PARCELEDIT" => {
            let sites = parcel::sites(&p.dir);
            if sites.is_empty() {
                return Err("The project has no parcels (make them with RD_PARCEL).".into());
            }
            let site = (sites.len() == 1).then_some(0);
            Box::new(ParcelForm { command, sites, site })
        }
        "RD_TRAVDELETE" | "RD_TRAVPOINTS" => {
            let names = sv::names(&p.dir);
            if names.is_empty() {
                return Err("The project has no traverses (make one with RD_TRAVERSE).".into());
            }
            let adjusted = names.iter().map(|n| sv::find(&p.dir, n).is_ok_and(|t| t.result.is_some())).collect();
            Box::new(TraverseForm { command, names, adjusted })
        }
        "RD_IDF" => Box::new(IdfForm { curves: civil_engine::hydraulics::rational::load_idf(&p.dir)?.map_or(0, |t| t.curves.len()) }),
        _ => {
            let cmd = NetCmd::of(command).ok_or_else(|| format!("{command} has no dialog"))?;
            let all: Vec<(String, PipeNetwork)> = pipenet::network_names(&p.dir).iter().filter_map(|n| pipenet::load_network(&p.dir, n).ok()).collect();
            if all.is_empty() {
                return Err(format!("No pipe networks yet: make one with RD_PIPENET. ({command} <network> …)"));
            }
            let nets: Vec<(String, PipeNetwork)> = all.into_iter().filter(|(_, n)| cmd.takes(n.kind)).collect();
            if nets.is_empty() {
                return Err(match cmd.water() {
                    true => format!("The project has no water network: {command} works on one (RD_PIPENET <name> KIND=WATER makes it)."),
                    false => format!("The project has no storm or sanitary network: {command} works on one (RD_PIPENET makes it)."),
                });
            }
            let net = (nets.len() == 1).then_some(0);
            // One network and nothing else to ask: the command runs on it
            // (named, so a network of another kind beside it is not asked
            // about).
            if net.is_some() && matches!(cmd, NetCmd::PipeDraw | NetCmd::WaterRun) {
                let name = net_token(&p.dir, &nets[0].0)?;
                match cmd {
                    NetCmd::PipeDraw => super::pipe_draw(host, &name),
                    _ => super::water_run(host, &name),
                }
                return Ok(true);
            }
            Box::new(NetForm { cmd, dir: p.dir.clone(), nets, net, part: None })
        }
    };
    host.start_interactive(crate::commands::polished(Box::new(FormDialog::new(form))));
    Ok(true)
}

/// A typed number, or why not (`what` names the field).
fn number(what: &str, v: &str) -> Result<f64, String> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{what}: '{v}' is not a number"))
}

fn not_negative(what: &str, v: &str) -> Result<f64, String> {
    number(what, v).and_then(|x| if x >= 0.0 { Ok(x) } else { Err(format!("{what}: {x} is negative")) })
}

fn positive(what: &str, v: &str) -> Result<f64, String> {
    number(what, v).and_then(|x| if x > 0.0 { Ok(x) } else { Err(format!("{what}: needs a number over 0")) })
}

/// One word of the typed line: no spaces, `=` or `#`.
fn word(what: &str, v: &str) -> Result<String, String> {
    if v.is_empty() || v.split_whitespace().count() != 1 || v.contains(['=', '#']) {
        return Err(format!("{what}: '{v}' must be one word, with no =, # or space"));
    }
    Ok(v.to_owned())
}

/// A name as the typed line carries it (`_` for a space).
fn token(what: &str, name: &str) -> Result<String, String> {
    let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || words != name || name.contains(['_', '=', '#']) {
        return Err(format!("{what} '{name}': the typed line can't carry it (single spaces between words, no _, = or #)"));
    }
    Ok(name.replace(' ', "_"))
}

/// A network's name as the typed line carries it (`_` for a space), or why
/// the line can't: the name would read as an option or a pick, or the
/// command would take the line for another network (two names that differ
/// only by `_` and a space).
fn net_token(dir: &std::path::Path, name: &str) -> Result<String, String> {
    let token = name.replace(' ', "_");
    let (opts, hex, rest) = split_args(&token);
    // As `which_net` reads it.
    let found = pipenet::find_network(dir, &token.replace('_', " "));
    if !opts.is_empty() || hex.is_some() || rest != token || found.as_deref() != Some(name) {
        return Err(match found {
            Some(other) if other != name => format!("Network '{name}': the typed line would mean network '{other}'; rename one of them (RD_PIPENET)"),
            _ => format!("Network '{name}': the typed line can't carry this name (no =, no # in front, single spaces)"),
        });
    }
    Ok(token)
}

/// A structure's or pipe's id as the typed line carries it (`_` for a
/// space), or why the line can't: `ids` are the network's ids of that
/// kind, and the command must find this one from the token.
fn id_token(what: &str, ids: &[&str], id: &str) -> Result<String, String> {
    let token = id.replace(' ', "_");
    let found = civil_engine::names::find_named(ids, &token).map(|i| ids[i]);
    if token.is_empty() || token.split_whitespace().count() != 1 || token.starts_with('#') || token.contains(['=', ',']) || found != Some(id) {
        return Err(match found {
            Some(other) if other != id => format!("{what} '{id}': the typed line would mean {} '{other}'", what.to_lowercase()),
            _ => format!("{what} '{id}': the typed line can't carry this id (no =, comma or # in front, single spaces)"),
        });
    }
    Ok(token)
}

// ── Pipe and water networks ─────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum NetCmd {
    StructAdd,
    PipeAdd,
    PipeDel,
    PipeEdit,
    StructEdit,
    PipeDraw,
    PipeFlow,
    PipeCatch,
    WaterRun,
    WaterDemand,
    WaterSource,
    WaterFit,
    WaterLower,
}

const STRUCT_KINDS: [(&str, &str); 10] = [
    ("Manhole", "manhole"),
    ("Junction", "junction"),
    ("Grate inlet", "grate"),
    ("Curb inlet", "curb"),
    ("Outfall", "outfall"),
    ("Headwall", "headwall"),
    ("Cleanout", "cleanout"),
    ("Valve", "valve"),
    ("Fitting", "fitting"),
    ("Hydrant", "hydrant"),
];

impl NetCmd {
    fn of(command: &str) -> Option<Self> {
        Some(match command {
            "RD_STRUCTADD" => Self::StructAdd,
            "RD_PIPEADD" => Self::PipeAdd,
            "RD_PIPEDEL" => Self::PipeDel,
            "RD_PIPEEDIT" => Self::PipeEdit,
            "RD_STRUCTEDIT" => Self::StructEdit,
            "RD_PIPEDRAW" => Self::PipeDraw,
            "RD_PIPEFLOW" => Self::PipeFlow,
            "RD_PIPECATCH" => Self::PipeCatch,
            "RD_WATERRUN" => Self::WaterRun,
            "RD_WATERDEMAND" => Self::WaterDemand,
            "RD_WATERSOURCE" => Self::WaterSource,
            "RD_WATERFIT" => Self::WaterFit,
            "RD_WATERLOWER" => Self::WaterLower,
            _ => return None,
        })
    }
    fn command(self) -> &'static str {
        match self {
            Self::StructAdd => "RD_STRUCTADD",
            Self::PipeAdd => "RD_PIPEADD",
            Self::PipeDel => "RD_PIPEDEL",
            Self::PipeEdit => "RD_PIPEEDIT",
            Self::StructEdit => "RD_STRUCTEDIT",
            Self::PipeDraw => "RD_PIPEDRAW",
            Self::PipeFlow => "RD_PIPEFLOW",
            Self::PipeCatch => "RD_PIPECATCH",
            Self::WaterRun => "RD_WATERRUN",
            Self::WaterDemand => "RD_WATERDEMAND",
            Self::WaterSource => "RD_WATERSOURCE",
            Self::WaterFit => "RD_WATERFIT",
            Self::WaterLower => "RD_WATERLOWER",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::StructAdd => "Add Structure",
            Self::PipeAdd => "Add Pipe",
            Self::PipeDel => "Delete Pipes",
            Self::PipeEdit => "Edit Pipe",
            Self::StructEdit => "Edit Structure",
            Self::PipeDraw => "Draw Pipe Network",
            Self::PipeFlow => "Pipe Flows",
            Self::PipeCatch => "Catchments",
            Self::WaterRun => "Compute Water Network",
            Self::WaterDemand => "Water Demands",
            Self::WaterSource => "Water Sources",
            Self::WaterFit => "Water Fittings",
            Self::WaterLower => "Lower Water Pipe",
        }
    }
    fn water(self) -> bool {
        matches!(self, Self::WaterRun | Self::WaterDemand | Self::WaterSource | Self::WaterFit | Self::WaterLower)
    }
    /// Whether the command works on a network of `kind`.
    fn takes(self, kind: NetKind) -> bool {
        match self {
            Self::PipeFlow | Self::PipeCatch => kind.gravity(),
            _ if self.water() => !kind.gravity(),
            _ => true,
        }
    }
    /// Which part the command edits, chosen on a page of its own.
    fn part(self) -> Option<&'static str> {
        match self {
            Self::PipeEdit => Some("pipe"),
            Self::StructEdit => Some("structure"),
            _ => None,
        }
    }
}

struct NetForm {
    cmd: NetCmd,
    /// The project folder: a network's token is checked against the names
    /// the command will read.
    dir: std::path::PathBuf,
    /// The networks the command works on, by name.
    nets: Vec<(String, PipeNetwork)>,
    /// The chosen network; `None` on the network page.
    net: Option<usize>,
    /// The chosen pipe or structure of an edit; `None` on its page.
    part: Option<usize>,
}

/// What a list shows for a network with no part of that kind; choosing it
/// is refused.
const NONE: &str = "(none yet)";

/// What Pipe Flows does (its `Do` list; hunt 4, answer C: the rational and
/// sanitary flows were typed only).
#[derive(Clone, Copy, PartialEq)]
enum FlowDo {
    Set,
    List,
    Clear,
    Rational,
    Sanitary,
    Off,
}

/// What Catchments does, in the order of its `Do` list.
const CATCH_DO: [&str; 6] = [
    "Add a catchment by its area",
    "Add a catchment from a closed polyline (pick it next)",
    "Add a catchment from a drop on the surface (pick the point next)",
    "List the catchments",
    "Delete a catchment",
    "Clear the catchments",
];

/// What Water Demands does, in the order of its `Do` list.
const DEMAND_DO: [&str; 5] = ["Set a node's demand", "List the demands", "Clear the demands", "Define a demand pattern", "Set the peaking factors"];

/// Water Fittings' list: the label, the typed word.
const FITTINGS: [(&str, &str); 14] = [
    ("Automatic (by the pipes that meet there)", "auto"),
    ("Tee", "tee"),
    ("Cross", "cross"),
    ("Reducer", "reducer"),
    ("Bend (angle below)", "bend"),
    ("Cap", "cap"),
    ("Gate valve", "gate"),
    ("Butterfly valve", "butterfly"),
    ("Check valve", "check"),
    ("Pressure reducing valve (pressure below)", "prv"),
    ("Hydrant", "hydrant"),
    ("Air valve", "air"),
    ("Drain", "drain"),
    ("Junction", "junction"),
];

impl NetForm {
    fn chosen(&self) -> Option<&(String, PipeNetwork)> {
        self.net.and_then(|i| self.nets.get(i))
    }
    fn structures(net: &PipeNetwork) -> Vec<String> {
        match net.structures.is_empty() {
            true => vec![NONE.into()],
            false => net.structures.iter().map(|s| format!("{} ({})", s.id, s.kind.label())).collect(),
        }
    }
    fn pipes(net: &PipeNetwork) -> Vec<String> {
        match net.pipes.is_empty() {
            true => vec![NONE.into()],
            false => net.pipes.iter().map(|q| format!("{} ({} to {})", q.id, q.from, q.to)).collect(),
        }
    }
    /// Structure `i`'s id as the line carries it.
    fn struct_id(net: &PipeNetwork, name: &str, i: usize) -> Result<String, String> {
        let s = net.structures.get(i).ok_or_else(|| format!("'{name}' has no structures yet"))?;
        id_token("Structure", &net.structures.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), &s.id)
    }
    /// Pipe `i`'s id as the line carries it.
    fn pipe_id(net: &PipeNetwork, name: &str, i: usize) -> Result<String, String> {
        let q = net.pipes.get(i).ok_or_else(|| format!("'{name}' has no pipes yet"))?;
        id_token("Pipe", &net.pipes.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), &q.id)
    }
    /// Why a pipe from structure `from` to structure `to` can't be added,
    /// in the dialog's words (`None`: it can). The network with the pipe
    /// in it is checked as the command checks it.
    fn pipe_refusal(net: &PipeNetwork, from: usize, to: usize) -> Option<String> {
        let (a, b) = (net.structures.get(from)?, net.structures.get(to)?);
        if net.kind.gravity() {
            if let Some(q) = net.outlet(from).and_then(|i| net.pipes.get(i)) {
                return Some(format!("{} has its outlet already (pipe {} to {}), and a structure of a gravity network keeps one. Choose another From, or delete that pipe first", a.id, q.id, q.to));
            }
        }
        let mut with = net.clone();
        with.pipes.push(net.new_pipe(&a.id, &b.id));
        match with.check() {
            Ok(()) => None,
            Err(e) if e.contains("make a loop") => Some(format!("a pipe from {} to {} would make a loop: {} drains to {} already, and a gravity network must drain to its outfalls. Choose another To", a.id, b.id, b.id, a.id)),
            Err(e) => Some(e),
        }
    }

    /// The From and To that Add Pipe opens on: the first pair the network
    /// takes a pipe between (a gravity network: from a structure with no
    /// outlet yet, to one that does not drain back to it). With no such
    /// pair, the first two structures; Add then says why.
    fn pipe_ends(net: &PipeNetwork) -> (usize, usize) {
        let n = net.structures.len();
        if net.kind.gravity() {
            // The outfalls last: a pipe seldom starts at one.
            let mut from: Vec<usize> = (0..n).filter(|&s| net.outlet(s).is_none()).collect();
            from.sort_by_key(|&s| net.structures[s].kind == StructKind::Outfall);
            for f in from.into_iter().take(8) {
                if let Some(t) = (0..n).find(|&t| t != f && Self::pipe_refusal(net, f, t).is_none()) {
                    return (f, t);
                }
            }
        }
        (0, 1.min(n.saturating_sub(1)))
    }

    /// The name a catchment draining to structure `i` gets with none
    /// given: `<structure>-<n>`, the first the network does not have.
    fn catch_name(net: &PipeNetwork, i: usize) -> String {
        let Some(s) = net.structures.get(i) else { return String::new() };
        (1..).map(|k| format!("{}-{k}", s.id)).find(|n| !net.catchments.iter().any(|c| c.name.eq_ignore_ascii_case(n))).expect("a free name")
    }

    /// What Pipe Flows offers on `net`: the sanitary flows on a sanitary
    /// network, and the way back to the structure inflows when the flows
    /// are computed.
    fn flow_rows(net: &PipeNetwork) -> Vec<(&'static str, FlowDo)> {
        let mut rows = vec![
            ("Set a structure's inflow", FlowDo::Set),
            ("List the inflows", FlowDo::List),
            ("Clear the inflows", FlowDo::Clear),
            ("Compute the flows by the rational method (return period below)", FlowDo::Rational),
        ];
        if net.kind == NetKind::Sanitary {
            rows.push(("Compute the flows from the sanitary loads", FlowDo::Sanitary));
        }
        if net.rational.is_some() || net.sanitary.is_some() {
            rows.push(("Go back to the structure inflows", FlowDo::Off));
        }
        rows
    }

    /// The network's catchments, for the list to delete one from.
    fn catchments(net: &PipeNetwork) -> Vec<String> {
        match net.catchments.is_empty() {
            true => vec![NONE.into()],
            false => net.catchments.iter().map(|c| format!("{} (to {}, {:.4} ha)", c.name, c.structure, c.area)).collect(),
        }
    }

    fn loss_text(l: &LossMethod) -> String {
        match l {
            LossMethod::Standard { k } => k.to_string(),
            _ => "none".into(),
        }
    }
    fn kind_index(kind: StructKind) -> usize {
        STRUCT_KINDS.iter().position(|(_, t)| StructKind::parse(t) == Some(kind)).unwrap_or(0)
    }

    /// The fields of the command's own page.
    fn fields(&self, kept: &Kept, net: &PipeNetwork) -> Vec<DialogControl> {
        let structs = Self::structures(net);
        let pipes = Self::pipes(net);
        let kinds = || STRUCT_KINDS.iter().map(|(l, _)| l.to_string()).collect::<Vec<_>>();
        match self.cmd {
            NetCmd::StructAdd => {
                let mut join = vec!["No pipe".to_owned()];
                join.extend(net.structures.iter().map(|s| format!("A pipe to {}", s.id)));
                join.extend(net.structures.iter().map(|s| format!("A pipe from {}", s.id)));
                vec![
                    kept.ch("kind", "Kind:", kinds(), if net.kind.gravity() { 0 } else { 8 }),
                    kept.ch("join", "Joined by:", join, 0),
                    kept.tx("size", "Pipe size (mm; blank: the smallest):", ""),
                ]
            }
            NetCmd::PipeAdd => {
                let (from, to) = Self::pipe_ends(net);
                vec![kept.ch("from", "From (upstream):", structs.clone(), from), kept.ch("to", "To (downstream):", structs, to), kept.tx("d", "Size (mm; blank: the smallest):", "")]
            }
            NetCmd::PipeDel => {
                let mut what: Vec<String> = net.pipes.iter().map(|q| format!("Pipe {} ({} to {})", q.id, q.from, q.to)).collect();
                what.extend(net.structures.iter().map(|s| format!("Structure {} ({}), with its pipes", s.id, s.kind.label())));
                if what.is_empty() {
                    what.push(NONE.into());
                }
                vec![kept.ch("what", "Delete:", what, 0)]
            }
            NetCmd::PipeEdit => {
                let Some(q) = self.part.and_then(|i| net.pipes.get(i)) else { return vec![kept.ch("part", "Pipe:", pipes, 0)] };
                let inv = if q.locked { format!("{},{}", q.inv_start, q.inv_end) } else { "auto".into() };
                vec![
                    kept.tx("d", "Size (mm):", &q.nominal.map(|d| (d * 1000.0).round().to_string()).unwrap_or_default()),
                    kept.tx("material", "Material:", &q.material),
                    kept.tx("n", "Manning n:", &q.n.to_string()),
                    kept.tx("inv", "Inverts (up,down; auto: by the rules):", &inv),
                ]
            }
            NetCmd::StructEdit => {
                let Some(s) = self.part.and_then(|i| net.structures.get(i)) else { return vec![kept.ch("part", "Structure:", structs, 0)] };
                vec![
                    kept.ch("kind", "Kind:", kinds(), Self::kind_index(s.kind)),
                    kept.tx("rim", "Rim elevation (auto: follows the surface):", &if s.rim_auto { "auto".to_owned() } else { s.rim.to_string() }),
                    kept.tx("sump", "Sump depth (m):", &s.sump.to_string()),
                    kept.tx("d", "Inside size (m):", &s.diameter.to_string()),
                    kept.tx("k", "Loss K (none: no loss):", &Self::loss_text(&s.loss)),
                    kept.tx("q", "Inflow (m³/s):", &s.inflow.to_string()),
                ]
            }
            NetCmd::PipeDraw | NetCmd::WaterRun => Vec::new(),
            NetCmd::PipeFlow => vec![
                kept.ch("what", "Do:", Self::flow_rows(net).iter().map(|(label, _)| label.to_string()).collect(), 0),
                kept.ch("struct", "Structure:", structs, 0),
                kept.tx("q", "Inflow (m³/s):", "0"),
                kept.tx("rp", "Rational method: return period (years):", &net.rational.as_ref().map(|r| r.curve.return_period.to_string()).unwrap_or_default()),
            ],
            NetCmd::PipeCatch => vec![
                kept.ch("what", "Do:", CATCH_DO.map(String::from).to_vec(), 0),
                kept.ch("struct", "Drains to structure:", structs, 0),
                kept.tx("area", "Area (ha; by its area only):", ""),
                kept.tx("c", "Runoff coefficient C:", "0.5"),
                kept.tx("name", "Name:", &Self::catch_name(net, kept.choice("struct", net.structures.len().max(1), 0))),
                kept.ch("which", "Catchment to delete:", Self::catchments(net), 0),
            ],
            NetCmd::WaterDemand => {
                let w = civil_engine::hydraulics::waternet::setup(net);
                let mut patterns = vec!["As it is".to_owned(), "None".to_owned()];
                patterns.extend(w.patterns.iter().map(|q| q.name.clone()));
                vec![
                    kept.ch("what", "Do:", DEMAND_DO.map(String::from).to_vec(), 0),
                    kept.ch("node", "Node:", structs, 0),
                    kept.tx("q", "Demand (l/s):", "0"),
                    kept.tx("fire", "Fire flow (l/s; blank: none):", ""),
                    kept.ch("pattern", "Pattern of the node's demand:", patterns, 0),
                    kept.tx("pname", "A pattern: its name:", ""),
                    kept.tx("factors", "A pattern: its multipliers, one per period (1,1.4,0.8):", ""),
                    kept.tx("maxday", "Peaking: maximum day factor:", &w.max_day.to_string()),
                    kept.tx("peakhour", "Peaking: peak hour factor:", &w.peak_hour.to_string()),
                ]
            }
            NetCmd::WaterSource => vec![
                kept.ch("node", "Node:", structs, 0),
                kept.ch("kind", "Source:", vec!["Reservoir".into(), "Tank".into(), "Pump".into(), "None (take the source away)".into()], 0),
                kept.tx("head", "Reservoir: total head (m):", ""),
                kept.tx("base", "Tank: base elevation (m):", ""),
                kept.tx("level", "Tank: water level above the base (m):", ""),
                kept.tx("curve", "Pump: curve points (l/s:m, one or three, comma separated):", ""),
            ],
            NetCmd::WaterFit => vec![
                kept.ch("where", "At:", vec!["A node".into(), "A point along a pipe (the pipe is split there)".into()], 0),
                kept.ch("node", "Node:", structs, 0),
                kept.ch("pipe", "Pipe:", pipes, 0),
                kept.tx("sta", "Distance along the pipe (m):", ""),
                kept.ch("type", "Fitting:", FITTINGS.iter().map(|(label, _)| label.to_string()).collect(), 0),
                kept.tx("angle", "Bend: angle (11.25, 22.5, 45 or 90°):", ""),
                kept.tx("setting", "Pressure reducing valve: pressure held downstream (m):", ""),
            ],
            NetCmd::WaterLower => vec![
                kept.ch("pipe", "Pipe:", pipes, 0),
                kept.tx("from", "From (m along the pipe):", ""),
                kept.tx("to", "To (m along the pipe):", ""),
                kept.tx("dz", "Change of the invert (m; negative lowers):", ""),
            ],
        }
    }

    /// The typed line (or the pick) of the command's own page.
    fn line(&self, kept: &Kept, name: &str, net: &PipeNetwork) -> Result<Next, String> {
        let cmd = self.cmd.command();
        let net_token = net_token(&self.dir, name)?;
        let sid = |id: &str| Self::struct_id(net, name, kept.choice(id, net.structures.len().max(1), 0));
        let blank = |id: &str| kept.text(id, "").is_empty();
        let mut words: Vec<String> = vec![cmd.into(), net_token];
        match self.cmd {
            NetCmd::StructAdd => {
                let kind = STRUCT_KINDS[kept.choice("kind", STRUCT_KINDS.len(), 0)].1;
                let mut opts = vec![("KIND".to_owned(), kind.to_owned())];
                let n = net.structures.len();
                match kept.choice("join", 1 + 2 * n, 0) {
                    0 => {}
                    j if j <= n => opts.push(("TO".into(), Self::struct_id(net, name, j - 1)?)),
                    j => opts.push(("FROM".into(), Self::struct_id(net, name, j - 1 - n)?)),
                }
                if !blank("size") {
                    let mm = positive("Pipe size", &kept.text("size", ""))?;
                    if opts.len() < 2 {
                        return Err("a pipe size needs a pipe: choose what the structure is joined by".into());
                    }
                    opts.push(("SIZE".into(), mm.to_string()));
                }
                let typed = line(&[cmd, &words[1], &opts_text(&opts)]);
                return Ok(Next::Pick(Box::new(super::pipes::PickStructure::new(net, &opts, typed))));
            }
            NetCmd::PipeAdd => {
                let (f0, t0) = Self::pipe_ends(net);
                let n = net.structures.len().max(1);
                let (fi, ti) = (kept.choice("from", n, f0), kept.choice("to", n, t0));
                let (from, to) = (Self::struct_id(net, name, fi)?, Self::struct_id(net, name, ti)?);
                if from == to {
                    return Err("a pipe runs between two structures: choose another one to end at".into());
                }
                // Hunt 4 (E): what the command would refuse is said here.
                if let Some(why) = Self::pipe_refusal(net, fi, ti) {
                    return Err(why);
                }
                words.extend([format!("FROM={from}"), format!("TO={to}")]);
                if !blank("d") {
                    words.push(format!("D={}", positive("Size", &kept.text("d", ""))?));
                }
            }
            NetCmd::PipeDel => {
                let i = kept.choice("what", (net.pipes.len() + net.structures.len()).max(1), 0);
                match net.pipes.get(i) {
                    Some(_) => words.push(Self::pipe_id(net, name, i)?),
                    None => words.push(format!("STRUCT={}", Self::struct_id(net, name, i - net.pipes.len())?)),
                }
            }
            NetCmd::PipeEdit => {
                let q = self.part.and_then(|i| net.pipes.get(i)).ok_or_else(|| format!("'{name}' has no pipes yet"))?;
                words.push(Self::pipe_id(net, name, self.part.unwrap_or(0))?);
                let was_d = q.nominal.map(|d| (d * 1000.0).round().to_string()).unwrap_or_default();
                let d = kept.text("d", &was_d);
                if d != was_d {
                    words.push(format!("D={}", positive("Size", &d)?));
                }
                let material = kept.text("material", &q.material);
                if material != q.material {
                    words.push(format!("MATERIAL={}", word("Material", &material)?));
                }
                let n = kept.text("n", &q.n.to_string());
                if n != q.n.to_string() {
                    words.push(format!("N={}", positive("Manning n", &n)?));
                }
                let was_inv = if q.locked { format!("{},{}", q.inv_start, q.inv_end) } else { "auto".into() };
                let inv = kept.text("inv", &was_inv);
                if inv != was_inv {
                    if !inv.eq_ignore_ascii_case("auto") {
                        let (up, down) = inv.split_once(',').ok_or_else(|| format!("Inverts: '{inv}' is not <up>,<down> or auto"))?;
                        number("Upstream invert", up)?;
                        number("Downstream invert", down)?;
                    }
                    words.push(format!("INV={}", inv.replace(' ', "")));
                }
                if words.len() == 3 {
                    return Err("nothing was changed".into());
                }
            }
            NetCmd::StructEdit => {
                let s = self.part.and_then(|i| net.structures.get(i)).ok_or_else(|| format!("'{name}' has no structures yet"))?;
                words.push(Self::struct_id(net, name, self.part.unwrap_or(0))?);
                let kind = kept.choice("kind", STRUCT_KINDS.len(), Self::kind_index(s.kind));
                if kind != Self::kind_index(s.kind) {
                    words.push(format!("KIND={}", STRUCT_KINDS[kind].1));
                }
                let was_rim = if s.rim_auto { "auto".to_owned() } else { s.rim.to_string() };
                let rim = kept.text("rim", &was_rim);
                if rim != was_rim {
                    if !rim.eq_ignore_ascii_case("auto") {
                        number("Rim elevation", &rim)?;
                    }
                    words.push(format!("RIM={rim}"));
                }
                for (id, key, what, was) in [("sump", "SUMP", "Sump depth", s.sump), ("d", "D", "Inside size", s.diameter), ("q", "Q", "Inflow", s.inflow)] {
                    let v = kept.text(id, &was.to_string());
                    if v != was.to_string() {
                        words.push(format!("{key}={}", not_negative(what, &v)?));
                    }
                }
                let k = kept.text("k", &Self::loss_text(&s.loss));
                if k != Self::loss_text(&s.loss) {
                    if !k.eq_ignore_ascii_case("none") {
                        not_negative("Loss K", &k)?;
                    }
                    words.push(format!("K={k}"));
                }
                if words.len() == 3 {
                    return Err("nothing was changed".into());
                }
            }
            NetCmd::PipeDraw | NetCmd::WaterRun => {}
            NetCmd::PipeFlow => {
                let rows = Self::flow_rows(net);
                match rows[kept.choice("what", rows.len(), 0)].1 {
                    FlowDo::Set => words.extend([format!("STRUCT={}", sid("struct")?), format!("Q={}", not_negative("Inflow", &kept.text("q", "0"))?)]),
                    FlowDo::List => words.push("LIST".into()),
                    FlowDo::Clear => words.push("CLEAR".into()),
                    FlowDo::Rational => {
                        // What the command would refuse is said here: no
                        // curves yet, or none for these years.
                        let was = net.rational.as_ref().map(|r| r.curve.return_period.to_string()).unwrap_or_default();
                        let rp = positive("Return period", &kept.text("rp", &was))?;
                        let idf = civil_engine::hydraulics::rational::load_idf(&self.dir)?.ok_or_else(|| name_the_buttons("The project has no IDF curves yet. Add them first with RD_IDF"))?;
                        if idf.curve(rp).is_none() {
                            return Err(format!("Return period: the project has no IDF curve for {rp} years (it has {})", idf.curves.iter().map(|c| c.return_period.to_string()).collect::<Vec<_>>().join(", ")));
                        }
                        words.extend(["RATIONAL".into(), format!("RP={rp}")]);
                    }
                    FlowDo::Sanitary => words.push("SANITARY".into()),
                    FlowDo::Off => words.push(if net.rational.is_some() { "RATIONAL OFF" } else { "SANITARY OFF" }.into()),
                }
            }
            NetCmd::PipeCatch => {
                let what = kept.choice("what", CATCH_DO.len(), 0);
                // The runoff coefficient and the name, of any of the adds.
                let common = || -> Result<Vec<String>, String> {
                    let c = positive("Runoff coefficient C", &kept.text("c", "0.5"))?;
                    if c > 1.0 {
                        return Err("Runoff coefficient C: at most 1".into());
                    }
                    let mut w = vec![format!("C={c}")];
                    // A suggested name left as it is (this structure's, or
                    // the one shown for the structure before it): the
                    // command numbers the catchment itself.
                    let auto = Self::catch_name(net, kept.choice("struct", net.structures.len().max(1), 0));
                    let named = kept.text("name", &auto);
                    if !named.is_empty() && !(0..net.structures.len()).any(|i| Self::catch_name(net, i) == named) {
                        w.push(format!("NAME={}", token("Name", &named)?));
                    }
                    Ok(w)
                };
                match what {
                    0 => {
                        words.push(sid("struct")?);
                        words.push(format!("AREA={}", positive("Area", &kept.text("area", ""))?));
                        words.extend(common()?);
                    }
                    1 | 2 => {
                        words.push(sid("struct")?);
                        if !blank("area") {
                            return Err("Area: leave it blank; the polyline or the drop gives the area".into());
                        }
                        words.extend(common()?);
                        let typed = words.join(" ");
                        if what == 1 {
                            return Ok(Next::Pick(PickThen::object(cmd, "Select the closed polyline around the catchment:", move |h| format!("{typed} #{:X}", u64::from(h)))));
                        }
                        if net.surface.trim().is_empty() {
                            return Err(name_the_buttons(&format!("'{name}' has no surface for the drop to run on. Give it one first (RD_PIPENET), or add the catchment by its area or a polyline")));
                        }
                        // `DROP=` reads x,y (easting first) since 2026-12-02.
                        return Ok(Next::Pick(PickThen::points(cmd, vec!["Pick where the water drops (the catchment is what drains through there):"], move |pts| format!("{typed} DROP={},{}", pts[0][0], pts[0][1]))));
                    }
                    3 => words.push("LIST".into()),
                    4 => {
                        let c = net.catchments.get(kept.choice("which", net.catchments.len().max(1), 0)).ok_or_else(|| format!("'{name}' has no catchments yet"))?;
                        words.push(format!("DELETE={}", token("Catchment", &c.name)?));
                    }
                    _ => words.push("CLEAR".into()),
                }
            }
            NetCmd::WaterDemand => match kept.choice("what", DEMAND_DO.len(), 0) {
                0 => {
                    words.extend([format!("AT={}", sid("node")?), format!("Q={}", not_negative("Demand", &kept.text("q", "0"))?)]);
                    let patterns = civil_engine::hydraulics::waternet::setup(net).patterns;
                    match kept.choice("pattern", patterns.len() + 2, 0) {
                        0 => {}
                        1 => words.push("PATTERN=-".into()),
                        i => words.push(format!("PATTERN={}", token("Pattern", &patterns[i - 2].name)?)),
                    }
                    if !blank("fire") {
                        words.push(format!("FIRE={}", not_negative("Fire flow", &kept.text("fire", ""))?));
                    }
                }
                1 => words.push("LIST".into()),
                2 => words.push("CLEAR".into()),
                3 => {
                    if blank("pname") {
                        return Err("A pattern: give its name".into());
                    }
                    let factors = kept.text("factors", "").replace(' ', "");
                    if factors.is_empty() {
                        return Err("A pattern: give its multipliers, such as 1,1.4,0.8".into());
                    }
                    for f in factors.split(',') {
                        not_negative("A pattern's multiplier", f)?;
                    }
                    words.extend([format!("PATTERN={}", token("Pattern name", &kept.text("pname", ""))?), format!("FACTORS={factors}")]);
                }
                _ => {
                    let w = civil_engine::hydraulics::waternet::setup(net);
                    words.extend([
                        format!("MAXDAY={}", positive("Maximum day factor", &kept.text("maxday", &w.max_day.to_string()))?),
                        format!("PEAKHOUR={}", positive("Peak hour factor", &kept.text("peakhour", &w.peak_hour.to_string()))?),
                    ]);
                }
            },
            NetCmd::WaterSource => {
                words.push(format!("AT={}", sid("node")?));
                match kept.choice("kind", 4, 0) {
                    0 => words.extend(["RESERVOIR".into(), format!("HEAD={}", number("Reservoir head", &kept.text("head", ""))?)]),
                    1 => words.extend([
                        "TANK".into(),
                        format!("BASE={}", number("Tank base elevation", &kept.text("base", ""))?),
                        format!("LEVEL={}", not_negative("Tank water level", &kept.text("level", ""))?),
                    ]),
                    2 => {
                        let curve = kept.text("curve", "").replace(' ', "");
                        let points: Vec<&str> = curve.split(',').collect();
                        if curve.is_empty() || !matches!(points.len(), 1 | 3) {
                            return Err("Pump curve: give one or three points as <l/s>:<m>".into());
                        }
                        for pt in &points {
                            let (q, h) = pt.split_once(':').ok_or_else(|| format!("Pump curve: '{pt}' is not <l/s>:<m>"))?;
                            not_negative("Pump flow", q)?;
                            positive("Pump head", h)?;
                        }
                        words.extend(["PUMP".into(), format!("CURVE={curve}")]);
                    }
                    _ => words.push("NONE".into()),
                }
            }
            NetCmd::WaterFit => {
                let mut opts: Vec<(String, String)> = Vec::new();
                match kept.choice("where", 2, 0) {
                    0 => opts.push(("AT".into(), sid("node")?)),
                    _ => {
                        let q = Self::pipe_id(net, name, kept.choice("pipe", net.pipes.len().max(1), 0))?;
                        let i = kept.choice("pipe", net.pipes.len().max(1), 0);
                        let (along, len) = (positive("Distance along the pipe", &kept.text("sta", ""))?, net.length(i));
                        if along >= len {
                            return Err(format!("Distance along the pipe: {along} m is past the end of the pipe ({len:.2} m long)"));
                        }
                        opts.extend([("PIPE".to_owned(), q), ("STA".to_owned(), along.to_string())]);
                    }
                }
                let ty = FITTINGS[kept.choice("type", FITTINGS.len(), 0)].1;
                opts.push(("TYPE".into(), ty.into()));
                for (id, key, what, of) in [("angle", "ANGLE", "Bend angle", "bend"), ("setting", "SETTING", "Pressure held downstream", "prv")] {
                    match (ty == of, blank(id)) {
                        (true, true) => return Err(format!("{what}: give it")),
                        (true, false) => opts.push((key.into(), positive(what, &kept.text(id, ""))?.to_string())),
                        (false, false) => return Err(format!("{what} is for a {}; clear it, or choose that fitting", if of == "bend" { "bend" } else { "pressure reducing valve" })),
                        (false, true) => {}
                    }
                }
                // The command's own reading of the options, in the dialog's words.
                const WORDS: &[(&str, &str)] = &[("ANGLE", "Bend angle"), ("SETTING", "Pressure held downstream"), ("STA", "Distance along the pipe"), ("TYPE", "Fitting"), ("PIPE", "Pipe"), ("AT", "Node")];
                super::water::parse_fit(&opts).map_err(|e| super::common::plain_words(&e, WORDS))?;
                words.extend(opts.iter().map(|(k, v)| format!("{k}={v}")));
            }
            NetCmd::WaterLower => {
                let q = Self::pipe_id(net, name, kept.choice("pipe", net.pipes.len().max(1), 0))?;
                let (from, to) = (not_negative("From", &kept.text("from", ""))?, not_negative("To", &kept.text("to", ""))?);
                if to <= from {
                    return Err(format!("To ({to} m) must be past From ({from} m)"));
                }
                let dz = number("Change of the invert", &kept.text("dz", ""))?;
                if dz == 0.0 {
                    return Err("Change of the invert: 0 changes nothing".into());
                }
                words.extend([format!("PIPE={q}"), format!("FROM={from}"), format!("TO={to}"), format!("DZ={dz}")]);
            }
        }
        Ok(Next::Line(words.join(" ")))
    }
}

impl Form for NetForm {
    fn command(&self) -> &'static str {
        self.cmd.command()
    }
    fn title(&self) -> String {
        self.cmd.name().into()
    }
    fn intro(&self) -> String {
        let Some((name, net)) = self.chosen() else {
            return match self.cmd {
                NetCmd::PipeDraw => "Choose what to draw: every network, or one.".into(),
                _ => "Choose the pipe network.".into(),
            };
        };
        if let (Some(part), None) = (self.cmd.part(), self.part) {
            return format!("Network '{name}'. Choose the {part} to edit; its values come next.");
        }
        let about = match self.cmd {
            NetCmd::StructAdd => "Next asks for the structure's centre in the drawing: its outline follows the cursor, with the pipe that will join it.",
            NetCmd::PipeAdd => "Adds a pipe from the upstream to the downstream structure. In a storm or sanitary network a structure keeps one outlet, and no pipe may lead back upstream.",
            NetCmd::PipeDel => "Deletes a pipe, or a structure with its pipes.",
            NetCmd::PipeEdit => "Change what you need; the rest stays. A size given here is kept by the design.",
            NetCmd::StructEdit => "Change what you need; the rest stays. A rim given by hand stops following the surface.",
            NetCmd::PipeDraw | NetCmd::WaterRun => "",
            NetCmd::PipeFlow => "A direct inflow at a structure, carried downstream; or the flows computed by the rational method (from the catchments and the project's IDF curves). Fill in the fields of what you choose; the others are not read.",
            NetCmd::PipeCatch => "A catchment draining to a structure, for the rational method: by its area, from a closed polyline, or from a drop on the network's surface. Fill in the fields of what you choose; the others are not read.",
            NetCmd::WaterDemand => "The demand drawn off at a node, the patterns it can follow through the day, and the peaking factors of the scenarios. Fill in the fields of what you choose; the others are not read.",
            NetCmd::WaterSource => "What feeds the network at a node. Fill in the fields of the source you choose; the others are not read.",
            NetCmd::WaterFit => "The fitting at a node, or at a point along a pipe, which is split there. Fill in the fields of where you choose; the other is not read.",
            NetCmd::WaterLower => "Lowers (or raises) part of a pipe to pass a crossing utility; outside that stretch it ramps back to its laid profile.",
        };
        format!("Network '{name}': {}, {}, {}. {about}", net.kind.label(), plural(net.structures.len(), "structure"), plural(net.pipes.len(), "pipe"))
    }
    fn submit(&self) -> &'static str {
        match self.cmd {
            _ if self.net.is_none() && !matches!(self.cmd, NetCmd::PipeDraw | NetCmd::WaterRun) => "Next",
            _ if self.cmd.part().is_some() && self.part.is_none() => "Next",
            NetCmd::StructAdd => "Next",
            NetCmd::PipeAdd => "Add",
            NetCmd::PipeDel => "Delete",
            NetCmd::PipeDraw => "Draw",
            NetCmd::WaterRun => "Compute",
            _ => "Apply",
        }
    }
    fn refused(&self) -> &'static str {
        match self.cmd {
            NetCmd::StructAdd | NetCmd::PipeAdd => "Not added",
            NetCmd::PipeDel => "Not deleted",
            NetCmd::PipeDraw => "Not drawn",
            NetCmd::WaterRun => "Not computed",
            _ => "Not applied",
        }
    }
    fn controls(&self, kept: &Kept) -> Vec<DialogControl> {
        let Some((_, net)) = self.chosen() else {
            let mut options: Vec<String> = self.nets.iter().map(|(n, net)| format!("{n}, {}", net.kind.label())).collect();
            if self.cmd == NetCmd::PipeDraw {
                options.insert(0, "All networks (*)".into());
            }
            return vec![kept.ch("net", "Network:", options, 0)];
        };
        self.fields(kept, net)
    }
    /// Catchments: the suggested name follows the structure chosen, until
    /// it is typed over (it is then none of the names the dialog suggests).
    fn follow(&self, event: &ocs_plugin_api::dialog::DialogEvent) -> Option<Values> {
        let (_, net) = self.chosen()?;
        if self.cmd != NetCmd::PipeCatch || event.control_id != "struct" {
            return None;
        }
        let Some(DialogValue::Choice { index, .. }) = &event.value else { return None };
        let shown = super::dialog_rules::shown_text(event, "name")?;
        let suggested = (0..net.structures.len()).any(|i| Self::catch_name(net, i) == shown);
        let fresh = Self::catch_name(net, *index);
        (suggested && fresh != shown).then(|| Values::from([("name".to_string(), DialogValue::Text(fresh))]))
    }
    fn take(&mut self, kept: &Kept) -> Result<Next, String> {
        if self.net.is_none() {
            let all = self.cmd == NetCmd::PipeDraw;
            let i = kept.choice("net", self.nets.len() + usize::from(all), 0);
            if all && i == 0 {
                return Ok(Next::Line("RD_PIPEDRAW *".into()));
            }
            let i = i - usize::from(all);
            if matches!(self.cmd, NetCmd::PipeDraw | NetCmd::WaterRun) {
                return Ok(Next::Line(format!("{} {}", self.cmd.command(), net_token(&self.dir, &self.nets[i].0)?)));
            }
            self.net = Some(i);
            return Ok(Next::Page);
        }
        if let (Some(part), None) = (self.cmd.part(), self.part) {
            let (name, net) = self.chosen().expect("a chosen network");
            let len = if part == "pipe" { net.pipes.len() } else { net.structures.len() };
            if len == 0 {
                return Err(format!("'{name}' has no {part}s yet"));
            }
            self.part = Some(kept.choice("part", len, 0));
            return Ok(Next::Page);
        }
        let (name, net) = self.chosen().expect("a chosen network");
        self.line(kept, name, net)
    }
}

// ── Parcels ─────────────────────────────────────────────────────────────

struct ParcelForm {
    command: &'static str,
    sites: Vec<Site>,
    /// The chosen site; `None` on the site page.
    site: Option<usize>,
}

impl ParcelForm {
    fn parcels(site: &Site) -> Vec<String> {
        match site.parcels.is_empty() {
            true => vec![NONE.into()],
            false => site.parcels.iter().map(|q| match &q.name {
                Some(n) => format!("{} ({n})", q.number),
                None => q.number.to_string(),
            }).collect(),
        }
    }
    fn number(site: &Site, i: usize) -> Result<u32, String> {
        site.parcels.get(i).map(|q| q.number).ok_or_else(|| format!("Site '{}' has no parcels", site.name))
    }
}

impl Form for ParcelForm {
    fn command(&self) -> &'static str {
        self.command
    }
    fn title(&self) -> String {
        match self.command {
            "RD_PARCELTABLE" => "Parcel Tables",
            "RD_PARCELDELETE" => "Delete Parcels",
            _ => "Edit Parcels",
        }
        .into()
    }
    fn intro(&self) -> String {
        let Some(site) = self.site.and_then(|i| self.sites.get(i)) else { return "Choose the site.".into() };
        let about = match self.command {
            "RD_PARCELTABLE" => "Draws the table beside the site; drawing it again replaces it.",
            "RD_PARCELDELETE" => "Deletes one parcel (the segments only it used go with it), or the whole site.",
            _ => "Fill in the fields of what you choose; the others are not read. A segment is deleted, or its end moved, by picking it in the drawing after Apply.",
        };
        format!("Site '{}' ({}). {about}", site.name, plural(site.parcels.len(), "parcel"))
    }
    fn submit(&self) -> &'static str {
        match self.command {
            _ if self.site.is_none() => "Next",
            "RD_PARCELTABLE" => "Draw",
            "RD_PARCELDELETE" => "Delete",
            _ => "Apply",
        }
    }
    fn refused(&self) -> &'static str {
        match self.command {
            "RD_PARCELTABLE" => "Not drawn",
            "RD_PARCELDELETE" => "Not deleted",
            _ => "Not applied",
        }
    }
    fn controls(&self, kept: &Kept) -> Vec<DialogControl> {
        let Some(site) = self.site.and_then(|i| self.sites.get(i)) else {
            return vec![kept.ch("site", "Site:", self.sites.iter().map(|s| format!("{} ({})", s.name, plural(s.parcels.len(), "parcel"))).collect(), 0)];
        };
        let parcels = Self::parcels(site);
        match self.command {
            "RD_PARCELTABLE" => vec![kept.ch("kind", "Table:", vec!["Areas".into(), "Lines".into(), "Curves".into()], 0)],
            "RD_PARCELDELETE" => {
                let mut what: Vec<String> = site.parcels.iter().zip(&parcels).map(|(_, l)| format!("Parcel {l}")).collect();
                what.push(format!("The whole site '{}'", site.name));
                vec![kept.ch("what", "Delete:", what, 0)]
            }
            _ => vec![
                kept.ch(
                    "what",
                    "Do:",
                    vec![
                        "Renumber the parcels".into(),
                        "Rename a parcel".into(),
                        "Set a parcel's use".into(),
                        "Merge two parcels".into(),
                        "Delete a segment (pick a point on it next)".into(),
                        "Move a segment's end (pick it, then where it goes)".into(),
                    ],
                    0,
                ),
                kept.ch("parcel", "Parcel:", parcels.clone(), 0),
                kept.ch("other", "Merge with:", parcels, 1),
                kept.tx("text", "New name, or use:", ""),
                kept.tx("start", "Renumber from:", "1"),
            ],
        }
    }
    fn take(&mut self, kept: &Kept) -> Result<Next, String> {
        let Some(site) = self.site.and_then(|i| self.sites.get(i)) else {
            self.site = Some(kept.choice("site", self.sites.len(), 0));
            return Ok(Next::Page);
        };
        let s = format!("SITE={}", token("Site", &site.name)?);
        let n = site.parcels.len();
        let line = match self.command {
            "RD_PARCELTABLE" => format!("RD_PARCELTABLE {} {s}", ["AREA", "LINE", "CURVE"][kept.choice("kind", 3, 0)]),
            "RD_PARCELDELETE" => match kept.choice("what", n + 1, 0) {
                i if i < n => format!("RD_PARCELDELETE PARCEL={} {s}", site.parcels[i].number),
                _ => format!("RD_PARCELDELETE {s} ALL"),
            },
            _ => {
                let parcel = || Self::number(site, kept.choice("parcel", n.max(1), 0));
                let text = kept.text("text", "");
                let what = kept.choice("what", 6, 0);
                if matches!(what, 1 | 2) && text.is_empty() {
                    return Err(format!("New name, or use: type the {}", if what == 1 { "new name" } else { "use" }));
                }
                match what {
                    0 => {
                        let start = positive("Renumber from", &kept.text("start", "1"))?;
                        if start.fract() != 0.0 {
                            return Err("Renumber from: a whole number".into());
                        }
                        format!("RD_PARCELEDIT {s} RENUMBER START={start}")
                    }
                    1 => format!("RD_PARCELEDIT {s} RENAME PARCEL={} NAME={}", parcel()?, token("New name", &text)?),
                    2 => format!("RD_PARCELEDIT {s} USE PARCEL={} USE={}", parcel()?, token("Use", &text)?),
                    3 => {
                        let (a, b) = (parcel()?, Self::number(site, kept.choice("other", n.max(1), 1))?);
                        if a == b {
                            return Err("Merge with: choose another parcel".into());
                        }
                        format!("RD_PARCELEDIT {s} MERGE PARCEL={a},{b}")
                    }
                    // The two edits that take a place in the drawing: the
                    // dialog owns the pick, then sends the typed line.
                    4 => return Ok(Next::Pick(PickThen::points("RD_PARCELEDIT", vec!["Pick a point on the segment to delete:"], move |pts| format!("RD_PARCELEDIT {s} DELSEG AT={},{}", pts[0][0], pts[0][1])))),
                    _ => {
                        return Ok(Next::Pick(PickThen::points("RD_PARCELEDIT", vec!["Pick the segment end to move:", "Pick where it goes:"], move |pts| {
                            format!("RD_PARCELEDIT {s} MOVE FROM={},{} TO={},{}", pts[0][0], pts[0][1], pts[1][0], pts[1][1])
                        })))
                    }
                }
            }
        };
        Ok(Next::Line(line))
    }
}

// ── Traverses ───────────────────────────────────────────────────────────

struct TraverseForm {
    command: &'static str,
    names: Vec<String>,
    /// Whether each traverse is adjusted: only then has it points to write.
    adjusted: Vec<bool>,
}

impl TraverseForm {
    /// The traverse the list opens on: for Traverse Points the first
    /// adjusted one.
    fn first(&self) -> usize {
        match self.command {
            "RD_TRAVPOINTS" => self.adjusted.iter().position(|a| *a).unwrap_or(0),
            _ => 0,
        }
    }
}

impl Form for TraverseForm {
    fn command(&self) -> &'static str {
        self.command
    }
    fn title(&self) -> String {
        if self.command == "RD_TRAVDELETE" { "Delete Traverse" } else { "Traverse Points" }.into()
    }
    fn intro(&self) -> String {
        match self.command {
            "RD_TRAVDELETE" => "Erases the traverse's drawing and moves its file to survey/deleted. The COGO points it wrote stay.".into(),
            _ => "Writes the traverse's stations and sideshots as COGO points.".into(),
        }
    }
    fn submit(&self) -> &'static str {
        if self.command == "RD_TRAVDELETE" { "Delete" } else { "Create" }
    }
    fn refused(&self) -> &'static str {
        if self.command == "RD_TRAVDELETE" { "Not deleted" } else { "Not created" }
    }
    fn controls(&self, kept: &Kept) -> Vec<DialogControl> {
        // Traverse Points opens on the first traverse it can write.
        let points = self.command == "RD_TRAVPOINTS";
        let rows = self.names.iter().zip(&self.adjusted).map(|(n, a)| if points && !a { format!("{n} (not adjusted yet)") } else { n.clone() }).collect();
        let mut out = vec![kept.ch("trav", "Traverse:", rows, self.first())];
        if self.command == "RD_TRAVPOINTS" {
            out.push(kept.tx("n", "First point number (blank: the next free one):", ""));
            out.push(kept.ch("what", "Points of:", vec!["Stations and sideshots".into(), "Stations".into(), "Sideshots".into()], 0));
        }
        out
    }
    fn take(&mut self, kept: &Kept) -> Result<Next, String> {
        let chosen = kept.choice("trav", self.names.len(), self.first());
        let name = &self.names[chosen];
        // Hunt 4 (E): said here; the line was refused after the dialog closed.
        if self.command == "RD_TRAVPOINTS" && !self.adjusted[chosen] {
            return Err(name_the_buttons(&format!("'{name}' is not adjusted yet, so it has no coordinates to write. Adjust it first with RD_TRAVADJUST")));
        }
        // The typed form reads `_` as a space, so a name with a real `_`
        // would name another traverse.
        if name.contains(['_', '=', '#']) || name.split_whitespace().collect::<Vec<_>>().join(" ") != *name {
            return Err(format!("Traverse '{name}': the typed line can't carry this name; type {} with it", self.command));
        }
        let mut line = format!("{} {}", self.command, name.replace(' ', "_"));
        if self.command == "RD_TRAVPOINTS" {
            let n = kept.text("n", "");
            if !n.is_empty() {
                let first = positive("First point number", &n)?;
                if first.fract() != 0.0 {
                    return Err("First point number: a whole number".into());
                }
                line.push_str(&format!(" N={first}"));
            }
            line.push_str(["", " WHAT=STATIONS", " WHAT=SIDESHOTS"][kept.choice("what", 3, 0)]);
        }
        Ok(Next::Line(line))
    }
}

// ── IDF curves ──────────────────────────────────────────────────────────

struct IdfForm {
    /// How many curves the project has.
    curves: usize,
}

impl Form for IdfForm {
    fn command(&self) -> &'static str {
        "RD_IDF"
    }
    fn title(&self) -> String {
        "IDF Curves".into()
    }
    fn intro(&self) -> String {
        format!(
            "Rainfall intensity curves for the rational method: i = A / (t + B)^C, in mm/h with t in minutes, one per return period. \
             The project has {}. The fields are read only when you add or change a curve.",
            plural(self.curves, "curve")
        )
    }
    fn submit(&self) -> &'static str {
        "Apply"
    }
    fn controls(&self, kept: &Kept) -> Vec<DialogControl> {
        // What the project most likely wants first: its curves when it has
        // some, the first one when it has none.
        let options = vec!["Add or change a curve".to_owned(), "List the curves".into(), "Write the example table".into()];
        vec![
            kept.ch("what", "Do:", options, usize::from(self.curves > 0)),
            kept.tx("rp", "Return period (years):", ""),
            kept.tx("a", "A:", ""),
            kept.tx("b", "B:", ""),
            kept.tx("c", "C:", ""),
        ]
    }
    fn take(&mut self, kept: &Kept) -> Result<Next, String> {
        Ok(Next::Line(match kept.choice("what", 3, usize::from(self.curves > 0)) {
            0 => format!(
                "RD_IDF SET RP={} A={} B={} C={}",
                positive("Return period", &kept.text("rp", ""))?,
                positive("A", &kept.text("a", ""))?,
                not_negative("B", &kept.text("b", ""))?,
                positive("C", &kept.text("c", ""))?
            ),
            1 => "RD_IDF LIST".into(),
            _ => "RD_IDF EXAMPLE".into(),
        }))
    }
}

#[cfg(test)]
#[path = "forms_tests.rs"]
mod tests;
