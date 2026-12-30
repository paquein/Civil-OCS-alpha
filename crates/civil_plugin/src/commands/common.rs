//! Helpers shared by the command files: argument parsing, project loading and the pick interactives.

use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Run `body` and print its error, if any, on the command line: with the
/// buttons named ([`name_the_buttons`]), a long list of names cut short
/// ([`cap_name_lists`]) and, where the typed line broke a name with spaces
/// in two, how to type it ([`spaced_name_hint`]).
pub(super) fn report(host: &mut dyn HostApi, body: impl FnOnce(&mut dyn HostApi) -> Result<(), String>) {
    if let Err(e) = body(host) {
        let args = RUNNING.with(|r| r.borrow().1.clone());
        let hint = spaced_name_hint(&args, &e).unwrap_or_default();
        // The hint is a sentence of its own: the refusal before it ends
        // (hunt 3: `… in project 'Campbell' If NAME= is a name …`).
        let stop = if !hint.is_empty() && !e.trim_end().ends_with(['.', '!', '?', ':']) { "." } else { "" };
        host.push_error(&format!("Civil-OCS: {}{stop}{hint}", cap_name_lists(&name_the_buttons(&e))));
    }
}

/// `n` things, in words: `1 alignment`, `24 alignments`, `1 entity`, `3
/// entities` (A19: the messages read `24 alignment(s)`). The engine's
/// count, so the plugin and the editor windows word a count the same way.
pub(super) use civil_engine::format::plural;

/// The word for `n` things where the count is not right before it, or
/// the verb that agrees with it: `one_or(n, "has", "have")`.
pub(super) fn one_or<'a, N: PartialEq + From<u8>>(n: N, single: &'a str, many: &'a str) -> &'a str {
    if n == N::from(1) {
        single
    } else {
        many
    }
}

/// How many names a refusal lists before it says how many more there are.
pub(crate) const NAMES_SHOWN: usize = 8;

/// A18: a refusal that lists what the project has (`No profile named 'X'
/// (profiles: …)`) printed all of it, 44 names on one line. A bracketed
/// list of more than [`NAMES_SHOWN`] names keeps the first eight and ends
/// `… and 36 more`. A list is the text of a pair of brackets, after its
/// `word:` lead if it has one, split at `, `; anything shorter, and text
/// outside brackets, is left as it is.
pub(crate) fn cap_name_lists(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        // The matching bracket: names may hold brackets of their own.
        let mut depth = 0usize;
        let close = rest[open..].char_indices().find_map(|(i, c)| match c {
            '(' => {
                depth += 1;
                None
            }
            ')' => {
                depth -= 1;
                (depth == 0).then_some(open + i)
            }
            _ => None,
        });
        let Some(close) = close else { break };
        let inner = &rest[open + 1..close];
        // `profiles: a, b`: the lead is one or a few plain words.
        let lead = inner.find(": ").filter(|i| inner[..*i].chars().all(|c| c.is_ascii_alphabetic() || c == ' ')).map_or(0, |i| i + 2);
        let names: Vec<&str> = inner[lead..].split(", ").collect();
        out.push_str(&rest[..=open]);
        if names.len() > NAMES_SHOWN {
            out.push_str(&inner[..lead]);
            out.push_str(&names[..NAMES_SHOWN].join(", "));
            out.push_str(&format!(" \u{2026} and {} more", names.len() - NAMES_SHOWN));
        } else {
            out.push_str(inner);
        }
        out.push(')');
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// A18: `RD_CORRIDOR 11th Avenue PROFILE=Design CL …` answered `No
/// alignment named '11th Avenue CL'`: the words after a `KEY=` value
/// joined the name, and nothing said why. When the refusal `error` quotes
/// the line's leftover words and one of them follows a `KEY=value`, the
/// refusal adds how to type a name with spaces: in quotes
/// (`PROFILE="Design CL"`, which [`split_args`] reads) or with `_`.
/// `None` for any other refusal.
pub(crate) fn spaced_name_hint(args: &str, error: &str) -> Option<String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    let is_opt = |t: &str| t.split_once('=').is_some_and(|(k, v)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic()) && !v.is_empty() && !v.starts_with('"'));
    let bare = |t: &str| !t.contains('=') && !t.starts_with('#');
    let i = (1..tokens.len()).find(|i| is_opt(tokens[i - 1]) && bare(tokens[*i]))?;
    let (_, _, name) = split_args(args);
    if name.is_empty() || !error.contains(&format!("'{name}'")) {
        return None;
    }
    let (key, first) = tokens[i - 1].split_once('=')?;
    let words: Vec<&str> = std::iter::once(first).chain(tokens[i..].iter().copied().take_while(|t| bare(t))).collect();
    let key = key.to_ascii_uppercase();
    Some(format!(" If {key}= is a name with spaces, put it in quotes or use _: {key}=\"{}\" or {key}={}.", words.join(" "), words.join("_")))
}

/// Hunt (pattern 5, a name the user must remember): a refusal that sends
/// the user to another command names its button, not the command to type.
/// `Make one with RD_SURFCREATE.` reads `Make one with Survey & Ground ›
/// Surfaces › New Surface › Create Surface.` Some two hundred refusals
/// named a command; this is the one place they all pass.
///
/// The rule (which names stand for the tool, and the brackets after a
/// typed key that stay) is the engine's
/// ([`civil_engine::button_names::name_the_buttons`]), shared with the
/// editor windows; the paths are the ribbon's.
pub(crate) fn name_the_buttons(text: &str) -> String {
    civil_engine::button_names::name_the_buttons(text, &|name| civil_ribbon::place_of_line(name).map(|place| place.full_path()))
}

/// [`name_the_buttons`] for a result line (what a command says it did, a
/// note, a warning), by the engine's wider rule
/// ([`civil_engine::button_names::say_the_buttons`]): a command with the
/// words of one of its own buttons (`RD_RESTORE LAST`) or followed by
/// prose (`RD_ALIGNDRAW draws them again`) reads as that button's path.
/// `result_lines_name_buttons` (the hunt test) reads every result line in
/// the sources against it.
pub(crate) fn say_the_buttons(text: &str) -> String {
    civil_engine::button_names::say_the_buttons(text, &|line| civil_ribbon::place_of_line(line).map(|place| place.full_path()))
}

#[cfg(test)]
pub(crate) use civil_engine::button_names::after_a_key;

/// Commands with no ribbon button on purpose: their old Edit buttons now
/// open the alignment editor window (user's overnight default, #1164),
/// `RD_PANELS` is typed only since the ribbon got one button per panel
/// (#1325), and the two apply commands are typed only: the table dialogs
/// (`RD_SUPEREDIT`, `RD_PROFEDIT`) dispatch them on OK (#2239). With the
/// ribbon's own commands they are every command the plugin runs
/// (`every_button_runs_a_command_and_every_command_has_a_button`).
pub(crate) const TYPED_ONLY: [&str; 8] = [
    // Rebuilds every surface; the ribbon's Rebuild Surfaces runs
    // `RD_REBUILD SURFACES`, only the out of date (as the panel).
    "RD_SURFREBUILD",
    "RD_ALIGNEDIT",
    // F1.2: the Add/Split dialogs and grips (F1.4+) dispatch it; they get the buttons.
    "RD_CORRREGION",
    "RD_IMAGERYKEY",
    "RD_ALIGNELEMENTS",
    "RD_PANELS",
    "RD_SUPERAPPLY",
    "RD_PROFAPPLY",
];

/// The commands that run with no project open, so a press of their button
/// is never turned into the Project dialog ([`project_door`]). Each works
/// on the drawing, the session or the user's own settings, not on a
/// project: the Project dialog itself, the two panels (and the typed
/// command for both), the selection mode and its command, the grip
/// settings, the imagery key, the Assembly Composer (its library is the
/// user's) and the smoke-test line.
pub(crate) const NO_PROJECT_OK: [&str; 11] = [
    "RD_PROJECT",
    "RD_PANELCIVIL",
    "RD_PANELPROPS",
    "RD_PANELS",
    "RD_SELECTOBJECT",
    "RD_SELECTCIVIL",
    "RD_GRIPSTYLE",
    "RD_CORRGRIPS",
    "RD_IMAGERYKEY",
    "RD_COMPOSER",
    "RD_HELLO",
];

/// No project: a door, not a refusal (workflow pass A2.1). A command run
/// as its button runs it (bare, or the exact line of a ribbon or panel
/// button such as `RD_SECTIONWINDOW PICK`) with no project open opens the
/// Project dialog instead of refusing, and before any pick of its own (A3:
/// `RD_CORRIDOR` asked for an alignment first). `verb` is in upper case.
/// True when the dialog was opened: the command itself does not run.
///
/// It does not carry on after the dialog (user's default U5): the command's
/// next step may be a pick, and the host starts no pick from a dialog's OK.
/// The opened message names the button to press again.
///
/// A line with typed arguments is left to the command, which refuses with
/// [`project::no_project_message`]; so is a drawing whose project link is
/// broken, whose message says what to restore.
pub(crate) fn project_door(host: &mut dyn HostApi, verb: &str, args: &str) -> bool {
    // The host offers its plugins every command, its own too: those, and
    // the commands that need no project, are answered before anything is read.
    if !verb.starts_with("RD_") || NO_PROJECT_OK.contains(&verb) {
        return false;
    }
    // The project is asked for last (one read of the drawing's link from
    // the host): a line that is no press, such as the `#handle` line after
    // a pick or each click of a loop, costs a project that is open nothing.
    let Some(line) = pressed_line(verb, args) else { return false };
    if !project::none_open(host) {
        return false;
    }
    super::project_io::open_project_dialog(host, Some(line));
    true
}

/// The command line `verb args` (`verb` in upper case) when it is one of
/// our commands run as a button runs it: bare, or the exact line of a
/// ribbon or panel button (`RD_SECTIONWINDOW PICK`). `None` for a line
/// with typed arguments, and for the `#handle` line after a pick.
fn pressed_line(verb: &str, args: &str) -> Option<String> {
    let line = if args.is_empty() { verb.to_string() } else { format!("{verb} {args}") };
    let ours = civil_ribbon::place_of(verb).is_some() || TYPED_ONLY.contains(&verb);
    let pressed = args.is_empty() || civil_ribbon::place_of_line(&line).is_some() || crate::panels::is_button_line(&line);
    (ours && pressed).then_some(line)
}

thread_local! {
    /// The command line being run, as the dispatcher got it: `(verb in
    /// upper case, arguments as sent)`. [`needs`] reads it to know whether
    /// a button was pressed.
    static RUNNING: std::cell::RefCell<(String, String)> = const { std::cell::RefCell::new((String::new(), String::new())) };
}

/// Set by the dispatcher before each command line runs (see [`needs`]).
pub(crate) fn set_running(verb: &str, args: &str) {
    RUNNING.with(|r| *r.borrow_mut() = (verb.to_string(), args.to_string()));
}

thread_local! {
    /// The alignment that was selected when a [`needs`] dialog opened, kept
    /// for the prerequisite its button runs: `(command, alignment)`.
    static CARRIED: std::cell::RefCell<Option<(String, String)>> = const { std::cell::RefCell::new(None) };
}

/// The host runs a dialog's dispatched line from an empty selection
/// (`handle_script`: "a plugin command's script starts from an empty
/// selection"), so the prerequisite's dialog would open on the first
/// alignment, not on the selected road the refusal was about (A4: Edit
/// Corridor on `Side Road`, then **Create Corridor…**). Called by the
/// dispatcher for every line: the alignment carried by the button is
/// given to the bare prerequisite that follows it, once, when nothing is
/// selected; any other line forgets it.
pub(crate) fn carry_selection(verb: &str, args: &str) {
    let Some((command, alignment)) = CARRIED.with(|c| c.borrow_mut().take()) else { return };
    if command != verb || !args.is_empty() {
        return;
    }
    let mut selection = super::dialog_rules::selection();
    if selection.alignment.is_none() {
        selection.alignment = Some(alignment);
        super::dialog_rules::set_selection(selection);
    }
}

/// Remember the road (B10b). With no alignment selected (and none carried
/// by a refusal's button), the project's working alignment stands in for
/// one: the command's first dialog opens with every alignment-bound
/// dropdown on it, exactly as for a selected alignment. It is no pick: a
/// pick step still asks, and a delete dialog ticks nothing for it (both
/// read `Selection::alignment_pick`, which stays empty). Called by the
/// dispatcher for every line, after [`carry_selection`].
pub(crate) fn working_selection() {
    let mut selection = super::dialog_rules::selection();
    if selection.alignment.is_some() {
        return;
    }
    if let Some(working) = selection.project.as_ref().and_then(|p| p.working_alignment()) {
        selection.alignment = Some(working);
        super::dialog_rules::set_selection(selection);
    }
}

/// The commands that are never about an alignment, by the word after
/// their `RD_` (a surface's, a point group's, a project's or a panel
/// table's name is no alignment): [`note_working`] leaves them alone.
const NOT_ABOUT_AN_ALIGNMENT: [&str; 4] = ["SURF", "POINT", "PANEL", "PROJECT"];

/// The alignment a command line acts on, as the commands read their
/// lines: a `#handle` pick of one, `ALIGN=`/`ALIGNMENT=`, or the name the
/// line carries as its words (whole, else its leading words: `Side Road
/// Design`). `None` for a bare line and for one that names none.
fn acted_on(host: &dyn HostApi, p: &Project, args: &str) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let (opts, hex, rest) = split_args(args);
    if let Some(name) = hex.and_then(|h| picked_alignment(host, &h).ok()) {
        return Some(name);
    }
    // Read once: the names as the typed line spells them (`_` for a space).
    let names: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
    let stored = |typed: &str| if typed.is_empty() { None } else { civil_engine::names::find_named(&names, typed).map(|i| names[i].clone()) };
    if let Some(name) = opts.iter().filter(|(k, _)| k == "ALIGN" || k == "ALIGNMENT").find_map(|(_, v)| stored(v)) {
        return Some(name);
    }
    let words: Vec<&str> = rest.split(' ').filter(|w| !w.is_empty()).collect();
    // A name is a few words; a long line (a list of numbers) names none.
    (1..=words.len().min(6)).rev().find_map(|n| stored(&words[..n].join(" ")))
}

/// Remember the road (B10b): write down the alignment this command acts
/// on as the project's working alignment (`working.json` in the project
/// folder), for the dialogs of the commands that follow. That is the
/// alignment its line names ([`acted_on`]), else the one alignment
/// selected in the drawing when it starts (a window command opens on it
/// with no line of its own). Called by the dispatcher for every line; a
/// dialog's answer is noted where it is taken (`dialog_rules::Polished`),
/// an editor window's Save by the history watcher.
pub(crate) fn note_working(host: &dyn HostApi, verb: &str, args: &str) {
    // Ours only: the host offers its own commands to the plugin first.
    let Some(word) = verb.strip_prefix("RD_") else { return };
    if NOT_ABOUT_AN_ALIGNMENT.iter().any(|v| word.starts_with(v)) {
        return;
    }
    let selection = super::dialog_rules::selection();
    let Some(p) = &selection.project else { return };
    // `alignment_pick`: a real selection of one alignment, not the road of
    // a selected corridor and not the working alignment standing in.
    let selected = || selection.alignment_pick.and(selection.alignment.clone());
    if let Some(name) = acted_on(host, p, args).or_else(selected) {
        p.set_working_alignment(&name);
    }
}

/// The prerequisite commands that open a dialog when run bare, whatever
/// the project holds and whatever is selected; with nothing to work on
/// they refuse in their turn, through [`needs`]. Only these get the button
/// in the refusal: the host starts no pick from a dialog's OK, so a
/// prerequisite that asks for a pick first (or opens a window, as Edit
/// Profile does) is named by its ribbon path only. The test
/// `the_needs_button_never_leads_to_a_pick` runs each one.
pub(crate) const NEEDS_BUTTON: [&str; 6] = ["RD_POINTIMPORT", "RD_SURFCREATE", "RD_ALIGNLAYOUT", "RD_CORRIDOR", "RD_SAMPLELINES", "RD_VIEWFRAMES"];

/// The one wording of a missing prerequisite (workflow pass, batch 4):
/// `<What> first: <tab> › <group> › <button>.`, the path read from the
/// ribbon (rule 5: never a name to type when a button exists). `what`
/// says what to do in the imperative, capitalised, with no full stop
/// (`Create an alignment`); `prerequisite` is the command whose button
/// does it.
pub(super) fn needs_line(prerequisite: &str, what: &str) -> String {
    format!("{what} first: {}.", ribbon_path(prerequisite))
}

