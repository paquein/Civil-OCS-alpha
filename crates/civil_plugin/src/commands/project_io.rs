//! Project, coordinate system and LandXML import/export commands.

use super::*;
use civil_engine::coords::CoordSystem;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// `RD_PROJECT` opens the Project dialog; `RD_PROJECT <name>` creates or opens
/// one and makes it current (and links the drawing to it). `SCALE=` and
/// `PAPER=` set the project's drawn-text size; with no name they change the
/// current project.
pub fn project(host: &mut dyn HostApi, args: &str) {
    let (opts, hex, name) = split_args(args);
    if args.is_empty() {
        open_project_dialog(host, None);
        return;
    }
    // The button whose press opened the dialog this line comes from, if any.
    let again = take_press_again(args);
    report(host, |host| {
        if let Some(h) = hex {
            return Err(format!("RD_PROJECT does not take a pick (got #{h})."));
        }
        let (mut scale, mut paper, mut draw) = (None, None, None);
        for (key, value) in &opts {
            match key.as_str() {
                "SCALE" => scale = Some(parse_scale(value)?),
                "PAPER" => paper = Some(parse_paper(value)?),
                "DRAW" => draw = Some(DrawKind::parse(value)?),
                _ => return Err(format!("Unknown option '{key}' (SCALE=1:n, PAPER=<mm>, DRAW=<kinds>, or a project name).")),
            }
        }
        let sizing = scale.is_some() || paper.is_some();
        let mut settings = Settings::load();
        let root = settings.projects_root.clone();
        if name.trim().is_empty() {
            if !sizing && draw.is_none() {
                return Err("Name the project: RD_PROJECT <name> [SCALE=1:n] [PAPER=<mm>] [DRAW=<kinds>].".into());
            }
            // Options alone change (or draw) the current project.
            let p = project::current(host)?;
            if sizing {
                let t = with_size(&p, scale, paper)?;
                host.push_info(&format!("Civil-OCS: project '{}' text is {} mm on paper at 1:{} = {} m in the drawing.", p.name, t.paper_mm, t.scale, t.height()));
            }
            if let Some(kinds) = &draw {
                draw_project(host, &p, kinds);
            }
            return Ok(());
        }
        // The exact existing name first, then one matching ignoring case
        // (`test` opens `Test`); two project folders can differ only by case
        // on Linux, and an inexact name that fits both is refused rather
        // than opening one of them and writing into the wrong copy.
        let (p, created) = match existing_project(&Project::list(&root), name.trim())? {
            Some(found) => (Project::open(&root, &found)?, false),
            None => (Project::create(&root, name.trim())?, true),
        };
        settings.current_project = Some(p.name.clone());
        settings.save()?;
        host.push_undo(&undo_cmd("RD_PROJECT"));
        if let Err(e) = project::set_drawing_project(host, &p.name) {
            host.push_error(&format!("Civil-OCS: could not store the project in the drawing: {e}"));
        } else {
            host.set_dirty();
        }
        let t = with_size(&p, scale, paper)?;
        // B17a: an opened project is one short line. Where it is and how
        // its text is sized are said for a new project, and the text size
        // again whenever SCALE= or PAPER= changed it.
        let text = format!(" Text is {} mm on paper at 1:{} = {} m in the drawing.", t.paper_mm, t.scale, t.height());
        let mut line = if created { format!("Civil-OCS: Created project '{}' ({}).{text}", p.name, p.dir.display()) } else { format!("Civil-OCS: Opened '{}'.", p.name) };
        if !created && sizing {
            line.push_str(&text);
        }
        // A2.1: the dialog was opened by another button's press. That
        // command was not run and is not run from here (its next step may
        // be a pick, which the host does not start from a dialog's OK).
        if let Some(pressed) = &again {
            line.push(' ');
            line.push_str(&press_again(pressed));
        }
        host.push_info(&line);
        // Data references whose source changed or is gone: one line.
        if let Some(note) = super::dataref_stale_note(&p) {
            host.push_info(&note);
        }
        if let Some(kinds) = &draw {
            // `RD_PROJECT <name> DRAW=`: opened and drawn in one line
            // (B17b: what **Draw the project?** dispatches on Draw).
            draw_project(host, &p, kinds);
        } else if again.is_none() {
            // An empty project starts with the survey; one that holds
            // objects is drawn from the Project Browser's ticks.
            if created || holds_nothing(&p) {
                next_in_job(host, "RD_PROJECT");
            } else {
                // The panel is open from the start and its button is a
                // toggle: named alone, the line would have the user hide it.
                next_step(host, &format!("tick what to draw in the Project Browser ({} shows it if it is closed)", ribbon_path("RD_PANELCIVIL")));
            }
        }
        Ok(())
    });
}

/// Nothing to draw yet: no points, surfaces or alignments.
fn holds_nothing(p: &Project) -> bool {
    p.alignments().is_empty() && p.surfaces().is_empty() && p.points().map_or(true, |s| s.points.is_empty())
}

/// The Project dialog: for a bare `RD_PROJECT`, and for any other command
/// run bare with no project open (`pressed`, its command line; see
/// [`super::project_door`]).
pub(crate) fn open_project_dialog(host: &mut dyn HostApi, pressed: Option<String>) {
    let settings = Settings::load();
    let names = Project::list(&settings.projects_root);
    let current = project::current(host).ok().map(|p| p.name);
    let root = settings.projects_root.display().to_string();
    // B17b: read now, while there is a host to ask. The dialog's answer
    // has none, and the offer must be made from that answer: the second
    // dialog is this command's own next step, never a dispatched line's.
    let empty = pressed.is_none() && empty_drawing(host);
    host.start_interactive(crate::commands::polished(Box::new(ProjectDialog { names, current, root, folder: settings.projects_root.clone(), pressed, empty, draw: None, closed: false })));
}

/// Whether the drawing shows no Civil object yet: no tagged entity on the
/// layers alignments, surfaces, points, profile views and corridors are
/// drawn on. One entity per layer is asked for; a host that cannot answer
/// the query (a mock, an older host) is read entity by entity.
fn empty_drawing(host: &mut dyn HostApi) -> bool {
    use crate::draw::{LAYER_ALIGN, LAYER_POINTS, LAYER_TOPO_BNDY, LAYER_TOPO_MAJOR, LAYER_TOPO_MINOR, LAYER_TOPO_TIN};
    let layers = [LAYER_ALIGN, LAYER_TOPO_MAJOR, LAYER_TOPO_MINOR, LAYER_TOPO_TIN, LAYER_TOPO_BNDY, LAYER_POINTS, crate::pview::LAYER_PROF_GRID, crate::sview::LAYER_CORR_FEAT];
    for layer in layers {
        let query = serde_json::json!({"layer": layer, "xdata_app": draw::XDATA_APP, "offset": 0, "limit": 1});
        match host.query_entities(&query.to_string()) {
            Ok(page) if page.entities.is_empty() => {}
            Ok(_) => return false,
            Err(_) => return draw::tagged_on_layers(host, &layers).is_empty(),
        }
    }
    true
}

/// The press a Project dialog was opened for, kept from the dialog's OK to
/// the `RD_PROJECT <name>` line it dispatches: `(that line's arguments,
/// the pressed command line)`. The dialog's answer has no host to say it
/// through, and the dispatched line stays the plain typed form.
static PRESS_AGAIN: std::sync::Mutex<Option<(String, String)>> = std::sync::Mutex::new(None);

/// The pressed command line left for `RD_PROJECT <args>`, taken once. A
/// note left for another name (its line never arrived) is dropped.
fn take_press_again(args: &str) -> Option<String> {
    let note = PRESS_AGAIN.lock().unwrap_or_else(|e| e.into_inner()).take();
    note.filter(|(name, _)| name == args).map(|(_, pressed)| pressed)
}

