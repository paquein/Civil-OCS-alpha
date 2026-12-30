//! Surface edit commands: add groups, smooth, point edits, breaklines and contours.

use super::*;
use civil_engine::points::PointStore;
use civil_engine::surface::{group_text, KrigeOptions, Side, SmoothMethod, VariogramModel, SUPPLEMENT_DEFAULT, WEED_DEFAULT};
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// The typed `RD_SURFADDGROUP` arguments, or a message. Shared with
/// [`SurfAddGroupDialog`], so its line reads as the typed form does.
#[derive(Debug, PartialEq)]
struct AddGroupArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    /// `GROUP=` as given (typed names, `_` for spaces).
    add: Option<String>,
    /// `REMOVE=` as given.
    remove: Option<String>,
    /// A trailing `LIST`.
    list: bool,
}

/// `args` as `RD_SURFADDGROUP` reads them.
fn add_group_args(args: &str) -> Result<AddGroupArgs, String> {
    let (opts, hex, rest) = split_args(args);
    let mut words: Vec<&str> = rest.split_whitespace().collect();
    let list = words.last().is_some_and(|w| w.eq_ignore_ascii_case("LIST"));
    if list {
        words.pop();
    }
    let (mut add, mut remove) = (None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "GROUP" | "GROUPS" => add = Some(v.clone()),
            "REMOVE" => remove = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}' (GROUP, REMOVE)")),
        }
    }
    if add.is_some() && remove.is_some() {
        return Err("Give GROUP= or REMOVE=, not both.".into());
    }
    if let Some(v) = &add {
        if v.split(',').all(|g| g.trim().is_empty()) {
            return Err("GROUP= needs a group name (or * for all points).".into());
        }
    }
    Ok(AddGroupArgs { opts, hex, name: words.join(" "), add, remove, list })
}

/// `RD_SURFADDGROUP [surface] GROUP=<g>[,<g>…] | REMOVE=<g> | LIST`: the
/// point groups a surface is built from (Road's Terrain › Add Cluster,
/// Civil 3D's Definition › Point Groups). Adding or removing rebuilds the
/// surface like `RD_SURFREBUILD` (style, boundaries and edits kept). `LIST`
/// (or no option) lists the groups. No name: the only surface, else pick
/// one. Bare, with a project open, [`SurfAddGroupDialog`] asks for the
/// surface, the action and the group.
pub fn surf_add_group(host: &mut dyn HostApi, args: &str) {
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfAddGroupDialog::from_project(&p)? {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = add_group_args(args)?;
        let p = project::current(host)?;
        let name = match a.hex {
            Some(h) => {
                let h = u64::from_str_radix(&h, 16).map_err(|_| format!("bad handle '{h}'"))?;
                match Tag::picked(host, Handle::from(h)) {
                    Some(t) if t.kind == "SURF" => t.name,
                    _ => return Err("That is not a surface drawn by Civil-OCS.".into()),
                }
            }
            None if a.name.is_empty() && p.surfaces().len() > 1 => {
                let mut carried = opts_text(&a.opts);
                if a.list {
                    carried.push_str(" LIST");
                }
                host.start_interactive(crate::commands::polished(Box::new(PickSurface { command: "RD_SURFADDGROUP", args: carried.trim().to_owned() })));
                return Ok(());
            }
            None => a.name.clone(),
        };
        let old = p.surface(&name)?;
        let store = p.points()?;
        // The stored group's own name (`_` stands for a space unless a group
        // really has that name); `*` is all points.
        let group_name = |g: &str| store.group(g).map_or_else(|| g.replace('_', " "), |x| x.name.clone());
        let mut s = old.clone();
        let what = if let Some(v) = &a.add {
            let list: Vec<String> = v.split(',').filter(|g| !g.trim().is_empty()).map(group_name).collect();
            s.add_point_groups(&list, &store).map_err(|e| e.to_string())?;
            format!("added {}", list.iter().map(|g| group_text(g)).collect::<Vec<_>>().join(", "))
        } else if let Some(v) = &a.remove {
            let g = s.remove_point_group(&group_name(v)).map_err(|e| e.to_string())?;
            format!("removed {}", group_text(&g))
        } else {
            let groups = s.point_groups().map_err(|e| e.to_string())?;
            for g in groups {
                let count = if g == "*" { Ok(store.points.len()) } else { store.members_stored(g).map(|m| m.len()) };
                host.push_output(&format!("  {}: {}", group_text(g), count.map(|n| plural(n, "point")).unwrap_or_else(|e| e.to_string())));
            }
            host.push_info(&say_the_buttons(&format!("Civil-OCS: surface '{}' is built from {}. Add one with RD_SURFADDGROUP {} GROUP=<group>.", s.name, plural(groups.len(), "point group"), s.name)));
            return Ok(());
        };
        let (new, rep, no_z, warnings) = s.rebuilt_with(&store, &|n| p.surface_tin(n)).map_err(|e| format!("{}: {e}. Nothing changed.", s.name))?;
        for w in warnings {
            host.push_output(&format!("  {}: {w}", s.name));
        }
        build_report(host, &rep, no_z);
        p.save_surface(&new)?;
        host.push_undo(&undo_cmd("RD_SURFADDGROUP"));
        draw_surface(host, &p, &new);
        refresh_surface_profiles(host, &p, &new);
        host.bump_geometry();
        host.set_dirty();
        host.push_info(&format!(
            "Civil-OCS: surface '{}': {what}; rebuilt with {} points and {} triangles (was {} and {}).",
            new.name,
            new.tin.vertices.len(),
            new.tin.triangles.len(),
            old.tin.vertices.len(),
            old.tin.triangles.len()
        ));
        Ok(())
    });
}

/// `RD_SURFADDGROUP`'s actions in dialog order: the typed option and label.
const ADD_GROUP_ACTIONS: [(&str, &str); 2] = [("GROUP", "Add point groups"), ("REMOVE", "Remove a point group")];

/// The bare `RD_SURFADDGROUP` dialog: the surface, whether to add or remove,
/// and the group (the project's point groups plus `*` when adding, the
/// surface's own groups when removing), with every surface's groups and point
/// counts listed. OK reads its line back through [`add_group_args`] and the
/// command's own refusals, then dispatches it; a refusal reopens the dialog
/// with the message and the values as given. Cancel changes nothing.
struct SurfAddGroupDialog {
    surfaces: Vec<String>,
    /// Each surface's own groups (`point_groups()` as the typed `LIST` shows
    /// them), or why it has none, as the dialog opened; with a project, the
    /// dialog reads them live instead.
    groups: Vec<Result<Vec<String>, String>>,
    /// The project, to read its point groups, their counts and the surfaces'
    /// groups as they are now.
    project: Option<Project>,
    /// The project's points, when the dialog opened (the tests' data).
    points_store: PointStore,
    surface: usize,
    /// Indexes [`ADD_GROUP_ACTIONS`].
    action: usize,
    /// The chosen group, as an index into [`Self::group_options`] for the
    /// action and surface the dialog shows.
    group: usize,
    error: Option<String>,
    /// OK or Cancel was given (see [`SurfSmoothDialog`]).
    closed: bool,
}

impl SurfAddGroupDialog {
    fn new(surfaces: Vec<String>, groups: Vec<Result<Vec<String>, String>>, points_store: PointStore) -> Self {
        Self { surfaces, groups, project: None, points_store, surface: 0, action: 0, group: 0, error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Result<Option<Self>, String> {
        let all = p.surfaces();
        if all.is_empty() {
            return Ok(None);
        }
        let surfaces = all.iter().map(|s| s.name.clone()).collect();
        let groups = all.iter().map(|s| s.point_groups().map(|g| g.to_vec()).map_err(|e| e.to_string())).collect();
        let mut d = Self::new(surfaces, groups, p.points()?);
        d.project = Some(Project { name: p.name.clone(), dir: p.dir.clone() });
        Ok(Some(d))
    }

    /// The project's points as they are now.
    fn points(&self) -> Result<PointStore, String> {
        match &self.project {
            Some(p) => p.points(),
            None => Ok(self.points_store.clone()),
        }
    }

    /// The chosen surface's stored name and its own groups as they are now,
    /// or why it has none (a TIN, a corridor, a grading or a grid).
    fn own_groups(&self, k: usize) -> Result<(String, Vec<String>), String> {
        match &self.project {
            Some(p) => {
                let s = p.surface_stored(&self.surfaces[k])?;
                let groups = s.point_groups().map_err(|e| e.to_string())?.to_vec();
                Ok((s.name, groups))
            }
            None => match &self.groups[k] {
                Ok(g) => Ok((self.surfaces[k].clone(), g.clone())),
                Err(e) => Err(e.clone()),
            },
        }
    }

    /// The project's point group names as they are now.
    fn point_group_names(&self) -> Vec<String> {
        // The built-in All Points group is `*` here, already offered.
        match self.points() {
            Ok(s) => s.groups.into_iter().filter(|g| !g.is_all_points()).map(|g| g.name).collect(),
            Err(_) => self.points_store.groups.iter().filter(|g| !g.is_all_points()).map(|g| g.name.clone()).collect(),
        }
    }

    /// The group dropdown's (value, label) list for an action and surface:
    /// adding offers the project's point groups and `*` (all points);
    /// removing offers the surface's own groups.
    fn group_options(&self, action: usize, surface: usize) -> Vec<(String, String)> {
        match ADD_GROUP_ACTIONS[action].0 {
            "GROUP" => {
                let mut out: Vec<(String, String)> = self.point_group_names().into_iter().map(|g| (g.clone(), g)).collect();
                out.push(("*".into(), "all points (*)".into()));
                out
            }
            _ => match self.own_groups(surface) {
                Ok((_, groups)) => groups.into_iter().map(|g| (g.clone(), g)).collect(),
                Err(e) => vec![(String::new(), format!("(none: {e})"))],
            },
        }
    }

    /// Every surface's groups and point counts, as they are now. The host has
    /// no on-change hook, so this can't follow the chosen surface; listing
    /// them all keeps it honest.
    fn groups_text(&self) -> String {
        let store = self.points().unwrap_or_default();
        let mut parts = Vec::new();
        for k in 0..self.surfaces.len() {
            match self.own_groups(k) {
                Err(e) => parts.push(e),
                Ok((shown, groups)) if groups.is_empty() => parts.push(format!("'{shown}': no point groups.")),
                Ok((shown, groups)) => {
                    let mut t = format!("'{shown}' point groups ({}):", groups.len());
                    for g in groups {
                        let count = if g == "*" { Ok(store.points.len()) } else { store.members_stored(&g).map(|m| m.len()) };
                        t.push_str(&format!("\n  {}: {}", group_text(&g), count.map(|n| plural(n, "point")).unwrap_or_else(|e| e.to_string())));
                    }
                    parts.push(t);
                }
            }
        }
        parts.join("\n")
    }

    fn dialog(&self) -> DialogDef {
        let opts = self.group_options(self.action, self.surface);
        let label = if ADD_GROUP_ACTIONS[self.action].0 == "GROUP" { "Group to add:" } else { "Group to remove:" };
        let mut d = DialogDef::new("Add Data: Point Groups").width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Adding builds the surface from one more point group; removing drops one. The surface is rebuilt straight away, keeping its style, boundaries and edits.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice {
            id: "action".into(),
            label: "Action:".into(),
            options: ADD_GROUP_ACTIONS.iter().map(|(_, l)| l.to_string()).collect(),
            default_index: self.action,
        })
        .with_control(DialogControl::Choice {
            id: "group".into(),
            label: label.into(),
            options: opts.iter().map(|(_, l)| l.clone()).collect(),
            default_index: self.group.min(opts.len().saturating_sub(1)),
        })
        .with_control(DialogControl::InfoText { text: self.groups_text(), align_h: None })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        let was_action = self.action;
        let was_surface = self.surface;
        // What the dropdown showed, to find the chosen group by name: the
        // new action or surface may list other groups.
        let shown = self.group_options(was_action, was_surface);
        let chosen = shown.get(choice("group", shown.len(), self.group)).map(|(v, _)| v.clone());
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.action = choice("action", ADD_GROUP_ACTIONS.len(), self.action);
        let opts = self.group_options(self.action, self.surface);
        if opts.is_empty() {
            return Err("there is no group to choose".into());
        }
        self.group = match &chosen {
            Some(c) => match opts.iter().position(|(v, _)| v == c) {
                Some(i) => i,
                None => {
                    self.group = 0;
                    return Err(format!(
                        "the group list now shows the groups of '{}' to {}; check the group",
                        self.surfaces[self.surface],
                        ADD_GROUP_ACTIONS[self.action].1.to_lowercase()
                    ));
                }
            },
            None => self.group.min(opts.len() - 1),
        };
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry is
        // refused here, before dispatch (the command would otherwise ask to
        // pick a surface the dialog already chose).
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (single spaces, no = or #)"));
        }
        // Read the surface first: a TIN or corridor surface's own message,
        // not a complaint about its (placeholder) group choice.
        let store = self.points()?;
        let (surface_name, groups) = self.own_groups(self.surface)?;
        let value = opts[self.group].0.clone();
        // A group name rides the typed line as one token: spaces become
        // underscores (the typed form reads them back), and a comma would
        // split it into two groups.
        let typed = carried_token(&value).filter(|_| !value.contains(',')).ok_or_else(|| {
            format!("'{value}': the typed line can't carry this group's name (single spaces, no comma, = or #)")
        })?;
        let action = ADD_GROUP_ACTIONS[self.action].0;
        if action == "GROUP" {
            // The command's reading: `*` is all points, anything else a point
            // group as `find_named` reads it; then its own checks.
            let resolved = if value == "*" {
                "*".to_owned()
            } else {
                match store.group(&typed) {
                    Some(pg) => pg.name.clone(),
                    None => {
                        let known: Vec<&str> = store.groups.iter().map(|g| g.name.as_str()).collect();
                        return Err(match known.is_empty() {
                            true => format!("no point group named '{value}' (the project has none; * is all points)"),
                            false => format!("no point group named '{value}' (groups: {}; * is all points)", known.join(", ")),
                        });
                    }
                }
            };
            if resolved != value {
                return Err(format!("'{value}': the typed line reads it as another point group"));
            }
            if groups.iter().any(|g| g.eq_ignore_ascii_case(&resolved)) {
                return Err(format!("surface '{surface_name}' already has {}", group_text(&resolved)));
            }
            if groups.iter().any(|g| g == "*") {
                return Err(format!("surface '{surface_name}' already uses all points (*); remove * first to build it from groups"));
            }
        } else {
            let resolved = store.group(&typed).map_or_else(|| typed.replace('_', " "), |pg| pg.name.clone());
            let Some(i) = groups.iter().position(|g| g.eq_ignore_ascii_case(&resolved)) else {
                return Err(format!(
                    "surface '{surface_name}' has no group '{resolved}' (it has: {})",
                    groups.iter().map(|g| group_text(g)).collect::<Vec<_>>().join(", ")
                ));
            };
            if groups.len() == 1 {
                return Err(format!("{} is the only point group of surface '{surface_name}'; add another before removing it", group_text(&groups[i])));
            }
            if groups[i] != value {
                return Err(format!("'{value}': the typed line reads it as another point group"));
            }
        }
        let line = format!("RD_SURFADDGROUP {name} {action}={typed}");
        // The typed parser must read back the surface, action and group the
        // dialog showed, not just any line.
        let a = add_group_args(line.strip_prefix("RD_SURFADDGROUP ").unwrap())?;
        let ok = a.hex.is_none()
            && !a.list
            && a.name == *name
            && match action {
                "GROUP" => a.add.as_deref() == Some(typed.as_str()) && a.remove.is_none(),
                _ => a.remove.as_deref() == Some(typed.as_str()) && a.add.is_none(),
            };
        if !ok {
            return Err(format!("'{name}': the typed line would read the surface, action or group differently"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfAddGroupDialog {
    /// Hunt (pattern 1): the group list follows the surface and the action, in the open dialog. It took an
    /// OK and a reopened dialog ("the fields now show ...") before. What
    /// the user typed is kept, as `take` keeps it.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed || !super::dialog_rules::is_list_change(&event, &["surface", "action"]) {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        let _ = self.take(&super::dialog_rules::event_values(&event));
        self.error = None;
        super::dialog_rules::redrawn(self.modal_dialog())
    }
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFADDGROUP  {e}. Fix the values:"),
            None => "RD_SURFADDGROUP  Surface point groups:".into(),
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

/// The typed `RD_SURFSMOOTH` arguments, or a message. Shared with
/// [`SurfSmoothDialog`], so its line reads as the typed form does.
#[derive(Debug)]
struct SmoothArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    how: SmoothKind,
    /// `POLY=` as given (a region for `METHOD=NN`).
    poly: Option<String>,
}

/// LAPLACE (Road's Smooth Terrain), or natural-neighbour or kriging
/// smoothing (Civil 3D's Smooth Surface) at grid nodes or triangle
/// centroids.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SmoothKind {
    Laplace { iterations: u32, lambda: f64 },
    Natural(SmoothMethod),
    Krige(SmoothMethod, KrigeOptions),
}

const NN_USAGE: &str = "RD_SURFSMOOTH [surface] METHOD=NN GRID=<dx>[,<dy>] | CENTROIDS=YES [POLY=<x>,<y>;<x>,<y>;… | POLY=<handle>]";
const KRIGE_USAGE: &str = "RD_SURFSMOOTH [surface] METHOD=KRIGE GRID=<dx>[,<dy>] | CENTROIDS=YES [POLY=<x>,<y>;<x>,<y>;… | POLY=<handle>] [MODEL=SPHERICAL|EXPONENTIAL|GAUSSIAN] [RANGE=<m>] [SILL=<m²>] [NUGGET=<m²>]";
/// The variogram options of `METHOD=KRIGE`.
const KRIGE_KEYS: [&str; 4] = ["MODEL", "RANGE", "SILL", "NUGGET"];

/// "dx" or "dx,dy" → natural-neighbour grid spacings, or `None`.
fn smooth_grid(v: &str) -> Option<(f64, f64)> {
    let spacing = |t: &str| t.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0);
    match v.split_once(',') {
        Some((a, b)) => Some((spacing(a)?, spacing(b)?)),
        None => {
            let d = spacing(v)?;
            Some((d, d))
        }
    }
}

/// `args` as `RD_SURFSMOOTH` reads them, for both methods.
fn smooth_args(args: &str) -> Result<SmoothArgs, String> {
    use civil_engine::surface::{MAX_SMOOTH_ITERATIONS, SMOOTH_LAMBDA};
    let (opts, hex, name) = split_args(args);
    let method = opts.iter().find(|(k, _)| k == "METHOD").map(|(_, v)| v.to_ascii_uppercase());
    match method.as_deref() {
        Some(m @ ("NN" | "KRIGE")) => {
            let krige = m == "KRIGE";
            let usage = if krige { KRIGE_USAGE } else { NN_USAGE };
            let (mut how, mut poly, mut vario) = (None, None, KrigeOptions::default());
            for (k, v) in &opts {
                let set = |m: &mut Option<SmoothMethod>, new: SmoothMethod| if m.is_some() { Err(format!("Give GRID= or CENTROIDS=YES, not both. {usage}")) } else { *m = Some(new); Ok(()) };
                let num = |least: f64, what: &str| v.parse::<f64>().ok().filter(|x| x.is_finite() && *x >= least && (least == 0.0 || *x > 0.0)).ok_or_else(|| format!("{k}={v}: {what}"));
                match k.as_str() {
                    "ITER" | "LAMBDA" => return Err(format!("{k}= is for METHOD=LAPLACE. {usage}")),
                    "METHOD" => {}
                    k if KRIGE_KEYS.contains(&k) && !krige => return Err(format!("{k}= is for METHOD=KRIGE (kriging). {NN_USAGE}")),
                    "MODEL" => vario.model = Some(VariogramModel::parse(v).ok_or_else(|| format!("MODEL={v}: SPHERICAL, EXPONENTIAL or GAUSSIAN; leave it out to fit the best of the three"))?),
                    "RANGE" => vario.range = Some(num(f64::MIN_POSITIVE, "the variogram range in m, above 0; leave it out to fit it")?),
                    "SILL" => vario.sill = Some(num(f64::MIN_POSITIVE, "the variogram sill in m² (nugget included), above 0; leave it out to fit it")?),
                    "NUGGET" => vario.nugget = Some(num(0.0, "the variogram nugget in m², 0 or more; leave it out to fit it")?),
                    "GRID" => {
                        let (dx, dy) = smooth_grid(v).ok_or_else(|| format!("GRID={v}: the spacing in m, above 0: <dx> or <dx>,<dy> (easting, northing)"))?;
                        set(&mut how, SmoothMethod::Grid { dx, dy })?;
                    }
                    "CENTROIDS" => {
                        if !matches!(v.to_ascii_uppercase().as_str(), "YES" | "Y" | "1" | "ON") {
                            return Err(format!("CENTROIDS={v}: YES, or leave it out. {usage}"));
                        }
                        set(&mut how, SmoothMethod::Centroids)?;
                    }
                    "POLY" => poly = Some(v.clone()),
                    _ => return Err(format!("Unknown option '{k}'. {usage}")),
                }
            }
            let how = how.ok_or_else(|| format!("Say where to add points: {usage}"))?;
            vario.check().map_err(|e| format!("{e}. {usage}"))?;
            let how = if krige { SmoothKind::Krige(how, vario) } else { SmoothKind::Natural(how) };
            Ok(SmoothArgs { opts, hex, name, how, poly })
        }
        Some(m) if m != "LAPLACE" => Err(format!("METHOD={m}: LAPLACE (Road's Smooth Terrain, the default), NN (natural neighbour) or KRIGE (kriging)")),
        _ => {
            let (mut iterations, mut lambda) = (1u32, SMOOTH_LAMBDA);
            for (k, v) in &opts {
                match k.as_str() {
                    "METHOD" => {}
                    "GRID" | "CENTROIDS" | "POLY" => return Err(format!("{k}= is for METHOD=NN (natural neighbour) or METHOD=KRIGE (kriging); the default LAPLACE smooths the whole surface with ITER and LAMBDA")),
                    k if KRIGE_KEYS.contains(&k) => return Err(format!("{k}= is for METHOD=KRIGE (kriging); the default LAPLACE smooths the whole surface with ITER and LAMBDA")),
                    "ITER" => {
                        iterations = v
                            .parse()
                            .ok()
                            .filter(|n| (1..=MAX_SMOOTH_ITERATIONS).contains(n))
                            .ok_or_else(|| format!("ITER={v}: a whole number from 1 to {MAX_SMOOTH_ITERATIONS}"))?
                    }
                    "LAMBDA" => lambda = v.parse().ok().filter(|l: &f64| l.is_finite() && *l > 0.0).ok_or_else(|| format!("LAMBDA={v}: a number above 0 (1 moves each point onto the mean of its neighbours)"))?,
                    _ => return Err(format!("Unknown option '{k}' (METHOD, ITER, LAMBDA)")),
                }
            }
            Ok(SmoothArgs { opts, hex, name, how: SmoothKind::Laplace { iterations, lambda }, poly: None })
        }
    }
}

/// `RD_SURFSMOOTH [surface] [METHOD=LAPLACE] [ITER=1] [LAMBDA=0.6307]`:
/// smooth a surface's elevations (Road's Smooth Terrain, Z only; see
/// `Tin::smooth`). `METHOD=NN` is Civil 3D's natural neighbour smoothing
/// instead (`Tin::smooth_natural`), and `METHOD=KRIGE` its kriging
/// smoothing (`Tin::smooth_krige`, `docs/kriging.md`). Stored as a surface edit, so a rebuild
/// smooths again; `RD_SURFEDITS DEL=` takes it back. With no name: the only
/// surface, else pick one. Bare, with a project open, [`SurfSmoothDialog`]
/// asks for the surface and the options; with no surfaces it says so.
pub fn surf_smooth(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfSmoothDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = smooth_args(args)?;
        match a.how {
            SmoothKind::Laplace { iterations, lambda } => {
                let p = project::current(host)?;
                let Some(mut s) = edit_target(host, &p, "RD_SURFSMOOTH", &a.opts, a.hex.as_deref(), &a.name)? else { return Ok(()) };
                let edit = SurfaceEdit::Smooth { iterations, lambda };
                let z = |s: &civil_engine::surface::SurfaceData| s.tin.vertices.iter().map(|v| v[2]).collect::<Vec<_>>();
                let before = z(&s);
                s.edit(edit.clone()).map_err(|e| format!("{}: cannot {edit}: {e}", s.name))?;
                let moved = before.iter().zip(z(&s)).map(|(a, b)| (a - b).abs()).fold((0usize, 0.0f64), |(n, m), d| (n + usize::from(d > 1e-9), m.max(d)));
                p.save_surface(&s)?;
                host.push_undo(&undo_cmd("RD_SURFSMOOTH"));
                draw_surface(host, &p, &s);
                refresh_surface_profiles(host, &p, &s);
                host.bump_geometry();
                host.set_dirty();
                host.push_info(&say_the_buttons(&format!(
                    "Civil-OCS: {}: {edit}; {} changed, by up to {:.3} m. Border points keep their elevation. RD_SURFEDITS lists it and takes it back.",
                    s.name, plural(moved.0, "point"), moved.1
                )));
                Ok(())
            }
            SmoothKind::Natural(method) | SmoothKind::Krige(method, _) => {
                let krige = match a.how {
                    SmoothKind::Krige(_, v) => Some(v),
                    _ => None,
                };
                let (surf_hex, region) = optional_region(host, a.hex.clone(), a.poly.as_deref(), if krige.is_some() { KRIGE_USAGE } else { NN_USAGE })?;
                let p = project::current(host)?;
                let Some(mut s) = edit_target(host, &p, "RD_SURFSMOOTH", &a.opts, surf_hex.as_deref(), &a.name)? else { return Ok(()) };
                let in_poly = if region.is_some() { " inside the polygon" } else { "" };
                let edit = match krige {
                    Some(variogram) => SurfaceEdit::KrigeSmooth { method, region, variogram },
                    None => SurfaceEdit::NaturalSmooth { method, region },
                };
                // What kriging will use, for the message: the fit is of
                // the surface as it is now, which is what the edit sees.
                let fitted = match krige {
                    Some(v) => {
                        let f = civil_engine::surface::fit_variogram(&civil_engine::surface::experimental_variogram(&s.tin.vertices), &v)
                            .map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
                        format!(" Kriged from the nearest {} points with a {f}.", civil_engine::surface::KRIGE_NEIGHBOURS)
                    }
                    None => String::new(),
                };
                // Try it first: an edit that adds nothing isn't recorded.
                let mut trial = s.clone();
                trial.edit(edit.clone()).map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
                if trial.tin.vertices.len() <= s.tin.vertices.len() {
                    return Err(format!("{}: no spot to add a point (none on the surface{}, or all too close to a point, the border or a breakline). Nothing changed.", s.name, in_poly));
                }
                let before = (s.tin.vertices.len(), s.tin.triangles.len());
                save_edit(host, &p, &mut s, "RD_SURFSMOOTH", edit.clone())?;
                host.push_info(&say_the_buttons(&format!(
                    "Civil-OCS: {}: {edit}: added {}; {} points and {} triangles (was {} and {}).{fitted} Border, breakline and contour edges are kept. RD_SURFEDITS lists it and takes it back.",
                    s.name,
                    plural(s.tin.vertices.len() - before.0, "point"),
                    s.tin.vertices.len(),
                    s.tin.triangles.len(),
                    before.0,
                    before.1
                )));
                Ok(())
            }
        }
    });
}

/// The dialog's METHOD choices, as typed.
const SMOOTH_METHODS: [&str; 3] = ["LAPLACE", "NN", "KRIGE"];
/// The dialog's MODEL choices: fitted (stays off the line), then as typed.
/// The methods and the variogram models as the dialog words them, in the
/// order of [`SMOOTH_METHODS`] and [`SMOOTH_MODELS`].
const SMOOTH_METHOD_WORDS: [&str; 3] = ["Averaging (Laplace)", "Natural neighbour", "Kriging"];
const SMOOTH_MODEL_WORDS: [&str; 4] = ["(fit the best)", "Spherical", "Exponential", "Gaussian"];
const SMOOTH_MODELS: [&str; 4] = ["(fit the best)", "SPHERICAL", "EXPONENTIAL", "GAUSSIAN"];

/// The bare `RD_SURFSMOOTH` dialog: the surface, the method and its
/// options. OK checks the values as the typed form would (the line it
/// dispatches is parsed again) and dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes
/// nothing.
struct SurfSmoothDialog {
    surfaces: Vec<String>,
    surface: usize,
    /// 0 = LAPLACE, 1 = NN, 2 = KRIGE.
    method: usize,
    iter: String,
    lambda: String,
    grid: String,
    centroids: bool,
    poly: String,
    /// 0 = fitted, then SPHERICAL, EXPONENTIAL, GAUSSIAN.
    model: usize,
    range: String,
    sill: String,
    nugget: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfSmoothDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self {
            surfaces,
            surface: 0,
            method: 0,
            iter: String::new(),
            lambda: String::new(),
            grid: String::new(),
            centroids: false,
            poly: String::new(),
            model: 0,
            range: String::new(),
            sill: String::new(),
            nugget: String::new(),
            error: None,
            closed: false,
        }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        use civil_engine::surface::{MAX_SMOOTH_ITERATIONS, SMOOTH_LAMBDA};
        let mut d = DialogDef::new("Smooth Surface").width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Averaging moves each inner point's elevation toward the mean of its neighbours. Natural neighbour and kriging add points instead, on a grid or at triangle centroids, with elevations worked out from the points around them.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice { id: "method".into(), label: "Method:".into(), options: SMOOTH_METHOD_WORDS.iter().map(|m| m.to_string()).collect(), default_index: self.method })
        .with_control(DialogControl::Text { id: "iter".into(), label: format!("Passes (averaging; 1 to {MAX_SMOOTH_ITERATIONS}; blank: 1):"), default: self.iter.clone() })
        .with_control(DialogControl::Text { id: "lambda".into(), label: format!("Strength of each pass (averaging; blank: {SMOOTH_LAMBDA}):"), default: self.lambda.clone() })
        .with_control(DialogControl::Text { id: "grid".into(), label: "Grid spacing (m: dx or dx,dy; natural neighbour or kriging):".into(), default: self.grid.clone() })
        .with_control(DialogControl::Checkbox { id: "centroids".into(), label: "Add points at triangle centroids instead of on a grid".into(), default: self.centroids })
        .with_control(DialogControl::Text { id: "poly".into(), label: "Limit to a region (x,y;x,y;…; blank: the whole surface):".into(), default: self.poly.clone() })
        .with_control(DialogControl::Choice { id: "model".into(), label: "Variogram model (kriging):".into(), options: SMOOTH_MODEL_WORDS.iter().map(|m| m.to_string()).collect(), default_index: self.model })
        .with_control(DialogControl::Text { id: "range".into(), label: "Variogram range (m; blank: fitted):".into(), default: self.range.clone() })
        .with_control(DialogControl::Text { id: "sill".into(), label: "Variogram sill (m², nugget included; blank: fitted):".into(), default: self.sill.clone() })
        .with_control(DialogControl::Text { id: "nugget".into(), label: "Variogram nugget (m²; blank: fitted):".into(), default: self.nugget.clone() })
        .submit_label("Smooth")
    }