/// Missing prerequisite: one refusal, with the button (A2.2). A command
/// calls this at its start, before any dialog or pick of its own, when the
/// project lacks what it works on, and returns what it gets.
///
/// - Run as a button runs it, and `prerequisite` opens a dialog itself
///   ([`NEEDS_BUTTON`]): a two-button dialog under the pressed button's
///   name, the line ([`needs_line`]) and **<Button label>…** / Cancel. The
///   button dispatches the bare prerequisite, whose own dialog follows
///   (a dialog after a dialog is what the host allows; a pick is not).
///   Comes back `Ok`: the command ends with nothing more said.
/// - Otherwise the line only, as the `Err` the command reports.
pub(super) fn needs(host: &mut dyn HostApi, prerequisite: &'static str, what: &str) -> Result<(), String> {
    let text = needs_line(prerequisite, what);
    let (verb, args) = RUNNING.with(|r| r.borrow().clone());
    let button = NEEDS_BUTTON.contains(&prerequisite).then(|| civil_ribbon::place_of(prerequisite)).flatten();
    match (button, pressed_line(&verb, &args)) {
        (Some(button), Some(pressed)) => {
            let title = civil_ribbon::place_of_line(&pressed).map_or(button.label, |p| p.label).to_string();
            host.start_interactive(crate::commands::polished(Box::new(NeedsDialog { title, text, prerequisite, label: format!("{}…", button.label), alignment: super::dialog_rules::selection().alignment, closed: false })));
            Ok(())
        }
        _ => Err(text),
    }
}

/// What a command of the road job works on, and so what a project may
/// still lack when its button is pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    Points,
    Surface,
    Alignment,
    DesignProfile,
    Corridor,
    SampleLines,
    ViewFrames,
}

impl Need {
    /// The command whose button makes it, and what that is called in the
    /// refusal ([`needs_line`]). The design profile names the step of
    /// HELP's workflow (B19): Edit Profile, whose canvas has the **New
    /// design profile…** button.
    pub(crate) fn ask(self) -> (&'static str, &'static str) {
        match self {
            Need::Points => ("RD_POINTIMPORT", "Import points"),
            Need::Surface => ("RD_SURFCREATE", "Create a surface"),
            Need::Alignment => ("RD_ALIGNLAYOUT", "Create an alignment"),
            Need::DesignProfile => ("RD_PROFWINDOW", "Create a design profile"),
            Need::Corridor => ("RD_CORRIDOR", "Create a corridor"),
            Need::SampleLines => ("RD_SAMPLELINES", "Create a sample line group"),
            Need::ViewFrames => ("RD_VIEWFRAMES", "Create view frames"),
        }
    }

    /// What must be there before this one can be made: a project with no
    /// corridor and no alignment is told about the alignment.
    fn before(self) -> &'static [Need] {
        match self {
            Need::Points | Need::Surface | Need::Alignment => &[],
            Need::DesignProfile | Need::SampleLines | Need::ViewFrames => &[Need::Alignment],
            Need::Corridor => &[Need::Alignment, Need::DesignProfile],
        }
    }

    /// Whether project `p` has none of it.
    pub(crate) fn missing(self, p: &Project) -> bool {
        let names = || p.alignments().into_iter().filter_map(|d| d.name);
        match self {
            // A points file that cannot be read is not "no points": the
            // command says what is wrong with it.
            Need::Points => p.points().is_ok_and(|s| s.points.is_empty()),
            Need::Surface => p.surfaces().is_empty(),
            Need::Alignment => p.alignments().is_empty(),
            Need::DesignProfile => !names().any(|n| p.profiles(&n).iter().any(|q| q.source == civil_engine::profile::Source::Layout)),
            Need::Corridor => p.corridors().is_empty(),
            Need::SampleLines => !names().any(|n| !p.sample_groups(&n).is_empty()),
            Need::ViewFrames => p.view_frame_groups().is_empty(),
        }
    }

    /// The refusal's line ([`needs_line`]).
    pub(super) fn line(self) -> String {
        let (prerequisite, what) = self.ask();
        needs_line(prerequisite, what)
    }
}

/// The road job's commands (HELP's *Typical workflow*, and the tools B2
/// names beside it) and what each works on, in the order of the work. A
/// press of one of them in a project that has none of it is refused by
/// [`needs_door`] before the command starts.
pub(crate) const ROAD_NEEDS: [(&str, &[Need]); 31] = [
    ("RD_SURFCREATE", &[Need::Points]),
    ("RD_SURFBOUNDARY", &[Need::Surface]),
    ("RD_SURFSTYLE", &[Need::Surface]),
    ("RD_ALIGNWINDOW", &[Need::Alignment]),
    ("RD_PIINSERT", &[Need::Alignment]),
    ("RD_PIDELETE", &[Need::Alignment]),
    ("RD_PIMOVE", &[Need::Alignment]),
    ("RD_PICURVE", &[Need::Alignment]),
    ("RD_ALIGNSPEED", &[Need::Alignment]),
    ("RD_ALIGNCHECK", &[Need::Alignment]),
    ("RD_PROFILESURF", &[Need::Surface, Need::Alignment]),
    ("RD_PROFILEVIEW", &[Need::Alignment]),
    ("RD_PROFWINDOW", &[Need::Alignment]),
    // Its dialog is also the only button that sets the project's maximum
    // grade (**None: only save the setting**), which Design Profile reads
    // before there is a design profile: it needs the alignment only.
    ("RD_PROFCHECK", &[Need::Alignment]),
    ("RD_SUPERELEV", &[Need::Alignment]),
    ("RD_SUPERWINDOW", &[Need::Alignment]),
    ("RD_SUPEREDIT", &[Need::Alignment]),
    ("RD_SUPERVIEW", &[Need::Alignment]),
    ("RD_CORRIDOR", &[Need::DesignProfile]),
    ("RD_CORREDIT", &[Need::Corridor]),
    ("RD_CORRADDREGION", &[Need::Corridor]),
    ("RD_CORRSPLIT", &[Need::Corridor]),
    ("RD_SECTIONWINDOW", &[Need::Alignment]),
    ("RD_CORRIDORSURF", &[Need::Corridor]),
    ("RD_SAMPLELINES", &[Need::Alignment]),
    ("RD_SECTIONVIEWS", &[Need::SampleLines]),
    ("RD_SLEDIT", &[Need::SampleLines]),
    ("RD_VOLUMES", &[Need::Surface, Need::Corridor, Need::SampleLines]),
    ("RD_QUANTITIES", &[Need::Corridor, Need::SampleLines]),
    ("RD_VOLUMETABLE", &[Need::Surface, Need::Corridor, Need::SampleLines]),
    ("RD_MASSHAUL", &[Need::Surface, Need::Corridor, Need::SampleLines]),
];

/// The two road-job commands that sit at the end of the list above (kept
/// apart so the table reads in workflow order to the sheets).
pub(crate) const SHEET_NEEDS: [(&str, &[Need]); 3] = [("RD_SECTIONREPORT", &[Need::SampleLines]), ("RD_VIEWFRAMES", &[Need::Alignment]), ("RD_SHEETS", &[Need::ViewFrames])];

/// What command `verb` (upper case) needs, if it is one of the road job's.
pub(crate) fn road_needs(verb: &str) -> Option<&'static [Need]> {
    ROAD_NEEDS.iter().chain(&SHEET_NEEDS).find(|(c, _)| *c == verb).map(|(_, n)| *n)
}

/// Missing prerequisite, checked at command start (workflow pass, batch
/// 4): a road-job command run as a button runs it, in a project that has
/// nothing for it to work on, is refused here, before its own dialog or
/// pick (B2: forms and `Select an alignment:` prompts on a job that
/// cannot be done). The first lack in the order of the work is the one
/// said, and what that one needs itself comes before it. True when the
/// command was refused: it does not run.
///
/// A line with typed arguments is left to the command, which names the
/// same button where it refuses. So is a project that cannot be read.
pub(crate) fn needs_door(host: &mut dyn HostApi, verb: &str, args: &str) -> bool {
    let Some(list) = road_needs(verb) else { return false };
    if pressed_line(verb, args).is_none() {
        return false;
    }
    // Delete View Frames (the ribbon's `RD_VIEWFRAMES DELETE`) works on the
    // groups that are there, not on an alignment: left to the command.
    if verb == "RD_VIEWFRAMES" && !args.is_empty() {
        return false;
    }
    let Ok(p) = project::current(host) else { return false };
    let Some(lack) = list.iter().find(|n| n.missing(&p)) else { return false };
    let lack = lack.before().iter().find(|n| n.missing(&p)).unwrap_or(lack);
    let (prerequisite, what) = lack.ask();
    report(host, |host| needs(host, prerequisite, what));
    true
}

/// [`needs_line`] for one alignment that has no sample line group, in a
/// project where another has.
pub(super) fn sample_lines_first(alignment: &str) -> String {
    needs_line("RD_SAMPLELINES", &format!("Create a sample line group for '{alignment}'"))
}

/// [`needs_line`] for one alignment that has no design profile.
pub(super) fn design_profile_first(alignment: &str) -> String {
    needs_line("RD_PROFWINDOW", &format!("Create a design profile for '{alignment}'"))
}

/// [`needs_line`] for one alignment that has no corridor.
pub(super) fn corridor_first(alignment: &str) -> String {
    needs_line("RD_CORRIDOR", &format!("Create a corridor for '{alignment}'"))
}

/// The two-button dialog of [`needs`].
struct NeedsDialog {
    title: String,
    text: String,
    prerequisite: &'static str,
    /// The prerequisite's button label, with `…`: it opens a dialog.
    label: String,
    /// The alignment selected at the press ([`carry_selection`]).
    alignment: Option<String>,
    closed: bool,
}

impl InteractiveCommand for NeedsDialog {
    fn prompt(&self) -> String {
        self.text.clone()
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter that reaches the command while the dialog is open keeps it;
    /// once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| DialogDef::new(self.title.as_str()).width(420.0).with_control(DialogControl::InfoText { text: self.text.clone(), align_h: None }).submit_label(self.label.as_str()))
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        self.closed = true;
        match response {
            DialogResponse::Submitted(_) => {
                CARRIED.with(|c| *c.borrow_mut() = self.alignment.take().map(|a| (self.prerequisite.to_string(), a)));
                CommandStep::Dispatch(self.prerequisite.to_string())
            }
            _ => CommandStep::Done,
        }
    }
}

/// How the message after the Project dialog names what was pressed
/// (`pressed`, a command line): `Press <tab> › <group> › <button> again.`
/// for a ribbon button, read from the ribbon (rule 5: never a name to type
/// when a button exists); a panel button that the ribbon does not have is
/// `the button`; only a command with no button at all is named to run.
pub(super) fn press_again(pressed: &str) -> String {
    match civil_ribbon::place_of_line(pressed) {
        Some(place) => format!("Press {} again.", place.full_path()),
        None if crate::panels::is_button_line(pressed) => "Press the button again.".to_string(),
        None => format!("Run {pressed} again."),
    }
}

/// The lines every command that saves an alignment prints for the
/// existing-ground profiles the save re-sampled, or left as they were.
pub(super) fn report_resampled(host: &mut dyn HostApi, applied: &civil_engine::save_review::SaveApplied) {
    if !applied.resampled.is_empty() {
        host.push_output(&format!("  Re-sampled {}.", plural(applied.resampled.len(), "existing-ground profile")));
    }
    for s in &applied.skipped {
        host.push_output(&format!("  warning: profile '{}' not re-sampled: {}", s.name, s.reason));
    }
}

/// Warn that the design profiles the save leaves alone are not moved with
/// the alignment (`why` says what the command did to it).
pub(super) fn warn_design_profiles_kept(host: &mut dyn HostApi, review: &civil_engine::save_review::SaveReview, why: &str) {
    for q in &review.design_profiles {
        host.push_output(&format!("  warning: design profile '{}' on '{}' kept as it is: {why}.", q.name, q.alignment));
    }
}

/// `x,y` (drawing coordinates) as a plan point.
/// The undo list's label in plain words: what was done, then to what
/// (ux-interaction D2): `Move PI – Main Road`. An empty object leaves the
/// verb alone.
pub(crate) fn undo_label(verb: &str, object: &str) -> String {
    match object.trim() {
        "" => verb.to_owned(),
        o => format!("{verb} \u{2013} {o}"),
    }
}

/// The one name of a command that has a ribbon button, as the button
/// says it (workflow pass A6: one name per thing): its label without the
/// `…`, and for a label that only reads inside its menu ([`NAMED_IN_MENU`])
/// `<menu>: <label>`, as that command's dialog is titled. The command's
/// first prompt and its undo label both read it. `None` for a command with
/// no button.
pub(crate) fn command_name(cmd: &str) -> Option<String> {
    let place = civil_ribbon::place_of(cmd)?;
    let label = place.label.trim_end_matches('\u{2026}');
    Some(match &place.menu {
        Some(menu) if NAMED_IN_MENU.contains(&cmd) => format!("{menu}: {label}"),
        _ => label.to_string(),
    })
}

/// Commands whose label only reads inside its menu (`New Points › From
/// Corridor`): named `New Points: From Corridor`, as their dialogs are
/// titled.
const NAMED_IN_MENU: &[&str] = &[
    "RD_ALIGNDEFINE",
    "RD_ALIGNFROMCORR",
    "RD_ALIGNLAYOUT",
    "RD_LAYOUTALIGN",
    "RD_POINTADD",
    "RD_POINTALIGN",
    "RD_POINTCORRIDOR",
    "RD_POINTINT",
    "RD_POINTSLOPE",
    "RD_POINTSURF",
    "RD_PROFIMPORT",
    "RD_SURFADDGROUP",
    "RD_SURFADDOBJ",
    "RD_SURFBOUNDARY",
    "RD_SURFBREAK",
    "RD_SURFCONTOUR",
    "RD_SURFDEM",
];

/// The first prompt of a command, named as its button names it: `RD_X
/// <name>:` over a dialog (the dialog says the rest), `RD_X  <name> –
/// <what to do>:` before a pick. `prompt` is the command's own prompt, read
/// for the command it starts with; `pressed` is the running line's verb and
/// its own button's name, when it has one (`RD_SECTIONWINDOW PICK`). A
/// prompt that starts with no command of ours, or with one that has no
/// button, is left as it is.
pub(crate) fn first_prompt(prompt: &str, dialog: bool, pressed: Option<&(String, String)>) -> String {
    if !prompt.starts_with("RD_") {
        return prompt.to_string();
    }
    let end = prompt.find(|c: char| c.is_whitespace() || c == ':').unwrap_or(prompt.len());
    let cmd = &prompt[..end];
    let name = match pressed {
        Some((verb, name)) if verb == cmd => Some(name.clone()),
        _ => command_name(cmd),
    };
    let Some(name) = name else { return prompt.to_string() };
    let rest = prompt[end..].trim_start_matches(':').trim();
    if dialog || rest.is_empty() {
        format!("{cmd}  {name}:")
    } else if rest.get(..name.len()).is_some_and(|head| head.eq_ignore_ascii_case(&name)) {
        format!("{cmd}  {name}{}", &rest[name.len()..])
    } else {
        format!("{cmd}  {name} \u{2013} {rest}")
    }
}

/// The running line's verb and the name of the button that runs exactly
/// that line, for [`first_prompt`]: a bare command's [`command_name`], and
/// the own label of a button whose line carries arguments.
pub(crate) fn pressed_name() -> Option<(String, String)> {
    let (verb, args) = RUNNING.with(|r| r.borrow().clone());
    let name = if args.is_empty() {
        command_name(&verb)?
    } else {
        civil_ribbon::place_of_line(&format!("{verb} {args}"))?.label.trim_end_matches('\u{2026}').to_string()
    };
    Some((verb, name))
}

/// The label of a point command's save in the version history: `Points:
/// <the running command's button>` (`Points: Import Points`, `Points:
/// Description Keys`), so the Restore list reads as the ribbon does.
/// `Points` alone when the line run has no button.
pub(crate) fn point_save_label() -> String {
    let verb = RUNNING.with(|r| r.borrow().0.clone());
    match command_name(&verb) {
        Some(name) => format!("Points: {name}"),
        None => "Points".to_string(),
    }
}