/// What **Draw the project?** and `RD_PROJECT DRAW=` draw, in the order
/// they are offered and drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum DrawKind {
    Alignments,
    Surfaces,
    Points,
    Views,
    Corridors,
}

impl DrawKind {
    const ALL: [DrawKind; 5] = [DrawKind::Alignments, DrawKind::Surfaces, DrawKind::Points, DrawKind::Views, DrawKind::Corridors];

    /// The word of `DRAW=` and of the dialog's tick id.
    fn word(self) -> &'static str {
        match self {
            DrawKind::Alignments => "ALIGNMENTS",
            DrawKind::Surfaces => "SURFACES",
            DrawKind::Points => "POINTS",
            DrawKind::Views => "VIEWS",
            DrawKind::Corridors => "CORRIDORS",
        }
    }

    fn label(self) -> &'static str {
        match self {
            DrawKind::Alignments => "Alignments",
            DrawKind::Surfaces => "Surfaces",
            DrawKind::Points => "Points",
            DrawKind::Views => "Profile views",
            DrawKind::Corridors => "Corridors",
        }
    }

    /// How many of this kind `p` holds.
    fn count(self, p: &Project) -> usize {
        match self {
            DrawKind::Alignments => p.alignments().len(),
            DrawKind::Surfaces => p.surfaces().len(),
            DrawKind::Points => p.points().map_or(0, |s| s.points.len()),
            DrawKind::Views => p.profile_views().len(),
            DrawKind::Corridors => p.corridors().len(),
        }
    }

    /// `DRAW=*` (everything) or a comma list of kinds, in the fixed order.
    fn parse(value: &str) -> Result<Vec<DrawKind>, String> {
        if value == "*" || value.eq_ignore_ascii_case("ALL") {
            return Ok(Self::ALL.to_vec());
        }
        let words: Vec<&str> = value.split(',').filter(|w| !w.is_empty()).collect();
        if let Some(bad) = words.iter().find(|w| !Self::ALL.iter().any(|k| k.word().eq_ignore_ascii_case(w))) {
            return Err(format!("DRAW={value}: '{bad}' is not a kind (alignments, surfaces, points, views, corridors, or * for all)"));
        }
        if words.is_empty() {
            return Err("DRAW= needs a kind (alignments, surfaces, points, views, corridors, or * for all)".into());
        }
        Ok(Self::ALL.into_iter().filter(|k| words.iter().any(|w| k.word().eq_ignore_ascii_case(w))).collect())
    }
}

/// `RD_PROJECT DRAW=<kinds>`: draw those kinds of `p` in this drawing, each
/// with the command its own Draw button runs (one undo step per kind), and
/// say what was asked for that the project does not hold. No dialog and no
/// pick: this is the line **Draw the project?** dispatches.
fn draw_project(host: &mut dyn HostApi, p: &Project, kinds: &[DrawKind]) {
    let mut drawn = Vec::new();
    without_next(|| {
        for &kind in kinds {
            let n = kind.count(p);
            if n == 0 {
                continue;
            }
            match kind {
                DrawKind::Alignments => super::align_draw(host, "*"),
                DrawKind::Surfaces => super::surf_draw(host, "*"),
                DrawKind::Points => super::point_draw(host, ""),
                DrawKind::Views => super::profile_draw(host, "*"),
                // As the Project Browser's tick does: `RD_CORRIDOR
                // <alignment> NAME=<corridor>` rebuilds and draws the
                // stored corridor with its own settings.
                DrawKind::Corridors => p.corridors().iter().for_each(|c| super::corridor(host, &format!("{} NAME={}", c.alignment, c.name.replace(' ', "_")))),
            }
            let noun = kind.label().to_lowercase();
            drawn.push(format!("{n} {}", if n == 1 { noun.trim_end_matches('s') } else { noun.as_str() }));
        }
    });
    if drawn.is_empty() {
        host.push_info(&format!("Civil-OCS: project '{}' holds nothing of what DRAW= names.", p.name));
    } else {
        host.push_info(&format!("Civil-OCS: drew project '{}': {}.", p.name, drawn.join(", ")));
        next_step(host, &format!("tick or untick single objects in the Project Browser ({} shows it if it is closed)", ribbon_path("RD_PANELCIVIL")));
    }
}

/// **Draw the project?** (B17b): the Project dialog's second dialog, when
/// it opens a project that holds objects into a drawing that shows no
/// Civil object. A tick per kind the project holds, all on.
struct DrawOffer {
    /// The project's name, as its line carries it.
    project: String,
    /// The kinds the project holds, with how many.
    kinds: Vec<(DrawKind, usize)>,
}

impl DrawOffer {
    /// The offer for the existing project `name` under `folder`, or `None`
    /// when it holds nothing to draw.
    fn of(folder: &std::path::Path, name: &str) -> Option<Self> {
        let p = Project::open(folder, name).ok()?;
        let kinds: Vec<(DrawKind, usize)> = DrawKind::ALL.into_iter().map(|k| (k, k.count(&p))).filter(|(_, n)| *n > 0).collect();
        (!kinds.is_empty()).then(|| Self { project: p.name, kinds })
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Draw the project?").width(420.0).with_control(DialogControl::InfoText {
            text: format!("'{}' holds objects and this drawing shows none. Tick what to draw here.", self.project),
            align_h: None,
        });
        for (kind, n) in &self.kinds {
            d = d.with_control(DialogControl::Checkbox { id: kind.word().into(), label: format!("{} ({n})", kind.label()), default: true });
        }
        d.submit_label("Draw").cancel_label("Not Now")
    }

    /// The line for the answer: the project is opened either way, and
    /// **Draw** adds the ticked kinds (`RD_PROJECT <name> DRAW=<kinds>`).
    /// **Not Now**, or Draw with every tick cleared, opens it alone.
    fn line(&self, response: &DialogResponse) -> String {
        let ticked: Vec<&str> = match response {
            DialogResponse::Submitted(values) => self.kinds.iter().map(|(k, _)| k.word()).filter(|w| matches!(values.get(*w), Some(DialogValue::Bool(true)))).collect(),
            DialogResponse::Cancelled => Vec::new(),
        };
        if ticked.is_empty() { format!("RD_PROJECT {}", self.project) } else { format!("RD_PROJECT {} DRAW={}", self.project, ticked.join(",")) }
    }
}

/// The project `typed` names among `names`: its exact spelling first, then
/// one matching it ignoring case (Unicode case, so `été` opens `Été`).
///
/// Project folders are case-sensitive on Linux, so two can differ only by
/// case (`TEST` and `Test` in the same root are two projects). An inexact
/// name that fits more than one is refused, naming them, rather than
/// opening one of them and writing there.
fn existing_project(names: &[String], typed: &str) -> Result<Option<String>, String> {
    if let Some(exact) = names.iter().find(|n| n.as_str() == typed) {
        return Ok(Some(exact.clone()));
    }
    let key = typed.to_lowercase();
    let matching: Vec<&String> = names.iter().filter(|n| n.to_lowercase() == key).collect();
    match matching.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some((*one).clone())),
        many => {
            let listed: Vec<String> = many.iter().map(|n| format!("'{n}'")).collect();
            Err(format!("'{typed}' matches more than one project ignoring case ({}). Type the exact name.", listed.join(", ")))
        }
    }
}

/// The project's text scale with `scale` and `paper` applied, saved back
/// when either is given. Neither given: the scale as it is.
fn with_size(p: &Project, scale: Option<f64>, paper: Option<f64>) -> Result<project::TextScale, String> {
    let mut t = p.text_scale();
    if scale.is_none() && paper.is_none() {
        return Ok(t);
    }
    if let Some(s) = scale {
        t.scale = s;
    }
    if let Some(mm) = paper {
        t.paper_mm = mm;
    }
    p.set_text_scale(t)?;
    Ok(t)
}