    /// Whether the parsed line means the method and values shown.
    fn same_as(&self, a: &SmoothArgs) -> bool {
        use civil_engine::surface::SMOOTH_LAMBDA;
        match (a.how, self.method) {
            (SmoothKind::Laplace { iterations, lambda }, 0) => {
                let iter = self.iter.parse::<u32>().ok().unwrap_or(1);
                let lam = if self.lambda.is_empty() { SMOOTH_LAMBDA } else { match self.lambda.parse::<f64>() { Ok(l) => l, Err(_) => return false } };
                iterations == iter && lambda == lam
            }
            // A blank GRID is no grid; CENTROIDS=YES is the other way.
            (SmoothKind::Natural(SmoothMethod::Grid { dx, dy }), 1) => !self.centroids && smooth_grid(&self.grid) == Some((dx, dy)),
            (SmoothKind::Natural(SmoothMethod::Centroids), 1) => self.centroids && self.grid.is_empty(),
            (SmoothKind::Krige(how, v), 2) => {
                let spots = match how {
                    SmoothMethod::Grid { dx, dy } => !self.centroids && smooth_grid(&self.grid) == Some((dx, dy)),
                    SmoothMethod::Centroids => self.centroids && self.grid.is_empty(),
                };
                let num = |t: &str| if t.is_empty() { Some(None) } else { t.parse::<f64>().ok().map(Some) };
                let model = [None, Some(VariogramModel::Spherical), Some(VariogramModel::Exponential), Some(VariogramModel::Gaussian)][self.model];
                spots && v.model == model && num(&self.range) == Some(v.range) && num(&self.sill) == Some(v.sill) && num(&self.nugget) == Some(v.nugget)
            }
            _ => false,
        }
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        // The typed form's aside about its default method says nothing here.
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS).replace("; the default LAPLACE smooths the whole surface with ITER and LAMBDA", ""))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("METHOD=LAPLACE", "averaging"), ("METHOD=NN (natural neighbour)", "natural neighbour"), ("METHOD=KRIGE (kriging)", "kriging"), ("METHOD=NN", "natural neighbour"), ("METHOD=KRIGE", "kriging"), ("CENTROIDS=YES", "the centroids box"), ("METHOD", "Method"), ("CENTROIDS", "The centroids box"), ("ITER", "Passes"), ("LAMBDA", "Strength of each pass"), ("GRID", "Grid spacing"), ("POLY", "Region"), ("MODEL", "Variogram model"), ("RANGE", "Variogram range"), ("SILL", "Variogram sill"), ("NUGGET", "Variogram nugget")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("method") {
            if *index < SMOOTH_METHODS.len() {
                self.method = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("model") {
            if *index < SMOOTH_MODELS.len() {
                self.model = *index;
            }
        }
        if let Some(DialogValue::Bool(b)) = values.get("centroids") {
            self.centroids = *b;
        }
        for (id, field) in [("iter", &mut self.iter), ("lambda", &mut self.lambda), ("grid", &mut self.grid), ("poly", &mut self.poly), ("range", &mut self.range), ("sill", &mut self.sill), ("nugget", &mut self.nugget)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // One value, so the typed line's token can hold all of it.
        for (key, v) in [("ITER", &self.iter), ("LAMBDA", &self.lambda), ("GRID", &self.grid), ("POLY", &self.poly), ("RANGE", &self.range), ("SILL", &self.sill), ("NUGGET", &self.nugget)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{key}='{v}': one value, with no spaces"));
            }
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch (the command would otherwise
        // ask to pick a surface the dialog already chose).
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        // What OK will run. A blank value is the typed default and stays
        // off the line; the other method's values stay on it, for the
        // typed form's own message.
        let mut line = format!("RD_SURFSMOOTH {name} METHOD={}", SMOOTH_METHODS[self.method]);
        for (k, v) in [("ITER", &self.iter), ("LAMBDA", &self.lambda), ("GRID", &self.grid)] {
            if !v.is_empty() {
                line.push_str(&format!(" {k}={v}"));
            }
        }
        if self.centroids {
            line.push_str(" CENTROIDS=YES");
        }
        if !self.poly.is_empty() {
            line.push_str(&format!(" POLY={}", self.poly));
        }
        if self.model > 0 {
            line.push_str(&format!(" MODEL={}", SMOOTH_MODELS[self.model]));
        }
        for (k, v) in [("RANGE", &self.range), ("SILL", &self.sill), ("NUGGET", &self.nugget)] {
            if !v.is_empty() {
                line.push_str(&format!(" {k}={v}"));
            }
        }
        // The typed form's own checks, on the line OK would dispatch.
        let a = smooth_args(line.strip_prefix("RD_SURFSMOOTH ").unwrap())?;
        if a.hex.is_some() || a.name != *name || a.poly.as_deref().unwrap_or("") != self.poly || !self.same_as(&a) {
            return Err("the typed line would read the surface or the smoothing differently".into());
        }
        // POLY is typed coordinates here (the label offers no handle):
        // check them before the dialog closes, as the command will.
        if !self.poly.is_empty() {
            parse_polygon(&self.poly)?;
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfSmoothDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFSMOOTH  {e}. Fix the values:"),
            None => "RD_SURFSMOOTH  Smooth surface:".into(),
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

/// "x,y;x,y;x,y[;…]" (easting first, as every typed point) → a polygon of
/// at least 3 vertices (a closing vertex equal to the first is dropped).
pub(super) fn parse_polygon(v: &str) -> Result<Vec<Point>, String> {
    let mut pts = v.split(';').filter(|t| !t.trim().is_empty()).map(|t| typed_point("POLY", t.trim())).collect::<Result<Vec<_>, _>>()?;
    if pts.len() > 3 && pts.first().unwrap().distance(*pts.last().unwrap()) < 1e-9 {
        pts.pop();
    }
    if pts.len() < 3 {
        return Err(format!("POLY={v}: give at least 3 vertices, <x>,<y>;<x>,<y>;<x>,<y>…"));
    }
    Ok(pts)
}

/// The surface a whole-surface edit works on: a picked `#hex` surface, the
/// name (with `_` for spaces), or the only one; `None` after starting a
/// surface pick that re-runs `cmd` with `opts`.
fn edit_target(host: &mut dyn HostApi, p: &Project, cmd: &'static str, opts: &[(String, String)], hex: Option<&str>, name: &str) -> Result<Option<civil_engine::surface::SurfaceData>, String> {
    if let Some(h) = hex {
        return p.surface_stored(&picked_surface(host, h)?).map(Some);
    }
    if name.is_empty() && p.surfaces().len() > 1 {
        host.start_interactive(crate::commands::polished(Box::new(PickSurface { command: cmd, args: opts_text(opts) })));
        return Ok(None);
    }
    p.surface(name).map(Some)
}

/// Apply `edit` to `s`, save, redraw and refresh its profiles (one undo step).
fn save_edit(host: &mut dyn HostApi, p: &Project, s: &mut civil_engine::surface::SurfaceData, cmd: &str, edit: civil_engine::surface::SurfaceEdit) -> Result<(), String> {
    s.edit_with(edit.clone(), &|n| p.surface_tin(n)).map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
    p.save_surface(s)?;
    host.push_undo(&undo_cmd(cmd));
    draw_surface(host, p, s);
    refresh_surface_profiles(host, p, s);
    host.bump_geometry();
    host.set_dirty();
    Ok(())
}

/// The typed `RD_SURFRAISE` arguments, or a message. Shared with
/// [`SurfRaiseDialog`], so its line reads as the typed form does.
struct RaiseArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    dz: f64,
}

/// `args` as `RD_SURFRAISE` reads them.
fn raise_args(args: &str) -> Result<RaiseArgs, String> {
    let (opts, hex, name) = split_args(args);
    let mut dz = None;
    for (k, v) in &opts {
        match k.as_str() {
            "DZ" => dz = Some(v.parse::<f64>().ok().filter(|d| d.is_finite() && *d != 0.0).ok_or_else(|| format!("DZ={v}: a number other than 0 (negative lowers)"))?),
            _ => return Err(format!("Unknown option '{k}' (DZ)")),
        }
    }
    let dz = dz.ok_or("Give the change in elevation: RD_SURFRAISE [surface] DZ=<m> (negative lowers).")?;
    Ok(RaiseArgs { opts, hex, name, dz })
}

/// `RD_SURFRAISE [surface] DZ=<m>`: raise (or lower) the whole surface
/// (Civil 3D's Raise/Lower Surface). A surface edit: replayed on rebuild,
/// listed and taken back by `RD_SURFEDITS`. Bare, with a project open,
/// [`SurfRaiseDialog`] asks for the surface and DZ; with no surfaces it
/// says so.
pub fn surf_raise(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfRaiseDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = raise_args(args)?;
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFRAISE", &a.opts, a.hex.as_deref(), &a.name)? else { return Ok(()) };
        let edit = SurfaceEdit::Raise { dz: a.dz };
        save_edit(host, &p, &mut s, "RD_SURFRAISE", edit.clone())?;
        host.push_info(&say_the_buttons(&format!("Civil-OCS: {}: {edit} m ({}). RD_SURFEDITS lists it and takes it back.", s.name, plural(s.tin.vertices.len(), "point"))));
        Ok(())
    });
}

/// The bare `RD_SURFRAISE` dialog: the surface and the change in elevation.
/// OK checks the values as the typed form would and dispatches it; a
/// refusal reopens the dialog with the message and the values as given.
/// Cancel changes nothing.
struct SurfRaiseDialog {
    surfaces: Vec<String>,
    surface: usize,
    dz: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfRaiseDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surface: 0, dz: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Raise / Lower Surface").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Raises the whole surface, or lowers it with a negative value. Nothing moves in plan.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Text { id: "dz".into(), label: "Raise by (m, negative lowers):".into(), default: self.dz.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("DZ", "Raise by")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("dz") {
            self.dz = t.trim().to_owned();
        }
        // One number, so the typed line's DZ= token is all of it.
        if self.dz.split_whitespace().count() > 1 {
            return Err(format!("DZ='{}': one number in metres (negative lowers)", self.dz));
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        let line = format!("RD_SURFRAISE {name} DZ={}", self.dz);
        // The typed form's own checks, on the line OK would dispatch.
        let a = raise_args(line.strip_prefix("RD_SURFRAISE ").unwrap())?;
        if a.hex.is_some() || a.name != *name {
            return Err(format!("the typed line would read the surface as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfRaiseDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFRAISE  {e}. Fix the values:"),
            None => "RD_SURFRAISE  Raise / lower surface:".into(),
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

/// The typed `RD_SURFPTELEV` arguments, or a message. Shared with
/// [`SurfPtElevDialog`], so its line reads as the typed form does.
struct PtElevArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    at: Point,
    z: Option<f64>,
    dz: Option<f64>,
}

const PTELEV_USAGE: &str = "RD_SURFPTELEV [surface] AT=<x>,<y> Z=<m>|DZ=<m>";

/// `args` as `RD_SURFPTELEV` reads them.
fn pt_elev_args(args: &str) -> Result<PtElevArgs, String> {
    let (opts, hex, name) = split_args(args);
    let (mut at, mut z, mut dz) = (None, None, None);
    let num = |k: &str, v: &str| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{k}={v}: needs a number"));
    for (k, v) in &opts {
        match k.as_str() {
            // x,y (easting first), as every typed AT=.
            "AT" => at = Some(at_ne(v).map(|[n, e]| Point::new(n, e))?),
            "Z" => z = Some(num("Z", v)?),
            "DZ" => dz = Some(num("DZ", v)?),
            _ => return Err(format!("Unknown option '{k}'. {PTELEV_USAGE}")),
        }
    }
    let at = at.ok_or_else(|| format!("Give the point: {PTELEV_USAGE}"))?;
    if z.is_some() == dz.is_some() {
        return Err(format!("Give Z= or DZ=, one of them. {PTELEV_USAGE}"));
    }
    Ok(PtElevArgs { opts, hex, name, at, z, dz })
}

/// `RD_SURFPTELEV [surface] AT=<x>,<y> Z=<m>|DZ=<m>`: set the elevation of
/// the surface point nearest AT (within 1 m in plan; Civil 3D's Modify
/// Point). DZ is added to its elevation now; the edit stores the result, so
/// a rebuild sets the same elevation. Bare, with a project open,
/// [`SurfPtElevDialog`] asks for the surface, AT, Z or DZ; with no surfaces
/// it says so.
pub fn surf_pt_elev(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::{SurfaceEdit, SET_ELEV_REACH};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfPtElevDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = pt_elev_args(args)?;
        let at = a.at;
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFPTELEV", &a.opts, a.hex.as_deref(), &a.name)? else { return Ok(()) };
        let (i, d) = s.tin.nearest_vertex(at).ok_or_else(|| format!("Surface '{}' has no points.", s.name))?;
        if d > SET_ELEV_REACH {
            return Err(format!("{}: no surface point within {SET_ELEV_REACH} m of N {:.3} E {:.3} (nearest is {d:.3} m away).", s.name, at.n, at.e));
        }
        let [vn, ve, old] = s.tin.vertices[i];
        let z = a.z.unwrap_or_else(|| old + a.dz.unwrap_or_default());
        save_edit(host, &p, &mut s, "RD_SURFPTELEV", SurfaceEdit::SetElev { n: at.n, e: at.e, z })?;
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: point N {vn:.3} E {ve:.3} ({d:.3} m from AT) from Z {old:.3} to {z:.3}. RD_SURFEDITS lists it and takes it back.",
            s.name
        )));
        Ok(())
    });
}

/// The bare `RD_SURFPTELEV` dialog: the surface, AT (northing and easting)
/// and Z (the new elevation) or DZ (the change). OK checks the values as
/// the typed form would (the line it dispatches is parsed again) and
/// dispatches it; a refusal reopens the dialog with the message and the
/// values as given. Cancel changes nothing.
struct SurfPtElevDialog {
    surfaces: Vec<String>,
    surface: usize,
    n: String,
    e: String,
    /// 0 = Z (set), 1 = DZ (change).
    mode: usize,
    value: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfPtElevDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surface: 0, n: String::new(), e: String::new(), mode: 0, value: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Set Point Elevation").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Sets the elevation of the surface point nearest the location, which must be within 1 m of it in plan.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Text { id: "n".into(), label: "Northing (m):".into(), default: self.n.clone() })
        .with_control(DialogControl::Text { id: "e".into(), label: "Easting (m):".into(), default: self.e.clone() })
        .with_control(DialogControl::Choice { id: "mode".into(), label: "Set:".into(), options: vec!["A new elevation".into(), "A change in elevation".into()], default_index: self.mode })
        .with_control(DialogControl::Text { id: "value".into(), label: "Value (m):".into(), default: self.value.clone() })
        .submit_label("Apply")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("AT", "Easting and northing"), ("Z", "New elevation"), ("DZ", "Change in elevation")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Choice { index, .. }) = values.get("mode") {
            if *index < 2 {
                self.mode = *index;
            }
        }
        for (id, field) in [("n", &mut self.n), ("e", &mut self.e), ("value", &mut self.value)] {
            if let Some(DialogValue::Text(t)) = values.get(id) {
                *field = t.trim().to_owned();
            }
        }
        // One number each, so the typed line's AT=, Z= and DZ= tokens are
        // all of them.
        for (what, v) in [("Northing", &self.n), ("Easting", &self.e), ("Value", &self.value)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{what} '{v}': one number in metres"));
            }
        }
        // Each box is named in its own refusal: the line's AT= joins them
        // as x,y, which would name neither.
        for (what, v) in [("Northing", &self.n), ("Easting", &self.e)] {
            if v.parse::<f64>().ok().filter(|x| x.is_finite()).is_none() {
                return Err(if v.is_empty() { format!("{what}: needs a number") } else { format!("{what} '{v}': needs a number") });
            }
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        let mode = if self.mode == 0 { "Z" } else { "DZ" };
        // The line's AT= is x,y: the easting field first.
        let line = format!("RD_SURFPTELEV {name} AT={},{} {mode}={}", self.e, self.n, self.value);
        // The typed form's own checks, on the line OK would dispatch.
        let a = pt_elev_args(line.strip_prefix("RD_SURFPTELEV ").unwrap())?;
        if a.hex.is_some() || a.name != *name {
            return Err(format!("the typed line would read the surface as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfPtElevDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFPTELEV  {e}. Fix the values:"),
            None => "RD_SURFPTELEV  Point elevation:".into(),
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

/// `RD_SURFDELPOLY [surface] POLY=<x>,<y>;<x>,<y>;…|<handle>`: delete the
/// surface points inside a polygon (given, or a closed polyline; a bare
/// `#handle` that isn't a surface is the polyline), each as RD_SURFDELPT
/// does: the hole is filled, or left open at the surface's edge. With no
/// polygon, pick the polyline.
pub fn surf_del_poly(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        let usage = "RD_SURFDELPOLY [surface] POLY=<x>,<y>;<x>,<y>;<x>,<y>… | POLY=<handle>";
        let (opts, hex, name) = split_args(args);
        let mut poly = None;
        for (k, v) in &opts {
            match k.as_str() {
                "POLY" => poly = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}'. {usage}")),
            }
        }
        // A bare pick is the surface when it is one, else the polyline.
        let (mut surf_hex, mut pl_hex) = (None, None);
        if let Some(h) = hex {
            let is_surface = u64::from_str_radix(&h, 16).ok().and_then(|x| Tag::picked(host, Handle::from(x))).is_some_and(|t| t.kind == "SURF");
            if is_surface {
                surf_hex = Some(h);
            } else if poly.is_none() {
                pl_hex = Some(h);
            } else {
                return Err(format!("A picked object and POLY= both given. {usage}"));
            }
        }
        if let Some(v) = &poly {
            if !v.contains(',') {
                pl_hex = Some(v.trim_start_matches('#').to_owned());
            }
        }
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFDELPOLY", &opts, surf_hex.as_deref(), &name)? else { return Ok(()) };
        let polygon = match (&poly, pl_hex) {
            (_, Some(h)) => closed_polyline(host, &h)?,
            (Some(v), None) => parse_polygon(v)?,
            (None, None) => {
                let args = format!("{} {}", s.name.replace(' ', "_"), opts_text(&opts));
                host.start_interactive(crate::commands::polished(Box::new(PickObject { command: "RD_SURFDELPOLY", args: args.trim().to_owned(), prompt: "Select a closed polyline (the surface points inside are deleted):" })));
                return Ok(());
            }
        };
        let before = (s.tin.vertices.len(), s.tin.triangles.len());
        save_edit(host, &p, &mut s, "RD_SURFDELPOLY", SurfaceEdit::DeleteInPolygon { poly: polygon })?;
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: deleted {} inside the polygon; {} points and {} triangles left (was {} and {}). RD_SURFEDITS lists it and takes it back.",
            s.name,
            plural(before.0 - s.tin.vertices.len(), "point"),
            s.tin.vertices.len(),
            s.tin.triangles.len(),
            before.0,
            before.1
        )));
        Ok(())
    });
}

/// `RD_SURFADDLINE [surface] AT=<x>,<y>;<x>,<y>`: Civil 3D's Add Line.
/// Each end snaps to the nearest surface point within 1 m, and the edges
/// the line crosses are flipped until it is an edge (see
/// `Tin::add_line`); refused across a breakline, contour or the border.
/// With no `AT=`, pick the two ends of each line in a loop, applied at
/// Enter.
pub fn surf_add_line(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        let usage = "RD_SURFADDLINE [surface] AT=<x>,<y>;<x>,<y>";
        let (opts, hex, name) = split_args(args);
        let mut at = None;
        for (k, v) in &opts {
            match k.as_str() {
                "AT" => {
                    let (a, b) = v.split_once(';').ok_or_else(|| format!("AT={v}: give both ends. {usage}"))?;
                    // Each end x,y (easting first), as every typed AT=.
                    let end = |t: &str| at_ne(t.trim()).map(|[n, e]| Point::new(n, e));
                    at = Some((end(a)?, end(b)?));
                }
                _ => return Err(format!("Unknown option '{k}'. {usage}")),
            }
        }
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFADDLINE", &opts, hex.as_deref(), &name)? else { return Ok(()) };
        let Some((a, b)) = at else {
            host.start_interactive(crate::commands::polished(Box::new(PickLineEnds { label: s.name.clone(), target: s.name.replace(' ', "_"), first: None, lines: Vec::new(), done: Vec::new() })));
            return Ok(());
        };
        let edit = SurfaceEdit::AddLine { a: [a.n, a.e], b: [b.n, b.e] };
        // Try it first: a line that already is an edge isn't recorded.
        let changed = s.tin.clone().add_line(a, b, &s.constraint_lines()).map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
        if !changed {
            return Err(format!("{}: that line already is an edge of the surface. Nothing changed.", s.name));
        }
        save_edit(host, &p, &mut s, "RD_SURFADDLINE", edit.clone())?;
        host.push_info(&say_the_buttons(&format!("Civil-OCS: {}: {edit} (ends snapped to the nearest surface points). RD_SURFEDITS lists it and takes it back.", s.name)));
        Ok(())
    });
}

/// RD_SURFADDLINE's clicks: two per line, one `AT=` line each pair, run
/// at Enter.
struct PickLineEnds {
    label: String,
    /// The surface on the lines, with `_` for spaces.
    target: String,
    first: Option<[f64; 3]>,
    lines: Vec<String>,
    /// The lines clicked so far, for the preview.
    done: Vec<[[f64; 3]; 2]>,
}