/// The label of a command's save in the version history when the command
/// names none itself (see `civil_engine::history::command`): the running
/// command as its button names it, the words its undo step reads
/// ([`undo_cmd`]). A save the command makes itself keeps its own label
/// (the point commands' is [`point_save_label`]).
pub(crate) fn command_save_label() -> String {
    let verb = RUNNING.with(|r| r.borrow().0.clone());
    let label = undo_cmd(&verb);
    // A typed-only command with no words of its own: never a command name
    // in the Restore list.
    if label.is_empty() || label == verb {
        return "Command".to_string();
    }
    label
}

/// A command's undo label. A command with a ribbon button is named as the
/// button names it ([`command_name`]), so the undo list, the prompt and the
/// button say one thing; the commands with no button of their own name
/// take their plain words from [`UNDO_WORDS`]. Every `push_undo` and
/// `begin_undo_group` goes through here, so the undo list never shows a
/// command name. A label that is not a command (already plain words)
/// passes through.
pub(crate) fn undo_cmd(cmd: &str) -> String {
    match UNDO_WORDS.binary_search_by(|(c, _)| c.cmp(&cmd)) {
        Ok(i) => UNDO_WORDS[i].1.to_owned(),
        Err(_) if cmd.starts_with("RD_RPT") => "Draw report table".to_owned(),
        Err(_) if cmd.starts_with("RD_") && !cmd.contains(' ') => command_name(cmd).unwrap_or_else(|| cmd.to_owned()),
        Err(_) => cmd.to_owned(),
    }
}

/// The report buttons all open the one picker, **All Reports**: what their
/// undo step takes back is the table it drew.
#[cfg(test)]
pub(crate) const REPORT_PICKER: [&str; 2] = ["RD_REPORTRUN", "RD_REPORTS"];

/// Undo words of the commands that have no button of their own name,
/// sorted by name (binary search): the typed-only commands, a button's
/// line with arguments, and the two buttons of the report picker.
pub(crate) const UNDO_WORDS: &[(&str, &str)] = &[
    ("RD_ALIGNEDIT", "Edit alignment PI table"),
    ("RD_ALIGNELEMENTS", "Edit alignment elements"),
    ("RD_CORRREGION", "Edit corridor regions"),
    ("RD_HELLO", "Hello"),
    ("RD_IMAGERY DEL", "Remove imagery"),
    ("RD_PROFAPPLY", "Edit profile PVI table"),
    ("RD_REPORTRUN", "Draw report table"),
    ("RD_REPORTS", "Draw report table"),
    ("RD_SUPERAPPLY", "Edit superelevation"),
    ("RD_SURFREBUILD", "Rebuild surface"),
];

#[cfg(test)]
mod undo_label_tests {
    use super::*;

    #[test]
    fn undo_labels_are_plain_words() {
        assert!(UNDO_WORDS.windows(2).all(|w| w[0].0 < w[1].0), "sorted, no command twice");
        for (cmd, label) in UNDO_WORDS {
            assert!(!label.contains("RD_") && label.chars().next().is_some_and(char::is_uppercase), "{cmd}: {label}");
        }
        assert_eq!(undo_cmd(&["RD_", "CORRREGION"].concat()), "Edit corridor regions");
        assert_eq!(undo_cmd("RD_RPTCURVES"), "Draw report table");
        assert_eq!(undo_cmd("Move PI"), "Move PI", "plain words pass through");
        assert_eq!(undo_label("Move PI", "Main Road"), "Move PI \u{2013} Main Road");
        assert_eq!(undo_label("Rebuild Out of Date", " "), "Rebuild Out of Date");
    }

    /// No call site hands the host a bare command name.
    #[test]
    fn every_undo_site_goes_through_the_helper() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![];
        let mut dirs = vec![src];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                match e.path() {
                    p if p.is_dir() => dirs.push(p),
                    p if p.extension().is_some_and(|x| x == "rs") => files.push(p),
                    _ => {}
                }
            }
        }
        let (push, group) = (["host.push_", "undo("].concat(), ["host.begin_undo_", "group("].concat());
        for f in files {
            for (n, line) in std::fs::read_to_string(&f).unwrap().lines().enumerate() {
                for call in [&push, &group] {
                    if let Some(at) = line.find(call.as_str()) {
                        let arg = &line[at + call.len()..];
                        assert!(arg.starts_with("&undo") || arg.starts_with("&crate::commands::undo_"), "{}:{}: {line}", f.display(), n + 1);
                    }
                }
            }
        }
    }
}

/// `base`, or `base 2`, `base 3`… : the first that no name in `taken` has
/// (case ignored), so a suggested name never lands on an existing object.
/// User, 2026-11-25: every dialog that needs a name opens with a real one.
pub(super) fn unique_name<S: AsRef<str>>(base: &str, taken: &[S]) -> String {
    let used = |name: &str| taken.iter().any(|t| t.as_ref().trim().eq_ignore_ascii_case(name));
    let base = base.trim();
    if !used(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|name| !used(name)).unwrap_or_else(|| base.to_string())
}

/// `<base> 1`, `<base> 2`… : the first that no name in `taken` has, for
/// objects named by number (Alignment 3, Cul-de-sac 2).
pub(super) fn numbered_name<S: AsRef<str>>(base: &str, taken: &[S]) -> String {
    let used = |name: &str| taken.iter().any(|t| t.as_ref().trim().eq_ignore_ascii_case(name));
    (1..).map(|n| format!("{base} {n}")).find(|name| !used(name)).unwrap_or_else(|| base.to_string())
}

#[cfg(test)]
mod name_tests {
    use super::unique_name;

    #[test]
    fn a_suggested_name_is_free_and_follows_the_choices_until_typed_over() {
        let none: [&str; 0] = [];
        assert_eq!(unique_name("Main Road Corridor", &none), "Main Road Corridor");
        assert_eq!(unique_name("Main Road Corridor", &["main road corridor"]), "Main Road Corridor 2");
        assert_eq!(unique_name("EG", &["EG", "EG 2", "eg 3"]), "EG 4");
        assert_eq!(unique_name(" Lot ", &["Lot 2"]), "Lot", "the base itself is free");
        assert_eq!(super::numbered_name("Alignment", &none), "Alignment 1");
        assert_eq!(super::numbered_name("Alignment", &["alignment 1", "Alignment 3"]), "Alignment 2", "the lowest free number");
    }
}

/// The closing line of a creator: the step that usually follows (ux-findability
/// B6). A detail line under the headline. A step of the road job says it
/// through [`next_in_job`], which reads the workflow table; anything else
/// names a button through [`ribbon_path`], never by a typed-out path: the
/// ribbon moves, and `next_lines_name_real_buttons` reads the call sites.
pub(super) fn next_step(host: &mut dyn HostApi, next: &str) {
    if !NEXT_HELD.with(|h| h.get()) {
        host.push_output(&format!("  Next: {next}."));
    }
}