/// `SCALE=` as `1:500` or `500`: the denominator of the drawing scale.
fn parse_scale(v: &str) -> Result<f64, String> {
    let n = v.trim().strip_prefix("1:").unwrap_or(v.trim());
    n.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("SCALE={v}: write the drawing scale as 1:500 (or 500), above 0."))
}

/// `PAPER=` as a height in millimetres, `2` or `2mm`.
fn parse_paper(v: &str) -> Result<f64, String> {
    let n = v.trim().trim_end_matches("mm").trim();
    n.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("PAPER={v}: write the paper text height in mm, above 0."))
}

/// The bare `RD_PROJECT` dialog: choose an existing project or type a new
/// name. OK re-dispatches the typed form, so opening and creating go through
/// exactly the same path as `RD_PROJECT <name>`.
///
/// B17b: an existing project that holds objects, opened into a drawing
/// that shows no Civil object, gets a second dialog before that line,
/// **Draw the project?** ([`DrawOffer`]). It is this command's own next
/// dialog (a dialog may follow a dialog in one command), and its answer
/// dispatches one plain line, `RD_PROJECT <name> [DRAW=<kinds>]`, which
/// opens no dialog and asks for no pick.
struct ProjectDialog {
    names: Vec<String>,
    current: Option<String>,
    /// The projects root, for the help line.
    root: String,
    /// The projects root, to read the chosen project.
    folder: std::path::PathBuf,
    /// The drawing showed no Civil object when the dialog opened (and the
    /// dialog was not opened for another button's press).
    empty: bool,
    /// The second dialog, once Open chose a project it applies to.
    draw: Option<DrawOffer>,
    /// The command line whose press opened the dialog, when it was not
    /// `RD_PROJECT` itself (no project open, see [`super::project_door`]).
    pressed: Option<String>,
    /// Set once the dialog has been answered. The host (v2026.44) asks
    /// `modal_dialog()` again after `Done` and `Dispatch`, so without this
    /// the dialog would show again after OK or Cancel.
    closed: bool,
}

impl InteractiveCommand for ProjectDialog {
    fn prompt(&self) -> String {
        "RD_PROJECT  Choose a project:".into()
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
        if self.closed {
            return None;
        }
        Some(match &self.draw {
            Some(offer) => offer.dialog(),
            None => project_dialog(&self.names, self.current.as_deref(), &self.root),
        })
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        // The second dialog's answer: the project opens either way.
        if let Some(offer) = self.draw.take() {
            self.closed = true;
            return CommandStep::Dispatch(offer.line(&response));
        }
        match project_dialog_name(&response) {
            Some(name) => {
                // Always written, so an older note never outlives a dialog.
                *PRESS_AGAIN.lock().unwrap_or_else(|e| e.into_inner()) = self.pressed.take().map(|pressed| (name.clone(), pressed));
                // An existing project into an empty drawing: ask first.
                let existing = if self.empty { existing_project(&self.names, &name).ok().flatten() } else { None };
                if let Some(offer) = existing.and_then(|found| DrawOffer::of(&self.folder, &found)) {
                    self.draw = Some(offer);
                    return CommandStep::NeedPoint;
                }
                self.closed = true;
                CommandStep::Dispatch(format!("RD_PROJECT {name}"))
            }
            None => {
                self.closed = true;
                CommandStep::Done
            }
        }
    }
}

/// The dialog definition for a bare `RD_PROJECT`: the existing projects (the
/// current one selected) and a field for a new name.
fn project_dialog(names: &[String], current: Option<&str>, root: &str) -> DialogDef {
    // The current project's own row (the exact name first, so `Test` is
    // selected when `TEST` and `Test` both exist).
    let default_index = current
        .and_then(|c| existing_project(names, c).ok().flatten())
        .and_then(|found| names.iter().position(|n| *n == found))
        .unwrap_or(0);
    let hint = if names.is_empty() {
        "No projects yet. Type a name to create one."
    } else {
        "Open a project, or type a name to create a new one."
    };
    // B17a: where a new project goes, and which field wins (the dialog
    // cannot follow what is typed: one Open button serves both fields).
    let help = format!("New projects go in {root}. A typed name wins.");
    DialogDef::new("Project")
        .width(420.0)
        .with_control(DialogControl::InfoText { text: hint.to_string(), align_h: None })
        .with_control(DialogControl::InfoText { text: help, align_h: None })
        .with_control(DialogControl::Choice {
            id: "project".into(),
            label: "Open project:".into(),
            options: names.to_vec(),
            default_index,
        })
        .with_control(DialogControl::Text {
            id: "new".into(),
            label: "New project".into(),
            default: String::new(),
        })
        .submit_label("Open")
}

/// The project name a submitted dialog asks to open or create: a typed name
/// wins over the chosen project. `None` (Cancel, or nothing chosen) changes
/// nothing.
fn project_dialog_name(response: &DialogResponse) -> Option<String> {
    let DialogResponse::Submitted(values) = response else {
        return None;
    };
    let typed = match values.get("new") {
        Some(DialogValue::Text(text)) => text.trim(),
        _ => "",
    };
    if !typed.is_empty() {
        return Some(typed.to_string());
    }
    match values.get("project") {
        Some(DialogValue::Choice { text, .. }) if !text.trim().is_empty() => Some(text.trim().to_string()),
        _ => None,
    }
}