impl InteractiveCommand for PickLineEnds {
    fn prompt(&self) -> String {
        let what = if self.first.is_some() { "pick the line's other end" } else { "pick the first end of a line" };
        format!("RD_SURFADDLINE  {}: {what} ({} picked), Enter to apply:", self.label, plural(self.lines.len(), "line"))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        match self.first.take() {
            None => self.first = Some(pt),
            // Picks are x = easting, y = northing, and so is the line's AT=.
            Some(f) => {
                self.done.push([f, pt]);
                self.lines.push(line(&["RD_SURFADDLINE", &format!("AT={},{};{},{}", f[0], f[1], pt[0], pt[1]), &self.target]))
            }
        }
        CommandStep::NeedPoint
    }
    /// The lines clicked so far and the one being drawn (they are added
    /// at Enter).
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        let mut out: Vec<PreviewWire> = self.done.iter().flat_map(|l| crate::station_pick::picked_chain(&l[..1], l[1])).collect();
        if let Some(f) = self.first {
            out.extend(crate::station_pick::picked_chain(&[f], pt));
        }
        out
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// `RD_SURFDELLINE [surface]` picks lines one at a time (see `surf_edit`);
/// `RD_SURFDELLINE [surface] POLY=<x>,<y>;…|<handle>` deletes every line
/// inside or crossing the polygon, with the triangles on both sides.
pub fn surf_del_line(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    if !args.split_whitespace().any(|t| t.len() >= 5 && t[..5].eq_ignore_ascii_case("POLY=")) {
        return super::surf_edit(host, "RD_SURFDELLINE", args);
    }
    report(host, |host| {
        let usage = "RD_SURFDELLINE [surface] POLY=<x>,<y>;<x>,<y>;<x>,<y>… | POLY=<handle>";
        let (opts, hex, name) = split_args(args);
        let mut poly = None;
        for (k, v) in &opts {
            match k.as_str() {
                "POLY" => poly = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}'. {usage}")),
            }
        }
        let (surf_hex, region) = optional_region(host, hex, poly.as_deref(), usage)?;
        let polygon = region.ok_or_else(|| format!("Give the polygon. {usage}"))?;
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFDELLINE", &opts, surf_hex.as_deref(), &name)? else { return Ok(()) };
        let before = (s.tin.vertices.len(), s.tin.triangles.len());
        save_edit(host, &p, &mut s, "RD_SURFDELLINE", SurfaceEdit::DeleteLinesInPolygon { poly: polygon })?;
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: deleted {} with a line inside or crossing the polygon; {} points and {} triangles left (was {} and {}). RD_SURFEDITS lists it and takes it back.",
            s.name,
            plural(before.1 - s.tin.triangles.len(), "triangle"),
            s.tin.vertices.len(),
            s.tin.triangles.len(),
            before.0,
            before.1
        )));
        Ok(())
    });
}

/// The outline of closed polyline `h` (hex handle), in plan.
fn closed_polyline(host: &mut dyn HostApi, h: &str) -> Result<Vec<Point>, String> {
    let handle = Handle::from(u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
    let segs = match host.entities_batch(&[handle])?.into_iter().next().flatten() {
        Some(e @ (EntityType::LwPolyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline(_) | EntityType::Polyline3D(_))) => draw::entity_segments(&e).unwrap_or_default(),
        Some(_) => return Err(format!("Object {h} is not a polyline. Pick a closed polyline.")),
        None => return Err(format!("Object {h} is not in the drawing.")),
    };
    draw::closed_outline(&segs, 0.1).ok_or_else(|| format!("Polyline {h} is not closed (its ends are more than 1 mm apart)."))
}

/// An optional `POLY=` region (points, or a closed polyline's handle); a
/// bare `#handle` is the surface when it is one, else the polyline. Returns
/// the surface's handle, if picked, and the region.
fn optional_region(host: &mut dyn HostApi, hex: Option<String>, poly: Option<&str>, usage: &str) -> Result<(Option<String>, Option<Vec<Point>>), String> {
    let (mut surf_hex, mut pl_hex) = (None, None);
    if let Some(h) = hex {
        let is_surface = u64::from_str_radix(&h, 16).ok().and_then(|x| Tag::picked(host, Handle::from(x))).is_some_and(|t| t.kind == "SURF");
        if is_surface {
            surf_hex = Some(h);
        } else if poly.is_none() {
            pl_hex = Some(h);
        } else {
            return Err(format!("A picked object and POLY= both given. {usage}"));
        }
    }
    if let Some(v) = poly {
        if !v.contains(',') {
            pl_hex = Some(v.trim_start_matches('#').to_owned());
        }
    }
    let region = match (poly, pl_hex) {
        (_, Some(h)) => Some(closed_polyline(host, &h)?),
        (Some(v), None) => Some(parse_polygon(v)?),
        (None, None) => None,
    };
    Ok((surf_hex, region))
}

/// The typed `RD_SURFSIMPLIFY` arguments, or a message. Shared with
/// [`SurfSimplifyDialog`], so its line reads as the typed form does.
struct SimplifyArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    max_dz: f64,
    keep: Option<f64>,
    poly: Option<String>,
}

const SIMPLIFY_USAGE: &str = "RD_SURFSIMPLIFY [surface] MAXDZ=<m> [KEEP=<pct>] [POLY=<x>,<y>;<x>,<y>;… | POLY=<handle>]";

/// `args` as `RD_SURFSIMPLIFY` reads them.
fn simplify_args(args: &str) -> Result<SimplifyArgs, String> {
    let (opts, hex, name) = split_args(args);
    let (mut max_dz, mut keep, mut poly) = (None, None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "MAXDZ" => max_dz = Some(v.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(|| format!("MAXDZ={v}: a change in elevation above 0 (m)"))?),
            "KEEP" => keep = Some(v.trim_end_matches('%').parse::<f64>().ok().filter(|k| k.is_finite() && (0.0..100.0).contains(k)).ok_or_else(|| format!("KEEP={v}: a percentage of points to keep, 0 or more and under 100"))?),
            "POLY" => poly = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}'. {SIMPLIFY_USAGE}")),
        }
    }
    let max_dz = max_dz.ok_or_else(|| format!("Give the largest change in elevation allowed: {SIMPLIFY_USAGE}"))?;
    Ok(SimplifyArgs { opts, hex, name, max_dz, keep, poly })
}

/// `RD_SURFSIMPLIFY [surface] MAXDZ=<m> [KEEP=<pct>] [POLY=<x>,<y>;…|<handle>]`:
/// Civil 3D's Simplify Surface by point removal (see `Tin::simplify`):
/// interior points go, least change first, while the surface stays within
/// MAXDZ of every removed point; KEEP stops at that percentage of the
/// points (in the polygon, when given). Border, breakline and contour
/// points stay. A bare `#handle` that isn't a surface is the polygon.
/// Bare, with a project open, [`SurfSimplifyDialog`] asks for the surface,
/// MAXDZ and KEEP; with no surfaces it says so.
pub fn surf_simplify(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfSimplifyDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = simplify_args(args)?;
        let (surf_hex, region) = optional_region(host, a.hex, a.poly.as_deref(), SIMPLIFY_USAGE)?;
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFSIMPLIFY", &a.opts, surf_hex.as_deref(), &a.name)? else { return Ok(()) };
        let edit = SurfaceEdit::Simplify { max_dz: a.max_dz, keep: a.keep, region };
        // Try it first: an edit that removes nothing isn't recorded.
        let mut trial = s.clone();
        trial.edit(edit.clone()).map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
        if trial.tin.vertices.len() == s.tin.vertices.len() {
            return Err(format!("{}: no point can be removed with the surface staying within {} m of it{}. Nothing changed.", s.name, a.max_dz, if a.keep.is_some() { " (or KEEP is already reached)" } else { "" }));
        }
        let before = (s.tin.vertices.len(), s.tin.triangles.len());
        save_edit(host, &p, &mut s, "RD_SURFSIMPLIFY", edit.clone())?;
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: {edit}: removed {}; {} points and {} triangles left (was {} and {}). Border, breakline and contour points are kept. RD_SURFEDITS lists it and takes it back.",
            s.name,
            plural(before.0 - s.tin.vertices.len(), "point"),
            s.tin.vertices.len(),
            s.tin.triangles.len(),
            before.0,
            before.1
        )));
        Ok(())
    });
}

/// The bare `RD_SURFSIMPLIFY` dialog: the surface, MAXDZ and KEEP. OK
/// checks the values as the typed form would (the line it dispatches is
/// parsed again) and dispatches it; a refusal reopens the dialog with the
/// message and the values as given. Cancel changes nothing. There is no
/// polygon tick: the typed form can't ask for a pick (no `POLY=PICK`), so
/// limiting the area stays on the typed line.
struct SurfSimplifyDialog {
    surfaces: Vec<String>,
    surface: usize,
    max_dz: String,
    keep: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfSimplifyDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surface: 0, max_dz: String::new(), keep: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Simplify Surface").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Removes the points that change the surface least, one at a time, while it stays within the tolerance of every point removed.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Text { id: "maxdz".into(), label: "Tolerance (m, above 0):".into(), default: self.max_dz.clone() })
        .with_control(DialogControl::Text { id: "keep".into(), label: "Stop when this share of the points is left (%, blank: no limit):".into(), default: self.keep.clone() })
        .submit_label("Simplify")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("MAXDZ", "Tolerance"), ("KEEP", "Share of the points left")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("maxdz") {
            self.max_dz = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("keep") {
            self.keep = t.trim().to_owned();
        }
        // One number each, so the typed line's MAXDZ= and KEEP= tokens are
        // all of them.
        if self.max_dz.split_whitespace().count() > 1 {
            return Err(format!("MAXDZ='{}': one number in metres", self.max_dz));
        }
        if self.keep.split_whitespace().count() > 1 {
            return Err(format!("KEEP='{}': one number, 0 or more and under 100", self.keep));
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        let keep = if self.keep.is_empty() { String::new() } else { format!(" KEEP={}", self.keep) };
        let line = format!("RD_SURFSIMPLIFY {name} MAXDZ={}{keep}", self.max_dz);
        // The typed form's own checks, on the line OK would dispatch.
        let a = simplify_args(line.strip_prefix("RD_SURFSIMPLIFY ").unwrap())?;
        if a.hex.is_some() || a.poly.is_some() || a.name != *name {
            return Err(format!("the typed line would read the surface as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfSimplifyDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFSIMPLIFY  {e}. Fix the values:"),
            None => "RD_SURFSIMPLIFY  Simplify surface:".into(),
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

/// The typed `RD_SURFFLAT` arguments, or a message. Shared with
/// [`SurfFlatDialog`], so its line reads as the typed form does.
struct FlatArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    fill_gaps: Option<f64>,
    swap_edges: bool,
    flat_tris: bool,
    flat_edges: bool,
}

const FLAT_USAGE: &str = "RD_SURFFLAT [surface] [OPTS=gaps,swap,tris,edges] [GAP=<m>]";

/// `args` as `RD_SURFFLAT` reads them.
fn flat_args(args: &str) -> Result<FlatArgs, String> {
    use civil_engine::surface::DEFAULT_FLAT_GAP;
    let (opts, hex, name) = split_args(args);
    let (mut which, mut gap) = (None, None);
    for (k, v) in &opts {
        match k.as_str() {
            "OPTS" => {
                let mut w = [false; 4];
                for o in v.split(',').map(str::trim).filter(|o| !o.is_empty()) {
                    let i = ["GAPS", "SWAP", "TRIS", "EDGES"].iter().position(|n| n.eq_ignore_ascii_case(o)).ok_or_else(|| format!("OPTS={v}: '{o}' is not one of gaps, swap, tris, edges"))?;
                    w[i] = true;
                }
                if !w.contains(&true) {
                    return Err(format!("OPTS={v}: name at least one of gaps, swap, tris, edges"));
                }
                which = Some(w);
            }
            "GAP" => gap = Some(v.parse::<f64>().ok().filter(|g| g.is_finite() && *g > 0.0).ok_or_else(|| format!("GAP={v}: the largest gap between contour ends to fill, above 0 (m)"))?),
            _ => return Err(format!("Unknown option '{k}'. {FLAT_USAGE}")),
        }
    }
    let [gaps, swap_edges, flat_tris, flat_edges] = which.unwrap_or([true; 4]);
    if gap.is_some() && !gaps {
        return Err(format!("GAP= is for the 'gaps' pass; add gaps to OPTS. {FLAT_USAGE}"));
    }
    Ok(FlatArgs { opts, hex, name, fill_gaps: gaps.then(|| gap.unwrap_or(DEFAULT_FLAT_GAP)), swap_edges, flat_tris, flat_edges })
}

/// `RD_SURFFLAT [surface] [OPTS=gaps,swap,tris,edges] [GAP=<m>]`: Civil
/// 3D's Minimize Flat Areas (see `Tin::minimize_flat`). OPTS picks the
/// passes (default all); GAP is the largest gap between open-contour ends
/// that `gaps` joins (default 5 m). Breakline and contour edges are kept.
/// Bare, with a project open, [`SurfFlatDialog`] asks for the surface, the
/// passes and GAP; with no surfaces it says so.
pub fn surf_flat(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::SurfaceEdit;
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfFlatDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = flat_args(args)?;
        let p = project::current(host)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFFLAT", &a.opts, a.hex.as_deref(), &a.name)? else { return Ok(()) };
        let edit = SurfaceEdit::MinimizeFlat { fill_gaps: a.fill_gaps, swap_edges: a.swap_edges, flat_tris: a.flat_tris, flat_edges: a.flat_edges };
        // Try it first: an edit that changes nothing isn't recorded.
        let mut trial = s.clone();
        let rep = trial.minimize_flat(&edit).map_err(|e| format!("{}: cannot {edit}: {e}. Nothing changed.", s.name))?;
        if trial.tin == s.tin {
            return Err(if rep.before == 0 {
                format!("{}: no flat triangles{}. Nothing changed.", s.name, if a.fill_gaps.is_some() { " and no contour gaps to fill" } else { "" })
            } else {
                format!("{}: {}, but none can be helped with these options (a hilltop or pit inside one contour, or a level top or pit with lower or higher points all round it, has nothing to slope towards). Nothing changed.", s.name, plural(rep.before, "flat triangle"))
            });
        }
        save_edit(host, &p, &mut s, "RD_SURFFLAT", edit.clone())?;
        let mut done = Vec::new();
        if a.fill_gaps.is_some() {
            done.push(format!("{} joined", plural(rep.joined, "contour gap")));
        }
        if a.swap_edges {
            done.push(format!("{} swapped", plural(rep.swapped, "edge")));
        }
        if a.flat_tris || a.flat_edges {
            done.push(format!("{} added", plural(rep.added, "point")));
        }
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: {edit}: flat triangles {} → {}; {}. Breakline and contour edges are kept. RD_SURFEDITS lists it and takes it back.",
            s.name,
            rep.before,
            rep.after,
            done.join(", ")
        )));
        Ok(())
    });
}

/// The bare `RD_SURFFLAT` dialog: the surface, a tick for each pass and
/// GAP. OK checks the values as the typed form would (the line it
/// dispatches is parsed again) and dispatches it; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes
/// nothing.
struct SurfFlatDialog {
    surfaces: Vec<String>,
    surface: usize,
    gaps: bool,
    swap: bool,
    tris: bool,
    edges: bool,
    gap: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfFlatDialog {
    /// All four passes ticked, as the typed form with no OPTS does.
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surface: 0, gaps: true, swap: true, tris: true, edges: true, gap: String::new(), error: None, closed: false }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        use civil_engine::surface::DEFAULT_FLAT_GAP;
        let check = |id: &str, label: &str, on: bool| DialogControl::Checkbox { id: id.into(), label: label.into(), default: on };
        let mut d = DialogDef::new("Minimize Flat Areas").width(500.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Removes flat triangles (all three corners at one elevation) as far as the ticked passes can. Breakline and contour edges are kept.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(check("gaps", "Join open contour ends that are close", self.gaps))
        .with_control(check("swap", "Swap flat triangles' edges", self.swap))
        .with_control(check("tris", "Add points at the middle of flat areas' edges", self.tris))
        .with_control(check("edges", "Add points on flat edges between sloped triangles", self.edges))
        .with_control(DialogControl::Text { id: "gap".into(), label: format!("Join contour ends closer than (m, blank: {DEFAULT_FLAT_GAP}):"), default: self.gap.clone() })
        .submit_label("Minimize")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("GAP", "Join contour ends closer than"), ("OPTS", "the ticked passes")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        let check = |id: &str, was: bool| match values.get(id) {
            Some(DialogValue::Bool(b)) => *b,
            _ => was,
        };
        self.gaps = check("gaps", self.gaps);
        self.swap = check("swap", self.swap);
        self.tris = check("tris", self.tris);
        self.edges = check("edges", self.edges);
        if let Some(DialogValue::Text(t)) = values.get("gap") {
            self.gap = t.trim().to_owned();
        }
        // One number, so the typed line's GAP= token is all of it.
        if self.gap.split_whitespace().count() > 1 {
            return Err(format!("GAP='{}': one number in metres", self.gap));
        }
        if !(self.gaps || self.swap || self.tris || self.edges) {
            return Err("Tick at least one of the four passes".into());
        }
        if !self.gap.is_empty() && !self.gaps {
            return Err("'Join contour ends closer than' is only used with 'Join open contour ends that are close' ticked; tick it or clear the distance".into());
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        // The passes ticked, in the typed form's order. None ticked reads
        // as OPTS= and gets the typed form's own message.
        let passes: Vec<&str> = [("gaps", self.gaps), ("swap", self.swap), ("tris", self.tris), ("edges", self.edges)].iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
        let gap = if self.gap.is_empty() { String::new() } else { format!(" GAP={}", self.gap) };
        let line = format!("RD_SURFFLAT {name} OPTS={}{gap}", passes.join(","));
        // The typed form's own checks, on the line OK would dispatch.
        let a = flat_args(line.strip_prefix("RD_SURFFLAT ").unwrap())?;
        let passes = (a.fill_gaps.is_some(), a.swap_edges, a.flat_tris, a.flat_edges);
        if a.hex.is_some() || a.name != *name || passes != (self.gaps, self.swap, self.tris, self.edges) {
            return Err("the typed line would read the surface or passes differently".into());
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfFlatDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFFLAT  {e}. Fix the values:"),
            None => "RD_SURFFLAT  Minimize flat areas:".into(),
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

/// The typed `RD_SURFPASTE` arguments, or a message. Shared with
/// [`SurfPasteDialog`], so its line reads as the typed form does.
struct PasteArgs {
    opts: Vec<(String, String)>,
    hex: Option<String>,
    name: String,
    from: String,
}

/// `args` as `RD_SURFPASTE` reads them.
fn paste_args(args: &str) -> Result<PasteArgs, String> {
    let usage = "RD_SURFPASTE [surface] FROM=<surface>";
    let (opts, hex, name) = split_args(args);
    let mut from = None;
    for (k, v) in &opts {
        match k.as_str() {
            "FROM" => from = Some(v.clone()),
            _ => return Err(format!("Unknown option '{k}'. {usage}")),
        }
    }
    let from = from.filter(|f| !f.is_empty()).ok_or_else(|| format!("Name the surface to paste: {usage}"))?;
    Ok(PasteArgs { opts, hex, name, from })
}

/// `RD_SURFPASTE [surface] FROM=<surface>`: paste another surface over
/// this one (Civil 3D's Paste Surface; see `Tin::paste`). A surface edit,
/// replayed on rebuild with the other surface as it is then. Self-pastes and
/// loops (A pastes B, which pastes A) are refused. Bare, with two surfaces,
/// [`SurfPasteDialog`] asks for the surface to paste into and the one to
/// paste from; with fewer than two it says so.
pub fn surf_paste(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::{paste_loop, SurfaceEdit};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfPasteDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' needs two surfaces to paste: one to paste into and one to paste from. Make them with RD_SURFCREATE.", p.name)),
            };
        }
        let a = paste_args(args)?;
        let p = project::current(host)?;
        let other = p.surface(&a.from)?;
        let Some(mut s) = edit_target(host, &p, "RD_SURFPASTE", &a.opts, a.hex.as_deref(), &a.name)? else { return Ok(()) };
        if other.name.eq_ignore_ascii_case(&s.name) {
            return Err(format!("A surface can't be pasted into itself ('{}').", s.name));
        }
        if paste_loop(&s.name, &other.name, &p.surfaces()) {
            return Err(format!("'{}' already pastes '{}' (directly or through other pastes), so pasting it into '{}' would make a loop.", other.name, s.name, s.name));
        }
        let before = (s.tin.vertices.len(), s.tin.triangles.len());
        save_edit(host, &p, &mut s, "RD_SURFPASTE", SurfaceEdit::Paste { surface: other.name.clone() })?;
        host.push_info(&say_the_buttons(&format!(
            "Civil-OCS: {}: pasted '{}'; {} points and {} triangles (was {} and {}). It isn't updated when '{}' changes: each rebuild of '{}' pastes '{}' as it is then. RD_SURFEDITS lists it and takes it back.",
            s.name, other.name, s.tin.vertices.len(), s.tin.triangles.len(), before.0, before.1, other.name, s.name, other.name
        )));
        Ok(())
    });
}

/// The bare `RD_SURFPASTE` dialog: the surface to paste into and the one to
/// paste from. OK checks the values as the typed form would (self-pastes and
/// paste loops included) and dispatches its line; a refusal reopens the
/// dialog with the message and the values as given. Cancel changes nothing.
struct SurfPasteDialog {
    surfaces: Vec<civil_engine::surface::SurfaceData>,
    surface: usize,
    from: usize,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
}

impl SurfPasteDialog {
    fn new(surfaces: Vec<civil_engine::surface::SurfaceData>) -> Self {
        // The surface selected in the drawing is the one pasted INTO, as
        // every other surface tool edits the selected one (batch 5); FROM
        // is then the first other surface.
        let selected = super::dialog_rules::selection().surface;
        let surface = selected.and_then(|s| surfaces.iter().position(|d| d.name.eq_ignore_ascii_case(&s))).unwrap_or(0);
        Self { surfaces, surface, from: usize::from(surface == 0), error: None, closed: false }
    }