thread_local! {
    /// A command that runs several others as its parts (`RD_PROJECT
    /// DRAW=`) holds their `Next:` lines back: five steps each naming what
    /// follows it would say nothing.
    static NEXT_HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `body` with every `Next:` line held back (see [`NEXT_HELD`]).
pub(super) fn without_next<T>(body: impl FnOnce() -> T) -> T {
    let was = NEXT_HELD.with(|h| h.replace(true));
    let out = body();
    NEXT_HELD.with(|h| h.set(was));
    out
}

/// The closing `Next:` of a step of the road job: what follows command
/// `cmd` in `civil_ribbon::WORKFLOW`, the table `docs/HELP.md` → *Typical
/// workflow* is held against. Call it where the step has made its thing,
/// not after a list, a delete or a refusal.
pub(super) fn next_in_job(host: &mut dyn HostApi, cmd: &str) {
    if let Some(next) = civil_ribbon::next_after(cmd) {
        next_step(host, &next);
    }
}

/// Where the ribbon has the button that runs `line` (a command, or a
/// command line with its arguments): `<tab> › <group> › <button>`, with the
/// menu before the button for a dropdown entry. A line with no button comes
/// back as typed, so the user can still run it.
pub(super) fn ribbon_path(line: &str) -> String {
    civil_ribbon::place_of_line(line).map_or_else(|| line.to_string(), |p| p.full_path())
}

/// The label of the button that runs `line`, for a button every tab has
/// (the Update group), where a path would name only the first tab.
pub(super) fn button_label(line: &str) -> String {
    civil_ribbon::place_of_line(line).map_or_else(|| line.to_string(), |p| p.label.to_string())
}

/// The tab and group of the button that runs `line`: `<tab> › <group>`.
pub(super) fn ribbon_group_path(line: &str) -> String {
    civil_ribbon::place_of_line(line).map_or_else(|| line.to_string(), |p| format!("{} › {}", civil_ribbon::TABS[p.tab].title, p.group))
}

#[cfg(test)]
mod next_tests {
    /// Every `Next:` line that names a button takes it from the ribbon: the
    /// command lines given to `ribbon_path` in the commands' sources each
    /// have a button, the command given to `next_in_job` is a step of the
    /// workflow table, and no call of `next_step` types a ribbon path out
    /// (a `›`) by hand.
    #[test]
    fn next_lines_name_real_buttons() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let (mut named, mut files) = (0, vec![]);
        for e in std::fs::read_dir(&dir).unwrap() {
            let f = e.unwrap().path();
            if f.extension().is_some_and(|x| x == "rs") {
                files.push(f);
            }
        }
        for f in files {
            // This file holds the helpers and their own tests.
            if f.ends_with("common.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap();
            for (n, line) in text.lines().enumerate() {
                let at = format!("{}:{}", f.display(), n + 1);
                let code = line.trim_start();
                if code.starts_with("//") || code.starts_with("pub(super) fn ") {
                    continue;
                }
                if line.contains("next_step(host,") {
                    assert!(!line.contains('›'), "{at}: a ribbon path typed by hand; use ribbon_path or next_in_job");
                }
                // Each quoted command of a next_in_job(host, ...) call is a step
                // of the workflow table (else the call would say nothing).
                if let Some(rest) = line.split("next_in_job(host, ").nth(1) {
                    for cmd in rest.split('"').skip(1).step_by(2) {
                        assert!(civil_ribbon::next_after(cmd).is_some(), "{at}: {cmd} is no step of civil_ribbon::WORKFLOW");
                        named += 1;
                    }
                }
                for rest in line.split("ribbon_path(\"").skip(1) {
                    let cmd = rest.split('"').next().unwrap();
                    assert!(civil_ribbon::place_of_line(cmd).is_some(), "{at}: {cmd} has no ribbon button");
                    named += 1;
                }
            }
        }
        // The steps of the road job take their line from the workflow table
        // (`next_in_job`); these are the buttons named beside it.
        assert!(named >= 25, "only {named} buttons named by Next lines: the scan lost its call sites");
    }

    #[test]
    fn a_next_path_starts_at_the_tab() {
        assert_eq!(super::ribbon_path("RD_SECTIONVIEWS"), "Road Design › Cross Sections › Section Views › Section Views");
        assert_eq!(super::ribbon_path("RD_PROFWINDOW"), "Road Design › Profiles › Edit Profile");
        assert_eq!(super::ribbon_path("RD_NOSUCH"), "RD_NOSUCH");
    }
}

/// Commands whose own parser reads the long spelling of a key that most
/// commands read short: `(command, long key)`. Everywhere else the long
/// spelling is rewritten to the short one before the command sees it.
const LONG_KEY_COMMANDS: [(&str, &str); 4] = [("RD_POINTIMPORT", "SURFACE"), ("RD_SIGHTDIST", "SURFACE"), ("RD_FEATEDIT", "DELETE"), ("RD_PIPECATCH", "DELETE")];

/// The two spellings of one option key: `(short, long)`. HELP shows the
/// short one; both are accepted by every command (2026-11-24 UX pass).
const KEY_ALIASES: [(&str, &str); 2] = [("SURF", "SURFACE"), ("DEL", "DELETE")];

/// The commands whose parser reads a bare `LIST` as "show me the current
/// state". Only for these is a lone `SHOW` read as `LIST`. Everywhere else
/// a single word is, or may be, a name (`RD_PROJECT Show` opens a project
/// called Show; `RD_SURFCREATE Show` makes a surface called Show), so it is
/// never touched. Add a verb here when its parser gains a bare `LIST`.
pub(super) const LIST_WORD_COMMANDS: [&str; 28] = [
    "RD_ALIGNLABELS",
    "RD_ALIGNTABLE",
    "RD_ALIGNWIDEN",
    "RD_CORREDGE",
    "RD_CORRSTYLE",
    "RD_CULDESAC",
    "RD_DATAREF",
    "RD_FEATGRADE",
    "RD_IDF",
    "RD_IMAGERY",
    "RD_IMAGERYKEY",
    "RD_INTERSECTION",
    "RD_LABELSIZE",
    "RD_PAD",
    "RD_PIPENET",
    "RD_POINTGROUP",
    "RD_POLYSECTION",
    "RD_REBUILD",
    "RD_RESTORE",
    "RD_RIVER",
    "RD_RMEEXPORT",
    "RD_STAOFFLABEL",
    "RD_SURFADDGROUP",
    "RD_SURFADDOBJ",
    "RD_SURFBREAK",
    "RD_SURFCONTOUR",
    "RD_SURFLABEL",
    "RD_TERRAIN",
];

/// `args` with the option keys and the state word in the spelling command
/// `verb` reads, so `SURF=` and `SURFACE=`, and `DEL=` and `DELETE=`, each
/// do the same in every command, and a lone `SHOW` does what `LIST` does in
/// the commands that have a `LIST` ([`LIST_WORD_COMMANDS`]; `RD_COORDSYS`
/// reads `SHOW` and takes `LIST` for it). Only a key at the start of a word,
/// followed by `=`, is rewritten; values, names and paths (which may hold
/// spaces) are left exactly as typed.
pub(crate) fn keyword_aliases(verb: &str, args: &str) -> String {
    let verb = verb.to_ascii_uppercase();
    // The state word, alone on the line.
    let word = args.trim();
    if word.eq_ignore_ascii_case("SHOW") && LIST_WORD_COMMANDS.contains(&verb.as_str()) {
        return "LIST".into();
    }
    if word.eq_ignore_ascii_case("LIST") && verb == "RD_COORDSYS" {
        return "SHOW".into();
    }
    let mut out = String::with_capacity(args.len());
    let mut at_word_start = true;
    let mut rest = args;
    while let Some(c) = rest.chars().next() {
        if at_word_start {
            let swapped = KEY_ALIASES.iter().find_map(|(short, long)| {
                let reads_long = LONG_KEY_COMMANDS.contains(&(verb.as_str(), *long));
                let (from, to) = if reads_long { (*short, *long) } else { (*long, *short) };
                let head = rest.get(..from.len() + 1)?;
                (head[..from.len()].eq_ignore_ascii_case(from) && head.ends_with('=')).then_some((from.len(), to))
            });
            if let Some((len, to)) = swapped {
                out.push_str(to);
                rest = &rest[len..];
                at_word_start = false;
                continue;
            }
        }
        at_word_start = c.is_whitespace();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod alias_tests {
    use super::keyword_aliases as alias;

    #[test]
    fn surface_is_surf_in_every_command() {
        for cmd in ["RD_CORRIDOR", "RD_VOLUMES", "RD_PROFILESURF"] {
            assert_eq!(alias(cmd, "Main PROFILE=FG SURFACE=Existing_Ground FREQ=10"), "Main PROFILE=FG SURF=Existing_Ground FREQ=10", "{cmd}");
            assert_eq!(alias(cmd, "surface=EG"), "SURF=EG", "{cmd}: keys are read in any case");
            assert_eq!(alias(cmd, "SURF=EG"), "SURF=EG", "{cmd}");
        }
        // The two commands whose parser reads SURFACE= take SURF= too.
        for cmd in ["RD_POINTIMPORT", "RD_SIGHTDIST", "rd_sightdist"] {
            assert_eq!(alias(cmd, "Main FG SURF=EG STEP=20"), "Main FG SURFACE=EG STEP=20", "{cmd}");
            assert_eq!(alias(cmd, "Main FG SURFACE=EG"), "Main FG SURFACE=EG", "{cmd}");
        }
    }

    #[test]
    fn delete_is_del_in_every_command() {
        for cmd in ["RD_ALIGNSTATION", "RD_SURFEDITS", "RD_SAMPLELINES"] {
            assert_eq!(alias(cmd, "EG DELETE=3"), "EG DEL=3", "{cmd}");
            assert_eq!(alias(cmd, "EG DEL=3"), "EG DEL=3", "{cmd}");
        }
        for cmd in ["RD_PIPECATCH", "RD_FEATEDIT"] {
            assert_eq!(alias(cmd, "Storm DEL=A1,A2"), "Storm DELETE=A1,A2", "{cmd}");
        }
        // The word DELETE with no `=` is a sub-command, not this key.
        assert_eq!(alias("RD_INTERSECTION", "DELETE Main_x_Side"), "DELETE Main_x_Side");
        assert_eq!(alias("RD_VIEWFRAMES", "NAME=VF DELETE"), "NAME=VF DELETE");
    }

    #[test]
    fn show_is_list_where_a_command_has_a_list() {
        for cmd in super::LIST_WORD_COMMANDS {
            assert_eq!(alias(cmd, "SHOW"), "LIST", "{cmd}");
            assert_eq!(alias(cmd, " show "), "LIST", "{cmd}");
            assert_eq!(alias(cmd, "LIST"), "LIST", "{cmd}");
        }
        assert_eq!(alias("rd_labelsize", "Show"), "LIST", "the verb in any case");
        assert_eq!(alias("RD_COORDSYS", "LIST"), "SHOW");
        assert_eq!(alias("RD_COORDSYS", "SHOW"), "SHOW");
        assert_eq!(alias("RD_ALIGNLABELS", "ALIGN=Main SHOW"), "ALIGN=Main SHOW", "only alone on the line");
    }

    /// A lone word is a name wherever the command has no bare LIST: a
    /// project, a surface, an alignment called Show stays Show. (Before the
    /// allow-list, `RD_PROJECT Show` opened a project named LIST.)
    #[test]
    fn a_lone_show_is_left_alone_where_it_is_a_name() {
        for cmd in ["RD_PROJECT", "RD_SURFCREATE", "RD_ALIGNEDIT", "RD_ALIGNWINDOW", "RD_SURFSTYLE", "RD_CORRIDOR", "RD_PROFEDIT", "RD_SURFDELETE", "RD_NOSUCH"] {
            assert_eq!(alias(cmd, "SHOW"), "SHOW", "{cmd}");
            assert_eq!(alias(cmd, "Show"), "Show", "{cmd}");
            assert_eq!(alias(cmd, " show "), " show ", "{cmd}: left exactly as typed");
        }
        // SHOW is a value or a key here, not the state word.
        assert_eq!(alias("RD_SURFBOUNDARY", "SHOW"), "SHOW");
        assert_eq!(alias("RD_CORRHATCH", "SHOW"), "SHOW");
        assert_eq!(alias("RD_CORRHATCH", "Main SHOW=TOP"), "Main SHOW=TOP");
        // The list is sorted and every verb on it is a dispatched command.
        let lib = include_str!("../lib.rs");
        assert!(super::LIST_WORD_COMMANDS.windows(2).all(|w| w[0] < w[1]), "keep LIST_WORD_COMMANDS sorted, without repeats");
        for cmd in super::LIST_WORD_COMMANDS {
            assert!(lib.contains(&format!("\"{cmd}\" =>")), "{cmd} is not a dispatched command");
        }
    }

    #[test]
    fn names_values_and_paths_are_left_as_typed() {
        assert_eq!(alias("RD_POINTIMPORT", "GROUP=Topo /home/me/My Surveys/SURFACE=old/pts.csv"), "GROUP=Topo /home/me/My Surveys/SURFACE=old/pts.csv");
        assert_eq!(alias("RD_CORRIDOR", "NAME=SURFACE=x  SURFACE=EG"), "NAME=SURFACE=x  SURF=EG", "spacing kept; a value is not a key");
        assert_eq!(alias("RD_CORRIDOR", "Über SURFACE=Gelände"), "Über SURF=Gelände");
        assert_eq!(alias("RD_CORRIDOR", ""), "");
        assert_eq!(alias("RD_CORRIDOR", "SURFACES=2 SURFACE"), "SURFACES=2 SURFACE", "another key, and a word with no =");
    }
}

pub(super) fn xy_point(k: &str, v: &str) -> Result<Point, String> {
    let bad = || format!("{k}={v}: write {k}=x,y");
    let (x, y) = v.split_once([',', ':']).ok_or_else(bad)?;
    let (Ok(x), Ok(y)) = (x.trim().parse::<f64>(), y.trim().parse::<f64>()) else { return Err(bad()) };
    if !(x.is_finite() && y.is_finite()) {
        return Err(bad());
    }
    Ok(Point::new(y, x))
}

/// Whether `CIVIL_NO_OPEN` (any non-empty value) says not to launch apps,
/// as in headless smoke tests.
pub(super) fn no_open(var: Option<std::ffi::OsString>) -> bool {
    var.is_some_and(|v| !v.is_empty())
}

/// When `path` was last written, if it can be read: a table file older than
/// the data it was written from is stale, not edited.
pub(super) fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Whether this process must not launch an external program. Every launch
/// goes through this: the test build never launches anything (the hunt tests
/// reach these paths, and an `xdg-open` would put a window on the user's
/// screen while a `soffice` would hold the cargo lock), and neither does one
/// with `CIVIL_NO_OPEN` set.
pub(super) fn launch_blocked(var: Option<std::ffi::OsString>) -> bool {
    cfg!(test) || no_open(var)
}

/// A picked point as one command-line token, `AT=<x>:<y>`, for a pick
/// command that re-dispatches itself. It must not look like a point
/// (`@x,y` or `x,y`): the host feeds point-like tokens left on the line to
/// the prompt the re-dispatched command opens, which picks again, forever.
pub(super) fn at_token(pt: [f64; 3]) -> String {
    format!("AT={}:{}", pt[0], pt[1])
}

/// The corner a view or a table is placed at, `AT=`'s value: `x,y` as it
/// is typed, or `x:y` as a pick sends it back (a point-like token would be
/// picked again). Hunt 3: Profile View and Draw Superelevation took only
/// `x:y` and answered `AT=x,y`, which the section views, the volume table
/// and the mass haul view take, with the two words `bad point`. Every one
/// takes both now, and the refusal names the value and the form.
pub(super) fn at_xy(at: &str) -> Result<[f64; 2], String> {
    typed_xy("AT", at)
}

/// A typed point under any key (`TO=`, `ABOUT=`, `DROP=`, a vertex of
/// `POLY=`…): `x,y`, easting first, or `x:y` as a pick sends it. **Every
/// typed coordinate is x,y** (user, 2026-12-02: "x,y everywhere"); the one
/// refusal names the key, the value and the form.
pub(super) fn typed_xy(key: &str, v: &str) -> Result<[f64; 2], String> {
    let bad = || format!("{key}={v}: bad point (give it as x,y)");
    let (x, y) = v.split_once([',', ':']).ok_or_else(bad)?;
    // `NaN` and `inf` parse as f64 but are not points.
    let num = |t: &str| t.trim().parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(bad);
    Ok([num(x)?, num(y)?])
}

/// [`typed_xy`] as a plan point (northing, easting), for the commands
/// that work in plan points.
pub(super) fn typed_point(key: &str, v: &str) -> Result<Point, String> {
    let [x, y] = typed_xy(key, v)?;
    Ok(Point::new(y, x))
}

/// A typed point, `AT=`'s value, as (northing, easting): [`at_xy`] with
/// its two numbers the other way round, for the commands that work in
/// plan points. **A typed `AT=` is x,y (easting first) in every command**
/// (user, 2026-12-02): Set Point Elevation, Add Line, Water Drop,
/// Catchment, Point Table, the two legends and Insert Assembly read
/// `<northing>,<easting>` while the views and tables beside them read
/// x,y, and a line typed for one was silently off the surface in the
/// other. The pick's `x:y` is read too, as everywhere.
pub(super) fn at_ne(at: &str) -> Result<[f64; 2], String> {
    let [x, y] = at_xy(at)?;
    Ok([y, x])
}

/// `AT=<x>:<y> <name>` (or `AT=<x>,<y> <name>`, as it is typed) → (point as
/// N/E, name), or `None` if not that form.
pub(super) fn parse_at(args: &str) -> Result<Option<(Point, &str)>, String> {
    let Some(rest) = args.strip_prefix("AT=") else { return Ok(None) };
    let (xy, name) = rest.split_once(' ').ok_or("missing name after the point")?;
    let (x, y) = xy.split_once([':', ',']).ok_or("bad point")?;
    // `NaN` and `inf` parse as f64 but are not points.
    let num = |t: &str| t.parse::<f64>().ok().filter(|v| v.is_finite()).ok_or("bad point");
    Ok(Some((Point::new(num(y)?, num(x)?), name)))
}

/// A stored alignment by name. A name the typed line can nearly carry but
/// not exactly (doubled, leading or trailing spaces) says to rename it,
/// as the offset and label commands do, rather than "No alignment named".
pub(super) fn load(host: &dyn HostApi, name: &str) -> Result<Alignment, String> {
    let p = project::current(host)?;
    let data = super::alignment_edit::named_alignment(&p, name)?;
    Alignment::new(&data).map_err(|e| e.to_string())
}

/// Name of the alignment a picked entity (hex handle) was drawn from.
pub(super) fn picked_alignment(host: &dyn HostApi, hex: &str) -> Result<String, String> {
    let h = u64::from_str_radix(hex, 16).map_err(|_| format!("bad handle '{hex}'"))?;
    match Tag::picked(host, Handle::from(h)) {
        Some(t) if t.kind == "ALIGN" => Ok(t.name),
        _ => Err("That is not an alignment drawn by Civil-OCS.".into()),
    }
}

/// What a pick step's first pick selects, as its prompt words it.
pub(super) const AN_ALIGNMENT: &str = "an alignment";
pub(super) const A_PROFILE_VIEW: &str = "a profile view (its grid)";

thread_local! {
    /// The line a pick step would have dispatched, had its object been
    /// clicked, when the selection stood in for the click (see
    /// [`start_pick`]).
    static RUN_NEXT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The selection already stood in for a pick in this command: the line
    /// it led to must not take it again.
    static SELECTION_TAKEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The line left by a pick step that took the selection, for the plugin's
/// dispatcher: it runs the line when the command returns, inside the
/// command the user started. So that line may open a dialog or go on to a
/// pick, which a line the host dispatches after a real pick may not.
pub(crate) fn take_run_next() -> Option<String> {
    RUN_NEXT.with(|r| r.borrow_mut().take())
}

/// Whether the selection may still stand in for a pick: once per command
/// (set by the dispatcher; see [`take_run_next`]).
pub(crate) fn set_selection_taken(taken: bool) {
    SELECTION_TAKEN.with(|t| t.set(taken));
}

/// The selection is the target (A1, 2026-11-30): the object selected when
/// the command started that a pick for `what` would ask for, as the handle
/// a click on it gives, said in one line. `None` (and nothing said) with
/// no such object selected, with two of them, or for any other `what`.
pub(super) fn use_selected(host: &mut dyn HostApi, what: &str) -> Option<Handle> {
    if SELECTION_TAKEN.with(|t| t.get()) {
        return None;
    }
    let selection = super::dialog_rules::selection();
    // A long selection was read only in part when the command started:
    // all of it now, so that a second alignment further on is seen.
    let (alignment, view) = match selection.unread {
        true => crate::selected_picks(host),
        false => (selection.alignment_pick.zip(selection.alignment), selection.view_pick),
    };
    let (noun, (handle, name)) = match what {
        AN_ALIGNMENT => ("alignment", alignment?),
        A_PROFILE_VIEW => ("profile view", view?),
        _ => return None,
    };
    host.push_info(&format!("Using the selected {noun} '{name}'."));
    Some(handle)
}

/// Start a pick step whose first pick selects `what`. Every command that
/// asks "Select an alignment:" or "Select a profile view (its grid):"
/// starts its pick here, so all of them take a selection made before the
/// command the same way: the selected object is given to the step as its
/// pick ([`use_selected`]), and the step goes on as after a click. A step
/// that then has more to ask (a corner, the clicks of a loop) starts at
/// that prompt; one that is done leaves its line to run ([`take_run_next`]).
pub(super) fn start_pick(host: &mut dyn HostApi, what: &str, mut step: impl InteractiveCommand + 'static) {
    if let Some(handle) = use_selected(host, what) {
        if let CommandStep::Dispatch(line) = step.on_object_pick(handle, [0.0; 3]) {
            RUN_NEXT.with(|r| *r.borrow_mut() = Some(line));
            return;
        }
    }
    host.start_interactive(crate::commands::polished(Box::new(step)));
}

/// Pick a drawn alignment, then re-dispatch `<command> [args] #<handle>`.
pub(super) struct PickAlignment {
    pub(super) command: &'static str,
    /// Arguments that go before the picked alignment.
    pub(super) args: String,
}

impl InteractiveCommand for PickAlignment {
    fn prompt(&self) -> String {
        format!("{}  Select an alignment:", self.command)
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        let args = if self.args.is_empty() { String::new() } else { format!("{} ", self.args) };
        CommandStep::Dispatch(format!("{} {args}#{:X}", self.command, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
}

impl PickAlignment {
    /// Ask for the alignment, or take the selected one ([`start_pick`]).
    pub(super) fn start(self, host: &mut dyn HostApi) {
        start_pick(host, AN_ALIGNMENT, self);
    }
}

/// Pick a drawn alignment, then a point, and dispatch once at the end:
/// `<command> [args] #<handle> AT=<x>:<y>`.
///
/// Why not PickAlignment followed by a second prompt: the host runs a
/// Dispatch as a script line (`finish = true`). When the dispatched command
/// opens a new prompt, the host feeds it the rest of the line (`#H …`) and
/// then an Enter, and Enter cancels a point prompt ("Command cancelled.").
/// So no Dispatch may lead into `start_interactive`. With `point_given`
/// (the args already hold `AT=`), the alignment pick is the last step.
pub(super) struct PickAlignmentThenPoint {
    pub(super) command: &'static str,
    /// Arguments that go before the picked alignment.
    pub(super) args: String,
    pub(super) point_prompt: &'static str,
    pub(super) point_given: bool,
    /// Enter at the point prompt dispatches without `AT=` (the command
    /// must then not ask for the point again).
    pub(super) enter_skips_point: bool,
    /// What the first pick selects ("an alignment" by default); the
    /// command checks the picked handle's kind.
    pub(super) object: &'static str,
    pub(super) handle: Option<Handle>,
}

impl PickAlignmentThenPoint {
    pub(super) fn new(command: &'static str, args: String, point_prompt: &'static str, point_given: bool) -> Self {
        Self { command, args, point_prompt, point_given, enter_skips_point: false, object: AN_ALIGNMENT, handle: None }
    }
    /// Ask for the object, or take the selected alignment and go on to the
    /// point ([`start_pick`]).
    pub(super) fn start(self, host: &mut dyn HostApi) {
        let what = self.object;
        start_pick(host, what, self);
    }
    fn dispatch(&self, handle: Handle, at: Option<[f64; 3]>) -> CommandStep {
        let mut cmd = format!("{} ", self.command);
        if !self.args.is_empty() {
            cmd.push_str(&self.args);
            cmd.push(' ');
        }
        cmd.push_str(&format!("#{:X}", u64::from(handle)));
        if let Some(pt) = at {
            cmd.push(' ');
            cmd.push_str(&at_token(pt));
        }
        CommandStep::Dispatch(cmd)
    }
}

impl InteractiveCommand for PickAlignmentThenPoint {
    fn prompt(&self) -> String {
        match self.handle {
            None => format!("{}  Select {}:", self.command, self.object),
            Some(_) => format!("{}  {}", self.command, self.point_prompt),
        }
    }
    fn needs_object_pick(&self) -> bool {
        self.handle.is_none()
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if self.point_given {
            return self.dispatch(handle, None);
        }
        self.handle = Some(handle);
        CommandStep::NeedPoint
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.handle {
            Some(h) => self.dispatch(h, Some(pt)),
            None => CommandStep::NeedPoint,
        }
    }
    /// Once the alignment is selected the point is a view's lower-left
    /// corner (every user of this pick places a view): its corner mark
    /// follows the cursor.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        match self.handle {
            Some(_) => crate::station_pick::frame(pt, None, None, false),
            None => Vec::new(),
        }
    }
    fn on_enter(&mut self) -> CommandStep {
        match self.handle {
            Some(h) if self.enter_skips_point => self.dispatch(h, None),
            _ => CommandStep::Cancel,
        }
    }
}

/// The clicks that follow an object pick, as the second stage of
/// [`PickFirst`]. `set_target` gets `#<handle>` for the picked object: the
/// lines it dispatches name the object by it, and the command resolves it.
/// Without the object's data the stage has no preview and sends the raw
/// clicks; the command does the arithmetic.
pub(super) trait PickTarget: InteractiveCommand {
    fn set_target(&mut self, target: String);
}

/// Pick an object (`what`, e.g. "an alignment"), then hand every further
/// input to `then`, all in one interactive, so no Dispatch ever leads into
/// a second prompt (see PickAlignmentThenPoint for why that fails).
pub(super) struct PickFirst {
    command: &'static str,
    what: &'static str,
    then: Box<dyn PickTarget>,
    picked: bool,
}

pub(super) fn pick_first(host: &mut dyn HostApi, command: &'static str, what: &'static str, then: impl PickTarget + 'static) {
    start_pick(host, what, PickFirst::new(command, what, then));
}

impl PickFirst {
    /// For a dialog that goes on to the pick itself (rather than starting it).
    pub(super) fn new(command: &'static str, what: &'static str, then: impl PickTarget + 'static) -> Self {
        Self { command, what, then: Box::new(then), picked: false }
    }
}

impl InteractiveCommand for PickFirst {
    fn prompt(&self) -> String {
        if self.picked { self.then.prompt() } else { format!("{}  Select {}:", self.command, self.what) }
    }
    fn needs_object_pick(&self) -> bool {
        !self.picked || self.then.needs_object_pick()
    }
    fn on_object_pick(&mut self, handle: Handle, pt: [f64; 3]) -> CommandStep {
        if self.picked {
            return self.then.on_object_pick(handle, pt);
        }
        self.picked = true;
        self.then.set_target(format!("#{:X}", u64::from(handle)));
        CommandStep::NeedPoint
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        if self.picked { self.then.on_point(pt) } else { CommandStep::NeedPoint }
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picked { self.then.on_enter() } else { CommandStep::Cancel }
    }
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        if self.picked { self.then.on_cursor_move(pt) } else { Vec::new() }
    }
}

/// The end of a click loop: every click's command line, run one after the
/// other (the host runs a Dispatch as a script, line by line). A loop can't
/// dispatch per click: the re-run command's new prompt would be cancelled.
pub(super) fn dispatch_lines(lines: &[String]) -> CommandStep {
    if lines.is_empty() { CommandStep::Done } else { CommandStep::Dispatch(lines.join("\n")) }
}

/// `<command> <words…>` with the empty words left out.
pub(super) fn line(words: &[&str]) -> String {
    words.iter().filter(|w| !w.is_empty()).copied().collect::<Vec<_>>().join(" ")
}

/// A name the typed line reads as its trailing words (an alignment for
/// `RD_ALIGNWIDEN`, a surface for `RD_SURFSTYLE`, …): what it can't carry
/// is empty, `=` or `#` (line syntax) and whitespace the line would
/// collapse (doubled spaces, tabs, ends). `None` when the name rides.
pub(super) fn rest_name_refusal(what: &str, name: &str) -> Option<String> {
    let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (name.is_empty() || words != name || name.contains(['=', '#']))
        .then(|| format!("'{name}': the typed line can't carry this {what}'s name (single spaces between words; no = or #)"))
}

/// A dialog's refusal in the dialog's own words. The checks behind OK are
/// the typed line's, so their messages name its keys (`N=x: needs a point
/// number`); `words` gives the dialog's word for each key of its line, and
/// every `KEY=value` becomes `Word 'value'` (`KEY=` and `KEY=<m>` become the
/// word alone). A value may be quoted (`N='1 2'`) when it can hold spaces.
/// A key written with its value (`METHOD=NN`) is one of the dialog's choices
/// and is replaced whole. The typed form's usage, which some refusals end
/// with, is dropped.
pub(super) fn plain_refusal(e: &str, words: &[(&str, &str)]) -> String {
    refusal_words(e, words, false)
}

/// [`plain_refusal`], and a key named alone reads as its word too (hunt 4,
/// G: `Give DZ`, `TO (0+100) must be past FROM (0+500)` are the same name
/// to remember). Only a key of two or more capitals, standing as a word of
/// its own outside a quoted name: one letter (`N`, `Z`) is too often a
/// word of the sentence.
pub(super) fn plain_words(e: &str, words: &[(&str, &str)]) -> String {
    refusal_words(e, words, true)
}

fn refusal_words(e: &str, words: &[(&str, &str)], bare: bool) -> String {
    let e = match e.find(". RD_").or_else(|| e.find(". Usage:")) {
        Some(i) => &e[..=i],
        None => e,
    };
    let mut out = String::with_capacity(e.len() + 16);
    let mut rest = e;
    // A key starts a word: `DZ=` is not read inside `MAXDZ=`.
    let mut boundary = true;
    // Inside `'a quoted name'`: the user's own text.
    let mut quoted = false;
    'scan: while let Some(c) = rest.chars().next() {
        if c == '\'' {
            let next = rest[1..].chars().next();
            if !quoted && boundary && next.is_some_and(|n| !n.is_whitespace()) {
                quoted = true;
            } else if quoted && next.is_none_or(|n| !(n.is_alphanumeric() || n == '_')) {
                quoted = false;
            }
        }
        if bare && boundary && !quoted {
            for (key, word) in words {
                if key.len() < 2 || !key.chars().all(|c| c.is_ascii_uppercase()) {
                    continue;
                }
                let Some(tail) = rest.strip_prefix(key).filter(|t| !t.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '=')) else { continue };
                out.push_str(word);
                rest = tail;
                boundary = false;
                continue 'scan;
            }
        }
        if boundary {
            for (key, word) in words {
                // A whole `KEY=VALUE` (a choice of the dialog) has its own word.
                if key.contains('=') {
                    let Some(tail) = rest.strip_prefix(key).filter(|t| !t.starts_with(|c: char| c.is_alphanumeric())) else { continue };
                    out.push_str(word);
                    rest = tail;
                    boundary = false;
                    continue 'scan;
                }
                let Some(after) = rest.strip_prefix(key).and_then(|r| r.strip_prefix('=')) else { continue };
                let (value, tail) = if let Some(q) = after.strip_prefix('\'') {
                    match q.find('\'') {
                        Some(i) => (&q[..i], &q[i + 1..]),
                        None => (q, ""),
                    }
                } else if after.starts_with('<') {
                    // `<m>` is the usage's placeholder, not a value.
                    ("", after.find('>').map_or("", |i| &after[i + 1..]))
                } else {
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    let v = after[..end].trim_end_matches(['.', ',', ';', ':', ')']);
                    (v, &after[v.len()..])
                };
                out.push_str(word);
                if !value.is_empty() {
                    out.push_str(&format!(" '{value}'"));
                }
                rest = tail;
                boundary = false;
                continue 'scan;
            }
        }
        out.push(c);
        // A quoted name is the user's own text: left as it is.
        boundary = !(c.is_alphanumeric() || c == '_' || c == '\'');
        rest = &rest[c.len_utf8()..];
    }
    out
}

#[cfg(test)]
mod plain_refusal_tests {
    use super::plain_refusal;

    #[test]
    fn a_refusal_names_the_field_not_the_key() {
        let w = [("TYPE=WALL", "a wall"), ("N", "First point number"), ("DZ", "Raise by"), ("MAXDZ", "Tolerance"), ("FROM", "From station"), ("TO", "To station"), ("Z", "Elevation"), ("SURF", "Surface")];
        for (given, want) in [
            ("N=x: needs a point number", "First point number 'x': needs a point number"),
            ("N='1 2': one value", "First point number '1 2': one value"),
            ("N=: one value", "First point number: one value"),
            ("MAXDZ=0: one number in metres", "Tolerance '0': one number in metres"),
            ("FROM=5 is past TO=10.", "From station '5' is past To station '10'."),
            ("Give Z= or SURF=, not both.", "Give Elevation or Surface, not both."),
            ("Give DZ=<m>. RD_SURFRAISE <surface> DZ=<m>", "Give Raise by."),
            ("No surface named 'N=1'", "No surface named 'N=1'"),
            ("Give the surface a name (SURF=<new surface>).", "Give the surface a name (Surface)."),
            ("'EG': no such surface", "'EG': no such surface"),
            ("Z= is for TYPE=WALL (a wall).", "Elevation is for a wall (a wall)."),
            ("TYPE=WALLS", "TYPE=WALLS"),
        ] {
            assert_eq!(plain_refusal(given, &w), want);
            assert_eq!(super::plain_words(given, &w), want, "no key stands alone in these");
        }
        // A key named alone (hunt 4), but not in a quoted name, and not a
        // single letter. `plain_refusal` leaves these as they are.
        for (given, want) in [
            ("Give DZ", "Give Raise by"),
            ("TO (0+100.000) must be past FROM (0+500.000)", "To station (0+100.000) must be past From station (0+500.000)"),
            ("FROM: 'x' is not a station", "From station: 'x' is not a station"),
            ("No alignment 'ROAD TO NOWHERE'", "No alignment 'ROAD TO NOWHERE'"),
            ("'FROM' isn't a surface; Z can't be read", "'FROM' isn't a surface; Z can't be read"),
            ("FROMAGE and MAXDZ stay", "FROMAGE and Tolerance stay"),
        ] {
            assert_eq!(super::plain_words(given, &w), want);
            assert_eq!(plain_refusal(given, &w), given);
        }
    }
}

/// A name of an existing object as the typed line carries it: single spaces
/// between words go as `_`, which [`find_named`] reads back; a real `_` is
/// kept as it is, so a surface really named `Old_Ground` is found. `None`
/// when no word can hold the name: empty, `=` or `#` (line syntax), or
/// whitespace the line would split (doubled spaces, tabs, ends). Whether
/// the token reads another object is for the caller's read-back to decide.
pub(super) fn carried_token(name: &str) -> Option<String> {
    let holds = !name.is_empty()
        && !name.contains(['=', '#'])
        && name.split_whitespace().collect::<Vec<_>>().join(" ") == name;
    holds.then(|| name.replace(' ', "_"))
}

/// FNV-1a 64 of the files' bytes (a missing file contributes nothing): the
/// fingerprint a table dialog's dispatch line carries, so the apply refuses
/// when the data its rows came from changed while the dialog was open. The
/// dialog computes it from its source files at open; the command compares it
/// with the files now. (The window saves its superelevation file and the
/// alignment in separate writes, so a content hash is the only reliable
/// "did this change" test; a re-write with identical bytes is not a change.)
pub(super) fn source_fingerprint(paths: &[std::path::PathBuf]) -> String {
    fnv1a64(paths.iter().flat_map(|p| std::fs::read(p).unwrap_or_default()))
}

/// FNV-1a 64 over `bytes`; written out (not `DefaultHasher`) so tools can
/// reproduce it from the files on disk.
pub(super) fn fnv1a64(bytes: impl IntoIterator<Item = u8>) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// The trailing tokens a table dialog's OK line carries.
#[derive(Debug)]
pub(super) struct DialogTokens<'a> {
    /// The line without them, read as the typed form does.
    pub args: &'a str,
    /// `EXPECT=`: the fingerprint of the source files the dialog's rows came
    /// from. The apply refuses a source that changed since, so the rows it
    /// showed cannot undo a Save made meanwhile.
    pub expect: Option<String>,
    /// `TABLE=`: the fingerprint of the table file the dialog wrote at OK
    /// (the same file the apply reads). A refused apply removes that file,
    /// so nothing later applies it over the change, but only while it is
    /// still exactly that write: a hand edit made since is kept.
    pub table: Option<String>,
}

/// Take the table dialog's trailing `EXPECT=` and `TABLE=` tokens (in either
/// order) off a dispatch line.
pub(super) fn split_dialog_tokens(args: &str) -> Result<DialogTokens<'_>, String> {
    let mut rest = args.trim_end();
    let (mut expect, mut table) = (None, None);
    loop {
        let Some((head, last)) = rest.rsplit_once(' ') else { break };
        let (slot, v) = if let Some(v) = last.strip_prefix("EXPECT=") {
            (&mut expect, v)
        } else if let Some(v) = last.strip_prefix("TABLE=") {
            (&mut table, v)
        } else {
            break;
        };
        if v.len() != 16 || !v.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("{last}: needs the 16-hex-digit fingerprint the table dialog sends."));
        }
        *slot = Some(v.to_ascii_lowercase());
        rest = head.trim_end();
    }
    Ok(DialogTokens { args: rest, expect, table })
}