/// `RD_LANDXMLIMPORT <path> [ONLY=<name>,...] [KINDS=<kind>,...]`: import a
/// LandXML file into the current project: all of it, or the named items
/// and kinds ([`landxml_pick`]). The ribbon button supplies the path from a
/// file dialog as `PICK <path>`, which lists the file in a picker first;
/// the typed forms open no dialog.
pub fn landxml_import(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.is_empty() {
            return Err("RD_LANDXMLIMPORT needs a file: use the Import LandXML button, or type RD_LANDXMLIMPORT <path> [ONLY=<name>,...] [KINDS=alignments,profiles,surfaces,points].".into());
        }
        let a = landxml_pick::parse_args(args)?;
        let args = a.file.as_str();
        let p = project::current(host)?;
        let text = std::fs::read_to_string(args).map_err(|e| format!("Cannot read {args}: {e}"))?;
        let x = civil_landxml::parse(&text).map_err(|e| e.to_string())?;
        let nothing = |x: &civil_landxml::LandXml| x.alignments.is_empty() && x.points.is_empty() && x.profiles.is_empty() && x.surfaces.is_empty();
        if a.pick && !nothing(&x) {
            // Nothing is written before OK: the dialog only lists the file.
            let d = landxml_pick::ImportDialog::new(args, &x, &p);
            if d.worth_showing() {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                return Ok(());
            }
        }
        for w in &x.warnings {
            host.push_output(&format!("  warning: {w}"));
        }
        if nothing(&x) {
            return Err(format!("{args}: no alignments, points, profiles or surfaces to import."));
        }
        // The bare form takes everything, as it always did.
        let (x, skipped) = if a.only.is_some() || a.kinds.is_some() {
            let own: Vec<String> = p.alignments().into_iter().filter_map(|d| d.name).collect();
            landxml_pick::filter(x, a.only.as_deref(), a.kinds, &own)?
        } else {
            (x, landxml_pick::Skipped::default())
        };
        for n in &skipped.notes {
            host.push_output(n);
        }
        if nothing(&x) {
            return Err(format!("{args}: nothing of what ONLY= and KINDS= choose is in the file."));
        }
        // One undo step for the whole import, opened before the first drawing edit.
        let mut undone = false;
        let mut done = 0;
        let mut seen: Vec<String> = Vec::new();
        // Which alignments of the file were taken; the profiles of the others are not.
        let mut taken = vec![false; x.alignments.len()];
        for (ai, a) in x.alignments.iter().enumerate() {
            let name = a.name.clone().unwrap_or_else(|| "Alignment".into());
            // A name repeated in the file would silently replace the earlier one.
            if seen.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                host.push_output(&format!("  {name}: skipped: the file has an alignment of this name already"));
                continue;
            }
            // Check that it builds before storing it. The name counts as seen
            // only once it built, so a later valid one of the same name is kept.
            match Alignment::new(a) {
                Ok(al) => {
                    seen.push(name.clone());
                    taken[ai] = true;
                    let replaced = p.save_alignment(a)?;
                    host.push_output(&format!(
                        "  {name}: {} elements, {} to {}{}",
                        al.elements.len(),
                        draw::format_station(al.sta_start, 2),
                        draw::format_station(al.sta_end(), 2),
                        if replaced { " (replaced)" } else { "" }
                    ));
                    if !std::mem::replace(&mut undone, true) {
                        host.push_undo(&undo_cmd("RD_LANDXMLIMPORT"));
                    }
                    if replaced {
                        update_offsets(host, &p, &name);
                    }
                    // The import draws what it brought in, the alignment too.
                    draw_alignment(host, a)?;
                    host.bump_geometry();
                    host.set_dirty();
                    done += 1;
                }
                Err(e) => host.push_output(&format!("  {name}: skipped: {e}")),
            }
        }
        if !x.points.is_empty() {
            let mut store = p.points()?;
            let before = store.clone();
            let names: Vec<String> = x.points.iter().map(|q| q.name.clone().unwrap_or_else(|| q.number.to_string())).collect();
            let (numbers, renumbered) = store.add(x.points.clone(), None);
            key_groups(host, &p, &mut store, &numbers);
            // Groups refer to points by their name in the file.
            for (g, refs) in &x.point_groups {
                let members: Vec<u32> =
                    refs.iter().filter_map(|r| names.iter().position(|n| n == r).map(|k| numbers[k])).collect();
                match store.stored_group_index(g) {
                    Some(i) if store.groups[i].is_all_points() => {}
                    Some(i) => store.groups[i].points.extend(members),
                    None => {
                        store.push_group(civil_engine::points::PointGroup { name: g.clone(), points: members, ..Default::default() });
                    }
                }
            }
            p.commit_points(&store)?;
            host.push_output(&format!(
                "  {}{}, {}",
                plural(numbers.len(), "point"),
                if renumbered > 0 { format!(" ({renumbered} renumbered)") } else { String::new() },
                plural(x.point_groups.len(), "group")
            ));
            if !std::mem::replace(&mut undone, true) {
                host.push_undo(&undo_cmd("RD_LANDXMLIMPORT"));
            }
            draw_points(host, &p, &store, &before.points)?;
            refresh_point_views(host, &p, Some(&numbers), None);
            after_points(host, &p, &before, &store, &numbers, None);
            host.bump_geometry();
            host.set_dirty();
        }
        // The file's coordinate system becomes the project's if it has none;
        // a different one is reported (coordinates are not transformed).
        if let Some(cs) = &x.coord_system {
            if let Some(code) = cs.epsg_code.as_deref().and_then(|c| c.trim().parse::<u32>().ok()) {
                p.note_crs_seen(code, &std::path::Path::new(args).file_name().map_or_else(|| args.to_owned(), |f| f.to_string_lossy().into_owned()));
            }
            match p.coord_system() {
                None => {
                    p.save_coord_system(Some(cs))?;
                    host.push_output(&format!("  coordinate system: {}", cs.label()));
                }
                Some(own) if !own.same_as(cs) => host.push_output(&format!(
                    "  WARNING: the file is in {}, the project in {}. Coordinates were not transformed.",
                    cs.label(),
                    own.label()
                )),
                Some(_) => {}
            }
        }
        let mut seen_prof: Vec<(String, String)> = Vec::new();
        let mut profiles_saved = false;
        for (pi, prof) in x.profiles.iter().enumerate() {
            // A profile of an alignment that was skipped must not attach to
            // a different alignment of the same name.
            if x.profile_owner.get(pi).is_some_and(|&o| !taken.get(o).copied().unwrap_or(false)) {
                host.push_output(&format!("  profile {} / {}: skipped: its alignment was not imported", prof.alignment, prof.name));
                continue;
            }
            // A repeated (alignment, name) in the file would replace the first.
            let key = (prof.alignment.to_lowercase(), prof.name.to_lowercase());
            if seen_prof.contains(&key) {
                host.push_output(&format!("  profile {} / {}: skipped: the file has this profile already", prof.alignment, prof.name));
                continue;
            }
            seen_prof.push(key);
            let replaced = p.save_profile(prof)?;
            profiles_saved = true;
            host.push_output(&format!("  profile {} / {}: {} PVIs{}", prof.alignment, prof.name, prof.pvis.len(), if replaced { " (replaced)" } else { "" }));
        }
        if profiles_saved {
            if !std::mem::replace(&mut undone, true) {
                host.push_undo(&undo_cmd("RD_LANDXMLIMPORT"));
            }
            redraw_views(host, &p, None)?;
        }
        let mut seen_surf: Vec<String> = Vec::new();
        let mut surfaces: Vec<&_> = Vec::new();
        for surf in &x.surfaces {
            if seen_surf.iter().any(|n| n.eq_ignore_ascii_case(&surf.name)) {
                host.push_output(&format!("  surface {}: skipped: the file has a surface of this name already", surf.name));
                continue;
            }
            seen_surf.push(surf.name.clone());
            let replaced = p.save_surface(surf)?;
            surfaces.push(surf);
            host.push_output(&format!(
                "  surface {}: {} points, {} triangles{}",
                surf.name,
                surf.tin.vertices.len(),
                surf.tin.triangles.len(),
                if replaced { " (replaced)" } else { "" }
            ));
        }
        if !surfaces.is_empty() {
            if !std::mem::replace(&mut undone, true) {
                host.push_undo(&undo_cmd("RD_LANDXMLIMPORT"));
            }
            for surf in surfaces {
                draw_surface(host, &p, surf);
                refresh_surface_profiles(host, &p, surf);
            }
            host.bump_geometry();
            host.set_dirty();
        }
        host.push_info(&format!(
            "Civil-OCS: imported {}, {} and {} into project '{}'.{}", plural(done, "alignment"),
            plural(x.points.len(), "point"),
            plural(seen_surf.len(), "surface"),
            p.name,
            skipped.text()
        ));
        // A LandXML file can bring the survey, the ground and the
        // alignments at once: what follows is the step after the last
        // of those the project now has.
        let reached = if !p.alignments().is_empty() {
            "RD_ALIGNLAYOUT"
        } else if !p.surfaces().is_empty() {
            "RD_SURFCREATE"
        } else {
            "RD_LANDXMLIMPORT"
        };
        next_in_job(host, reached);
        Ok(())
    });
}