    /// `None` with fewer than two surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces = p.surfaces();
        (surfaces.len() >= 2).then(|| Self::new(surfaces))
    }

    fn names(&self) -> Vec<String> {
        self.surfaces.iter().map(|s| s.name.clone()).collect()
    }

    /// The surface the typed line finds for `FROM=<token>`, as the command
    /// does (through [`find_named`]).
    fn pasted_by(&self, token: &str) -> Option<&str> {
        let names: Vec<&str> = self.surfaces.iter().map(|s| s.name.as_str()).collect();
        find_named(&names, token).map(|i| self.surfaces[i].name.as_str())
    }

    fn dialog(&self) -> DialogDef {
        let names = self.names();
        let mut d = DialogDef::new("Paste Surface").width(440.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "Pastes the second surface over the first, which then follows it on each rebuild. A surface can't paste itself, nor one that already pastes it.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Paste into surface:".into(), options: names.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice { id: "from".into(), label: "From surface:".into(), options: names, default_index: self.from })
        .submit_label("Paste")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("FROM", "From surface")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.from = choice("from", self.surfaces.len(), self.from);
        let target = self.surfaces[self.surface].name.clone();
        let from = self.surfaces[self.from].name.clone();
        // The typed line carries the target as words: what it can't carry
        // is refused here, before dispatch.
        let words = target.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != target || target.contains(['=', '#']) {
            return Err(format!("'{target}': the typed line can't carry this surface's name (single spaces between words; no = or #)"));
        }
        // FROM is one word, so its spaces ride as _; the typed form reads
        // them back, unless a surface's own _ gets in the way.
        let from_token = from.replace(' ', "_");
        match self.pasted_by(&from_token) {
            Some(n) if n.eq_ignore_ascii_case(&from) => {}
            Some(n) => return Err(format!("FROM={from_token} would read '{n}', not '{from}' (the typed line reads _ as a space)")),
            None => return Err(format!("FROM={from_token} would name no surface (the typed line reads _ as a space)")),
        }
        if target.eq_ignore_ascii_case(&from) {
            return Err(format!("A surface can't be pasted into itself ('{target}')."));
        }
        // The typed form's own checks, on the line OK would dispatch.
        let line = format!("RD_SURFPASTE {target} FROM={from_token}");
        let a = paste_args(line.strip_prefix("RD_SURFPASTE ").unwrap())?;
        if a.hex.is_some() || a.name != target || a.from != from_token {
            return Err(format!("the typed line would read the surfaces as '{}' and '{}'", a.name, a.from));
        }
        if civil_engine::surface::paste_loop(&target, &from, &self.surfaces) {
            return Err(format!("'{from}' already pastes '{target}' (directly or through other pastes), so pasting it into '{target}' would make a loop."));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfPasteDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("RD_SURFPASTE  {e}. Fix the values:"),
            None => "RD_SURFPASTE  Paste surface:".into(),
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

/// `RD_SURFADDPT [surface] Z=<elev>` picks where to add points (see
/// `surf_edit`). Bare, with a project open, [`SurfAddPtDialog`] asks for the
/// surface and elevation; with no surfaces it says so.
pub fn surf_add_point(host: &mut dyn HostApi, args: &str) {
    if !args.trim().is_empty() {
        return super::surf_edit(host, "RD_SURFADDPT", args);
    }
    report(host, |host| {
        let p = project::current(host)?;
        match SurfAddPtDialog::from_project(&p) {
            Some(d) => {
                host.start_interactive(crate::commands::polished(Box::new(d)));
                Ok(())
            }
            None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
        }
    });
}

/// The bare `RD_SURFADDPT` dialog: the surface and the new points'
/// elevation. OK checks the values as the typed form would (the line it
/// dispatches is parsed again) and then runs the typed pick loop in this
/// dialog's interactive, because a Dispatch may not lead into
/// `start_interactive`; a refusal reopens the dialog with the message and
/// the values as given. Cancel changes nothing.
struct SurfAddPtDialog {
    surfaces: Vec<String>,
    surface: usize,
    z: String,
    error: Option<String>,
    /// OK or Cancel was given (see `SurfExtractDialog`).
    closed: bool,
    /// After OK: the point picks, run here because a Dispatch may not lead
    /// into `start_interactive` (the host's Enter would cancel it).
    then: Option<PickSurfaceEdit>,
}

impl SurfAddPtDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self { surfaces, surface: 0, z: String::new(), error: None, closed: false, then: None }
    }

    /// `None` when the project has no surfaces.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Point").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "After OK, click where to add points, each at this elevation; Enter applies them.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Text { id: "z".into(), label: "Elevation (m):".into(), default: self.z.clone() })
        .submit_label("Add points")
    }

    /// Keep the submitted values, then the line to dispatch for them, or
    /// why the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("Z", "Elevation"), ("AT", "Location")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        if let Some(DialogValue::Choice { index, .. }) = values.get("surface") {
            if *index < self.surfaces.len() {
                self.surface = *index;
            }
        }
        if let Some(DialogValue::Text(t)) = values.get("z") {
            self.z = t.trim().to_owned();
        }
        // One number, so the typed line's Z= token is all of it.
        if self.z.split_whitespace().count() > 1 {
            return Err(format!("Z='{}': one elevation in metres", self.z));
        }
        let name = &self.surfaces[self.surface];
        // The typed line carries the name as words: what it can't carry
        // is refused here, before dispatch.
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if words != *name || name.contains(['=', '#']) {
            return Err(format!("'{name}': the typed line can't carry this surface's name (spaces between words, no = or #)"));
        }
        let line = format!("RD_SURFADDPT {name} Z={}", self.z);
        // The typed form's own checks, on the line OK would dispatch.
        let a = super::surface::surf_edit_args("RD_SURFADDPT", line.strip_prefix("RD_SURFADDPT ").unwrap())?;
        if a.at.is_some() || a.handle.is_some() || a.name != *name {
            return Err(format!("the typed line would read the surface as '{}'", a.name));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfAddPtDialog {
    fn prompt(&self) -> String {
        if let Some(t) = &self.then {
            return t.prompt();
        }
        match &self.error {
            Some(e) => format!("RD_SURFADDPT  {e}. Fix the values:"),
            None => "RD_SURFADDPT  Add surface point:".into(),
        }
    }
    /// After OK, each click is the typed [`PickSurfaceEdit`]'s: one `AT=`
    /// line each, run at Enter.
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        self.then.as_mut().map(|t| t.on_point(pt)).unwrap_or(CommandStep::NeedPoint)
    }
    /// From the button the picks are marked as from the typed form.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        self.then.as_mut().map(|t| t.on_cursor_move(pt)).unwrap_or_default()
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; at the picks it applies them, as the
    /// typed loop does; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        match self.then.as_mut() {
            Some(t) => {
                let step = t.on_enter();
                self.then = None;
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
            Ok(line) => {
                self.closed = true;
                self.error = None;
                // Keep the line and pick the points here: a Dispatch would
                // reach start_interactive, whose prompt the host's Enter
                // cancels.
                let args = line.strip_prefix("RD_SURFADDPT ").unwrap_or_default();
                let a = super::surface::surf_edit_args("RD_SURFADDPT", args).expect("take read the line");
                self.then = Some(PickSurfaceEdit::new("RD_SURFADDPT", a.opts, a.name));
                CommandStep::NeedPoint
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

/// The surface edits' clicks: one `AT=` line each, run at Enter.
pub(super) struct PickSurfaceEdit {
    cmd: &'static str,
    opts: String,
    /// The surface on the lines: its name, or `#<handle>`.
    target: String,
    label: String,
    lines: Vec<String>,
    /// Where the clicks were, for their marks.
    marks: Vec<[f64; 3]>,
}

impl PickSurfaceEdit {
    pub(super) fn new(cmd: &'static str, opts: String, name: String) -> Self {
        Self { cmd, opts, label: name.clone(), target: name, lines: Vec::new(), marks: Vec::new() }
    }
}

impl PickTarget for PickSurfaceEdit {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected surface".into();
    }
}

impl InteractiveCommand for PickSurfaceEdit {
    fn prompt(&self) -> String {
        let what = match self.cmd {
            "RD_SURFADDPT" => "pick where to add a point",
            "RD_SURFDELPT" => "pick near the point to delete",
            "RD_SURFSWAP" => "pick near the edge to swap",
            _ => "pick near the line to delete",
        };
        format!("{}  {}: {what} ({} picked{}; Enter to apply):", self.cmd, self.label, self.lines.len(), crate::station_pick::take_back_hint(self.marks.len()))
    }
    fn on_point(&mut self, pt: [f64; 3]) -> CommandStep {
        // A click on the last mark takes that click back.
        if !crate::station_pick::took_back(&mut self.marks, &mut self.lines, pt) {
            self.lines.push(line(&[self.cmd, &at_token(pt), &self.opts, &self.target]));
            self.marks.push(pt);
        }
        CommandStep::NeedPoint
    }
    /// The clicks so far (the edits are applied at Enter); the last one is
    /// red under the cursor: a click there takes it back.
    fn on_cursor_move(&mut self, pt: [f64; 3]) -> Vec<PreviewWire> {
        crate::station_pick::marks_with_take_back(&self.marks, pt)
    }
    fn on_enter(&mut self) -> CommandStep {
        dispatch_lines(&self.lines)
    }
}

/// `RD_SURFBREAK [TYPE=STANDARD|PROXIMITY|WALL|NONDESTRUCTIVE] [MAXDIST=<m>]
/// [HEIGHT=<m>] [SIDE=LEFT|RIGHT] [name]`: pick polylines and add them to a
/// surface as breaklines (Civil 3D's Add Breaklines).
/// - STANDARD (default): 3D polylines, or 2D at their elevation; each vertex
///   becomes a surface point and each segment a triangle edge.
/// - PROXIMITY: a polyline in plan (z ignored); each vertex takes the
///   elevation of the nearest surface point, then as STANDARD.
/// - WALL: the polyline is the wall's top; HEIGHT (above 0) and SIDE (of
///   the line's direction, where the ground is) make its foot, 1 mm over.
/// - NONDESTRUCTIVE: a polyline in plan; the surface gets edges along it
///   without changing shape (after the data, before boundaries).
///
/// MAXDIST adds vertices so no segment is longer (Civil 3D's supplementing
/// distance, off by default). Only surfaces made from points; the surface
/// is rebuilt. `RD_SURFBREAK <name> LIST` lists them; `DEL=<n>|*` removes
/// them. `PL=<h>[,<h>…]` adds those polylines without picking.
/// Bare, with surfaces, [`SurfBreakDialog`] picks the surface, the type and
/// the options, then the polylines; with none it says so.
pub fn surf_break(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::{Breakline, BreaklineKind, Definition, TypedBreakline};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfBreakDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = SurfBreakArgs::parse(args)?;
        let opts = a.opts.clone();
        let p = project::current(host)?;
        let name = if let Some(h) = a.handle {
            p.surface_stored(&picked_surface(host, &format!("{h:X}"))?)?.name
        } else if !a.name.is_empty() {
            a.name.clone()
        } else {
            let all = p.surfaces();
            match all.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => all[0].name.clone(),
                _ if !a.list && a.del.is_none() && a.pls.is_empty() => {
                    pick_first(host, "RD_SURFBREAK", "a surface (a contour or its boundary)", PickBreakline::new(String::new(), opts));
                    return Ok(());
                }
                // LIST, DEL= or PL= given: one pick, then the whole line again.
                _ => {
                    host.start_interactive(crate::commands::polished(Box::new(PickSurface { command: "RD_SURFBREAK", args: args.trim().to_owned() })));
                    return Ok(());
                }
            }
        };
        let s = p.surface(&name)?;
        let Definition::Points { groups, mut breaklines, contours, objects, max_length, max_angle } = s.definition.clone() else {
            return Err(format!("Surface '{}' isn't made from points; breaklines can only be added to those.", s.name));
        };
        if a.list {
            if breaklines.is_empty() {
                host.push_info(&format!("Civil-OCS: surface '{}' has no breaklines.", s.name));
            }
            for (k, b) in breaklines.iter().enumerate() {
                let extra = match b {
                    Breakline::Typed(TypedBreakline { kind: BreaklineKind::Wall { height, side }, .. }) => format!(", height {height} m, ground {side:?}").to_lowercase(),
                    _ => String::new(),
                };
                host.push_output(&format!("  {}: {}, {}{extra}", k + 1, b.kind_name(), plural(b.points().len(), "vertex")));
            }
            return Ok(());
        }
        let what = if let Some(del) = a.del.as_deref() {
            if del == "*" {
                let n = breaklines.len();
                breaklines.clear();
                format!("removed {n_breakline}", n_breakline = plural(n, "breakline"))
            } else {
                let k: usize = del.parse().ok().filter(|k| (1..=breaklines.len()).contains(k)).ok_or_else(|| format!("DEL={del}: use 1 to {} or *", breaklines.len()))?;
                let b = breaklines.remove(k - 1);
                format!("removed {} breakline {k}", b.kind_name())
            }
        } else if a.pls.is_empty() {
            host.start_interactive(crate::commands::polished(Box::new(PickBreakline::new(s.name, opts))));
            return Ok(());
        } else {
            let handles: Vec<Handle> = a.pls.iter().map(|h| Handle::from(*h)).collect();
            let mut n = 0;
            for (h, e) in handles.iter().zip(host.entities_batch(&handles)?) {
                let mut line = e.as_ref().and_then(breakline_vertices).ok_or_else(|| format!("Object {:X} is not a polyline. Pick a 3D polyline or a polyline at its elevation.", u64::from(*h)))?;
                if let Some(d) = a.maxdist {
                    line = densify(&line, d);
                }
                let longest = line.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).fold(0.0, f64::max);
                if longest > max_length && a.kind != "NONDESTRUCTIVE" {
                    host.push_output(&format!(
                        "  A breakline segment is {longest:.1} m long, over the surface's {max_length} m maximum triangle length: it will not show. Use MAXDIST=<m> to add vertices along it."
                    ));
                }
                let typed = |kind| Breakline::Typed(TypedBreakline { kind, points: line.iter().map(|v| [v[0], v[1], 0.0]).collect() });
                breaklines.push(match a.kind.as_str() {
                    "PROXIMITY" => typed(BreaklineKind::Proximity),
                    "NONDESTRUCTIVE" => typed(BreaklineKind::NonDestructive),
                    "WALL" => Breakline::Typed(TypedBreakline { kind: BreaklineKind::Wall { height: a.height.unwrap(), side: a.side.unwrap() }, points: line }),
                    _ => Breakline::Standard(line),
                });
                n += 1;
            }
            format!("added {n} {} {}", a.kind.to_lowercase(), one_or(n, "breakline", "breaklines"))
        };
        let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let with = civil_engine::surface::SurfaceData { definition: def, ..s.clone() };
        let n = rebuild_surface(host, &p, &with, s.boundaries.clone(), s.edits.clone())?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFBREAK"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        let count = match &n.definition {
            Definition::Points { breaklines, .. } => breaklines.len(),
            _ => 0,
        };
        host.push_info(&format!("Civil-OCS: surface '{}': {what}; {count_breakline} in all, {} triangles.", n.name, n.tin.triangles.len(), count_breakline = plural(count, "breakline")));
        Ok(())
    });
}

/// One `RD_SURFBREAK` line, read by both the typed form and the dialog.
#[derive(Debug)]
struct SurfBreakArgs {
    /// The surface, as the typed line carries it (words joined by one space).
    name: String,
    /// The polylines to add, as hex handles (`PL=`).
    pls: Vec<u64>,
    /// The surface to pick, as a hex handle (`#`).
    handle: Option<u64>,
    /// STANDARD, PROXIMITY, WALL or NONDESTRUCTIVE (`ND` is normalized).
    kind: String,
    maxdist: Option<f64>,
    height: Option<f64>,
    side: Option<Side>,
    /// The breakline to delete, or `*`; `None` adds breaklines or lists them.
    del: Option<String>,
    list: bool,
    /// The options as typed, for the pick flow's re-dispatch.
    opts: String,
}

impl SurfBreakArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (mut pls, mut handle, mut name, mut maxdist) = (Vec::new(), None, Vec::new(), None::<f64>);
        let (mut kind, mut height, mut side, mut del, mut list) = ("STANDARD".to_string(), None::<f64>, None::<Side>, None::<String>, false);
        let mut keep = Vec::new(); // options to carry through the picks
        for tok in args.split_whitespace() {
            let up = tok.to_ascii_uppercase();
            if let Some(v) = up.strip_prefix("MAXDIST=") {
                maxdist = Some(v.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(|| format!("{tok}: needs a positive number"))?);
                keep.push(up.clone());
            } else if let Some(v) = up.strip_prefix("TYPE=") {
                kind = match v {
                    "STANDARD" | "PROXIMITY" | "WALL" => v.to_string(),
                    "NONDESTRUCTIVE" | "ND" => "NONDESTRUCTIVE".to_string(),
                    _ => return Err(format!("{tok}: use STANDARD, PROXIMITY, WALL or NONDESTRUCTIVE")),
                };
                keep.push(format!("TYPE={kind}"));
            } else if let Some(v) = up.strip_prefix("HEIGHT=") {
                height = Some(v.parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0).ok_or_else(|| format!("{tok}: a wall's height must be a number above 0"))?);
                keep.push(up.clone());
            } else if let Some(v) = up.strip_prefix("SIDE=") {
                side = Some(match v {
                    "LEFT" | "L" => Side::Left,
                    "RIGHT" | "R" => Side::Right,
                    _ => return Err(format!("{tok}: use LEFT or RIGHT")),
                });
                keep.push(up.clone());
            } else if let Some(v) = up.strip_prefix("DEL=") {
                del = Some(v.to_string());
            } else if let Some(h) = up.strip_prefix("PL=") {
                for h in h.split(',').filter(|h| !h.is_empty()) {
                    pls.push(u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
                }
            } else if let Some(h) = tok.strip_prefix('#') {
                handle = Some(u64::from_str_radix(h, 16).map_err(|_| format!("bad handle '{h}'"))?);
            } else if up == "LIST" {
                list = true;
            } else {
                name.push(tok);
            }
        }
        if kind == "WALL" && (height.is_none() || side.is_none()) {
            return Err("TYPE=WALL needs HEIGHT=<m> (the drop from the line to the ground) and SIDE=LEFT|RIGHT (the ground's side).".into());
        }
        // The dialog refuses these on another type; the typed line must too,
        // instead of accepting and ignoring them.
        if kind != "WALL" && height.is_some() {
            return Err("HEIGHT is only used by TYPE=WALL (the drop from the wall's line to the ground).".into());
        }
        if kind != "WALL" && side.is_some() {
            return Err("SIDE is only used by TYPE=WALL (the ground's side, looking along the wall).".into());
        }
        Ok(Self { name: name.join(" "), pls, handle, kind, maxdist, height, side, del, list, opts: keep.join(" ") })
    }
}

/// The breakline types in dialog order: the typed line's TYPE and the label.
const BREAKLINE_TYPES: [(&str, &str); 4] = [
    ("STANDARD", "Standard"),
    ("PROXIMITY", "Proximity"),
    ("WALL", "Wall"),
    ("NONDESTRUCTIVE", "Non-destructive"),
];

/// The wall's ground sides in dialog order: the label, the typed line's
/// SIDE and the value; `None` leaves SIDE off.
const BREAKLINE_SIDES: [(&str, Option<&str>, Option<Side>); 3] = [("Not set", None, None), ("Left", Some("LEFT"), Some(Side::Left)), ("Right", Some("RIGHT"), Some(Side::Right))];

/// Where [`SurfBreakDialog`] is: showing the dialog, picking breaklines
/// after OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BreakStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_SURFBREAK` dialog: the surface, the breakline type and its
/// options. OK reads its line back through the typed parser, then picks the
/// polylines itself and dispatches once at the end: a Dispatch may not lead
/// into `start_interactive`, or the host's Enter cancels the pick. A refusal
/// reopens the dialog with the message and the values as given. Cancel
/// changes nothing.
struct SurfBreakDialog {
    surfaces: Vec<String>,
    surface: usize,
    /// Indexes [`BREAKLINE_TYPES`].
    kind: usize,
    /// MAXDIST and HEIGHT as typed; blank leaves them off.
    maxdist: String,
    height: String,
    /// Indexes [`BREAKLINE_SIDES`]; used by TYPE=WALL only.
    side: usize,
    error: Option<String>,
    stage: BreakStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
    /// The polylines picked after OK.
    picked: Vec<Handle>,
}