/// Remove the table file a table dialog wrote at OK when its apply is
/// refused because the source changed meanwhile, but only while the file is
/// still exactly that write (`written`, the `TABLE=` fingerprint). A hand
/// edit made since is kept. Returns the line to add to the refusal message.
pub(super) fn drop_unapplied_table(path: &std::path::Path, written: Option<&str>) -> String {
    let Some(want) = written else { return String::new() };
    if !path.exists() {
        return String::new();
    }
    if source_fingerprint(&[path.to_path_buf()]) != want {
        return format!(" The table file {} was edited since the dialog wrote it; it was kept.", path.display());
    }
    match std::fs::remove_file(path) {
        Ok(()) => format!(" The table file the dialog wrote ({}) was removed, so nothing applies it later.", path.display()),
        Err(e) => format!(" The table file the dialog wrote ({}) could not be removed: {e}", path.display()),
    }
}

/// Take a `KEY="value with spaces"` option out of `args` (key in any case,
/// at the start of a word), so a quoted path such as a Windows
/// `FROM="C:\\My Projects\\Road"` survives [`split_args`]. Returns the line
/// without it and the value without its quotes; an unquoted `KEY=` is left
/// for `split_args`. A quote never closed takes the rest of the line.
pub(super) fn take_quoted_opt(args: &str, key: &str) -> (String, Option<String>) {
    let lower = args.to_ascii_lowercase();
    let pat = format!("{}=\"", key.to_ascii_lowercase());
    let mut from = 0;
    while let Some(i) = lower[from..].find(&pat).map(|i| i + from) {
        if i == 0 || args[..i].ends_with(char::is_whitespace) {
            let start = i + pat.len();
            let (value, end) = match args[start..].find('"') {
                Some(j) => (&args[start..start + j], start + j + 1),
                None => (&args[start..], args.len()),
            };
            return (format!("{} {}", args[..i].trim_end(), args[end..].trim_start()).trim().to_string(), Some(value.to_string()));
        }
        from = i + pat.len();
    }
    (args.to_string(), None)
}

/// Split command arguments into `KEY=value` options, a `#hex` pick and the
/// rest (a name).
///
/// A value with spaces is typed in quotes (`PROFILE="Design CL"`, A18) or
/// with `_` for each space: the quoted words are one value, without the
/// quotes. A quote that is never closed is left as typed.
pub(super) fn split_args(args: &str) -> (Vec<(String, String)>, Option<String>, String) {
    let (mut opts, mut hex, mut name) = (Vec::new(), None, Vec::new());
    let words: Vec<&str> = args.split_whitespace().collect();
    // `KEY="two words"`: the words up to the one closing the quote are one
    // token, without the quotes.
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let quoted = words[i].split_once("=\"").filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphabetic())).and_then(|(k, first)| {
            let mut value = vec![first];
            let mut j = i;
            while !value[value.len() - 1].ends_with('"') {
                j += 1;
                value.push(words.get(j)?);
            }
            let value = value.join(" ");
            let value = value.strip_suffix('"')?;
            // One pair of quotes only: anything else is left as typed.
            (!value.is_empty() && !value.contains('"')).then(|| (format!("{k}={value}"), j))
        });
        match quoted {
            Some((token, j)) => {
                tokens.push(token);
                i = j + 1;
            }
            None => {
                tokens.push(words[i].to_owned());
                i += 1;
            }
        }
    }
    for tok in tokens.iter().map(String::as_str) {
        if let Some(h) = tok.strip_prefix('#') {
            hex = Some(h.to_owned());
        } else if let Some((k, v)) = tok.split_once('=').filter(|(k, _)| !k.is_empty() && (k.chars().all(|c| c.is_ascii_alphabetic()) || k.eq_ignore_ascii_case("3D"))) {
            opts.push((k.to_ascii_uppercase(), v.to_owned()));
        } else {
            name.push(tok);
        }
    }
    (opts, hex, name.join(" "))
}

/// How to remove the polyline section(s) among a surface delete's
/// `blockers`, when there are any; otherwise empty. The blocker text comes
/// from `SurfaceDependents`, as `polyline section '<handle>' (samples it)`.
pub(super) fn polyline_section_remove_hint(blockers: &[String]) -> String {
    let handles: Vec<&str> = blockers
        .iter()
        .filter_map(|b| b.strip_prefix("polyline section '")?.split('\'').next())
        .collect();
    match handles.as_slice() {
        [] => String::new(),
        [one] => format!(" To remove the section: RD_POLYSECTION DEL={one}."),
        many => format!(" To remove the sections: RD_POLYSECTION DEL={}.", many.join(", DEL=")),
    }
}