/// `RD_LANDXMLEXPORT [name | * | <path>.xml]`: write alignments to LandXML 1.2
/// (Civil 3D's Export to LandXML). No argument or `*` writes all of them
/// to `<project>/landxml/<project>.xml`, a name writes that one to
/// `landxml/<name>.xml`, and a path ending in `.xml` writes all of them
/// there. API 13 has no save dialog, so the path is printed.
pub fn landxml_export(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        let all = || -> Result<Vec<AlignmentData>, String> {
            let v = p.alignments();
            if v.is_empty() && p.surfaces().is_empty() && p.points().map_or(true, |s| s.points.is_empty()) {
                return Err(format!("Project '{}' has nothing to export.", p.name));
            }
            Ok(v)
        };
        let dir = p.dir.join("landxml");
        let (datas, path) = match args {
            "" | "*" => (all()?, dir.join(format!("{}.xml", project::file_stem(&p.name)))),
            a if a.to_ascii_lowercase().ends_with(".xml") => (all()?, std::path::PathBuf::from(a)),
            a => {
                let name = alignment_arg(host, a)?;
                let d = p.alignment(&name)?;
                let stem = project::file_stem(d.name.as_deref().unwrap_or(&name));
                (vec![d], dir.join(format!("{stem}.xml")))
            }
        };
        let mut alignments = Vec::new();
        for d in &datas {
            let name = d.name.clone().unwrap_or_default();
            alignments.push(Alignment::new(d).map_err(|e| format!("{name}: {e}"))?);
        }
        // Everything for a whole-project export; one alignment takes only its profiles.
        let whole = matches!(args, "" | "*") || args.to_ascii_lowercase().ends_with(".xml");
        let profiles: Vec<civil_engine::profile::ProfileData> = alignments.iter().filter_map(|a| a.name.clone()).flat_map(|n| p.profiles(&n)).collect();
        let (store, surfaces) = if whole { (Some(p.points()?), p.surfaces()) } else { (None, Vec::new()) };
        let cs = p.coord_system();
        let extras = civil_landxml::write::Extras { points: store.as_ref(), profiles: &profiles, surfaces: &surfaces, coord_system: cs.as_ref() };
        let xml = civil_landxml::write::write_all(&p.name, &alignments, &extras, &utc_stamp());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        }
        civil_engine::project::write_atomic(&path, xml)?;
        let names: Vec<_> = alignments.iter().filter_map(|a| a.name.clone()).collect();
        host.push_output(&format!("  {}", names.join(", ")));
        host.push_info(&format!(
            "Civil-OCS: exported {}, {}, {} and {} to {}",
            plural(alignments.len(), "alignment"),
            plural(profiles.len(), "profile"),
            plural(store.as_ref().map_or(0, |s| s.points.len()), "point"),
            plural(surfaces.len(), "surface"),
            path.display()
        ));
        Ok(())
    });
}

/// Now, in UTC, as LandXML's `date` and `time`.
pub(super) fn utc_stamp() -> civil_landxml::write::Stamp {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    civil_landxml::write::Stamp {
        date: format!("{y:04}-{m:02}-{d:02}"),
        time: format!("{:02}:{:02}:{:02}", rem / 3600, rem / 60 % 60, rem % 60),
    }
}

/// The typed `RD_COORDSYS` arguments, or a message. Shared with
/// [`CoordSysDialog`], so its line reads as the typed form does.
#[derive(Debug, PartialEq)]
struct CoordSysArgs {
    /// `EPSG=<code>`, kept as written (the project stores the text).
    epsg: Option<String>,
    /// `NAME=<name>`, with `_` read back as a space.
    name: Option<String>,
    clear: bool,
    show: bool,
}

/// `args` as `RD_COORDSYS` reads them.
fn coord_sys_args(args: &str) -> Result<CoordSysArgs, String> {
    let (opts, _, rest) = split_args(args);
    let mut a = CoordSysArgs { epsg: None, name: None, clear: false, show: false };
    for (k, v) in opts {
        match k.as_str() {
            "EPSG" => {
                v.parse::<u32>().map_err(|_| format!("EPSG={v}: needs a number"))?;
                a.epsg = Some(v);
            }
            "NAME" => a.name = Some(spaced_name(&v)?),
            _ => return Err(format!("Unknown option '{k}' (EPSG, NAME, CLEAR, or SHOW)")),
        }
    }
    if rest.eq_ignore_ascii_case("CLEAR") {
        a.clear = true;
    } else if rest.eq_ignore_ascii_case("SHOW") {
        a.show = true;
    } else if !rest.is_empty() {
        return Err(format!("'{rest}': not an option (EPSG=, NAME=, CLEAR, or SHOW)"));
    }
    if (a.clear || a.show) && (a.epsg.is_some() || a.name.is_some()) {
        return Err(format!("{} takes no EPSG or NAME", if a.clear { "CLEAR" } else { "SHOW" }));
    }
    Ok(a)
}

/// `RD_COORDSYS [EPSG=<code>] [NAME=<name>] [CLEAR]`: show or set the
/// project's coordinate system (Civil 3D's drawing zone). It is written to
/// LandXML exports and compared on import; nothing is reprojected. Bare,
/// with a project open, [`CoordSysDialog`] asks for the values; `SHOW`
/// prints the setting instead.
pub fn coord_sys(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        let p = project::current(host)?;
        if args.trim().is_empty() {
            let picker = coord_pick::Picker::of(&p, coord_pick::near_hint());
            host.start_interactive(crate::commands::polished(Box::new(CoordSysDialog::new(p.coord_system()).with_picker(picker))));
            return Ok(());
        }
        let a = coord_sys_args(args)?;
        if a.show {
            show_coord_sys(host, &p);
            warn_outside(host, &p);
        } else if a.clear {
            p.save_coord_system(None)?;
            host.push_info(&format!("Civil-OCS: project '{}' has no coordinate system now.", p.name));
        } else {
            let mut cs = p.coord_system().unwrap_or_default();
            if let Some(v) = &a.epsg {
                // A new code without a name takes the system's own name
                // from the built-in list, not the old system's.
                let known = v.parse::<u32>().ok().and_then(civil_geo::catalog::info);
                if let (Some(k), None, true) = (known, &a.name, cs.epsg_code.as_deref() != Some(v.as_str())) {
                    cs.name = Some(k.name.to_owned());
                }
                cs.epsg_code = Some(v.clone());
            }
            if let Some(v) = &a.name {
                cs.name = Some(v.clone());
            }
            p.save_coord_system(Some(&cs))?;
            host.push_info(&format!("Civil-OCS: coordinate system of '{}' set to {}.", p.name, cs.label()));
            if a.epsg.is_some() {
                warn_outside(host, &p);
            }
        }
        Ok(())
    });
}

/// Warn (never refuse) when the project's data does not land inside its
/// coordinate system's area of use, or the code is one this build cannot
/// convert with.
fn warn_outside(host: &mut dyn HostApi, p: &Project) {
    let Some(code) = p.coord_system().and_then(|c| c.epsg_code).and_then(|c| c.trim().parse::<u32>().ok()) else { return };
    if civil_geo::crs::Crs::from_epsg(code).is_err() {
        host.push_output(&say_the_buttons(&format!("  WARNING: EPSG:{code} is not in the built-in list: online imagery and terrain cannot convert with it. Run RD_COORDSYS to search the list.")));
        return;
    }
    let Some((x, y)) = coord_pick::data_centre(p) else { return };
    if let Some(w) = coord_pick::area_warning(code, x, y, "Your data", coord_pick::near_hint()) {
        host.push_output(&format!("  WARNING: {w}"));
    }
}

fn show_coord_sys(host: &mut dyn HostApi, p: &Project) {
    match p.coord_system() {
        Some(cs) => {
            host.push_output(&format!("  {}", cs.label()));
            for (k, v) in [("datum", &cs.horizontal_datum), ("vertical datum", &cs.vertical_datum), ("description", &cs.desc)] {
                if let Some(v) = v {
                    host.push_output(&format!("  {k}: {v}"));
                }
            }
        }
        None => host.push_info(&say_the_buttons("Civil-OCS: no coordinate system set. Run RD_COORDSYS to set one.")),
    }
}