impl SurfBreakDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self {
            surfaces,
            surface: 0,
            kind: 0,
            maxdist: String::new(),
            height: String::new(),
            side: 0,
            error: None,
            stage: BreakStage::Form,
            rest: String::new(),
            picked: Vec::new(),
        }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Data: Breaklines").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "After OK, pick the polylines, then Enter. Breaklines are saved with the project and rebuilt whenever the surface is.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Choice {
            id: "kind".into(),
            label: "Breakline type:".into(),
            options: BREAKLINE_TYPES.iter().map(|(_, label)| label.to_string()).collect(),
            default_index: self.kind,
        })
        .with_control(DialogControl::Text { id: "maxdist".into(), label: "Add vertices so no segment is longer than (m, blank: off):".into(), default: self.maxdist.clone() })
        .with_control(DialogControl::Text { id: "height".into(), label: "Wall height (m, wall only):".into(), default: self.height.clone() })
        .with_control(DialogControl::Choice {
            id: "side".into(),
            label: "Ground's side of the wall (wall only):".into(),
            options: BREAKLINE_SIDES.iter().map(|(label, _, _)| label.to_string()).collect(),
            default_index: self.side,
        })
        .submit_label("Add breaklines")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| match e.as_str() {
            // The height is checked before OK's line is read: what is left
            // of the typed form's "needs HEIGHT= and SIDE=" is the side.
            e if e.starts_with("TYPE=WALL needs HEIGHT=<m>") && e.contains("SIDE=") => "A wall needs the ground's side: choose Left or Right (looking along the wall)".into(),
            e => super::common::plain_refusal(e, Self::WORDS),
        })
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("TYPE=WALL", "a wall"), ("MAXDIST", "Longest segment"), ("HEIGHT", "Wall height"), ("SIDE", "Ground's side of the wall")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        let choice = |id: &str, n: usize, was: usize| match values.get(id) {
            Some(DialogValue::Choice { index, .. }) if *index < n => *index,
            _ => was,
        };
        self.surface = choice("surface", self.surfaces.len(), self.surface);
        self.kind = choice("kind", BREAKLINE_TYPES.len(), self.kind);
        self.side = choice("side", BREAKLINE_SIDES.len(), self.side);
        if let Some(DialogValue::Text(t)) = values.get("maxdist") {
            self.maxdist = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("height") {
            self.height = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        let kind = BREAKLINE_TYPES[self.kind].0;
        // One number per field, so the typed line's token is all of it.
        for (k, v) in [("MAXDIST", &self.maxdist), ("HEIGHT", &self.height)] {
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one number in metres"));
            }
        }
        if kind != "WALL" && !self.height.is_empty() {
            return Err(format!("Wall height '{}' is only used by a wall (the drop from the wall's line to the ground); clear it or choose Wall", self.height));
        }
        if kind != "WALL" && BREAKLINE_SIDES[self.side].2.is_some() {
            return Err(format!(
                "Ground's side '{}' is only used by a wall (the ground's side, looking along the wall); set it to Not set or choose Wall",
                BREAKLINE_SIDES[self.side].0
            ));
        }
        if kind == "WALL" && self.height.is_empty() {
            return Err("A wall needs its height (the drop from the wall's line to the ground)".into());
        }
        let mut line = format!("RD_SURFBREAK {name} TYPE={kind}");
        if !self.maxdist.is_empty() {
            line.push_str(&format!(" MAXDIST={}", self.maxdist));
        }
        if kind == "WALL" {
            line.push_str(&format!(" HEIGHT={}", self.height));
            if let Some(side) = BREAKLINE_SIDES[self.side].1 {
                line.push_str(&format!(" SIDE={side}"));
            }
        }
        // The typed parser must read back the surface and values the dialog
        // showed, not just any line: whitespace it collapses, a word it
        // takes for an option or a pick, or a list flag can't be carried.
        let a = SurfBreakArgs::parse(line.strip_prefix("RD_SURFBREAK ").unwrap())?;
        let expected_maxdist = if self.maxdist.is_empty() { None } else { self.maxdist.parse::<f64>().ok() };
        let expected_height = if kind == "WALL" { self.height.parse::<f64>().ok() } else { None };
        let expected_side = if kind == "WALL" { BREAKLINE_SIDES[self.side].2 } else { None };
        let ok = a.name == *name
            && a.handle.is_none()
            && a.kind == kind
            && !a.list
            && a.del.is_none()
            && a.pls.is_empty()
            && a.maxdist == expected_maxdist
            && a.height == expected_height
            && a.side == expected_side;
        if !ok {
            return Err(format!("'{name}': the typed line can't carry this name with the chosen options (it reads back as another surface, type or option)"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfBreakDialog {
    fn prompt(&self) -> String {
        match self.stage {
            BreakStage::Form => match &self.error {
                Some(e) => format!("RD_SURFBREAK  {e}. Fix the values:"),
                None => "RD_SURFBREAK  Add breaklines:".into(),
            },
            BreakStage::Pick => format!(
                "RD_SURFBREAK  {}: select polylines to add as breaklines ({} picked), Enter to add them:",
                self.surfaces[self.surface], self.picked.len()
            ),
            BreakStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open. After OK it adds the picked
    /// breaklines (none: cancels), and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            BreakStage::Form => CommandStep::NeedPoint,
            BreakStage::Done => CommandStep::Done,
            BreakStage::Pick if self.picked.is_empty() => CommandStep::Cancel,
            BreakStage::Pick => {
                self.stage = BreakStage::Done;
                let pl: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
                CommandStep::Dispatch(format!("RD_SURFBREAK PL={} {}", pl.join(","), self.rest))
            }
        }
    }
    fn is_selection_gathering(&self) -> bool {
        self.stage == BreakStage::Pick
    }
    fn accepts_drag_selection(&self) -> bool {
        self.stage == BreakStage::Pick
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if self.stage == BreakStage::Pick {
            self.picked = handles;
        }
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == BreakStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = BreakStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.rest = line.strip_prefix("RD_SURFBREAK ").unwrap().to_owned();
                self.stage = BreakStage::Pick;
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

/// Vertices (northing, easting, elevation) of a polyline-like entity;
/// closed ones repeat the first vertex.
pub(super) fn breakline_vertices(e: &EntityType) -> Option<Vec<[f64; 3]>> {
    let (mut v, closed): (Vec<[f64; 3]>, bool) = match e {
        EntityType::Polyline3D(p) => (p.vertices.iter().map(|v| [v.position.y, v.position.x, v.position.z]).collect(), p.flags.closed),
        EntityType::Polyline(p) => (p.vertices.iter().map(|v| [v.location.y, v.location.x, v.location.z]).collect(), false),
        // Heavy 2D: at its elevation (or its vertices' z when that is 0).
        EntityType::Polyline2D(p) => (p.vertices.iter().map(|v| [v.location.y, v.location.x, if p.elevation != 0.0 { p.elevation } else { v.location.z }]).collect(), p.is_closed()),
        EntityType::LwPolyline(p) => (p.vertices.iter().map(|v| [v.location.y, v.location.x, p.elevation]).collect(), p.is_closed),
        EntityType::Line(l) => (vec![[l.start.y, l.start.x, l.start.z], [l.end.y, l.end.x, l.end.z]], false),
        _ => return None,
    };
    v.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9);
    if closed && v.len() > 2 {
        v.push(v[0]);
    }
    (v.len() >= 2).then_some(v)
}

/// Add vertices (elevations interpolated) so no segment is longer than `d`.
pub(super) fn densify(line: &[[f64; 3]], d: f64) -> Vec<[f64; 3]> {
    civil_engine::surface::supplement(line, d)
}

/// Whether a polyline can be a contour: a heavy 2D polyline with no
/// elevation of its own takes its vertices' z, and when those differ it
/// is refused, as a 3D polyline is (`contour_vertices` would read the
/// first vertex only and flatten the rest onto it).
pub(super) fn contour_is_level(e: &EntityType) -> Result<(), String> {
    if let EntityType::Polyline2D(p) = e {
        let z0 = p.vertices.first().map_or(0.0, |v| v.location.z);
        if p.elevation == 0.0 && p.vertices.iter().any(|v| (v.location.z - z0).abs() > 1e-6) {
            return Err("a 2D polyline whose vertices have different elevations is a breakline, not a contour (use RD_SURFBREAK)".into());
        }
    }
    Ok(())
}

/// A contour's vertices (northing, easting, elevation) from a polyline at
/// one elevation: lightweight or heavy 2D (at their elevation; arcs as
/// chords at most `mid_ordinate` off), or a 3D polyline whose vertices
/// all have the same z. Closed ones repeat their first vertex.
pub(super) fn contour_vertices(e: &EntityType, mid_ordinate: f64) -> Result<Vec<[f64; 3]>, String> {
    let z = match e {
        EntityType::LwPolyline(p) => p.elevation,
        EntityType::Polyline2D(p) => {
            let vz = p.vertices.first().map_or(0.0, |v| v.location.z);
            if p.elevation != 0.0 { p.elevation } else { vz }
        }
        EntityType::Polyline3D(p) => {
            let zs: Vec<f64> = p.vertices.iter().map(|v| v.position.z).collect();
            let z0 = zs.first().copied().unwrap_or(0.0);
            if zs.iter().any(|z| (z - z0).abs() > 1e-6) {
                return Err("a 3D polyline with different elevations is a breakline, not a contour (use RD_SURFBREAK)".into());
            }
            z0
        }
        EntityType::Polyline(p) => {
            let z0 = p.vertices.first().map_or(0.0, |v| v.location.z);
            if p.vertices.iter().any(|v| (v.location.z - z0).abs() > 1e-6) {
                return Err("a polyline with different elevations is a breakline, not a contour (use RD_SURFBREAK)".into());
            }
            z0
        }
        _ => return Err("not a polyline".into()),
    };
    if !z.is_finite() {
        return Err("its elevation is not a number".into());
    }
    let segs = draw::entity_segments(e).unwrap_or_default();
    let Some(first) = segs.first() else { return Err("an empty polyline".into()) };
    if segs.iter().any(|sg| ![sg.start.n, sg.start.e, sg.end.n, sg.end.e, sg.bulge].iter().all(|v| v.is_finite())) {
        return Err("a vertex is not a number".into());
    }
    let mut out = vec![[first.start.n, first.start.e, z]];
    for sg in &segs {
        out.extend(civil_engine::surface::flatten_arc([sg.start.n, sg.start.e], [sg.end.n, sg.end.e], sg.bulge, mid_ordinate, z));
    }
    out.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9);
    if out.len() < 2 {
        return Err("fewer than 2 vertices".into());
    }
    Ok(out)
}

/// `RD_SURFCONTOUR [surface] [WEED=<dist>:<angle>|NO] [SUPPLEMENT=<dist>:<mid>|NO]`:
/// select polylines at their elevation and add them to a surface as
/// contours (Civil 3D's Add Contour Data): their vertices become surface
/// points and their segments triangle edges. Weeding (default 15 m, 4°)
/// drops a vertex closer than the distance to the last kept one where the
/// line turns less than the angle; supplementing (default 100 m, 1 m) adds
/// vertices so no segment is longer, and flattens arcs to chords at most
/// the mid-ordinate off (1 m with SUPPLEMENT=NO). Flat triangles (three
/// corners on one contour) are swapped away where an edge allows it.
/// Only surfaces made from points (Civil 3D allows any; not yet here).
/// `RD_SURFCONTOUR <surface> LIST` lists them; `DEL=<n>|*` removes them.
/// After the picks it re-dispatches as `RD_SURFCONTOUR #<h>[,<h>…] …`.
/// Bare, with surfaces, [`SurfContourDialog`] picks the surface and the
/// weeding and supplementing values; with none it says so.
pub fn surf_contour(host: &mut dyn HostApi, args: &str) {
    use civil_engine::surface::{ContourData, Definition, SUPPLEMENT_DEFAULT};
    report(host, |host| {
        if args.trim().is_empty() {
            let p = project::current(host)?;
            return match SurfContourDialog::from_project(&p) {
                Some(d) => {
                    host.start_interactive(crate::commands::polished(Box::new(d)));
                    Ok(())
                }
                None => Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
            };
        }
        let a = SurfContourArgs::parse(args)?;
        let (weed, supp) = (a.weed, a.supp);
        let p = project::current(host)?;
        let name = if !a.name.is_empty() {
            a.name.clone()
        } else {
            let all = p.surfaces();
            match all.len() {
                0 => return Err(format!("Project '{}' has no surfaces. Make one with RD_SURFCREATE.", p.name)),
                1 => all[0].name.clone(),
                _ => return Err("Name the surface (RD_SURFDRAW lists them).".into()),
            }
        };
        let s = p.surface(&name)?;
        let Definition::Points { groups, breaklines, contours, objects, max_length, max_angle } = s.definition.clone() else {
            return Err(format!("Surface '{}' isn't made from points; contours can only be added to those for now.", s.name));
        };
        let factor = |f: Option<(f64, f64)>| f.map_or("no".to_string(), |(a, b)| format!("{a}:{b}"));
        if a.list {
            if contours.is_empty() {
                host.push_info(&format!("Civil-OCS: surface '{}' has no contours.", s.name));
            }
            for (k, c) in contours.iter().enumerate() {
                host.push_output(&format!(
                    "  {}: z {:.3}, {} ({} used), weed {}, supplement {}",
                    k + 1,
                    c.points.first().map_or(0.0, |q| q[2]),
                    plural(c.points.len(), "vertex"),
                    c.vertices().len(),
                    factor(c.weed),
                    factor(c.supplement)
                ));
            }
            return Ok(());
        }
        let mut contours = contours;
        let what = if let Some(del) = a.del.as_deref() {
            if del == "*" {
                let n = contours.len();
                contours.clear();
                format!("removed {n_contour}", n_contour = plural(n, "contour"))
            } else {
                let k: usize = del.parse().ok().filter(|k| (1..=contours.len()).contains(k)).ok_or_else(|| format!("DEL={del}: use 1 to {} or *", contours.len()))?;
                contours.remove(k - 1);
                format!("removed contour {k}")
            }
        } else {
            let Some(hex) = a.hex.as_deref() else {
                host.start_interactive(crate::commands::polished(Box::new(PickContours { name: s.name.clone(), opts: a.opts.clone(), picked: Vec::new() })));
                return Ok(());
            };
            let mut handles: Vec<Handle> = Vec::new();
            for h in hex.split(',') {
                let h = Handle::from(u64::from_str_radix(h.trim().trim_start_matches('#'), 16).map_err(|_| format!("bad handle '{h}'"))?);
                if !handles.contains(&h) {
                    handles.push(h);
                }
            }
            let mid = supp.map_or(SUPPLEMENT_DEFAULT.1, |s| s.1);
            let (mut before, mut after) = (0, 0);
            let mut added = Vec::new();
            for (h, e) in handles.iter().zip(host.entities_batch(&handles)?) {
                let e = e.ok_or_else(|| format!("Object {:X} is gone.", u64::from(*h)))?;
                let points = contour_is_level(&e).and_then(|()| contour_vertices(&e, mid)).map_err(|m| format!("Object {:X}: {m}.", u64::from(*h)))?;
                let c = ContourData { points, weed, supplement: supp };
                before += c.points.len();
                after += c.vertices().len();
                added.push(c);
            }
            let n = added.len();
            contours.extend(added);
            format!("added {n_contour}, {before_vertices}, {after} after weeding ({}) and supplementing ({})", factor(weed), factor(supp), n_contour = plural(n, "contour"), before_vertices = plural(before, "vertex"))
        };
        let def = Definition::Points { groups, breaklines, contours, objects, max_length, max_angle };
        let with = civil_engine::surface::SurfaceData { definition: def, ..s.clone() };
        let n = rebuild_surface(host, &p, &with, s.boundaries.clone(), s.edits.clone())?;
        p.save_surface(&n)?;
        host.push_undo(&undo_cmd("RD_SURFCONTOUR"));
        draw_surface(host, &p, &n);
        refresh_surface_profiles(host, &p, &n);
        host.bump_geometry();
        host.set_dirty();
        let count = match &n.definition {
            Definition::Points { contours, .. } => contours.len(),
            _ => 0,
        };
        host.push_info(&format!("Civil-OCS: surface '{}': {what}; {count_contour} in all, {} triangles.", n.name, n.tin.triangles.len(), count_contour = plural(count, "contour")));
        Ok(())
    });
}

/// One `RD_SURFCONTOUR` line, read by both the typed form and the dialog.
#[derive(Debug)]
struct SurfContourArgs {
    /// The surface, as the typed line carries it (words joined by one space).
    name: String,
    /// The contours to add, as comma-separated hex handles (`#`).
    hex: Option<String>,
    /// Weeding: distance (m) and angle (degrees); `None` turns it off.
    weed: Option<(f64, f64)>,
    /// Supplementing: distance (m) and mid-ordinate (m); `None` turns it off.
    supp: Option<(f64, f64)>,
    /// The contour to delete, or `*`; `None` adds contours or lists them.
    del: Option<String>,
    list: bool,
    /// The options as typed, for the pick flow's re-dispatch.
    opts: String,
}

impl SurfContourArgs {
    fn parse(args: &str) -> Result<Self, String> {
        let (opts, hex, rest) = split_args(args);
        let pair = |k: &str, v: &str| -> Result<Option<(f64, f64)>, String> {
            if v.eq_ignore_ascii_case("NO") || v.eq_ignore_ascii_case("OFF") {
                return Ok(None);
            }
            let bad = || format!("{k}={v}: write <distance>:<{}>, or NO", if k == "WEED" { "angle" } else { "mid-ordinate" });
            let (a, b) = v.split_once(':').ok_or_else(bad)?;
            let (a, b) = (a.parse::<f64>().map_err(|_| bad())?, b.parse::<f64>().map_err(|_| bad())?);
            if !(a.is_finite() && b.is_finite() && a > 0.0 && b > 0.0) {
                return Err(bad());
            }
            Ok(Some((a, b)))
        };
        let (mut weed, mut supp, mut del) = (Some(WEED_DEFAULT), Some(SUPPLEMENT_DEFAULT), None);
        for (k, v) in &opts {
            match k.as_str() {
                "WEED" => weed = pair(k, v)?,
                "SUPPLEMENT" => supp = pair(k, v)?,
                "DEL" => del = Some(v.clone()),
                _ => return Err(format!("Unknown option '{k}' (WEED, SUPPLEMENT, DEL; or LIST)")),
            }
        }
        let mut words: Vec<&str> = rest.split_whitespace().collect();
        let list = words.last().is_some_and(|w| w.eq_ignore_ascii_case("LIST"));
        if list {
            words.pop();
        }
        Ok(Self { name: words.join(" "), hex, weed, supp, del, list, opts: opts_text(&opts) })
    }
}

/// Select contour polylines (picks or a window), Enter to add them.
pub(super) struct PickContours {
    name: String,
    opts: String,
    picked: Vec<Handle>,
}

impl InteractiveCommand for PickContours {
    fn prompt(&self) -> String {
        format!("RD_SURFCONTOUR  {}: select contour polylines ({} picked), Enter to add them:", self.name, self.picked.len())
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn is_selection_gathering(&self) -> bool {
        true
    }
    fn accepts_drag_selection(&self) -> bool {
        true
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        self.picked = handles;
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picked.is_empty() {
            return CommandStep::Cancel;
        }
        let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        CommandStep::Dispatch(format!("RD_SURFCONTOUR #{} {} {}", list.join(","), self.opts, self.name))
    }
}

/// Where [`SurfContourDialog`] is: showing the dialog, picking contours
/// after OK, or dispatched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContourStage {
    Form,
    Pick,
    Done,
}

/// The bare `RD_SURFCONTOUR` dialog: the surface, and weeding and
/// supplementing, each on with its values or off (`NO`). OK reads its line
/// back through the typed parser, then picks the contours itself and
/// dispatches once at the end: a Dispatch may not lead into
/// `start_interactive`, or the host's Enter cancels the pick. A refusal
/// reopens the dialog with the message and the values as given. Cancel
/// changes nothing.
struct SurfContourDialog {
    surfaces: Vec<String>,
    surface: usize,
    /// WEED on, with `<distance>:<angle>` in `weed`; off writes WEED=NO.
    weed_on: bool,
    weed: String,
    /// SUPPLEMENT on, with `<distance>:<mid-ordinate>` in `supp`; off writes
    /// SUPPLEMENT=NO.
    supp_on: bool,
    supp: String,
    error: Option<String>,
    stage: ContourStage,
    /// The typed line's arguments after OK, for the pick's dispatch.
    rest: String,
    /// The contours picked after OK.
    picked: Vec<Handle>,
}

impl SurfContourDialog {
    fn new(surfaces: Vec<String>) -> Self {
        Self {
            surfaces,
            surface: 0,
            weed_on: true,
            weed: format!("{}:{}", WEED_DEFAULT.0, WEED_DEFAULT.1),
            supp_on: true,
            supp: format!("{}:{}", SUPPLEMENT_DEFAULT.0, SUPPLEMENT_DEFAULT.1),
            error: None,
            stage: ContourStage::Form,
            rest: String::new(),
            picked: Vec::new(),
        }
    }

    /// `None` without a surface.
    fn from_project(p: &Project) -> Option<Self> {
        let surfaces: Vec<String> = p.surfaces().into_iter().map(|s| s.name).collect();
        (!surfaces.is_empty()).then(|| Self::new(surfaces))
    }

    fn dialog(&self) -> DialogDef {
        let mut d = DialogDef::new("Add Data: Contours").width(460.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d.with_control(DialogControl::InfoText {
            text: "After OK, pick polylines drawn at their elevation, then Enter; they are saved with the project. Weeding drops vertices that add little; supplementing adds them on long segments and arcs.".into(),
            align_h: None,
        })
        .with_control(DialogControl::Choice { id: "surface".into(), label: "Surface:".into(), options: self.surfaces.clone(), default_index: self.surface })
        .with_control(DialogControl::Checkbox { id: "weed_on".into(), label: "Weed vertices".into(), default: self.weed_on })
        .with_control(DialogControl::Text { id: "weed".into(), label: "Weed closer than (m) : turning less than (degrees):".into(), default: self.weed.clone() })
        .with_control(DialogControl::Checkbox { id: "supp_on".into(), label: "Supplement vertices".into(), default: self.supp_on })
        .with_control(DialogControl::Text { id: "supp".into(), label: "Supplement segments longer than (m) : arc mid-ordinate (m):".into(), default: self.supp.clone() })
        .submit_label("Add contours")
    }

    /// Keep the submitted values, then the line to dispatch for them, or why
    /// the command would refuse them.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.take_keyed(values).map_err(|e| super::common::plain_refusal(&e, Self::WORDS))
    }

    /// The dialog's words for the keys of its line: a refusal names the
    /// field, not the key.
    const WORDS: &'static [(&'static str, &'static str)] = &[("WEED", "Weed"), ("SUPPLEMENT", "Supplement")];

    /// [`Self::take`], with its refusals still in the line's keys.
    fn take_keyed(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        self.surface = match values.get("surface") {
            Some(DialogValue::Choice { index, .. }) if *index < self.surfaces.len() => *index,
            _ => self.surface,
        };
        if let Some(DialogValue::Bool(on)) = values.get("weed_on") {
            self.weed_on = *on;
        }
        if let Some(DialogValue::Bool(on)) = values.get("supp_on") {
            self.supp_on = *on;
        }
        if let Some(DialogValue::Text(t)) = values.get("weed") {
            self.weed = t.trim().to_owned();
        }
        if let Some(DialogValue::Text(t)) = values.get("supp") {
            self.supp = t.trim().to_owned();
        }
        let name = &self.surfaces[self.surface];
        // One value per field, so the typed line's token is all of it; and an
        // On field must hold a value, not NO.
        for (k, on, v) in [("WEED", self.weed_on, &self.weed), ("SUPPLEMENT", self.supp_on, &self.supp)] {
            let what = if k == "WEED" { "angle" } else { "mid-ordinate" };
            if v.split_whitespace().count() > 1 {
                return Err(format!("{k}='{v}': one <distance>:<{what}> value"));
            }
            if on && (v.eq_ignore_ascii_case("NO") || v.eq_ignore_ascii_case("OFF")) {
                return Err(format!("{k}={v} with its On box ticked: clear On to turn it off, or write <distance>:<{what}>"));
            }
        }
        let mut line = format!("RD_SURFCONTOUR {name}");
        line.push_str(&format!(" WEED={}", if self.weed_on { self.weed.as_str() } else { "NO" }));
        line.push_str(&format!(" SUPPLEMENT={}", if self.supp_on { self.supp.as_str() } else { "NO" }));
        // The typed parser must read back the surface and values the dialog
        // showed, not just any line: whitespace it collapses, a word it takes
        // for an option, a pick or the list flag can't be carried.
        let a = SurfContourArgs::parse(line.strip_prefix("RD_SURFCONTOUR ").unwrap())?;
        let ok = a.name == *name
            && a.hex.is_none()
            && !a.list
            && a.del.is_none()
            && a.weed.is_some() == self.weed_on
            && a.supp.is_some() == self.supp_on;
        if !ok {
            return Err(format!("'{name}': the typed line can't carry this name with the chosen options (it reads back as another surface or option)"));
        }
        Ok(line)
    }
}

impl InteractiveCommand for SurfContourDialog {
    fn prompt(&self) -> String {
        match self.stage {
            ContourStage::Form => match &self.error {
                Some(e) => format!("RD_SURFCONTOUR  {e}. Fix the values:"),
                None => "RD_SURFCONTOUR  Add contours:".into(),
            },
            ContourStage::Pick => format!("RD_SURFCONTOUR  {}: select contour polylines ({} picked), Enter to add them:", self.surfaces[self.surface], self.picked.len()),
            ContourStage::Done => String::new(),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// Enter keeps the dialog while it is open. After OK it adds the picked
    /// contours (none: cancels), and it just ends after the dispatch.
    fn on_enter(&mut self) -> CommandStep {
        match self.stage {
            ContourStage::Form => CommandStep::NeedPoint,
            ContourStage::Done => CommandStep::Done,
            ContourStage::Pick if self.picked.is_empty() => CommandStep::Cancel,
            ContourStage::Pick => {
                self.stage = ContourStage::Done;
                let list: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
                CommandStep::Dispatch(format!("RD_SURFCONTOUR #{} {}", list.join(","), self.rest))
            }
        }
    }
    fn is_selection_gathering(&self) -> bool {
        self.stage == ContourStage::Pick
    }
    fn accepts_drag_selection(&self) -> bool {
        self.stage == ContourStage::Pick
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CommandStep {
        if self.stage == ContourStage::Pick {
            self.picked = handles;
        }
        CommandStep::NeedPoint
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (self.stage == ContourStage::Form).then(|| self.dialog())
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.stage = ContourStage::Done;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.rest = line.strip_prefix("RD_SURFCONTOUR ").unwrap().to_owned();
                self.stage = ContourStage::Pick;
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

/// Pick breakline polylines; Enter adds them all with one `PL=` line.
pub(super) struct PickBreakline {
    /// The surface on the line: its name, or `#<handle>`.
    target: String,
    label: String,
    opts: String,
    picked: Vec<Handle>,
}

impl PickBreakline {
    pub(super) fn new(name: String, opts: String) -> Self {
        Self { label: name.clone(), target: name, opts, picked: Vec::new() }
    }
}

impl PickTarget for PickBreakline {
    fn set_target(&mut self, target: String) {
        self.target = target;
        self.label = "the selected surface".into();
    }
}

impl InteractiveCommand for PickBreakline {
    fn prompt(&self) -> String {
        format!("RD_SURFBREAK  {}: select polylines to add as breaklines ({} picked), Enter to add them:", self.label, self.picked.len())
    }
    fn needs_object_pick(&self) -> bool {
        true
    }
    fn on_object_pick(&mut self, handle: Handle, _pt: [f64; 3]) -> CommandStep {
        if !self.picked.contains(&handle) {
            self.picked.push(handle);
        }
        CommandStep::NeedPoint
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    fn on_enter(&mut self) -> CommandStep {
        if self.picked.is_empty() {
            return CommandStep::Done;
        }
        let pl: Vec<String> = self.picked.iter().map(|h| format!("{:X}", u64::from(*h))).collect();
        CommandStep::Dispatch(line(&["RD_SURFBREAK", &format!("PL={}", pl.join(",")), &self.opts, &self.target]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::surface::SurfaceData;

    #[test]
    fn polygon_and_point_args() {
        // x,y (easting first), as every typed point.
        assert_eq!(typed_point("POLY", "10.5, -2").unwrap(), Point::new(-2.0, 10.5));
        assert!(typed_point("POLY", "10").is_err());
        assert!(typed_point("POLY", "a,1").is_err());
        let sq = parse_polygon("0,0; 0,10;10,10;30,0;0,0").unwrap();
        assert_eq!(sq.len(), 4);
        assert_eq!(sq[1], Point::new(10.0, 0.0));
        assert_eq!(sq[3], Point::new(0.0, 30.0), "x 30, y 0");
        assert_eq!(parse_polygon("0,0;1,1").unwrap_err(), "POLY=0,0;1,1: give at least 3 vertices, <x>,<y>;<x>,<y>;<x>,<y>…");
        assert_eq!(parse_polygon("0,0;1,1;x,2").unwrap_err(), "POLY=x,2: bad point (give it as x,y)");
        assert!(parse_polygon("0,0;1,1").is_err());
        assert!(parse_polygon("0,0;1,1;x,2").is_err());
    }

    #[test]
    fn contour_polylines() {
        use ocs_plugin_api::host::codec::entities::{LwPolyline, LwVertex, Polyline3D};
        use ocs_plugin_api::host::codec::types::{Vector2, Vector3};
        // A circle of radius 5 drawn as two bulged vertices at elevation 13:
        // both halves flattened (1 m mid-ordinate: 3 chords each), closed.
        let mut c = LwPolyline::new();
        c.add_vertex(LwVertex::with_bulge(Vector2::new(1045.0, 1050.0), 1.0));
        c.add_vertex(LwVertex::with_bulge(Vector2::new(1055.0, 1050.0), 1.0));
        c.is_closed = true;
        c.elevation = 13.0;
        let v = contour_vertices(&EntityType::LwPolyline(c), 1.0).unwrap();
        assert_eq!(v.len(), 7, "{v:?}");
        assert_eq!((v[0], v[6]), ([1050.0, 1045.0, 13.0], [1050.0, 1045.0, 13.0]));
        assert!(v.iter().all(|p| ((p[0] - 1050.0).hypot(p[1] - 1050.0) - 5.0).abs() < 1e-9 && p[2] == 13.0));
        // A 3D polyline is a contour only when it is level.
        let mut flat = Polyline3D::new();
        flat.add_vertex(Vector3::new(0.0, 0.0, 4.0));
        flat.add_vertex(Vector3::new(10.0, 0.0, 4.0));
        assert_eq!(contour_vertices(&EntityType::Polyline3D(flat.clone()), 1.0).unwrap(), [[0.0, 0.0, 4.0], [0.0, 10.0, 4.0]]);
        flat.add_vertex(Vector3::new(20.0, 0.0, 5.0));
        assert!(contour_vertices(&EntityType::Polyline3D(flat), 1.0).unwrap_err().contains("breakline"));
        // A heavy 2D polyline: at its own elevation whatever its vertices
        // say; with none of its own, level vertices are a contour and
        // differing ones are refused, as the 3D one is.
        use ocs_plugin_api::host::codec::entities::{Polyline2D, Vertex2D};
        let heavy = |elevation: f64, zs: [f64; 3]| {
            let mut pl = Polyline2D::new();
            for (k, z) in zs.into_iter().enumerate() {
                pl.add_vertex(Vertex2D::new(Vector3::new(k as f64 * 10.0, 0.0, z)));
            }
            pl.elevation = elevation;
            EntityType::Polyline2D(pl)
        };
        for (e, want) in [(heavy(0.0, [7.0, 7.0, 7.0]), 7.0), (heavy(12.0, [0.0, 3.0, 5.0]), 12.0), (heavy(0.0, [0.0, 0.0, 0.0]), 0.0)] {
            contour_is_level(&e).unwrap();
            assert!(contour_vertices(&e, 1.0).unwrap().iter().all(|p| p[2] == want), "{want}");
        }
        let e = contour_is_level(&heavy(0.0, [7.0, 7.0, 7.5])).unwrap_err();
        assert!(e.contains("2D polyline whose vertices have different elevations") && e.contains("RD_SURFBREAK"), "{e}");
    }

    fn flat(name: &str, z: f64) -> SurfaceData {
        use civil_engine::surface::{Definition, Tin};
        let pts: Vec<_> = [(0.0, 0.0), (0.0, 100.0), (100.0, 0.0), (100.0, 100.0), (40.0, 60.0)].iter().map(|&(n, e)| (Point::new(n, e), z)).collect();
        let tin = Tin::build(&pts, &[], 1e9, 180.0).unwrap().0;
        SurfaceData { name: name.into(), desc: None, definition: Definition::Tin, style: Default::default(), edits: vec![], boundaries: vec![], base: None, tin }
    }

    fn raise_dialog() -> SurfRaiseDialog {
        SurfRaiseDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn raise_submit(d: &mut SurfRaiseDialog, surface: usize, dz: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("dz".to_string(), DialogValue::Text(dz.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn raise_line(d: &mut SurfRaiseDialog, surface: usize, dz: &str) -> String {
        match raise_submit(d, surface, dz) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the first surface and a blank DZ, and only with
    /// a surface.
    #[test]
    fn surf_raise_dialog_fill() {
        let d = raise_dialog();
        assert_eq!((d.surface, d.dz.as_str()), (0, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Raise / Lower Surface", "Apply"));
        let (options, default) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "surface" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfRaiseDialog::from_project(&crate::project::tests::temp_project("raisefill")).is_none());
        let p = crate::project::tests::temp_project("raisefill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfRaiseDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, raising and lowering.
    #[test]
    fn surf_raise_dialog_ok() {
        let mut d = raise_dialog();
        let l = raise_line(&mut d, 0, "2.5");
        assert_eq!(l, "RD_SURFRAISE EG DZ=2.5");
        let a = raise_args(l.strip_prefix("RD_SURFRAISE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.dz, a.hex.as_deref()), ("EG", 2.5, None));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // A negative DZ lowers; spaces around it are dropped.
        let mut d = raise_dialog();
        let l = raise_line(&mut d, 1, " -1.5 ");
        assert_eq!(l, "RD_SURFRAISE Finished Grade DZ=-1.5");
        let a = raise_args(l.strip_prefix("RD_SURFRAISE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.dz), ("Finished Grade", -1.5));
        assert!(a.opts.iter().any(|(k, v)| k == "DZ" && v == "-1.5"));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_raise_dialog_names() {
        let p = crate::project::tests::temp_project("raisenames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfRaiseDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = raise_line(&mut d, i, "1");
        assert_eq!(l, "RD_SURFRAISE Finished Grade DZ=1");
        let a = raise_args(l.strip_prefix("RD_SURFRAISE ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = raise_line(&mut d, j, "-2");
        assert_eq!(l, "RD_SURFRAISE old_ground DZ=-2");
        let a = raise_args(l.strip_prefix("RD_SURFRAISE ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_raise_dialog_bad_and_cancel() {
        // Blank, not a number, or zero: the typed form's message.
        for (dz, want) in [("", "Raise by: a number other than 0"), ("abc", "Raise by 'abc': a number other than 0"), ("0", "Raise by '0': a number other than 0"), ("-0", "Raise by '-0': a number other than 0")] {
            let mut d = raise_dialog();
            assert!(matches!(raise_submit(&mut d, 1, dz), CommandStep::NeedPoint), "{dz:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{dz:?}: {:?}", d.error);
            assert_eq!((d.surface, d.dz.as_str()), (1, dz), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // One number, not two.
        let mut d = raise_dialog();
        assert!(matches!(raise_submit(&mut d, 0, "1 2"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one number"), "{:?}", d.error);
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfRaiseDialog::new(vec![name.into()]);
            assert!(matches!(raise_submit(&mut d, 0, "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = raise_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn simplify_dialog() -> SurfSimplifyDialog {
        SurfSimplifyDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn simplify_submit(d: &mut SurfSimplifyDialog, surface: usize, max_dz: &str, keep: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("maxdz".to_string(), DialogValue::Text(max_dz.into())),
            ("keep".to_string(), DialogValue::Text(keep.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn simplify_line(d: &mut SurfSimplifyDialog, surface: usize, max_dz: &str, keep: &str) -> String {
        match simplify_submit(d, surface, max_dz, keep) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the first surface with blank MAXDZ and KEEP, and
    /// only with a surface.
    #[test]
    fn surf_simplify_dialog_fill() {
        let d = simplify_dialog();
        assert_eq!((d.surface, d.max_dz.as_str(), d.keep.as_str()), (0, "", ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Simplify Surface", "Simplify"));
        let (options, default) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "surface" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        let ids: Vec<&str> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["maxdz", "keep"]);
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfSimplifyDialog::from_project(&crate::project::tests::temp_project("simplifyfill")).is_none());
        let p = crate::project::tests::temp_project("simplifyfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfSimplifyDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, with and without KEEP.
    #[test]
    fn surf_simplify_dialog_ok() {
        let mut d = simplify_dialog();
        let l = simplify_line(&mut d, 0, "0.5", "");
        assert_eq!(l, "RD_SURFSIMPLIFY EG MAXDZ=0.5");
        let a = simplify_args(l.strip_prefix("RD_SURFSIMPLIFY ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.max_dz, a.keep, a.poly.as_deref(), a.hex.as_deref()), ("EG", 0.5, None, None, None));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // Spaces around the values are dropped, and KEEP rides along with
        // or without its %.
        for keep in ["25", "25%"] {
            let mut d = simplify_dialog();
            let l = simplify_line(&mut d, 1, " 2 ", keep);
            assert_eq!(l, format!("RD_SURFSIMPLIFY Finished Grade MAXDZ=2 KEEP={keep}"));
            let a = simplify_args(l.strip_prefix("RD_SURFSIMPLIFY ").unwrap()).unwrap();
            assert_eq!((a.name.as_str(), a.max_dz, a.keep), ("Finished Grade", 2.0, Some(25.0)));
        }
        // KEEP=0 is the typed form's lowest value and reads back.
        let mut d = simplify_dialog();
        let l = simplify_line(&mut d, 0, "1", "0");
        assert_eq!(l, "RD_SURFSIMPLIFY EG MAXDZ=1 KEEP=0");
        assert_eq!(simplify_args(l.strip_prefix("RD_SURFSIMPLIFY ").unwrap()).unwrap().keep, Some(0.0));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_simplify_dialog_names() {
        let p = crate::project::tests::temp_project("simplifynames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfSimplifyDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = simplify_line(&mut d, i, "0.1", "");
        assert_eq!(l, "RD_SURFSIMPLIFY Finished Grade MAXDZ=0.1");
        let a = simplify_args(l.strip_prefix("RD_SURFSIMPLIFY ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = simplify_line(&mut d, j, "0.1", "50");
        assert_eq!(l, "RD_SURFSIMPLIFY old_ground MAXDZ=0.1 KEEP=50");
        let a = simplify_args(l.strip_prefix("RD_SURFSIMPLIFY ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_simplify_dialog_bad_and_cancel() {
        // Blank, not a number, zero or negative MAXDZ: the typed form's
        // message.
        for (max_dz, want) in [
            ("", "Tolerance: a change in elevation above 0"),
            ("abc", "Tolerance 'abc': a change in elevation above 0"),
            ("0", "Tolerance '0': a change in elevation above 0"),
            ("-1", "Tolerance '-1': a change in elevation above 0"),
        ] {
            let mut d = simplify_dialog();
            assert!(matches!(simplify_submit(&mut d, 1, max_dz, "50"), CommandStep::NeedPoint), "{max_dz:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{max_dz:?}: {:?}", d.error);
            assert_eq!((d.surface, d.max_dz.as_str(), d.keep.as_str()), (1, max_dz, "50"), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // KEEP: 100 or over, negative, or not a number.
        for (keep, want) in [
            ("abc", "Share of the points left 'abc': a percentage of points to keep"),
            ("100", "Share of the points left '100': a percentage of points to keep"),
            ("-1", "Share of the points left '-1': a percentage of points to keep"),
        ] {
            let mut d = simplify_dialog();
            assert!(matches!(simplify_submit(&mut d, 0, "1", keep), CommandStep::NeedPoint), "{keep:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{keep:?}: {:?}", d.error);
            assert_eq!((d.surface, d.max_dz.as_str(), d.keep.as_str()), (0, "1", keep), "kept");
        }
        // One number each, not two.
        for (max_dz, keep) in [("1 2", ""), ("1", "2 3")] {
            let mut d = simplify_dialog();
            assert!(matches!(simplify_submit(&mut d, 0, max_dz, keep), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains("one number"), "{max_dz:?}/{keep:?}: {:?}", d.error);
        }
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfSimplifyDialog::new(vec![name.into()]);
            assert!(matches!(simplify_submit(&mut d, 0, "1", ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = simplify_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn flat_dialog() -> SurfFlatDialog {
        SurfFlatDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn flat_submit(d: &mut SurfFlatDialog, surface: usize, ticks: [bool; 4], gap: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("gaps".to_string(), DialogValue::Bool(ticks[0])),
            ("swap".to_string(), DialogValue::Bool(ticks[1])),
            ("tris".to_string(), DialogValue::Bool(ticks[2])),
            ("edges".to_string(), DialogValue::Bool(ticks[3])),
            ("gap".to_string(), DialogValue::Text(gap.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn flat_line(d: &mut SurfFlatDialog, surface: usize, ticks: [bool; 4], gap: &str) -> String {
        match flat_submit(d, surface, ticks, gap) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the first surface with all four passes ticked
    /// and a blank GAP (5 m), and only with a surface.
    #[test]
    fn surf_flat_dialog_fill() {
        let d = flat_dialog();
        assert_eq!((d.surface, d.gaps, d.swap, d.tris, d.edges, d.gap.as_str()), (0, true, true, true, true, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Minimize Flat Areas", "Minimize"));
        let (options, default) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "surface" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        let boxes: Vec<(&str, bool)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Checkbox { id, default, .. } => Some((id.as_str(), *default)),
                _ => None,
            })
            .collect();
        assert_eq!(boxes, [("gaps", true), ("swap", true), ("tris", true), ("edges", true)]);
        let ids: Vec<&str> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["gap"]);
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfFlatDialog::from_project(&crate::project::tests::temp_project("flatfill")).is_none());
        let p = crate::project::tests::temp_project("flatfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfFlatDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the ticks and GAP shown; the typed
    /// parser reads it back exactly.
    #[test]
    fn surf_flat_dialog_ok() {
        let mut d = flat_dialog();
        let l = flat_line(&mut d, 0, [true; 4], "");
        assert_eq!(l, "RD_SURFFLAT EG OPTS=gaps,swap,tris,edges");
        let a = flat_args(l.strip_prefix("RD_SURFFLAT ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.fill_gaps, a.swap_edges, a.flat_tris, a.flat_edges, a.hex.as_deref()), ("EG", Some(5.0), true, true, true, None));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // A subset with GAP: spaces are dropped, and only the ticked
        // passes ride the line.
        let mut d = flat_dialog();
        let l = flat_line(&mut d, 1, [true, false, true, false], " 2.5 ");
        assert_eq!(l, "RD_SURFFLAT Finished Grade OPTS=gaps,tris GAP=2.5");
        let a = flat_args(l.strip_prefix("RD_SURFFLAT ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.fill_gaps, a.swap_edges, a.flat_tris, a.flat_edges), ("Finished Grade", Some(2.5), false, true, false));
        // Without the gaps pass there is no GAP=, blank or not.
        let mut d = flat_dialog();
        let l = flat_line(&mut d, 0, [false, false, true, true], "");
        assert_eq!(l, "RD_SURFFLAT EG OPTS=tris,edges");
        assert_eq!(flat_args(l.strip_prefix("RD_SURFFLAT ").unwrap()).unwrap().fill_gaps, None);
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_flat_dialog_names() {
        let p = crate::project::tests::temp_project("flatnames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfFlatDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = flat_line(&mut d, i, [true; 4], "");
        assert_eq!(l, "RD_SURFFLAT Finished Grade OPTS=gaps,swap,tris,edges");
        let a = flat_args(l.strip_prefix("RD_SURFFLAT ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = flat_line(&mut d, j, [false, true, false, false], "");
        assert_eq!(l, "RD_SURFFLAT old_ground OPTS=swap");
        let a = flat_args(l.strip_prefix("RD_SURFFLAT ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_flat_dialog_bad_and_cancel() {
        // No pass ticked: said in the dialog's words.
        let mut d = flat_dialog();
        assert!(matches!(flat_submit(&mut d, 1, [false; 4], "2"), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Tick at least one of the four passes"));
        assert_eq!((d.surface, d.gaps, d.swap, d.tris, d.edges, d.gap.as_str()), (1, false, false, false, false, "2"), "kept");
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        // Bad GAP with the gaps pass ticked: the typed form's message.
        for (gap, want) in [
            ("abc", "Join contour ends closer than 'abc': the largest gap between contour ends to fill"),
            ("0", "Join contour ends closer than '0': the largest gap between contour ends to fill"),
            ("-1", "Join contour ends closer than '-1': the largest gap between contour ends to fill"),
        ] {
            let mut d = flat_dialog();
            assert!(matches!(flat_submit(&mut d, 0, [true; 4], gap), CommandStep::NeedPoint), "{gap:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{gap:?}: {:?}", d.error);
            assert_eq!((d.surface, d.gaps, d.swap, d.tris, d.edges, d.gap.as_str()), (0, true, true, true, true, gap), "kept");
        }
        // GAP without the gaps pass is refused as the typed form refuses it.
        let mut d = flat_dialog();
        assert!(matches!(flat_submit(&mut d, 0, [false, true, false, false], "2"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("is only used with 'Join open contour ends that are close' ticked"), "{:?}", d.error);
        assert_eq!((d.gaps, d.swap, d.tris, d.edges, d.gap.as_str()), (false, true, false, false, "2"), "kept");
        // One number, not two.
        let mut d = flat_dialog();
        assert!(matches!(flat_submit(&mut d, 0, [true; 4], "1 2"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one number"), "{:?}", d.error);
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfFlatDialog::new(vec![name.into()]);
            assert!(matches!(flat_submit(&mut d, 0, [true; 4], ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = flat_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The typed parser the dialog shares, for both methods, unchanged by
    /// its extraction.
    #[test]
    fn surf_smooth_args() {
        use civil_engine::surface::{SmoothMethod, SMOOTH_LAMBDA};
        let a = smooth_args("EG").unwrap();
        assert_eq!((a.name.as_str(), a.hex, a.how, a.poly), ("EG", None, SmoothKind::Laplace { iterations: 1, lambda: SMOOTH_LAMBDA }, None));
        let a = smooth_args("Main Road METHOD=laplace ITER=4 LAMBDA=0.4").unwrap();
        assert_eq!((a.name.as_str(), a.how), ("Main Road", SmoothKind::Laplace { iterations: 4, lambda: 0.4 }));
        let a = smooth_args("#2A METHOD=NN GRID=5").unwrap();
        assert_eq!((a.hex.as_deref(), a.how), (Some("2A"), SmoothKind::Natural(SmoothMethod::Grid { dx: 5.0, dy: 5.0 })));
        let a = smooth_args("EG METHOD=NN GRID=10,4 POLY=#3").unwrap();
        assert_eq!((a.how, a.poly.as_deref()), (SmoothKind::Natural(SmoothMethod::Grid { dx: 10.0, dy: 4.0 }), Some("#3")));
        let a = smooth_args("EG METHOD=NN CENTROIDS=y").unwrap();
        assert_eq!(a.how, SmoothKind::Natural(SmoothMethod::Centroids));
        // The method picks the options: each refuses the other's, with its
        // own message.
        assert!(smooth_args("EG GRID=5").unwrap_err().contains("GRID= is for METHOD=NN"));
        assert!(smooth_args("EG METHOD=BOGUS").unwrap_err().contains("NN (natural neighbour) or KRIGE (kriging)"));
        assert!(smooth_args("EG METHOD=NN ITER=3 GRID=5").unwrap_err().contains("ITER= is for METHOD=LAPLACE"));
        assert!(smooth_args("EG METHOD=NN").unwrap_err().contains("Say where to add points"));
        assert!(smooth_args("EG METHOD=NN GRID=5 CENTROIDS=YES").unwrap_err().contains("not both"));
        assert!(smooth_args("EG METHOD=NN GRID=0").unwrap_err().contains("GRID=0: the spacing"));
        assert!(smooth_args("EG METHOD=NN CENTROIDS=NO").unwrap_err().contains("CENTROIDS=NO: YES"));
        assert!(smooth_args("EG METHOD=NN FOO=1").unwrap_err().contains("Unknown option 'FOO'"));
        assert!(smooth_args("EG FOO=1").unwrap_err().contains("Unknown option 'FOO' (METHOD, ITER, LAMBDA)"));
    }

    fn smooth_dialog() -> SurfSmoothDialog {
        SurfSmoothDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    #[allow(clippy::too_many_arguments)]
    fn smooth_submit(d: &mut SurfSmoothDialog, surface: usize, method: usize, iter: &str, lambda: &str, grid: &str, centroids: bool, poly: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("method".to_string(), DialogValue::Choice { index: method, text: ["LAPLACE", "NN"][method].into() }),
            ("iter".to_string(), DialogValue::Text(iter.into())),
            ("lambda".to_string(), DialogValue::Text(lambda.into())),
            ("grid".to_string(), DialogValue::Text(grid.into())),
            ("centroids".to_string(), DialogValue::Bool(centroids)),
            ("poly".to_string(), DialogValue::Text(poly.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    #[allow(clippy::too_many_arguments)]
    fn smooth_line(d: &mut SurfSmoothDialog, surface: usize, method: usize, iter: &str, lambda: &str, grid: &str, centroids: bool, poly: &str) -> String {
        match smooth_submit(d, surface, method, iter, lambda, grid, centroids, poly) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the first surface, LAPLACE, with every value
    /// blank (the typed defaults), and only with a surface.
    #[test]
    fn surf_smooth_dialog_fill() {
        let d = smooth_dialog();
        assert_eq!((d.surface, d.method, d.iter.as_str(), d.lambda.as_str(), d.grid.as_str(), d.centroids, d.poly.as_str()), (0, 0, "", "", "", false, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Smooth Surface", "Smooth"));
        assert_eq!(dialog_choice(&def, "surface"), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        assert_eq!(dialog_choice(&def, "method"), (vec!["Averaging (Laplace)".to_string(), "Natural neighbour".to_string(), "Kriging".to_string()], 0));
        assert_eq!(dialog_choice(&def, "model"), (vec!["(fit the best)".to_string(), "Spherical".to_string(), "Exponential".to_string(), "Gaussian".to_string()], 0));
        assert_eq!(["range", "sill", "nugget"].map(|id| dialog_text(&def, id)), ["", "", ""]);
        assert!(!dialog_check(&def, "centroids"));
        assert_eq!(["iter", "lambda", "grid", "poly"].map(|id| dialog_text(&def, id)), ["", "", "", ""]);
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfSmoothDialog::from_project(&crate::project::tests::temp_project("smoothfill")).is_none());
        let p = crate::project::tests::temp_project("smoothfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfSmoothDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the method and values shown; the
    /// typed parser reads it back exactly.
    #[test]
    fn surf_smooth_dialog_ok() {
        use civil_engine::surface::{SmoothMethod, SMOOTH_LAMBDA};
        let mut d = smooth_dialog();
        let l = smooth_line(&mut d, 0, 0, "", "", "", false, "");
        assert_eq!(l, "RD_SURFSMOOTH EG METHOD=LAPLACE");
        let a = smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.how, a.poly), ("EG", SmoothKind::Laplace { iterations: 1, lambda: SMOOTH_LAMBDA }, None));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        let mut d = smooth_dialog();
        let l = smooth_line(&mut d, 1, 0, "3", "0.5", "", false, "");
        assert_eq!(l, "RD_SURFSMOOTH Finished Grade METHOD=LAPLACE ITER=3 LAMBDA=0.5");
        assert_eq!(smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap().how, SmoothKind::Laplace { iterations: 3, lambda: 0.5 });

        // NN: a grid spacing, a polygon, or centroids; ITER and LAMBDA
        // stay off the line.
        let mut d = smooth_dialog();
        let l = smooth_line(&mut d, 0, 1, "", "", "10,4", false, "0,0;10,0;10,10;0,10");
        assert_eq!(l, "RD_SURFSMOOTH EG METHOD=NN GRID=10,4 POLY=0,0;10,0;10,10;0,10");
        let a = smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap();
        assert_eq!((a.how, a.poly.as_deref()), (SmoothKind::Natural(SmoothMethod::Grid { dx: 10.0, dy: 4.0 }), Some("0,0;10,0;10,10;0,10")));

        let mut d = smooth_dialog();
        let l = smooth_line(&mut d, 1, 1, "", "", "", true, "");
        assert_eq!(l, "RD_SURFSMOOTH Finished Grade METHOD=NN CENTROIDS=YES");
        let a = smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap();
        assert_eq!((a.how, a.poly), (SmoothKind::Natural(SmoothMethod::Centroids), None));
    }

    /// METHOD=KRIGE: typed, and from the dialog (the variogram values
    /// ride the line only when given).
    #[test]
    fn surf_smooth_krige_args_and_dialog() {
        use civil_engine::surface::{KrigeOptions, SmoothMethod, VariogramModel};
        let auto = KrigeOptions::default();
        let a = smooth_args("EG METHOD=KRIGE GRID=5").unwrap();
        assert_eq!((a.name.as_str(), a.how), ("EG", SmoothKind::Krige(SmoothMethod::Grid { dx: 5.0, dy: 5.0 }, auto)));
        let a = smooth_args("METHOD=krige CENTROIDS=YES MODEL=exp RANGE=40 SILL=2.5 NUGGET=0 POLY=#3").unwrap();
        let v = KrigeOptions { model: Some(VariogramModel::Exponential), range: Some(40.0), sill: Some(2.5), nugget: Some(0.0) };
        assert_eq!((a.how, a.poly.as_deref()), (SmoothKind::Krige(SmoothMethod::Centroids, v), Some("#3")));
        for (line, want) in [
            ("METHOD=KRIGE", "Say where to add points"),
            ("METHOD=KRIGE GRID=5 CENTROIDS=YES", "not both"),
            ("METHOD=KRIGE GRID=5 MODEL=LINEAR", "MODEL=LINEAR: SPHERICAL, EXPONENTIAL or GAUSSIAN"),
            ("METHOD=KRIGE GRID=5 RANGE=0", "RANGE=0: the variogram range in m, above 0"),
            ("METHOD=KRIGE GRID=5 RANGE=abc", "RANGE=abc"),
            ("METHOD=KRIGE GRID=5 SILL=-1", "SILL=-1: the variogram sill"),
            ("METHOD=KRIGE GRID=5 NUGGET=-0.1", "NUGGET=-0.1: the variogram nugget"),
            ("METHOD=KRIGE GRID=5 SILL=1 NUGGET=1", "nugget must be below the sill"),
            ("METHOD=KRIGE GRID=5 ITER=2", "ITER= is for METHOD=LAPLACE"),
            ("METHOD=KRIGE GRID=5 NEIGHBOURS=8", "Unknown option 'NEIGHBOURS'"),
            // The variogram values belong to KRIGE alone.
            ("METHOD=NN GRID=5 MODEL=SPHERICAL", "MODEL= is for METHOD=KRIGE"),
            ("METHOD=NN GRID=5 NUGGET=0", "NUGGET= is for METHOD=KRIGE"),
            ("RANGE=5", "RANGE= is for METHOD=KRIGE"),
            ("METHOD=IDW GRID=5", "METHOD=IDW: LAPLACE (Road's Smooth Terrain, the default), NN (natural neighbour) or KRIGE (kriging)"),
        ] {
            let e = smooth_args(line).unwrap_err();
            assert!(e.contains(want), "{line}: {e}");
        }
        // The dialog.
        let submit = |d: &mut SurfSmoothDialog, grid: &str, centroids: bool, model: usize, range: &str, sill: &str, nugget: &str| {
            let v = std::collections::HashMap::from([
                ("surface".to_string(), DialogValue::Choice { index: 1, text: d.surfaces[1].clone() }),
                ("method".to_string(), DialogValue::Choice { index: 2, text: "KRIGE".into() }),
                ("iter".to_string(), DialogValue::Text(String::new())),
                ("lambda".to_string(), DialogValue::Text(String::new())),
                ("grid".to_string(), DialogValue::Text(grid.into())),
                ("centroids".to_string(), DialogValue::Bool(centroids)),
                ("poly".to_string(), DialogValue::Text(String::new())),
                ("model".to_string(), DialogValue::Choice { index: model, text: SMOOTH_MODELS[model].into() }),
                ("range".to_string(), DialogValue::Text(range.into())),
                ("sill".to_string(), DialogValue::Text(sill.into())),
                ("nugget".to_string(), DialogValue::Text(nugget.into())),
            ]);
            d.on_dialog_response(DialogResponse::Submitted(v))
        };
        let mut d = smooth_dialog();
        let CommandStep::Dispatch(l) = submit(&mut d, "5", false, 0, "", "", "") else { panic!("{:?}", d.error) };
        assert_eq!(l, "RD_SURFSMOOTH Finished Grade METHOD=KRIGE GRID=5");
        assert_eq!(smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap().how, SmoothKind::Krige(SmoothMethod::Grid { dx: 5.0, dy: 5.0 }, auto));
        let mut d = smooth_dialog();
        let CommandStep::Dispatch(l) = submit(&mut d, "", true, 3, "40", "2.5", "0.1") else { panic!("{:?}", d.error) };
        assert_eq!(l, "RD_SURFSMOOTH Finished Grade METHOD=KRIGE CENTROIDS=YES MODEL=GAUSSIAN RANGE=40 SILL=2.5 NUGGET=0.1");
        let v = KrigeOptions { model: Some(VariogramModel::Gaussian), range: Some(40.0), sill: Some(2.5), nugget: Some(0.1) };
        assert_eq!(smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap().how, SmoothKind::Krige(SmoothMethod::Centroids, v));
        // A refusal reopens with the message and the values kept.
        let mut d = smooth_dialog();
        assert!(matches!(submit(&mut d, "5", false, 1, "0", "", ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Variogram range '0': the variogram range"), "{:?}", d.error);
        assert_eq!((d.method, d.model, d.range.as_str(), d.grid.as_str()), (2, 1, "0", "5"));
        // A variogram value with another method is the typed form's refusal.
        let mut d = smooth_dialog();
        let v = std::collections::HashMap::from([
            ("method".to_string(), DialogValue::Choice { index: 1, text: "NN".into() }),
            ("grid".to_string(), DialogValue::Text("5".into())),
            ("range".to_string(), DialogValue::Text("40".into())),
        ]);
        assert!(matches!(d.on_dialog_response(DialogResponse::Submitted(v)), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Variogram range is for kriging."));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_smooth_dialog_names() {
        let p = crate::project::tests::temp_project("smoothnames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfSmoothDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = smooth_line(&mut d, i, 1, "", "", "5", false, "");
        assert_eq!(l, "RD_SURFSMOOTH Finished Grade METHOD=NN GRID=5");
        let a = smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = smooth_line(&mut d, j, 0, "", "", "", false, "");
        assert_eq!(l, "RD_SURFSMOOTH old_ground METHOD=LAPLACE");
        let a = smooth_args(l.strip_prefix("RD_SURFSMOOTH ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_smooth_dialog_bad_and_cancel() {
        // LAPLACE values: the typed form's own messages.
        for (iter, lambda, want) in [
            ("0", "", "Passes '0': a whole number from 1 to 100"),
            ("101", "", "Passes '101': a whole number from 1 to 100"),
            ("abc", "", "Passes 'abc': a whole number from 1 to 100"),
            ("", "0", "Strength of each pass '0': a number above 0"),
            ("", "-1", "Strength of each pass '-1': a number above 0"),
            ("", "abc", "Strength of each pass 'abc': a number above 0"),
        ] {
            let mut d = smooth_dialog();
            assert!(matches!(smooth_submit(&mut d, 1, 0, iter, lambda, "", false, ""), CommandStep::NeedPoint), "{iter:?} {lambda:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{iter:?} {lambda:?}: {:?}", d.error);
            assert_eq!((d.surface, d.method, d.iter.as_str(), d.lambda.as_str()), (1, 0, iter, lambda), "kept");
        }
        // NN needs GRID or CENTROIDS, and only one of them.
        let mut d = smooth_dialog();
        assert!(matches!(smooth_submit(&mut d, 0, 1, "", "", "", false, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Say where to add points"), "{:?}", d.error);
        for (grid, want) in [("0", "Grid spacing '0': the spacing in m"), ("-1", "Grid spacing '-1': the spacing in m"), ("5,x", "Grid spacing '5,x': the spacing in m")] {
            let mut d = smooth_dialog();
            assert!(matches!(smooth_submit(&mut d, 0, 1, "", "", grid, false, ""), CommandStep::NeedPoint), "{grid:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{grid:?}: {:?}", d.error);
            assert_eq!(d.grid, grid, "kept");
        }
        let mut d = smooth_dialog();
        assert!(matches!(smooth_submit(&mut d, 0, 1, "", "", "5", true, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Give Grid spacing or the centroids box, not both"), "{:?}", d.error);
        assert_eq!((d.grid.as_str(), d.centroids), ("5", true), "kept");
        // The other method's options are refused as the typed form does.
        let mut d = smooth_dialog();
        assert!(matches!(smooth_submit(&mut d, 0, 1, "2", "", "5", false, ""), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("Passes is for averaging."));
        assert_eq!((d.method, d.iter.as_str(), d.grid.as_str()), (1, "2", "5"), "kept");
        for (grid, centroids, poly, want) in [
            ("5", false, "", "Grid spacing is for natural neighbour or kriging"),
            ("", true, "", "The centroids box is for natural neighbour or kriging"),
            ("", false, "0,0;10,0;10,10", "Region is for natural neighbour or kriging"),
        ] {
            let mut d = smooth_dialog();
            assert!(matches!(smooth_submit(&mut d, 0, 0, "", "", grid, centroids, poly), CommandStep::NeedPoint), "{grid:?} {centroids} {poly:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{grid:?} {centroids} {poly:?}: {:?}", d.error);
            assert_eq!((d.surface, d.method, d.grid.as_str(), d.centroids, d.poly.as_str()), (0, 0, grid, centroids, poly), "kept");
        }
        // One value, not two.
        let mut d = smooth_dialog();
        assert!(matches!(smooth_submit(&mut d, 0, 0, "1 2", "", "", false, ""), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one value"), "{:?}", d.error);
        // POLY is typed coordinates (no handle) and a polygon of three or
        // more vertices, checked before the dialog closes.
        for (poly, want) in [
            ("abc", "Region 'abc': bad point (give it as x,y)"),
            ("1,2;3", "Region '3': bad point (give it as x,y)"),
            ("1,2;3,4", "Region '1,2;3,4': give at least 3 vertices"),
            ("2A", "Region '2A': bad point (give it as x,y)"),
        ] {
            let mut d = smooth_dialog();
            assert!(matches!(smooth_submit(&mut d, 0, 1, "", "", "5", false, poly), CommandStep::NeedPoint), "{poly:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{poly:?}: {:?}", d.error);
            assert_eq!((d.surface, d.method, d.grid.as_str(), d.poly.as_str()), (0, 1, "5", poly), "kept");
        }
        // A good polygon still dispatches (see `surf_smooth_dialog_ok`).
        let mut d = smooth_dialog();
        assert_eq!(smooth_line(&mut d, 0, 1, "", "", "5", false, "0,0;10,0;10,10"), "RD_SURFSMOOTH EG METHOD=NN GRID=5 POLY=0,0;10,0;10,10");
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfSmoothDialog::new(vec![name.into()]);
            assert!(matches!(smooth_submit(&mut d, 0, 0, "", "", "", false, ""), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = smooth_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn group_store() -> PointStore {
        use civil_engine::points::{CogoPoint, PointGroup};
        let pt = |number: u32, northing: f64, easting: f64| CogoPoint { number, name: None, northing, easting, elevation: Some(1.0), desc: String::new(), layer: None };
        PointStore {
            points: vec![pt(1, 0.0, 0.0), pt(2, 0.0, 10.0), pt(3, 10.0, 0.0), pt(4, 10.0, 10.0)],
            groups: vec![
                PointGroup { name: "Driveway".into(), points: vec![1, 2], ..Default::default() },
                PointGroup { name: "My Group".into(), points: vec![3, 4], ..Default::default() },
                PointGroup { name: "A=B".into(), points: vec![1], ..Default::default() },
                PointGroup { name: "old_ground".into(), points: vec![2], ..Default::default() },
            ],
            ..Default::default()
        }
    }

    fn points_surface(name: &str, groups: &[&str], store: &PointStore) -> SurfaceData {
        use civil_engine::surface::Definition;
        let def = Definition::Points {
            groups: groups.iter().map(|g| g.to_string()).collect(),
            breaklines: vec![],
            contours: vec![],
            objects: vec![],
            max_length: 500.0,
            max_angle: 180.0,
        };
        SurfaceData::build(name, def, store).unwrap().0
    }

    fn add_group_dialog() -> SurfAddGroupDialog {
        SurfAddGroupDialog::new(
            vec!["EG".into(), "Two".into(), "All".into(), "Tin".into()],
            vec![
                Ok(vec!["Driveway".into()]),
                Ok(vec!["Driveway".into(), "My Group".into()]),
                Ok(vec!["*".into()]),
                Err("Surface 'Tin' was imported as a TIN; it has no point groups".into()),
            ],
            group_store(),
        )
    }

    fn surf_index(d: &SurfAddGroupDialog, name: &str) -> usize {
        d.surfaces.iter().position(|s| s == name).unwrap()
    }

    /// The group dropdown's index for a value.
    fn group_index(d: &SurfAddGroupDialog, action: usize, surface: usize, value: &str) -> usize {
        d.group_options(action, surface).iter().position(|(v, _)| v == value).unwrap()
    }

    fn add_group_submit(d: &mut SurfAddGroupDialog, surface: usize, action: usize, group: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("action".to_string(), DialogValue::Choice { index: action, text: ADD_GROUP_ACTIONS[action].1.to_string() }),
            ("group".to_string(), DialogValue::Choice { index: group, text: String::new() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn add_group_line(d: &mut SurfAddGroupDialog, surface: usize, action: usize, group: usize) -> String {
        match add_group_submit(d, surface, action, group) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The typed parser the dialog shares, unchanged by its extraction.
    #[test]
    fn surf_add_group_args() {
        let a = add_group_args("EG GROUP=Driveway,*").unwrap();
        assert_eq!((a.name.as_str(), a.add.as_deref(), a.remove.as_deref(), a.list), ("EG", Some("Driveway,*"), None, false));
        assert_eq!(a.opts, vec![("GROUP".to_string(), "Driveway,*".to_string())]);
        let a = add_group_args("Main Road REMOVE=Driveway LIST").unwrap();
        assert_eq!((a.name.as_str(), a.remove.as_deref(), a.list), ("Main Road", Some("Driveway"), true));
        // The last option wins, as the typed form ever read them.
        assert_eq!(add_group_args("EG GROUP=a GROUPS=b").unwrap().add.as_deref(), Some("b"));
        assert!(add_group_args("EG GROUP=, ").unwrap_err().contains("needs a group name"));
        assert!(add_group_args("EG GROUP=a REMOVE=b").unwrap_err().contains("not both"));
        assert!(add_group_args("EG FOO=1").unwrap_err().contains("Unknown option 'FOO'"));
    }

    /// The dialog opens on the first surface, adding, with the project's
    /// point groups and *; the listing shows every surface's groups and
    /// point counts.
    #[test]
    fn surf_add_group_dialog_fill() {
        let d = add_group_dialog();
        assert_eq!((d.surface, d.action, d.group), (0, 0, 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Data: Point Groups", "Apply"));
        assert_eq!(dialog_choice(&def, "surface"), (["EG", "Two", "All", "Tin"].map(String::from).to_vec(), 0));
        assert_eq!(dialog_choice(&def, "action").0, ["Add point groups", "Remove a point group"]);
        assert_eq!(dialog_choice(&def, "group"), (["Driveway", "My Group", "A=B", "old_ground", "all points (*)"].map(String::from).to_vec(), 0));
        let all = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("|");
        assert!(all.contains("'EG' point groups (1):"), "{all}");
        assert!(all.contains("group 'Driveway': 2 points"), "{all}");
        assert!(all.contains("'Two' point groups (2):"), "{all}");
        assert!(all.contains("group 'My Group': 2 points"), "{all}");
        assert!(all.contains("'All' point groups (1):"), "{all}");
        assert!(all.contains("all points (*): 4 points"), "{all}");
        assert!(all.contains("'Tin' was imported as a TIN"), "{all}");
        // Removing lists the chosen surface's own groups.
        let d = SurfAddGroupDialog { action: 1, surface: surf_index(&d, "Two"), ..d };
        assert_eq!(dialog_choice(&d.modal_dialog().unwrap(), "group").0, ["Driveway", "My Group"]);
        // No surfaces: no dialog (the command says so).
        let p = crate::project::tests::temp_project("addgroupfill");
        assert!(SurfAddGroupDialog::from_project(&p).unwrap().is_none());
        // With a project, the groups, choices and counts are read live.
        p.save_points(&group_store()).unwrap();
        p.save_surface(&points_surface("EG", &["*"], &group_store())).unwrap();
        let d = SurfAddGroupDialog::from_project(&p).unwrap().unwrap();
        assert_eq!((d.surfaces.clone(), d.groups.clone()), (vec!["EG".to_string()], vec![Ok(vec!["*".to_string()])]));
        assert_eq!(d.point_group_names(), ["Driveway", "My Group", "A=B", "old_ground"]);
        assert!(d.groups_text().contains("all points (*): 4 points"), "{}", d.groups_text());
        let mut store = group_store();
        store.points.push(civil_engine::points::CogoPoint { number: 5, name: None, northing: 20.0, easting: 20.0, elevation: Some(1.0), desc: String::new(), layer: None });
        p.save_points(&store).unwrap();
        assert!(d.groups_text().contains("all points (*): 5 points"), "read live: {}", d.groups_text());
    }

    /// OK dispatches the typed form for the surface, action and group
    /// shown; the typed parser reads it back exactly.
    #[test]
    fn surf_add_group_dialog_ok() {
        let mut d = add_group_dialog();
        let i = group_index(&d, 0, 0, "My Group");
        let l = add_group_line(&mut d, 0, 0, i);
        assert_eq!(l, "RD_SURFADDGROUP EG GROUP=My_Group");
        let a = add_group_args(l.strip_prefix("RD_SURFADDGROUP ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.add.as_deref(), a.remove, a.list), ("EG", Some("My_Group"), None, false));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // All points ride as *.
        let mut d = add_group_dialog();
        let star = group_index(&d, 0, 0, "*");
        assert_eq!(add_group_line(&mut d, 0, 0, star), "RD_SURFADDGROUP EG GROUP=*");
        assert_eq!(add_group_args("EG GROUP=*").unwrap().add.as_deref(), Some("*"));

        // Removing dispatches REMOVE=.
        let mut d = add_group_dialog();
        let two = surf_index(&d, "Two");
        let i = group_index(&d, 1, two, "My Group");
        let l = add_group_line(&mut d, two, 1, i);
        assert_eq!(l, "RD_SURFADDGROUP Two REMOVE=My_Group");
        let a = add_group_args(l.strip_prefix("RD_SURFADDGROUP ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.add, a.remove.as_deref(), a.list), ("Two", None, Some("My_Group"), false));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_add_group_dialog_names() {
        let mut d = SurfAddGroupDialog::new(
            vec!["Finished Grade".into(), "Two".into()],
            vec![Ok(vec!["Driveway".into()]), Ok(vec!["Driveway".into(), "My Group".into()])],
            group_store(),
        );
        let i = group_index(&d, 0, 0, "My Group");
        let l = add_group_line(&mut d, 0, 0, i);
        assert_eq!(l, "RD_SURFADDGROUP Finished Grade GROUP=My_Group");
        let a = add_group_args(l.strip_prefix("RD_SURFADDGROUP ").unwrap()).unwrap();
        assert_eq!(a.name, "Finished Grade");
        assert_eq!(group_store().group(a.add.as_deref().unwrap()).unwrap().name, "My Group");
        // A literal _ rides the line as itself, and is found exactly.
        let mut d = SurfAddGroupDialog::new(vec!["EG".into()], vec![Ok(vec!["Driveway".into()])], group_store());
        let i = group_index(&d, 0, 0, "old_ground");
        let l = add_group_line(&mut d, 0, 0, i);
        assert_eq!(l, "RD_SURFADDGROUP EG GROUP=old_ground");
        let a = add_group_args(l.strip_prefix("RD_SURFADDGROUP ").unwrap()).unwrap();
        assert_eq!(group_store().group(a.add.as_deref().unwrap()).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values kept; changing the action asks for the group again.
    #[test]
    fn surf_add_group_dialog_bad_and_cancel() {
        // A group the surface already has.
        let mut d = add_group_dialog();
        let i = group_index(&d, 0, 0, "Driveway");
        assert!(matches!(add_group_submit(&mut d, 0, 0, i), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("surface 'EG' already has group 'Driveway'"), "{:?}", d.error);
        assert_eq!((d.surface, d.action, d.group), (0, 0, 0), "kept");
        assert!(d.modal_dialog().is_some(), "reopened");
        // A surface that already uses all points.
        let all = surf_index(&d, "All");
        let i = group_index(&d, 0, all, "Driveway");
        assert!(matches!(add_group_submit(&mut d, all, 0, i), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("already uses all points (*)"), "{:?}", d.error);
        assert_eq!((d.surface, d.action), (all, 0), "kept");
        // Removing a surface's last group.
        let eg = surf_index(&d, "EG");
        assert!(matches!(add_group_submit(&mut d, eg, 1, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("is the only point group of surface 'EG'"), "{:?}", d.error);
        assert_eq!((d.surface, d.action), (eg, 1), "kept");
        // A TIN has no point groups to add to or remove from (removing shows
        // its own message, not a complaint about the placeholder group).
        let tin = surf_index(&d, "Tin");
        assert!(matches!(add_group_submit(&mut d, tin, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("was imported as a TIN"), "{:?}", d.error);
        let mut d = SurfAddGroupDialog { action: 1, surface: tin, ..add_group_dialog() };
        assert!(matches!(add_group_submit(&mut d, tin, 1, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("was imported as a TIN"), "{:?}", d.error);
        assert_eq!((d.surface, d.action), (tin, 1), "kept");
        // A surface name the typed line can't carry.
        let mut d = SurfAddGroupDialog::new(vec!["A=B".into()], vec![Ok(vec!["Driveway".into()])], group_store());
        assert!(matches!(add_group_submit(&mut d, 0, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("can't carry this surface's name"), "{:?}", d.error);
        // A group name with a comma or = can't ride the line either.
        let mut bad = group_store();
        bad.groups.push(civil_engine::points::PointGroup { name: "A,B".into(), ..Default::default() });
        for name in ["A,B", "A=B"] {
            let mut d = SurfAddGroupDialog::new(vec!["EG".into()], vec![Ok(vec!["Driveway".into()])], bad.clone());
            let i = group_index(&d, 0, 0, name);
            assert!(matches!(add_group_submit(&mut d, 0, 0, i), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry this group's name"), "{name:?}: {:?}", d.error);
            assert_eq!(d.group, i, "kept");
        }
        // Changing the action to one whose groups differ asks for the group
        // again, keeping the surface and the action.
        let mut d = add_group_dialog();
        let two = surf_index(&d, "Two");
        let star = group_index(&d, 0, two, "*");
        assert!(matches!(add_group_submit(&mut d, two, 1, star), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("the group list now shows the groups of 'Two' to remove"), "{:?}", d.error);
        assert_eq!((d.surface, d.action, d.group), (two, 1, 0), "kept");
        assert!(d.modal_dialog().is_some(), "reopened");
        // The new list dispatches.
        let i = group_index(&d, 1, two, "My Group");
        let l = add_group_line(&mut d, two, 1, i);
        assert_eq!(l, "RD_SURFADDGROUP Two REMOVE=My_Group");
        // Cancel: nothing dispatched.
        let mut d = add_group_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn paste_dialog() -> SurfPasteDialog {
        SurfPasteDialog::new(vec![flat("EG", 10.0), flat("Finished Grade", 12.0)])
    }

    fn paste_submit(d: &mut SurfPasteDialog, surface: usize, from: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].name.clone() }),
            ("from".to_string(), DialogValue::Choice { index: from, text: d.surfaces[from].name.clone() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn paste_line(d: &mut SurfPasteDialog, surface: usize, from: usize) -> String {
        match paste_submit(d, surface, from) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The dialog opens on the first surface pasted from the second, and
    /// only with two surfaces.
    #[test]
    fn surf_paste_dialog_fill() {
        let d = paste_dialog();
        assert_eq!((d.surface, d.from), (0, 1));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Paste Surface", "Paste"));
        let picked: Vec<(String, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.clone(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            picked,
            [
                ("surface".to_string(), vec!["EG".to_string(), "Finished Grade".to_string()], 0),
                ("from".to_string(), vec!["EG".to_string(), "Finished Grade".to_string()], 1),
            ]
        );
        // Fewer than two: no dialog (the command says so).
        assert!(SurfPasteDialog::from_project(&crate::project::tests::temp_project("pastefill")).is_none());
        let p = crate::project::tests::temp_project("pastefill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert!(SurfPasteDialog::from_project(&p).is_none());
        p.save_surface(&flat("FG", 11.0)).unwrap();
        assert_eq!(SurfPasteDialog::from_project(&p).unwrap().names(), ["EG", "FG"]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, in either direction.
    #[test]
    fn surf_paste_dialog_ok() {
        let mut d = paste_dialog();
        let l = paste_line(&mut d, 0, 1);
        assert_eq!(l, "RD_SURFPASTE EG FROM=Finished_Grade");
        let a = paste_args(l.strip_prefix("RD_SURFPASTE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.from.as_str(), a.hex.as_deref()), ("EG", "Finished_Grade", None));
        assert_eq!(d.pasted_by(&a.from), Some("Finished Grade"));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // The other way round: the target keeps its words.
        let mut d = paste_dialog();
        let l = paste_line(&mut d, 1, 0);
        assert_eq!(l, "RD_SURFPASTE Finished Grade FROM=EG");
        let a = paste_args(l.strip_prefix("RD_SURFPASTE ").unwrap()).unwrap();
        assert_eq!((a.name.as_str(), a.from.as_str()), ("Finished Grade", "EG"));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_paste_dialog_names() {
        let p = crate::project::tests::temp_project("pastenames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfPasteDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.names(), ["EG", "Finished Grade", "old_ground"]);
        let i = d.names().iter().position(|s| s == "Finished Grade").unwrap();
        let j = d.names().iter().position(|s| s == "old_ground").unwrap();
        let l = paste_line(&mut d, i, j);
        assert_eq!(l, "RD_SURFPASTE Finished Grade FROM=old_ground");
        let a = paste_args(l.strip_prefix("RD_SURFPASTE ").unwrap()).unwrap();
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ is found exactly, not read as a space.
        assert_eq!(p.surface(&a.from).unwrap().name, "old_ground");
        // A spaced FROM reads back through the _ fallback.
        let l = paste_line(&mut d, j, i);
        assert_eq!(l, "RD_SURFPASTE old_ground FROM=Finished_Grade");
        let a = paste_args(l.strip_prefix("RD_SURFPASTE ").unwrap()).unwrap();
        let found = p.surface(&a.from).unwrap();
        assert_eq!(found.name, "Finished Grade");
        // A surface named with _ shadows the spaced name's token: refused,
        // naming the one the line would have read.
        let mut d = SurfPasteDialog::new(vec![flat("Finished Grade", 10.0), flat("Finished_Grade", 11.0), flat("EG", 12.0)]);
        assert!(matches!(paste_submit(&mut d, 2, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would read 'Finished_Grade', not 'Finished Grade'"), "{:?}", d.error);
        assert_eq!((d.surface, d.from), (2, 0), "kept");
        // The literal one still round-trips.
        assert_eq!(paste_line(&mut d, 2, 1), "RD_SURFPASTE EG FROM=Finished_Grade");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_paste_dialog_bad_and_cancel() {
        // The same surface twice.
        let mut d = paste_dialog();
        assert!(matches!(paste_submit(&mut d, 0, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("itself"), "{:?}", d.error);
        assert_eq!((d.surface, d.from), (0, 0), "kept");
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        // A paste loop: A already pastes B, so B can't paste A.
        let mut a = flat("A", 10.0);
        a.edits.push(civil_engine::surface::SurfaceEdit::Paste { surface: "B".into() });
        let mut d = SurfPasteDialog::new(vec![a, flat("B", 11.0)]);
        assert!(matches!(paste_submit(&mut d, 1, 0), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("would make a loop"), "{:?}", d.error);
        assert_eq!((d.surface, d.from), (1, 0), "kept");
        // Target names the typed line can't carry.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfPasteDialog::new(vec![flat(name, 10.0), flat("EG", 11.0)]);
            assert!(matches!(paste_submit(&mut d, 0, 1), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
        }
        // A FROM name with both spaces and a literal _: its token finds the
        // surface through the one name lookup.
        let mut d = SurfPasteDialog::new(vec![flat("EG", 10.0), flat("old_ground 2", 11.0)]);
        assert!(matches!(paste_submit(&mut d, 0, 1), CommandStep::Dispatch(_)), "{:?}", d.error);
        // Cancel: nothing dispatched.
        let mut d = paste_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn addpt_dialog() -> SurfAddPtDialog {
        SurfAddPtDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn addpt_submit(d: &mut SurfAddPtDialog, surface: usize, z: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("z".to_string(), DialogValue::Text(z.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK, one click at (1, 2) and Enter: the pick's one dispatched line.
    fn addpt_line(d: &mut SurfAddPtDialog, surface: usize, z: &str) -> String {
        assert!(matches!(addpt_submit(d, surface, z), CommandStep::NeedPoint), "OK must not dispatch into the pick");
        assert!(d.modal_dialog().is_none(), "the dialog closed");
        assert!(matches!(d.on_point([1.0, 2.0, 0.0]), CommandStep::NeedPoint));
        match d.on_enter() {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_SURFADDPT` reads it.
    fn addpt_args(l: &str) -> super::super::surface::SurfEditArgs {
        super::super::surface::surf_edit_args("RD_SURFADDPT", l.strip_prefix("RD_SURFADDPT ").unwrap()).unwrap()
    }

    /// The dialog opens on the first surface with a blank Z, and only when
    /// the project has a surface.
    #[test]
    fn surf_addpt_dialog_fill() {
        let d = addpt_dialog();
        assert_eq!((d.surface, d.z.as_str()), (0, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Point", "Add points"));
        let (options, default) = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .find_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } if id == "surface" => Some((options.clone(), *default_index)),
                _ => None,
            })
            .unwrap();
        assert_eq!((options, default), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        let ids: Vec<&str> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["z"]);
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfAddPtDialog::from_project(&crate::project::tests::temp_project("addptfill")).is_none());
        let p = crate::project::tests::temp_project("addptfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfAddPtDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK checks the values, then runs the typed pick here: each click is
    /// one `AT=` line run at Enter (a dispatch of `RD_SURFADDPT <name>` would
    /// reach start_interactive, whose prompt the host's Enter cancels).
    #[test]
    fn surf_addpt_dialog_ok() {
        let mut d = addpt_dialog();
        let l = addpt_line(&mut d, 0, "12.5");
        assert_eq!(l, "RD_SURFADDPT AT=1:2 Z=12.5 EG");
        let a = addpt_args(&l);
        assert_eq!((a.name.as_str(), a.z), ("EG", Some(12.5)));
        assert!(a.at.is_some(), "the picked point rides the line");
        assert!(a.handle.is_none() && a.opts == "Z=12.5");
        assert!(matches!(d.on_enter(), CommandStep::Done), "the pick is over");

        // Spaces around Z are dropped; a negative elevation is a point
        // below datum and reads back.
        let mut d = addpt_dialog();
        let l = addpt_line(&mut d, 1, " -1.5 ");
        assert_eq!(l, "RD_SURFADDPT AT=1:2 Z=-1.5 Finished Grade");
        let a = addpt_args(&l);
        assert_eq!((a.name.as_str(), a.z), ("Finished Grade", Some(-1.5)));

        // Several clicks become several lines, run in order at Enter.
        let mut d = addpt_dialog();
        assert!(matches!(addpt_submit(&mut d, 0, "3"), CommandStep::NeedPoint));
        assert!(matches!(d.on_point([5.0, 6.0, 0.0]), CommandStep::NeedPoint));
        assert!(matches!(d.on_point([7.0, 8.0, 0.0]), CommandStep::NeedPoint));
        let CommandStep::Dispatch(lines) = d.on_enter() else { panic!("expected the picked lines") };
        assert_eq!(lines, "RD_SURFADDPT AT=5:6 Z=3 EG\nRD_SURFADDPT AT=7:8 Z=3 EG");
        // Enter with no click applies nothing and ends.
        let mut d = addpt_dialog();
        assert!(matches!(addpt_submit(&mut d, 0, "3"), CommandStep::NeedPoint));
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_addpt_dialog_names() {
        let p = crate::project::tests::temp_project("addptnames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfAddPtDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = addpt_line(&mut d, i, "3");
        assert_eq!(l, "RD_SURFADDPT AT=1:2 Z=3 Finished Grade");
        let a = addpt_args(&l);
        assert_eq!(p.surface(&a.name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = addpt_line(&mut d, j, "0");
        assert_eq!(l, "RD_SURFADDPT AT=1:2 Z=0 old_ground");
        let a = addpt_args(&l);
        assert_eq!(p.surface(&a.name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_addpt_dialog_bad_and_cancel() {
        // Blank or not a number: the typed form's message.
        for (z, want) in [("", "Elevation: needs a number"), ("abc", "Elevation 'abc': needs a number")] {
            let mut d = addpt_dialog();
            assert!(matches!(addpt_submit(&mut d, 1, z), CommandStep::NeedPoint), "{z:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{z:?}: {:?}", d.error);
            assert_eq!((d.surface, d.z.as_str()), (1, z), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // One number, not two.
        let mut d = addpt_dialog();
        assert!(matches!(addpt_submit(&mut d, 0, "1 2"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("one elevation"), "{:?}", d.error);
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfAddPtDialog::new(vec![name.into()]);
            assert!(matches!(addpt_submit(&mut d, 0, "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = addpt_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn break_dialog() -> SurfBreakDialog {
        SurfBreakDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn break_submit(d: &mut SurfBreakDialog, surface: usize, kind: usize, maxdist: &str, height: &str, side: usize) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("kind".to_string(), DialogValue::Choice { index: kind, text: BREAKLINE_TYPES[kind].1.into() }),
            ("maxdist".to_string(), DialogValue::Text(maxdist.into())),
            ("height".to_string(), DialogValue::Text(height.into())),
            ("side".to_string(), DialogValue::Choice { index: side, text: BREAKLINE_SIDES[side].0.into() }),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK must not dispatch: a Dispatch may not lead into the pick, or the
    /// host's Enter would cancel it. It opens the pick, then one dispatch.
    fn break_line(d: &mut SurfBreakDialog, surface: usize, kind: usize, maxdist: &str, height: &str, side: usize) -> String {
        let step = break_submit(d, surface, kind, maxdist, height, side);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.is_selection_gathering() && d.accepts_drag_selection(), "the pick follows OK");
        let _ = d.on_selection_complete(vec![Handle::from(0x2A)]);
        match d.on_enter() {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    /// The line as the typed `RD_SURFBREAK` reads it.
    fn break_args(l: &str) -> SurfBreakArgs {
        SurfBreakArgs::parse(l.strip_prefix("RD_SURFBREAK ").unwrap()).unwrap()
    }

    /// A dropdown's options and chosen index.
    fn dialog_choice(def: &DialogDef, id: &str) -> (Vec<String>, usize) {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Choice { options, default_index, .. }) => (options.clone(), *default_index),
            other => panic!("no choice {id}: {other:?}"),
        }
    }

    /// A text field's shown value.
    fn dialog_text(def: &DialogDef, id: &str) -> String {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Text { default, .. }) => default.clone(),
            other => panic!("no text {id}: {other:?}"),
        }
    }

    /// A checkbox's shown value.
    fn dialog_check(def: &DialogDef, id: &str) -> bool {
        match def.rows.iter().flat_map(|r| r.controls.iter()).find(|c| c.id() == Some(id)) {
            Some(DialogControl::Checkbox { default, .. }) => *default,
            other => panic!("no checkbox {id}: {other:?}"),
        }
    }

    /// The typed parser the dialog shares, unchanged by its extraction.
    #[test]
    fn surf_break_args() {
        let a = SurfBreakArgs::parse("EG TYPE=ND MAXDIST=2.5").unwrap();
        assert_eq!((a.name.as_str(), a.kind.as_str(), a.maxdist), ("EG", "NONDESTRUCTIVE", Some(2.5)));
        assert_eq!(a.opts, "TYPE=NONDESTRUCTIVE MAXDIST=2.5");
        let a = SurfBreakArgs::parse("Main Road TYPE=WALL HEIGHT=3 SIDE=R").unwrap();
        assert_eq!((a.name.as_str(), a.height, a.side), ("Main Road", Some(3.0), Some(Side::Right)));
        // A wall needs both HEIGHT and SIDE; the other types leave them out.
        assert!(SurfBreakArgs::parse("EG TYPE=WALL HEIGHT=3").unwrap_err().contains("SIDE=LEFT|RIGHT"));
        assert!(SurfBreakArgs::parse("EG TYPE=WALL SIDE=LEFT").unwrap_err().contains("HEIGHT=<m>"));
        assert!(SurfBreakArgs::parse("EG MAXDIST=0").unwrap_err().contains("needs a positive number"));
        assert!(SurfBreakArgs::parse("EG HEIGHT=abc").unwrap_err().contains("a wall's height"));
        // HEIGHT and SIDE belong to TYPE=WALL; the dialog refuses them on
        // another type, and so does the typed line instead of ignoring them.
        assert!(SurfBreakArgs::parse("EG HEIGHT=2").unwrap_err().contains("only used by TYPE=WALL"));
        assert!(SurfBreakArgs::parse("EG SIDE=LEFT").unwrap_err().contains("only used by TYPE=WALL"));
        assert!(SurfBreakArgs::parse("EG TYPE=PROXIMITY SIDE=R").unwrap_err().contains("only used by TYPE=WALL"));
        assert!(SurfBreakArgs::parse("EG SIDE=UP").unwrap_err().contains("use LEFT or RIGHT"));
        assert!(SurfBreakArgs::parse("EG TYPE=BOGUS").unwrap_err().contains("use STANDARD"));
        // A line with words the parser takes for options: the last wins, as
        // ever, and the rest is still the surface's name.
        let a = SurfBreakArgs::parse("A=B Ground LIST DEL=*").unwrap();
        assert_eq!((a.name.as_str(), a.del.as_deref(), a.list), ("A=B Ground", Some("*"), true));
        let a = SurfBreakArgs::parse("PL=a,B #2A").unwrap();
        assert_eq!((a.pls, a.handle), (vec![10, 11], Some(0x2A)));
    }

    /// The dialog opens on the first surface, Standard and no options, and
    /// only when the project has a surface.
    #[test]
    fn surf_break_dialog_fill() {
        let d = break_dialog();
        assert_eq!((d.surface, d.kind, d.maxdist.as_str(), d.height.as_str(), d.side), (0, 0, "", "", 0));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Data: Breaklines", "Add breaklines"));
        assert_eq!(dialog_choice(&def, "surface"), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        assert_eq!(dialog_choice(&def, "kind"), (BREAKLINE_TYPES.iter().map(|(_, l)| l.to_string()).collect(), 0));
        assert_eq!(
            dialog_choice(&def, "kind").0,
            vec!["Standard".to_string(), "Proximity".to_string(), "Wall".to_string(), "Non-destructive".to_string()]
        );
        assert_eq!(dialog_text(&def, "maxdist"), "");
        assert_eq!(dialog_text(&def, "height"), "");
        assert_eq!(dialog_choice(&def, "side"), (vec!["Not set".to_string(), "Left".to_string(), "Right".to_string()], 0));
        let all = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("|");
        assert!(all.contains("saved with the project"), "{all}");
        assert!(all.contains("pick the polylines, then Enter"), "{all}");
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfBreakDialog::from_project(&crate::project::tests::temp_project("breakfill")).is_none());
        let p = crate::project::tests::temp_project("breakfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfBreakDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the type and options shown, with the
    /// `PL=` line after the pick; the typed parser reads it back exactly.
    #[test]
    fn surf_break_dialog_ok() {
        let lines = [
            (0, 0, "", "", 0, "RD_SURFBREAK PL=2A EG TYPE=STANDARD"),
            (1, 1, "5", "", 0, "RD_SURFBREAK PL=2A Finished Grade TYPE=PROXIMITY MAXDIST=5"),
            (0, 2, "", "3", 2, "RD_SURFBREAK PL=2A EG TYPE=WALL HEIGHT=3 SIDE=RIGHT"),
            (0, 2, "2.5", "1.25", 1, "RD_SURFBREAK PL=2A EG TYPE=WALL MAXDIST=2.5 HEIGHT=1.25 SIDE=LEFT"),
            (1, 3, "10", "", 0, "RD_SURFBREAK PL=2A Finished Grade TYPE=NONDESTRUCTIVE MAXDIST=10"),
        ];
        for (surface, kind, maxdist, height, side, want) in lines {
            let mut d = break_dialog();
            assert_eq!(break_line(&mut d, surface, kind, maxdist, height, side), want);
            let a = break_args(want);
            assert_eq!(a.name, d.surfaces[surface], "{want}");
            assert_eq!(a.pls, vec![0x2A], "{want}");
            assert_eq!(a.kind, BREAKLINE_TYPES[kind].0, "{want}");
            assert_eq!(a.maxdist, if maxdist.is_empty() { None } else { maxdist.parse().ok() }, "{want}");
            assert_eq!(a.height, if height.is_empty() { None } else { height.parse().ok() }, "{want}");
            assert_eq!(a.side, BREAKLINE_SIDES[side].2, "{want}");
            assert!(!a.list && a.del.is_none() && a.handle.is_none(), "{want}");
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
        }
        // No picks and Enter: the pick cancels; nothing is dispatched.
        let mut d = break_dialog();
        assert!(matches!(break_submit(&mut d, 0, 0, "", "", 0), CommandStep::NeedPoint));
        assert!(d.prompt().contains("select polylines"), "{}", d.prompt());
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // Spaces around the numbers are dropped; a number reads back.
        let mut d = break_dialog();
        assert_eq!(break_line(&mut d, 0, 0, " 5 ", "", 0), "RD_SURFBREAK PL=2A EG TYPE=STANDARD MAXDIST=5");
        // A name with spaces rides as words; a literal _ is itself.
        let mut d = SurfBreakDialog::new(vec!["Main Road".into(), "old_ground".into()]);
        assert_eq!(break_line(&mut d, 0, 0, "", "", 0), "RD_SURFBREAK PL=2A Main Road TYPE=STANDARD");
        assert_eq!(break_line(&mut d, 1, 0, "", "", 0), "RD_SURFBREAK PL=2A old_ground TYPE=STANDARD");
        // OK with a value the typed line can't hold reopens with it kept.
        let mut d = break_dialog();
        assert!(matches!(break_submit(&mut d, 1, 2, "x", "1", 1), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Longest segment 'x'"), "{:?}", d.error);
        assert_eq!((d.surface, d.kind, d.maxdist.as_str(), d.height.as_str(), d.side), (1, 2, "x", "1", 1));
        assert!(d.modal_dialog().is_some(), "the dialog stays open on a refusal");
        let def = d.modal_dialog().unwrap();
        assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        assert_eq!(dialog_text(&def, "maxdist"), "x");
        assert_eq!(dialog_text(&def, "height"), "1");
        assert_eq!(dialog_choice(&def, "surface").1, 1);
        assert_eq!(dialog_choice(&def, "kind").1, 2);
        assert_eq!(dialog_choice(&def, "side").1, 1);
        assert!(!d.is_selection_gathering(), "a refusal must not open the pick");
    }

    /// Values the command would refuse reopen the dialog with the message and
    /// the values as given, writing nothing; Cancel changes nothing.
    #[test]
    fn surf_break_dialog_bad_and_cancel() {
        // A bad MAXDIST or HEIGHT: the typed form's messages.
        for (kind, maxdist, height, want) in [
            (0, "abc", "", "Longest segment 'abc': needs a positive number"),
            (0, "0", "", "Longest segment '0': needs a positive number"),
            (1, "-1", "", "Longest segment '-1': needs a positive number"),
            (0, "1 2", "", "Longest segment '1 2': one number in metres"),
            (2, "", "abc", "a wall's height must be a number above 0"),
            (2, "1", "0", "Wall height '0': a wall's height must be a number above 0"),
            (2, "", "", "A wall needs its height"),
        ] {
            let mut d = break_dialog();
            assert!(matches!(break_submit(&mut d, 1, kind, maxdist, height, 0), CommandStep::NeedPoint), "{kind} {maxdist:?} {height:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{kind} {maxdist:?} {height:?}: {:?}", d.error);
            assert_eq!((d.surface, d.kind, d.maxdist.as_str(), d.height.as_str()), (1, kind, maxdist, height), "kept");
            assert!(info_error(&d.modal_dialog().unwrap()));
        }
        // HEIGHT or SIDE on a type that doesn't use them.
        for kind in [0, 1, 3] {
            let mut d = break_dialog();
            assert!(matches!(break_submit(&mut d, 0, kind, "", "3", 0), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains("is only used by a wall"), "{kind}: {:?}", d.error);
            let mut d = break_dialog();
            assert!(matches!(break_submit(&mut d, 0, kind, "", "", 1), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains("Ground's side 'Left' is only used by a wall"), "{kind}: {:?}", d.error);
        }
        // A wall with no side: said in the dialog's words.
        let mut d = break_dialog();
        assert!(matches!(break_submit(&mut d, 0, 2, "", "3", 0), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("A wall needs the ground's side: choose Left or Right (looking along the wall)"));
        // A surface name the typed line can't carry: whitespace it collapses,
        // or a word it reads as an option, a pick or the list flag.
        for name in ["A  B", "A\tB", "TYPE=WALL", "A DEL=2", "Road #1", "#2A", "Ground LIST", "MAXDIST=5"] {
            let mut d = SurfBreakDialog::new(vec![name.into()]);
            assert!(matches!(break_submit(&mut d, 0, 0, "", "", 0), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name, "kept");
        }
        // Words the parser takes as nothing special (a _ or A=B) ride as themselves.
        let mut d = SurfBreakDialog::new(vec!["A=B".into()]);
        assert_eq!(break_line(&mut d, 0, 0, "", "", 0), "RD_SURFBREAK PL=2A A=B TYPE=STANDARD");
        assert_eq!(break_args("RD_SURFBREAK PL=2A A=B TYPE=STANDARD").name, "A=B");

        // Cancel: nothing dispatched.
        let mut d = break_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    fn contour_dialog() -> SurfContourDialog {
        SurfContourDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn contour_submit(d: &mut SurfContourDialog, surface: usize, weed_on: bool, weed: &str, supp_on: bool, supp: &str) -> CommandStep {
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("weed_on".to_string(), DialogValue::Bool(weed_on)),
            ("weed".to_string(), DialogValue::Text(weed.into())),
            ("supp_on".to_string(), DialogValue::Bool(supp_on)),
            ("supp".to_string(), DialogValue::Text(supp.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    /// OK must not dispatch: a Dispatch may not lead into the pick, or the
    /// host's Enter would cancel it. It opens the pick, then one dispatch.
    fn contour_line(d: &mut SurfContourDialog, surface: usize, weed_on: bool, weed: &str, supp_on: bool, supp: &str) -> String {
        let step = contour_submit(d, surface, weed_on, weed, supp_on, supp);
        assert!(matches!(step, CommandStep::NeedPoint), "OK must not dispatch before the pick: {step:?}");
        assert!(d.modal_dialog().is_none(), "the dialog closes at OK");
        assert!(d.is_selection_gathering() && d.accepts_drag_selection(), "the pick follows OK");
        let _ = d.on_selection_complete(vec![Handle::from(0x2A)]);
        match d.on_enter() {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch after the pick, got {other:?}"),
        }
    }

    /// The line as the typed `RD_SURFCONTOUR` reads it.
    fn contour_args(l: &str) -> SurfContourArgs {
        SurfContourArgs::parse(l.strip_prefix("RD_SURFCONTOUR ").unwrap()).unwrap()
    }

    /// The typed parser the dialog shares, unchanged by its extraction.
    #[test]
    fn surf_contour_args() {
        let a = SurfContourArgs::parse("EG").unwrap();
        assert_eq!((a.name.as_str(), a.weed, a.supp, a.opts.as_str()), ("EG", Some((15.0, 4.0)), Some((100.0, 1.0)), ""));
        let a = SurfContourArgs::parse("Main Road WEED=5:2 SUPPLEMENT=OFF").unwrap();
        assert_eq!((a.name.as_str(), a.weed, a.supp), ("Main Road", Some((5.0, 2.0)), None));
        assert_eq!(a.opts, "WEED=5:2 SUPPLEMENT=OFF");
        let a = SurfContourArgs::parse("EG LIST").unwrap();
        assert!((a.list, a.name.as_str()) == (true, "EG"));
        let a = SurfContourArgs::parse("#2A,2B").unwrap();
        assert_eq!(a.hex.as_deref(), Some("2A,2B"));
        // The last of a repeated option wins, as ever.
        let a = SurfContourArgs::parse("EG WEED=NO WEED=30:10 DEL=*").unwrap();
        assert_eq!((a.weed, a.del.as_deref()), (Some((30.0, 10.0)), Some("*")));
        // Both numbers must be above 0.
        for (bad, want) in [
            ("WEED=abc", "WEED=abc: write <distance>:<angle>, or NO"),
            ("WEED=5", "WEED=5: write <distance>:<angle>, or NO"),
            ("WEED=0:4", "WEED=0:4: write <distance>:<angle>, or NO"),
            ("SUPPLEMENT=100:0", "SUPPLEMENT=100:0: write <distance>:<mid-ordinate>, or NO"),
        ] {
            assert!(SurfContourArgs::parse(bad).unwrap_err().contains(want), "{bad}");
        }
        assert!(SurfContourArgs::parse("EG TYPE=WALL").unwrap_err().contains("Unknown option 'TYPE'"));
        // A word with an alphabetic KEY= is an option, not a name word, so a
        // name holding one can't be typed at all.
        assert!(SurfContourArgs::parse("A=B Ground").unwrap_err().contains("Unknown option 'A'"));
    }

    /// The dialog opens on the first surface with both options on at the
    /// defaults, and only when the project has a surface.
    #[test]
    fn surf_contour_dialog_fill() {
        let d = contour_dialog();
        assert_eq!((d.surface, d.weed_on, d.weed.as_str(), d.supp_on, d.supp.as_str()), (0, true, "15:4", true, "100:1"));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Add Data: Contours", "Add contours"));
        assert_eq!(dialog_choice(&def, "surface"), (vec!["EG".to_string(), "Finished Grade".to_string()], 0));
        assert!(dialog_check(&def, "weed_on"));
        assert_eq!(dialog_text(&def, "weed"), "15:4");
        assert!(dialog_check(&def, "supp_on"));
        assert_eq!(dialog_text(&def, "supp"), "100:1");
        let all = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::InfoText { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("|");
        assert!(all.contains("saved with the project"), "{all}");
        assert!(all.contains("Weeding drops vertices"), "{all}");
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfContourDialog::from_project(&crate::project::tests::temp_project("contourfill")).is_none());
        let p = crate::project::tests::temp_project("contourfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfContourDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK opens the pick (never a Dispatch into it), and the one dispatch
    /// after it carries the typed form for the values shown; the typed
    /// parser reads it back exactly.
    #[test]
    fn surf_contour_dialog_ok() {
        let lines = [
            (0, true, "15:4", true, "100:1", "RD_SURFCONTOUR #2A EG WEED=15:4 SUPPLEMENT=100:1"),
            (1, true, "5:2", false, "", "RD_SURFCONTOUR #2A Finished Grade WEED=5:2 SUPPLEMENT=NO"),
            (0, false, "", true, "30:0.5", "RD_SURFCONTOUR #2A EG WEED=NO SUPPLEMENT=30:0.5"),
            (0, false, "", false, "", "RD_SURFCONTOUR #2A EG WEED=NO SUPPLEMENT=NO"),
        ];
        for (surface, weed_on, weed, supp_on, supp, want) in lines {
            let mut d = contour_dialog();
            assert_eq!(contour_line(&mut d, surface, weed_on, weed, supp_on, supp), want);
            let a = contour_args(want);
            assert_eq!(a.name, d.surfaces[surface], "{want}");
            assert_eq!(a.hex.as_deref(), Some("2A"), "{want}");
            assert_eq!(a.weed.is_some(), weed_on, "{want}");
            assert_eq!(a.supp.is_some(), supp_on, "{want}");
            assert!(!a.list && a.del.is_none(), "{want}");
            assert!(d.modal_dialog().is_none(), "closed after OK");
            assert!(matches!(d.on_enter(), CommandStep::Done), "one dispatch only");
        }
        // No picks and Enter: the pick cancels; nothing is dispatched.
        let mut d = contour_dialog();
        assert!(matches!(contour_submit(&mut d, 0, true, "15:4", true, "100:1"), CommandStep::NeedPoint));
        assert!(d.prompt().contains("select contour polylines"), "{}", d.prompt());
        assert!(matches!(d.on_enter(), CommandStep::Cancel));
        // Spaces around the values are dropped; the numbers read back.
        let mut d = contour_dialog();
        assert_eq!(contour_line(&mut d, 0, true, " 5:2 ", true, " 100:1 "), "RD_SURFCONTOUR #2A EG WEED=5:2 SUPPLEMENT=100:1");
        // A name with spaces rides as words; a literal _ is itself.
        let mut d = SurfContourDialog::new(vec!["Main Road".into(), "old_ground".into()]);
        assert_eq!(contour_line(&mut d, 0, true, "15:4", true, "100:1"), "RD_SURFCONTOUR #2A Main Road WEED=15:4 SUPPLEMENT=100:1");
        assert_eq!(contour_line(&mut d, 1, true, "15:4", true, "100:1"), "RD_SURFCONTOUR #2A old_ground WEED=15:4 SUPPLEMENT=100:1");
        // OK with a value the typed line can't hold reopens with it kept.
        let mut d = contour_dialog();
        assert!(matches!(contour_submit(&mut d, 1, true, "abc", true, "100:1"), CommandStep::NeedPoint));
        assert!(d.error.as_deref().unwrap().contains("Weed 'abc'"), "{:?}", d.error);
        assert!(d.modal_dialog().is_some(), "the dialog stays open on a refusal");
        assert_eq!((d.surface, d.weed_on, d.weed.as_str(), d.supp_on, d.supp.as_str()), (1, true, "abc", true, "100:1"));
        let def = d.modal_dialog().unwrap();
        assert!(info_error(&def));
        assert_eq!(dialog_text(&def, "weed"), "abc");
        assert_eq!(dialog_choice(&def, "surface").1, 1);
    }

    /// Values the command would refuse reopen the dialog with the message and
    /// the values as given, writing nothing; Cancel changes nothing.
    #[test]
    fn surf_contour_dialog_bad_and_cancel() {
        // A bad WEED or SUPPLEMENT: the typed form's messages.
        for (weed, supp, want) in [
            ("abc", "100:1", "Weed 'abc': write <distance>:<angle>, or NO"),
            ("0:4", "100:1", "Weed '0:4': write <distance>:<angle>, or NO"),
            ("5", "100:1", "Weed '5': write <distance>:<angle>, or NO"),
            ("15:4", "abc", "Supplement 'abc': write <distance>:<mid-ordinate>, or NO"),
            ("15:4", "100:0", "Supplement '100:0': write <distance>:<mid-ordinate>, or NO"),
        ] {
            let mut d = contour_dialog();
            assert!(matches!(contour_submit(&mut d, 1, true, weed, true, supp), CommandStep::NeedPoint), "{weed} {supp}");
            assert!(d.error.as_deref().unwrap().contains(want), "{weed} {supp}: {:?}", d.error);
            assert_eq!((d.surface, d.weed_on, d.weed.as_str(), d.supp_on, d.supp.as_str()), (1, true, weed, true, supp), "kept");
            assert!(info_error(&d.modal_dialog().unwrap()));
        }
        // More than one word: the typed line would split it.
        for (weed, supp, on_weed) in [("15 : 4", "100:1", true), ("15:4", "100 : 1", false)] {
            let mut d = contour_dialog();
            assert!(matches!(contour_submit(&mut d, 0, true, weed, true, supp), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains("one <distance>"), "{weed} {supp}: {:?}", d.error);
            assert_eq!(if on_weed { d.weed.as_str() } else { d.supp.as_str() }, if on_weed { weed } else { supp }, "kept");
        }
        // NO while the box is On: clear On instead.
        for v in ["NO", "off"] {
            let mut d = contour_dialog();
            assert!(matches!(contour_submit(&mut d, 0, true, v, true, "100:1"), CommandStep::NeedPoint));
            assert!(d.error.as_deref().unwrap().contains("clear On to turn it off"), "{v}: {:?}", d.error);
            assert_eq!(d.weed, v, "kept");
        }
        // A surface name the typed line can't carry: whitespace it collapses,
        // or a word it reads as an option, a pick or the list flag.
        for name in ["A  B", "A\tB", "Road #1", "#2A", "Ground LIST"] {
            let mut d = SurfContourDialog::new(vec![name.into()]);
            assert!(matches!(contour_submit(&mut d, 0, true, "15:4", true, "100:1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name, "kept");
        }
        // A name holding KEY=: the typed parser refuses it outright.
        for name in ["WEED=5:2", "A=B"] {
            let mut d = SurfContourDialog::new(vec![name.into()]);
            assert!(matches!(contour_submit(&mut d, 0, true, "15:4", true, "100:1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.is_some(), "{name:?}");
            assert_eq!(d.surfaces[0], name, "kept");
        }
        // Words the parser takes as nothing special ride as themselves.
        let mut d = SurfContourDialog::new(vec!["Main Road".into(), "old_ground".into()]);
        assert_eq!(contour_line(&mut d, 0, true, "15:4", true, "100:1"), "RD_SURFCONTOUR #2A Main Road WEED=15:4 SUPPLEMENT=100:1");
        assert_eq!(contour_line(&mut d, 1, true, "15:4", true, "100:1"), "RD_SURFCONTOUR #2A old_ground WEED=15:4 SUPPLEMENT=100:1");

        // Cancel: nothing dispatched.
        let mut d = contour_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }

    /// The dialog shows a refusal's message.
    fn info_error(def: &DialogDef) -> bool {
        def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:")))
    }

    fn ptelev_dialog() -> SurfPtElevDialog {
        SurfPtElevDialog::new(vec!["EG".into(), "Finished Grade".into()])
    }

    fn ptelev_submit(d: &mut SurfPtElevDialog, surface: usize, n: &str, e: &str, mode: usize, value: &str) -> CommandStep {
        let modes = ["A new elevation", "A change in elevation"];
        let v = std::collections::HashMap::from([
            ("surface".to_string(), DialogValue::Choice { index: surface, text: d.surfaces[surface].clone() }),
            ("n".to_string(), DialogValue::Text(n.into())),
            ("e".to_string(), DialogValue::Text(e.into())),
            ("mode".to_string(), DialogValue::Choice { index: mode, text: modes[mode].into() }),
            ("value".to_string(), DialogValue::Text(value.into())),
        ]);
        d.on_dialog_response(DialogResponse::Submitted(v))
    }

    fn ptelev_line(d: &mut SurfPtElevDialog, surface: usize, n: &str, e: &str, mode: usize, value: &str) -> String {
        match ptelev_submit(d, surface, n, e, mode, value) {
            CommandStep::Dispatch(l) => l,
            other => panic!("expected a dispatch, got {other:?}"),
        }
    }

    /// The line as the typed `RD_SURFPTELEV` reads it.
    fn ptelev_args(l: &str) -> PtElevArgs {
        pt_elev_args(l.strip_prefix("RD_SURFPTELEV ").unwrap()).unwrap()
    }

    /// The dialog opens on the first surface, blank AT and value, and Z; and
    /// only when the project has a surface.
    #[test]
    fn surf_ptelev_dialog_fill() {
        let d = ptelev_dialog();
        assert_eq!((d.surface, d.n.as_str(), d.e.as_str(), d.mode, d.value.as_str()), (0, "", "", 0, ""));
        let def = d.modal_dialog().unwrap();
        assert_eq!((def.title.as_str(), def.submit_label.as_str()), ("Set Point Elevation", "Apply"));
        let choices: Vec<(String, Vec<String>, usize)> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Choice { id, options, default_index, .. } => Some((id.clone(), options.clone(), *default_index)),
                _ => None,
            })
            .collect();
        assert_eq!(
            choices,
            [
                ("surface".to_string(), vec!["EG".to_string(), "Finished Grade".to_string()], 0),
                ("mode".to_string(), vec!["A new elevation".to_string(), "A change in elevation".to_string()], 0),
            ]
        );
        let ids: Vec<&str> = def
            .rows
            .iter()
            .flat_map(|r| r.controls.iter())
            .filter_map(|c| match c {
                DialogControl::Text { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["n", "e", "value"]);
        // No surfaces: no dialog (the command says so); one is enough.
        assert!(SurfPtElevDialog::from_project(&crate::project::tests::temp_project("ptelevfill")).is_none());
        let p = crate::project::tests::temp_project("ptelevfill1");
        p.save_surface(&flat("EG", 10.0)).unwrap();
        assert_eq!(SurfPtElevDialog::from_project(&p).unwrap().surfaces, ["EG"]);
    }

    /// OK dispatches the typed form for the values shown; the typed parser
    /// reads it back exactly, in both Z and DZ mode.
    #[test]
    fn surf_ptelev_dialog_ok() {
        let mut d = ptelev_dialog();
        let l = ptelev_line(&mut d, 0, "40", "60", 0, "12.5");
        // Northing 40, easting 60: the line's AT= is x,y, easting first.
        assert_eq!(l, "RD_SURFPTELEV EG AT=60,40 Z=12.5");
        let a = ptelev_args(&l);
        assert_eq!((a.name.as_str(), a.at, a.z, a.dz), ("EG", Point::new(40.0, 60.0), Some(12.5), None));
        assert!(a.hex.is_none() && a.opts.iter().any(|(k, v)| k == "AT" && v == "60,40"));
        assert!(d.modal_dialog().is_none(), "closed after OK");
        assert!(matches!(d.on_enter(), CommandStep::Done));

        // DZ is the change; spaces around the numbers are dropped.
        let mut d = ptelev_dialog();
        let l = ptelev_line(&mut d, 1, " 40 ", " -2 ", 1, " -1.5 ");
        assert_eq!(l, "RD_SURFPTELEV Finished Grade AT=-2,40 DZ=-1.5");
        let a = ptelev_args(&l);
        assert_eq!((a.name.as_str(), a.at, a.z, a.dz), ("Finished Grade", Point::new(40.0, -2.0), None, Some(-1.5)));
        assert!(a.opts.iter().any(|(k, v)| k == "DZ" && v == "-1.5"));
    }

    /// Names with spaces and names with a literal _ both round-trip: the
    /// command finds the one the line names.
    #[test]
    fn surf_ptelev_dialog_names() {
        let p = crate::project::tests::temp_project("ptelevnames");
        for s in [flat("EG", 10.0), flat("Finished Grade", 12.0), flat("old_ground", 11.0)] {
            p.save_surface(&s).unwrap();
        }
        let mut d = SurfPtElevDialog::from_project(&p).expect("surfaces");
        assert_eq!(d.surfaces, ["EG", "Finished Grade", "old_ground"]);
        let i = d.surfaces.iter().position(|s| s == "Finished Grade").unwrap();
        let l = ptelev_line(&mut d, i, "40", "60", 0, "3");
        assert_eq!(l, "RD_SURFPTELEV Finished Grade AT=60,40 Z=3");
        assert_eq!(p.surface(&ptelev_args(&l).name).unwrap().name, "Finished Grade");
        // A literal _ rides the line as itself, and is found exactly.
        let j = d.surfaces.iter().position(|s| s == "old_ground").unwrap();
        let l = ptelev_line(&mut d, j, "40", "60", 1, "1");
        assert_eq!(l, "RD_SURFPTELEV old_ground AT=60,40 DZ=1");
        assert_eq!(p.surface(&ptelev_args(&l).name).unwrap().name, "old_ground");
    }

    /// Values the command would refuse reopen the dialog with the message
    /// and the values as given; Cancel changes nothing.
    #[test]
    fn surf_ptelev_dialog_bad_and_cancel() {
        // Blank or not a number: the typed form's message.
        for (n, e, mode, value, want) in [
            ("", "5", 0, "1", "Northing: needs a number"),
            ("5", "x", 0, "1", "Easting 'x': needs a number"),
            ("5", "6", 0, "", "New elevation: needs a number"),
            ("5", "6", 1, "abc", "Change in elevation 'abc': needs a number"),
        ] {
            let mut d = ptelev_dialog();
            assert!(matches!(ptelev_submit(&mut d, 1, n, e, mode, value), CommandStep::NeedPoint), "{n:?},{e:?},{value:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{n:?},{e:?},{value:?}: {:?}", d.error);
            assert_eq!((d.surface, d.n.as_str(), d.e.as_str(), d.mode, d.value.as_str()), (1, n, e, mode, value), "kept");
            let def = d.modal_dialog().unwrap();
            assert!(def.rows.iter().flat_map(|r| r.controls.iter()).any(|c| matches!(c, DialogControl::InfoText { text, .. } if text.starts_with("Not applied:"))));
        }
        // One number each, not two.
        for (n, e, value, want) in [("1 2", "5", "1", "Northing '1 2'"), ("5", "1 2", "1", "Easting '1 2'"), ("5", "6", "1 2", "Value '1 2'")] {
            let mut d = ptelev_dialog();
            assert!(matches!(ptelev_submit(&mut d, 0, n, e, 0, value), CommandStep::NeedPoint), "{n:?},{e:?},{value:?}");
            assert!(d.error.as_deref().unwrap().contains(want), "{n:?},{e:?},{value:?}: {:?}", d.error);
        }
        // Surface names the typed line can't carry: =, #, or whitespace
        // the typed form would collapse.
        for name in ["A=B", "#A", "Road #1", "A  B", "A\tB"] {
            let mut d = SurfPtElevDialog::new(vec![name.into()]);
            assert!(matches!(ptelev_submit(&mut d, 0, "5", "6", 0, "1"), CommandStep::NeedPoint), "{name:?}");
            assert!(d.error.as_deref().unwrap().contains("can't carry"), "{name:?}: {:?}", d.error);
            assert_eq!(d.surfaces[0], name);
        }
        // Cancel: nothing dispatched.
        let mut d = ptelev_dialog();
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
        assert!(d.modal_dialog().is_none());
        assert!(matches!(d.on_enter(), CommandStep::Done));
    }
}