/// Split a last-word flag (`CLEAR`, `LIST`) off the rest of a command
/// line, where a name may hold that word too: if the whole rest names one
/// of `names` (spaces and case ignored) it is that name with no flag;
/// otherwise only a last word `flag` is the flag. Words come back
/// single-spaced.
pub(super) fn split_flag<'a>(rest: &str, flag: &str, names: impl IntoIterator<Item = &'a str>) -> (String, bool) {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let whole = words.join(" ");
    if names.into_iter().any(|n| n.split_whitespace().collect::<Vec<_>>().join(" ").eq_ignore_ascii_case(&whole)) {
        return (whole, false);
    }
    match words.split_last() {
        Some((last, head)) if last.eq_ignore_ascii_case(flag) => (head.join(" "), true),
        _ => (whole, false),
    }
}

pub(super) fn opts_text(opts: &[(String, String)]) -> String {
    opts.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
}

/// The alignment named by a `#hex` pick or the rest of the line, else the
/// one selected when the command started ([`use_selected`]), or `None`
/// after starting a pick that re-runs `command` with `opts`.
pub(super) fn alignment_or_pick(host: &mut dyn HostApi, command: &'static str, opts: &[(String, String)], hex: Option<String>, rest: String) -> Result<Option<String>, String> {
    match (hex, rest.is_empty()) {
        (Some(h), _) => picked_alignment(host, &h).map(Some),
        (None, false) => Ok(Some(rest)),
        // The selected alignment is the answer: the command goes on with
        // it, as it does with a name.
        (None, true) => match use_selected(host, AN_ALIGNMENT) {
            Some(h) => picked_alignment(host, &format!("{:X}", u64::from(h))).map(Some),
            None => {
                host.start_interactive(crate::commands::polished(Box::new(PickAlignment { command, args: opts_text(opts) })));
                Ok(None)
            }
        },
    }
}

/// Pick one object, then re-dispatch `<command> <args> #<handle>`.
pub(super) struct PickObject {
    pub(super) command: &'static str,
    pub(super) args: String,
    pub(super) prompt: &'static str,
}

impl InteractiveCommand for PickObject {
    fn prompt(&self) -> String {
        format!("{}  {}", self.command, self.prompt)
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        CommandStep::Dispatch(format!("{} {} #{:X}", self.command, self.args, u64::from(handle)))
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
}

/// A typed `NAME=` value: `_` read as a space, runs of spaces made one, the
/// ends trimmed. `NAME=_` is blank and refused.
pub(super) fn spaced_name(v: &str) -> Result<String, String> {
    let n = v.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    if n.is_empty() {
        return Err("NAME= needs a name (the underscores only make a blank one).".into());
    }
    Ok(n)
}

/// "1+234.5" or "1234.5" → 1234.5.
pub(super) fn parse_station(s: &str) -> Result<f64, String> {
    s.replace('+', "").parse::<f64>().ok().filter(|v| v.is_finite()).ok_or_else(|| format!("'{s}' is not a station"))
}

pub(super) struct PickPoints {
    /// The alignment on the dispatched lines: its name, or `#<handle>`.
    target: String,
    /// The alignment in the prompt.
    label: String,
    /// For the preview; `None` after an object pick.
    a: Option<Alignment>,
    /// RD_STAOFF (repeats until Enter) or RD_ALIGNINQ (once).
    command: &'static str,
    /// RD_STAOFF: one `AT=` line per click, run at Enter.
    lines: Vec<String>,
    /// The height of the live station/offset readout at the cursor; 0
    /// draws none.
    text_height: f64,
}

impl PickPoints {
    pub(super) fn new(name: String, a: Option<Alignment>, command: &'static str) -> Self {
        Self { target: name.clone(), label: name, a, command, lines: Vec::new(), text_height: 0.0 }
    }

    /// Show the station and offset beside the cursor while it moves, `h`
    /// high: the answer before the click.
    pub(super) fn with_readout(mut self, h: f64) -> Self {
        self.text_height = h;
        self
    }
}

impl PickTarget for PickPoints {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected alignment".into();
    }
}

impl InteractiveCommand for PickPoints {
    fn prompt(&self) -> String {
        if self.command == "RD_ALIGNINQ" {
            format!("RD_ALIGNINQ  {}: pick a point near an element:", self.label)
        } else {
            format!("RD_STAOFF  {}: pick point {}, Enter to list them:", self.label, self.lines.len() + 1)
        }
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        let l = line(&[self.command, &at_token(pt), &self.target]);
        if self.command == "RD_ALIGNINQ" {
            return CommandStep::Dispatch(l);
        }
        self.lines.push(l);
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
    /// Preview: a line from the cursor square to the alignment, and the
    /// station and offset there beside the cursor (`0+123.45 L 3.20`).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let Some(a) = &self.a else { return Vec::new() };
        let Some((s, o)) = a.station_offset(Point::new(pt[1], pt[0])) else { return Vec::new() };
        let Ok(foot) = a.point_at_station(s) else { return Vec::new() };
        let color = crate::station_pick::TICK;
        let mut out = vec![PreviewWire::line([foot.e, foot.n, 0.0], pt, Some(color))];
        if self.text_height > 0.0 {
            let side = if o < 0.0 { "L" } else { "R" };
            let text = format!("{} {side} {:.2}", civil_engine::format::format_station(s, 2), o.abs());
            let h = self.text_height;
            out.extend(crate::station_pick::stroke_text(&text, [pt[0] + h, pt[1] + h], h, color));
        }
        out
    }
}

/// Builds the line a submitted import runs from its path and chosen target,
/// having read it back with the command's parser.
type ImportLine = Box<dyn Fn(&str, Option<&str>) -> Result<String, String> + Send>;

/// The first step of an import whose ribbon entry sits in a dropdown: a
/// dropdown item runs with no arguments, and only a top-level ribbon button
/// can open the host's file picker, so the bare command offers a dialog with
/// one. A submitted file becomes one command line, `<command> <path>` by
/// default. An import whose line must name an object too (the surface of
/// RD_SURFDEM, the alignment of RD_PROFIMPORT) adds a dropdown for it when
/// the project has several and a line builder that reads the line back with
/// the command's own parser, so a path or name the typed command can't carry
/// reopens the dialog with the values instead of running something else.
pub(super) struct ImportDialog {
    command: &'static str,
    title: &'static str,
    filter_name: &'static str,
    extensions: &'static [&'static str],
    /// The objects the line may name, as a dropdown; `None` for an import
    /// whose command finds its object itself.
    target: Option<ImportTarget>,
    /// (path, chosen target name) → the line to dispatch. It must read the
    /// line back with the command's parser and refuse one that carries
    /// another path or target; `Err` reopens the dialog with its text.
    build: ImportLine,
    /// The file the picker shows, kept across a refused submission.
    file: String,
    /// Shown above the picker after a submission with no file or one the
    /// line can't carry.
    message: Option<String>,
    /// Set once the dialog has been answered. The host (v2026.44) asks
    /// `modal_dialog()` again after `Done` and `Dispatch`, so without this
    /// the dialog would show again after OK or Cancel.
    closed: bool,
}

/// The objects an import's line can name (surfaces, alignments), offered
/// as a dropdown when the project has more than one.
pub(super) struct ImportTarget {
    label: &'static str,
    names: Vec<String>,
    index: usize,
}