/// The bare `RD_COORDSYS` dialog: a list of systems to choose from (the
/// project's files, fits of its data, search matches: [`coord_pick::Picker`]),
/// a search box, and EPSG, name and Clear filled from the saved system. OK
/// with a new search, or a "Show matches" row, shows the dialog again with
/// that page; else it sends only what changed, as the typed form reads it
/// (a chosen system is its `EPSG=<code>`). A refusal reopens the dialog with
/// the message and the values as given. Cancel changes nothing.
struct CoordSysDialog {
    /// The saved system; a field that still holds its value goes unsent.
    saved: CoordSystem,
    /// `saved.label()`, or `None` when the project has no system.
    current: Option<String>,
    epsg: String,
    name: String,
    clear: bool,
    error: Option<String>,
    /// OK or Cancel was given (see [`ProjectDialog`]).
    closed: bool,
    /// The systems offered, and the search box's text as last given.
    picker: coord_pick::Picker,
    search: String,
}

impl CoordSysDialog {
    fn new(saved: Option<CoordSystem>) -> Self {
        let current = saved.as_ref().map(CoordSystem::label);
        let saved = saved.unwrap_or_default();
        Self {
            epsg: saved.epsg_code.clone().unwrap_or_default(),
            name: saved.name.clone().unwrap_or_default(),
            saved,
            current,
            clear: false,
            error: None,
            closed: false,
            picker: coord_pick::Picker::default(),
            search: String::new(),
        }
    }

    fn with_picker(mut self, picker: coord_pick::Picker) -> Self {
        self.picker = picker;
        self
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Coordinate System").width(820.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        let current = match &self.current {
            Some(label) => format!("Current: {label}"),
            None => "No coordinate system set.".into(),
        };
        d.with_control(DialogControl::InfoText { text: current, align_h: None })
            .with_control(DialogControl::InfoText {
                text: "Choose a system in the list, or type part of a name, a place or a code in Search \
                       (Salvador, UTM 16, 26913) and press Apply to list the matches. Only changed values are \
                       saved. Clear (with EPSG and Name empty) removes the whole coordinate system. Nothing is \
                       reprojected."
                    .into(),
                align_h: None,
            })
            .with_control(DialogControl::InfoText { text: self.picker.summary(), align_h: None })
            .with_control(DialogControl::Choice {
                id: "pick".into(),
                label: "System:".into(),
                options: self.picker.rows().into_iter().map(|(text, _)| text).collect(),
                default_index: 0,
            })
            .with_control(DialogControl::Text { id: "search".into(), label: "Search:".into(), default: self.search.clone() })
            .with_control(DialogControl::Text { id: "epsg".into(), label: "EPSG code:".into(), default: self.epsg.clone() })
            .with_control(DialogControl::Text { id: "name".into(), label: "Name:".into(), default: self.name.clone() })
            .with_control(DialogControl::Checkbox { id: "clear".into(), label: "Clear the coordinate system".into(), default: self.clear })
            .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them
    /// (`None`: show the dialog again, with another page of the list), or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<Option<String>, String> {
        let pick = match values.get("pick") {
            Some(DialogValue::Choice { index, .. }) => self.picker.rows().get(*index).map_or(coord_pick::Pick::Typed, |r| r.1),
            _ => coord_pick::Pick::Typed,
        };
        // Kept whatever happens next: another page shows them as given.
        if let Some(DialogValue::Text(t)) = values.get("epsg") {
            self.epsg = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("name") {
            self.name = t.trim().to_owned();
        }
        if let Some(DialogValue::Bool(b)) = values.get("clear") {
            self.clear = *b;
        }
        if let Some(DialogValue::Text(t)) = values.get("search") {
            self.search = t.trim().to_owned();
        }
        let chosen = match pick {
            coord_pick::Pick::Page(start) => {
                self.picker.show_page(start);
                return Ok(None);
            }
            // A new search lists its matches before anything is saved.
            coord_pick::Pick::Typed if self.search != self.picker.query => {
                self.picker.search(&self.search.clone());
                return Ok(None);
            }
            coord_pick::Pick::Typed => None,
            coord_pick::Pick::System(code) => Some(code.to_string()),
        };
        self.line(chosen).map(Some)
    }