impl ImportDialog {
    pub(super) fn new(command: &'static str, title: &'static str, filter_name: &'static str, extensions: &'static [&'static str]) -> Self {
        // Every import takes a bare path; its command reads the whole last
        // part as one, so there is nothing to check by reading back.
        let cmd = command;
        Self {
            command,
            title,
            filter_name,
            extensions,
            target: None,
            build: Box::new(move |path, _| Ok(format!("{cmd} {path}"))),
            file: String::new(),
            message: None,
            closed: false,
        }
    }

    /// Ask which object the line names when the project has several; with
    /// none or one the command finds it itself, so there is no dropdown.
    pub(super) fn target(mut self, label: &'static str, names: Vec<String>) -> Self {
        if names.len() > 1 {
            self.target = Some(ImportTarget { label, names, index: 0 });
        }
        self
    }

    /// How a submitted file and target become the command line, read back
    /// with the command's parser so a line carrying another path or target
    /// is refused.
    pub(super) fn line(mut self, build: impl Fn(&str, Option<&str>) -> Result<String, String> + Send + 'static) -> Self {
        self.build = Box::new(build);
        self
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new(self.title).width(480.0).submit_label("Import");
        if let Some(m) = &self.message {
            d = d.with_control(DialogControl::InfoText { text: m.clone(), align_h: None });
        }
        d = d.with_control(DialogControl::FilePicker {
            id: "file".into(),
            label: "File:".into(),
            default_path: self.file.clone(),
            filter_name: self.filter_name.into(),
            extensions: self.extensions.iter().map(|e| e.to_string()).collect(),
            save: false,
        });
        if let Some(t) = &self.target {
            d = d.with_control(DialogControl::Choice {
                id: "target".into(),
                label: t.label.into(),
                options: t.names.clone(),
                default_index: t.index,
            });
        }
        d
    }
}

impl InteractiveCommand for ImportDialog {
    fn prompt(&self) -> String {
        format!("{}  Choose a file:", self.command)
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter that reaches the command while the dialog is open (such as
    /// the one ending a dispatched line) keeps the dialog; once answered it
    /// just ends.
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
        // Keep the submitted values: a refused dialog reopens showing them.
        if let Some(DialogValue::FilePath(p) | DialogValue::Text(p)) = values.get("file") {
            self.file = p.trim().to_owned();
        }
        if let Some(t) = &mut self.target {
            if let Some(DialogValue::Choice { index, .. }) = values.get("target") {
                if *index < t.names.len() {
                    t.index = *index;
                }
            }
        }
        if self.file.is_empty() {
            self.message = Some("Choose a file to import.".into());
            return CommandStep::NeedPoint;
        }
        let line = {
            let target = self.target.as_ref().map(|t| t.names[t.index].as_str());
            (self.build)(&self.file, target)
        };
        match line {
            Ok(line) => {
                self.closed = true;
                self.message = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.message = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// Test helpers shared by the command files' tests.
#[cfg(test)]
pub(super) mod testutil {
    use super::*;

    pub(crate) fn opts(s: &str) -> Vec<(String, String)> {
        split_args(s).0
    }

    pub(crate) fn line(sta: f64) -> Alignment {
        let pis = [Pi::new(Point::new(0.0, 0.0), None), Pi::new(Point::new(500.0, 0.0), None)];
        Alignment::new(&AlignmentData { sta_start: Some(sta), coord_geom: build::from_pis(&pis).unwrap(), ..Default::default() }).unwrap()
    }

    pub(crate) fn picked(then: impl PickTarget + 'static, command: &'static str) -> PickFirst {
        PickFirst { command, what: "an alignment", then: Box::new(then), picked: false }
    }


    pub(crate) fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(s) => s,
            _ => panic!("expected a Dispatch"),
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::common::testutil::{dispatched, line, picked};

    /// The fingerprints a table dialog's OK carries: FNV-1a 64, the standard
    /// vectors, and the trailing `EXPECT=`/`TABLE=` tokens split off the line.
    #[test]
    fn table_dialog_fingerprints_are_standard_and_split_off() {
        assert_eq!(fnv1a64(b"".iter().copied()), "cbf29ce484222325");
        assert_eq!(fnv1a64(b"a".iter().copied()), "af63dc4c8601ec8c");
        assert_eq!(fnv1a64(b"foobar".iter().copied()), "85944171f73967e8");
        let t = split_dialog_tokens("Main Road EXPECT=0123456789abcdef").unwrap();
        assert_eq!((t.args, t.expect.as_deref(), t.table.as_deref()), ("Main Road", Some("0123456789abcdef"), None));
        let t = split_dialog_tokens("Main Road EXPECT=0123456789abcdef TABLE=fedcba9876543210").unwrap();
        assert_eq!((t.args, t.expect.as_deref(), t.table.as_deref()), ("Main Road", Some("0123456789abcdef"), Some("fedcba9876543210")));
        let t = split_dialog_tokens("Main Road TABLE=fedcba9876543210 EXPECT=0123456789abcdef").unwrap();
        assert_eq!((t.args, t.expect.as_deref(), t.table.as_deref()), ("Main Road", Some("0123456789abcdef"), Some("fedcba9876543210")), "either order");
        let t = split_dialog_tokens("Main Road").unwrap();
        assert_eq!((t.args, t.expect, t.table), ("Main Road", None, None));
        assert!(split_dialog_tokens("Main Road EXPECT=").unwrap_err().contains("16-hex-digit"));
        assert!(split_dialog_tokens("Main Road EXPECT=xyz").is_err());
        assert!(split_dialog_tokens("Main Road TABLE=xyz").is_err());
        assert!(split_dialog_tokens("Main Road EXPECT=0123456789ABCDEf").is_ok(), "hex is read either case");
    }

    /// A refused dialog line removes the table file the dialog wrote, but
    /// not one edited since (its bytes differ from the `TABLE=` fingerprint).
    #[test]
    fn a_refused_dialog_line_removes_only_its_own_table_file() {
        let dir = civil_engine::test_support::TempDir::new("drop-table");
        let path = dir.join("a.pi.csv");
        std::fs::write(&path, "1,2\n").unwrap();
        let written = source_fingerprint(&[path.clone()]);
        std::fs::write(&path, "1,3\n").unwrap();
        let kept = drop_unapplied_table(&path, Some(&written));
        assert!(path.exists() && kept.contains("edited since"), "{kept}");
        let written = source_fingerprint(&[path.clone()]);
        let gone = drop_unapplied_table(&path, Some(&written));
        assert!(!path.exists() && gone.contains("was removed"), "{gone}");
        assert_eq!(drop_unapplied_table(&path, None), "", "a hand-typed line deletes nothing");
    }

    /// What the dispatcher sets for a selection of one alignment (a piece
    /// of it is `#A2`) and one profile view (`#77`).
    fn select_one_of_each() {
        use super::super::dialog_rules::{set_selection, Selection};
        set_selection(Selection { alignment: Some("Main".into()), alignment_pick: Some(Handle::from(0xA2u64)), view_pick: Some((Handle::from(0x77u64), "V1".into())), project: None, unread: false, ..Default::default() });
        set_selection_taken(false);
        take_run_next();
    }

    const USING: &str = "Using the selected alignment 'Main'.";

    /// A1, `PickAlignment`: with an alignment selected there is no "Select
    /// an alignment:" prompt. The line the pick would have dispatched is
    /// left to run, and one line says which alignment was taken.
    #[test]
    fn pick_alignment_takes_the_selected_alignment() {
        use super::super::profiles_hunt::TestHost;
        select_one_of_each();
        let mut host = TestHost::new();
        PickAlignment { command: "RD_ALIGNCHECK", args: String::new() }.start(&mut host);
        assert_eq!(host.interactive, 0, "no pick prompt");
        assert_eq!(host.infos, [USING]);
        assert_eq!(take_run_next().as_deref(), Some("RD_ALIGNCHECK #A2"));
        assert_eq!(take_run_next(), None, "the line runs once");
        // The arguments go before the alignment, as after a click.
        let mut host = TestHost::new();
        PickAlignment { command: "RD_ALIGNTABLE", args: "STYLE=x LIST".into() }.start(&mut host);
        assert_eq!((host.interactive, take_run_next().as_deref()), (0, Some("RD_ALIGNTABLE STYLE=x LIST #A2")));
    }

    /// The same step with nothing to take: no alignment selected, two of
    /// them selected (which one is not known), or the selection already
    /// used by this command. It asks, and says nothing.
    #[test]
    fn pick_alignment_asks_when_the_selection_does_not_answer() {
        use super::super::dialog_rules::{set_selection, Selection};
        use super::super::profiles_hunt::TestHost;
        let asks = |why: &str| {
            let mut host = TestHost::new();
            PickAlignment { command: "RD_ALIGNCHECK", args: String::new() }.start(&mut host);
            assert_eq!(host.interactive, 1, "{why}");
            assert_eq!(host.started[0].prompt(), "RD_ALIGNCHECK  Design Check \u{2013} Select an alignment:", "{why}");
            assert!(host.infos.is_empty() && take_run_next().is_none(), "{why}: {:?}", host.infos);
        };
        set_selection(Selection::default());
        asks("nothing selected");
        set_selection(Selection { alignment: Some("Main".into()), alignment_pick: None, ..Default::default() });
        asks("two alignments selected");
        set_selection(Selection { view_pick: Some((Handle::from(0x77u64), "V1".into())), ..Default::default() });
        asks("a profile view is not an alignment");
        select_one_of_each();
        set_selection_taken(true);
        asks("the selection answered already");
        set_selection_taken(false);
    }

    /// A1, `PickAlignmentThenPoint`: the selected alignment is the first
    /// pick, so the step opens on its point prompt and dispatches once, as
    /// after two clicks. With the point given (`AT=`) nothing is asked.
    #[test]
    fn pick_alignment_then_point_takes_the_selected_alignment() {
        use super::super::profiles_hunt::TestHost;
        select_one_of_each();
        let mut host = TestHost::new();
        PickAlignmentThenPoint::new("RD_PROFILEVIEW", "VEXAG=5".into(), "Pick the lower-left corner of the profile view:", false).start(&mut host);
        assert_eq!(host.infos, [USING]);
        assert_eq!(host.interactive, 1);
        let step = &mut host.started[0];
        assert_eq!(step.prompt(), "RD_PROFILEVIEW  Profile View \u{2013} Pick the lower-left corner of the profile view:");
        assert!(!step.needs_object_pick());
        assert_eq!(dispatched(step.on_point([500.0, -12.5, 0.0])), "RD_PROFILEVIEW VEXAG=5 #A2 AT=500:-12.5");
        assert_eq!(take_run_next(), None);

        let mut host = TestHost::new();
        PickAlignmentThenPoint::new("RD_PROFILEVIEW", "AT=1:2".into(), "", true).start(&mut host);
        assert_eq!((host.interactive, host.infos.len()), (0, 1), "the point is given: no prompt at all");
        assert_eq!(take_run_next().as_deref(), Some("RD_PROFILEVIEW AT=1:2 #A2"));

        // Enter at the corner keeps what RD_SECTIONVIEWS allows.
        let mut host = TestHost::new();
        let pick = PickAlignmentThenPoint::new("RD_SECTIONVIEWS", "COLS=3".into(), "corner", false);
        PickAlignmentThenPoint { enter_skips_point: true, ..pick }.start(&mut host);
        assert_eq!(dispatched(host.started[0].on_enter()), "RD_SECTIONVIEWS COLS=3 #A2");

        // The same step asking for a surface (RD_SURFLEGEND): an alignment
        // is not what it wants.
        let mut host = TestHost::new();
        let mut pick = PickAlignmentThenPoint::new("RD_SURFLEGEND", String::new(), "corner", false);
        pick.object = "a surface (a contour or its boundary)";
        pick.start(&mut host);
        assert!(host.infos.is_empty(), "{:?}", host.infos);
        assert_eq!(host.started[0].prompt(), "RD_SURFLEGEND  Analysis Legend \u{2013} Select a surface (a contour or its boundary):");
    }

    /// A1, `PickFirst` (the click loops: the PI tools, station/offset):
    /// the selected alignment is the object, and the loop opens on its own
    /// first prompt, carrying `#<handle>` as after a click.
    #[test]
    fn pick_first_takes_the_selected_alignment() {
        use super::super::profiles_hunt::TestHost;
        select_one_of_each();
        let mut host = TestHost::new();
        pick_first(&mut host, "RD_STAOFF", AN_ALIGNMENT, PickPoints::new(String::new(), None, "RD_STAOFF"));
        assert_eq!(host.infos, [USING]);
        assert_eq!(host.interactive, 1);
        let step = &mut host.started[0];
        assert!(!step.prompt().contains("Select an alignment") && step.prompt().starts_with("RD_STAOFF  "), "{}", step.prompt());
        assert!(!step.needs_object_pick());
        step.on_point([1.0, 2.0, 0.0]);
        assert_eq!(dispatched(step.on_enter()), "RD_STAOFF AT=1:2 #A2");
        assert_eq!(take_run_next(), None);
        // A surface loop is not answered by an alignment.
        let mut host = TestHost::new();
        pick_first(&mut host, "RD_SURFELEV", "a surface (a contour or its boundary)", PickPoints::new(String::new(), None, "RD_STAOFF"));
        assert!(host.infos.is_empty() && host.started[0].needs_object_pick());
    }

    /// A1, "Select a profile view (its grid)": a selected view is taken by
    /// the one-pick step (`PickView`) and by the click loops after a view
    /// pick, with its own line.
    #[test]
    fn view_picks_take_the_selected_profile_view() {
        use super::super::profiles_hunt::TestHost;
        select_one_of_each();
        let mut host = TestHost::new();
        PickView::for_test("RD_PVIMOVE", "FROM=10 AT=20").start(&mut host);
        assert_eq!(host.interactive, 0, "no pick prompt");
        assert_eq!(host.infos, ["Using the selected profile view 'V1'."]);
        assert_eq!(take_run_next().as_deref(), Some("RD_PVIMOVE FROM=10 AT=20 #77"));

        let mut host = TestHost::new();
        pick_first(&mut host, "RD_PVIINSERT", A_PROFILE_VIEW, PickViewPoints::new("RD_PVIINSERT", "NAME=FG".into()));
        assert_eq!(host.infos, ["Using the selected profile view 'V1'."]);
        let step = &mut host.started[0];
        assert!(!step.prompt().contains("Select a profile view"), "{}", step.prompt());
        step.on_point([1.0, 2.0, 0.0]);
        assert_eq!(dispatched(step.on_enter()), "RD_PVIINSERT XY=1:2 NAME=FG #77");

        // No view selected (or two): it asks.
        super::super::dialog_rules::set_selection(Default::default());
        let mut host = TestHost::new();
        PickView::for_test("RD_PVIMOVE", "").start(&mut host);
        assert_eq!(host.started[0].prompt(), "RD_PVIMOVE  Move PVI \u{2013} Select a profile view (its grid):");
    }

    /// No command starts one of these steps past [`start_pick`]: a new
    /// call site that hands the host a bare alignment or view pick would
    /// ignore the selection again.
    #[test]
    fn every_alignment_and_view_pick_starts_through_the_shared_step() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands");
        let mut direct = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let text = std::fs::read_to_string(&path).unwrap();
            for (n, line) in text.lines().enumerate() {
                let hands_over = ["PickAlignment {", "PickAlignment::", "PickAlignmentThenPoint", "PickView {", "PickFirst::new"].iter().any(|step| line.contains(&format!("polished(Box::new({step}")));
                if hands_over {
                    direct.push(format!("{}:{}", path.file_name().unwrap().to_string_lossy(), n + 1));
                }
            }
        }
        direct.sort();
        // The one left is `alignment_or_pick`'s own fall-back, after it
        // has asked the selection itself.
        assert_eq!(direct.len(), 1, "{direct:?}");
        assert!(direct[0].starts_with("common.rs:"), "{direct:?}");
    }

    /// The bare RD_PROFILEVIEW chain: alignment pick, then the corner, then
    /// one Dispatch carrying both (no Dispatch may open a second prompt).
    #[test]
    fn pick_alignment_then_point_dispatches_once() {
        let mut c = PickAlignmentThenPoint::new("RD_PROFILEVIEW", "VEXAG=5".into(), "Pick the lower-left corner of the profile view:", false);
        assert!(c.needs_object_pick());
        assert_eq!(c.prompt(), "RD_PROFILEVIEW  Select an alignment:");
        assert!(matches!(c.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]), CommandStep::NeedPoint));
        assert!(!c.needs_object_pick());
        assert_eq!(c.prompt(), "RD_PROFILEVIEW  Pick the lower-left corner of the profile view:");
        match c.on_point([500.0, -12.5, 0.0]) {
            CommandStep::Dispatch(s) => assert_eq!(s, "RD_PROFILEVIEW VEXAG=5 #A2 AT=500:-12.5"),
            _ => panic!("expected one Dispatch"),
        }
        // AT= already given: the pick is the last step.
        let mut c = PickAlignmentThenPoint::new("RD_PROFILEVIEW", "AT=1:2".into(), "", true);
        match c.on_object_pick(Handle::from(0x1Fu64), [0.0; 3]) {
            CommandStep::Dispatch(s) => assert_eq!(s, "RD_PROFILEVIEW AT=1:2 #1F"),
            _ => panic!("expected a Dispatch"),
        }
        // The dispatched line parses back to the handle and the corner.
        let (opts, hex, rest) = split_args("VEXAG=5 #A2 AT=500:-12.5");
        assert_eq!(hex.as_deref(), Some("A2"));
        assert!(rest.is_empty());
        assert!(opts.contains(&("AT".into(), "500:-12.5".into())));
        // Enter after the pick: only where the command allows it (RD_SECTIONVIEWS).
        let mut c = PickAlignmentThenPoint::new("RD_PROFILEVIEW", String::new(), "corner", false);
        assert!(matches!(c.on_enter(), CommandStep::Cancel));
        c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]);
        assert!(matches!(c.on_enter(), CommandStep::Cancel));
        let pick = PickAlignmentThenPoint::new("RD_SECTIONVIEWS", "COLS=3".into(), "corner", false);
        let mut c = PickAlignmentThenPoint { enter_skips_point: true, ..pick };
        c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]);
        match c.on_enter() {
            CommandStep::Dispatch(s) => assert_eq!(s, "RD_SECTIONVIEWS COLS=3 #A2"),
            _ => panic!("expected a Dispatch"),
        }
    }

    /// The click loops after an object pick: one interactive, the clicks
    /// held, and one Dispatch at Enter with a line per click naming `#H`.
    #[test]
    fn pick_first_then_loop_dispatches_once() {
        let mut c = picked(PickPoints::new(String::new(), None, "RD_STAOFF"), "RD_STAOFF");
        assert_eq!(c.prompt(), "RD_STAOFF  Select an alignment:");
        assert!(c.needs_object_pick());
        assert!(matches!(c.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]), CommandStep::NeedPoint));
        assert!(!c.needs_object_pick());
        assert_eq!(c.prompt(), "RD_STAOFF  the selected alignment: pick point 1, Enter to list them:");
        assert!(c.on_cursor_move([1.0, 2.0, 0.0]).is_empty());
        assert!(matches!(c.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(c.on_point([3.0, 4.5, 0.0]), CommandStep::NeedPoint));
        assert_eq!(dispatched(c.on_enter()), "RD_STAOFF AT=1:2 #A2\nRD_STAOFF AT=3:4.5 #A2");
        // Each line parses back to the handle and the point.
        let (opts, hex, rest) = split_args("AT=3:4.5 #A2");
        assert_eq!((hex.as_deref(), rest.as_str()), (Some("A2"), ""));
        assert_eq!(xy_point("AT", &opts[0].1).unwrap(), Point::new(4.5, 3.0));
        // Esc/Enter before the object: nothing runs.
        let mut c = picked(PickPoints::new(String::new(), None, "RD_STAOFF"), "RD_STAOFF");
        assert!(matches!(c.on_enter(), CommandStep::Cancel));

        // Named alignment: the preview works, no clicks = nothing to run.
        let mut c = PickPoints::new("Main St".into(), Some(line(0.0)), "RD_STAOFF");
        assert_eq!(c.on_cursor_move([5.0, 100.0, 0.0]).len(), 1);
        // With a readout height, the station and offset are stroked too.
        let mut live = PickPoints::new("Main St".into(), Some(line(0.0)), "RD_STAOFF").with_readout(1.0);
        assert!(live.on_cursor_move([5.0, 100.0, 0.0]).len() > 8, "the line and the readout's strokes");
        assert!(matches!(c.on_enter(), CommandStep::Done));
        c.on_point([5.0, 100.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_STAOFF AT=5:100 Main St");
        // RD_ALIGNINQ is one point: it dispatches at the click.
        let mut c = PickPoints::new("Main".into(), None, "RD_ALIGNINQ");
        assert_eq!(dispatched(c.on_point([5.0, 100.0, 0.0])), "RD_ALIGNINQ AT=5:100 Main");

        // Surface edits after a surface pick.
        let mut c = picked(PickSurfaceEdit::new("RD_SURFADDPT", "Z=12.5".into(), String::new()), "RD_SURFADDPT");
        c.on_object_pick(Handle::from(0x3Cu64), [0.0; 3]);
        c.on_point([10.0, 20.0, 0.0]);
        c.on_point([11.0, 21.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_SURFADDPT AT=10:20 Z=12.5 #3C\nRD_SURFADDPT AT=11:21 Z=12.5 #3C");
        // A click on the last mark takes that click back (D4): its line
        // goes with it, the prompt says so, and the mark is red there.
        let mut c = PickSurfaceEdit::new("RD_SURFDELPT", String::new(), "EG".into());
        c.on_point([10.0, 20.0, 0.0]);
        c.on_point([30.0, 20.0, 0.0]);
        assert!(c.prompt().contains("2 picked (click the last mark again to remove it)"), "{}", c.prompt());
        let red = |w: &Vec<PreviewWire>| w.iter().filter(|w| matches!(w, PreviewWire::Polyline { color: Some(c), .. } if *c == crate::station_pick::REFUSED)).count();
        assert_eq!((red(&c.on_cursor_move([30.1, 20.0, 0.0])), red(&c.on_cursor_move([50.0, 20.0, 0.0]))), (2, 0));
        c.on_point([30.1, 20.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_SURFDELPT AT=10:20 EG");
        let mut c = picked(PickSurfacePoints::new(String::new()), "RD_SURFELEV");
        c.on_object_pick(Handle::from(0x3Cu64), [0.0; 3]);
        assert!(matches!(c.on_enter(), CommandStep::Done));

        // Breaklines: the surface, then polylines (twice the same one counts once).
        let mut c = picked(PickBreakline::new(String::new(), "TYPE=WALL HEIGHT=2 SIDE=LEFT".into()), "RD_SURFBREAK");
        c.on_object_pick(Handle::from(0x3Cu64), [0.0; 3]);
        assert!(c.needs_object_pick());
        c.on_object_pick(Handle::from(0x51u64), [0.0; 3]);
        c.on_object_pick(Handle::from(0x52u64), [0.0; 3]);
        c.on_object_pick(Handle::from(0x51u64), [0.0; 3]);
        assert_eq!(dispatched(c.on_enter()), "RD_SURFBREAK PL=51,52 TYPE=WALL HEIGHT=2 SIDE=LEFT #3C");

        // Station/offset labels: all points on one line.
        let mut c = picked(PickStaOff::with_maxoff(String::new(), 500.0), "RD_STAOFFLABEL");
        c.on_object_pick(Handle::from(0xA2u64), [0.0; 3]);
        c.on_point([1.0, 2.0, 0.0]);
        c.on_point([3.0, 4.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_STAOFFLABEL MAXOFF=500 AT=1,2;3,4 #A2");
        // The last label point is taken back by a click on its mark.
        let mut c = PickStaOff::with_maxoff("Main".into(), 500.0);
        c.on_point([1.0, 2.0, 0.0]);
        c.on_point([30.0, 4.0, 0.0]);
        c.on_point([30.0, 4.2, 0.0]);
        assert!(c.prompt().contains("pick label point 2 (click the last mark again to remove it)"), "{}", c.prompt());
        assert_eq!(dispatched(c.on_enter()), "RD_STAOFFLABEL MAXOFF=500 AT=1,2 Main");
    }

    /// The profile-view tools after a view pick send plan points (XY=,
    /// FROMXY=, XYS=); the command converts them with the view's frame.
    #[test]
    fn view_picks_dispatch_once() {
        let pv = |cmd| PickFirst { command: cmd, what: "a profile view (its grid)", then: Box::new(PickViewPoints::new(cmd, "NAME=FG".into())), picked: false };
        let mut c = pv("RD_PVIINSERT");
        assert_eq!(c.prompt(), "RD_PVIINSERT  Select a profile view (its grid):");
        c.on_object_pick(Handle::from(0x77u64), [0.0; 3]);
        c.on_point([1.0, 2.0, 0.0]);
        c.on_point([3.0, 4.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_PVIINSERT XY=1:2 NAME=FG #77\nRD_PVIINSERT XY=3:4 NAME=FG #77");
        let mut c = pv("RD_PVIMOVE");
        c.on_object_pick(Handle::from(0x77u64), [0.0; 3]);
        c.on_point([1.0, 2.0, 0.0]);
        assert_eq!(c.prompt(), "RD_PVIMOVE  selected view: pick the new location of the PVI:");
        c.on_point([3.0, 4.0, 0.0]);
        assert_eq!(dispatched(c.on_enter()), "RD_PVIMOVE FROMXY=1:2 XY=3:4 NAME=FG #77");
        let mut c = pv("RD_PVI");
        c.on_object_pick(Handle::from(0x77u64), [0.0; 3]);
        c.on_point([1.0, 2.0, 0.0]);
        assert!(matches!(c.on_enter(), CommandStep::Cancel));
        c.on_point([3.0, 4.0, 0.0]);
        assert_eq!(c.on_cursor_move([5.0, 6.0, 0.0]).len(), 2);
        assert_eq!(dispatched(c.on_enter()), "RD_PVI XYS=1:2/3:4 NAME=FG #77");
    }

    #[test]
    fn point_pick_list() {
        let v = point_picks("1,2; 3,4,5.5;").unwrap();
        assert_eq!(v, [(Point::new(2.0, 1.0), None), (Point::new(4.0, 3.0), Some(5.5))]);
        assert!(point_picks("1").is_err() && point_picks("1,2,3,4").is_err() && point_picks("a,b").is_err());
    }

    #[test]
    fn civil_no_open() {
        assert!(!no_open(None) && !no_open(Some("".into())) && no_open(Some("1".into())));
    }

    /// The launch gate is shut in the test build with no `CIVIL_NO_OPEN` set:
    /// the hunt tests reach the opener, and nothing may start an `xdg-open`
    /// window on the user's screen (nor a `soffice` that holds the cargo
    /// lock). Every launch site goes through this gate.
    #[test]
    fn tests_never_launch_programs() {
        assert!(launch_blocked(None), "cargo test must not launch anything");
        assert!(launch_blocked(Some("".into())));
        assert!(launch_blocked(Some("1".into())));
    }

    fn import_dialog() -> ImportDialog {
        ImportDialog::new("RD_SURFDEM", "New Surface: From DEM File", "ESRI ASCII grids", &["asc"])
    }

    fn submitted_file(value: DialogValue) -> DialogResponse {
        DialogResponse::Submitted(std::collections::HashMap::from([("file".to_string(), value)]))
    }

    fn import_dialog_def(d: &ImportDialog) -> DialogDef {
        d.modal_dialog().expect("the dialog is open")
    }

    #[test]
    fn a_bare_import_offers_a_file_picker() {
        let d = import_dialog();
        assert_eq!(d.prompt(), "RD_SURFDEM  Choose a file:");
        let def = import_dialog_def(&d);
        match def.rows.iter().flat_map(|r| &r.controls).find(|c| matches!(c, DialogControl::FilePicker { .. })) {
            Some(DialogControl::FilePicker { id, filter_name, extensions, save, .. }) => {
                assert_eq!(id, "file");
                assert_eq!(filter_name, "ESRI ASCII grids");
                assert_eq!(extensions.iter().map(String::as_str).collect::<Vec<_>>(), ["asc"]);
                assert!(!save);
            }
            _ => panic!("expected a FilePicker"),
        }
    }

    #[test]
    fn a_chosen_file_dispatches_the_typed_command_and_closes_the_dialog() {
        for value in [DialogValue::FilePath("/tmp/ground.asc".into()), DialogValue::Text(" /tmp/ground.asc ".into())] {
            let mut d = import_dialog();
            match d.on_dialog_response(submitted_file(value)) {
                CommandStep::Dispatch(line) => assert_eq!(line, "RD_SURFDEM /tmp/ground.asc"),
                other => panic!("expected a Dispatch, got {other:?}"),
            }
            assert!(d.modal_dialog().is_none(), "the dialog closes after a dispatch");
            assert!(matches!(d.on_enter(), CommandStep::Done));
        }
    }

    #[test]
    fn a_submission_with_no_file_reopens_the_dialog_with_a_hint() {
        let mut d = import_dialog();
        assert!(matches!(d.on_dialog_response(submitted_file(DialogValue::FilePath("  ".into()))), CommandStep::NeedPoint));
        let def = d.modal_dialog().expect("the dialog is still open");
        assert!(def.rows.iter().flat_map(|r| &r.controls).any(
            |c| matches!(c, DialogControl::InfoText { text, .. } if text == "Choose a file to import.")
        ));
        assert!(matches!(d.on_enter(), CommandStep::NeedPoint), "an Enter keeps the open dialog");
    }

    #[test]
    fn cancel_closes_the_import_dialog_without_dispatching() {
        let mut d = import_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
    }

    fn targeted_import_dialog() -> ImportDialog {
        ImportDialog::new("RD_SURFDEM", "New Surface: From DEM File", "ESRI ASCII grids", &["asc"])
            .line(|path, target| match target {
                Some(t) => Ok(format!("RD_SURFDEM {t} FILE={path}")),
                None => Err("Choose a surface.".into()),
            })
            .target("Surface:", vec!["EG".into(), "Finished Grade".into()])
    }

    fn submitted(values: &[(&str, DialogValue)]) -> DialogResponse {
        DialogResponse::Submitted(values.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
    }

    #[test]
    fn a_target_dropdown_lists_the_objects_and_keeps_the_choice() {
        let mut d = targeted_import_dialog();
        let def = import_dialog_def(&d);
        match def.rows.iter().flat_map(|r| &r.controls).find(|c| matches!(c, DialogControl::Choice { .. })) {
            Some(DialogControl::Choice { id, label, options, default_index }) => {
                assert_eq!(id, "target");
                assert_eq!(label, "Surface:");
                assert_eq!(options, &["EG".to_string(), "Finished Grade".to_string()]);
                assert_eq!(*default_index, 0);
            }
            _ => panic!("expected a Choice"),
        }
        let file = DialogValue::FilePath("/tmp/ground.asc".into());
        let choice = DialogValue::Choice { index: 1, text: "Finished Grade".into() };
        match d.on_dialog_response(submitted(&[("file", file), ("target", choice)])) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_SURFDEM Finished Grade FILE=/tmp/ground.asc"),
            other => panic!("expected a Dispatch, got {other:?}"),
        }
        assert!(d.modal_dialog().is_none());
    }

    #[test]
    fn one_object_needs_no_dropdown() {
        for names in [vec!["EG".to_string()], Vec::new()] {
            let d = ImportDialog::new("RD_SURFDEM", "New Surface: From DEM File", "ESRI ASCII grids", &["asc"]).target("Surface:", names);
            let def = import_dialog_def(&d);
            assert!(!def.rows.iter().flat_map(|r| &r.controls).any(|c| matches!(c, DialogControl::Choice { .. })));
        }
    }

    /// A builder that refuses the line ("the command would not read the
    /// values back") keeps the dialog open with what was submitted.
    #[test]
    fn a_refused_line_reopens_with_the_values() {
        let mut d = ImportDialog::new("RD_SURFDEM", "New Surface: From DEM File", "ESRI ASCII grids", &["asc"])
            .line(|path, _| {
                if path.contains("bad") {
                    Err("That file name can't be typed.".into())
                } else {
                    Ok(format!("RD_SURFDEM {path}"))
                }
            })
            .target("Surface:", vec!["EG".into(), "Finished Grade".into()]);
        let file = DialogValue::FilePath("/tmp/bad.asc".into());
        let choice = DialogValue::Choice { index: 1, text: "Finished Grade".into() };
        assert!(matches!(d.on_dialog_response(submitted(&[("file", file), ("target", choice)])), CommandStep::NeedPoint));
        let def = import_dialog_def(&d);
        let controls: Vec<_> = def.rows.iter().flat_map(|r| &r.controls).collect();
        assert!(controls.iter().any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "That file name can't be typed.")));
        assert!(controls.iter().any(|c| matches!(c, DialogControl::FilePicker { default_path, .. } if default_path == "/tmp/bad.asc")));
        assert!(controls.iter().any(|c| matches!(c, DialogControl::Choice { default_index, .. } if *default_index == 1)));
        // A path the builder takes dispatches.
        let file = DialogValue::FilePath("/tmp/good.asc".into());
        match d.on_dialog_response(submitted(&[("file", file)])) {
            CommandStep::Dispatch(line) => assert_eq!(line, "RD_SURFDEM /tmp/good.asc"),
            other => panic!("expected a Dispatch, got {other:?}"),
        }
    }

    /// Bad typed arguments: a coordinate or station is refused with a
    /// message, never accepted as `NaN`/`inf` and never a panic.
    #[test]
    fn bad_typed_numbers_are_refused() {
        for v in ["", " ", "1", "1,", ",2", "a,b", "1;2", "1,2,3", "NaN,2", "inf,1", "1,NaN", "-inf,1", "1e400,2", "١,٢"] {
            assert!(xy_point("AT", v).is_err(), "xy_point('{v}')");
        }
        assert_eq!(xy_point("AT", " 10 , 20 ").unwrap(), Point::new(20.0, 10.0));
        for v in ["", "+", "nan", "NaN", "inf", "-inf", "1e400", "one", "'"] {
            assert!(parse_station(v).is_err(), "parse_station('{v}')");
        }
        assert_eq!(parse_station("1+234.5").unwrap(), 1234.5);
        assert_eq!(parse_station("1234.5").unwrap(), 1234.5);
        // AT=<x>:<y> <name>: a picked point is finite and has a name.
        for v in ["AT=", "AT=1:2", "AT=NaN:1 A", "AT=1:inf A", "AT=1e400:2 A", "AT=1 A", "AT=a:2 A"] {
            assert!(parse_at(v).is_err(), "parse_at('{v}')");
        }
        assert_eq!(parse_at("AT=1:2 Main St").unwrap(), Some((Point::new(2.0, 1.0), "Main St")));
        assert_eq!(parse_at("Main St").unwrap(), None);
        // The line splitter never panics on stray separators and keeps the
        // parts it knows: options, a #handle, and the rest as a name.
        for v in ["", " ", "=", "==", "A=", "=1", "#", "#zz", "%%%", "\u{feff}", "é=1", "--", "A==B", "A=B=C"] {
            let _ = split_args(v);
        }
        let (opts, hex, rest) = split_args("A==B #F00 Name With Spaces");
        assert_eq!(opts, [("A".to_string(), "=B".to_string())]);
        assert_eq!(hex.as_deref(), Some("F00"));
        assert_eq!(rest, "Name With Spaces");
    }

    #[test]
    fn a_typed_name_is_trimmed_and_a_blank_one_refused() {
        assert_eq!(spaced_name("_Curb__NE_").unwrap(), "Curb NE");
        assert!(spaced_name("_").is_err());
        assert!(spaced_name("").is_err());
    }
}

/// The rectangle between a picked first corner and the cursor, drawn while
/// the opposite corner of an area box is picked (RD_IMAGERY, RD_TERRAIN,
/// RD_LASIMPORT). OCS's Ortho (F8) still locks the pick itself: the host
/// frees only its own window-corner steps.
pub(super) fn corner_box_preview(a: [f64; 2], pt: [f64; 3]) -> Vec<ocs_plugin_api::host::PreviewWire> {
    let (x0, y0, x1, y1) = (a[0], a[1], pt[0], pt[1]);
    vec![ocs_plugin_api::host::PreviewWire::new(vec![[x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0], [x0, y1, 0.0], [x0, y0, 0.0]])]
}

#[cfg(test)]
mod corner_box_tests {
    #[test]
    fn the_corner_preview_is_a_closed_rectangle() {
        let w = super::corner_box_preview([0.0, 0.0], [10.0, 5.0, 0.0]);
        assert_eq!(w.len(), 1);
        let ocs_plugin_api::host::PreviewWire::Polyline { points: pts, .. } = &w[0] else { panic!("a polyline") };
        assert_eq!(pts.len(), 5);
        assert_eq!(pts[0], pts[4], "closed");
        assert_eq!(pts[2], [10.0, 5.0, 0.0], "the cursor is the opposite corner");
    }
}

#[cfg(test)]
mod batch15_tests {
    use super::*;

    /// A19: one helper for "n things".
    #[test]
    fn plural_adds_an_s_except_for_one() {
        assert_eq!(plural(1, "alignment"), "1 alignment");
        assert_eq!(plural(0, "alignment"), "0 alignments");
        assert_eq!(plural(24, "design check failure"), "24 design check failures");
        assert_eq!(plural(1u32, "curve"), "1 curve");
        assert_eq!(format!("{} {} left out", plural(1, "sample line"), one_or(1, "is", "are")), "1 sample line is left out");
        assert_eq!(format!("{} {} left out", plural(3, "sample line"), one_or(3, "is", "are")), "3 sample lines are left out");
    }

    /// A18: a refusal lists eight names, then says how many more.
    #[test]
    fn a_long_list_of_names_in_a_refusal_is_cut_at_eight() {
        let names: Vec<String> = (1..=44).map(|i| format!("FG-{i}")).collect();
        let long = format!("No profile named 'N1000-MOD FG-MOD' (profiles: {}).", names.join(", "));
        assert_eq!(cap_name_lists(&long), "No profile named 'N1000-MOD FG-MOD' (profiles: FG-1, FG-2, FG-3, FG-4, FG-5, FG-6, FG-7, FG-8 \u{2026} and 36 more).");
        // No lead word, and a name with brackets of its own.
        let nine = "No corridor 'X' (A, B (old), C, D, E, F, G, H, I)";
        assert_eq!(cap_name_lists(nine), "No corridor 'X' (A, B (old), C, D, E, F, G, H \u{2026} and 1 more)");
        // Eight or fewer, and text outside brackets, stay as they are.
        for same in ["No surface named 'X' in project 'P' (surfaces: A, B, C, D, E, F, G, H)", "a, b, c, d, e, f, g, h, i, j", "AT (0+100.000) is in the gap (0+050.000 to 0+150.000); change AT= (RD_PVIINSERT)", "an open ( bracket, a, b, c, d, e, f, g, h, i"] {
            assert_eq!(cap_name_lists(same), same);
        }
        // Through a command's refusal.
        let mut host = crate::commands::profiles_hunt::TestHost::new();
        report(&mut host, |_| Err(long.clone()));
        assert!(host.errors[0].ends_with("FG-8 \u{2026} and 36 more)."), "{:?}", host.errors);
    }

    /// A18: a value in quotes is one value; the words of a name with spaces
    /// typed bare still join the name, and the refusal then says how to
    /// type them.
    #[test]
    fn a_name_with_spaces_after_a_key_is_quoted_and_a_bare_one_says_so() {
        let (opts, _, name) = split_args("11th Avenue PROFILE=\"Design CL\" ASSEMBLY=Basic_Road SURF=\"EG\"");
        assert_eq!(opts, [("PROFILE".to_string(), "Design CL".to_string()), ("ASSEMBLY".to_string(), "Basic_Road".to_string()), ("SURF".to_string(), "EG".to_string())]);
        assert_eq!(name, "11th Avenue");
        // Not a clean pair of quotes: as typed.
        let (opts, _, name) = split_args("Road D=\"never closed");
        assert_eq!((opts, name.as_str()), (vec![("D".to_string(), "\"never".to_string())], "Road closed"));
        let (opts, _, _) = split_args("Road SIZE=6\" D=\"\"");
        assert_eq!(opts, [("SIZE".to_string(), "6\"".to_string()), ("D".to_string(), "\"\"".to_string())]);

        let args = "11th Avenue PROFILE=Design CL ASSEMBLY=Basic_Road SURF=_Existing Ground";
        let hint = spaced_name_hint(args, "No alignment named '11th Avenue CL Ground' in project 'Cad_Test'").unwrap();
        assert_eq!(hint, " If PROFILE= is a name with spaces, put it in quotes or use _: PROFILE=\"Design CL\" or PROFILE=Design_CL.");
        // No word after a key, a refusal about something else, a quoted value: no hint.
        assert_eq!(spaced_name_hint("11th Avenue PROFILE=Design", "No alignment named '11th Avenue' in project 'P'"), None);
        assert_eq!(spaced_name_hint(args, "No assembly 'Basic Road'"), None);
        assert_eq!(spaced_name_hint("Main PROFILE=\"Design CL\"", "No alignment named 'Main' in project 'P'"), None);

        // Through a command: the refusal carries the hint.
        set_running("RD_CORRIDOR", "Main Road PROFILE=Design CL");
        let mut host = crate::commands::profiles_hunt::TestHost::new();
        report(&mut host, |_| Err("No alignment named 'Main Road CL' in project 'P'".into()));
        set_running("", "");
        assert!(host.errors[0].ends_with("in project 'P'. If PROFILE= is a name with spaces, put it in quotes or use _: PROFILE=\"Design CL\" or PROFILE=Design_CL."), "{:?}", host.errors);
    }
}