    /// [`CoordSysDialog::take`] for the fields: `chosen` is the code of
    /// the system picked in the list, which goes before a typed one.
    fn line(&mut self, chosen: Option<String>) -> Result<String, String> {
        if let Some(code) = chosen {
            self.epsg = code;
        }
        if self.clear {
            if !self.epsg.is_empty() || !self.name.is_empty() {
                return Err("Clear takes no EPSG or NAME: empty both fields".into());
            }
            if self.current.is_none() {
                return Err("nothing to clear: the project has no coordinate system".into());
            }
            let a = coord_sys_args("CLEAR")?;
            if !(a.clear && a.epsg.is_none() && a.name.is_none()) {
                return Err("CLEAR: the typed line would read it differently".into());
            }
            return Ok("RD_COORDSYS CLEAR".into());
        }
        let mut words = Vec::new();
        let mut want_epsg = None;
        let mut want_name = None;
        if self.epsg.is_empty() {
            if self.saved.epsg_code.is_some() {
                return Err("EPSG: the line can't remove a code; tick Clear to remove the coordinate system".into());
            }
        } else if self.saved.epsg_code.as_deref() != Some(self.epsg.as_str()) {
            // The line reads EPSG= as one number.
            if self.epsg.split_whitespace().count() != 1 {
                return Err(format!("EPSG={}: one number", self.epsg));
            }
            words.push(format!("EPSG={}", self.epsg));
            want_epsg = Some(self.epsg.clone());
        }
        if self.name.is_empty() {
            if self.saved.name.is_some() {
                return Err("NAME: the line can't remove a name; tick Clear to remove the coordinate system".into());
            }
        } else if self.saved.name.as_deref() != Some(self.name.as_str()) {
            let token = carried_token(&self.name)
                .ok_or_else(|| format!("'{}': the line can't carry this name (single spaces, no = or #)", self.name))?;
            words.push(format!("NAME={token}"));
            want_name = Some(self.name.clone());
        }
        if words.is_empty() {
            return Err("nothing changed: set a new value or tick Clear".into());
        }
        let line = format!("RD_COORDSYS {}", words.join(" "));
        // The typed form's own read, on the line OK would dispatch.
        let a = coord_sys_args(line.strip_prefix("RD_COORDSYS ").unwrap_or(&line))?;
        if a.epsg != want_epsg {
            return Err(format!("EPSG={}: the line would read it differently", self.epsg));
        }
        if a.name != want_name {
            return Err(format!("'{}': the line can't carry this name (write spaces, not _)", self.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for CoordSysDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_COORDSYS  {e}. Fix the values:"),
            None => "RD_COORDSYS  Coordinate system:".into(),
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
            Ok(Some(line)) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            // Another page of the list: the dialog shows again.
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
    use super::*;
    use std::collections::HashMap;

    fn submitted(values: Vec<(&str, DialogValue)>) -> DialogResponse {
        DialogResponse::Submitted(values.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }

    fn choice(text: &str) -> DialogValue {
        DialogValue::Choice { index: 0, text: text.to_string() }
    }

    fn text(value: &str) -> DialogValue {
        DialogValue::Text(value.to_string())
    }

    fn control<'a>(dialog: &'a DialogDef, id: &str) -> Option<&'a DialogControl> {
        dialog.rows.iter().flat_map(|r| &r.controls).find(|c| c.id() == Some(id))
    }

    #[test]
    fn project_dialog_lists_projects_with_the_current_one_selected() {
        let names = vec!["Alpha".to_string(), "Beta".to_string()];
        let dialog = project_dialog(&names, Some("beta"), "/jobs");
        assert_eq!(dialog.title, "Project");
        assert_eq!(dialog.submit_label, "Open");
        match control(&dialog, "project") {
            Some(DialogControl::Choice { options, default_index, label, .. }) => {
                assert_eq!(options, &names);
                assert_eq!(*default_index, 1);
                assert_eq!(label, "Open project:");
            }
            other => panic!("expected the project Choice, got {other:?}"),
        }
        assert!(matches!(control(&dialog, "new"), Some(DialogControl::Text { label, default, .. }) if label == "New project" && default.is_empty()));
    }

    #[test]
    fn project_dialog_selects_the_first_project_without_a_current_one() {
        let names = vec!["Alpha".to_string(), "Beta".to_string()];
        for current in [None, Some("Gone")] {
            match control(&project_dialog(&names, current, "/jobs"), "project") {
                Some(DialogControl::Choice { default_index, .. }) => assert_eq!(*default_index, 0),
                other => panic!("expected the project Choice, got {other:?}"),
            }
        }
    }

    #[test]
    fn the_exact_project_name_beats_one_that_only_matches_ignoring_case() {
        let names = ["Job A".to_string(), "job a".to_string()];
        assert_eq!(existing_project(&names, "Job A").unwrap().as_deref(), Some("Job A"));
        assert_eq!(existing_project(&names, "job a").unwrap().as_deref(), Some("job a"));
        // An inexact name that fits both is refused, naming both, rather
        // than opening one of them and writing there.
        let e = existing_project(&names, "JOB A").unwrap_err();
        assert!(e.contains("'Job A'") && e.contains("'job a'"), "{e}");
        assert!(e.contains("Type the exact name"), "{e}");
        // A unique project is still found ignoring case, as before.
        assert_eq!(existing_project(&["Test".to_string()], "test").unwrap().as_deref(), Some("Test"));
        assert_eq!(existing_project(&["Test".to_string()], "TEST").unwrap().as_deref(), Some("Test"));
        assert_eq!(existing_project(&["Alpha".to_string()], "Beta").unwrap(), None);
    }

    #[test]
    fn accented_project_names_are_found_ignoring_case_and_never_duplicated() {
        let names = ["Été Job".to_string()];
        assert_eq!(existing_project(&names, "été job").unwrap().as_deref(), Some("Été Job"));
        assert_eq!(existing_project(&names, "ÉTÉ JOB").unwrap().as_deref(), Some("Été Job"));
        // Two folders differing only in case are two real copies: an
        // inexact name is refused rather than writing into one of them.
        let both = ["Été Job".to_string(), "été job".to_string()];
        let e = existing_project(&both, "ÉTÉ JOB").unwrap_err();
        assert!(e.contains("'Été Job'") && e.contains("'été job'"), "{e}");
    }

    #[test]
    fn the_dialog_selects_the_exact_current_project_row() {
        let names = vec!["Test".to_string(), "TEST".to_string()];
        for (current, want) in [("Test", 0), ("TEST", 1)] {
            match control(&project_dialog(&names, Some(current), "/jobs"), "project") {
                Some(DialogControl::Choice { default_index, .. }) => assert_eq!(*default_index, want, "current {current}"),
                other => panic!("expected the project Choice, got {other:?}"),
            }
        }
    }

    #[test]
    fn project_dialog_with_no_projects_still_has_the_name_field() {
        let dialog = project_dialog(&[], None, "/jobs");
        match control(&dialog, "project") {
            Some(DialogControl::Choice { options, .. }) => assert!(options.is_empty()),
            other => panic!("expected the project Choice, got {other:?}"),
        }
        assert!(matches!(control(&dialog, "new"), Some(DialogControl::Text { .. })));
    }

    #[test]
    fn a_typed_name_wins_over_the_chosen_project() {
        let response = submitted(vec![("project", choice("Alpha")), ("new", text("  New Job  "))]);
        assert_eq!(project_dialog_name(&response), Some("New Job".to_string()));
    }

    #[test]
    fn an_empty_name_opens_the_chosen_project() {
        let response = submitted(vec![("project", choice("Beta")), ("new", text("   "))]);
        assert_eq!(project_dialog_name(&response), Some("Beta".to_string()));
    }

    #[test]
    fn cancel_or_nothing_chosen_changes_nothing() {
        assert_eq!(project_dialog_name(&DialogResponse::Cancelled), None);
        let response = submitted(vec![("project", choice("")), ("new", text(""))]);
        assert_eq!(project_dialog_name(&response), None);
    }

    #[test]
    fn ok_dispatches_the_typed_form_and_cancel_ends() {
        let mut dialog =
            ProjectDialog { names: vec!["Alpha".to_string()], current: Some("Alpha".to_string()), root: "/jobs".into(), folder: "/jobs".into(), pressed: None, empty: false, draw: None, closed: false };
        match dialog.on_dialog_response(submitted(vec![("project", choice("Alpha")), ("new", text("New Job"))])) {
            CommandStep::Dispatch(cmd) => assert_eq!(cmd, "RD_PROJECT New Job"),
            other => panic!("expected a dispatch, got {other:?}"),
        }
        assert!(matches!(dialog.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    #[test]
    fn the_dialog_definition_is_offered_while_the_command_is_open() {
        let dialog = ProjectDialog { names: vec!["Alpha".to_string()], current: None, root: "/jobs".into(), folder: "/jobs".into(), pressed: None, empty: false, draw: None, closed: false };
        let def = dialog.modal_dialog().expect("the bare command offers its dialog");
        assert!(control(&def, "project").is_some());
        assert!(control(&def, "new").is_some());
        assert_eq!(dialog.prompt(), "RD_PROJECT  Choose a project:");
    }

    #[test]
    fn the_dialog_does_not_reopen_after_ok_or_cancel() {
        let open = || ProjectDialog { names: vec!["Alpha".to_string()], current: None, root: "/jobs".into(), folder: "/jobs".into(), pressed: None, empty: false, draw: None, closed: false };
        let mut ok = open();
        assert!(matches!(ok.on_enter(), CommandStep::NeedPoint), "an Enter keeps the open dialog");
        assert!(ok.modal_dialog().is_some());
        ok.on_dialog_response(submitted(vec![("project", choice("Alpha")), ("new", text(""))]));
        assert!(ok.modal_dialog().is_none(), "no dialog after OK");
        assert!(matches!(ok.on_enter(), CommandStep::Done));
        let mut cancel = open();
        cancel.on_dialog_response(DialogResponse::Cancelled);
        assert!(cancel.modal_dialog().is_none(), "no dialog after Cancel");
    }

    #[test]
    fn a_map_without_the_dialog_controls_changes_nothing() {
        let empty: HashMap<String, DialogValue> = HashMap::new();
        assert_eq!(project_dialog_name(&DialogResponse::Submitted(empty)), None);
    }

    fn system(epsg: &str, name: &str) -> CoordSystem {
        CoordSystem {
            epsg_code: (!epsg.is_empty()).then(|| epsg.to_string()),
            name: (!name.is_empty()).then(|| name.to_string()),
            ..CoordSystem::default()
        }
    }

    fn coord_submit(d: &mut CoordSysDialog, epsg: &str, name: &str, clear: bool) -> CommandStep {
        let values = HashMap::from([
            ("epsg".to_string(), text(epsg)),
            ("name".to_string(), text(name)),
            ("clear".to_string(), DialogValue::Bool(clear)),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(line) => line,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    #[test]
    fn coord_sys_args_reads_the_typed_line() {
        let a = coord_sys_args("EPSG=4326 NAME=UTM_Zone_10").unwrap();
        assert_eq!(a, CoordSysArgs { epsg: Some("4326".into()), name: Some("UTM Zone 10".into()), clear: false, show: false });
        assert!(coord_sys_args("SHOW").unwrap().show);
        assert!(coord_sys_args("CLEAR").unwrap().clear);
        // Bad, unknown and contradictory options are refused.
        assert!(coord_sys_args("EPSG=abc").unwrap_err().contains("needs a number"));
        assert!(coord_sys_args("EPSG=1 X=2").unwrap_err().contains("Unknown option 'X'"));
        assert!(coord_sys_args("EPSG=1 CLEAR").unwrap_err().contains("CLEAR takes no EPSG or NAME"));
        assert!(coord_sys_args("NAME=Utm SHOW").unwrap_err().contains("SHOW takes no EPSG or NAME"));
        assert!(coord_sys_args("junk").unwrap_err().contains("not an option"));
    }

    /// The dialog fills its fields from the saved system and shows it.
    #[test]
    fn coord_sys_dialog_fills_from_the_saved_system_and_shows_it() {
        let mut d = CoordSysDialog::new(None);
        let def = d.modal_dialog().expect("the bare command offers its dialog");
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Coordinate System", "Apply"));
        assert!(matches!(control(&def, "epsg"), Some(DialogControl::Text { default, .. }) if default.is_empty()));
        assert!(matches!(control(&def, "name"), Some(DialogControl::Text { default, .. }) if default.is_empty()));
        assert!(matches!(control(&def, "clear"), Some(DialogControl::Checkbox { default, .. }) if !*default));
        assert!(def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "No coordinate system set.")));
        d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        let def = d.modal_dialog().unwrap();
        assert!(matches!(control(&def, "epsg"), Some(DialogControl::Text { default, .. }) if default == "4326"));
        assert!(matches!(control(&def, "name"), Some(DialogControl::Text { default, .. }) if default == "UTM Zone 10"));
        assert!(def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| matches!(c, DialogControl::InfoText { text, .. } if text == "Current: UTM Zone 10 (EPSG:4326)")));
    }

    /// OK dispatches the typed form with only the values that changed, and
    /// the shared parser reads the line back exactly.
    #[test]
    fn coord_sys_dialog_sends_only_what_changed() {
        let mut d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        let line = dispatched(coord_submit(&mut d, "4326", "State Plane 1", false));
        assert_eq!(line, "RD_COORDSYS NAME=State_Plane_1");
        let a = coord_sys_args(line.strip_prefix("RD_COORDSYS ").unwrap()).unwrap();
        assert_eq!((a.epsg, a.name.as_deref()), (None, Some("State Plane 1")));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // EPSG only; spaces around the field go.
        let mut d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        let line = dispatched(coord_submit(&mut d, " 2226 ", "UTM Zone 10", false));
        assert_eq!(line, "RD_COORDSYS EPSG=2226");
        let a = coord_sys_args(line.strip_prefix("RD_COORDSYS ").unwrap()).unwrap();
        assert_eq!((a.epsg.as_deref(), a.name), (Some("2226"), None));
        // Both changed; the names' spaces ride as underscores.
        let mut d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        let line = dispatched(coord_submit(&mut d, "2226", "State Plane 1", false));
        assert_eq!(line, "RD_COORDSYS EPSG=2226 NAME=State_Plane_1");
        assert_eq!(
            coord_sys_args(line.strip_prefix("RD_COORDSYS ").unwrap()).unwrap(),
            CoordSysArgs { epsg: Some("2226".into()), name: Some("State Plane 1".into()), clear: false, show: false }
        );
        // Nothing saved: both fields go on the line.
        let mut d = CoordSysDialog::new(None);
        let line = dispatched(coord_submit(&mut d, "4326", "UTM Zone 10", false));
        assert_eq!(line, "RD_COORDSYS EPSG=4326 NAME=UTM_Zone_10");
        // Clear, with the fields empty, removes the system.
        let mut d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        let line = dispatched(coord_submit(&mut d, "", "", true));
        assert_eq!(line, "RD_COORDSYS CLEAR");
        assert!(coord_sys_args("CLEAR").unwrap().clear);
    }

    fn refused(d: &mut CoordSysDialog, epsg: &str, name: &str, clear: bool, want: &str) {
        assert!(matches!(coord_submit(d, epsg, name, clear), CommandStep::NeedPoint), "{epsg:?} {name:?} {clear}");
        assert!(d.error.as_deref().unwrap().contains(want), "{epsg:?} {name:?} {clear}: {:?}", d.error);
        let def = d.modal_dialog().expect("the refusal reopens the dialog");
        assert!(def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        assert!(matches!(control(&def, "epsg"), Some(DialogControl::Text { default, .. }) if default == epsg.trim()));
        assert!(matches!(control(&def, "name"), Some(DialogControl::Text { default, .. }) if default == name.trim()));
        assert!(d.prompt().contains("Fix the values"));
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given.
    #[test]
    fn coord_sys_dialog_refusals_keep_the_values() {
        let saved = || CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        refused(&mut saved(), "abc", "UTM Zone 10", false, "EPSG=abc: needs a number");
        refused(&mut saved(), "4326", "UTM Zone 10", true, "Clear takes no EPSG or NAME");
        refused(&mut saved(), "", "UTM Zone 10", false, "can't remove a code");
        refused(&mut saved(), "4326", "", false, "can't remove a name");
        refused(&mut saved(), "4326", "UTM Zone 10", false, "nothing changed");
        let mut d = CoordSysDialog::new(None);
        refused(&mut d, "", "", true, "nothing to clear");
        // Names the typed line can't carry: line syntax, odd spacing, and
        // `_`, which the typed form reads back as a space.
        for name in ["A=B", "#A", "A  B", "A\tB", "State_Plane_1"] {
            refused(&mut CoordSysDialog::new(None), "4326", name, false, "can't carry");
        }
        // An EPSG with a space would split on the line.
        refused(&mut CoordSysDialog::new(None), "43 26", "", false, "one number");
    }

    #[test]
    fn coord_sys_dialog_cancel_changes_nothing() {
        let mut d = CoordSysDialog::new(Some(system("4326", "UTM Zone 10")));
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none(), "no dialog after Cancel");
        assert!(matches!(d.on_enter(), CommandStep::Done));
        // An Enter while the dialog is open keeps it.
        let mut open = CoordSysDialog::new(None);
        assert!(matches!(open.on_enter(), CommandStep::NeedPoint));
        assert!(open.modal_dialog().is_some());
    }

    /// Bad typed arguments to `RD_COORDSYS`: refused with a message, never a
    /// panic.
    #[test]
    fn bad_coord_sys_arguments_are_refused() {
        for a in ["EPSG=abc", "EPSG=nan", "EPSG=-1", "EPSG=1e400", "EPSG=", "X=1", "One Two", "CLEAR EPSG=4326", "SHOW NAME=x"] {
            assert!(coord_sys_args(a).is_err(), "coord_sys_args({a:?})");
        }
        assert!(coord_sys_args("EPSG=4326").is_ok());
        assert!(coord_sys_args("NAME=State_Plane CLEAR").is_err());
        // A name of underscores only is blank: refused, not stored as spaces.
        assert!(coord_sys_args("NAME=_").is_err());
        assert!(coord_sys_args("EPSG=4326 NAME=__").is_err());
        assert_eq!(coord_sys_args("NAME=_UTM__10_").unwrap().name.as_deref(), Some("UTM 10"));
        assert!(coord_sys_args("CLEAR").is_ok());
        for a in ["", " ", "=", "==", "#", "#zz", "\u{feff}", "é=1", "A=B=C", "--", "\u{0}"] {
            let _ = coord_sys_args(a);
        }
    }
}
